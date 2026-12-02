use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use okuu_core::natural_path_cmp;
use sha2::{Digest, Sha256};

use crate::error::ConvertError;

pub const MAX_ARCHIVE_ENTRIES: usize = 5_000;
pub const MAX_ENTRY_BYTES: u64 = 128 * 1024 * 1024; // 128 MiB per single page
pub const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB total uncompressed

/// Page image formats the converter decodes.
pub const SUPPORTED_IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp"];

/// Metadata and operating-system sidecar files that are skipped during conversion.
const IGNORED_EXTENSIONS: &[&str] = &[
    "xml", "json", "txt", "md", "nfo", "sfv", "db", "ini", "ds_store", "opf", "css", "html",
    "xhtml", "ncx",
];

#[derive(Debug, Clone)]
pub struct RawSourcePage {
    pub entry_name: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub struct IngestedSource {
    pub pages: Vec<RawSourcePage>,
    /// `(chapter_title, source_page_index)` inferred when subfolders group chapters.
    pub source_chapters: Vec<(String, usize)>,
    pub content_sha256_hex: String,
}

pub fn ingest_source(path: &Path) -> Result<IngestedSource, ConvertError> {
    if !path.exists() {
        return Err(ConvertError::InputNotFound(
            path.to_string_lossy().into_owned(),
        ));
    }

    let mut raw_pages = if path.is_dir() {
        ingest_directory(path)?
    } else {
        ingest_archive_file(path)?
    };

    if raw_pages.is_empty() {
        return Err(ConvertError::EmptySource(
            path.to_string_lossy().into_owned(),
        ));
    }

    raw_pages.sort_by(|a, b| natural_path_cmp(&a.entry_name, &b.entry_name));

    let source_chapters = infer_subfolder_chapters(&raw_pages);

    let mut hasher = Sha256::new();
    for page in &raw_pages {
        hasher.update(page.entry_name.as_bytes());
        hasher.update((page.bytes.len() as u64).to_le_bytes());
        hasher.update(&page.bytes);
    }
    let content_sha256_hex = format!("{:x}", hasher.finalize());

    Ok(IngestedSource {
        pages: raw_pages,
        source_chapters,
        content_sha256_hex,
    })
}

fn should_ignore_entry(normalized_path: &str) -> bool {
    let parts: Vec<&str> = normalized_path
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return true;
    }

    for seg in &parts {
        let lower = seg.to_ascii_lowercase();
        if lower == "__macosx" || lower == ".git" || lower == ".svn" {
            return true;
        }
    }

    let file_name = parts.last().copied().unwrap_or("");
    let lower_file = file_name.to_ascii_lowercase();
    if lower_file.starts_with('.')
        || lower_file == "thumbs.db"
        || lower_file == "desktop.ini"
        || lower_file == "mimetype"
    {
        return true;
    }

    if let Some((_, ext)) = lower_file.rsplit_once('.')
        && IGNORED_EXTENSIONS.contains(&ext)
    {
        return true;
    }

    false
}

fn validate_page_extension_and_nonempty(entry_name: &str, size: u64) -> Result<(), ConvertError> {
    let ext = entry_name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();

    if !SUPPORTED_IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        return Err(ConvertError::CorruptOrUnsupportedPage {
            entry_name: entry_name.to_string(),
            reason: format!(
                "unsupported image format '.{ext}' (supported pure-Rust formats: {})",
                SUPPORTED_IMAGE_EXTENSIONS.join(", ")
            ),
        });
    }

    if size == 0 {
        return Err(ConvertError::CorruptOrUnsupportedPage {
            entry_name: entry_name.to_string(),
            reason: "file is 0 bytes".to_string(),
        });
    }

    if size > MAX_ENTRY_BYTES {
        return Err(ConvertError::ArchiveSafetyLimit(format!(
            "entry '{entry_name}' is {size} bytes (exceeds {MAX_ENTRY_BYTES} byte limit)"
        )));
    }

    Ok(())
}

mod selected;
use selected::{ingest_directory, ingest_zip_archive};
pub use selected::{source_page, validate_source};

#[derive(Clone, Copy)]
enum ArchiveFormat {
    Zip,
    SevenZip,
}

fn archive_format(path: &Path) -> Result<ArchiveFormat, ConvertError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut file = File::open(path)?;
    let mut magic = [0u8; 8];
    let _ = file.read(&mut magic)?;
    if magic.starts_with(b"Rar!\\x1a\\x07") || matches!(ext.as_str(), "cbr" | "rar") {
        return Err(ConvertError::UnsupportedRarArchive(
            path.display().to_string(),
        ));
    }
    if magic.starts_with(b"7z\\xbc\\xaf\\x27\\x1c") || matches!(ext.as_str(), "7z" | "cb7") {
        return Ok(ArchiveFormat::SevenZip);
    }
    if magic.starts_with(b"PK\\x03\\x04") || matches!(ext.as_str(), "cbz" | "zip") {
        return Ok(ArchiveFormat::Zip);
    }
    Err(ConvertError::UnsupportedArchiveFormat(
        path.display().to_string(),
    ))
}

fn ingest_archive_file(path: &Path) -> Result<Vec<RawSourcePage>, ConvertError> {
    match archive_format(path)? {
        ArchiveFormat::Zip => ingest_zip_archive(path),
        ArchiveFormat::SevenZip => ingest_7z_archive(path),
    }
}

fn ingest_7z_archive(path: &Path) -> Result<Vec<RawSourcePage>, ConvertError> {
    let mut pages = Vec::new();
    visit_7z_pages(path, |page| {
        pages.push(page);
        Ok(())
    })?;
    Ok(pages)
}

fn visit_7z_pages(
    path: &Path,
    mut visit: impl FnMut(RawSourcePage) -> Result<(), ConvertError>,
) -> Result<(), ConvertError> {
    let mut total_bytes = 0u64;
    let mut seen_entries = 0usize;

    sevenz_rust2::decompress_file_with_extract_fn(path, Path::new("."), |entry, reader, _| {
        if entry.is_directory() {
            return Ok(true);
        }
        seen_entries += 1;
        if seen_entries > MAX_ARCHIVE_ENTRIES {
            return Err(sevenz_rust2::Error::Other(
                format!("exceeded {MAX_ARCHIVE_ENTRIES} archive entries").into(),
            ));
        }

        let entry_name = entry.name().replace('\\', "/");
        if should_ignore_entry(&entry_name) {
            return Ok(true);
        }

        let size = entry.size();
        if let Err(err) = validate_page_extension_and_nonempty(&entry_name, size) {
            return Err(sevenz_rust2::Error::Other(err.to_string().into()));
        }

        let mut bounded = reader.take(MAX_ENTRY_BYTES + 1);
        let mut bytes = Vec::new();
        bounded
            .read_to_end(&mut bytes)
            .map_err(|e| sevenz_rust2::Error::Other(e.to_string().into()))?;

        if bytes.len() as u64 > MAX_ENTRY_BYTES {
            return Err(sevenz_rust2::Error::Other(
                format!("entry '{entry_name}' exceeded {MAX_ENTRY_BYTES} bytes").into(),
            ));
        }
        total_bytes = total_bytes.saturating_add(bytes.len() as u64);
        if total_bytes > MAX_TOTAL_BYTES {
            return Err(sevenz_rust2::Error::Other(
                format!("archive exceeded {MAX_TOTAL_BYTES} bytes").into(),
            ));
        }

        if size != bytes.len() as u64 {
            return Err(sevenz_rust2::Error::Other(
                format!("Incomplete page '{entry_name}'").into(),
            ));
        }
        visit(RawSourcePage { entry_name, bytes })
            .map_err(|err| sevenz_rust2::Error::Other(err.to_string().into()))?;
        Ok(true)
    })
    .map_err(|e| {
        let msg = e.to_string();
        if msg.contains("Failed to decode page")
            || msg.contains("unsupported image format")
            || msg.contains("0 bytes")
        {
            ConvertError::CorruptOrUnsupportedPage {
                entry_name: path.to_string_lossy().into_owned(),
                reason: msg,
            }
        } else {
            ConvertError::Archive(msg)
        }
    })?;

    Ok(())
}

/// When pages live inside distinct subdirectories (e.g., `Chapter 01/001.jpg`, `Chapter 02/001.jpg`),
/// infer chapter TOC entries automatically. If every page shares a single wrapper directory, returns empty.
fn infer_subfolder_chapters(pages: &[RawSourcePage]) -> Vec<(String, usize)> {
    let mut chapters: Vec<(String, usize)> = Vec::new();

    for (idx, page) in pages.iter().enumerate() {
        let parent = page
            .entry_name
            .rsplit_once('/')
            .map(|(dir, _)| {
                dir.rsplit_once('/')
                    .map(|(_, leaf)| leaf)
                    .unwrap_or(dir)
                    .trim()
            })
            .unwrap_or("");

        if parent.is_empty() {
            continue;
        }

        if chapters.last().map(|(name, _)| name.as_str()) != Some(parent) {
            chapters.push((parent.to_string(), idx));
        }
    }

    if chapters.len() <= 1 {
        Vec::new()
    } else {
        chapters
    }
}
