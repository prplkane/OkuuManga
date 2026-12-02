mod byline;
mod series;
use crate::{Applied, Reader, Result, digest, error, opening};
use okuu_core::reader::ReaderBook;
use okuu_kobo::Manager;
use okuu_metadata::author::is_converter_credit;
use regex::Regex;
use serde::Serialize;
pub use series::SeriesAuthorReview;
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Serialize)]
pub struct AuthorReview {
    pub id: String,
    pub title: String,
    pub current: String,
    pub proposed: Option<String>,
    pub evidence: Vec<String>,
    pub token: String,
    #[serde(skip)]
    conflicting: bool,
}

pub(crate) fn flagged(b: &ReaderBook) -> bool {
    b.editable && b.author.as_deref().is_some_and(is_converter_credit)
}
fn usable(name: &str) -> bool {
    let count = name.chars().count();
    (1..=120).contains(&count)
        && name.chars().any(char::is_alphabetic)
        && !name.chars().any(char::is_control)
        && !is_converter_credit(name)
}

impl Reader {
    pub fn preview_author(
        &self,
        db: &Path,
        id: &str,
        replacement: Option<&str>,
    ) -> Result<AuthorReview> {
        let (books, _, _) = self.read(db, None)?;
        let b = books
            .iter()
            .find(|b| b.id == id && flagged(b))
            .ok_or_else(|| error("This book no longer has a converter in the author field."))?;
        let ocr = opening::Recognizer::new();
        let inspected = opening::Book::open(self.root(), b)
            .ok()
            .map(|book| book.inspect(&ocr));
        let review = self.review_anchor(&books, b, replacement, inspected.as_ref(), &ocr)?;
        self.verify_mount()?;
        Ok(review)
    }

    fn review_book(
        &self,
        books: &[ReaderBook],
        b: &ReaderBook,
        replacement: Option<&str>,
        inspected: Option<&opening::Evidence>,
    ) -> Result<AuthorReview> {
        let id = &b.id;
        let current = b.author.clone().unwrap_or_default();
        let folder = b
            .folder
            .as_deref()
            .and_then(|path| path.rsplit('/').next())
            .filter(|v| !v.is_empty());
        let mut evidence = Vec::new();
        let mut candidates = BTreeMap::new();
        let mut clues = Vec::new();
        if let Some(folder) = folder {
            evidence.push(format!("Folder · {folder}"));
        }
        let mut credit = |name: &str, source: &str| {
            let name = name.trim();
            if usable(name) {
                candidates
                    .entry(name.to_lowercase())
                    .or_insert_with(|| name.to_string());
                evidence.push(format!("{source} · {name}"));
            }
        };
        if let Some(folder) =
            folder.filter(|v| v.split_whitespace().count() >= 2 && Some(*v) != b.series.as_deref())
        {
            // A shared series folder alone is not an author credit. Look for an explicit bibliographic context.
            let words = regex::escape(folder);
            let author_in_title = Regex::new(&format!(
                r"(?i)(?:\bby\s+{words}\b|\b{words}(?:['’]s\b|\s+(?:story collection|selected stories|collection of stories)\b))"
            ))?;
            if let Some(other) = books
                .iter()
                .find(|item| item.folder == b.folder && author_in_title.is_match(&item.title))
            {
                credit(
                    folder,
                    &format!("Author named in a title in this folder ({})", other.title),
                );
            }
        }
        if let Some(inspected) = inspected {
            for (name, source) in &inspected.authors {
                credit(name, source);
            }
            for (index, line) in inspected
                .lines
                .iter()
                .enumerate()
                .filter(|(_, l)| l.source.starts_with("Opening page "))
            {
                if let Some(name) = byline::printed(b, inspected, index) {
                    credit(name, &line.source);
                } else if let Some(f) = folder.filter(|f| {
                    usable(f)
                        && line.text.trim().to_lowercase() == f.to_lowercase()
                        && b.series.as_deref() != Some(*f)
                        && b.title.trim().to_lowercase() != f.to_lowercase()
                        && f.split_whitespace().count() >= 2
                }) {
                    // A page repeating the folder is a clue, but could also be the name of the series.
                    // Only explicit credits can preselect a replacement.
                    clues.push(format!("{} · {f} (also the folder name)", line.source));
                }
            }
        } else {
            evidence.push("Opening pages unavailable for this book.".into());
        }
        evidence.extend(clues);
        evidence.sort();
        evidence.dedup();
        let conflicting = candidates.len() > 1;
        if conflicting {
            evidence
                .push("Author credits disagree. Review the sources before entering a name.".into());
        }
        let proposed = if let Some(value) = replacement {
            let name = value.trim();
            if !usable(name) {
                return Err(error("Enter an author name with 1 to 120 characters."));
            }
            Some(name.to_owned())
        } else if candidates.len() == 1 {
            candidates.into_values().next()
        } else {
            None
        };
        let token = digest(serde_json::to_vec(&(
            self.id(),
            id,
            &b.title,
            &b.series,
            &b.number,
            &current,
            &proposed,
            &evidence,
        ))?);
        Ok(AuthorReview {
            id: id.into(),
            title: b.title.clone(),
            current,
            proposed,
            evidence,
            token,
            conflicting,
        })
    }
    pub fn apply_author(
        &self,
        db: &Path,
        cache: &Path,
        id: &str,
        name: &str,
        token: &str,
    ) -> Result<Applied> {
        let Self::Kobo(device) = self else {
            return Err(error(
                "Native author edits require a supported Kobo catalog.",
            ));
        };
        let plan = self.preview_author(db, id, Some(name))?;
        if plan.token != token {
            return Err(error(
                "The author or its evidence changed. Preview the correction again.",
            ));
        }
        let saved = Manager::open(device.clone(), db, cache)?.change_author(
            id,
            &plan.title,
            &plan.current,
            plan.proposed.as_deref().unwrap(),
        )?;
        Ok(Applied {
            updated: saved.updated,
            backup: saved.backup,
        })
    }
}
