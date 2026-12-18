use super::*;
use std::collections::HashSet;
use std::path::PathBuf;

struct Entry<T> {
    name: String,
    location: T,
    size: u64,
}
fn add<T>(
    entries: &mut Vec<Entry<T>>,
    total: &mut u64,
    name: String,
    location: T,
    size: u64,
) -> Result<(), ConvertError> {
    if should_ignore_entry(&name) {
        return Ok(());
    }
    if entries.len() >= MAX_ARCHIVE_ENTRIES {
        return Err(ConvertError::ArchiveSafetyLimit(format!(
            "exceeded {MAX_ARCHIVE_ENTRIES} entries"
        )));
    }
    validate_page_extension_and_nonempty(&name, size)?;
    *total = total.saturating_add(size);
    if *total > MAX_TOTAL_BYTES {
        return Err(ConvertError::ArchiveSafetyLimit(format!(
            "archive exceeds {MAX_TOTAL_BYTES} uncompressed bytes"
        )));
    }
    entries.push(Entry {
        name,
        location,
        size,
    });
    Ok(())
}
fn read_page<T>(reader: impl Read, entry: Entry<T>) -> Result<RawSourcePage, ConvertError> {
    let mut bytes = Vec::with_capacity(entry.size.min(16 * 1024 * 1024) as usize);
    reader.take(entry.size + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != entry.size {
        return Err(ConvertError::CorruptOrUnsupportedPage {
            entry_name: entry.name,
            reason: "Page size differs from its source listing.".into(),
        });
    }
    Ok(RawSourcePage {
        entry_name: entry.name,
        bytes,
    })
}
fn directory_entries(root: &Path) -> Result<Vec<Entry<PathBuf>>, ConvertError> {
    fn walk(
        root: &Path,
        dir: &Path,
        entries: &mut Vec<Entry<PathBuf>>,
        total: &mut u64,
        parents: &mut HashSet<PathBuf>,
    ) -> Result<(), ConvertError> {
        let canonical = dir.canonicalize()?;
        if !parents.insert(canonical.clone()) {
            return Err(ConvertError::ArchiveSafetyLimit(
                "A folder link points back into its parent.".into(),
            ));
        }
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let name = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if should_ignore_entry(&name) {
                continue;
            }
            let meta = fs::metadata(&path)?;
            if meta.is_dir() {
                walk(root, &path, entries, total, parents)?;
            } else {
                add(entries, total, name, path, meta.len())?;
            }
        }
        parents.remove(&canonical);
        Ok(())
    }
    let mut entries = Vec::new();
    walk(root, root, &mut entries, &mut 0, &mut HashSet::new())?;
    Ok(entries)
}
fn zip_entries(archive: &mut zip::ZipArchive<File>) -> Result<Vec<Entry<usize>>, ConvertError> {
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(ConvertError::ArchiveSafetyLimit(format!(
            "archive has {} entries (limit {MAX_ARCHIVE_ENTRIES})",
            archive.len()
        )));
    }
    let mut entries = Vec::new();
    let mut total = 0;
    for i in 0..archive.len() {
        let raw = archive
            .by_index_raw(i)
            .map_err(|e| ConvertError::Archive(e.to_string()))?;
        if !raw.is_dir() {
            let name = raw
                .name()
                .map_err(|e| ConvertError::Archive(e.to_string()))?
                .replace('\\', "/");
            add(&mut entries, &mut total, name, i, raw.size())?;
        }
    }
    Ok(entries)
}
fn open_zip(path: &Path) -> Result<zip::ZipArchive<File>, ConvertError> {
    zip::ZipArchive::new(File::open(path)?).map_err(|e| ConvertError::Archive(e.to_string()))
}
fn zip_page(
    zip: &mut zip::ZipArchive<File>,
    entry: Entry<usize>,
) -> Result<RawSourcePage, ConvertError> {
    let reader = zip
        .by_index(entry.location)
        .map_err(|e| ConvertError::Archive(e.to_string()))?;
    read_page(reader, entry)
}
/// Load one entry at a time in display order, even for a solid 7z archive.
fn read_ordered<T>(
    mut entries: Vec<Entry<T>>,
    path: &Path,
    mut read: impl FnMut(Entry<T>) -> Result<RawSourcePage, ConvertError>,
    mut consume: impl FnMut(RawSourcePage) -> Result<(), ConvertError>,
) -> Result<(), ConvertError> {
    if entries.is_empty() {
        return Err(ConvertError::EmptySource(path.display().to_string()));
    }
    entries.sort_by(|a, b| natural_path_cmp(&a.name, &b.name));
    for entry in entries {
        consume(read(entry)?)?;
    }
    Ok(())
}

pub(crate) fn visit_pages(
    path: &Path,
    consume: impl FnMut(RawSourcePage) -> Result<(), ConvertError>,
) -> Result<(), ConvertError> {
    if path.is_dir() {
        return read_ordered(
            directory_entries(path)?,
            path,
            |e| read_page(File::open(&e.location)?, e),
            consume,
        );
    }
    match archive_format(path)? {
        ArchiveFormat::Zip => {
            let mut zip = open_zip(path)?;
            read_ordered(
                zip_entries(&mut zip)?,
                path,
                |e| zip_page(&mut zip, e),
                consume,
            )
        }
        ArchiveFormat::SevenZip => {
            // Decompress solid archives once in storage order. Seek in natural order.
            use std::io::{Seek, SeekFrom, Write};
            let mut spool = tempfile::tempfile()?;
            let mut entries = Vec::new();
            visit_7z_pages(path, |page| {
                entries.push(Entry {
                    name: page.entry_name,
                    location: spool.stream_position()?,
                    size: page.bytes.len() as u64,
                });
                spool.write_all(&page.bytes)?;
                Ok(())
            })?;
            read_ordered(
                entries,
                path,
                |e| {
                    spool.seek(SeekFrom::Start(e.location))?;
                    read_page((&mut spool).take(e.size), e)
                },
                consume,
            )
        }
    }
}

fn select<T>(
    mut entries: Vec<Entry<T>>,
    index: usize,
    path: &Path,
) -> Result<(Entry<T>, usize), ConvertError> {
    if entries.is_empty() {
        return Err(ConvertError::EmptySource(path.display().to_string()));
    }
    let count = entries.len();
    entries.sort_by(|a, b| natural_path_cmp(&a.name, &b.name));
    let entry = entries
        .into_iter()
        .nth(index)
        .ok_or(ConvertError::PageOutOfRange {
            page: index.saturating_add(1),
            total: count,
        })?;
    Ok((entry, count))
}
/// Read one naturally ordered source page. ZIP and folder previews only load the selected image.
pub fn source_page(path: &Path, index: usize) -> Result<(RawSourcePage, usize), ConvertError> {
    if path.is_dir() {
        let (entry, count) = select(directory_entries(path)?, index, path)?;
        return Ok((read_page(File::open(&entry.location)?, entry)?, count));
    }
    match archive_format(path)? {
        ArchiveFormat::Zip => {
            let mut zip = open_zip(path)?;
            let (entry, count) = select(zip_entries(&mut zip)?, index, path)?;
            Ok((zip_page(&mut zip, entry)?, count))
        }
        ArchiveFormat::SevenZip => {
            let mut archive =
                sevenz_rust2::ArchiveReader::open(path, sevenz_rust2::Password::empty())
                    .map_err(|e| ConvertError::Archive(e.to_string()))?;
            let files = &archive.archive().files;
            if files.len() > MAX_ARCHIVE_ENTRIES {
                return Err(ConvertError::ArchiveSafetyLimit(format!(
                    "archive exceeds {MAX_ARCHIVE_ENTRIES} entries"
                )));
            }
            let mut entries = Vec::new();
            let mut total = 0;
            for (ordinal, raw) in files.iter().enumerate().filter(|(_, f)| !f.is_directory()) {
                add(
                    &mut entries,
                    &mut total,
                    raw.name().replace('\\', "/"),
                    ordinal,
                    raw.size(),
                )?;
            }
            let (entry, count) = select(entries, index, path)?;
            let name = files[entry.location].name().to_owned();
            let occurrence = files[..entry.location]
                .iter()
                .filter(|f| !f.is_directory() && f.name() == name)
                .count();
            let mut matched = 0;
            let mut bytes = None;
            archive
                .for_each_entries(|raw, reader| {
                    if raw.is_directory() || raw.name() != name {
                        return Ok(true);
                    }
                    if matched == occurrence {
                        let mut data = Vec::new();
                        reader
                            .take(entry.size + 1)
                            .read_to_end(&mut data)
                            .map_err(|e| sevenz_rust2::Error::Other(e.to_string().into()))?;
                        bytes = Some(data);
                        return Ok(false);
                    }
                    matched += 1;
                    Ok(true)
                })
                .map_err(|e| ConvertError::Archive(e.to_string()))?;
            let bytes = bytes
                .filter(|b| b.len() as u64 == entry.size)
                .ok_or_else(|| ConvertError::Archive(format!("Could not read {}", entry.name)))?;
            Ok((
                RawSourcePage {
                    entry_name: entry.name,
                    bytes,
                },
                count,
            ))
        }
    }
}

/// Validate an already-open ZIP, including downloads with temporary file names.
pub fn validate_zip_pages(zip: &mut zip::ZipArchive<File>) -> Result<usize, ConvertError> {
    let entries = zip_entries(zip)?;
    if entries.is_empty() {
        return Err(ConvertError::EmptySource("ZIP archive".into()));
    }
    let count = entries.len();
    for entry in entries {
        validate_page(&zip_page(zip, entry)?)?;
    }
    Ok(count)
}

fn validate_page(raw: &RawSourcePage) -> Result<(), ConvertError> {
    crate::pipeline::decode_page(raw)?;
    Ok(())
}

/// Decode each source image before a batch is approved. Only one page is held at a time.
pub fn validate_source(path: &Path) -> Result<usize, ConvertError> {
    let mut count = 0;
    let mut validate = |raw: RawSourcePage| {
        validate_page(&raw)?;
        count += 1;
        Ok(())
    };
    if path.is_dir() {
        for entry in directory_entries(path)? {
            validate(read_page(File::open(&entry.location)?, entry)?)?;
        }
    } else {
        match archive_format(path)? {
            ArchiveFormat::Zip => return validate_zip_pages(&mut open_zip(path)?),
            ArchiveFormat::SevenZip => visit_7z_pages(path, validate)?,
        }
    }
    if count == 0 {
        return Err(ConvertError::EmptySource(path.display().to_string()));
    }
    Ok(count)
}
