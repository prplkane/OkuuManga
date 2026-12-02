mod catalogs;
pub use catalogs::{CatalogProvider, SavedCatalog};
mod discovery;
mod providers;
pub use discovery::{Edition, SavedSeries, SeriesCard, SeriesFeed};
mod publish;
mod transfer;

use okuu_core::LibraryDb;
use okuu_metadata::network::{NetworkError, ProviderHttp, http_url, now_ms};
pub use providers::{CatalogLink, Endpoints};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("Transfer interrupted: {0}")]
    Interrupted(String),
    #[error(transparent)]
    Network(#[from] NetworkError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
    #[error(transparent)]
    Library(#[from] okuu_core::LibraryError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Zip(#[from] zip::result::ZipError),
}
pub type Result<T> = std::result::Result<T, Error>;
fn invalid(message: &str) -> Error {
    Error::Invalid(message.to_owned())
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    MangaDex { chapter: Uuid },
    Opds { feed: String, entry: String },
    SavedCatalog { catalog: Uuid, item: String },
    Archive { url: String },
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Chapter {
    title: String,
    series: String,
    number: String,
    volume: String,
    language: String,
    writers: Vec<String>,
    artists: Vec<String>,
    credits_checked: bool,
}

impl Chapter {
    fn authors(&self) -> Vec<String> {
        okuu_metadata::author::author_names(
            self.writers.iter().chain(&self.artists).map(String::as_str),
        )
    }
}

#[derive(Debug, Serialize)]
pub struct Job {
    pub id: String,
    pub title: String,
    pub state: String,
    pub reason: Option<String>,
    /// Unix milliseconds. A missing deadline on a paused job needs an explicit retry.
    pub retry_at: Option<i64>,
    pub finished_parts: usize,
    pub parts: usize,
    pub saved_bytes: u64,
    pub total_bytes: Option<u64>,
    pub source_id: Option<String>,
    pub output_path: Option<PathBuf>,
    pub can_refresh_credits: bool,
    pub can_replace_link: bool,
    pub release_id: Option<String>,
}

struct Part {
    number: usize,
    name: String,
    url: String,
    saved: u64,
    total: Option<u64>,
    validator: Option<String>,
    effective_url: Option<String>,
    digest: Option<String>,
    done: bool,
}

pub struct Queue {
    db: Connection,
    library: LibraryDb,
    root: PathBuf,
    http: ProviderHttp,
    endpoints: Endpoints,
}

impl Queue {
    pub fn open(library: &Path) -> Result<Self> {
        Self::with_endpoints(library, Endpoints::default())
    }

    pub fn with_endpoints(path: &Path, endpoints: Endpoints) -> Result<Self> {
        let library = LibraryDb::open(path)?;
        let path = path.canonicalize()?;
        let root = path.with_extension("downloads");
        managed_dir(&root)?;
        let db = Connection::open(&path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS download_jobs(
                id TEXT PRIMARY KEY, source TEXT NOT NULL UNIQUE, title TEXT NOT NULL,
                state TEXT NOT NULL DEFAULT 'queued', reason TEXT, retry_at INTEGER,
                manifest TEXT, metadata TEXT, output_name TEXT, output_hash TEXT, source_id TEXT
            );
            CREATE TABLE IF NOT EXISTS download_reports(id INTEGER PRIMARY KEY, body TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS download_parts(
                job TEXT NOT NULL REFERENCES download_jobs(id), number INTEGER NOT NULL, name TEXT NOT NULL, url TEXT NOT NULL,
                saved INTEGER NOT NULL DEFAULT 0, total INTEGER, validator TEXT, effective_url TEXT, digest TEXT,
                done INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(job,number)
            );")?;
        discovery::init(&db)?;
        catalogs::init(&db)?;
        let q = Self {
            db,
            library,
            root,
            http: ProviderHttp::new(Some(&path), &endpoints.mangadex)?,
            endpoints,
        };
        // Opening Discover or polling the CLI must leave a newly queued worker free to start.
        let unfinished: bool = q.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM download_jobs WHERE state='downloading')",
            [],
            |row| row.get(0),
        )?;
        if unfinished && let Some(_lock) = q.try_worker()? {
            q.mark_abandoned()?;
        }
        Ok(q)
    }

    fn try_worker(&self) -> Result<Option<File>> {
        let path = self.root.join("worker.lock");
        regular(&path)?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(lock)),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }

    fn mark_abandoned(&self) -> Result<()> {
        self.db.execute("UPDATE download_jobs SET state='interrupted',reason='Download stopped. Saved progress is available.' WHERE state='downloading'",[])?;
        Ok(())
    }

    pub fn enqueue(&self, source: Source, title: Option<&str>) -> Result<Job> {
        let (source, fallback) = match source {
            Source::SavedCatalog { catalog, item } => {
                let (title, _) = self.catalog_item(catalog, &item)?;
                (Source::SavedCatalog { catalog, item }, title)
            }
            Source::MangaDex { chapter } => {
                (Source::MangaDex { chapter }, format!("Chapter {chapter}"))
            }
            Source::Opds { feed, entry } => {
                if entry.trim().is_empty() {
                    return Err(invalid("Choose an OPDS entry ID."));
                }
                let feed = http_url(&feed)?.to_string();
                (
                    Source::Opds {
                        feed,
                        entry: entry.clone(),
                    },
                    entry,
                )
            }
            Source::Archive { url } => {
                let url = http_url(&url)?;
                let label = url
                    .path_segments()
                    .and_then(|mut p| p.next_back())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Chapter")
                    .to_owned();
                (
                    Source::Archive {
                        url: url.to_string(),
                    },
                    label,
                )
            }
        };
        let spec = serde_json::to_string(&source)?;
        let label = title.filter(|v| !v.trim().is_empty()).unwrap_or(&fallback);
        self.db.execute(
            "INSERT INTO download_jobs(id,source,title) VALUES(?,?,?) ON CONFLICT(source) DO NOTHING",
            params![Uuid::new_v4().to_string(), spec, label],
        )?;
        let id: String = self.db.query_row(
            "SELECT id FROM download_jobs WHERE source=?",
            [&spec],
            |r| r.get(0),
        )?;
        self.job(&id)
    }

    pub fn list(&self) -> Result<Vec<Job>> {
        self.read_jobs(None)
    }

    fn job(&self, id: &str) -> Result<Job> {
        self.read_jobs(Some(id))?
            .pop()
            .ok_or_else(|| invalid("Unknown download ID."))
    }

    fn read_jobs(&self, id: Option<&str>) -> Result<Vec<Job>> {
        // A single SQLite snapshot keeps the state and its byte counters consistent during a transfer.
        let filter = if id.is_some() {
            "j.id=?1"
        } else {
            "?1 IS NULL"
        };
        let mut select = self.db.prepare_cached(&format!(
            "SELECT j.id,j.title,j.state,j.reason,j.retry_at,coalesce(r.canonical_id,j.source_id),j.output_name,
                    count(p.number),coalesce(sum(p.done),0),coalesce(sum(p.saved),0),
                    CASE WHEN count(p.number)=count(p.total) THEN sum(p.total) END,
                    CASE WHEN j.state='complete' AND json_valid(j.source)
                              AND (j.metadata IS NULL OR json_valid(j.metadata))
                         THEN coalesce(json_extract(j.source,'$.kind'),'')='manga_dex'
                              AND (coalesce(json_extract(j.metadata,'$.credits_checked'),0)=0
                                   OR (coalesce(json_array_length(j.metadata,'$.writers'),0)=0
                                       AND coalesce(json_array_length(j.metadata,'$.artists'),0)=0))
                         ELSE 0 END,
                    CASE WHEN j.state IN ('paused','failed','interrupted') AND j.output_hash IS NULL AND json_valid(j.source)
                         THEN json_extract(j.source,'$.kind')='archive' ELSE 0 END,
                    CASE WHEN json_valid(j.source) THEN json_extract(j.source,'$.chapter') END
             FROM download_jobs j LEFT JOIN download_parts p ON j.id=p.job
             LEFT JOIN source_redirects r ON r.old_id=j.source_id
             WHERE {filter} GROUP BY j.rowid ORDER BY j.rowid",
        ))?;
        let jobs = select.query_map([id], |row| {
            let id: String = row.get(0)?;
            let source_id: Option<String> = row.get(5)?;
            let name: Option<String> = row.get(6)?;
            let output_path = name
                .filter(|_| source_id.is_some())
                .map(|name| self.root.join("books").join(&id).join(name));
            Ok(Job {
                id,
                title: row.get(1)?,
                state: row.get(2)?,
                reason: row.get(3)?,
                retry_at: row.get(4)?,
                source_id,
                output_path,
                parts: row.get(7)?,
                finished_parts: row.get(8)?,
                saved_bytes: row.get(9)?,
                total_bytes: row.get(10)?,
                can_refresh_credits: row.get(11)?,
                can_replace_link: row.get(12)?,
                release_id: row.get(13)?,
            })
        })?;
        Ok(jobs.collect::<rusqlite::Result<_>>()?)
    }

    /// A replacement URL starts a fresh transfer on the same job. Only a verified archive is published.
    pub fn replace_archive_link(&self, id: &str, url: &str) -> Result<Job> {
        let url = http_url(url.trim())?.to_string();
        let spec = serde_json::to_string(&Source::Archive { url })?;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT source FROM download_jobs WHERE id=? AND output_hash IS NULL
             AND state IN ('paused','failed','interrupted')",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(previous) = previous else {
            return Err(invalid(
                "Only an unfinished, paused or failed direct download can take a replacement link.",
            ));
        };
        if !matches!(
            serde_json::from_str::<Source>(&previous)?,
            Source::Archive { .. }
        ) {
            return Err(invalid(
                "Choose a direct archive download to replace its link.",
            ));
        }
        if spec == previous {
            return Err(invalid(
                "This is the same link. Retry the download or enter a fresh URL.",
            ));
        }
        let duplicate: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM download_jobs WHERE source=?)",
            [&spec],
            |r| r.get(0),
        )?;
        if duplicate {
            return Err(invalid("Another download already uses this link."));
        }
        tx.execute("DELETE FROM download_parts WHERE job=?", [id])?;
        tx.execute("UPDATE download_jobs SET source=?2,manifest=NULL,metadata=NULL,output_name=NULL,
             state=CASE WHEN retry_at>?3 THEN 'paused' ELSE 'queued' END,
             reason=CASE WHEN retry_at>?3 THEN reason END, retry_at=CASE WHEN retry_at>?3 THEN retry_at END
             WHERE id=?1", params![id,spec,now_ms()])?;
        tx.commit()?;
        self.job(id)
    }

    /// Explicit retry also rechecks access errors. A server's pending cooldown still applies.
    pub fn retry(&self, id: &str) -> Result<Job> {
        self.db.execute("UPDATE download_jobs SET state='queued',reason=NULL,retry_at=NULL WHERE id=? AND state IN ('paused','failed','interrupted') AND (retry_at IS NULL OR retry_at<=?)",params![id,now_ms()])?;
        self.job(id)
    }

    /// Process each eligible job once. A timed pause becomes eligible automatically at its deadline.
    pub fn run(&self) -> Result<Vec<Job>> {
        // A concurrent reopen can hold this lock briefly to acknowledge an interrupted job.
        // Long-lived transfers still have a single owner.
        let until = std::time::Instant::now() + Duration::from_millis(150);
        loop {
            if let Some(jobs) = self.try_run(true, |_| {})? {
                return Ok(jobs);
            }
            if std::time::Instant::now() >= until {
                return Err(invalid(
                    "Another worker is already downloading for this library.",
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Returns None if another process owns the worker. Notify after each durable library import.
    /// A desktop startup or explicit CLI run also resumes previously interrupted jobs.
    pub fn try_run(
        &self,
        resume_interrupted: bool,
        mut imported: impl FnMut(&str),
    ) -> Result<Option<Vec<Job>>> {
        let Some(_lock) = self.try_worker()? else {
            return Ok(None);
        };
        self.mark_abandoned()?;
        self.flush_reports()?;
        for job in self.list()? {
            let claimed = self.db.execute(
                "UPDATE download_jobs SET state='downloading',reason=NULL,retry_at=NULL WHERE id=?1
                 AND (state='queued' OR (state='interrupted' AND ?2) OR (state='paused' AND retry_at<=?3))",
                params![job.id, resume_interrupted, now_ms()],
            )?;
            if claimed == 0 {
                continue;
            }
            if let Err(e) = self.process(&job) {
                let (state, retry) = match &e {
                    Error::Network(NetworkError::Pause { retry_at, .. }) => ("paused", *retry_at),
                    Error::Interrupted(_)
                    | Error::Network(NetworkError::Request(_))
                    | Error::Io(_) => ("interrupted", None),
                    _ => ("failed", None),
                };
                self.db.execute(
                    "UPDATE download_jobs SET state=?,reason=?,retry_at=? WHERE id=?",
                    params![state, e.to_string(), retry, job.id],
                )?;
            } else {
                imported(&job.id);
            }
        }
        Ok(Some(self.list()?))
    }

    fn parts(&self, id: &str) -> Result<Vec<Part>> {
        let mut select = self.db.prepare(
            "SELECT number,name,url,saved,total,validator,effective_url,digest,done
             FROM download_parts WHERE job=? ORDER BY number",
        )?;
        let parts = select.query_map([id], |row| {
            Ok(Part {
                number: row.get(0)?,
                name: row.get(1)?,
                url: row.get(2)?,
                saved: row.get(3)?,
                total: row.get(4)?,
                validator: row.get(5)?,
                effective_url: row.get(6)?,
                digest: row.get(7)?,
                done: row.get(8)?,
            })
        })?;
        Ok(parts.collect::<rusqlite::Result<_>>()?)
    }

    fn process(&self, job: &Job) -> Result<()> {
        let id = Uuid::parse_str(&job.id)
            .map_err(|_| invalid("Invalid download ID in the queue."))?
            .to_string();
        let staging = managed_dir(&self.root.join("staging"))?;
        let work = managed_dir(&staging.join(&id))?;
        if self.recover_publication(&id, &work)? {
            return Ok(());
        }
        let (spec, old_meta, old_manifest): (String, Option<String>, Option<String>) =
            self.db.query_row(
                "SELECT source,metadata,manifest FROM download_jobs WHERE id=?",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
        let source: Source = serde_json::from_str(&spec)?;
        let mut parts = self.parts(&id)?;
        // Validate completed files before trusting them, including when the provider is offline.
        for part in &mut parts {
            if part.done
                && !matches_digest(
                    &part_path(&work, part.number),
                    part.saved,
                    part.digest.as_deref(),
                )?
            {
                self.db.execute("UPDATE download_parts SET done=0,saved=0,total=NULL,digest=NULL,validator=NULL,effective_url=NULL WHERE job=? AND number=?",params![id,part.number])?;
                part.done = false;
            }
        }
        let mut meta = old_meta.map(|m| serde_json::from_str(&m)).transpose()?;
        if parts.is_empty() || parts.iter().any(|p| !p.done) {
            let manifest = self.resolve(&source, meta.as_ref(), &job.title)?;
            let tx = self.db.unchecked_transaction()?;
            if old_manifest.as_deref() != Some(&manifest.version) {
                tx.execute("DELETE FROM download_parts WHERE job=?", [&id])?;
            }
            for (number, (name, url)) in manifest.assets.iter().enumerate() {
                tx.execute("INSERT INTO download_parts(job,number,name,url) VALUES(?,?,?,?) ON CONFLICT(job,number) DO UPDATE SET url=excluded.url",params![id,number,name,url])?;
            }
            tx.execute(
                "UPDATE download_jobs SET manifest=?,metadata=?,title=? WHERE id=?",
                params![
                    manifest.version,
                    serde_json::to_string(&manifest.chapter)?,
                    manifest.chapter.title,
                    id
                ],
            )?;
            tx.commit()?;
            meta = Some(manifest.chapter);
            parts = self.parts(&id)?;
            for part in parts.iter().filter(|p| !p.done) {
                self.fetch_part(&id, &source, part, &work)?;
            }
        }
        self.publish(
            &id,
            &source,
            &meta.ok_or_else(|| invalid("Missing chapter metadata."))?,
            &work,
        )
    }
}

fn part_path(work: &Path, number: usize) -> PathBuf {
    work.join(format!("{number:05}.part"))
}

fn managed_dir(path: &Path) -> Result<PathBuf> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let md = fs::symlink_metadata(path)?;
    if !md.is_dir() || linked(&md) {
        return Err(invalid("Expected a regular managed directory."));
    }
    Ok(path.to_owned())
}
fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}
fn regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && !linked(&m) => Ok(true),
        Ok(_) => Err(invalid("Expected a regular managed file.")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn hash_file(path: &Path) -> Result<(String, u64)> {
    let mut h = Sha256::new();
    let bytes = io::copy(&mut File::open(path)?, &mut h)?;
    Ok((format!("{:x}", h.finalize()), bytes))
}
fn matches_digest(path: &Path, size: u64, digest: Option<&str>) -> Result<bool> {
    if !regular(path)? || fs::metadata(path)?.len() != size {
        return Ok(false);
    }
    Ok(Some(hash_file(path)?.0.as_str()) == digest)
}
fn sync_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}
