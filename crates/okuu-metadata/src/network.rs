//! Shared request pacing and server cooldowns for the library's online providers.
use reqwest::{
    Method, StatusCode, Url,
    blocking::{Client, RequestBuilder, Response},
    header::{AUTHORIZATION, COOKIE, HOST, HeaderMap, LOCATION, PROXY_AUTHORIZATION, RETRY_AFTER},
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::{
    cell::OnceCell,
    fs,
    io::{self, Read},
    path::Path,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;

pub const MANGADEX: &str = "mangadex";
pub const MANGADEX_API: &str = "https://api.mangadex.org";
pub const USER_AGENT: &str = concat!("OkuuManga/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Error)]
pub enum NetworkError {
    #[error("{reason}")]
    Pause {
        reason: String,
        retry_at: Option<i64>,
        /// True when a local cooldown prevented this request from reaching the provider.
        already_waiting: bool,
    },
    #[error("{0}")]
    Invalid(String),
    #[error("Provider connection failed: {0}")]
    Request(#[source] reqwest::Error),
    #[error(transparent)]
    Store(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
}
type Result<T> = std::result::Result<T, NetworkError>;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub fn http_url(input: &str) -> Result<Url> {
    let url =
        Url::parse(input).map_err(|_| NetworkError::Invalid("Invalid provider URL.".into()))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(NetworkError::Invalid(
            "Use an HTTP or HTTPS provider URL without embedded credentials.".into(),
        ));
    }
    Ok(url)
}

pub struct ProviderHttp {
    pub client: Client,
    store: Connection,
    shared_mangadex: Option<OnceCell<Connection>>,
}

impl ProviderHttp {
    pub fn new(library: Option<&Path>, mangadex_api: &str) -> Result<Self> {
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|e| NetworkError::Request(e.without_url()))?;
        Ok(Self {
            client,
            store: open_limits(library)?,
            shared_mangadex: (mangadex_api.trim_end_matches('/') == MANGADEX_API)
                .then(OnceCell::new),
        })
    }

    fn limits(&self, scope: &str) -> Result<&Connection> {
        let Some(shared) = self.shared_mangadex.as_ref().filter(|_| scope == MANGADEX) else {
            return Ok(&self.store);
        };
        if let Some(store) = shared.get() {
            return Ok(store);
        }
        // All CLI libraries and the desktop share the live MangaDex allowance. Open
        // this file only on a live MangaDex request, including its image-node reports.
        let dir = dirs::data_local_dir().ok_or_else(|| {
            NetworkError::Invalid("Could not locate the user's MangaDex rate-limit store.".into())
        })?;
        let path = dir
            .join("app.okuumanga.desktop")
            .join("provider-limits.sqlite");
        let store = open_limits(Some(&path))?;
        Ok(shared.get_or_init(|| store))
    }

    fn permit(&self, scope: &str, home: bool) -> Result<()> {
        loop {
            let tx =
                Transaction::new_unchecked(self.limits(scope)?, TransactionBehavior::Immediate)?;
            let (global, node, retry, reason): (i64, i64, i64, String) = tx.query_row(
                "SELECT next_request,next_home,retry_at,reason FROM provider_limits WHERE scope=?",
                [scope], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            ).optional()?.unwrap_or_default();
            let now = now_ms();
            if retry > now {
                return Err(NetworkError::Pause {
                    reason,
                    retry_at: Some(retry),
                    already_waiting: true,
                });
            }
            let next = if home { global.max(node) } else { global };
            let wait = next.saturating_sub(now);
            if wait <= 0 && scope == MANGADEX {
                tx.execute(
                    "INSERT INTO provider_limits(scope,next_request,next_home) VALUES(?,?,?)
                     ON CONFLICT(scope) DO UPDATE SET next_request=excluded.next_request,next_home=excluded.next_home",
                    params![scope, now + 200, if home { now + 1500 } else { node }],
                )?;
            }
            tx.commit()?;
            if wait <= 0 {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(wait.min(1500) as u64));
        }
    }

    fn cooldown(&self, scope: &str, reason: &str, retry: i64) -> Result<()> {
        self.limits(scope)?.execute(
            "INSERT INTO provider_limits(scope,retry_at,reason) VALUES(?,?,?)
             ON CONFLICT(scope) DO UPDATE SET retry_at=excluded.retry_at,reason=excluded.reason
             WHERE excluded.retry_at>=provider_limits.retry_at",
            params![scope, retry, reason],
        )?;
        Ok(())
    }

    pub fn send(&self, request: RequestBuilder, scope: &str, home: bool) -> Result<Response> {
        self.send_with_origin(request, scope, home, None)
    }

    /// Saved catalogs keep authenticated requests on their configured server through redirects.
    pub fn send_with_origin(
        &self,
        request: RequestBuilder,
        scope: &str,
        home: bool,
        allowed_origin: Option<&Url>,
    ) -> Result<Response> {
        let mut req = request
            .build()
            .map_err(|e| NetworkError::Request(e.without_url()))?;
        let by_origin = scope == req.url().origin().ascii_serialization();
        for hop in 0..=8 {
            if allowed_origin.is_some_and(|server| server.origin() != req.url().origin()) {
                return Err(NetworkError::Invalid(
                    "This catalog linked to a different server. Check its public server address."
                        .into(),
                ));
            }
            let origin = req.url().origin().ascii_serialization();
            let is_mangadex = req
                .url()
                .host_str()
                .is_some_and(|h| h == "mangadex.org" || h.ends_with(".mangadex.org"));
            let request_scope = if is_mangadex {
                MANGADEX
            } else if by_origin {
                &origin
            } else {
                scope
            };
            let at_home = (home && hop == 0)
                || (is_mangadex && req.url().path().starts_with("/at-home/server/"));
            self.permit(request_scope, at_home)?;
            let method = req.method().clone();
            let mut headers = req.headers().clone();
            let response = self
                .client
                .execute(req)
                .map_err(|e| NetworkError::Request(e.without_url()))?;
            let status = response.status();
            if status.is_redirection() && method == Method::GET {
                let next = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|h| h.to_str().ok())
                    .and_then(|h| response.url().join(h).ok())
                    .ok_or_else(|| NetworkError::Invalid("Invalid provider redirect.".into()))?;
                let next = http_url(next.as_str())?;
                if next.origin() != response.url().origin() {
                    for name in [AUTHORIZATION, PROXY_AUTHORIZATION, COOKIE, HOST] {
                        headers.remove(name);
                    }
                }
                req = self
                    .client
                    .get(next)
                    .headers(headers)
                    .build()
                    .map_err(|e| NetworkError::Request(e.without_url()))?;
                continue;
            }
            let retry = retry_time(response.headers());
            if status == StatusCode::TOO_MANY_REQUESTS
                || matches!(status.as_u16(), 401 | 403)
                || (status == StatusCode::SERVICE_UNAVAILABLE && retry.is_some())
            {
                let mut body = String::new();
                let _ = response.take(8192).read_to_string(&mut body);
                let body = body.to_ascii_lowercase();
                let guest = ["guest", "anonymous", "unauthenticated"]
                    .iter()
                    .any(|s| body.contains(s));
                let quota = body.contains("quota")
                    || body.contains("daily")
                    || (guest && body.contains("limit"));
                if !quota && retry.is_none() && matches!(status.as_u16(), 401 | 403) {
                    return Err(NetworkError::Pause {
                        reason: format!(
                            "Provider denied access (HTTP {}). Check access before retrying.",
                            status.as_u16()
                        ),
                        retry_at: None,
                        already_waiting: false,
                    });
                }
                let reason = if quota {
                    "Guest chapter quota reached."
                } else if status == StatusCode::SERVICE_UNAVAILABLE {
                    "Provider temporarily unavailable."
                } else {
                    "Provider rate limit reached."
                };
                let now = now_ms();
                let retry_at = retry
                    .unwrap_or_else(|| now + if quota { 86_400_000 } else { 60_000 })
                    .max(now + 1000);
                self.cooldown(request_scope, reason, retry_at)?;
                return Err(NetworkError::Pause {
                    reason: reason.into(),
                    retry_at: Some(retry_at),
                    already_waiting: false,
                });
            }
            if response
                .headers()
                .get("x-ratelimit-remaining")
                .is_some_and(|h| h == "0")
                && let Some(at) = retry
            {
                self.cooldown(request_scope, "Provider rate limit reached.", at)?;
            }
            return Ok(response);
        }
        Err(NetworkError::Invalid("Too many provider redirects.".into()))
    }
}

fn open_limits(path: Option<&Path>) -> Result<Connection> {
    let store = match path {
        Some(path) => {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(parent)?;
            }
            Connection::open(path)?
        }
        None => Connection::open_in_memory()?,
    };
    store.busy_timeout(Duration::from_secs(5))?;
    store.execute_batch("CREATE TABLE IF NOT EXISTS provider_limits (
        scope TEXT PRIMARY KEY, next_request INTEGER NOT NULL DEFAULT 0, next_home INTEGER NOT NULL DEFAULT 0,
        retry_at INTEGER NOT NULL DEFAULT 0, reason TEXT NOT NULL DEFAULT '')")?;
    Ok(store)
}

fn retry_time(headers: &HeaderMap) -> Option<i64> {
    let standard = headers
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            if let Ok(s) = v.parse::<u64>() {
                return Some(
                    now_ms()
                        .saturating_add(i64::try_from(s.saturating_mul(1000)).unwrap_or(i64::MAX)),
                );
            }
            let d = httpdate::parse_http_date(v)
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?;
            i64::try_from(d.as_millis()).ok()
        });
    let provider = headers
        .get("x-ratelimit-retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok())
        .map(|s| s.saturating_mul(1000));
    standard.into_iter().chain(provider).max()
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn retry_headers_honor_http_date_and_the_later_provider_reset() {
        let mut headers = HeaderMap::new();
        headers.insert(
            RETRY_AFTER,
            HeaderValue::from_static("Thu, 01 Jan 1970 00:00:15 GMT"),
        );
        assert_eq!(retry_time(&headers), Some(15_000));
        headers.insert("x-ratelimit-retry-after", HeaderValue::from_static("20"));
        assert_eq!(retry_time(&headers), Some(20_000));
        headers.remove(RETRY_AFTER);
        assert_eq!(retry_time(&headers), Some(20_000));
    }

    #[test]
    fn metadata_and_download_clients_share_slots_and_cooldowns() {
        let temp = tempfile::tempdir().unwrap();
        let one =
            ProviderHttp::new(Some(&temp.path().join("one/library.sqlite")), MANGADEX_API).unwrap();
        let other =
            ProviderHttp::new(Some(&temp.path().join("two/library.sqlite")), MANGADEX_API).unwrap();
        let shared = temp.path().join("user/provider-limits.sqlite");
        for client in [&one, &other] {
            client
                .shared_mangadex
                .as_ref()
                .unwrap()
                .set(open_limits(Some(&shared)).unwrap())
                .unwrap();
        }
        one.permit(MANGADEX, true).unwrap();
        let (next, home): (i64, i64) = other
            .limits(MANGADEX)
            .unwrap()
            .query_row(
                "SELECT next_request,next_home FROM provider_limits WHERE scope='mangadex'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(home - next, 1300);
        other.permit(MANGADEX, false).unwrap();
        assert!(now_ms() >= next);
        let deadline = now_ms() + 60_000;
        one.cooldown(MANGADEX, "Guest quota", deadline).unwrap();
        assert!(
            matches!(other.permit(MANGADEX, false), Err(NetworkError::Pause { retry_at: Some(at), already_waiting: true, .. }) if at == deadline)
        );
        other.permit("http://independent-feed", false).unwrap();
    }
}
