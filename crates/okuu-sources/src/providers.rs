use super::*;
use okuu_converter::archive::{MAX_ARCHIVE_ENTRIES, SUPPORTED_IMAGE_EXTENSIONS};
use okuu_metadata::network::{MANGADEX, MANGADEX_API};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use reqwest::{Url, blocking::Response};
use serde_json::Value;

pub struct Endpoints {
    pub mangadex: String,
    pub reports: String,
}
impl Default for Endpoints {
    fn default() -> Self {
        Self {
            mangadex: MANGADEX_API.into(),
            reports: "https://api.mangadex.network/report".into(),
        }
    }
}
pub(super) struct Manifest {
    pub version: String,
    pub chapter: Chapter,
    pub assets: Vec<(String, String)>,
}
#[derive(Debug, Serialize)]
pub struct CatalogLink {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub url: String,
    pub authors: Vec<String>,
}

pub(super) fn status_ok(response: &Response) -> Result<()> {
    let status = response.status();
    if status.is_success() {
        Ok(())
    } else if status.is_server_error() || matches!(status.as_u16(), 408 | 410) {
        Err(Error::Interrupted(format!(
            "Provider returned HTTP {}.",
            status.as_u16()
        )))
    } else {
        Err(invalid(&format!(
            "Provider returned HTTP {}.",
            status.as_u16()
        )))
    }
}
pub(super) fn document(response: Response) -> Result<Vec<u8>> {
    status_ok(&response)?;
    let mut body = Vec::new();
    response.take(4 * 1024 * 1024 + 1).read_to_end(&mut body)?;
    if body.len() > 4 * 1024 * 1024 {
        return Err(invalid("Provider catalog or manifest is too large."));
    }
    Ok(body)
}
pub(super) fn scope(source: &Source, url: &Url) -> String {
    match source {
        Source::MangaDex { .. } => MANGADEX.into(),
        _ => url.origin().ascii_serialization(),
    }
}

impl Queue {
    pub fn catalog(&self, feed: &str) -> Result<Vec<CatalogLink>> {
        let url = http_url(feed)?;
        let response = self.http.send(
            self.http.client.get(url.clone()),
            &url.origin().ascii_serialization(),
            false,
        )?;
        let base = response.url().clone();
        parse_catalog(&document(response)?, &base)
    }

    pub(super) fn resolve(
        &self,
        source: &Source,
        previous: Option<&Chapter>,
        hint: &str,
    ) -> Result<Manifest> {
        match source {
            Source::MangaDex { chapter } => self.mangadex(*chapter, previous),
            Source::Archive { url } => Ok(archive_manifest(url, hint)),
            Source::SavedCatalog { catalog, item } => {
                let (title, authors) = self.catalog_item(*catalog, item)?;
                let mut manifest = archive_manifest(item, &title);
                manifest.chapter.writers = authors;
                Ok(manifest)
            }
            Source::Opds { feed, entry } => {
                let link = self
                    .catalog(feed)?
                    .into_iter()
                    .find(|l| l.kind == "archive" && &l.id == entry)
                    .ok_or_else(|| {
                        invalid("The selected OPDS entry has no supported CBZ acquisition link.")
                    })?;
                let mut manifest = archive_manifest(&link.url, &link.title);
                manifest.chapter.writers = link.authors;
                Ok(manifest)
            }
        }
    }

    pub(super) fn mangadex_chapter(&self, id: Uuid) -> Result<Chapter> {
        let api = self.endpoints.mangadex.trim_end_matches('/');
        let req = self
            .http
            .client
            .get(format!("{api}/chapter/{id}"))
            .query(&[("includes[]", "manga")]);
        let body: Value =
            serde_json::from_slice(&document(self.http.send(req, MANGADEX, false)?)?)?;
        let data = &body["data"];
        if data["id"].as_str() != Some(&id.to_string()) {
            return Err(invalid("MangaDex returned a different chapter."));
        }
        let attr = &data["attributes"];
        if attr["externalUrl"].as_str().is_some_and(|s| !s.is_empty()) {
            return Err(invalid(
                "This chapter is available only from its external publisher.",
            ));
        }
        let manga = data["relationships"]
            .as_array()
            .and_then(|v| v.iter().find(|r| r["type"] == "manga"))
            .ok_or_else(|| invalid("MangaDex chapter is missing its series."))?;
        let titles = &manga["attributes"]["title"];
        let series = titles["en"]
            .as_str()
            .or_else(|| titles.as_object()?.values().find_map(Value::as_str))
            .unwrap_or("MangaDex");
        let field = |name: &str| attr[name].as_str().unwrap_or_default().to_owned();
        let number = field("chapter");
        let subtitle = attr["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let numeric = number
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.);
        let title = okuu_metadata::library::chapter_display_title(series, numeric, subtitle)
            .unwrap_or_else(|| {
                if number.is_empty() {
                    series.to_owned()
                } else {
                    format!("{series} - Chapter {number}")
                }
            });
        let mut writers = Vec::new();
        let mut artists = Vec::new();
        if let Some(series_id) = manga["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
            let req = self
                .http
                .client
                .get(format!("{api}/manga/{series_id}"))
                .query(&[("includes[]", "author"), ("includes[]", "artist")]);
            let response = self.http.send(req, MANGADEX, false)?;
            if response.status() != reqwest::StatusCode::NOT_FOUND {
                let record: Value = serde_json::from_slice(&document(response)?)?;
                let data = &record["data"];
                if data["id"].as_str() != Some(&series_id.to_string()) {
                    return Err(invalid(
                        "MangaDex returned a different series for the chapter credits.",
                    ));
                }
                writers = okuu_metadata::providers::mangadex_credits(data, "author");
                artists = okuu_metadata::providers::mangadex_credits(data, "artist");
            }
        }
        Ok(Chapter {
            writers,
            artists,
            credits_checked: true,
            title,
            series: series.into(),
            number,
            volume: field("volume"),
            language: field("translatedLanguage"),
        })
    }

    fn mangadex(&self, id: Uuid, previous: Option<&Chapter>) -> Result<Manifest> {
        let api = self.endpoints.mangadex.trim_end_matches('/');
        let chapter = match previous.filter(|c| c.credits_checked) {
            Some(chapter) => chapter.clone(),
            None => self.mangadex_chapter(id)?,
        };
        #[derive(Deserialize)]
        struct Pages {
            hash: String,
            data: Vec<String>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Node {
            result: String,
            base_url: String,
            chapter: Pages,
        }
        let req = self.http.client.get(format!("{api}/at-home/server/{id}"));
        let node: Node = serde_json::from_slice(&document(self.http.send(req, MANGADEX, true)?)?)?;
        let pages = node.chapter;
        if node.result != "ok"
            || pages.data.is_empty()
            || pages.data.len() >= MAX_ARCHIVE_ENTRIES
            || !segment(&pages.hash)
        {
            return Err(invalid("Invalid MangaDex page manifest."));
        }
        let version = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(&pages.hash, &pages.data))?)
        );
        let base = http_url(&node.base_url)?;
        let mut assets = Vec::with_capacity(pages.data.len());
        for (i, name) in pages.data.iter().enumerate() {
            let ext = name
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default();
            if !segment(name) || !SUPPORTED_IMAGE_EXTENSIONS.contains(&ext.as_str()) {
                return Err(invalid("Unsupported page in the MangaDex manifest."));
            }
            let mut url = base.clone();
            url.path_segments_mut()
                .map_err(|_| invalid("Invalid image host."))?
                .pop_if_empty()
                .extend(["data", &pages.hash, name]);
            assets.push((format!("{:05}.{ext}", i + 1), url.to_string()));
        }
        Ok(Manifest {
            version,
            chapter,
            assets,
        })
    }
}

fn segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains(['/', '\\', '?', '#'])
        && !s.chars().any(char::is_control)
}
fn archive_manifest(url: &str, title: &str) -> Manifest {
    Manifest {
        version: url.to_owned(),
        chapter: Chapter {
            title: title.to_owned(),
            ..Default::default()
        },
        assets: vec![("chapter.cbz".into(), url.to_owned())],
    }
}

#[derive(Default)]
struct Entry {
    id: String,
    title: String,
    authors: Vec<String>,
    name: String,
    links: Vec<(String, String)>,
}
fn attr(e: &BytesStart<'_>, name: &[u8], r: &Reader<&[u8]>) -> Result<Option<String>> {
    let attr = e
        .try_get_attribute(name)
        .map_err(|_| invalid("Malformed OPDS attribute."))?;
    attr.map(|a| {
        a.decode_and_unescape_value(r.decoder())
            .map(|s| s.into_owned())
            .map_err(|_| invalid("Malformed OPDS attribute value."))
    })
    .transpose()
}

pub(super) fn parse_catalog(xml: &[u8], base: &Url) -> Result<Vec<CatalogLink>> {
    let mut reader = Reader::from_reader(xml);
    let mut frames: Vec<(Vec<u8>, Url)> = Vec::new();
    let mut entry: Option<Entry> = None;
    let mut out = Vec::new();
    loop {
        let event = reader
            .read_event()
            .map_err(|_| invalid("Malformed OPDS feed."))?;
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let tag = e.local_name().as_ref().to_vec();
                let parent = frames.last().map(|f| &f.1).unwrap_or(base);
                let url = match attr(e, b"xml:base", &reader)? {
                    Some(s) => parent
                        .join(&s)
                        .map_err(|_| invalid("Invalid OPDS base URL."))?,
                    None => parent.clone(),
                };
                if tag == b"entry" {
                    entry = Some(Entry::default());
                }
                if tag == b"author"
                    && frames.last().is_some_and(|f| f.0 == b"entry")
                    && let Some(item) = &mut entry
                {
                    item.name.clear();
                }
                if tag == b"link"
                    && let Some(href) = attr(e, b"href", &reader)?
                {
                    let rel = attr(e, b"rel", &reader)?.unwrap_or_default();
                    let media = attr(e, b"type", &reader)?
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    let link = url.join(&href).map_err(|_| invalid("Invalid OPDS link."))?;
                    if http_url(link.as_str()).is_ok() {
                        let mime = media.split(';').next().unwrap_or("").trim();
                        let acquisition = rel.split_whitespace().any(|r| {
                            r == "http://opds-spec.org/acquisition"
                                || r.starts_with("http://opds-spec.org/acquisition/")
                        });
                        let path = link.path().to_ascii_lowercase();
                        // Suwayomi's compatible MIME setting advertises CBZ downloads as x-cbr.
                        let suwayomi_download =
                            path.contains("/api/v1/chapter/") && path.ends_with("/download");
                        let archive = matches!(
                            mime,
                            "application/vnd.comicbook+zip"
                                | "application/x-cbz"
                                | "application/cbz"
                                | "application/zip"
                                | "application/x-zip-compressed"
                        ) || (matches!(mime, "" | "application/octet-stream")
                            && path.ends_with(".cbz"))
                            || (mime == "application/x-cbr"
                                && (suwayomi_download || path.ends_with(".cbz")));
                        let kind = if acquisition && archive {
                            Some("archive")
                        } else if mime == "application/atom+xml" {
                            Some("catalog")
                        } else {
                            None
                        };
                        if let Some(kind) = kind {
                            if let Some(item) = entry.as_mut() {
                                item.links.push((kind.into(), link.to_string()));
                            } else if kind == "catalog" {
                                out.push(CatalogLink {
                                    authors: Vec::new(),
                                    id: rel.clone(),
                                    title: attr(e, b"title", &reader)?.unwrap_or(rel),
                                    kind: kind.into(),
                                    url: link.to_string(),
                                });
                            }
                        }
                    }
                }
                if matches!(event, Event::Start(_)) {
                    if frames.len() >= 64 {
                        return Err(invalid("OPDS feed is nested too deeply."));
                    }
                    frames.push((tag, url));
                }
            }
            Event::Text(_) | Event::CData(_) => {
                if let Some(item) = entry.as_mut()
                    && let Some(i) = frames.iter().rposition(|f| f.0 == b"entry")
                    && let Some((tag, _)) = frames.get(i + 1)
                {
                    let dest = match tag.as_slice() {
                        b"title" => Some(&mut item.title),
                        b"id" => Some(&mut item.id),
                        b"author" if frames.get(i + 2).is_some_and(|f| f.0 == b"name") => {
                            Some(&mut item.name)
                        }
                        _ => None,
                    };
                    if let Some(dest) = dest {
                        match event {
                            Event::Text(t) => dest.push_str(
                                &t.unescape().map_err(|_| invalid("Invalid OPDS text."))?,
                            ),
                            Event::CData(t) => dest
                                .push_str(&t.decode().map_err(|_| invalid("Invalid OPDS text."))?),
                            _ => unreachable!(),
                        }
                    }
                }
            }
            Event::End(e) => {
                frames.pop();
                if e.local_name().as_ref() == b"author"
                    && frames.last().is_some_and(|f| f.0 == b"entry")
                    && let Some(item) = &mut entry
                    && !item.name.trim().is_empty()
                {
                    item.authors.push(std::mem::take(&mut item.name));
                }
                if e.local_name().as_ref() == b"entry"
                    && let Some(item) = entry.take()
                {
                    for (kind, url) in item.links {
                        out.push(CatalogLink {
                            authors: item.authors.clone(),
                            id: item.id.trim().into(),
                            title: item.title.trim().into(),
                            kind,
                            url,
                        });
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}
