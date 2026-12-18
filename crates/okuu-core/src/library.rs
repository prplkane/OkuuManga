mod identity;
use identity::replaced_archive_error;

use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::book::{BookMetadata, ConversionOptions, ConversionReport, ReadingDirection};

/// Bump whenever `okuu-converter` output layout or image processing semantics change so stale
/// cached KEPUBs are rebuilt automatically without touching user originals.
pub const CONVERTER_CACHE_VERSION: &str = "okuu-conv-v3";

pub type ChapterVolumes = std::collections::BTreeMap<String, u32>;

#[derive(Debug, Error)]
pub enum LibraryError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("{0}")]
    InvalidInput(String),

    #[error("Library record not found: {0}")]
    NotFound(String),

    #[error(
        "{name} now holds different pages from the book made from it. Choose whether to update that book or import the archive as a separate book."
    )]
    ReplacedArchive { source_id: String, name: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesRecord {
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub synopsis: Option<String>,
    pub cover_path: Option<String>,
    pub reading_direction: ReadingDirection,
    pub anilist_id: Option<i64>,
    pub mangadex_id: Option<String>,
    pub metadata_confirmed: bool,
    pub chapter_batch_size: u32,
    pub auto_crop: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceItemInput {
    pub source_path: String,
    pub source_fingerprint: String,
    pub raw_name: String,
    pub scan_group: Option<String>,
    pub language: String,
    pub detected_chapter: Option<f64>,
    pub detected_volume: Option<u32>,
    pub proposed_volume_key: String,
    pub proposed_sort_order: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceItemRecord {
    pub id: String,
    pub series_id: String,
    pub source_path: String,
    pub source_fingerprint: String,
    pub raw_name: String,
    pub scan_group: Option<String>,
    pub language: String,
    pub detected_chapter: Option<f64>,
    pub detected_volume: Option<u32>,
    pub assigned_volume_key: String,
    pub sort_order: f64,
    pub user_locked: bool,
    pub source_missing: bool,
    pub chapter_title: Option<String>,
    /// None identifies imports made before source metadata was recorded.
    pub imported_authors: Option<Vec<String>>,
    pub author_override: Option<Vec<String>>,
}

impl SourceItemRecord {
    pub fn authors<'a>(&'a self, series: &'a SeriesRecord) -> &'a [String] {
        if let Some(reviewed) = &self.author_override {
            return reviewed;
        }
        if series.metadata_confirmed && !series.authors.is_empty() {
            return &series.authors;
        }
        self.imported_authors
            .as_deref()
            .filter(|a| !a.is_empty())
            .unwrap_or(&series.authors)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackedVolumeRecord {
    pub id: String,
    pub series_id: String,
    pub volume_key: String,
    pub display_title: String,
    pub series_index: f64,
    pub user_locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedConversionRecord {
    pub cache_key: String,
    pub volume_id: String,
    pub profile_id: String,
    pub output_path: String,
    pub output_bytes: u64,
    pub output_pages: usize,
    pub created_unix_secs: u64,
}

#[derive(Debug, Clone)]
pub struct CacheLookupKey<'a> {
    pub source_fingerprints: &'a [String],
    pub profile_id: &'a str,
    pub options: &'a ConversionOptions,
    pub metadata: &'a BookMetadata,
}

/// Hash every relative filename and byte in deterministic order, independently of the root path.
pub fn compute_source_fingerprint(path: &Path) -> Result<String, LibraryError> {
    let mut hash = Sha256::new();
    if path.is_dir() {
        hash.update(b"folder");
        for entry in walkdir::WalkDir::new(path)
            .follow_links(true)
            .sort_by_file_name()
        {
            let entry = entry.map_err(io::Error::from)?;
            if !entry.file_type().is_file() {
                continue;
            }
            let relative = entry.path().strip_prefix(path).expect("entry below root");
            for part in relative.components() {
                let name = part.as_os_str().as_encoded_bytes();
                hash.update((name.len() as u64).to_le_bytes());
                hash.update(name);
            }
            hash.update(0u64.to_le_bytes());
            let mut file = fs::File::open(entry.path())?;
            hash.update(file.metadata()?.len().to_le_bytes());
            io::copy(&mut file, &mut hash)?;
        }
    } else {
        hash.update(b"archive");
        io::copy(&mut fs::File::open(path)?, &mut hash)?;
    }
    Ok(format!("v2:{:x}", hash.finalize()))
}

/// FAT stores two-second timestamps, so a younger file could change again without showing it.
const SETTLED_AGE: Duration = Duration::from_secs(3);

/// Summarize a source's file names, sizes and modified times without reading any bytes.
/// The flag is false while a file is too new for its timestamp to prove it unchanged.
fn source_stamp(path: &Path) -> Result<(String, bool), LibraryError> {
    let now = SystemTime::now();
    let mut hash = Sha256::new();
    let mut settled = true;
    let mut add = |hash: &mut Sha256, meta: fs::Metadata| {
        let modified = meta.modified().ok();
        settled &= modified
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > SETTLED_AGE);
        let nanos = modified
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos());
        hash.update(meta.len().to_le_bytes());
        hash.update(nanos.to_le_bytes());
    };
    if path.is_dir() {
        hash.update(b"folder");
        for entry in walkdir::WalkDir::new(path)
            .follow_links(true)
            .sort_by_file_name()
        {
            let entry = entry.map_err(io::Error::from)?;
            if !entry.file_type().is_file() {
                continue;
            }
            let relative = entry.path().strip_prefix(path).expect("entry below root");
            let name = relative.as_os_str().as_encoded_bytes();
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name);
            add(&mut hash, entry.metadata().map_err(io::Error::from)?);
        }
    } else {
        hash.update(b"archive");
        add(&mut hash, fs::metadata(path)?);
    }
    Ok((format!("{:x}", hash.finalize()), settled))
}

// Recognize an already-moved reference on its first import after upgrading.
fn legacy_fingerprint(path: &Path) -> Result<String, LibraryError> {
    let mut hash = Sha256::new();
    if path.is_dir() {
        hash.update(b"dir:");
        let mut entries = Vec::new();
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            entries.push((
                entry.file_name().to_string_lossy().into_owned(),
                entry.metadata()?.len(),
            ));
        }
        entries.sort();
        for (name, len) in entries {
            hash.update(name.as_bytes());
            hash.update(len.to_le_bytes());
        }
    } else {
        let mut file = fs::File::open(path)?;
        let size = file.metadata()?.len();
        hash.update(b"file:");
        hash.update(size.to_le_bytes());
        const SAMPLE: u64 = 16 * 1024;
        io::copy(&mut (&mut file).take(SAMPLE), &mut hash)?;
        if size > SAMPLE {
            file.seek(SeekFrom::Start(size - SAMPLE))?;
            io::copy(&mut file, &mut hash)?;
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}
/// Computes a deterministic cache key from `(converter_version, source_fingerprints, profile_id,
/// conversion_options, book_metadata)` so plugging in a second Kobo model (e.g. Clara BW vs Libra
/// Colour) or toggling one setting produces a distinct cache entry without clobbering prior builds.
pub fn compute_cache_key(input: &CacheLookupKey<'_>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(CONVERTER_CACHE_VERSION.as_bytes());
    hasher.update(b"|profile:");
    hasher.update(input.profile_id.as_bytes());
    hasher.update(b"|sources:");
    for fp in input.source_fingerprints {
        hasher.update(fp.as_bytes());
        hasher.update(b",");
    }
    hasher.update(b"|opts:");
    // Zero out `memory_budget_bytes` before hashing because thread RAM caps do not alter output bytes.
    let mut normalized_opts = input.options.clone();
    normalized_opts.profile_id = input.profile_id.to_string();
    normalized_opts.memory_budget_bytes = 0;
    hasher.update(serde_json::to_vec(&normalized_opts).unwrap_or_default());
    hasher.update(b"|meta:");
    hasher.update(serde_json::to_vec(input.metadata).unwrap_or_default());

    format!("{:x}", hasher.finalize())
}

pub struct SeriesMetadata<'a> {
    pub title: &'a str,
    pub authors: &'a [String],
    pub synopsis: Option<&'a str>,
    pub reading_direction: Option<ReadingDirection>,
    pub anilist_id: Option<i64>,
    pub mangadex_id: Option<&'a str>,
}

pub struct LibraryDb {
    conn: Connection,
}

impl LibraryDb {
    pub fn open(path: &Path) -> Result<Self, LibraryError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self, LibraryError> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<(), LibraryError> {
        self.conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;

             CREATE TABLE IF NOT EXISTS series (
                 id TEXT PRIMARY KEY,
                 title TEXT NOT NULL,
                 authors_json TEXT NOT NULL DEFAULT '[]',
                 synopsis TEXT,
                 cover_path TEXT,
                 reading_direction TEXT NOT NULL DEFAULT 'rtl',
                 anilist_id INTEGER,
                 mangadex_id TEXT,
                 metadata_confirmed INTEGER NOT NULL DEFAULT 0,
                 chapter_batch_size INTEGER NOT NULL DEFAULT 10,
                 auto_crop INTEGER NOT NULL DEFAULT 1
             );

             CREATE TABLE IF NOT EXISTS series_volume_maps(
                 series_id TEXT NOT NULL REFERENCES series(id) ON DELETE CASCADE,
                 mangadex_id TEXT NOT NULL,
                 language TEXT NOT NULL,
                 boundaries TEXT NOT NULL,
                 PRIMARY KEY(series_id,language)
             );

             CREATE TABLE IF NOT EXISTS source_items (
                 id TEXT PRIMARY KEY,
                 series_id TEXT NOT NULL REFERENCES series(id) ON DELETE CASCADE,
                 source_path TEXT NOT NULL,
                 source_fingerprint TEXT NOT NULL,
                 raw_name TEXT NOT NULL,
                 scan_group TEXT,
                 language TEXT NOT NULL DEFAULT 'en',
                 detected_chapter REAL,
                 detected_volume INTEGER,
                 assigned_volume_key TEXT NOT NULL,
                 sort_order REAL NOT NULL,
                 user_locked INTEGER NOT NULL DEFAULT 0,
                 source_missing INTEGER NOT NULL DEFAULT 0
             );

             CREATE INDEX IF NOT EXISTS idx_source_items_series ON source_items(series_id);

             CREATE TABLE IF NOT EXISTS source_metadata (
                 source_id TEXT PRIMARY KEY REFERENCES source_items(id) ON DELETE CASCADE,
                 fingerprint TEXT NOT NULL,
                 title TEXT,
                 authors TEXT NOT NULL DEFAULT '[]',
                 author_override TEXT
             );

             CREATE TABLE IF NOT EXISTS packed_volumes (
                 id TEXT PRIMARY KEY,
                 series_id TEXT NOT NULL REFERENCES series(id) ON DELETE CASCADE,
                 volume_key TEXT NOT NULL,
                 display_title TEXT NOT NULL,
                 series_index REAL NOT NULL,
                 user_locked INTEGER NOT NULL DEFAULT 0,
                 UNIQUE(series_id, volume_key)
             );

             CREATE TABLE IF NOT EXISTS conversion_cache (
                 cache_key TEXT PRIMARY KEY,
                 volume_id TEXT NOT NULL REFERENCES packed_volumes(id) ON DELETE CASCADE,
                 profile_id TEXT NOT NULL,
                 output_path TEXT NOT NULL,
                 output_bytes INTEGER NOT NULL,
                 output_pages INTEGER NOT NULL,
                 created_unix_secs INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS conversion_reports (
                 cache_key TEXT PRIMARY KEY REFERENCES conversion_cache(cache_key) ON DELETE CASCADE,
                 report_json TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS reader_output_sources(
                 digest TEXT NOT NULL, source_id TEXT NOT NULL, fingerprint TEXT NOT NULL,
                 PRIMARY KEY(digest,source_id));
             CREATE TABLE IF NOT EXISTS last_reader(
                 slot INTEGER PRIMARY KEY CHECK(slot=1), device TEXT NOT NULL, model TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS last_reader_outputs(digest TEXT PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS reader_names(device TEXT PRIMARY KEY, name TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS source_stamps(
                 path TEXT PRIMARY KEY, stamp TEXT NOT NULL, fingerprint TEXT NOT NULL);",
        )?;
        self.init_source_identity()
    }

    pub fn reader_name(&self, device: &str) -> Result<Option<String>, LibraryError> {
        Ok(self
            .conn
            .query_row(
                "SELECT name FROM reader_names WHERE device=?",
                [device],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn set_reader_name(
        &self,
        device: &str,
        name: &str,
    ) -> Result<Option<String>, LibraryError> {
        let name = name.trim();
        if name.is_empty() {
            self.conn
                .execute("DELETE FROM reader_names WHERE device=?", [device])?;
            return Ok(None);
        }
        if name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err(LibraryError::InvalidInput(
                "Choose a reader name of up to 64 characters on one line.".into(),
            ));
        }
        self.conn.execute(
            "INSERT INTO reader_names(device,name) VALUES(?1,?2)
            ON CONFLICT(device) DO UPDATE SET name=excluded.name",
            params![device, name],
        )?;
        Ok(Some(name.to_owned()))
    }

    /// Commit a reader edit or cache update together with its dependent records.
    pub fn transaction<T>(
        &self,
        work: impl FnOnce(&Self) -> Result<T, LibraryError>,
    ) -> Result<T, LibraryError> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let value = work(self)?;
        tx.commit()?;
        Ok(value)
    }

    pub fn rename_series(&self, series_id: &str, title: &str) -> Result<(), LibraryError> {
        self.conn.execute(
            "UPDATE series SET title = ?1 WHERE id = ?2",
            params![title, series_id],
        )?;
        Ok(())
    }

    /// Creates or retrieves a series by normalized title if no matching series exists yet.
    /// If a series already has `metadata_confirmed = 1`, re-importing files never overwrites
    /// its confirmed title, authors, reading direction, or external IDs.
    pub fn ensure_series_by_title(
        &self,
        candidate_title: &str,
        default_direction: ReadingDirection,
    ) -> Result<SeriesRecord, LibraryError> {
        let trimmed = candidate_title.trim();
        let existing_id: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM series WHERE lower(title) = lower(?1) LIMIT 1",
                params![trimmed],
                |r| r.get(0),
            )
            .optional()?;

        if let Some(id) = existing_id {
            return self.get_series(&id);
        }

        let id = stable_prefixed_id("ser", &trimmed.to_ascii_lowercase());
        // The ID may already exist under a confirmed, renamed title.
        if let Ok(found) = self.get_series(&id) {
            return Ok(found);
        }

        self.conn.execute(
            "INSERT INTO series (id, title, authors_json, reading_direction)
             VALUES (?1, ?2, '[]', ?3)",
            params![id, trimmed, default_direction.as_opf_str()],
        )?;
        self.get_series(&id)
    }

    pub fn get_series(&self, series_id: &str) -> Result<SeriesRecord, LibraryError> {
        self.conn
            .query_row(
                "SELECT id, title, authors_json, synopsis, cover_path, reading_direction,
                        anilist_id, mangadex_id, metadata_confirmed, chapter_batch_size, auto_crop
                 FROM series WHERE id = ?1",
                params![series_id],
                map_series_row,
            )
            .optional()?
            .ok_or_else(|| LibraryError::NotFound(format!("series '{series_id}'")))
    }

    pub fn list_series(&self) -> Result<Vec<SeriesRecord>, LibraryError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, authors_json, synopsis, cover_path, reading_direction,
                    anilist_id, mangadex_id, metadata_confirmed, chapter_batch_size, auto_crop
             FROM series ORDER BY lower(title) ASC",
        )?;
        let rows = stmt.query_map([], map_series_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn set_series_reading_direction(
        &self,
        series_id: &str,
        direction: ReadingDirection,
    ) -> Result<(), LibraryError> {
        let changed = self.conn.execute(
            "UPDATE series SET reading_direction = ?1 WHERE id = ?2",
            params![direction.as_opf_str(), series_id],
        )?;
        if changed == 0 {
            return Err(LibraryError::NotFound(format!("series '{series_id}'")));
        }
        Ok(())
    }

    pub fn store_volume_map(
        &self,
        series_id: &str,
        mangadex_id: &str,
        language: &str,
        chapters: &ChapterVolumes,
    ) -> Result<(), LibraryError> {
        self.conn.execute("INSERT OR REPLACE INTO series_volume_maps(series_id,mangadex_id,language,boundaries) VALUES(?,?,?,?)",
            params![series_id,mangadex_id,language,serde_json::to_string(chapters)?])?;
        Ok(())
    }

    pub fn volume_maps(
        &self,
        series_id: &str,
    ) -> Result<Vec<(String, ChapterVolumes)>, LibraryError> {
        let mut q = self.conn.prepare(
            "SELECT m.language,m.boundaries FROM series_volume_maps m
            JOIN series s ON s.id=m.series_id AND s.mangadex_id=m.mangadex_id WHERE s.id=?",
        )?;
        q.query_map([series_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .map(|row| {
            let (language, json) = row?;
            Ok((language, serde_json::from_str(&json)?))
        })
        .collect()
    }

    pub fn apply_confirmed_metadata(
        &self,
        series_id: &str,
        metadata: SeriesMetadata<'_>,
    ) -> Result<SeriesRecord, LibraryError> {
        let SeriesMetadata {
            title,
            authors,
            synopsis,
            reading_direction,
            anilist_id,
            mangadex_id,
        } = metadata;
        let current = self.get_series(series_id)?;
        let authors_json = serde_json::to_string(authors)?;
        let dir = reading_direction.unwrap_or(current.reading_direction);

        self.conn.execute(
            "UPDATE series
             SET title = ?1,
                 authors_json = ?2,
                 synopsis = COALESCE(?3, synopsis),
                 reading_direction = ?4,
                 anilist_id = COALESCE(?5, anilist_id),
                 mangadex_id = COALESCE(?6, mangadex_id),
                 metadata_confirmed = 1
             WHERE id = ?7",
            params![
                title.trim(),
                authors_json,
                synopsis,
                dir.as_opf_str(),
                anilist_id,
                mangadex_id,
                series_id,
            ],
        )?;
        self.get_series(series_id)
    }

    /// Upserts an imported archive/folder item.
    /// If the item already exists (matched by `source_path` or `(source_fingerprint, raw_name)`),
    /// any `user_locked = 1` manual assignment (`series_id`, `assigned_volume_key`, `sort_order`)
    /// is strictly preserved across re-imports and online/offline metadata refreshes.
    pub fn upsert_source_item(
        &self,
        default_series_id: &str,
        input: &SourceItemInput,
    ) -> Result<SourceItemRecord, LibraryError> {
        let existing: Option<(String, bool)> = self
            .conn
            .query_row(
                "SELECT id, user_locked FROM source_items
                 WHERE id NOT IN (SELECT old_id FROM source_redirects)
                   AND ((source_path = ?1 AND NOT EXISTS (
                       SELECT 1 FROM source_locations l WHERE l.path=?1 AND l.source_id<>source_items.id
                   )) OR (source_fingerprint = ?2 AND raw_name = ?3))
                 ORDER BY (source_fingerprint = ?2) DESC, (source_path = ?1) DESC, rowid LIMIT 1",
                params![input.source_path, input.source_fingerprint, input.raw_name],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0)),
            )
            .optional()?;

        let existing = match existing {
            None if input.source_fingerprint.starts_with("v2:") => {
                self.find_moved_legacy_source(input)?
            }
            found => found,
        };
        if let Some((id, locked)) = existing {
            // Different bytes at a recorded archive path need the reader's choice first.
            let recorded = self.get_source_item(&id)?;
            if recorded.source_path == input.source_path
                && self.replaced_archive(&recorded, &input.source_fingerprint)?
            {
                return Err(replaced_archive_error(&recorded));
            }
            if locked {
                // Refresh only the path and the missing flag. Locked user choices stay as they are.
                self.conn.execute(
                    "UPDATE source_items
                     SET source_path = ?1,
                         source_fingerprint = ?2,
                         source_missing = 0
                     WHERE id = ?3",
                    params![input.source_path, input.source_fingerprint, id],
                )?;
            } else {
                self.conn.execute(
                    "UPDATE source_items
                     SET series_id = ?1,
                         source_path = ?2,
                         source_fingerprint = ?3,
                         scan_group = ?4,
                         language = ?5,
                         detected_chapter = ?6,
                         detected_volume = ?7,
                         assigned_volume_key = ?8,
                         sort_order = ?9,
                         source_missing = 0
                     WHERE id = ?10",
                    params![
                        default_series_id,
                        input.source_path,
                        input.source_fingerprint,
                        input.scan_group,
                        input.language,
                        input.detected_chapter,
                        input.detected_volume,
                        input.proposed_volume_key,
                        input.proposed_sort_order,
                        id,
                    ],
                )?;
            }
            return self.get_source_item(&id);
        }
        self.insert_source_item(default_series_id, input)
    }

    /// Add a source as a new book, even when another book was recorded at its path.
    pub fn insert_source_item(
        &self,
        default_series_id: &str,
        input: &SourceItemInput,
    ) -> Result<SourceItemRecord, LibraryError> {
        let id = stable_prefixed_id(
            "src",
            &format!("{}:{}", input.source_fingerprint, input.raw_name),
        );
        // Keep historical acquisition IDs resolvable if a path receives a new edition.
        let id = self.conn.query_row(
            "SELECT CASE WHEN EXISTS(SELECT 1 FROM source_items WHERE id=?1)
             THEN 'src-' || lower(hex(randomblob(16))) ELSE ?1 END",
            [&id],
            |r| r.get::<_, String>(0),
        )?;
        self.conn.execute(
            "INSERT INTO source_items (
                 id, series_id, source_path, source_fingerprint, raw_name, scan_group,
                 language, detected_chapter, detected_volume, assigned_volume_key,
                 sort_order, user_locked, source_missing
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0, 0)",
            params![
                id,
                default_series_id,
                input.source_path,
                input.source_fingerprint,
                input.raw_name,
                input.scan_group,
                input.language,
                input.detected_chapter,
                input.detected_volume,
                input.proposed_volume_key,
                input.proposed_sort_order,
            ],
        )?;
        self.get_source_item(&id)
    }

    fn find_moved_legacy_source(
        &self,
        input: &SourceItemInput,
    ) -> Result<Option<(String, bool)>, LibraryError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, user_locked, source_path, source_fingerprint FROM source_items
             WHERE raw_name = ?1 AND length(source_fingerprint) = 64",
        )?;
        let candidates = stmt
            .query_map([&input.raw_name], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if candidates.is_empty() {
            return Ok(None);
        }
        let absolute = fs::canonicalize(&input.source_path)?;
        if let Some((id, locked, _, _)) = candidates
            .iter()
            .find(|c| fs::canonicalize(&c.2).is_ok_and(|p| p == absolute))
        {
            return Ok(Some((id.clone(), *locked)));
        }
        let missing: Vec<_> = candidates
            .into_iter()
            .filter(|c| !Path::new(&c.2).exists())
            .collect();
        if missing.is_empty() {
            return Ok(None);
        }
        let legacy = legacy_fingerprint(Path::new(&input.source_path))?;
        let mut matches = missing.into_iter().filter(|c| c.3 == legacy);
        Ok(matches
            .next()
            .filter(|_| matches.next().is_none())
            .map(|(id, locked, _, _)| (id, locked)))
    }

    /// The fingerprint of the source at `path`. Its bytes are read only when a file's size or
    /// modified time differs from the last full read. Conversion uses `read_fingerprint`.
    pub fn current_fingerprint(&self, path: &Path) -> Result<String, LibraryError> {
        let (stamp, _) = source_stamp(path)?;
        let known: Option<String> = self
            .conn
            .query_row(
                "SELECT fingerprint FROM source_stamps WHERE path=?1 AND stamp=?2",
                params![path.to_string_lossy(), stamp],
                |row| row.get(0),
            )
            .optional()?;
        match known {
            Some(fingerprint) => Ok(fingerprint),
            None => self.read_fingerprint(path),
        }
    }

    /// Hash every byte of the source and remember the result for `current_fingerprint`.
    pub fn read_fingerprint(&self, path: &Path) -> Result<String, LibraryError> {
        let before = source_stamp(path)?;
        let fingerprint = compute_source_fingerprint(path)?;
        if before.1 && source_stamp(path)? == before {
            // Another process may hold the library. The next check then reads the source again.
            let _ = self.conn.execute(
                "INSERT INTO source_stamps(path,stamp,fingerprint) VALUES(?1,?2,?3)
                 ON CONFLICT(path) DO UPDATE SET stamp=excluded.stamp,fingerprint=excluded.fingerprint",
                params![path.to_string_lossy(), before.0, fingerprint],
            );
        }
        Ok(fingerprint)
    }

    pub fn refresh_fingerprint(
        &self,
        source: &SourceItemRecord,
        fingerprint: &str,
    ) -> Result<(), LibraryError> {
        self.conn.execute(
            "UPDATE source_items SET source_fingerprint=?1 WHERE id=?2 AND source_path=?3 AND source_fingerprint=?4",
            params![fingerprint,source.id,source.source_path,source.source_fingerprint],
        )?;
        Ok(())
    }

    pub fn record_source_metadata(
        &self,
        source: &SourceItemRecord,
        title: Option<&str>,
        authors: &[String],
    ) -> Result<(), LibraryError> {
        self.conn.execute(
            "INSERT INTO source_metadata (source_id, fingerprint, title, authors)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT(source_id) DO UPDATE SET
             title = CASE WHEN excluded.fingerprint = fingerprint THEN coalesce(excluded.title, title) ELSE excluded.title END,
             authors = CASE WHEN excluded.fingerprint = fingerprint AND excluded.authors = '[]' THEN authors ELSE excluded.authors END,
             fingerprint = excluded.fingerprint",
            params![source.id, source.source_fingerprint, title, serde_json::to_string(authors)?],
        )?;
        Ok(())
    }

    /// Recover the acquisition title when the same untagged archive is imported by filename.
    pub fn stored_source_title(
        &self,
        fingerprint: &str,
        raw_name: &str,
        path: &str,
    ) -> Result<Option<String>, LibraryError> {
        Ok(self
            .conn
            .query_row(
                "SELECT m.title FROM source_items s JOIN source_metadata m ON m.source_id = s.id
             WHERE m.fingerprint = ?1 AND s.raw_name = ?2 AND m.title IS NOT NULL
             ORDER BY (s.source_path = ?3) DESC, s.id LIMIT 1",
                params![fingerprint, raw_name, path],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_source_authors(
        &self,
        source: &SourceItemRecord,
        authors: &[String],
    ) -> Result<(), LibraryError> {
        let reviewed = if authors.is_empty() {
            None
        } else {
            Some(serde_json::to_string(authors)?)
        };
        self.conn.execute(
            "INSERT INTO source_metadata (source_id, fingerprint, author_override) VALUES (?1, ?2, ?3)
             ON CONFLICT(source_id) DO UPDATE SET author_override = excluded.author_override",
            params![source.id, source.source_fingerprint, reviewed],
        )?;
        Ok(())
    }

    pub fn get_source_item(&self, item_id: &str) -> Result<SourceItemRecord, LibraryError> {
        self.conn
            .query_row(
                "SELECT id, series_id, source_path, source_fingerprint, raw_name, scan_group,
                        language, detected_chapter, detected_volume, assigned_volume_key,
                        sort_order, user_locked, source_missing, m.title, m.authors, m.author_override
                 FROM source_items LEFT JOIN source_metadata m ON m.source_id = id
                 WHERE id = coalesce((SELECT canonical_id FROM source_redirects WHERE old_id=?1), ?1)",
                params![item_id],
                map_source_item_row,
            )
            .optional()?
            .ok_or_else(|| LibraryError::NotFound(format!("source item '{item_id}'")))
            .and_then(|source| self.available_source(source))
    }

    pub fn list_source_items_for_series(
        &self,
        series_id: &str,
    ) -> Result<Vec<SourceItemRecord>, LibraryError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, series_id, source_path, source_fingerprint, raw_name, scan_group,
                    language, detected_chapter, detected_volume, assigned_volume_key,
                    sort_order, user_locked, source_missing, m.title, m.authors, m.author_override
             FROM source_items LEFT JOIN source_metadata m ON m.source_id = id
             WHERE series_id = ?1 AND id NOT IN (SELECT old_id FROM source_redirects)
             ORDER BY sort_order ASC, raw_name ASC",
        )?;
        let rows = stmt.query_map(params![series_id], map_source_item_row)?;
        rows.map(|row| self.available_source(row?)).collect()
    }

    /// Manually assigns a source item (e.g. `Ch. 12.5` or preferred scanlation edition) to a
    /// volume and locks it so subsequent re-imports or online refreshes preserve the choice.
    pub fn lock_source_item_assignment(
        &self,
        item_id: &str,
        assigned_volume_key: &str,
        sort_order: f64,
    ) -> Result<SourceItemRecord, LibraryError> {
        self.set_source_assignment(item_id, assigned_volume_key, sort_order, true)
    }

    pub fn set_source_assignment(
        &self,
        item_id: &str,
        volume_key: &str,
        sort_order: f64,
        locked: bool,
    ) -> Result<SourceItemRecord, LibraryError> {
        let changed = self.conn.execute(
            "UPDATE source_items SET assigned_volume_key = ?1, sort_order = ?2, user_locked = ?3 WHERE id = ?4",
            params![volume_key, sort_order, locked, item_id],
        )?;
        if changed == 0 {
            return Err(LibraryError::NotFound(format!("source item '{item_id}'")));
        }
        self.get_source_item(item_id)
    }

    /// Checks whether referenced local source files still exist on disk without deleting any
    /// library records or manual overrides. Returns the count of missing items found.
    pub fn refresh_missing_sources(&self) -> Result<usize, LibraryError> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM source_items WHERE id NOT IN (SELECT old_id FROM source_redirects)",
        )?;
        let ids = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut missing_count = 0;
        for id in ids {
            let missing = self.get_source_item(&id)?.source_missing;
            missing_count += usize::from(missing);
            self.conn.execute(
                "UPDATE source_items SET source_missing=?1 WHERE id=?2",
                params![missing, id],
            )?;
        }
        Ok(missing_count)
    }

    /// Relocates missing source items when the user moves an imported manga folder to a new path.
    pub fn relocate_sources_prefix(
        &self,
        old_dir: &Path,
        new_dir: &Path,
    ) -> Result<usize, LibraryError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, source_path FROM source_items")?;
        let pairs: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;

        let mut relocated = 0usize;
        for (id, cur_str) in pairs {
            let cur_path = Path::new(&cur_str);
            if let Ok(rel) = cur_path.strip_prefix(old_dir) {
                let candidate = new_dir.join(rel);
                if candidate.exists() {
                    self.conn.execute(
                        "UPDATE source_items SET source_path = ?1, source_missing = 0 WHERE id = ?2",
                        params![candidate.to_string_lossy().as_ref(), id],
                    )?;
                    relocated += 1;
                }
            }
        }
        Ok(relocated)
    }

    /// Saves planned volumes for a series while preserving any `user_locked = 1` volume titles/indices.
    pub fn sync_packed_volumes(
        &self,
        series_id: &str,
        planned: &[(String, String, f64)],
    ) -> Result<Vec<PackedVolumeRecord>, LibraryError> {
        let tx = self
            .conn
            .is_autocommit()
            .then(|| self.conn.unchecked_transaction())
            .transpose()?;
        for (volume_key, display_title, series_index) in planned {
            let id = stable_prefixed_id("vol", &format!("{series_id}:{volume_key}"));
            self.conn.execute(
                "INSERT INTO packed_volumes (id,series_id,volume_key,display_title,series_index)
                 VALUES (?1,?2,?3,?4,?5) ON CONFLICT(series_id,volume_key) DO UPDATE SET
                 display_title=excluded.display_title, series_index=excluded.series_index
                 WHERE packed_volumes.user_locked=0",
                params![id, series_id, volume_key, display_title, series_index],
            )?;
        }
        // Remove unlocked obsolete volumes that are neither in the current `planned` list nor
        // pinned by a `user_locked = 1` source item.
        let existing_vols = self.list_packed_volumes(series_id)?;
        for vol in existing_vols {
            if vol.user_locked {
                continue;
            }
            let in_planned = planned.iter().any(|(k, _, _)| k == &vol.volume_key);
            if !in_planned {
                let has_locked_item: bool = self.conn.query_row(
                    "SELECT EXISTS(
                         SELECT 1 FROM source_items
                         WHERE series_id = ?1 AND assigned_volume_key = ?2 AND user_locked = 1
                     )",
                    params![series_id, vol.volume_key],
                    |r| r.get(0),
                )?;
                if !has_locked_item {
                    self.conn
                        .execute("DELETE FROM packed_volumes WHERE id = ?1", params![vol.id])?;
                }
            }
        }

        let volumes = self.list_packed_volumes(series_id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(volumes)
    }

    pub fn set_volume_title(
        &self,
        series_id: &str,
        volume_key: &str,
        index: f64,
        title: &str,
        custom: bool,
    ) -> Result<(), LibraryError> {
        let id = stable_prefixed_id("vol", &format!("{series_id}:{volume_key}"));
        self.conn.execute(
            "INSERT INTO packed_volumes (id, series_id, volume_key, display_title, series_index, user_locked)
             VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(series_id,volume_key) DO UPDATE SET
             display_title=excluded.display_title, user_locked=excluded.user_locked",
            params![id, series_id, volume_key, title, index, custom],
        )?;
        Ok(())
    }

    /// Cache hits used for conversion and transfer must match the published bytes.
    pub fn cached_report(&self, key: &str) -> Result<Option<ConversionReport>, LibraryError> {
        self.load_report(key, true)
    }

    /// Browsing can reuse the last check for an unchanged export. Opening it verifies again.
    pub fn listed_report(&self, key: &str) -> Result<Option<ConversionReport>, LibraryError> {
        self.load_report(key, false)
    }

    fn load_report(
        &self,
        key: &str,
        verify: bool,
    ) -> Result<Option<ConversionReport>, LibraryError> {
        let Some(record) = self.get_valid_cached_conversion(key)? else {
            return Ok(None);
        };
        let Some(json): Option<String> = self
            .conn
            .query_row(
                "SELECT report_json FROM conversion_reports WHERE cache_key=?1",
                [key],
                |row| row.get(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let mut data: serde_json::Value = serde_json::from_str(&json)?;
        let modified: Option<SystemTime> = serde_json::from_value(data["modified"].take())?;
        let mut report: ConversionReport = serde_json::from_value(data)?;
        if report.output_sha256.is_empty()
            || report.output_path != record.output_path
            || report.output_bytes != record.output_bytes
        {
            return Ok(None);
        }
        let check = verify
            || modified.is_none()
            || fs::metadata(&report.output_path)?.modified().ok() != modified;
        if check && !report.verify_output()? {
            return Ok(None);
        }
        report.elapsed_ms = 0;
        Ok(Some(report))
    }

    pub fn cache_report(
        &self,
        key: &str,
        volume_id: &str,
        report: &ConversionReport,
    ) -> Result<(), LibraryError> {
        self.transaction(|db| {
            db.put_cached_conversion(
                key,
                volume_id,
                &report.profile_id,
                Path::new(&report.output_path),
                report.output_bytes,
                report.output_pages,
            )?;
            let mut data = serde_json::to_value(report)?;
            data["modified"] =
                serde_json::to_value(fs::metadata(&report.output_path)?.modified().ok())?;
            db.conn.execute(
                "INSERT OR REPLACE INTO conversion_reports (cache_key, report_json) VALUES (?1,?2)",
                params![key, data.to_string()],
            )?;
            Ok(())
        })
    }

    pub fn list_packed_volumes(
        &self,
        series_id: &str,
    ) -> Result<Vec<PackedVolumeRecord>, LibraryError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, series_id, volume_key, display_title, series_index, user_locked
             FROM packed_volumes
             WHERE series_id = ?1
             ORDER BY series_index ASC, volume_key ASC",
        )?;
        let rows = stmt.query_map(params![series_id], |r| {
            Ok(PackedVolumeRecord {
                id: r.get(0)?,
                series_id: r.get(1)?,
                volume_key: r.get(2)?,
                display_title: r.get(3)?,
                series_index: r.get(4)?,
                user_locked: r.get::<_, i64>(5)? != 0,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Returns a cached conversion only if the SQLite cache entry exists and the cached KEPUB
    /// file still exists on disk with the expected byte length.
    pub fn get_valid_cached_conversion(
        &self,
        cache_key: &str,
    ) -> Result<Option<CachedConversionRecord>, LibraryError> {
        let row: Option<CachedConversionRecord> = self
            .conn
            .query_row(
                "SELECT cache_key, volume_id, profile_id, output_path, output_bytes, output_pages, created_unix_secs
                 FROM conversion_cache WHERE cache_key = ?1",
                params![cache_key],
                |r| {
                    Ok(CachedConversionRecord {
                        cache_key: r.get(0)?,
                        volume_id: r.get(1)?,
                        profile_id: r.get(2)?,
                        output_path: r.get(3)?,
                        output_bytes: r.get::<_, i64>(4)? as u64,
                        output_pages: r.get::<_, i64>(5)? as usize,
                        created_unix_secs: r.get::<_, i64>(6)? as u64,
                    })
                },
            )
            .optional()?;

        if let Some(rec) = row {
            if let Ok(meta) = fs::metadata(&rec.output_path)
                && meta.is_file()
                && meta.len() == rec.output_bytes
            {
                return Ok(Some(rec));
            }
            // Evict stale row if the cached file was deleted externally.
            self.conn.execute(
                "DELETE FROM conversion_cache WHERE cache_key = ?1",
                params![cache_key],
            )?;
        }
        Ok(None)
    }

    pub fn put_cached_conversion(
        &self,
        cache_key: &str,
        volume_id: &str,
        profile_id: &str,
        output_path: &Path,
        output_bytes: u64,
        output_pages: usize,
    ) -> Result<CachedConversionRecord, LibraryError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path_str = output_path.to_string_lossy().into_owned();

        self.conn.execute(
            "INSERT INTO conversion_cache (
                 cache_key, volume_id, profile_id, output_path, output_bytes, output_pages, created_unix_secs
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(cache_key) DO UPDATE SET
                 output_path = excluded.output_path,
                 output_bytes = excluded.output_bytes,
                 output_pages = excluded.output_pages,
                 created_unix_secs = excluded.created_unix_secs",
            params![
                cache_key,
                volume_id,
                profile_id,
                path_str,
                output_bytes as i64,
                output_pages as i64,
                now as i64,
            ],
        )?;

        Ok(CachedConversionRecord {
            cache_key: cache_key.to_string(),
            volume_id: volume_id.to_string(),
            profile_id: profile_id.to_string(),
            output_path: path_str,
            output_bytes,
            output_pages,
            created_unix_secs: now,
        })
    }
}

fn stable_prefixed_id(prefix: &str, seed: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(prefix.as_bytes());
    hasher.update(b":");
    hasher.update(seed.as_bytes());
    let d = hasher.finalize();
    format!(
        "{prefix}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        d[0], d[1], d[2], d[3], d[4], d[5]
    )
}

fn map_series_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SeriesRecord> {
    let authors_json: String = r.get(2)?;
    let authors: Vec<String> = serde_json::from_str(&authors_json).unwrap_or_default();
    let dir_str: String = r.get(5)?;
    let reading_direction = if dir_str.eq_ignore_ascii_case("ltr") {
        ReadingDirection::Ltr
    } else {
        ReadingDirection::Rtl
    };

    Ok(SeriesRecord {
        id: r.get(0)?,
        title: r.get(1)?,
        authors,
        synopsis: r.get(3)?,
        cover_path: r.get(4)?,
        reading_direction,
        anilist_id: r.get(6)?,
        mangadex_id: r.get(7)?,
        metadata_confirmed: r.get::<_, i64>(8)? != 0,
        chapter_batch_size: r.get::<_, u32>(9)?,
        auto_crop: r.get::<_, i64>(10)? != 0,
    })
}

fn map_source_item_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SourceItemRecord> {
    let names = |index: usize| -> rusqlite::Result<Option<Vec<String>>> {
        r.get::<_, Option<String>>(index)?
            .map(|json| {
                serde_json::from_str(&json).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        index,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })
            })
            .transpose()
    };
    Ok(SourceItemRecord {
        id: r.get(0)?,
        series_id: r.get(1)?,
        source_path: r.get(2)?,
        source_fingerprint: r.get(3)?,
        raw_name: r.get(4)?,
        scan_group: r.get(5)?,
        language: r.get(6)?,
        detected_chapter: r.get(7)?,
        detected_volume: r.get(8)?,
        assigned_volume_key: r.get(9)?,
        sort_order: r.get(10)?,
        user_locked: r.get::<_, i64>(11)? != 0,
        source_missing: r.get::<_, i64>(12)? != 0,
        chapter_title: r.get(13)?,
        imported_authors: names(14)?,
        author_override: names(15)?,
    })
}
