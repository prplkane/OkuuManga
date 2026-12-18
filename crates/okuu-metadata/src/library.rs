use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use okuu_converter::{ChapterSourceInput, ConvertError, convert_chapters_to_kepub};
use okuu_core::ReadingDirection;
use okuu_core::{
    BookMetadata, CacheLookupKey, ConversionOptions, ConversionReport, LibraryDb, LibraryError,
    PackedVolumeRecord, SeriesRecord, SourceItemInput, SourceItemRecord, compute_cache_key,
    compute_source_fingerprint, fat32_safe_slug,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::author::author_names;
use crate::providers::canonical_chapter_key;
use crate::{
    ComicInfoMetadata, PackingItem, PlannedVolume, VolumeBoundaryMap, parse_manga_filename,
    read_comic_info_from_path,
};

pub fn register_source(db: &LibraryDb, path: &Path) -> Result<SourceItemRecord, LibraryError> {
    register_source_with_metadata(db, path, None, &[])
}

fn source_chapter_title<'a>(
    info: &'a ComicInfoMetadata,
    download_title: Option<&'a str>,
) -> Option<&'a str> {
    let title = info
        .title
        .as_deref()
        .or(download_title.map(crate::filename::strip_known_extensions))?;
    if info.number.is_some()
        && let Some(series) = info.series.as_deref()
        && let Some(subtitle) = title
            .strip_prefix(series)
            .and_then(|rest| rest.strip_prefix(" - "))
    {
        return Some(subtitle);
    }
    Some(title)
}

/// Format a supplied title for both the book cover and the chapter's table-of-contents entry.
fn named_chapter(series: &str, number: Option<f64>, title: &str) -> Option<(String, String)> {
    let suffix = title
        .strip_prefix(series)
        .filter(|rest| rest.is_empty() || rest.starts_with([' ', '-', '·', ':', '#']));
    let subtitle = suffix
        .unwrap_or(title)
        .trim_start_matches([' ', '-', '·', ':']);
    if subtitle.is_empty() {
        return None;
    }
    let Some(n) = number else {
        return Some((title.to_owned(), subtitle.to_owned()));
    };
    let label = format!("Chapter {}", canonical_chapter_key(n));
    if subtitle.parse::<f64>().ok() == Some(n) {
        return Some((format!("{series} - {label}"), label));
    }
    // A trailing number in a subtitle such as "Day 1" belongs to the title.
    static CHAPTER_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:ch(?:ap(?:ter)?)?\.?\s*|c|#)(\d+(?:\.\d+)?)\b").unwrap()
    });
    if CHAPTER_PREFIX
        .captures(subtitle)
        .and_then(|c| c[1].parse::<f64>().ok())
        == Some(n)
    {
        let display = if suffix.is_some() {
            title.to_owned()
        } else {
            format!("{series} - {subtitle}")
        };
        return Some((display, subtitle.to_owned()));
    }
    let label = format!("{label} · {subtitle}");
    Some((format!("{series} - {label}"), label))
}

pub fn standalone_book_title(info: &ComicInfoMetadata) -> Option<String> {
    let Some(series) = info.series.as_deref() else {
        return info.title.clone();
    };
    chapter_display_title(series, info.number, source_chapter_title(info, None))
        .or_else(|| info.title.clone())
}

/// Use the same chapter number and subtitle in Discover, the Library and the export.
pub fn chapter_display_title(
    series: &str,
    number: Option<f64>,
    title: Option<&str>,
) -> Option<String> {
    title
        .and_then(|title| named_chapter(series, number, title))
        .map(|(display, _)| display)
        .or_else(|| number.map(|n| format!("{series} - Chapter {}", canonical_chapter_key(n))))
}

/// Keep the human-readable acquisition title and credits separate from the managed filename.
pub fn register_source_with_metadata(
    db: &LibraryDb,
    path: &Path,
    download_title: Option<&str>,
    download_authors: &[String],
) -> Result<SourceItemRecord, LibraryError> {
    register_checked_source(db, path, download_title, download_authors, None)
}

pub(crate) fn register_checked_source(
    db: &LibraryDb,
    path: &Path,
    download_title: Option<&str>,
    download_authors: &[String],
    expected: Option<&str>,
) -> Result<SourceItemRecord, LibraryError> {
    register(db, path, download_title, download_authors, expected, None)
}

fn register(
    db: &LibraryDb,
    path: &Path,
    download_title: Option<&str>,
    download_authors: &[String],
    expected: Option<&str>,
    separate_from: Option<&SourceItemRecord>,
) -> Result<SourceItemRecord, LibraryError> {
    let path = std::path::absolute(path)?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("archive");
    let info = read_comic_info_from_path(&path).unwrap_or_default();
    // Remembering the size and time lets Library notice a later replacement cheaply.
    let fingerprint = db.read_fingerprint(&path)?;
    if expected.is_some_and(|expected| expected != fingerprint) {
        return Err(LibraryError::InvalidInput(
            "The source changed after review. Review this item again.".into(),
        ));
    }
    let stored_title = if download_title.is_none() && info.series.is_none() && info.title.is_none()
    {
        db.stored_source_title(&fingerprint, name, &path.to_string_lossy())?
    } else {
        None
    };
    let download_title = download_title.or(stored_title.as_deref());
    let parsed = parse_manga_filename(
        download_title.unwrap_or(name),
        path.parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str()),
    );
    let chapter_title = source_chapter_title(&info, download_title);
    let title = info.series.as_deref().unwrap_or(&parsed.clean_title);
    let volume = info.volume.or(parsed.volume);
    let chapter = info.number.or(parsed.chapter);
    let input = SourceItemInput {
        source_fingerprint: fingerprint,
        source_path: path.to_string_lossy().into_owned(),
        raw_name: name.to_owned(),
        scan_group: parsed.scan_group,
        language: info
            .language_iso
            .clone()
            .or(parsed.language)
            .unwrap_or_else(|| "en".into()),
        detected_chapter: chapter,
        detected_volume: volume,
        proposed_volume_key: volume
            .map(|n| format!("vol:{n}"))
            .unwrap_or_else(|| "batch:1".into()),
        proposed_sort_order: chapter.unwrap_or(999.0),
    };
    db.transaction(|db| {
        let save_metadata = |source: &SourceItemRecord, title: Option<&str>| {
            let credits = crate::author::import_authors(
                &info.authors,
                download_authors,
                source.imported_authors.as_deref().unwrap_or_default(),
            );
            db.record_source_metadata(source, title, &credits)?;
            db.get_source_item(&source.id)
        };
        if path.is_file()
            && let Some(source) = db.reuse_archive(&input)?
        {
            let existing_title = source.chapter_title.as_deref().or(chapter_title);
            return save_metadata(&source, existing_title);
        }
        let series =
            db.ensure_series_by_title(title, info.reading_direction.unwrap_or_default())?;
        let source = if separate_from.is_some() {
            db.insert_source_item(&series.id, &input)?
        } else {
            db.upsert_source_item(&series.id, &input)?
        };
        if path.is_file() {
            db.record_archive_location(&source.id, &input)?;
        }
        let source = save_metadata(&source, chapter_title)?;
        match separate_from {
            Some(previous) => keep_apart(db, previous, source),
            None => Ok(source),
        }
    })
}

/// A separate book whose details match the previous one goes to the series' next volume number.
fn keep_apart(
    db: &LibraryDb,
    previous: &SourceItemRecord,
    added: SourceItemRecord,
) -> Result<SourceItemRecord, LibraryError> {
    if added.series_id != previous.series_id {
        return Ok(added);
    }
    let plan = LibraryPlan::load(db, &added.series_id)?;
    if plan.volume_for_source(&previous.id)?.volume_key
        != plan.volume_for_source(&added.id)?.volume_key
    {
        return Ok(added);
    }
    let last = plan
        .volumes
        .iter()
        .filter(|v| v.volume_key.starts_with("vol:") || v.volume_key.starts_with("batch:"))
        .map(|v| v.series_index.floor())
        .fold(0.0, f64::max);
    let order = added.detected_chapter.unwrap_or(added.sort_order);
    db.set_source_assignment(&added.id, &format!("vol:{}", last + 1.0), order, true)?;
    db.get_source_item(&added.id)
}

/// What to do with a book whose archive was replaced by different pages at the same path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplacedArchiveChoice {
    /// Keep the book, its edits and its place on readers, and build it from the new pages.
    UpdateBook,
    /// Keep the previous book as it was converted, and import the archive as another book.
    SeparateBook,
}

/// Apply the reader's choice for a replaced archive. Nothing changes until this is called.
pub fn resolve_replaced_archive(
    db: &LibraryDb,
    item_id: &str,
    choice: ReplacedArchiveChoice,
) -> Result<SourceItemRecord, LibraryError> {
    let source = db.get_source_item(item_id)?;
    let path = PathBuf::from(&source.source_path);
    let current = db.read_fingerprint(&path)?;
    if !db.replaced_archive(&source, &current)? {
        return Err(LibraryError::InvalidInput(format!(
            "{} still holds the pages of its book.",
            source.raw_name
        )));
    }
    match choice {
        ReplacedArchiveChoice::UpdateBook => db.transaction(|db| {
            if let Some(other) = db.exact_archive(&current)?
                && other.id != source.id
            {
                return Err(LibraryError::InvalidInput(format!(
                    "These pages already belong to {}. Restore the original archive or choose Import as separate book to use that existing copy.",other.raw_name
                )));
            }
            db.adopt_replaced_archive(&source, &current)?;
            let updated = db.get_source_item(&source.id)?;
            // Credits follow the new pages when they name anyone. Reviewed credits stay.
            let info = read_comic_info_from_path(&path).unwrap_or_default();
            let previous = source.imported_authors.clone().unwrap_or_default();
            let credits = if author_names(info.authors.iter().map(String::as_str)).is_empty() {
                previous
            } else {
                crate::author::import_authors(&info.authors, &[], &previous)
            };
            let title = source_chapter_title(&info, None).or(source.chapter_title.as_deref());
            db.record_source_metadata(&updated, title, &credits)?;
            db.get_source_item(&source.id)
        }),
        ReplacedArchiveChoice::SeparateBook => {
            register(db, &path, None, &[], Some(&current), Some(&source))
        }
    }
}

/// The book recorded for an archive path, for choosing what to do after its archive was replaced.
pub fn archive_at_path(db: &LibraryDb, path: &Path) -> Result<SourceItemRecord, LibraryError> {
    let path = std::path::absolute(path)?;
    db.archive_at_path(&path.to_string_lossy())?
        .ok_or_else(|| LibraryError::NotFound(format!("book for {}", path.display())))
}

#[derive(Debug, Deserialize)]
pub struct ItemEdits {
    pub item_id: String,
    pub title: String,
    pub series: String,
    pub series_index: f64,
    pub reading_direction: ReadingDirection,
    pub lock_assignment: bool,
    #[serde(default)]
    pub authors: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub struct ConfirmedMatch {
    pub provider: String,
    pub external_id: String,
    pub display_title: String,
    pub authors: Vec<String>,
    pub synopsis: Option<String>,
    pub suggested_direction: ReadingDirection,
}

// Persist the edited assignment and series together. Chapter order is independent of the volume number.
pub fn save_edits(db: &LibraryDb, edits: &ItemEdits) -> Result<String, LibraryError> {
    save_volume_edits(db, edits, &[])
}

/// Apply the shared settings once and all edited chapters in one transaction.
/// A changed assignment or invalid sibling must not commit half of a volume edit.
pub fn save_volume_edits(
    db: &LibraryDb,
    primary: &ItemEdits,
    siblings: &[ItemEdits],
) -> Result<String, LibraryError> {
    db.transaction(|db| {
        let selected = db.get_source_item(&primary.item_id)?;
        let plan = LibraryPlan::load(db, &selected.series_id)?;
        let previous = plan.volume_for_source(&selected.id)?;
        for edits in siblings.iter().chain(std::iter::once(primary)) {
            if !edits.series_index.is_finite()
                || !(0.0..=u32::MAX as f64).contains(&edits.series_index)
            {
                return Err(LibraryError::InvalidInput(
                    "Enter a valid volume number.".into(),
                ));
            }
            if !previous.chapters.iter().any(|ch| ch.id == edits.item_id) {
                return Err(LibraryError::InvalidInput(
                    "The volume changed. Review its chapters again.".into(),
                ));
            }
            let source = &plan.sources[&edits.item_id];
            if let Some(names) = &edits.authors {
                let names = author_names(names.iter().map(String::as_str));
                db.set_source_authors(source, &names)?;
            }
            let key = if previous.series_index == edits.series_index {
                previous.volume_key.clone()
            } else {
                format!("vol:{}", edits.series_index)
            };
            if edits.lock_assignment != source.user_locked || key != previous.volume_key {
                let order = if source.user_locked {
                    source.sort_order
                } else {
                    source.detected_chapter.unwrap_or(source.sort_order)
                };
                db.set_source_assignment(&source.id, &key, order, edits.lock_assignment)?;
            }
            let title = edits.title.trim();
            if !title.is_empty() && title != previous.display_title {
                let updated = LibraryPlan::load(db, &source.series_id)?;
                let target = updated.volume_for_source(&source.id)?;
                if title != target.display_title {
                    db.set_volume_title(
                        &source.series_id,
                        &target.volume_key,
                        target.series_index,
                        title,
                        true,
                    )?;
                }
            }
        }
        let name = primary.series.trim();
        if !name.is_empty() && name != plan.series.title {
            db.rename_series(&selected.series_id, name)?;
        }
        if plan.series.reading_direction != primary.reading_direction {
            db.set_series_reading_direction(&selected.series_id, primary.reading_direction)?;
        }
        Ok(selected.series_id)
    })
}

pub fn confirm_match(
    db: &LibraryDb,
    item_id: &str,
    series_id: &str,
    candidate: &ConfirmedMatch,
) -> Result<LibraryPlan, LibraryError> {
    confirm_match_with_map(db, item_id, series_id, candidate, None)
}

/// Fetch network data before starting this transaction. The stored map works offline
/// and is scoped to the confirmed series, provider identity and translation language.
pub fn confirm_match_with_map(
    db: &LibraryDb,
    item_id: &str,
    series_id: &str,
    candidate: &ConfirmedMatch,
    boundaries: Option<(&str, &VolumeBoundaryMap)>,
) -> Result<LibraryPlan, LibraryError> {
    db.transaction(|db| {
        let source = db.get_source_item(item_id)?;
        if source.series_id != series_id {
            return Err(LibraryError::InvalidInput(
                "The source has changed series. Look up the match again.".into(),
            ));
        }
        let (anilist, mangadex) = match candidate.provider.as_str() {
            "anilist" => (
                Some(
                    candidate
                        .external_id
                        .parse::<i64>()
                        .map_err(|_| LibraryError::InvalidInput("Invalid AniList ID.".into()))?,
                ),
                None,
            ),
            "mangadex" if !candidate.external_id.is_empty() => {
                (None, Some(candidate.external_id.as_str()))
            }
            _ => {
                return Err(LibraryError::InvalidInput(
                    "Unknown metadata provider or empty ID.".into(),
                ));
            }
        };
        db.apply_confirmed_metadata(
            series_id,
            okuu_core::library::SeriesMetadata {
                title: &candidate.display_title,
                authors: &candidate.authors,
                synopsis: candidate.synopsis.as_deref(),
                reading_direction: Some(candidate.suggested_direction),
                anilist_id: anilist,
                mangadex_id: mangadex,
            },
        )?;
        if let (Some(id), Some((language, map))) = (mangadex, boundaries) {
            if language != source.language {
                return Err(LibraryError::InvalidInput(
                    "The chapter language changed. Review the match again.".into(),
                ));
            }
            db.store_volume_map(series_id, id, language, &map.chapter_to_volume)?;
        }
        let plan = LibraryPlan::load(db, series_id)?;
        let volume = plan.volume_for_source(item_id)?;
        let order = if source.user_locked {
            source.sort_order
        } else {
            source.detected_chapter.unwrap_or(source.sort_order)
        };
        db.lock_source_item_assignment(item_id, &volume.volume_key, order)?;
        LibraryPlan::load(db, series_id)
    })
}

pub struct LibraryPlan {
    pub series: SeriesRecord,
    pub sources: HashMap<String, SourceItemRecord>,
    pub volumes: Vec<PlannedVolume>,
}

impl LibraryPlan {
    pub fn load(db: &LibraryDb, series_id: &str) -> Result<Self, LibraryError> {
        let series = db.get_series(series_id)?;
        let mut sources = db.list_source_items_for_series(series_id)?;
        for source in &mut sources {
            if source.imported_authors.is_none() && !source.source_missing {
                let info =
                    read_comic_info_from_path(Path::new(&source.source_path)).unwrap_or_default();
                let authors = author_names(info.authors.iter().map(String::as_str));
                db.record_source_metadata(source, source_chapter_title(&info, None), &authors)?;
                *source = db.get_source_item(&source.id)?;
            }
        }
        let inputs: Vec<_> = sources
            .iter()
            .map(|s| PackingItem {
                id: s.id.clone(),
                raw_name: s.raw_name.clone(),
                scan_group: s.scan_group.clone(),
                language: s.language.clone(),
                detected_chapter: s.detected_chapter,
                detected_volume: s.detected_volume,
                assigned_volume_key: Some(s.assigned_volume_key.clone()),
                // Older desktop imports used the volume index as the chapter order for unlocked rows.
                sort_order: if s.user_locked {
                    Some(s.sort_order)
                } else {
                    s.detected_chapter.or(Some(s.sort_order))
                },
                user_locked: s.user_locked,
            })
            .collect();
        let maps: HashMap<_, _> = if series.mangadex_id.is_some() {
            db.volume_maps(series_id)?
                .into_iter()
                .map(|(lang, chapter_to_volume)| (lang, VolumeBoundaryMap { chapter_to_volume }))
                .collect()
        } else {
            HashMap::new()
        };
        let mut volumes = crate::packer::plan_with_maps(
            &series.title,
            series.chapter_batch_size,
            &inputs,
            |lang| maps.get(lang),
        );
        let sources: HashMap<_, _> = sources.into_iter().map(|s| (s.id.clone(), s)).collect();
        let titles: HashMap<_, _> = db
            .list_packed_volumes(series_id)?
            .into_iter()
            .filter(|v| v.user_locked)
            .map(|v| (v.volume_key, v.display_title))
            .collect();
        for volume in &mut volumes {
            let single = volume.chapters.len() == 1;
            for chapter in &mut volume.chapters {
                let source = &sources[&chapter.id];
                let Some((title, label)) = source
                    .chapter_title
                    .as_deref()
                    .and_then(|t| named_chapter(&series.title, chapter.number, t))
                else {
                    continue;
                };
                if single {
                    volume.display_title = title;
                }
                chapter.chapter_label = label;
                if let Some(group) = &source.scan_group {
                    chapter.chapter_label.push_str(&format!(" ({group})"));
                }
            }
            if let Some(title) = titles.get(&volume.volume_key) {
                volume.display_title.clone_from(title);
            }
        }
        Ok(Self {
            series,
            sources,
            volumes,
        })
    }

    /// Read and reconcile the entire series in one SQLite write transaction.
    pub fn reconciled(
        db: &LibraryDb,
        series_id: &str,
    ) -> Result<(Self, Vec<PackedVolumeRecord>), LibraryError> {
        db.transaction(|db| {
            let plan = Self::load(db, series_id)?;
            let rows = plan
                .volumes
                .iter()
                .map(|v| {
                    (
                        v.volume_key.clone(),
                        v.display_title.clone(),
                        v.series_index,
                    )
                })
                .collect::<Vec<_>>();
            let mut stored = db.sync_packed_volumes(series_id, &rows)?;
            stored.retain(|v| plan.volumes.iter().any(|p| p.volume_key == v.volume_key));
            Ok((plan, stored))
        })
    }

    pub fn volume_for_source(&self, id: &str) -> Result<&PlannedVolume, LibraryError> {
        self.volumes
            .iter()
            .find(|v| v.chapters.iter().any(|ch| ch.id == id))
            .ok_or_else(|| LibraryError::NotFound(format!("volume for source '{id}'")))
    }

    fn conversion_key(
        &self,
        plan: &PlannedVolume,
        id: &str,
        options: &ConversionOptions,
        hashes: &[String],
    ) -> (String, BookMetadata) {
        let mut fingerprints = vec![id.to_string()];
        for (chapter, hash) in plan.chapters.iter().zip(hashes) {
            fingerprints.push(format!(
                "{}:{}{hash}",
                chapter.chapter_label.len(),
                chapter.chapter_label
            ));
        }
        let metadata = BookMetadata {
            title: plan.display_title.clone(),
            series: Some(self.series.title.clone()),
            series_index: Some(plan.series_index),
            authors: author_names(plan.chapters.iter().flat_map(|chapter| {
                self.sources[&chapter.id]
                    .authors(&self.series)
                    .iter()
                    .map(String::as_str)
            })),
            language: self.sources[&plan.chapters[0].id].language.clone(),
            description: self.series.synopsis.clone(),
        };
        let key = compute_cache_key(&CacheLookupKey {
            source_fingerprints: &fingerprints,
            profile_id: &options.profile_id,
            options,
            metadata: &metadata,
        });
        (key, metadata)
    }

    /// This read never starts a conversion. Check the same metadata, settings, inputs and output as pack.
    /// An input whose size and modified time match its last full read is not read again.
    pub fn current_conversion(
        &self,
        db: &LibraryDb,
        plan: &PlannedVolume,
        id: &str,
        options: &ConversionOptions,
    ) -> Result<Option<ConversionReport>, LibraryError> {
        let hashes: Vec<_> = plan
            .chapters
            .iter()
            .map(|ch| self.sources[&ch.id].source_fingerprint.clone())
            .collect();
        let (key, _) = self.conversion_key(plan, id, options, &hashes);
        let Some(report) = db.listed_report(&key)? else {
            return Ok(None);
        };
        for (ch, expected) in plan.chapters.iter().zip(&hashes) {
            let source = &self.sources[&ch.id];
            let path = Path::new(&source.source_path);
            if !source.source_missing
                && path.try_exists()?
                && db.current_fingerprint(path)? != *expected
            {
                return Ok(None);
            }
        }
        Ok(Some(report))
    }

    pub fn pack(
        &self,
        db: &LibraryDb,
        volume: &PackedVolumeRecord,
        cache_dir: &Path,
        options: &ConversionOptions,
    ) -> Result<(ConversionReport, bool), PackError> {
        let plan = self
            .volumes
            .iter()
            .find(|v| v.volume_key == volume.volume_key)
            .ok_or_else(|| LibraryError::NotFound(volume.volume_key.clone()))?;
        let mut inputs = Vec::with_capacity(plan.chapters.len());
        let mut observed = Vec::with_capacity(plan.chapters.len());
        for chapter in &plan.chapters {
            let source = &self.sources[&chapter.id];
            let path = PathBuf::from(&source.source_path);
            // An intact cached book is still readable while its original is offline.
            let fingerprint = if source.source_missing {
                source.source_fingerprint.clone()
            } else {
                match db.read_fingerprint(&path) {
                    Err(LibraryError::Io(e))
                        if e.kind() == std::io::ErrorKind::NotFound && !path.exists() =>
                    {
                        source.source_fingerprint.clone()
                    }
                    result => result?,
                }
            };
            if fingerprint != source.source_fingerprint {
                if db.replaced_archive(source, &fingerprint)? {
                    return Err(LibraryError::ReplacedArchive {
                        source_id: source.id.clone(),
                        name: source.raw_name.clone(),
                    }
                    .into());
                }
                db.refresh_fingerprint(source, &fingerprint)?;
            }
            observed.push(fingerprint);
            inputs.push(ChapterSourceInput {
                chapter_title: chapter.chapter_label.clone(),
                path,
            });
        }
        let (key, metadata) = self.conversion_key(plan, &volume.id, options, &observed);
        if let Some(hit) = db.cached_report(&key)? {
            return Ok((hit, true));
        }

        if let Some(chapter) = plan
            .chapters
            .iter()
            .find(|ch| self.sources[&ch.id].source_missing)
        {
            return Err(LibraryError::InvalidInput(format!("The source for {} is unavailable. Reimport the original archive to convert this volume.", chapter.chapter_label)).into());
        }
        // Use the full cache key as a directory name. Publish a complete ZIP atomically, including on retry.
        let directory = cache_dir.join(&key);
        let slug = fat32_safe_slug(&metadata.title, &key);
        let filename = format!("{slug}{}", options.extension.suffix());
        okuu_converter::validate_output_path(&inputs, &directory.join(&filename))?;
        fs::create_dir_all(&directory)?;
        #[cfg(windows)]
        let directory = fs::canonicalize(&directory)?;
        let output = directory.join(filename);
        let staging = tempfile::NamedTempFile::new_in(&directory)?.into_temp_path();
        let mut report = convert_chapters_to_kepub(&inputs, &staging, &metadata, options)?;
        for (chapter, expected) in inputs.iter().zip(observed) {
            if compute_source_fingerprint(&chapter.path)? != expected {
                return Err(LibraryError::InvalidInput(format!(
                    "{} changed during conversion. Retry the volume.",
                    chapter.chapter_title
                ))
                .into());
            }
        }
        staging.persist(&output).map_err(|e| e.error)?;
        report.output_path = output.to_string_lossy().into_owned();
        db.cache_report(&key, &volume.id, &report)?;
        Ok((report, false))
    }
}

#[derive(Debug, Error)]
pub enum PackError {
    #[error(transparent)]
    Library(#[from] LibraryError),
    #[error(transparent)]
    Convert(#[from] ConvertError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
