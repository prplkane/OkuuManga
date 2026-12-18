use std::collections::BTreeMap;
use std::time::Duration;

use crate::network::{MANGADEX, MANGADEX_API, NetworkError, ProviderHttp};
use okuu_core::ReadingDirection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

use crate::packer::VolumeBoundaryMap;

pub const ONLINE_LOOKUP_NOTICE: &str = "Looking up metadata online sends the cleaned candidate series title to AniList and MangaDex. Confirming a MangaDex match requests volume boundaries for that series ID and language.";

#[derive(Debug, Error)]
pub enum MetadataError {
    #[error(transparent)]
    Provider(#[from] NetworkError),
    #[error("Network request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Malformed metadata response: {0}")]
    Parse(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetadataCandidate {
    pub provider: String,
    pub external_id: String,
    pub display_title: String,
    pub title_english: Option<String>,
    pub title_romaji: Option<String>,
    pub title_native: Option<String>,
    pub authors: Vec<String>,
    pub synopsis: Option<String>,
    pub cover_url: Option<String>,
    pub total_volumes: Option<u32>,
    pub total_chapters: Option<u32>,
    pub suggested_direction: ReadingDirection,
    pub format_label: String,
    pub confidence_score: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum MatchProposal {
    /// Unambiguous exact/near-exact manga match safe to pre-select.
    HighConfidence(Box<MetadataCandidate>),
    /// Weak, ambiguous, sequel or spin-off match. The UI asks the reader to confirm first.
    NeedsConfirmation(Vec<MetadataCandidate>),
    NoMatch,
}

pub struct OnlineMetadataClient {
    http: ProviderHttp,
    anilist_url: String,
    mangadex_base_url: String,
}

impl OnlineMetadataClient {
    pub fn new() -> Result<Self, MetadataError> {
        Self::with_endpoints("https://graphql.anilist.co", MANGADEX_API)
    }

    pub fn for_library(path: &std::path::Path) -> Result<Self, MetadataError> {
        Self::build("https://graphql.anilist.co", MANGADEX_API, Some(path))
    }

    pub fn with_endpoints(
        anilist_url: impl Into<String>,
        mangadex_base_url: impl Into<String>,
    ) -> Result<Self, MetadataError> {
        Self::build(anilist_url, mangadex_base_url, None)
    }

    fn build(
        anilist_url: impl Into<String>,
        mangadex_base_url: impl Into<String>,
        path: Option<&std::path::Path>,
    ) -> Result<Self, MetadataError> {
        let mangadex_base_url = mangadex_base_url.into().trim_end_matches('/').to_owned();
        let http = ProviderHttp::new(path, &mangadex_base_url)?;
        Ok(Self {
            http,
            anilist_url: anilist_url.into(),
            mangadex_base_url,
        })
    }

    pub fn search_anilist(
        &self,
        query_title: &str,
    ) -> Result<Vec<MetadataCandidate>, MetadataError> {
        // Exclude `NOVEL` so a manga search never matches a light novel adaptation.
        let gql = r#"
        query ($search: String) {
          Page(page: 1, perPage: 5) {
            media(search: $search, type: MANGA, format_not: NOVEL) {
              id
              format
              countryOfOrigin
              volumes
              chapters
              description(asHtml: false)
              title { english romaji native }
              coverImage { extraLarge large }
              staff(perPage: 4) {
                nodes { name { full } }
              }
            }
          }
        }"#;

        let body = json!({
            "query": gql,
            "variables": { "search": query_title }
        });

        let raw = self
            .http
            .send(
                self.http
                    .client
                    .post(&self.anilist_url)
                    .timeout(Duration::from_secs(12))
                    .json(&body),
                "anilist",
                false,
            )?
            .error_for_status()?
            .text()?;

        parse_anilist_search_json(&raw, query_title)
    }

    pub fn search_mangadex(
        &self,
        query_title: &str,
    ) -> Result<Vec<MetadataCandidate>, MetadataError> {
        let url = format!("{}/manga", self.mangadex_base_url);
        let request = self
            .http
            .client
            .get(&url)
            .timeout(Duration::from_secs(12))
            .query(&[
                ("title", query_title),
                ("limit", "5"),
                ("includes[]", "author"),
                ("includes[]", "artist"),
                ("includes[]", "cover_art"),
            ]);
        let raw = self
            .http
            .send(request, MANGADEX, false)?
            .error_for_status()?
            .text()?;

        parse_mangadex_search_json(&raw, query_title)
    }

    /// Fetches exact chapter-to-volume boundaries from MangaDex `GET /manga/{id}/aggregate`
    /// (since AniList only returns total volume/chapter counts, not per-chapter volume maps).
    pub fn fetch_mangadex_volume_map(
        &self,
        mangadex_id: &str,
        language: &str,
    ) -> Result<VolumeBoundaryMap, MetadataError> {
        let url = format!("{}/manga/{mangadex_id}/aggregate", self.mangadex_base_url);
        let request = self
            .http
            .client
            .get(&url)
            .timeout(Duration::from_secs(12))
            .query(&[("translatedLanguage[]", language)]);
        let raw = self
            .http
            .send(request, MANGADEX, false)?
            .error_for_status()?
            .text()?;

        parse_mangadex_aggregate_json(&raw)
    }
}

/// Evaluates whether a list of ranked metadata candidates can be suggested with high confidence
/// or requires explicit reader confirmation (e.g. sequel/spin-off ambiguity or low similarity).
pub fn evaluate_match_proposal(mut candidates: Vec<MetadataCandidate>) -> MatchProposal {
    if candidates.is_empty() {
        return MatchProposal::NoMatch;
    }

    candidates.sort_by(|a, b| {
        b.confidence_score
            .partial_cmp(&a.confidence_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let best = &candidates[0];
    let runner_up_score = candidates.get(1).map(|c| c.confidence_score).unwrap_or(0.0);

    // Require both a title match of at least 0.90 and a 0.12 margin over any sequel or spin-off runner-up.
    if best.confidence_score >= 0.90 && (best.confidence_score - runner_up_score) >= 0.12 {
        MatchProposal::HighConfidence(Box::new(best.clone()))
    } else {
        MatchProposal::NeedsConfirmation(candidates)
    }
}

pub fn parse_anilist_search_json(
    raw_json: &str,
    query_title: &str,
) -> Result<Vec<MetadataCandidate>, MetadataError> {
    let root: Value =
        serde_json::from_str(raw_json).map_err(|e| MetadataError::Parse(e.to_string()))?;
    let media_arr = root
        .pointer("/data/Page/media")
        .and_then(Value::as_array)
        .ok_or_else(|| MetadataError::Parse("missing data.Page.media array".to_string()))?;

    let mut out = Vec::new();
    for item in media_arr {
        let format_label = item
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("MANGA")
            .to_string();
        if format_label.eq_ignore_ascii_case("NOVEL") {
            continue;
        }

        let id = item
            .get("id")
            .and_then(Value::as_i64)
            .unwrap_or_default()
            .to_string();
        let english = item
            .pointer("/title/english")
            .and_then(Value::as_str)
            .map(str::to_string);
        let romaji = item
            .pointer("/title/romaji")
            .and_then(Value::as_str)
            .map(str::to_string);
        let native = item
            .pointer("/title/native")
            .and_then(Value::as_str)
            .map(str::to_string);

        let display_title = english
            .clone()
            .or_else(|| romaji.clone())
            .or_else(|| native.clone())
            .unwrap_or_else(|| "Untitled".to_string());

        let country = item
            .get("countryOfOrigin")
            .and_then(Value::as_str)
            .unwrap_or("JP");
        let suggested_direction = if matches!(country, "KR" | "CN" | "TW") {
            ReadingDirection::Ltr
        } else {
            ReadingDirection::Rtl
        };

        let authors: Vec<String> = item
            .pointer("/staff/nodes")
            .and_then(Value::as_array)
            .map(|nodes| {
                nodes
                    .iter()
                    .filter_map(|n| n.pointer("/name/full").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let synopsis = item
            .get("description")
            .and_then(Value::as_str)
            .map(strip_html_tags_to_plain_text);

        let cover_url = item
            .pointer("/coverImage/extraLarge")
            .or_else(|| item.pointer("/coverImage/large"))
            .and_then(Value::as_str)
            .map(str::to_string);

        let score = best_title_similarity(
            query_title,
            &[english.as_deref(), romaji.as_deref(), native.as_deref()],
        );

        out.push(MetadataCandidate {
            provider: "anilist".to_string(),
            external_id: id,
            display_title,
            title_english: english,
            title_romaji: romaji,
            title_native: native,
            authors,
            synopsis,
            cover_url,
            total_volumes: item
                .get("volumes")
                .and_then(Value::as_u64)
                .map(|v| v as u32),
            total_chapters: item
                .get("chapters")
                .and_then(Value::as_u64)
                .map(|v| v as u32),
            suggested_direction,
            format_label,
            confidence_score: score,
        });
    }

    Ok(out)
}

pub fn mangadex_credits(record: &Value, role: &str) -> Vec<String> {
    crate::author::author_names(
        record["relationships"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["type"] == role)
            .filter_map(|r| r.pointer("/attributes/name").and_then(Value::as_str)),
    )
}

pub fn parse_mangadex_search_json(
    raw_json: &str,
    query_title: &str,
) -> Result<Vec<MetadataCandidate>, MetadataError> {
    let root: Value =
        serde_json::from_str(raw_json).map_err(|e| MetadataError::Parse(e.to_string()))?;
    let data = root
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| MetadataError::Parse("missing MangaDex data array".to_string()))?;

    let mut out = Vec::new();
    for item in data {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let attrs = item.get("attributes").unwrap_or(&Value::Null);

        let title_obj = attrs.get("title").and_then(Value::as_object);
        let english = title_obj
            .and_then(|o| o.get("en"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let romaji = title_obj
            .and_then(|o| o.get("ja-ro"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let native = title_obj
            .and_then(|o| o.get("ja").or_else(|| o.get("ko")))
            .and_then(Value::as_str)
            .map(str::to_string);

        let first_any = title_obj
            .and_then(|o| o.values().next())
            .and_then(Value::as_str)
            .map(str::to_string);

        let display_title = english
            .clone()
            .or_else(|| romaji.clone())
            .or(first_any)
            .unwrap_or_else(|| "Untitled".to_string());

        let orig_lang = attrs
            .get("originalLanguage")
            .and_then(Value::as_str)
            .unwrap_or("ja");
        let suggested_direction = if matches!(orig_lang, "ko" | "zh" | "zh-hk" | "en") {
            ReadingDirection::Ltr
        } else {
            ReadingDirection::Rtl
        };

        let writers = mangadex_credits(item, "author");
        let artists = mangadex_credits(item, "artist");
        let authors =
            crate::author::author_names(writers.iter().chain(&artists).map(String::as_str));
        let mut cover_file: Option<String> = None;
        if let Some(rels) = item.get("relationships").and_then(Value::as_array) {
            for rel in rels {
                if rel["type"] == "cover_art"
                    && let Some(fn_str) =
                        rel.pointer("/attributes/fileName").and_then(Value::as_str)
                {
                    cover_file = Some(fn_str.to_string());
                }
            }
        }

        let cover_url =
            cover_file.map(|f| format!("https://uploads.mangadex.org/covers/{id}/{f}.512.jpg"));

        let synopsis = attrs
            .pointer("/description/en")
            .and_then(Value::as_str)
            .map(str::to_string);

        let score = best_title_similarity(
            query_title,
            &[english.as_deref(), romaji.as_deref(), native.as_deref()],
        );

        out.push(MetadataCandidate {
            provider: "mangadex".to_string(),
            external_id: id,
            display_title,
            title_english: english,
            title_romaji: romaji,
            title_native: native,
            authors,
            synopsis,
            cover_url,
            total_volumes: None,
            total_chapters: None,
            suggested_direction,
            format_label: "MANGA".to_string(),
            confidence_score: score,
        });
    }

    Ok(out)
}

/// Parses MangaDex `GET /manga/{id}/aggregate` into an exact chapter-to-volume map.
/// Uncollected chapters (`"volume": "none"`) are deliberately omitted so the packer can batch or flag them.
pub fn parse_mangadex_aggregate_json(raw_json: &str) -> Result<VolumeBoundaryMap, MetadataError> {
    let root: Value =
        serde_json::from_str(raw_json).map_err(|e| MetadataError::Parse(e.to_string()))?;
    let volumes_obj = root
        .get("volumes")
        .and_then(Value::as_object)
        .ok_or_else(|| MetadataError::Parse("missing MangaDex volumes object".to_string()))?;

    let mut chapter_to_volume = BTreeMap::new();
    for (vol_key, vol_val) in volumes_obj {
        if vol_key.eq_ignore_ascii_case("none") {
            continue;
        }
        let Ok(vol_num) = vol_key.parse::<u32>() else {
            continue;
        };
        if let Some(ch_obj) = vol_val.get("chapters").and_then(Value::as_object) {
            for ch_key in ch_obj.keys() {
                if let Ok(ch_num) = ch_key.parse::<f64>() {
                    chapter_to_volume.insert(canonical_chapter_key(ch_num), vol_num);
                }
            }
        }
    }

    Ok(VolumeBoundaryMap { chapter_to_volume })
}

pub(crate) fn canonical_chapter_key(ch: f64) -> String {
    if (ch - ch.round()).abs() < 1e-6 {
        format!("{}", ch.round() as i64)
    } else {
        format!("{ch:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}

fn best_title_similarity(query: &str, candidates: &[Option<&str>]) -> f32 {
    let q_tokens = tokenize_normalized(query);
    if q_tokens.is_empty() {
        return 0.0;
    }

    let mut best = 0.0f32;
    for cand in candidates.iter().flatten() {
        let c_tokens = tokenize_normalized(cand);
        if c_tokens.is_empty() {
            continue;
        }
        if q_tokens == c_tokens {
            return 1.0;
        }
        let intersection = q_tokens.iter().filter(|t| c_tokens.contains(t)).count() as f32;
        let union = (q_tokens.len() + c_tokens.len()) as f32 - intersection;
        let jaccard = if union > 0.0 {
            intersection / union
        } else {
            0.0
        };
        best = best.max(jaccard);
    }
    best
}

fn tokenize_normalized(s: &str) -> Vec<String> {
    s.chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_lowercase().next().unwrap_or(c)
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Strips any formatting markup (`<br>`, `<i>`) returned inside AniList synopses into plain text.
fn strip_html_tags_to_plain_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}
