mod epub;
mod ocr;

use crate::{Result, error, folder};
use image::{DynamicImage, ImageReader, codecs::jpeg::JpegEncoder};
pub(crate) use ocr::Recognizer;
use okuu_core::{natural_path_cmp, reader::ReaderBook};
use std::{
    collections::HashSet,
    fs,
    io::{Cursor, Read},
    path::{Component, Path},
};
use zip::ZipArchive;

const IMAGE_BYTES: u64 = 16 * 1024 * 1024;
const XML_BYTES: u64 = 2 * 1024 * 1024;
const PAGES: usize = 3;
type Archive = ZipArchive<fs::File>;

#[derive(Clone, Default)]
pub(crate) struct Evidence {
    pub authors: Vec<(String, String)>,
    pub artists: Vec<String>,
    pub series: Vec<String>,
    pub number: Option<String>,
    pub lines: Vec<Line>,
    credits: HashSet<String>,
}

fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl Evidence {
    fn book_title(&mut self, title: String) {
        if (2..=100).contains(&title.chars().count()) {
            self.lines.push(Line {
                text: title,
                source: "Embedded book title".into(),
                prominent: false,
            });
        }
    }
    fn credit(&mut self, names: &str) {
        for name in std::iter::once(names).chain(names.split([';', '&'])) {
            if !name.trim().is_empty() {
                self.credits.insert(normalize(name));
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct Line {
    pub text: String,
    pub source: String,
    pub prominent: bool,
}

#[derive(Clone)]
enum Resource {
    Image(String),
    Document(String),
}

#[derive(Default)]
struct Page {
    image: Option<String>,
    lines: Vec<(String, bool)>,
}

pub(crate) struct Book {
    archive: Archive,
    spine: Vec<Resource>,
    cover: Option<Resource>,
    evidence: Evidence,
}

fn member(zip: &mut Archive, name: &str, limit: u64) -> Result<Vec<u8>> {
    let f = zip.by_name(name)?;
    if f.is_dir() || f.size() > limit {
        return Err(error("Book resource exceeds the preview limit."));
    }
    let mut bytes = Vec::new();
    f.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(error("Book resource exceeds the preview limit."));
    }
    Ok(bytes)
}

fn xml(zip: &mut Archive, name: &str) -> Result<String> {
    Ok(String::from_utf8(member(zip, name, XML_BYTES)?)?)
}

fn image_member(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
        )
    })
}

fn bitmap(zip: &mut Archive, name: &str) -> Result<DynamicImage> {
    let bytes = member(zip, name, IMAGE_BYTES)?;
    let reader = || ImageReader::new(Cursor::new(&bytes)).with_guessed_format();
    let (w, h) = reader()?.into_dimensions()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 24_000_000 {
        return Err(error("Image exceeds the preview limit."));
    }
    let mut decoder = reader()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(96 * 1024 * 1024);
    decoder.limits(limits);
    Ok(decoder.decode()?)
}

impl Book {
    pub(crate) fn open(root: &Path, book: &ReaderBook) -> Result<Self> {
        let relative = book
            .relative_path
            .as_ref()
            .ok_or_else(|| error("Book file unavailable."))?;
        let ext = relative
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matches!(ext.as_str(), "epub" | "kepub" | "cbz") {
            return Err(error("Unsupported preview format."));
        }
        let mut path = root.to_owned();
        for part in relative.components() {
            let Component::Normal(name) = part else {
                return Err(error("Invalid reader path."));
            };
            path.push(name);
            if folder::linked(&fs::symlink_metadata(&path)?) {
                return Err(error("Linked book files are skipped."));
            }
        }
        if !path.canonicalize()?.starts_with(root.canonicalize()?) {
            return Err(error("Book is outside the reader."));
        }
        let mut archive = Archive::new(fs::File::open(path)?)?;
        if archive.len() > 5000 {
            return Err(error("Too many entries for a book preview."));
        }
        if ext != "cbz" {
            return epub::open(archive);
        }
        let mut images = Vec::new();
        let mut comic_info = None;
        for name in archive.file_names() {
            let name = name?;
            if name
                .split('/')
                .any(|p| p.starts_with('.') || p == "__MACOSX")
            {
                continue;
            }
            if image_member(&name) {
                images.push(name.into_owned());
            } else if name
                .rsplit('/')
                .next()
                .is_some_and(|n| n.eq_ignore_ascii_case("ComicInfo.xml"))
            {
                comic_info = Some(name.into_owned());
            }
        }
        images.sort_by(|a, b| natural_path_cmp(a, b));
        let mut evidence = Evidence::default();
        let mut cover = None;
        if let Some(raw) = comic_info.and_then(|name| xml(&mut archive, &name).ok()) {
            if let Ok(info) = okuu_metadata::comicinfo::parse_comic_info_xml(&raw) {
                evidence.series.extend(info.series);
                if let Some(title) = info.title {
                    evidence.book_title(title);
                }
                evidence.number = info
                    .number
                    .filter(|n| n.is_finite() && *n >= 0.0)
                    .map(|n| n.to_string());
            }
            if let Ok(doc) = epub::document(&raw) {
                for n in doc.root_element().children().filter(|n| {
                    matches!(
                        n.tag_name().name(),
                        "Writer"
                            | "Penciller"
                            | "Inker"
                            | "Colorist"
                            | "Letterer"
                            | "CoverArtist"
                            | "Editor"
                            | "Publisher"
                            | "Imprint"
                            | "Translator"
                    )
                }) {
                    if let Some(v) = n.text() {
                        evidence.credit(v);
                        if n.has_tag_name("Writer") {
                            evidence
                                .authors
                                .push((v.trim().into(), "ComicInfo writer".into()));
                        } else if n.has_tag_name("Penciller") {
                            evidence.artists.push(v.trim().into());
                        }
                    }
                }
                cover = doc
                    .descendants()
                    .find(|n| n.has_tag_name("Page") && n.attribute("Type") == Some("FrontCover"))
                    .and_then(|n| n.attribute("Image")?.parse::<usize>().ok())
                    .and_then(|i| images.get(i))
                    .cloned()
                    .map(Resource::Image);
            }
        }
        Ok(Self {
            archive,
            spine: images
                .into_iter()
                .take(PAGES)
                .map(Resource::Image)
                .collect(),
            cover,
            evidence,
        })
    }

    fn pages(&mut self) -> Vec<Page> {
        let mut pages = Vec::new();
        for resource in &self.spine {
            if pages.len() == PAGES {
                break;
            }
            match resource {
                Resource::Image(name) => pages.push(Page {
                    image: Some(name.clone()),
                    ..Page::default()
                }),
                Resource::Document(name) => {
                    let part = xml(&mut self.archive, name)
                        .ok()
                        .and_then(|raw| epub::pages(&raw, name, PAGES - pages.len()).ok());
                    // An unreadable opening page still consumes its place in reading order.
                    pages.extend(part.unwrap_or_else(|| vec![Page::default()]));
                }
            }
        }
        pages
    }

    /// A small JPEG of the declared cover, or of the first readable opening page.
    pub(crate) fn thumbnail(mut self) -> Option<Vec<u8>> {
        let declared = match &self.cover {
            Some(Resource::Image(n)) => Some(n.clone()),
            Some(Resource::Document(n)) => xml(&mut self.archive, n)
                .ok()
                .and_then(|s| epub::pages(&s, n, 1).ok())
                .and_then(|mut pages| pages.pop()?.image),
            None => None,
        };
        let mut tried = HashSet::new();
        let mut encode = |archive: &mut Archive, name: String| -> Option<Vec<u8>> {
            if !tried.insert(name.clone()) {
                return None;
            }
            let image = bitmap(archive, &name).ok()?;
            let image = if image.width() > 180 || image.height() > 252 {
                image.thumbnail(180, 252)
            } else {
                image
            };
            let image = image.into_rgb8();
            let mut jpg = Vec::new();
            JpegEncoder::new_with_quality(&mut jpg, 80)
                .encode_image(&image)
                .ok()?;
            Some(jpg)
        };
        if let Some(image) = declared.and_then(|name| encode(&mut self.archive, name)) {
            return Some(image);
        }
        self.pages()
            .into_iter()
            .filter_map(|p| p.image)
            .find_map(|name| encode(&mut self.archive, name))
    }

    pub(crate) fn inspect(mut self, ocr: &Recognizer) -> Evidence {
        for (index, page) in self.pages().into_iter().enumerate() {
            let n = index + 1;
            for (text, prominent) in page.lines {
                self.evidence.lines.push(Line {
                    text,
                    prominent,
                    source: format!("Opening page {n} · printed text"),
                });
            }
            if ocr.available()
                && let Some(name) = page.image
                && let Ok(image) = bitmap(&mut self.archive, &name)
            {
                for (text, prominent) in ocr.lines(image) {
                    self.evidence.lines.push(Line {
                        text,
                        prominent,
                        source: format!("Opening page {n} · image text (OCR)"),
                    });
                }
            }
        }
        self.evidence
            .lines
            .retain(|line| !self.evidence.credits.contains(&normalize(&line.text)));
        self.evidence
    }
}
