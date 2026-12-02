use super::*;

impl Manager {
    pub(super) fn record_exchange(&self, plan: &Plan) -> Result<()> {
        let saved = self.recoveries()?;
        let device = &self.device.info.id;
        let tx = self.ledger.unchecked_transaction()?;
        if !saved.is_empty() {
            // Only one free-space-first exchange can own the recovery bytes on this reader.
            // A retry may contain fewer books because some were already published or removed.
            let inputs = self.exchange_inputs()?;
            for copy in &plan.copies {
                if !inputs.iter().any(|(id, _)| id == &copy.change.volume_id) {
                    return fail(
                        "Finish or restore the earlier low-space exchange before freeing more books.",
                    );
                }
            }
            if plan.deletes.iter().any(|d| {
                !saved
                    .iter()
                    .any(|b| b.change.volume_id == d.change.volume_id && b.digest == d.digest)
            }) {
                return fail(
                    "Finish or restore the earlier low-space exchange before freeing more books.",
                );
            }
        } else {
            self.clear_recovery_inputs_if_done()?;
        }
        for book in &plan.deletes {
            self.save_recovery(book)?;
        }
        for copy in &plan.copies {
            tx.execute("INSERT INTO kobo_recovery_inputs(device,volume_id,digest) VALUES(?1,?2,?3)
                ON CONFLICT(device,volume_id) DO UPDATE SET digest=coalesce(kobo_recovery_inputs.digest,excluded.digest)",
                params![device,copy.change.volume_id,copy.digest])?;
            tx.execute(
                "UPDATE kobo_receipts SET assigned=1 WHERE device=? AND volume_id=?",
                params![device, copy.change.volume_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // A reviewed retry may revise one of the original inputs. Never enroll an unrelated volume,
    // and never finalize until every enrolled input matches its published bytes on the reader.
    pub(super) fn bind_reviewed_inputs(&self, selection: &Selection, plan: &Plan) -> Result<()> {
        for (id, previous) in self.exchange_inputs()? {
            if !selection.volumes.contains(&id) {
                continue;
            }
            let expected = match plan.copies.iter().find(|copy| copy.change.volume_id == id) {
                Some(copy) => Some(copy.digest.clone()),
                None => self.by_id(&id)?.digest,
            };
            if expected != previous {
                self.ledger.execute(
                    "UPDATE kobo_recovery_inputs SET digest=?3 WHERE device=?1 AND volume_id=?2",
                    params![self.device.info.id, id, expected],
                )?;
            }
        }
        Ok(())
    }

    fn exchange_inputs(&self) -> Result<Vec<(String, Option<String>)>> {
        Ok(self
            .ledger
            .prepare("SELECT volume_id,digest FROM kobo_recovery_inputs WHERE device=?")?
            .query_map([&self.device.info.id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn finalize_exchange(&self) -> Result<()> {
        let saved = self.recoveries()?;
        if saved.is_empty() {
            return self.clear_recovery_inputs_if_done();
        }
        let inputs = self.exchange_inputs()?;
        if inputs.is_empty() {
            return Ok(());
        }
        for (id, expected) in inputs {
            let r = self.by_id(&id)?;
            if expected.is_none() || r.pending.is_some() || r.digest != expected {
                return Ok(());
            }
            let path = self.device.book_path(&r.path, false)?;
            if existing_digest(&path)?.map(|(digest, _)| digest) != expected {
                return Ok(());
            }
        }
        for book in &saved {
            let path = self.device.book_path(&book.change.path, false)?;
            if plain(&path)?.is_some() {
                return Ok(());
            }
        }
        for book in &saved {
            self.clear_recovery(book)?;
        }
        self.clear_recovery_inputs_if_done()
    }
}
