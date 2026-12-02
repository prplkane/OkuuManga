use super::*;
use crate::providers::document;
use okuu_metadata::network::MANGADEX;
use reqwest::Url;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

mod covers;
mod store;
pub(super) fn init(db: &Connection) -> rusqlite::Result<()> {
    store::initialize(db)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeriesCard {
    pub id: Uuid,
    pub title: String,
    pub cover_url: Option<String>,
    pub authors: Vec<String>,
    pub languages: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edition {
    pub id: Uuid,
    pub chapter: Option<String>,
    pub volume: Option<String>,
    pub title: Option<String>,
    pub edition: String,
    pub group_key: String,
    pub external: bool,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub on_reader: bool,
    #[serde(default)]
    pub possible_local: bool,
    #[serde(default)]
    pub is_new: bool,
    #[serde(default)]
    pub preferred: bool,
}
#[derive(Debug, Serialize)]
pub struct SeriesFeed {
    pub series: SeriesCard,
    pub language: String,
    pub saved: bool,
    pub checked_at: i64,
    pub last_reader: Option<String>,
    pub releases: Vec<Edition>,
}
#[derive(Debug, Serialize)]
pub struct SavedSeries {
    pub series: SeriesCard,
    pub language: String,
}

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value[name]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}
fn record_id(value: &Value) -> Result<Uuid> {
    field(value, "id")
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| invalid("MangaDex returned a record without a valid ID."))
}
fn language_ok(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 16
        && code.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}
fn series_card(data: &Value) -> Result<SeriesCard> {
    let id = record_id(data)?;
    let attr = &data["attributes"];
    let local = &attr["title"];
    let title = field(local, "en")
        .or_else(|| local.as_object()?.values().find_map(Value::as_str))
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| invalid("MangaDex returned a series without a title."))?
        .to_owned();
    let cover_url = data["relationships"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["type"] == "cover_art")
        .filter_map(|r| field(&r["attributes"], "fileName"))
        .find(|n| {
            n.len() <= 150
                && n.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_'))
                && !n.contains("..")
        })
        .map(|n| format!("https://uploads.mangadex.org/covers/{id}/{n}.256.jpg"));
    let mut languages: Vec<_> = attr["availableTranslatedLanguages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| language_ok(s))
        .map(str::to_owned)
        .collect();
    languages.sort();
    languages.dedup();
    if languages.is_empty() {
        languages.push(
            field(attr, "originalLanguage")
                .filter(|s| language_ok(s))
                .unwrap_or("en")
                .to_owned(),
        );
    }
    let writers = okuu_metadata::providers::mangadex_credits(data, "author");
    let artists = okuu_metadata::providers::mangadex_credits(data, "artist");
    let authors =
        okuu_metadata::author::author_names(writers.iter().chain(&artists).map(String::as_str));
    Ok(SeriesCard {
        id,
        title,
        cover_url,
        authors,
        languages,
    })
}
fn series_link(text: &str) -> Result<Option<Uuid>> {
    if let Ok(id) = Uuid::parse_str(text) {
        return Ok(Some(id));
    }
    if !text.contains("://") {
        return Ok(None);
    }
    let parsed =
        Url::parse(text).map_err(|_| invalid("Enter a MangaDex series link or a title."))?;
    let mut parts = parsed
        .path_segments()
        .ok_or_else(|| invalid("Enter a MangaDex series link."))?;
    if !matches!(parsed.scheme(), "https" | "http")
        || !matches!(parsed.host_str(), Some("mangadex.org" | "www.mangadex.org"))
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parts.next() != Some("title")
    {
        return Err(invalid(
            "Use a mangadex.org/title series link. Chapter links go in Add a chapter.",
        ));
    }
    parts
        .next()
        .and_then(|s| Uuid::parse_str(s).ok())
        .map(Some)
        .ok_or_else(|| invalid("That series link is missing its MangaDex ID."))
}
fn normalized_index(value: &str) -> String {
    value
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 0.)
        .map(|n| n.to_string())
        .unwrap_or_else(|| value.to_lowercase())
}
fn edition(data: &Value, series: Uuid, language: &str) -> Result<Edition> {
    let id = record_id(data)?;
    let attr = &data["attributes"];
    let related = data["relationships"]
        .as_array()
        .ok_or_else(|| invalid("A chapter has no series relationship."))?;
    if field(attr, "translatedLanguage") != Some(language)
        || !related.iter().any(|r| {
            r["type"] == "manga"
                && r["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) == Some(series)
        })
    {
        return Err(invalid(
            "The provider returned a different language or series. Refresh the chapter list.",
        ));
    }
    let chapter = field(attr, "chapter").map(str::to_owned);
    let volume = field(attr, "volume").map(str::to_owned);
    let group_key = match &chapter {
        Some(ch) => serde_json::to_string(&(
            volume.as_deref().map(normalized_index),
            normalized_index(ch),
        ))?,
        None => id.to_string(),
    };
    let groups: Vec<_> = related
        .iter()
        .filter(|r| r["type"] == "scanlation_group")
        .filter_map(|r| field(&r["attributes"], "name"))
        .collect();
    let byline = if groups.is_empty() {
        related
            .iter()
            .filter(|r| r["type"] == "user")
            .find_map(|r| field(&r["attributes"], "username"))
            .map(|name| format!("Uploaded by {name}"))
            .unwrap_or_else(|| "Release".to_owned())
    } else {
        groups.join(", ")
    };
    Ok(Edition {
        id,
        chapter,
        volume,
        title: field(attr, "title").map(str::to_owned),
        edition: format!("{byline} · {}", &id.to_string()[..8]),
        group_key,
        external: field(attr, "externalUrl").is_some(),
        state: None,
        on_reader: false,
        possible_local: false,
        is_new: false,
        preferred: false,
    })
}

impl Queue {
    fn discovery_json(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let api = self.endpoints.mangadex.trim_end_matches('/');
        let req = self.http.client.get(format!("{api}/{path}")).query(query);
        Ok(serde_json::from_slice(&document(
            self.http.send(req, MANGADEX, false)?,
        )?)?)
    }
    fn series_card(&self, id: Uuid) -> Result<SeriesCard> {
        let v = self.discovery_json(
            &format!("manga/{id}"),
            &[
                ("includes[]", "author"),
                ("includes[]", "artist"),
                ("includes[]", "cover_art"),
            ],
        )?;
        let card = series_card(&v["data"])?;
        if card.id != id {
            return Err(invalid("MangaDex returned a different series."));
        }
        Ok(card)
    }
    pub fn search_series(&self, input: &str) -> Result<Vec<SeriesCard>> {
        let input = input.trim();
        if input.is_empty() || input.len() > 1024 {
            return Err(invalid("Enter a title or MangaDex series link."));
        }
        if let Some(id) = series_link(input)? {
            return Ok(vec![self.series_card(id)?]);
        }
        let v = self.discovery_json(
            "manga",
            &[
                ("title", input),
                ("limit", "16"),
                ("includes[]", "author"),
                ("includes[]", "artist"),
                ("includes[]", "cover_art"),
            ],
        )?;
        v["data"]
            .as_array()
            .ok_or_else(|| invalid("MangaDex returned no search results list."))?
            .iter()
            .map(series_card)
            .collect()
    }

    pub fn refresh_series(&self, id: Uuid, language: &str) -> Result<SeriesFeed> {
        if !language_ok(language) {
            return Err(invalid("Choose a valid chapter language."));
        }
        let started = now_ms();
        let card = self.series_card(id)?;
        let mut offset = 0usize;
        let mut releases = Vec::new();
        let mut seen = BTreeSet::new();
        loop {
            let start = offset.to_string();
            let v = self.discovery_json(
                &format!("manga/{id}/feed"),
                &[
                    ("translatedLanguage[]", language),
                    ("order[volume]", "asc"),
                    ("order[chapter]", "asc"),
                    ("includes[]", "scanlation_group"),
                    ("includes[]", "user"),
                    ("limit", "100"),
                    ("offset", &start),
                ],
            )?;
            let data = v["data"]
                .as_array()
                .ok_or_else(|| invalid("MangaDex returned no chapter list."))?;
            let total = v["total"]
                .as_u64()
                .ok_or_else(|| invalid("MangaDex omitted the chapter count."))?;
            if v["offset"].as_u64() != Some(offset as u64) {
                return Err(invalid(
                    "MangaDex returned an unexpected chapter page. Check again.",
                ));
            }
            for record in data {
                let release = edition(record, id, language)?;
                if !seen.insert(release.id) {
                    return Err(invalid(
                        "The chapter feed changed during the check. Check again.",
                    ));
                }
                releases.push(release);
            }
            offset += data.len();
            if offset as u64 >= total {
                break;
            }
            if data.is_empty() || offset >= 10_000 {
                return Err(invalid(
                    "MangaDex could not return the entire language feed. The previous list is still available.",
                ));
            }
        }
        let mut labels = BTreeMap::new();
        for release in &releases {
            *labels
                .entry((release.group_key.clone(), release.edition.clone()))
                .or_insert(0) += 1;
        }
        for release in &mut releases {
            if labels[&(release.group_key.clone(), release.edition.clone())] > 1 {
                let by = release
                    .edition
                    .rsplit_once(" · ")
                    .map(|(by, _)| by)
                    .unwrap_or("Release");
                release.edition = format!("{by} · {}", release.id);
            }
        }
        self.store_feed(&card, language, &releases, started)?;
        self.cached_series(id, language)?
            .ok_or_else(|| invalid("Could not reopen the chapter list."))
    }
}
