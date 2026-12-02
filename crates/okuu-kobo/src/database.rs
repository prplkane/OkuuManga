use crate::{Device, Result, fail};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, TransactionBehavior,
    backup::{Backup, StepResult},
    params,
};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const MAX_SUPPORTED_DB_VERSION: i64 = 222;
const MIN_SERIES_VERSION: i64 = 65;
const MATCH_BOOK: &str = "ContentID=?1 AND BookID IS NULL AND ContentType=6";

#[derive(Debug, Clone, Serialize)]
pub struct DatabaseInfo {
    pub version: Option<i64>,
    pub writable: bool,
    pub newer: bool,
    pub message: String,
}

pub(crate) struct Index {
    pub info: DatabaseInfo,
    conn: Option<Connection>,
}

#[derive(Debug)]
pub(crate) struct Indexed {
    pub title: Option<String>,
    pub read_status: i64,
    pub percent: Option<f64>,
}

pub(crate) fn content_id(path: &str) -> String {
    format!("file:///mnt/onboard/{path}")
}

fn version(conn: &Connection) -> Result<i64> {
    let versions: Vec<i64> = conn
        .prepare("SELECT version FROM dbversion LIMIT 2")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    match versions.as_slice() {
        [v] => Ok(*v),
        _ => fail("The Kobo database has no unique schema version."),
    }
}

pub(crate) fn columns(conn: &Connection) -> Result<HashSet<String>> {
    if !conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='content' COLLATE NOCASE)", [], |r|r.get::<_,bool>(0))? {
        return fail("Kobo content table is missing.");
    }
    Ok(conn
        .prepare("PRAGMA table_info(content)")?
        .query_map([], |r| Ok(r.get::<_, String>(1)?.to_ascii_lowercase()))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn schema(conn: &Connection, allow_newer: bool) -> Result<DatabaseInfo> {
    let version = version(conn)?;
    let cols = columns(conn)?;
    let compatible = [
        "contentid",
        "bookid",
        "contenttype",
        "readstatus",
        "___percentread",
        "title",
        "series",
        "seriesnumber",
    ]
    .iter()
    .all(|c| cols.contains(*c));
    let newer = version > MAX_SUPPORTED_DB_VERSION;
    let writable = compatible && version >= MIN_SERIES_VERSION && (!newer || allow_newer);
    let message = if !compatible {
        "File-only transfer. Required book columns are missing."
    } else if version < MIN_SERIES_VERSION {
        "File-only transfer. This older schema does not support series repair."
    } else if newer && !allow_newer {
        "File-only transfer. This reader uses a newer database schema."
    } else if newer {
        "Newer schema enabled for this operation."
    } else {
        "Indexed book metadata is supported."
    };
    Ok(DatabaseInfo {
        version: Some(version),
        writable,
        newer,
        message: message.into(),
    })
}

impl Index {
    pub fn open(device: &Device, allow_newer: bool) -> Result<Self> {
        let path = device.database()?;
        let result = (|| -> Result<_> {
            let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let info = schema(&conn, allow_newer)?;
            Ok((conn, info))
        })();
        Ok(match result {
            Ok((conn, info)) => Self {
                conn: info.writable.then_some(conn),
                info,
            },
            Err(_) => Self {
                conn: None,
                info: DatabaseInfo {
                    version: None,
                    writable: false,
                    newer: false,
                    message: "File-only transfer. The Kobo database is missing or unreadable."
                        .into(),
                },
            },
        })
    }

    pub fn book(&self, path: &str) -> Result<Option<Indexed>> {
        let Some(conn) = &self.conn else {
            return Ok(None);
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT ReadStatus,___PercentRead,Title FROM content WHERE {MATCH_BOOK} LIMIT 2"
        ))?;
        let mut rows = stmt.query([content_id(path)])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let book = Indexed {
            read_status: row.get::<_, Option<i64>>(0)?.unwrap_or(0),
            percent: row.get(1)?,
            title: row.get(2)?,
        };
        if rows.next()?.is_some() {
            return fail("Multiple Kobo books share this content ID. Operation stopped.");
        }
        Ok(Some(book))
    }
}

pub(crate) struct Metadata {
    pub path: String,
    pub title: String,
    pub series: String,
    pub number: f64,
}

struct RepairSql {
    check: String,
    update: String,
}

impl RepairSql {
    fn new(conn: &Connection) -> Result<Self> {
        let cols = columns(conn)?;
        let mut fields = vec![("Title", "?2"), ("Series", "?3"), ("SeriesNumber", "?4")];
        if cols.contains("seriesid") {
            fields.push(("SeriesID", "?3"))
        }
        if cols.contains("seriesnumberfloat") {
            fields.push(("SeriesNumberFloat", "CAST(?4 AS REAL)"))
        }
        let differs = fields
            .iter()
            .map(|(col, arg)| format!("{col} IS NOT {arg}"))
            .collect::<Vec<_>>()
            .join(" OR ");
        let set = fields
            .iter()
            .map(|(col, arg)| format!("{col}={arg}"))
            .collect::<Vec<_>>()
            .join(", ");
        let matching = format!("FROM content WHERE {MATCH_BOOK} AND ({differs})");
        Ok(Self {
            check: format!("SELECT 1 {matching} LIMIT 1"),
            update: format!("UPDATE content SET {set} WHERE {MATCH_BOOK} AND ({differs})"),
        })
    }
    fn differs(&self, conn: &Connection, book: &Metadata) -> Result<bool> {
        Ok(conn
            .query_row(
                &self.check,
                params![
                    content_id(&book.path),
                    book.title,
                    book.series,
                    book.number.to_string()
                ],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }
}

fn snapshot(conn: &Connection, directory: &Path) -> Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let temp = tempfile::Builder::new()
        .prefix(".snapshot-")
        .tempfile_in(directory)?
        .into_temp_path();
    {
        let mut destination = Connection::open(&temp)?;
        let start = Instant::now();
        let backup = Backup::new(conn, &mut destination)?;
        loop {
            match backup.step(256)? {
                StepResult::Done => break,
                StepResult::More => (),
                StepResult::Busy | StepResult::Locked
                    if start.elapsed() < Duration::from_secs(30) =>
                {
                    std::thread::sleep(Duration::from_millis(30))
                }
                _ => return fail("The Kobo database stayed busy. No metadata was changed."),
            }
            if start.elapsed() > Duration::from_secs(180) {
                return fail("Kobo backup timed out. Retry when the reader is idle.");
            }
        }
        drop(backup);
        let check: String = destination.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if check != "ok" {
            return fail("Kobo backup failed its integrity check.");
        }
        // A single standalone snapshot is sufficient to reopen the archived database.
        destination.pragma_update(None, "journal_mode", "DELETE")?;
    }
    fs::OpenOptions::new().write(true).open(&temp)?.sync_all()?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let nonce = temp.file_name().unwrap().to_string_lossy();
    let path = directory.join(format!(
        "KoboReader-{stamp}-{}.sqlite",
        nonce.trim_start_matches(".snapshot-")
    ));
    temp.persist_noclobber(&path).map_err(|e| e.error)?;
    crate::sync::sync_directory(directory)?;
    Ok(path)
}

pub(crate) fn repair(
    device: &Device,
    backups: &Path,
    books: &[Metadata],
    allow_newer: bool,
) -> Result<(usize, Option<PathBuf>)> {
    let index = Index::open(device, allow_newer)?;
    let Some(read) = index.conn.as_ref() else {
        return fail(index.info.message);
    };
    let sql = RepairSql::new(read)?;
    let mut edits = Vec::new();
    for book in books {
        if index.book(&book.path)?.is_some() && sql.differs(read, book)? {
            edits.push(book);
        }
    }
    if edits.is_empty() {
        return Ok((0, None));
    }
    let (changed, backup) = backed_up_update(device, backups, read, allow_newer, |tx| {
        let mut changed = 0;
        for book in edits {
            let count = tx.execute(
                &sql.update,
                params![
                    content_id(&book.path),
                    book.title,
                    book.series,
                    book.number.to_string()
                ],
            )?;
            if count > 1 {
                return fail("Ambiguous Kobo content ID. Metadata repair rolled back.");
            }
            changed += count;
        }
        Ok(changed)
    })?;
    Ok((changed, Some(backup)))
}

pub(crate) fn backed_up_update(
    device: &Device,
    backups: &Path,
    read: &Connection,
    allow_newer: bool,
    work: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<usize>,
) -> Result<(usize, PathBuf)> {
    // The same connection's data_version detects a competing commit between backup and reservation.
    let mut writer =
        Connection::open_with_flags(device.database()?, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    writer.busy_timeout(Duration::from_secs(2))?;
    let before: i64 = writer.pragma_query_value(None, "data_version", |r| r.get(0))?;
    let backup = snapshot(read, backups)?;
    device.verify()?;
    let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let after: i64 = tx.pragma_query_value(None, "data_version", |r| r.get(0))?;
    if before != after || !schema(&tx, allow_newer)?.writable {
        return fail("Kobo database changed during backup. Retry metadata repair.");
    }
    let changed = work(&tx)?;
    device.verify()?;
    tx.commit()?;
    Ok((changed, backup))
}

pub(crate) fn organize(
    device: &Device,
    backups: &Path,
    series: Option<&str>,
    edits: &[okuu_core::reader::BookEdit],
) -> Result<(usize, PathBuf)> {
    let index = Index::open(device, false)?;
    let read = index
        .conn
        .as_ref()
        .ok_or_else(|| crate::Error::Message(index.info.message.clone()))?;
    let cols = columns(read)?;
    let mut fields = vec!["Title=?2", "Series=?3", "SeriesNumber=?4"];
    if cols.contains("seriesid") {
        fields.push("SeriesID=CASE WHEN Series IS NOT ?3 THEN ?3 ELSE SeriesID END");
    }
    if cols.contains("seriesnumberfloat") {
        fields.push("SeriesNumberFloat=CASE WHEN CAST(SeriesNumber AS TEXT) IS NOT ?4 THEN CAST(?4 AS REAL) ELSE SeriesNumberFloat END");
    }
    let update = format!("UPDATE content SET {} WHERE {MATCH_BOOK}", fields.join(","));
    backed_up_update(device, backups, read, false, |tx| {
        for edit in edits {
            if !edit.id.starts_with("file:///mnt/onboard/") {
                return fail("Only installed sideloaded books support reviewed metadata edits.");
            }
            let current = tx.query_row(
                &format!("SELECT Title,Series,CAST(SeriesNumber AS TEXT) FROM content WHERE {MATCH_BOOK}"),
                [&edit.id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)),
            ).optional()?;
            if current.as_ref()
                != Some(&(
                    edit.old_title.clone(),
                    edit.old_series.clone(),
                    edit.old_number.clone(),
                ))
            {
                return fail("A book changed after review. Refresh the catalog and review again.");
            }
            if tx.execute(&update, params![edit.id, edit.title, series, edit.number])? != 1 {
                return fail(
                    "The reviewed book could not be identified uniquely. Changes rolled back.",
                );
            }
        }
        Ok(edits.len())
    })
}
