use super::*;
use crate::providers::{document, parse_catalog};
use reqwest::{Url, blocking::RequestBuilder, header::HeaderValue};
use rusqlite::TransactionBehavior;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CatalogProvider {
    Komga,
    Kavita,
}

#[derive(Serialize)]
pub struct SavedCatalog {
    pub id: String,
    pub name: String,
    pub provider: CatalogProvider,
    pub address: String,
}

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS saved_catalogs(
        id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, provider TEXT NOT NULL,
        address TEXT NOT NULL, credential TEXT);
        CREATE TABLE IF NOT EXISTS catalog_items(
        catalog TEXT NOT NULL REFERENCES saved_catalogs(id) ON DELETE CASCADE, locator TEXT NOT NULL,
        title TEXT NOT NULL, authors TEXT NOT NULL, PRIMARY KEY(catalog,locator));
        CREATE TABLE IF NOT EXISTS retired_catalog_keys(id TEXT PRIMARY KEY);")?;
    Ok(())
}

impl CatalogProvider {
    fn label(self) -> &'static str {
        match self {
            Self::Komga => "komga",
            Self::Kavita => "kavita",
        }
    }
}

fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SavedCatalog> {
    let provider: String = row.get(2)?;
    let provider = match provider.as_str() {
        "komga" => CatalogProvider::Komga,
        "kavita" => CatalogProvider::Kavita,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(SavedCatalog {
        id: row.get(0)?,
        name: row.get(1)?,
        provider,
        address: row.get(3)?,
    })
}

fn vault(id: &str) -> Result<keyring::Entry> {
    keyring::Entry::new("OkuuManga.Discover", id)
        .map_err(|_| invalid("The system credential store is unavailable."))
}

fn forget_key(id: &str) -> Result<()> {
    match vault(id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(invalid(
            "Unlock the system credential store to remove the old catalog key.",
        )),
    }
}

/// Keep the reverse-proxy prefix. A copied Kavita OPDS URL contains its user's key.
fn endpoint(provider: CatalogProvider, input: &str, key: &str) -> Result<(Url, String)> {
    let mut url = http_url(input.trim())?;
    if url.query().is_some() || url.fragment().is_some() {
        return Err(invalid(
            "Enter the server or OPDS root address without a query or fragment.",
        ));
    }
    let path = url.path().trim_end_matches('/');
    let lower_path = path.to_ascii_lowercase();
    let mut key = key.trim().to_owned();
    let root = match provider {
        CatalogProvider::Komga if lower_path.ends_with("/opds/v1.2/catalog") => path.to_owned(),
        CatalogProvider::Komga if lower_path.contains("/opds/") => {
            return Err(invalid(
                "Use the Komga server address or its OPDS v1.2 catalog URL.",
            ));
        }
        CatalogProvider::Komga => format!("{path}/opds/v1.2/catalog"),
        CatalogProvider::Kavita => {
            if let Some(index) = lower_path.rfind("/api/opds/") {
                let prefix = &path[..index];
                let embedded = &path[index + "/api/opds/".len()..];
                if embedded.contains('/') {
                    return Err(invalid(
                        "Copy the root OPDS URL from Kavita's account settings.",
                    ));
                }
                if key.is_empty() {
                    key = percent_encoding::percent_decode_str(embedded)
                        .decode_utf8()
                        .map_err(|_| invalid("Invalid key in the Kavita OPDS URL."))?
                        .into_owned();
                }
                format!("{prefix}/api/opds")
            } else if lower_path.ends_with("/api/opds") {
                path.to_owned()
            } else {
                format!("{path}/api/opds")
            }
        }
    };
    if key.len() > 512 || key.chars().any(char::is_control) {
        return Err(invalid("Enter the catalog's API key on one line."));
    }
    if !key.is_empty()
        && root
            .split('/')
            .any(|segment| percent_encoding::percent_decode_str(segment).decode_utf8_lossy() == key)
    {
        return Err(invalid(
            "Enter the server address and its key in their respective fields.",
        ));
    }
    url.set_path(&root);
    Ok((url, key))
}

pub(super) struct Access {
    provider: CatalogProvider,
    pub root: Url,
    key: Option<String>,
}

impl Access {
    fn locator(&self, url: &Url) -> Option<String> {
        if url.origin() != self.root.origin() {
            return None;
        }
        let mut url = url.clone();
        url.set_fragment(None);
        let locator = match self.provider {
            CatalogProvider::Komga => url
                .as_str()
                .strip_prefix(&self.root.origin().ascii_serialization())?,
            CatalogProvider::Kavita => url.as_str().strip_prefix(self.root.as_str())?,
        };
        if !(locator.is_empty() || locator.starts_with(['/', '?']))
            || locator.starts_with("//")
            || self.key.as_ref().is_some_and(|key| {
                locator.contains(key)
                    || percent_encoding::percent_decode_str(locator)
                        .decode_utf8_lossy()
                        .contains(key)
            })
        {
            return None;
        }
        Some(locator.into())
    }

    pub fn url(&self, locator: &str) -> Result<Url> {
        if locator.is_empty() {
            return Ok(self.root.clone());
        }
        let address = match self.provider {
            CatalogProvider::Komga => {
                format!("{}{locator}", self.root.origin().ascii_serialization())
            }
            CatalogProvider::Kavita => format!("{}{locator}", self.root),
        };
        let url = http_url(&address)?;
        if self.locator(&url).as_deref() != Some(locator) {
            return Err(invalid("Select a link in this saved catalog."));
        }
        Ok(url)
    }

    pub fn authorize(&self, request: RequestBuilder) -> Result<RequestBuilder> {
        if self.provider == CatalogProvider::Komga
            && let Some(key) = &self.key
        {
            let mut header =
                HeaderValue::from_str(key).map_err(|_| invalid("Invalid Komga API key."))?;
            header.set_sensitive(true);
            return Ok(request.header("X-API-Key", header));
        }
        Ok(request)
    }
}

impl Queue {
    pub fn saved_catalogs(&self) -> Result<Vec<SavedCatalog>> {
        self.clear_retired_keys()?;
        let mut query = self.db.prepare(
            "SELECT id,name,provider,address FROM saved_catalogs ORDER BY name COLLATE NOCASE,id",
        )?;
        Ok(query
            .query_map([], from_row)?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn clear_retired_keys(&self) -> Result<()> {
        let ids = self
            .db
            .prepare("SELECT id FROM retired_catalog_keys")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            if forget_key(&id).is_ok() {
                self.db
                    .execute("DELETE FROM retired_catalog_keys WHERE id=?", [id])?;
            }
        }
        Ok(())
    }

    pub fn save_catalog(
        &self,
        id: Option<Uuid>,
        name: &str,
        provider: CatalogProvider,
        address: &str,
        key: &str,
    ) -> Result<SavedCatalog> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err(invalid(
                "Choose a catalog name of 1 to 80 characters on one line.",
            ));
        }
        let (address, key) = endpoint(provider, address, key)?;
        let editing = id.is_some();
        let id = id.unwrap_or_else(Uuid::new_v4).to_string();
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let mut old_key: Option<String> = None;
        if editing {
            let old = tx
                .query_row(
                    "SELECT provider,address,credential FROM saved_catalogs WHERE id=?",
                    [&id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| invalid("This saved catalog was removed."))?;
            if old.0 != provider.label() || old.1 != address.as_str() {
                return Err(invalid("Add a new catalog to use a different server."));
            }
            old_key = old.2;
        }
        if provider == CatalogProvider::Kavita && key.is_empty() && old_key.is_none() {
            return Err(invalid(
                "Paste your personal Kavita OPDS URL or enter its Auth Key.",
            ));
        }
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM saved_catalogs WHERE name=? AND id<>?)",
            params![name, id],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(invalid("A catalog already uses that name."));
        }
        let new_key = (!key.is_empty()).then(|| Uuid::new_v4().to_string());
        tx.execute(
            "INSERT INTO saved_catalogs(id,name,provider,address,credential) VALUES(?1,?2,?3,?4,?5)
            ON CONFLICT(id) DO UPDATE SET name=excluded.name, credential=excluded.credential",
            params![
                id,
                name,
                provider.label(),
                address.as_str(),
                new_key.as_ref().or(old_key.as_ref())
            ],
        )?;
        if let Some(new_id) = &new_key {
            if let Some(old_id) = &old_key {
                tx.execute("INSERT INTO retired_catalog_keys(id) VALUES(?)", [old_id])?;
            }
            vault(new_id)?.set_password(&key).map_err(|_| {
                invalid("Unlock your system credential store and save the catalog again.")
            })?;
        }
        if let Err(error) = tx.commit() {
            if let Some(key_id) = new_key {
                let _ = forget_key(&key_id);
            }
            return Err(error.into());
        }
        self.clear_retired_keys()?;
        Ok(SavedCatalog {
            id,
            name: name.into(),
            provider,
            address: address.to_string(),
        })
    }

    pub fn remove_catalog(&self, id: Uuid) -> Result<()> {
        let id = id.to_string();
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM download_jobs WHERE json_extract(source,'$.catalog')=?
                        AND state IN ('queued','downloading'))",
            [&id],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(invalid(
                "A chapter from this catalog is downloading. Remove the connection after it finishes.",
            ));
        }
        tx.execute("INSERT OR IGNORE INTO retired_catalog_keys(id) SELECT credential FROM saved_catalogs WHERE id=? AND credential IS NOT NULL", [&id])?;
        tx.execute("DELETE FROM saved_catalogs WHERE id=?", [&id])?;
        tx.execute("UPDATE download_jobs SET state='failed',retry_at=NULL,reason='The saved catalog was removed. Open a catalog to add this chapter again.'
            WHERE json_extract(source,'$.catalog')=? AND state<>'complete'", [&id])?;
        tx.commit()?;
        self.clear_retired_keys()
    }

    pub(super) fn catalog_access(&self, id: Uuid) -> Result<Access> {
        let (saved, credential) = self
            .db
            .query_row(
                "SELECT id,name,provider,address,credential FROM saved_catalogs WHERE id=?",
                [id.to_string()],
                |r| Ok((from_row(r)?, r.get::<_, Option<String>>(4)?)),
            )
            .optional()?
            .ok_or_else(|| invalid("This saved catalog was removed."))?;
        let key = credential
            .map(|id| {
                vault(&id)?.get_password().map_err(|_| {
                    invalid("Unlock the system credential store or update this catalog's key.")
                })
            })
            .transpose()?;
        let mut root = http_url(&saved.address)?;
        if saved.provider == CatalogProvider::Kavita {
            root.path_segments_mut()
                .map_err(|_| invalid("Invalid Kavita server address."))?
                .push(
                    key.as_deref()
                        .ok_or_else(|| invalid("Update the Kavita Auth Key."))?,
                );
        }
        Ok(Access {
            provider: saved.provider,
            root,
            key,
        })
    }

    pub fn browse_catalog(&self, id: Uuid, locator: &str) -> Result<Vec<CatalogLink>> {
        let access = self.catalog_access(id)?;
        let url = access.url(locator)?;
        let response = self.http.send_with_origin(
            access.authorize(self.http.client.get(url))?,
            &access.root.origin().ascii_serialization(),
            false,
            Some(&access.root),
        )?;
        let base = response.url().clone();
        let links = parse_catalog(&document(response)?, &base)?;
        let mut out = Vec::new();
        let tx = self.db.unchecked_transaction()?;
        for mut link in links {
            let Some(locator) = access.locator(&http_url(&link.url)?) else {
                continue;
            };
            if link.kind == "catalog"
                && (link.id == "self"
                    || link.url == base.as_str()
                    || link.url == access.root.as_str())
            {
                continue;
            }
            if link.title.is_empty() {
                link.title = if link.kind == "archive" {
                    "Chapter"
                } else {
                    "Catalog"
                }
                .into();
            }
            if link.kind == "archive" {
                tx.execute("INSERT INTO catalog_items(catalog,locator,title,authors) VALUES(?,?,?,?)
                    ON CONFLICT(catalog,locator) DO UPDATE SET title=excluded.title,authors=excluded.authors",
                    params![id.to_string(),locator,link.title,serde_json::to_string(&link.authors)?])?;
            }
            link.id = locator.clone();
            link.url = locator;
            out.push(link);
        }
        tx.commit()?;
        Ok(out)
    }

    pub(super) fn catalog_item(&self, id: Uuid, item: &str) -> Result<(String, Vec<String>)> {
        let (title, authors): (String, String) = self
            .db
            .query_row(
                "SELECT title,authors FROM catalog_items WHERE catalog=? AND locator=?",
                params![id.to_string(), item],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| invalid("Reopen the saved catalog and select a chapter."))?;
        Ok((title, serde_json::from_str(&authors)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_opds_url_retains_proxy_prefix_and_separates_the_key() {
        let (address, key) = endpoint(
            CatalogProvider::Kavita,
            "https://books.example/House/API/OPDS/qa%2Dcredential/",
            "",
        )
        .unwrap();
        assert_eq!(address.as_str(), "https://books.example/House/api/opds");
        assert_eq!(key, "qa-credential");
        assert!(
            endpoint(
                CatalogProvider::Komga,
                "https://books.example/House/API/OPDS/test-key",
                ""
            )
            .is_err()
        );
        assert!(
            endpoint(
                CatalogProvider::Kavita,
                "https://books.example/api/opds/test-key/libraries",
                ""
            )
            .is_err()
        );
        assert!(
            endpoint(
                CatalogProvider::Komga,
                "https://books.example/opds/v2/catalog",
                ""
            )
            .is_err()
        );
    }

    #[test]
    fn saved_routes_round_trip_without_a_credential_and_stay_with_their_catalog() {
        let root = Url::parse("https://books.example/House/api/opds/qa-key").unwrap();
        let access = Access {
            provider: CatalogProvider::Kavita,
            root: root.clone(),
            key: Some("qa-key".into()),
        };
        let address =
            Url::parse("https://books.example/House/api/opds/qa-key/recent?page=2").unwrap();
        let stored = access.locator(&address).unwrap();
        assert_eq!(stored, "/recent?page=2");
        assert_eq!(access.url(&stored).unwrap(), address);
        assert_eq!(access.url("").unwrap(), root);
        assert!(
            access
                .locator(&Url::parse("https://elsewhere.example/recent").unwrap())
                .is_none()
        );
        assert!(access.url("/../another-account").is_err());
        assert!(access.url("/recent?apiKey=qa%2Dkey").is_err());
    }
}
