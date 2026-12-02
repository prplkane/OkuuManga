use super::*;

impl Manager {
    fn pin_path(&self, receipt: &Receipt) -> PathBuf {
        self.state.join("pending").join(key(&receipt.stage))
    }

    // Pin just the active transfer locally, independently of cache eviction. Cross-volume caches
    // use a verified copy when a hard link is unavailable.
    pub(super) fn pin_source(&self, receipt: &Receipt, copy: &Incoming) -> Result<PathBuf> {
        let pin = self.pin_path(receipt);
        if existing_digest(&pin)?.is_some_and(|(digest, _)| digest == copy.digest) {
            return Ok(pin);
        }
        let directory = pin.parent().unwrap();
        fs::create_dir_all(directory)?;
        let temp = tempfile::tempdir_in(directory)?;
        let candidate = temp.path().join("payload");
        if fs::hard_link(&copy.source, &candidate).is_err() {
            let mut file = File::create_new(&candidate)?;
            io::copy(&mut File::open(&copy.source)?, &mut file)?;
            file.sync_all()?;
        }
        if fingerprint(&candidate)? != (copy.digest.clone(), copy.change.bytes) {
            return fail("The local transfer source changed before staging.");
        }
        tempfile::TempPath::try_from_path(candidate)?
            .persist(&pin)
            .map_err(|e| e.error)?;
        sync_directory(directory)?;
        Ok(pin)
    }

    pub(super) fn unpin(&self, receipt: &Receipt) -> Result<()> {
        let pin = self.pin_path(receipt);
        if pin.try_exists()? {
            fs::remove_file(pin)?;
        }
        Ok(())
    }

    // A legacy partial can outlive its only verification source. Give its retry a fresh staging
    // name and preserve the unknown bytes. Only a verified partial contributes reclaimable space.
    pub(super) fn plan_discard(&self, r: &Receipt) -> Result<Discard> {
        let pending = r
            .pending
            .as_ref()
            .ok_or_else(|| Error::Message("Unowned partial transfer.".into()))?;
        let stage = self.stage_path(r, false)?;
        let mut verified = true;
        let mut bytes = 0;
        if let Some(meta) = plain(&stage)? {
            let pin = self.pin_path(r);
            let reference = if existing_digest(&pin)?.is_some_and(|(digest, _)| &digest == pending)
            {
                Some(pin)
            } else if let Some(cached) = &r.source {
                let cached = local_path(Path::new(cached), &self.device)?;
                existing_digest(&cached)?
                    .is_some_and(|(digest, _)| &digest == pending)
                    .then_some(cached)
            } else {
                None
            };
            verified = reference.is_some();
            if let Some(source) = reference {
                if !prefix_matches(&stage, &source)? {
                    return fail("A staging file changed outside OkuuManga. Transfer stopped.");
                }
                bytes = meta.len();
            }
        }
        Ok(Discard {
            change: Change {
                volume_id: r.volume_id.clone(),
                title: r.title.clone(),
                path: format!(
                    "{}/{}",
                    r.path.rsplit_once('/').unwrap().0,
                    stage.file_name().unwrap().to_string_lossy()
                ),
                bytes,
            },
            pending: pending.clone(),
            verified,
        })
    }

    pub(super) fn discard_stage(&self, discard: &Discard) -> Result<()> {
        let r = self.by_id(&discard.change.volume_id)?;
        let current = self.plan_discard(&r)?;
        if current.change.path != discard.change.path
            || current.pending != discard.pending
            || current.verified != discard.verified
            || current.change.bytes != discard.change.bytes
        {
            return fail("An interrupted transfer changed. Refresh the preview.");
        }
        let stage = self.stage_path(&r, false)?;
        if current.verified && plain(&stage)?.is_some() {
            self.device.verify()?;
            fs::remove_file(&stage)?;
            sync_directory(stage.parent().unwrap())?;
        }
        if !current.verified {
            for book in self
                .recoveries()?
                .iter()
                .filter(|b| b.change.volume_id == r.volume_id)
            {
                self.recovery_path(book)?;
            }
        }
        self.unpin(&r)?;
        self.ledger.execute("UPDATE kobo_receipts SET pending=NULL,source=NULL,
            stage=CASE WHEN ?3 THEN stage ELSE lower(hex(randomblob(16))) END WHERE device=?1 AND volume_id=?2",
            params![self.device.info.id, r.volume_id, current.verified])?;
        Ok(())
    }
}
