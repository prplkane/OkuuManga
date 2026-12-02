use super::*;
use crate::providers::{scope, status_ok};
use okuu_converter::archive::{MAX_ENTRY_BYTES, MAX_TOTAL_BYTES};
use okuu_metadata::network::MANGADEX;
use reqwest::{
    StatusCode,
    blocking::Response,
    header::{
        ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, DATE, ETAG, IF_RANGE,
        LAST_MODIFIED, RANGE,
    },
};
use std::{
    io::{Seek, SeekFrom, Write},
    time::{Duration, Instant},
};

const CHECKPOINT: u64 = 64 * 1024;

struct Prefix {
    bytes: u64,
    hash: Sha256,
    validator: Option<String>,
    effective: Option<String>,
    total: Option<u64>,
}
impl Prefix {
    fn empty() -> Self {
        Self {
            bytes: 0,
            hash: Sha256::new(),
            validator: None,
            effective: None,
            total: None,
        }
    }
    fn load(path: &Path, part: &Part) -> Result<Self> {
        if part.saved == 0 || !regular(path)? {
            return Ok(Self::empty());
        }
        let file = File::open(path)?;
        if file.metadata()?.len() < part.saved {
            return Ok(Self::empty());
        }
        let mut hash = Sha256::new();
        io::copy(&mut file.take(part.saved), &mut hash)?;
        if part.digest.as_deref() != Some(&format!("{:x}", hash.clone().finalize())) {
            return Ok(Self::empty());
        }
        Ok(Self {
            bytes: part.saved,
            hash,
            validator: part.validator.clone(),
            effective: part.effective_url.clone(),
            total: part.total,
        })
    }
    fn can_resume(&self) -> bool {
        self.bytes > 0 && self.validator.is_some() && self.effective.is_some()
    }
}
fn range_validator(response: &Response) -> Option<String> {
    let headers = response.headers();
    if let Some(tag) = headers.get(ETAG) {
        let tag = tag.to_str().ok()?;
        let inner = tag.strip_prefix('"')?.strip_suffix('"')?;
        return inner
            .bytes()
            .all(|b| b == 0x21 || (0x23..=0x7e).contains(&b))
            .then(|| tag.to_owned());
    }
    // RFC 9110 §8.8.2.2 permits a sufficiently old Last-Modified value as a strong validator.
    let modified = headers.get(LAST_MODIFIED)?.to_str().ok()?;
    let date = httpdate::parse_http_date(headers.get(DATE)?.to_str().ok()?).ok()?;
    let age = date
        .duration_since(httpdate::parse_http_date(modified).ok()?)
        .ok()?;
    (age >= Duration::from_secs(60)).then(|| modified.to_owned())
}

fn validator_changed(response: &Response, saved: &str) -> bool {
    let header = if saved.starts_with('"') {
        ETAG
    } else {
        LAST_MODIFIED
    };
    response
        .headers()
        .get(header)
        .is_some_and(|actual| actual.as_bytes() != saved.as_bytes())
}

struct ByteRange {
    start: u64,
    end: u64,
    total: u64,
}
fn byte_range(r: &Response) -> Option<ByteRange> {
    let text = r
        .headers()
        .get(CONTENT_RANGE)?
        .to_str()
        .ok()?
        .strip_prefix("bytes ")?;
    let (slice, total) = text.split_once('/')?;
    let (start, end) = slice.split_once('-')?;
    let range = ByteRange {
        start: start.parse().ok()?,
        end: end.parse().ok()?,
        total: total.parse().ok()?,
    };
    (range.start <= range.end && range.end < range.total).then_some(range)
}
#[derive(Default)]
struct Metrics {
    cached: bool,
    received: u64,
}
enum Next {
    Complete,
    More,
    Restart,
}

impl Queue {
    pub(super) fn fetch_part(
        &self,
        id: &str,
        source: &Source,
        part: &Part,
        work: &Path,
    ) -> Result<()> {
        let path = part_path(work, part.number);
        regular(&path)?;
        let access = match source {
            Source::SavedCatalog { catalog, .. } => Some(self.catalog_access(*catalog)?),
            _ => None,
        };
        let url = match &access {
            Some(connection) => connection.url(&part.url)?,
            None => http_url(&part.url)?,
        };
        let md = matches!(source, Source::MangaDex { .. });
        let other: u64 = self.db.query_row(
            "SELECT coalesce(sum(saved),0) FROM download_parts WHERE job=? AND number<>?",
            params![id, part.number],
            |r| r.get(0),
        )?;
        let limit = MAX_TOTAL_BYTES.saturating_sub(other).min(if md {
            MAX_ENTRY_BYTES
        } else {
            MAX_TOTAL_BYTES
        });
        let mut prefix = Prefix::load(&path, part)?;
        if prefix.total == Some(prefix.bytes) && prefix.bytes > 0 && prefix.bytes <= limit {
            OpenOptions::new()
                .write(true)
                .open(&path)?
                .set_len(prefix.bytes)?;
            self.verify_part(id, part.number, &path, md)?;
        } else {
            loop {
                let mut request = self
                    .http
                    .client
                    .get(url.clone())
                    .header(ACCEPT_ENCODING, "identity");
                if let Some(connection) = &access {
                    request = connection.authorize(request)?;
                }
                if prefix.can_resume() {
                    request = request
                        .header(RANGE, format!("bytes={}-", prefix.bytes))
                        .header(IF_RANGE, prefix.validator.as_deref().unwrap());
                }
                let start = Instant::now();
                let mut stats = Metrics::default();
                let result = self
                    .http
                    .send_with_origin(
                        request,
                        &scope(source, &url),
                        false,
                        access.as_ref().map(|c| &c.root),
                    )
                    .map_err(Error::from)
                    .and_then(|response| {
                        stats.cached = response
                            .headers()
                            .get("x-cache")
                            .and_then(|h| h.to_str().ok())
                            .is_some_and(|s| s.starts_with("HIT"));
                        self.receive(
                            id,
                            part.number,
                            &path,
                            response,
                            &mut prefix,
                            limit,
                            &mut stats,
                        )
                    });
                let duration = start.elapsed().as_millis() as u64;
                let result = result.and_then(|next| {
                    if matches!(next, Next::Complete) {
                        self.verify_part(id, part.number, &path, md)?;
                    }
                    Ok(next)
                });
                let blocked_locally = matches!(
                    result,
                    Err(Error::Network(NetworkError::Pause {
                        already_waiting: true,
                        ..
                    }))
                );
                if md
                    && !blocked_locally
                    && url
                        .host_str()
                        .is_some_and(|h| h != "mangadex.org" && !h.ends_with(".mangadex.org"))
                {
                    let report = serde_json::json!({
                        "url": url.as_str(), "success": matches!(result, Ok(Next::Complete | Next::More)),
                        "bytes": stats.received, "cached": stats.cached, "duration": duration
                    });
                    self.db.execute(
                        "INSERT INTO download_reports(body) VALUES(?)",
                        [report.to_string()],
                    )?;
                    self.flush_reports()?;
                }
                match result? {
                    Next::Complete => break,
                    Next::More => continue,
                    Next::Restart => {
                        prefix = Prefix::empty();
                    }
                }
            }
        }
        self.db.execute(
            "UPDATE download_parts SET done=1,total=saved WHERE job=? AND number=?",
            params![id, part.number],
        )?;
        Ok(())
    }

    fn verify_part(&self, id: &str, number: usize, path: &Path, page: bool) -> Result<()> {
        if let Err(err) = self.validate_part(path, page) {
            self.db.execute(
                "UPDATE download_parts SET saved=0,total=NULL,digest=NULL,validator=NULL,effective_url=NULL WHERE job=? AND number=?",
                params![id, number],
            )?;
            return Err(err);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn receive(
        &self,
        id: &str,
        number: usize,
        path: &Path,
        mut response: Response,
        prefix: &mut Prefix,
        limit: u64,
        stats: &mut Metrics,
    ) -> Result<Next> {
        let ranged = prefix.can_resume();
        if response.status() == StatusCode::RANGE_NOT_SATISFIABLE && ranged {
            return Ok(Next::Restart);
        }
        status_ok(&response)?;
        if response
            .headers()
            .get(CONTENT_ENCODING)
            .is_some_and(|v| v != "identity")
        {
            return Err(invalid(
                "Provider returned a non-identity encoding for a download.",
            ));
        }
        let length = response
            .headers()
            .get(CONTENT_LENGTH)
            .map(|h| {
                h.to_str()
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok())
                    .ok_or_else(|| invalid("Invalid Content-Length."))
            })
            .transpose()?;
        let effective = response.url().as_str();
        // The final address can contain a personal OPDS key or a signed acquisition URL.
        let effective_hash = format!("{:x}", Sha256::digest(effective.as_bytes()));
        let end = match response.status() {
            StatusCode::PARTIAL_CONTENT if ranged => {
                let Some(span) = byte_range(&response) else {
                    return Ok(Next::Restart);
                };
                if span.start != prefix.bytes
                    || prefix.total.is_some_and(|v| v != span.total)
                    || !(prefix.effective.as_deref() == Some(&effective_hash)
                        || prefix.effective.as_deref() == Some(effective))
                    || prefix
                        .validator
                        .as_deref()
                        .is_some_and(|v| validator_changed(&response, v))
                    || length.is_some_and(|n| n != span.end - span.start + 1)
                {
                    return Ok(Next::Restart);
                }
                prefix.total = Some(span.total);
                Some(span.end + 1)
            }
            StatusCode::OK => {
                *prefix = Prefix::empty();
                prefix.validator = range_validator(&response);
                prefix.effective = Some(effective_hash);
                prefix.total = length;
                // Reset the receipt before truncating. An old tail can never become a new prefix.
                self.checkpoint(id, number, prefix)?;
                length
            }
            _ => return Err(invalid("Unexpected response to the file download.")),
        };
        if prefix.total.is_some_and(|n| n > limit) {
            return Err(invalid("Download exceeds the library archive limits."));
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.set_len(prefix.bytes)?;
        file.seek(SeekFrom::Start(prefix.bytes))?;
        let mut saved = prefix.bytes;
        let mut buf = [0; 32 * 1024];
        loop {
            let chunk = (CHECKPOINT - (prefix.bytes - saved)).min(buf.len() as u64) as usize;
            let n = match response.read(&mut buf[..chunk]) {
                Ok(n) => n,
                Err(_) => {
                    file.sync_data()?;
                    self.checkpoint(id, number, prefix)?;
                    return Err(Error::Interrupted(
                        "Connection closed before the file was complete.".into(),
                    ));
                }
            };
            if n == 0 {
                break;
            }
            stats.received += n as u64;
            let next = prefix.bytes + n as u64;
            if next > limit || end.is_some_and(|e| next > e) {
                return Err(invalid(
                    "Response exceeded its declared range or the library limit.",
                ));
            }
            file.write_all(&buf[..n])?;
            prefix.hash.update(&buf[..n]);
            prefix.bytes = next;
            if prefix.bytes - saved >= CHECKPOINT {
                file.sync_data()?;
                self.checkpoint(id, number, prefix)?;
                saved = prefix.bytes;
            }
        }
        file.sync_all()?;
        self.checkpoint(id, number, prefix)?;
        if end.is_some_and(|n| n != prefix.bytes) {
            return Err(Error::Interrupted(
                "Incomplete HTTP response. Saved progress is available.".into(),
            ));
        }
        if prefix.bytes == 0 {
            return Err(invalid("Provider returned an empty file."));
        }
        Ok(if prefix.total.is_some_and(|n| prefix.bytes < n) {
            Next::More
        } else {
            Next::Complete
        })
    }

    fn checkpoint(&self, id: &str, number: usize, prefix: &Prefix) -> Result<()> {
        self.db.execute("UPDATE download_parts SET saved=?,total=?,validator=?,effective_url=?,digest=?,done=0 WHERE job=? AND number=?",
            params![prefix.bytes,prefix.total,prefix.validator,prefix.effective,format!("{:x}",prefix.hash.clone().finalize()),id,number])?;
        Ok(())
    }

    pub(super) fn flush_reports(&self) -> Result<()> {
        let reports = self
            .db
            .prepare("SELECT id,body FROM download_reports ORDER BY id")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, body) in reports {
            let request = self
                .http
                .client
                .post(&self.endpoints.reports)
                .header("content-type", "application/json")
                .body(body);
            let Ok(response) = self.http.send(request, MANGADEX, false) else {
                break;
            };
            if !response.status().is_success() {
                break;
            }
            self.db
                .execute("DELETE FROM download_reports WHERE id=?", [id])?;
        }
        Ok(())
    }
}
