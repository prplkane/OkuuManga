use super::*;
use okuu_converter::archive::{
    MAX_ARCHIVE_ENTRIES, MAX_ENTRY_BYTES, MAX_TOTAL_BYTES, SUPPORTED_IMAGE_EXTENSIONS,
};
use okuu_converter::pipeline::{MAX_PAGE_HEIGHT, MAX_PAGE_WIDTH};
use okuu_metadata::library::register_source_with_metadata;
use quick_xml::escape::escape;
use std::io::Write;
use tempfile::{NamedTempFile, TempPath};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

impl Queue {
    /// Recover missing bylines from the original MangaDex release on an explicit user request.
    pub fn refresh_chapter_credits(&self, id: &str) -> Result<Job> {
        let job = self.job(id)?;
        if !job.can_refresh_credits {
            return Ok(job);
        }
        let (spec, expected): (String, String) = self.db.query_row(
            "SELECT source,output_hash FROM download_jobs WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let Source::MangaDex { chapter } = serde_json::from_str(&spec)? else {
            return Err(invalid("This chapter has no MangaDex release to look up."));
        };
        let item = self.library.get_source_item(
            job.source_id
                .as_deref()
                .ok_or_else(|| invalid("This download has no library chapter."))?,
        )?;
        if item.source_missing {
            return Err(invalid(
                "The original archive is unavailable. Reimport it to look up its credits.",
            ));
        }
        let fresh = self.mangadex_chapter(chapter)?;
        let authors = fresh.authors();
        if authors.is_empty() {
            return Err(invalid(
                "MangaDex lists no writer or artist for this release. Open it in Library to enter a cover byline.",
            ));
        }
        // The on-disk book may have been replaced while the provider request was in flight.
        if hash_file(Path::new(&item.source_path))?.0 != expected {
            return Err(invalid(
                "The local archive has changed. Review its credits in Library.",
            ));
        }
        let label = fresh
            .title
            .strip_prefix(&fresh.series)
            .and_then(|rest| rest.strip_prefix(" - "))
            .unwrap_or(&fresh.title);
        self.library.transaction(|db| {
            let current = db.get_source_item(&item.id)?;
            if current.source_fingerprint != item.source_fingerprint {
                return Err(okuu_core::LibraryError::InvalidInput(
                    "The chapter changed during the lookup. Review it again.".into(),
                ));
            }
            db.record_source_metadata(&current, Some(label), &authors)
        })?;
        // Mark the receipt after saving the credits. An interrupted lookup can safely repeat.
        self.db.execute(
            "UPDATE download_jobs SET metadata=?,title=? WHERE id=? AND state='complete'",
            params![serde_json::to_string(&fresh)?, fresh.title, id],
        )?;
        self.job(id)
    }

    pub(super) fn validate_part(&self, path: &Path, page: bool) -> Result<()> {
        if page {
            let mut image = image::ImageReader::open(path)?.with_guessed_format()?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(MAX_PAGE_WIDTH);
            limits.max_image_height = Some(MAX_PAGE_HEIGHT);
            limits.max_alloc =
                Some(okuu_core::ConversionOptions::default().memory_budget_bytes as u64);
            image.limits(limits);
            let page = image.decode().map_err(|_| {
                invalid("The provider returned an unreadable or oversized page image.")
            })?;
            if page.width() == 0 || page.height() == 0 {
                return Err(invalid("Empty page image."));
            }
            return Ok(());
        }
        let mut zip = ZipArchive::new(File::open(path)?)?;
        if zip.len() > MAX_ARCHIVE_ENTRIES {
            return Err(invalid("Chapter archive contains too many entries."));
        }
        let mut total = 0;
        let mut pages = 0;
        for i in 0..zip.len() {
            let entry = zip.by_index(i)?;
            if entry.is_dir() {
                continue;
            }
            if entry.enclosed_name().is_none() {
                return Err(invalid("Invalid path in chapter archive."));
            }
            let size = entry.size();
            if size > MAX_ENTRY_BYTES || size > MAX_TOTAL_BYTES - total {
                return Err(invalid("Chapter archive exceeds library limits."));
            }
            let is_page = entry.name()?.rsplit_once('.').is_some_and(|(_, ext)| {
                SUPPORTED_IMAGE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
            });
            if is_page {
                if size == 0 {
                    return Err(invalid("Chapter archive contains an empty page."));
                }
                pages += 1;
            }
            // Stream to EOF to verify CRC and size without extracting provider paths.
            if io::copy(&mut entry.take(size + 1), &mut io::sink())? != size {
                return Err(invalid("Chapter archive has a truncated entry."));
            }
            total += size;
        }
        if pages == 0 {
            return Err(invalid("Acquisition is not a supported chapter archive."));
        }
        Ok(())
    }

    pub(super) fn recover_publication(&self, id: &str, work: &Path) -> Result<bool> {
        let saved:Option<(String,String)>=self.db.query_row("SELECT output_name,output_hash FROM download_jobs WHERE id=? AND output_hash IS NOT NULL",[id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let Some((name, digest)) = saved else {
            return Ok(false);
        };
        let dest = self.destination(id, &name)?;
        if !regular(&dest)? {
            let ready = work.join("ready.cbz");
            if !regular(&ready)? || hash_file(&ready)?.0 != digest {
                return Ok(false);
            }
            TempPath::try_from_path(ready)?
                .persist_noclobber(&dest)
                .map_err(|e| e.error)?;
            sync_dir(dest.parent().unwrap())?;
        }
        if hash_file(&dest)?.0 != digest {
            return Err(invalid(
                "The published chapter was changed outside the downloader.",
            ));
        }
        let metadata: Option<String> = self.db.query_row(
            "SELECT metadata FROM download_jobs WHERE id=?",
            [id],
            |row| row.get(0),
        )?;
        let chapter: Chapter = metadata
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?
            .unwrap_or_default();
        let title = (!chapter.title.trim().is_empty()).then_some(chapter.title.as_str());
        let source =
            register_source_with_metadata(&self.library, &dest, title, &chapter.authors())?;
        // The final archive and its publication receipt survive a crash during import or cleanup.
        for file in fs::read_dir(work)? {
            let entry = file?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if (name == "ready.cbz"
                || name
                    .strip_suffix(".part")
                    .is_some_and(|s| s.len() == 5 && s.bytes().all(|c| c.is_ascii_digit())))
                && regular(&entry.path())?
            {
                fs::remove_file(entry.path())?;
            }
        }
        self.db.execute("UPDATE download_jobs SET state='complete',source_id=?,reason=NULL,retry_at=NULL WHERE id=?",params![source.id,id])?;
        Ok(true)
    }

    fn destination(&self, id: &str, name: &str) -> Result<PathBuf> {
        if !name.ends_with(".cbz")
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        {
            return Err(invalid("Invalid managed archive name."));
        }
        let books = managed_dir(&self.root.join("books"))?;
        Ok(managed_dir(&books.join(id))?.join(name))
    }

    pub(super) fn publish(
        &self,
        id: &str,
        source: &Source,
        chapter: &Chapter,
        work: &Path,
    ) -> Result<()> {
        let parts = self.parts(id)?;
        let mut archive = NamedTempFile::new_in(work)?;
        if matches!(source, Source::MangaDex { .. }) {
            let mut writer = ZipWriter::new(archive.as_file_mut());
            let options =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            writer.start_file("ComicInfo.xml", options)?;
            let mut xml = format!(
                "<ComicInfo><Series>{}</Series><Title>{}</Title><Number>{}</Number><Volume>{}</Volume><LanguageISO>{}</LanguageISO>",
                escape(&chapter.series),
                escape(&chapter.title),
                escape(&chapter.number),
                escape(&chapter.volume),
                escape(&chapter.language)
            );
            for (tag, names) in [
                ("Writer", &chapter.writers),
                ("Penciller", &chapter.artists),
            ] {
                if !names.is_empty() {
                    xml.push_str(&format!("<{tag}>{}</{tag}>", escape(names.join(", "))));
                }
            }
            xml.push_str("</ComicInfo>");
            writer.write_all(xml.as_bytes())?;
            for part in &parts {
                writer.start_file(&part.name, options)?;
                copy_verified(part, work, &mut writer)?;
            }
            writer.finish()?;
        } else {
            let [part] = parts.as_slice() else {
                return Err(invalid("Expected one acquisition archive."));
            };
            copy_verified(part, work, &mut archive)?;
        }
        archive.as_file().sync_all()?;
        let digest = hash_file(archive.path())?.0;
        let name = format!("{}.cbz", okuu_core::fat32_safe_slug(&chapter.title, id));
        let dest = self.destination(id, &name)?;
        if regular(&dest)? {
            return Err(invalid("A file already occupies the chapter destination."));
        }
        let ready = work.join("ready.cbz");
        regular(&ready)?;
        archive.persist(&ready).map_err(|e| e.error)?;
        sync_dir(work)?;
        self.db.execute(
            "UPDATE download_jobs SET output_name=?,output_hash=? WHERE id=?",
            params![name, digest, id],
        )?;
        if !self.recover_publication(id, work)? {
            return Err(invalid("Could not verify the staged chapter."));
        }
        Ok(())
    }
}

fn copy_verified(part: &Part, work: &Path, output: &mut impl Write) -> Result<()> {
    let path = part_path(work, part.number);
    if !part.done || !regular(&path)? {
        return Err(invalid("A chapter part is incomplete."));
    }
    let mut hash = Sha256::new();
    let mut input = File::open(path)?;
    let mut buf = [0; 64 * 1024];
    let mut bytes = 0;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        output.write_all(&buf[..n])?;
        bytes += n as u64;
    }
    if bytes != part.saved || part.digest.as_deref() != Some(&format!("{:x}", hash.finalize())) {
        return Err(invalid("A saved chapter part changed before publication."));
    }
    Ok(())
}
