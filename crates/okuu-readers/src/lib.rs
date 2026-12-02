mod authors;
mod eject;
mod folder;
pub use authors::{AuthorReview, SeriesAuthorReview};
mod opening;
mod organize;

use base64::{Engine, engine::general_purpose::STANDARD};
pub use folder::FORMATS;
use folder::Folder;
use okuu_core::{natural_cmp, reader::ReaderBook, thumbs};
use okuu_kobo::{Device, Manager};
pub use organize::{ManualEdit, Suggestion};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
fn error(s: &str) -> Box<dyn std::error::Error + Send + Sync> {
    s.into()
}
fn digest(s: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(s.as_ref()))
}
fn file_stamp(root: &Path, book: &ReaderBook) -> Option<String> {
    let meta = std::fs::symlink_metadata(root.join(book.relative_path.as_ref()?)).ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(format!("{}\0{}", meta.len(), modified.as_nanos()))
}

#[derive(Clone)]
pub enum Reader {
    Kobo(Device),
    Folder(Folder),
}

#[derive(Serialize)]
pub struct Info {
    pub id: String,
    pub model: String,
    pub kind: &'static str,
    pub firmware: String,
    pub profile_id: Option<String>,
    pub can_eject: bool,
}

#[derive(Serialize)]
pub struct Catalog {
    pub books: Vec<ReaderBook>,
    pub author_issues: Vec<String>,
    pub suggestions: Vec<Suggestion>,
    pub progress_available: bool,
    pub notice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_scan: Option<PageScan>,
}

#[derive(Serialize)]
pub struct PageScan {
    pub checked: usize,
    pub unavailable: usize,
    pub ocr_available: bool,
}

#[derive(Serialize)]
pub struct Applied {
    pub updated: usize,
    pub backup: Option<PathBuf>,
}

pub fn discover() -> Vec<Reader> {
    okuu_kobo::discover()
        .into_iter()
        .map(Reader::Kobo)
        .collect()
}

impl Reader {
    pub fn at(root: &Path) -> Result<Self> {
        let full = std::fs::canonicalize(root)?;
        for parent in full.ancestors() {
            if parent.join(".kobo/version").try_exists()? {
                return Ok(Self::Kobo(Device::at(parent)?));
            }
        }
        Ok(Self::Folder(Folder::new(&full)?))
    }

    pub fn root(&self) -> &Path {
        match self {
            Self::Kobo(d) => d.root(),
            Self::Folder(f) => &f.root,
        }
    }
    pub fn id(&self) -> &str {
        match self {
            Self::Kobo(d) => &d.info.id,
            Self::Folder(f) => &f.id,
        }
    }

    pub fn info(&self) -> Info {
        match self {
            Self::Kobo(d) => Info {
                can_eject: self.eject_volume().is_some(),
                id: d.info.id.clone(),
                model: d.info.model.clone(),
                kind: "kobo",
                firmware: d.info.firmware.clone(),
                profile_id: d.info.profile_id.clone(),
            },
            Self::Folder(f) => Info {
                can_eject: self.eject_volume().is_some(),
                id: f.id.clone(),
                model: f
                    .root
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Mounted reader".into()),
                kind: "folder",
                firmware: String::new(),
                profile_id: None,
            },
        }
    }

    /// `only` narrows a Kobo index read to the named books. Folder walks still return every book.
    fn read(
        &self,
        db: &Path,
        only: Option<&[String]>,
    ) -> Result<(Vec<ReaderBook>, bool, Option<String>)> {
        match self {
            Self::Kobo(d) => match only.map_or_else(
                || d.catalog_books(),
                |ids| d.catalog_books_by_id(ids).map(|books| (books, false)),
            ) {
                Ok((books, progress)) => Ok((books, progress, None)),
                Err(_) => {
                    if Device::at(d.root())?.info.id != d.info.id {
                        return Err(error("The selected reader changed."));
                    }
                    let (mut books, skipped) = Folder::new(d.root())?.books()?;
                    for b in &mut books {
                        b.editable = false;
                    }
                    Ok((
                        books,
                        false,
                        Some(format!(
                            "The Kobo index is unavailable. Showing book files. {skipped} entries could not be read."
                        )),
                    ))
                }
            },
            Self::Folder(f) => {
                let (mut books, skipped) = f.books()?;
                f.labels(db, &mut books)?;
                Ok((
                    books,
                    false,
                    (skipped > 0).then(|| format!("{skipped} entries could not be read.")),
                ))
            }
        }
    }

    pub fn catalog(&self, db: &Path) -> Result<Catalog> {
        let (mut books, progress_available, notice) = self.read(db, None)?;
        books.sort_by(|a, b| natural_cmp(&a.title, &b.title).then_with(|| a.id.cmp(&b.id)));
        let suggestions = organize::suggestions(self.id(), &books);
        Ok(Catalog {
            author_issues: books
                .iter()
                .filter(|b| authors::flagged(b))
                .map(|b| b.id.clone())
                .collect(),
            books,
            suggestions,
            progress_available,
            notice,
            page_scan: None,
        })
    }

    fn verify_mount(&self) -> Result<()> {
        if Reader::at(self.root())?.id() != self.id() {
            return Err(error("The selected reader changed. Refresh My Reader."));
        }
        Ok(())
    }

    pub fn catalog_with_pages(&self, db: &Path) -> Result<Catalog> {
        let mut catalog = self.catalog(db)?;
        let ocr = opening::Recognizer::new();
        let mut inspected = BTreeMap::new();
        let mut unavailable = 0;
        for b in catalog.books.iter().filter(|b| organize::unresolved(b)) {
            if let Ok(book) = opening::Book::open(self.root(), b) {
                inspected.insert(b.id.clone(), book.inspect(&ocr));
            } else {
                unavailable += 1;
            }
        }
        self.verify_mount()?;
        catalog.suggestions = organize::with_evidence(self.id(), &catalog.books, &inspected);
        catalog.page_scan = Some(PageScan {
            checked: inspected.len(),
            unavailable,
            ocr_available: ocr.available(),
        });
        Ok(catalog)
    }

    /// Thumbnails are saved under `cache` and reused until the book file changes.
    pub fn covers(
        &self,
        db: &Path,
        cache: &Path,
        ids: &[String],
    ) -> Result<BTreeMap<String, String>> {
        if ids.len() > 24 {
            return Err(error("Request up to 24 book covers at a time."));
        }
        let key = |id: &str, stamp: &str| format!("reader-cover-1\0{}\0{id}\0{stamp}", self.id());
        let url = |jpg: &[u8]| format!("data:image/jpeg;base64,{}", STANDARD.encode(jpg));
        let folder = matches!(self, Self::Folder(_));
        let mut covers = BTreeMap::new();
        let mut wanted: HashSet<&String> = ids.iter().collect();
        // A folder book's ID already names its path, size and modified time, so a saved cover needs no walk.
        if folder {
            wanted.retain(|id| match thumbs::load(cache, &key(id, "")) {
                Some(jpg) => {
                    covers.insert((*id).clone(), url(&jpg));
                    false
                }
                None => true,
            });
        }
        if !wanted.is_empty() {
            let only: Vec<String> = wanted.iter().map(|id| (*id).clone()).collect();
            let (mut books, _, _) = self.read(db, Some(&only))?;
            // When the Kobo index could not list the books, the catalog shows file IDs the index has no rows for.
            if !folder && wanted.iter().any(|id| books.iter().all(|b| b.id != **id)) {
                books = self.read(db, None)?.0;
            }
            for b in books.iter().filter(|b| wanted.contains(&b.id)) {
                // A Kobo keeps the same book ID when a file is replaced, so its size and time join the key.
                let stamp = if folder {
                    Some(String::new())
                } else {
                    file_stamp(self.root(), b)
                };
                let saved = stamp
                    .as_ref()
                    .and_then(|s| thumbs::load(cache, &key(&b.id, s)));
                let jpg = saved.or_else(|| {
                    let jpg = opening::Book::open(self.root(), b).ok()?.thumbnail()?;
                    if let Some(s) = &stamp {
                        // The cover is still shown when the cache folder cannot be written.
                        let _ = thumbs::store(cache, &key(&b.id, s), &jpg);
                    }
                    Some(jpg)
                });
                if let Some(jpg) = jpg {
                    covers.insert(b.id.clone(), url(&jpg));
                }
            }
        }
        self.verify_mount()?;
        Ok(covers)
    }

    pub fn preview_edit(&self, db: &Path, draft: &ManualEdit) -> Result<Suggestion> {
        let (books, _, _) = self.read(db, None)?;
        organize::manual(self.id(), &books, draft)
    }

    pub fn apply(
        &self,
        db: &Path,
        cache: &Path,
        token: &str,
        draft: Option<&ManualEdit>,
    ) -> Result<Applied> {
        let catalog = if draft.is_none() && token.starts_with("pages-") {
            self.catalog_with_pages(db)?
        } else {
            self.catalog(db)?
        };
        let review = if let Some(draft) = draft {
            organize::manual(self.id(), &catalog.books, draft)?
        } else {
            catalog
                .suggestions
                .into_iter()
                .find(|s| s.token == token)
                .ok_or_else(|| {
                    error("The suggestion changed. Refresh the catalog and review again.")
                })?
        };
        if review.token != token {
            return Err(error("The book changed after review. Refresh the catalog."));
        }
        match self {
            Self::Kobo(d) => {
                let m = Manager::open(d.clone(), db, cache)?;
                let result = m.organize(review.series.as_deref(), &review.edits)?;
                Ok(Applied {
                    updated: result.updated,
                    backup: result.backup,
                })
            }
            Self::Folder(f) => {
                f.apply_labels(db, &review, &catalog.books)?;
                Ok(Applied {
                    updated: review.edits.len(),
                    backup: None,
                })
            }
        }
    }

    pub fn copy_file(&self, source: &Path) -> Result<bool> {
        match self {
            Self::Folder(f) => f.copy(source),
            Self::Kobo(_) => Err(error("Use the Kobo sync preview to send library volumes.")),
        }
    }
}
