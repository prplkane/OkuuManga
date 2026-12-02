use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use okuu_converter::archive::{SUPPORTED_IMAGE_EXTENSIONS, validate_source};
use okuu_core::{LibraryDb, LibraryError, compute_source_fingerprint};
use serde::{Deserialize, Serialize};

/// Immediate archive files and book folders use the same discovery rules in both clients.
pub fn scan_folder(folder: &Path) -> Result<Vec<PathBuf>, LibraryError> {
    let mut paths = Vec::new();
    let mut has_pages = false;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let extension = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if path.is_dir() || matches!(extension.as_str(), "cbz" | "zip" | "cb7" | "7z") {
            paths.push(path);
        } else if SUPPORTED_IMAGE_EXTENSIONS.contains(&extension.as_str()) {
            has_pages = true;
        }
    }
    if paths.is_empty() && has_pages {
        paths.push(folder.to_owned());
    }
    paths.sort();
    Ok(paths)
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ImportStatus {
    Existing,
    New,
    Damaged,
}

#[derive(Debug, Serialize)]
pub struct ReviewedSource {
    pub path: PathBuf,
    pub label: String,
    pub status: ImportStatus,
    pub pages: Option<usize>,
    pub fingerprint: Option<String>,
    pub detail: Option<String>,
}

fn inspect(db: &LibraryDb, path: &Path) -> Result<(String, usize, bool), LibraryError> {
    let fingerprint = compute_source_fingerprint(path)?;
    let pages = validate_source(path).map_err(|e| LibraryError::InvalidInput(e.to_string()))?;
    if compute_source_fingerprint(path)? != fingerprint {
        return Err(LibraryError::InvalidInput(
            "The source changed during review.".into(),
        ));
    }
    let existing = if path.is_dir() {
        db.has_directory_source(&std::path::absolute(path)?, &fingerprint)?
    } else {
        db.exact_archive(&fingerprint)?.is_some()
    };
    Ok((fingerprint, pages, existing))
}

pub fn review_sources(db: &LibraryDb, paths: &[PathBuf]) -> Vec<ReviewedSource> {
    let mut seen = HashMap::new();
    paths
        .iter()
        .map(|path| {
            let label = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let mut row = ReviewedSource {
                path: path.clone(),
                label,
                status: ImportStatus::Damaged,
                pages: None,
                fingerprint: None,
                detail: None,
            };
            match inspect(db, path) {
                Ok((hash, pages, existing)) => {
                    let identity = if path.is_dir() {
                        path.to_string_lossy().into_owned()
                    } else {
                        hash.clone()
                    };
                    let first = seen.get(&identity);
                    row.status = if existing || first.is_some() {
                        ImportStatus::Existing
                    } else {
                        ImportStatus::New
                    };
                    row.detail = if existing {
                        Some("Already in Library".into())
                    } else {
                        first.map(|name| format!("Same source as {name} in this review"))
                    };
                    seen.entry(identity).or_insert_with(|| row.label.clone());
                    row.pages = Some(pages);
                    row.fingerprint = Some(hash);
                }
                Err(error) => row.detail = Some(error.to_string()),
            }
            row
        })
        .collect()
}

#[derive(Debug, Deserialize)]
pub struct ApprovedSource {
    pub path: PathBuf,
    pub fingerprint: String,
}

#[derive(Debug, Serialize)]
pub struct ImportResult {
    pub path: PathBuf,
    pub item_id: Option<String>,
    pub error: Option<String>,
}

pub fn import_reviewed(db: &LibraryDb, sources: &[ApprovedSource]) -> Vec<ImportResult> {
    sources
        .iter()
        .map(|source| {
            let result = super::library::register_checked_source(
                db,
                &source.path,
                None,
                &[],
                Some(&source.fingerprint),
            );
            match result {
                Ok(item) => ImportResult {
                    path: source.path.clone(),
                    item_id: Some(item.id),
                    error: None,
                },
                Err(error) => ImportResult {
                    path: source.path.clone(),
                    item_id: None,
                    error: Some(error.to_string()),
                },
            }
        })
        .collect()
}
