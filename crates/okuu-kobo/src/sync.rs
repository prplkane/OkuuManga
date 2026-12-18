use crate::database::{self, DatabaseInfo, Index, Metadata};
use crate::device::plain;

mod exchange;
mod identity;
mod inventory;
mod staging;
use crate::{Device, DeviceInfo, Error, Result, fail, fingerprint, key};
use okuu_core::{
    ConversionOptions, KepubExtension, KoboModelProfile, LibraryDb, SpreadMode, fat32_safe_slug,
};
use okuu_metadata::library::LibraryPlan;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Selection {
    pub volumes: Vec<String>,
    pub remove_finished: bool,
    pub allow_newer_schema: bool,
    pub fallback_profile: Option<String>,
    pub extension: KepubExtension,
    pub spread_mode: SpreadMode,
    pub auto_crop: Option<bool>,
    pub slice_long_strips: Option<bool>,
    pub neutral_contrast: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CoverSource {
    pub id: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CatalogVolume {
    pub id: String,
    pub title: String,
    pub series: String,
    pub number: f64,
    pub cover: Option<CoverSource>,
}

#[derive(Debug, Serialize)]
pub struct BookStatus {
    pub volume_id: String,
    pub title: String,
    pub path: String,
    pub state: String,
    pub percent: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub device: DeviceInfo,
    pub database: DatabaseInfo,
    pub available_bytes: u64,
    pub library: Vec<CatalogVolume>,
    pub books: Vec<BookStatus>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pending_verification: Vec<String>,
    pub recoverable: Vec<Change>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub volume_id: String,
    pub title: String,
    pub path: String,
    pub bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct Preview {
    pub token: String,
    pub incoming: Vec<Change>,
    pub removals: Vec<Change>,
    pub discarded_partials: Vec<Change>,
    pub available_bytes: u64,
    pub staging_bytes: u64,
    pub reclaim_bytes: u64,
    pub net_free_bytes: i64,
    pub shortfall_bytes: u64,
    pub remaining_shortfall_bytes: u64,
    pub database: DatabaseInfo,
}

#[derive(Debug, Serialize)]
pub struct RepairResult {
    pub updated: usize,
    pub backup: Option<PathBuf>,
}

#[derive(Debug, Clone)]
struct Receipt {
    volume_id: String,
    path: String,
    title: String,
    digest: Option<String>,
    pending: Option<String>,
    source: Option<String>,
    stage: String,
}

const RECEIPT_COLUMNS: &str = "volume_id, path, title, digest, pending, source, stage";
fn receipt(row: &rusqlite::Row<'_>) -> rusqlite::Result<Receipt> {
    Ok(Receipt {
        volume_id: row.get(0)?,
        path: row.get(1)?,
        title: row.get(2)?,
        digest: row.get(3)?,
        pending: row.get(4)?,
        source: row.get(5)?,
        stage: row.get(6)?,
    })
}

fn member_set(plan: &LibraryPlan, volume_key: &str) -> Result<String> {
    let volume = plan
        .volumes
        .iter()
        .find(|v| v.volume_key == volume_key)
        .ok_or_else(|| Error::Message("The library volume plan changed.".into()))?;
    let mut members: Vec<_> = volume.chapters.iter().map(|c| c.id.as_str()).collect();
    members.sort_unstable();
    Ok(key(members.join("\0")))
}

struct Incoming {
    change: Change,
    source: PathBuf,
    digest: String,
    previous: Option<String>,
    old_bytes: u64,
    staged: u64,
}
struct Discard {
    change: Change,
    pending: String,
    verified: bool,
}
struct Removal {
    change: Change,
    digest: String,
}
struct Plan {
    preview: Preview,
    copies: Vec<Incoming>,
    deletes: Vec<Removal>,
    discards: Vec<Discard>,
}

pub struct Manager {
    device: Device,
    library: LibraryDb,
    ledger: Connection,
    cache: PathBuf,
    state: PathBuf,
    _lock: File,
}

fn local_path(path: &Path, device: &Device) -> Result<PathBuf> {
    let path = std::path::absolute(path)?;
    let mut ancestor = path.as_path();
    while !ancestor.try_exists()? {
        ancestor = ancestor
            .parent()
            .ok_or_else(|| Error::Message("Missing local library directory.".into()))?;
    }
    let rest = path.strip_prefix(ancestor).unwrap();
    if rest
        .components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return fail("Invalid local library or cache directory.");
    }
    let mut resolved = ancestor.canonicalize()?;
    if !rest.as_os_str().is_empty() {
        resolved.push(rest);
    }
    if resolved.starts_with(device.root()) {
        return fail("Choose a local library and cache outside the Kobo mount.");
    }
    Ok(resolved)
}

fn existing_digest(path: &Path) -> Result<Option<(String, u64)>> {
    match plain(path)? {
        None => Ok(None),
        Some(m) if m.is_file() => Ok(Some(fingerprint(path)?)),
        Some(_) => fail("A file path is occupied by a directory."),
    }
}

pub(crate) fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

impl Manager {
    /// Hold this manager's per-device sync lock until the operating system confirms removal.
    pub fn check_idle_for_eject(&self) -> Result<()> {
        self.device.verify()?;
        if self.ledger.query_row("SELECT EXISTS(SELECT 1 FROM kobo_recovery WHERE device=?1 UNION ALL SELECT 1 FROM kobo_receipts WHERE device=?1 AND pending IS NOT NULL)",[&self.device.info.id],|r|r.get::<_,bool>(0))? {
            return fail("Finish or recover the interrupted Kobo transfer before ejecting.");
        }
        Ok(())
    }
    pub fn open(device: Device, db: &Path, cache: &Path) -> Result<Self> {
        device.verify()?;
        let db = local_path(db, &device)?;
        let cache = local_path(cache, &device)?;
        let state = local_path(&db.with_extension("kobo").join(&device.info.id), &device)?;
        fs::create_dir_all(&state)?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(state.join("sync.lock"))?;
        lock.try_lock().map_err(|_| {
            Error::Message("This Kobo is already in use by another sync operation.".into())
        })?;
        let library = LibraryDb::open(&db)?;
        let mut ledger = Connection::open(&db)?;
        ledger.busy_timeout(Duration::from_secs(5))?;
        let schema = ledger.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        schema.execute_batch(
            "CREATE TABLE IF NOT EXISTS kobo_receipts(
          device TEXT NOT NULL, volume_id TEXT NOT NULL, path TEXT COLLATE NOCASE NOT NULL,
          series_id TEXT NOT NULL, members TEXT NOT NULL, assigned INTEGER NOT NULL DEFAULT 0,
          title TEXT NOT NULL, digest TEXT, pending TEXT, source TEXT, stage TEXT NOT NULL,
          PRIMARY KEY(device,volume_id), UNIQUE(device,path));
          CREATE TABLE IF NOT EXISTS kobo_file_checks(
          device TEXT NOT NULL,path TEXT NOT NULL,stamp TEXT NOT NULL,digest TEXT NOT NULL,
          PRIMARY KEY(device,path));
          CREATE TABLE IF NOT EXISTS kobo_recovery(device TEXT NOT NULL,volume_id TEXT NOT NULL,
          digest TEXT NOT NULL,bytes INTEGER NOT NULL,PRIMARY KEY(device,volume_id));
          CREATE TABLE IF NOT EXISTS kobo_recovery_inputs(device TEXT NOT NULL,volume_id TEXT NOT NULL,digest TEXT,
          PRIMARY KEY(device,volume_id));",
        )?;
        if !schema.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('kobo_recovery_inputs') WHERE name='digest')", [], |row| row.get::<_,bool>(0))? {
            schema.execute_batch("ALTER TABLE kobo_recovery_inputs ADD COLUMN digest TEXT;
                UPDATE kobo_recovery_inputs SET digest=(SELECT pending FROM kobo_receipts r
                    WHERE r.device=kobo_recovery_inputs.device AND r.volume_id=kobo_recovery_inputs.volume_id);
                UPDATE kobo_receipts SET assigned=1 WHERE EXISTS(SELECT 1 FROM kobo_recovery_inputs i
                    WHERE i.device=kobo_receipts.device AND i.volume_id=kobo_receipts.volume_id);")?;
        }
        schema.commit()?;
        Ok(Self {
            device,
            library,
            ledger,
            cache,
            state,
            _lock: lock,
        })
    }

    fn catalog(&self) -> Result<Vec<CatalogVolume>> {
        let mut list = Vec::new();
        for series in self.library.list_series()? {
            let (plan, records) = self.series_plan(&series.id)?;
            let covers: BTreeMap<_, _> = plan
                .volumes
                .iter()
                .filter_map(|volume| {
                    let first = volume.chapters.first()?;
                    let source = plan.sources.get(&first.id)?;
                    Some((volume.volume_key.as_str(), source))
                })
                .collect();
            list.extend(records.into_iter().map(|v| CatalogVolume {
                id: v.id,
                title: v.display_title,
                series: series.title.clone(),
                number: v.series_index,
                cover: covers.get(v.volume_key.as_str()).map(|source| CoverSource {
                    id: source.id.clone(),
                    version: source.source_fingerprint.clone(),
                }),
            }));
        }
        Ok(list)
    }

    fn receipts(&self) -> Result<Vec<Receipt>> {
        let sql =
            format!("SELECT {RECEIPT_COLUMNS} FROM kobo_receipts WHERE device=? ORDER BY path");
        Ok(self
            .ledger
            .prepare(&sql)?
            .query_map([&self.device.info.id], receipt)?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn by_id(&self, id: &str) -> Result<Receipt> {
        let sql =
            format!("SELECT {RECEIPT_COLUMNS} FROM kobo_receipts WHERE device=? AND volume_id=?");
        Ok(self
            .ledger
            .query_row(&sql, params![self.device.info.id, id], receipt)?)
    }

    // A crash can separate an atomic rename from its local SQLite acknowledgment.
    fn recognize_published(&self) -> Result<()> {
        for r in self.receipts()?.into_iter().filter(|r| r.pending.is_some()) {
            let path = self.device.book_path(&r.path, false)?;
            if let Some((hash, _)) = existing_digest(&path)?
                && Some(&hash) == r.pending.as_ref()
            {
                self.acknowledge(&r.volume_id, &hash)?;
            }
        }
        Ok(())
    }

    fn acknowledge(&self, id: &str, hash: &str) -> Result<()> {
        let receipt = self.by_id(id)?;
        self.forget_check(&receipt.path)?;
        self.unpin(&receipt)?;
        self.ledger.execute("UPDATE kobo_receipts SET assigned=1,digest=?3,pending=NULL,source=NULL WHERE device=?1 AND volume_id=?2",
            params![self.device.info.id,id,hash])?;
        Ok(())
    }

    pub fn status(&self, allow_newer: bool) -> Result<Status> {
        self.read_status(allow_newer, true)
    }

    /// Return the catalog without hashing every previously sent book on the calling thread.
    pub fn browse_status(&self, allow_newer: bool) -> Result<Status> {
        self.read_status(allow_newer, false)
    }

    fn read_status(&self, allow_newer: bool, verify: bool) -> Result<Status> {
        use inventory::FileCheck;
        self.recognize_published()?;
        self.finalize_exchange()?;
        let index = Index::open(&self.device, allow_newer)?;
        let library = self.catalog()?;
        let mut books = Vec::new();
        let mut verified = BTreeSet::new();
        let mut pending_verification = Vec::new();
        for r in self.receipts()? {
            if r.digest.is_none() && r.pending.is_none() {
                continue;
            }
            let check = self.status_check(&r, verify)?;
            if matches!(check, FileCheck::Pending) {
                pending_verification.push(r.volume_id.clone());
            }
            if let FileCheck::Checked(digest) = &check
                && Some(digest) == r.digest.as_ref()
            {
                self.recover_inventory(&r, digest)?;
                verified.insert(digest.clone());
            }
            let mut percent = None;
            let mut title = r.title;
            let state = if r.volume_id.starts_with("unmatched:") {
                "Chapter assignment changed — cleanup paused"
            } else if matches!(check, FileCheck::Pending) {
                "Checking file…"
            } else if matches!(check, FileCheck::Missing) {
                if r.pending.is_some() {
                    "Transfer interrupted"
                } else {
                    "Missing"
                }
            } else if matches!(check, FileCheck::Checked(ref hash) if Some(hash) != r.digest.as_ref())
            {
                "File changed outside OkuuManga"
            } else if r.pending.is_some() {
                "Update interrupted"
            } else if !index.info.writable {
                "Copied — index unavailable"
            } else if let Some(book) = index.book(&r.path)? {
                percent = book.percent;
                if let Some(indexed_title) = book.title {
                    title = indexed_title;
                }
                match book.read_status {
                    2 => "Finished",
                    1 => "Reading",
                    _ => "Indexed",
                }
            } else {
                "Copied — eject to import"
            };
            books.push(BookStatus {
                volume_id: r.volume_id,
                title,
                path: r.path,
                state: state.into(),
                percent,
            });
        }
        let recoverable = self.recoveries()?.into_iter().map(|r| r.change).collect();
        let available_bytes = fs2::available_space(self.device.root())?;
        self.save_inventory(&verified)?;
        Ok(Status {
            device: self.device.info.clone(),
            available_bytes,
            database: index.info,
            library,
            books,
            pending_verification,
            recoverable,
        })
    }

    fn stage_path(&self, r: &Receipt, create: bool) -> Result<PathBuf> {
        if r.stage.len() != 32 || !r.stage.bytes().all(|b| b.is_ascii_hexdigit()) {
            return fail("Invalid staging receipt.");
        }
        let p = self
            .device
            .book_path(&r.path, create)?
            .with_file_name(format!(".okuu-{}.part", r.stage));
        if plain(&p)?.is_some_and(|m| !m.is_file()) {
            return fail("Staging path is occupied.");
        }
        Ok(p)
    }

    fn build(&self, s: &Selection, available: u64) -> Result<Plan> {
        self.recognize_published()?;
        self.finalize_exchange()?;
        let index = Index::open(&self.device, s.allow_newer_schema)?;
        let selected: BTreeSet<_> = s.volumes.iter().cloned().collect();
        let mut found = BTreeSet::new();
        let mut copies = Vec::new();
        let mut discards = Vec::new();
        let mut active_volumes = BTreeSet::new();
        if !selected.is_empty() || s.remove_finished {
            let profile = self
                .device
                .info
                .profile_id
                .as_ref()
                .or(s.fallback_profile.as_ref())
                .and_then(|id| KoboModelProfile::by_id(id));
            for series in self.library.list_series()? {
                let (plan, volumes) = self.series_plan(&series.id)?;
                active_volumes.extend(volumes.iter().map(|v| v.id.clone()));
                for v in volumes.into_iter().filter(|v| selected.contains(&v.id)) {
                    let profile = profile.as_ref().ok_or_else(|| {
                        Error::Message(
                            "Choose a conversion profile for this unrecognized Kobo.".into(),
                        )
                    })?;
                    found.insert(v.id.clone());
                    let members = member_set(&plan, &v.volume_key)?;
                    let r = self.reserve(&v, &series.title, &members, s.extension.suffix())?;
                    let defaults = ConversionOptions::default();
                    let options = ConversionOptions {
                        profile_id: profile.id.into(),
                        reading_direction: series.reading_direction,
                        auto_crop: s.auto_crop.unwrap_or(series.auto_crop),
                        slice_long_strips: s
                            .slice_long_strips
                            .unwrap_or(defaults.slice_long_strips),
                        spread_mode: s.spread_mode,
                        gamma: if s.neutral_contrast {
                            1.0
                        } else {
                            defaults.gamma
                        },
                        extension: if r.path.ends_with(".fxl.kepub.epub") {
                            KepubExtension::FxlKepubEpub
                        } else {
                            KepubExtension::KepubEpub
                        },
                        ..defaults
                    };
                    let (report, _) = plan.pack(&self.library, &v, &self.cache, &options)?;
                    let source = local_path(Path::new(&report.output_path), &self.device)?;
                    // pack verifies cache hits. Pinning and staging recheck the same digest.
                    let (digest, bytes) = (report.output_sha256, report.output_bytes);
                    self.remember_sources(&plan, &v.volume_key, &digest)?;
                    if bytes == 0 || bytes > u32::MAX as u64 {
                        return fail("The volume exceeds the FAT32 file limit or is empty.");
                    }
                    let path = self.device.book_path(&r.path, false)?;
                    let old = existing_digest(&path)?;
                    if old
                        .as_ref()
                        .is_some_and(|(hash, _)| r.digest.as_ref() != Some(hash))
                    {
                        self.forget_check(&r.path)?;
                        return fail(format!("An unowned or modified file occupies {}.", r.path));
                    }
                    if r.pending.as_ref().is_some_and(|pending| pending != &digest) {
                        discards.push(self.plan_discard(&r)?);
                    }
                    if old.as_ref().is_some_and(|(hash, _)| hash == &digest) {
                        continue;
                    }
                    let stage = self.stage_path(&r, false)?;
                    let staged = match plain(&stage)? {
                        Some(m) if r.pending.as_ref() == Some(&digest) => {
                            if !prefix_matches(&stage, &source)? {
                                return fail(
                                    "A staging file changed outside OkuuManga. Transfer stopped.",
                                );
                            }
                            m.len()
                        }
                        Some(_) if r.pending.is_none() => {
                            return fail("An unowned file occupies the reserved staging path.");
                        }
                        _ => 0,
                    };
                    copies.push(Incoming {
                        change: Change {
                            volume_id: v.id,
                            title: v.display_title,
                            path: r.path,
                            bytes,
                        },
                        source,
                        digest,
                        previous: old.as_ref().map(|v| v.0.clone()),
                        old_bytes: old.map_or(0, |v| v.1),
                        staged,
                    });
                }
            }
        }
        if found != selected {
            return fail("A selected volume is no longer in the library. Refresh the preview.");
        }
        let mut deletes = Vec::new();
        if s.remove_finished {
            if !index.info.writable {
                return fail(format!(
                    "Finished-book cleanup is unavailable. {}",
                    index.info.message
                ));
            }
            for r in self.receipts()? {
                let Some(digest) = r.digest else { continue };
                if !active_volumes.contains(&r.volume_id)
                    || selected.contains(&r.volume_id)
                    || r.pending.is_some()
                {
                    continue;
                }
                let Some(indexed) = index.book(&r.path)?.filter(|b| b.read_status == 2) else {
                    continue;
                };
                let path = self.device.book_path(&r.path, false)?;
                if let Some((hash, bytes)) = existing_digest(&path)?
                    && hash == digest
                {
                    deletes.push(Removal {
                        change: Change {
                            volume_id: r.volume_id,
                            title: indexed.title.unwrap_or(r.title),
                            path: r.path,
                            bytes,
                        },
                        digest,
                    });
                }
            }
        }
        copies.sort_by(|a, b| a.change.volume_id.cmp(&b.change.volume_id));
        let cluster = fs2::allocation_granularity(self.device.root())?.max(1);
        let allocated = |bytes: u64| bytes.div_ceil(cluster) * cluster;
        let mut missing_dirs = BTreeSet::new();
        for book in &copies {
            let path = self.device.book_path(&book.change.path, false)?;
            for dir in path
                .ancestors()
                .skip(1)
                .take_while(|p| *p != self.device.root())
            {
                if plain(dir)?.is_none() {
                    missing_dirs.insert(dir.to_owned());
                }
            }
        }
        let needed = copies
            .iter()
            .map(|b| allocated(b.change.bytes) - allocated(b.staged))
            .sum::<u64>()
            + missing_dirs.len() as u64 * cluster;
        let released = discards
            .iter()
            .map(|d| allocated(d.change.bytes))
            .sum::<u64>();
        let staging = needed.saturating_sub(released);
        let reclaim = deletes
            .iter()
            .map(|b| allocated(b.change.bytes))
            .sum::<u64>();
        let replaced = copies.iter().map(|b| allocated(b.old_bytes)).sum::<u64>();
        let net = (reclaim + replaced + released) as i64 - needed as i64;
        let shortfall = staging.saturating_sub(available);
        let remaining = shortfall.saturating_sub(reclaim);
        // A confirmed low-space exception binds the exact shortage shown in the preview.
        let token = key(serde_json::to_vec(&(
            &self.device.info.id,
            &selected,
            s.remove_finished,
            s.allow_newer_schema,
            index.info.version,
            copies
                .iter()
                .map(|b| (&b.change, &b.digest, &b.previous))
                .collect::<Vec<_>>(),
            deletes
                .iter()
                .map(|b| (&b.change, &b.digest))
                .collect::<Vec<_>>(),
            discards
                .iter()
                .map(|d| (&d.change, &d.pending, d.verified))
                .collect::<Vec<_>>(),
            staging,
            shortfall,
            remaining,
        ))?);
        let preview = Preview {
            token,
            incoming: copies.iter().map(|b| b.change.clone()).collect(),
            removals: deletes.iter().map(|b| b.change.clone()).collect(),
            discarded_partials: discards.iter().map(|d| d.change.clone()).collect(),
            available_bytes: available,
            staging_bytes: staging,
            reclaim_bytes: reclaim,
            net_free_bytes: net,
            shortfall_bytes: shortfall,
            remaining_shortfall_bytes: remaining,
            database: index.info,
        };
        Ok(Plan {
            preview,
            copies,
            deletes,
            discards,
        })
    }

    pub fn preview(&self, selection: &Selection) -> Result<Preview> {
        Ok(self
            .build(selection, fs2::available_space(self.device.root())?)?
            .preview)
    }

    pub fn apply(&self, s: &Selection, token: &str, free_first: bool) -> Result<Preview> {
        self.apply_with(
            s,
            token,
            free_first,
            fs2::available_space(self.device.root())?,
            &mut |_| Ok(()),
        )
    }

    fn apply_with(
        &self,
        s: &Selection,
        token: &str,
        free_first: bool,
        available: u64,
        progress: &mut impl FnMut(u64) -> io::Result<()>,
    ) -> Result<Preview> {
        let plan = self.build(s, available)?;
        if token != plan.preview.token {
            return fail(
                "This preview changed. Review the current books and free space before applying.",
            );
        }
        let early = plan.preview.shortfall_bytes > 0;
        if plan.preview.remaining_shortfall_bytes > 0 {
            return fail(format!(
                "Still short by {} bytes after finished books. No files were removed.",
                plan.preview.remaining_shortfall_bytes
            ));
        }
        if early && !free_first {
            return fail(format!(
                "Staging is short by {} bytes. Confirm freeing the listed finished books first.",
                plan.preview.shortfall_bytes
            ));
        }
        if early {
            self.record_exchange(&plan)?;
        }
        self.bind_reviewed_inputs(s, &plan)?;
        let result = (|| -> Result<()> {
            for discard in &plan.discards {
                self.discard_stage(discard)?;
            }
            if early {
                for book in &plan.deletes {
                    self.remove_finished(book, s.allow_newer_schema)?;
                }
            }
            for copy in &plan.copies {
                self.stage(copy, progress)?;
            }
            for copy in &plan.copies {
                self.publish(copy)?;
            }
            if !early {
                for book in &plan.deletes {
                    self.remove_finished(book, s.allow_newer_schema)?;
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            if early && self.restore().is_err() {
                return fail(format!(
                    "{error} Reconnect this reader and choose Restore finished books. Verified local copies are available."
                ));
            }
            return Err(error);
        }
        self.finalize_exchange()?;
        Ok(plan.preview)
    }

    fn stage(
        &self,
        copy: &Incoming,
        progress: &mut impl FnMut(u64) -> io::Result<()>,
    ) -> Result<()> {
        let mut r = self.by_id(&copy.change.volume_id)?;
        if r.pending
            .as_ref()
            .is_some_and(|digest| digest != &copy.digest)
        {
            self.discard_stage(&self.plan_discard(&r)?)?;
            r = self.by_id(&copy.change.volume_id)?;
        }
        let stage = self.stage_path(&r, true)?;
        if plain(&stage)?.is_some()
            && (r.pending.as_ref() != Some(&copy.digest) || !prefix_matches(&stage, &copy.source)?)
        {
            return fail("A staging file changed outside OkuuManga. Transfer stopped.");
        }
        let pinned = self.pin_source(&r, copy)?;
        self.ledger.execute(
            "UPDATE kobo_receipts SET assigned=1,pending=?3,source=?4 WHERE device=?1 AND volume_id=?2",
            params![
                self.device.info.id,
                copy.change.volume_id,
                copy.digest,
                copy.source.to_string_lossy()
            ],
        )?;
        self.device.verify()?;
        let mut input = File::open(pinned)?;
        let mut output = if plain(&stage)?.is_some() {
            OpenOptions::new().append(true).open(&stage)?
        } else {
            File::create_new(&stage)?
        };
        use std::io::{Seek, SeekFrom};
        let offset = output.metadata()?.len();
        input.seek(SeekFrom::Start(offset))?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let count = input.read(&mut buf)?;
            if count == 0 {
                break;
            }
            output.write_all(&buf[..count])?;
            progress(count as u64)?;
        }
        output.sync_all()?;
        drop(output);
        self.device.verify()?;
        if fingerprint(&stage)? != (copy.digest.clone(), copy.change.bytes) {
            return fail("Staged book failed SHA-256 verification.");
        }
        Ok(())
    }

    fn publish(&self, copy: &Incoming) -> Result<()> {
        let r = self.by_id(&copy.change.volume_id)?;
        let stage = self.stage_path(&r, false)?;
        let path = self.device.book_path(&r.path, false)?;
        if fingerprint(&stage)? != (copy.digest.clone(), copy.change.bytes) {
            return fail("Staged book changed before publication.");
        }
        if existing_digest(&path)?.map(|v| v.0) != copy.previous {
            return fail("Destination changed after staging. Sync stopped.");
        }
        self.device.verify()?;
        let tmp = tempfile::TempPath::try_from_path(&stage)?;
        if copy.previous.is_some() {
            tmp.persist(&path).map_err(|e| e.error)?;
        } else {
            tmp.persist_noclobber(&path).map_err(|e| e.error)?;
        }
        sync_directory(path.parent().unwrap())?;
        self.device.verify()?;
        self.acknowledge(&r.volume_id, &copy.digest)
    }

    fn remove_finished(&self, book: &Removal, allow_newer: bool) -> Result<()> {
        let r = self.by_id(&book.change.volume_id)?;
        let idx = Index::open(&self.device, allow_newer)?;
        let path = self.device.book_path(&r.path, false)?;
        if !idx.book(&r.path)?.is_some_and(|b| b.read_status == 2)
            || r.digest.as_ref() != Some(&book.digest)
            || existing_digest(&path)? != Some((book.digest.clone(), book.change.bytes))
        {
            return fail("A finished book changed since preview. Refresh before removing it.");
        }
        self.device.verify()?;
        self.forget_check(&r.path)?;
        fs::remove_file(&path)?;
        sync_directory(path.parent().unwrap())?;
        self.ledger.execute(
            "UPDATE kobo_receipts SET digest=NULL WHERE device=?1 AND volume_id=?2",
            params![self.device.info.id, r.volume_id],
        )?;
        Ok(())
    }

    fn recovery_path(&self, book: &Removal) -> Result<PathBuf> {
        if book.digest.len() != 64 || !book.digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return fail("Invalid recovery digest.");
        }
        let directory = self.state.join("recovery");
        let file = directory.join(format!("{}-{}.kepub", key(&book.change.path), book.digest));
        // Older ledgers named backups after the staging file. The reader path survives a stage reset.
        if !file.try_exists()? {
            let old = directory.join(format!(
                "{}-{}.kepub",
                key(self.by_id(&book.change.volume_id)?.stage),
                book.digest
            ));
            if old.try_exists()? {
                fs::rename(old, &file)?;
                sync_directory(&directory)?;
            }
        }
        Ok(file)
    }

    fn save_recovery(&self, book: &Removal) -> Result<()> {
        let local = self.recovery_path(book)?;
        fs::create_dir_all(local.parent().unwrap())?;
        let expected = (book.digest.clone(), book.change.bytes);
        if existing_digest(&local)? != Some(expected.clone()) {
            if plain(&local)?.is_some() {
                return fail("A previous recovery copy failed verification.");
            }
            let src = self.device.book_path(&book.change.path, false)?;
            let mut tmp = tempfile::NamedTempFile::new_in(local.parent().unwrap())?;
            io::copy(&mut File::open(src)?, &mut tmp)?;
            tmp.as_file().sync_all()?;
            if fingerprint(tmp.path())? != expected {
                return fail("Local recovery copy failed verification.");
            }
            tmp.persist_noclobber(&local).map_err(|e| e.error)?;
            sync_directory(local.parent().unwrap())?;
        }
        self.ledger.execute(
            "INSERT INTO kobo_recovery(device,volume_id,digest,bytes) VALUES(?1,?2,?3,?4)
            ON CONFLICT(device,volume_id) DO NOTHING",
            params![
                self.device.info.id,
                book.change.volume_id,
                book.digest,
                book.change.bytes
            ],
        )?;
        let saved: String = self.ledger.query_row(
            "SELECT digest FROM kobo_recovery WHERE device=? AND volume_id=?",
            params![self.device.info.id, book.change.volume_id],
            |r| r.get(0),
        )?;
        if saved != book.digest {
            return fail(
                "Restore the previous finished-book recovery before starting another cleanup.",
            );
        }
        Ok(())
    }

    fn recoveries(&self) -> Result<Vec<Removal>> {
        Ok(self
            .ledger
            .prepare(
                "SELECT r.volume_id,r.title,r.path,b.bytes,b.digest FROM kobo_recovery b
            JOIN kobo_receipts r USING(device,volume_id) WHERE device=? ORDER BY r.path",
            )?
            .query_map([&self.device.info.id], |r| {
                Ok(Removal {
                    change: Change {
                        volume_id: r.get(0)?,
                        title: r.get(1)?,
                        path: r.get(2)?,
                        bytes: r.get(3)?,
                    },
                    digest: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn clear_recovery(&self, book: &Removal) -> Result<()> {
        let file = self.recovery_path(book)?;
        if file.try_exists()? {
            fs::remove_file(file)?;
        }
        self.ledger.execute(
            "DELETE FROM kobo_recovery WHERE device=? AND volume_id=? AND digest=?",
            params![self.device.info.id, book.change.volume_id, book.digest],
        )?;
        Ok(())
    }

    fn clear_recovery_inputs_if_done(&self) -> Result<()> {
        self.ledger.execute(
            "DELETE FROM kobo_recovery_inputs WHERE device=?1
            AND NOT EXISTS(SELECT 1 FROM kobo_recovery WHERE device=?1)",
            [&self.device.info.id],
        )?;
        Ok(())
    }

    // An interrupted incoming transfer may occupy the very clusters freed for it. Release
    // only journaled, verified partial files from the interrupted free-space-first sync.
    fn release_recovery_stages(&self) -> Result<()> {
        self.recognize_published()?;
        let ids = self
            .ledger
            .prepare("SELECT volume_id FROM kobo_recovery_inputs WHERE device=?")?
            .query_map([&self.device.info.id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            let r = self.by_id(&id)?;
            if r.pending.is_some() {
                self.discard_stage(&self.plan_discard(&r)?)?;
            }
        }
        Ok(())
    }

    pub fn restore(&self) -> Result<usize> {
        self.device.verify()?;
        let books = self.recoveries()?;
        if !books.is_empty() {
            self.release_recovery_stages()?;
        }
        for book in &books {
            let path = self.device.book_path(&book.change.path, true)?;
            match existing_digest(&path)? {
                Some((h, _)) if h == book.digest => {
                    self.acknowledge(&book.change.volume_id, &book.digest)?
                }
                Some(_) => {
                    return fail(
                        "A different file occupies the recovery destination. The local recovery copy is retained.",
                    );
                }
                None => {
                    let local = self.recovery_path(book)?;
                    if fingerprint(&local)? != (book.digest.clone(), book.change.bytes) {
                        return fail("Local recovery failed verification.");
                    }
                    let copy = Incoming {
                        change: book.change.clone(),
                        source: local,
                        digest: book.digest.clone(),
                        previous: None,
                        old_bytes: 0,
                        staged: 0,
                    };
                    self.stage(&copy, &mut |_| Ok(()))?;
                    self.publish(&copy)?;
                }
            }
            self.clear_recovery(book)?;
        }
        self.clear_recovery_inputs_if_done()?;
        Ok(books.len())
    }

    pub fn organize(
        &self,
        series: Option<&str>,
        edits: &[okuu_core::reader::BookEdit],
    ) -> Result<RepairResult> {
        let (updated, backup) =
            database::organize(&self.device, &self.state.join("backups"), series, edits)?;
        Ok(RepairResult {
            updated,
            backup: Some(backup),
        })
    }

    pub fn change_author(
        &self,
        id: &str,
        title: &str,
        old: &str,
        new: &str,
    ) -> Result<RepairResult> {
        let books = self.device.catalog_books_by_id(&[id.to_owned()])?;
        let Some(book) = books
            .iter()
            .find(|b| b.editable && b.title == title && b.author.as_deref() == Some(old))
        else {
            return fail("The reviewed author or book changed. Review the book again.");
        };
        self.change_authors(&[okuu_core::reader::AuthorEdit::from_book(book)], new)
    }

    pub fn change_authors(
        &self,
        edits: &[okuu_core::reader::AuthorEdit],
        new: &str,
    ) -> Result<RepairResult> {
        if edits.is_empty()
            || edits.iter().any(|e| {
                !e.id.starts_with("file:///mnt/onboard/")
                    || !okuu_metadata::author::is_converter_credit(&e.current)
            })
        {
            return fail("Only reviewed converter credits on installed books can be changed.");
        }
        let read = Connection::open_with_flags(
            self.device.database()?,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let (updated, backup) = database::backed_up_update(
            &self.device,
            &self.state.join("backups"),
            &read,
            false,
            |tx| {
                let filter = crate::catalog::installed_filter(&database::columns(tx)?);
                let installed: BTreeSet<_> = self
                    .device
                    .catalog_books_from(tx)?
                    .0
                    .into_iter()
                    .filter(|b| b.editable)
                    .map(|b| b.id)
                    .collect();
                let sql = format!("UPDATE content SET Attribution=? WHERE ContentID=? AND BookID IS NULL
                    AND ContentType=6 AND Title IS ? AND Attribution IS ? AND Series IS ? AND CAST(SeriesNumber AS TEXT) IS ?{filter}");
                let mut update = tx.prepare(&sql)?;
                for edit in edits {
                    if !installed.contains(&edit.id)
                        || update.execute(params![
                            new,
                            edit.id,
                            edit.title,
                            edit.current,
                            edit.series,
                            edit.number
                        ])? != 1
                    {
                        return fail("A reviewed book changed. The author edits were rolled back.");
                    }
                }
                Ok(edits.len())
            },
        )?;
        Ok(RepairResult {
            updated,
            backup: Some(backup),
        })
    }

    pub fn repair(&self, allow_newer: bool) -> Result<RepairResult> {
        self.recognize_published()?;
        let catalog: BTreeMap<_, _> = self
            .catalog()?
            .into_iter()
            .map(|v| (v.id.clone(), v))
            .collect();
        let mut books = Vec::new();
        for r in self.receipts()? {
            let (Some(v), Some(digest)) = (catalog.get(&r.volume_id), r.digest) else {
                continue;
            };
            let path = self.device.book_path(&r.path, false)?;
            if existing_digest(&path)?.is_some_and(|(h, _)| h == digest) {
                books.push(Metadata {
                    path: r.path,
                    title: v.title.clone(),
                    series: v.series.clone(),
                    number: v.number,
                });
            }
        }
        let (updated, backup) = database::repair(
            &self.device,
            &self.state.join("backups"),
            &books,
            allow_newer,
        )?;
        Ok(RepairResult { updated, backup })
    }
}

#[cfg(test)]
mod tests;

// Resume only a byte-for-byte prefix of the exact library payload registered for this staging file.
fn prefix_matches(part: &Path, source: &Path) -> io::Result<bool> {
    let mut part = File::open(part)?;
    let mut source = File::open(source)?;
    if part.metadata()?.len() > source.metadata()?.len() {
        return Ok(false);
    }
    let mut a = [0u8; 64 * 1024];
    let mut b = [0u8; 64 * 1024];
    loop {
        let n = part.read(&mut a)?;
        if n == 0 {
            return Ok(true);
        }
        source.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            return Ok(false);
        }
    }
}
pub(crate) mod shelves;
