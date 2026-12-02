use super::*;
use okuu_core::PackedVolumeRecord;

// The slot can change, but the reader's path and reading history belong to the same chapters.
fn move_receipt(tx: &rusqlite::Transaction<'_>, device: &str, from: &str, to: &str) -> Result<()> {
    for table in ["kobo_receipts", "kobo_recovery", "kobo_recovery_inputs"] {
        tx.execute(
            &format!("UPDATE {table} SET volume_id=?3 WHERE device=?1 AND volume_id=?2"),
            params![device, from, to],
        )?;
    }
    Ok(())
}

impl Manager {
    pub(super) fn series_plan(
        &self,
        series_id: &str,
    ) -> Result<(LibraryPlan, Vec<PackedVolumeRecord>)> {
        let (plan, records) = LibraryPlan::reconciled(&self.library, series_id)?;
        let mut current = BTreeMap::new();
        for volume in &records {
            current.insert(member_set(&plan, &volume.volume_key)?, volume.id.as_str());
        }
        let device = &self.device.info.id;
        let tx = self.ledger.unchecked_transaction()?;
        let assigned = tx
            .prepare(
                "SELECT volume_id,members,stage FROM kobo_receipts
                    WHERE device=? AND series_id=? AND assigned=1",
            )?
            .query_map(params![device, series_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut counts = BTreeMap::new();
        for (_, members, _) in &assigned {
            *counts.entry(members.clone()).or_insert(0) += 1;
        }
        let mut moves = Vec::new();
        for (old, members, stage) in assigned {
            let target = current
                .get(&members)
                .filter(|_| counts[&members] == 1)
                .map(|id| id.to_string())
                .unwrap_or_else(|| format!("unmatched:{stage}"));
            if old != target {
                moves.push((old, format!("moving:{stage}"), target));
            }
        }
        // Vacate every occupied slot together. A swap or cycle never needs a different device path.
        for (old, temporary, _) in &moves {
            move_receipt(&tx, device, old, temporary)?;
        }
        for (_, temporary, target) in &moves {
            tx.execute(
                "DELETE FROM kobo_receipts WHERE device=? AND volume_id=? AND assigned=0",
                params![device, target],
            )?;
            move_receipt(&tx, device, temporary, target)?;
        }
        tx.commit()?;
        Ok((plan, records))
    }

    pub(super) fn reserve(
        &self,
        volume: &PackedVolumeRecord,
        series: &str,
        members: &str,
        suffix: &str,
    ) -> Result<Receipt> {
        let device = &self.device.info.id;
        let assigned: bool = self.ledger.query_row(
            "SELECT EXISTS(SELECT 1 FROM kobo_receipts WHERE device=? AND volume_id=? AND assigned=1)",
            params![device,volume.id], |r| r.get(0))?;
        if assigned {
            self.ledger.execute(
                "UPDATE kobo_receipts SET title=?3 WHERE device=?1 AND volume_id=?2",
                params![device, volume.id, volume.display_title],
            )?;
            return self.by_id(&volume.id);
        }
        let duplicates: bool = self.ledger.query_row(
            "SELECT COUNT(*)>1 FROM kobo_receipts
            WHERE device=? AND series_id=? AND members=? AND assigned=1",
            params![device, volume.series_id, members],
            |r| r.get(0),
        )?;
        if duplicates {
            return fail(
                "Multiple existing reader copies contain these chapters. Their files and reading history have been preserved.",
            );
        }
        let existing_folder: Option<String> = self.ledger.query_row(
            "SELECT path FROM kobo_receipts WHERE device=? AND series_id=? AND assigned=1 LIMIT 1",
            params![self.device.info.id, volume.series_id], |r| r.get(0),
        ).optional()?;
        let slug = existing_folder
            .as_deref()
            .and_then(|p| p.split('/').nth(1))
            .map(str::to_owned)
            .unwrap_or_else(|| {
                format!(
                    "{}{}",
                    fat32_safe_slug(series, &volume.series_id),
                    &key(&volume.series_id)[4..12]
                )
            });
        let number = volume.series_index.to_string();
        let (whole, fract) = number.split_once('.').unwrap_or((&number, ""));
        let frac = if fract.is_empty() {
            String::new()
        } else {
            format!("-{fract}")
        };
        let mut path_id = key(&volume.id);
        let path = loop {
            let path = format!(
                "OkuuManga/{slug}/vol-{whole:0>3}{frac}-{}{suffix}",
                &path_id[..16]
            );
            let held: bool = self.ledger.query_row(
                "SELECT EXISTS(SELECT 1 FROM kobo_receipts WHERE device=? AND path=? AND volume_id<>?)",
                params![device,path,volume.id], |r| r.get(0))?;
            if !held {
                break path;
            }
            path_id = key(format!("{path_id}/{members}"));
        };
        self.ledger.execute(
            "INSERT INTO kobo_receipts(device,volume_id,path,title,series_id,members,stage)
             VALUES(?1,?2,?3,?4,?5,?6,lower(hex(randomblob(16))))
             ON CONFLICT(device,volume_id) DO UPDATE SET title=excluded.title,members=excluded.members,path=excluded.path
             WHERE kobo_receipts.assigned=0",
            params![device, volume.id, path, volume.display_title, volume.series_id, members],
        )?;
        self.by_id(&volume.id)
    }
}
