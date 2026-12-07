pub mod archive;
pub mod error;
pub mod kepub;
pub mod pipeline;
pub mod preview;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use okuu_core::{
    BookMetadata, ChapterMarker, ConversionOptions, ConversionReport, KoboModelProfile,
};
use sha2::{Digest, Sha256};

pub use error::ConvertError;

#[derive(Debug, Clone)]
pub struct ChapterSourceInput {
    pub chapter_title: String,
    pub path: PathBuf,
}

/// End-to-end conversion from a single local archive (`.cbz`, `.zip`, `.7z`) or image directory
/// into a Kobo-ready fixed-layout `.kepub.epub` or `.fxl.kepub.epub`.
pub fn convert_to_kepub(
    input_path: &Path,
    output_path: &Path,
    metadata: &BookMetadata,
    options: &ConversionOptions,
) -> Result<ConversionReport, ConvertError> {
    let started = Instant::now();

    let profile = KoboModelProfile::by_id(&options.profile_id)
        .ok_or_else(|| ConvertError::UnknownProfile(options.profile_id.clone()))?;

    reject_input_as_output([input_path], output_path)?;
    let ingested = archive::ingest_source(input_path)?;
    finish_ingested_to_kepub(
        started,
        &ingested.pages,
        &ingested.source_chapters,
        &ingested.content_sha256_hex,
        output_path,
        metadata,
        profile,
        options,
    )
}

/// Packs multiple ordered chapter archives/folders into a single Tankobon `.kepub.epub` with
/// an internal multi-chapter Table of Contents (`nav.xhtml` + `toc.ncx`).
pub fn convert_chapters_to_kepub(
    chapters_input: &[ChapterSourceInput],
    output_path: &Path,
    metadata: &BookMetadata,
    options: &ConversionOptions,
) -> Result<ConversionReport, ConvertError> {
    let started = Instant::now();

    let profile = KoboModelProfile::by_id(&options.profile_id)
        .ok_or_else(|| ConvertError::UnknownProfile(options.profile_id.clone()))?;

    if chapters_input.is_empty() {
        return Err(ConvertError::EmptySource(metadata.title.clone()));
    }
    reject_input_as_output(
        chapters_input.iter().map(|ch| ch.path.as_path()),
        output_path,
    )?;

    let mut combined_pages = Vec::new();
    let mut source_chapters = Vec::new();
    let mut combined_hasher = Sha256::new();

    for ch in chapters_input {
        let ingested = archive::ingest_source(&ch.path)?;
        let start_src_page = combined_pages.len();
        if chapters_input.len() == 1 && ingested.source_chapters.len() > 1 {
            source_chapters.extend(ingested.source_chapters);
        } else {
            source_chapters.push((ch.chapter_title.clone(), start_src_page));
        }
        combined_hasher.update(ingested.content_sha256_hex.as_bytes());
        combined_hasher.update(b"|");
        combined_pages.extend(ingested.pages);
    }

    let combined_hash = format!("{:x}", combined_hasher.finalize());
    finish_ingested_to_kepub(
        started,
        &combined_pages,
        &source_chapters,
        &combined_hash,
        output_path,
        metadata,
        profile,
        options,
    )
}

/// Refuse an output that names an input, however the path is spelled.
fn reject_input_as_output<'a>(
    inputs: impl IntoIterator<Item = &'a Path>,
    output_path: &Path,
) -> Result<(), ConvertError> {
    // Only an existing output can be an input, and only then can it be resolved.
    let Ok(output) = fs::canonicalize(output_path) else {
        return Ok(());
    };
    for input in inputs {
        if fs::canonicalize(input).is_ok_and(|input| input == output) {
            return Err(ConvertError::OutputIsInput(
                output_path.display().to_string(),
            ));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn finish_ingested_to_kepub(
    started: Instant,
    raw_pages: &[archive::RawSourcePage],
    source_chapters: &[(String, usize)],
    content_sha256_hex: &str,
    output_path: &Path,
    metadata: &BookMetadata,
    profile: &KoboModelProfile,
    options: &ConversionOptions,
) -> Result<ConversionReport, ConvertError> {
    let source_pages = raw_pages.len();
    let processed = pipeline::process_pages(raw_pages, profile, options)?;

    let mut chapters: Vec<ChapterMarker> = source_chapters
        .iter()
        .filter_map(|(title, src_idx)| {
            processed
                .first_output_page_for_source
                .get(*src_idx)
                .copied()
                .map(|start_output_page| ChapterMarker {
                    title: title.clone(),
                    start_output_page,
                })
        })
        .collect();

    if chapters.is_empty() && !processed.pages.is_empty() {
        chapters.push(ChapterMarker {
            title: metadata.title.clone(),
            start_output_page: 0,
        });
    }

    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    kepub::write_kepub_package(
        output_path,
        metadata,
        profile,
        options,
        &processed.pages,
        &chapters,
        content_sha256_hex,
    )?;

    let output_bytes = fs::metadata(output_path)?.len();
    let elapsed_ms = started.elapsed().as_millis();

    Ok(ConversionReport {
        output_path: output_path.to_string_lossy().into_owned(),
        profile_id: profile.id.to_string(),
        profile_name: profile.display_name.to_string(),
        viewport_width: profile.width_px,
        viewport_height: profile.height_px,
        source_pages,
        output_pages: processed.pages.len(),
        color_pages_preserved: processed.color_pages_preserved,
        spreads_processed: processed.spreads_processed,
        strips_sliced: processed.strips_sliced,
        chapters_count: chapters.len(),
        output_bytes,
        elapsed_ms,
    })
}
