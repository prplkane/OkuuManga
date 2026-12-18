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
    convert(
        &[ChapterSourceInput {
            chapter_title: metadata.title.clone(),
            path: input_path.to_owned(),
        }],
        output_path,
        metadata,
        options,
        true,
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
    convert(chapters_input, output_path, metadata, options, false)
}

// Folder imports follow links. A nested chapter may live outside the canonical
// root, and a direct path to that chapter is just as much an input as its alias.
fn folder_contains_output(
    root: PathBuf,
    parent: &Path,
    target: Option<&Path>,
) -> std::io::Result<bool> {
    let contains =
        |dir: &Path| parent.starts_with(dir) || target.is_some_and(|p| p.starts_with(dir));
    let mut pending = vec![root];
    let mut visited = std::collections::HashSet::new();
    while let Some(dir) = pending.pop() {
        if contains(&dir) {
            return Ok(true);
        }
        if !visited.insert(dir.clone()) {
            continue;
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            // The enclosing directory already covers every ordinary file.
            if !kind.is_dir() && !kind.is_symlink() {
                continue;
            }
            let path = entry.path().canonicalize()?;
            if target == Some(path.as_path()) {
                return Ok(true);
            }
            if path.is_dir() && !archive::should_ignore_entry(&entry.file_name().to_string_lossy())
            {
                pending.push(path);
            }
        }
    }
    Ok(false)
}

/// Resolve both the target and the directory entry that an atomic rename
/// would replace before creating any folders or temporary files.
pub fn validate_output_path(
    inputs: &[ChapterSourceInput],
    output: &Path,
) -> Result<(), ConvertError> {
    let absolute = std::path::absolute(output)?;
    let target = match fs::canonicalize(&absolute) {
        Ok(path) => Some(path),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(err.into()),
    };
    let mut parent = absolute.parent().unwrap_or(&absolute);
    let resolved_parent = loop {
        match fs::canonicalize(parent) {
            Ok(path) => break path,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // An unresolved ../ can enter the source tree once its parents are created.
                if parent.file_name().is_none() {
                    return Err(err.into());
                }
                parent = parent.parent().ok_or(err)?;
            }
            Err(err) => return Err(err.into()),
        }
    };
    for input in inputs {
        let root = match input.path.canonicalize() {
            Ok(path) => path,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(ConvertError::InputNotFound(
                    input.path.display().to_string(),
                ));
            }
            Err(err) => return Err(err.into()),
        };
        if target.as_ref() == Some(&root) {
            return Err(ConvertError::OutputIsInput(output.display().to_string()));
        }
        if root.is_dir() && folder_contains_output(root, &resolved_parent, target.as_deref())? {
            return Err(ConvertError::OutputInSource(output.display().to_string()));
        }
    }
    Ok(())
}

fn convert(
    inputs: &[ChapterSourceInput],
    output_path: &Path,
    metadata: &BookMetadata,
    options: &ConversionOptions,
    standalone: bool,
) -> Result<ConversionReport, ConvertError> {
    let started = Instant::now();
    let profile = KoboModelProfile::by_id(&options.profile_id)
        .ok_or_else(|| ConvertError::UnknownProfile(options.profile_id.clone()))?;
    if inputs.is_empty() {
        return Err(ConvertError::EmptySource(metadata.title.clone()));
    }
    validate_output_path(inputs, output_path)?;
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut source_pages = 0;
    let mut output_pages = 0;
    let mut color_pages_preserved = 0;
    let mut spreads_processed = 0;
    let mut strips_sliced = 0;
    let mut chapters_count = 0;

    kepub::stream_package(output_path, metadata, profile, options, |write| {
        let mut combined = Sha256::new();
        let mut chapters = Vec::new();
        let mut source_hash = String::new();
        for ch in inputs {
            let start_output_page = output_pages;
            let mut names = Vec::new();
            let mut offsets = Vec::new();
            source_hash = pipeline::process_source(
                &ch.path,
                profile,
                options,
                source_pages == 0,
                |name, result| {
                    if inputs.len() == 1 {
                        names.push(name);
                        offsets.push(output_pages);
                    }
                    source_pages += 1;
                    spreads_processed += usize::from(result.was_spread);
                    strips_sliced += usize::from(result.was_sliced_strip);
                    for page in result.outputs {
                        color_pages_preserved += usize::from(page.is_color);
                        output_pages += 1;
                        write(&page)?;
                    }
                    Ok(())
                },
            )?;
            let nested = archive::infer_subfolder_chapters(names.iter().map(String::as_str));
            if nested.is_empty() {
                chapters.push(ChapterMarker {
                    title: ch.chapter_title.clone(),
                    start_output_page,
                });
            } else {
                chapters.extend(nested.into_iter().map(|(title, idx)| ChapterMarker {
                    title,
                    start_output_page: offsets[idx],
                }));
            }
            combined.update(source_hash.as_bytes());
            combined.update(b"|");
        }
        chapters_count = chapters.len();
        // Preserve existing identifiers for both standalone and packed books.
        let content_hash = if standalone {
            source_hash
        } else {
            format!("{:x}", combined.finalize())
        };
        Ok((content_hash, chapters))
    })?;
    let (output_sha256, output_bytes) = ConversionReport::hash_output(output_path)?;
    Ok(ConversionReport {
        output_path: output_path.to_string_lossy().into_owned(),
        profile_id: profile.id.to_string(),
        profile_name: profile.display_name.to_string(),
        viewport_width: profile.width_px,
        viewport_height: profile.height_px,
        source_pages,
        output_pages,
        color_pages_preserved,
        spreads_processed,
        strips_sliced,
        chapters_count,
        output_bytes,
        output_sha256,
        elapsed_ms: started.elapsed().as_millis(),
    })
}
