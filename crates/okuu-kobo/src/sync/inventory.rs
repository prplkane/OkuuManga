use super::*;

pub(super) enum FileCheck {
    Missing,
    Pending,
    Checked(String),
}

// Only browsing uses this stamp. Replacement, deletion, repair and recovery always read the file.
fn stamp(meta: &fs::Metadata) -> Option<String> {
    use std::time::UNIX_EPOCH;
    let modified = meta.modified().ok()?;
    let time = modified.duration_since(UNIX_EPOCH).ok()?;
    // A fresh FAT timestamp can still mask a second write in the same two-second interval.
    if time.subsec_nanos() == 0 && modified.elapsed().ok()? < Duration::from_secs(3) {
        return None;
    }
    let created = meta
        .created()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    Some(format!(
        "{}:{}:{:?}",
        meta.len(),
        time.as_nanos(),
        created.map(|t| t.as_nanos())
    ))
}

impl Manager {
    /// Check one pending book at a time so the desktop can release the reader lock between books.
    pub fn verify_status_book(&self, volume_id: &str) -> Result<()> {
        self.status_check(&self.by_id(volume_id)?, true)?;
        Ok(())
    }

    pub(super) fn forget_check(&self, path: &str) -> Result<()> {
        self.ledger.execute(
            "DELETE FROM kobo_file_checks WHERE device=? AND path=?",
            params![self.device.info.id, path],
        )?;
        Ok(())
    }

    pub(super) fn status_check(&self, receipt: &Receipt, verify: bool) -> Result<FileCheck> {
        let path = self.device.book_path(&receipt.path, false)?;
        let device = &self.device.info.id;
        let meta = plain(&path)?;
        let before = meta.as_ref().and_then(stamp);
        if let Some(mark) = &before
            && let Some(digest) = self
                .ledger
                .query_row(
                    "SELECT digest FROM kobo_file_checks WHERE device=? AND path=? AND stamp=?",
                    params![device, receipt.path, mark],
                    |row| row.get(0),
                )
                .optional()?
        {
            return Ok(FileCheck::Checked(digest));
        }
        self.forget_check(&receipt.path)?;
        let Some(meta) = meta else {
            return Ok(FileCheck::Missing);
        };
        if !verify {
            return Ok(FileCheck::Pending);
        }
        let (digest, size) = fingerprint(&path)?;
        let after = plain(&path)?;
        if size != meta.len()
            || !after.is_some_and(|m| {
                m.is_file()
                    && m.len() == size
                    && m.modified().ok() == meta.modified().ok()
                    && m.created().ok() == meta.created().ok()
            })
        {
            return fail(
                "The Kobo book changed during verification. Refresh the reader and try again.",
            );
        }
        if let Some(mark) = before {
            self.ledger.execute(
                "INSERT INTO kobo_file_checks(device,path,stamp,digest) VALUES(?,?,?,?)",
                params![device, receipt.path, mark, digest],
            )?;
        }
        Ok(FileCheck::Checked(digest))
    }

    pub(super) fn remember_sources(
        &self,
        plan: &LibraryPlan,
        volume_key: &str,
        digest: &str,
    ) -> Result<()> {
        let volume = plan
            .volumes
            .iter()
            .find(|v| v.volume_key == volume_key)
            .ok_or_else(|| Error::Message("The volume is no longer in the library plan.".into()))?;
        let tx = self.ledger.unchecked_transaction()?;
        for chapter in &volume.chapters {
            let item = &plan.sources[&chapter.id];
            tx.execute("INSERT OR IGNORE INTO reader_output_sources(digest,source_id,fingerprint) VALUES(?,?,?)",
                params![digest,item.id,item.source_fingerprint])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Recover an older receipt only when its membership and an existing local export both
    /// match the bytes observed on the device.
    pub(super) fn recover_inventory(&self, receipt: &Receipt, digest: &str) -> Result<()> {
        let known: bool = self.ledger.query_row(
            "SELECT EXISTS(SELECT 1 FROM reader_output_sources WHERE digest=?)",
            [digest],
            |r| r.get(0),
        )?;
        if known {
            return Ok(());
        }
        let Some(profile) = &self.device.info.profile_id else {
            return Ok(());
        };
        let existing: Option<(String,String,String)> = self.ledger.query_row(
            "SELECT v.series_id,v.volume_key,r.members FROM packed_volumes v JOIN kobo_receipts r ON v.id=r.volume_id
             WHERE r.device=? AND r.volume_id=? AND r.assigned=1", params![self.device.info.id,receipt.volume_id],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
        ).optional()?;
        let Some((series_id, volume_key, members)) = existing else {
            return Ok(());
        };
        let plan = LibraryPlan::load(&self.library, &series_id)?;
        let Some(volume) = plan.volumes.iter().find(|v| v.volume_key == volume_key) else {
            return Ok(());
        };
        if member_set(&plan, &volume_key)? != members {
            return Ok(());
        }
        let options = ConversionOptions {
            profile_id: profile.clone(),
            reading_direction: plan.series.reading_direction,
            auto_crop: plan.series.auto_crop,
            extension: if receipt.path.ends_with(".fxl.kepub.epub") {
                KepubExtension::FxlKepubEpub
            } else {
                KepubExtension::KepubEpub
            },
            ..Default::default()
        };
        let current =
            match plan.current_conversion(&self.library, volume, &receipt.volume_id, &options) {
                Ok(report) => report,
                // A disconnected or unreadable source cannot prove an older receipt's membership.
                Err(okuu_core::LibraryError::Io(_)) => None,
                Err(error) => return Err(error.into()),
            };
        if let Some(report) = current
            && fingerprint(Path::new(&report.output_path)).is_ok_and(|(hash, _)| hash == digest)
        {
            self.remember_sources(&plan, &volume_key, digest)?;
        }
        Ok(())
    }

    pub(super) fn save_inventory(&self, verified: &BTreeSet<String>) -> Result<()> {
        let tx = self.ledger.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO last_reader(slot,device,model) VALUES(1,?,?)",
            params![self.device.info.id, self.device.info.model],
        )?;
        tx.execute("DELETE FROM last_reader_outputs", [])?;
        for digest in verified {
            tx.execute("INSERT INTO last_reader_outputs VALUES(?)", [digest])?;
        }
        tx.commit()?;
        Ok(())
    }
}
