use crate::{Device, Result, database, device::plain, fail};
use okuu_core::reader::ReaderBook;
use percent_encoding::percent_decode_str;
use rusqlite::{Connection, OpenFlags};
use std::{
    collections::HashSet,
    path::{Component, Path},
};

pub(crate) fn installed_filter(columns: &HashSet<String>) -> &'static str {
    if columns.contains("isdownloaded") {
        " AND (lower(CAST(IsDownloaded AS TEXT)) IN ('1','true')
               OR (IsDownloaded IS NULL AND ContentID LIKE 'file:///mnt/%'))"
    } else {
        ""
    }
}

fn installed(root: &Path, relative: &str) -> Result<bool> {
    if relative.contains('\\') {
        return Ok(false);
    }
    let mut path = root.to_path_buf();
    let parts: Vec<_> = relative.split('/').collect();
    for (index, part) in parts.iter().enumerate() {
        if part.starts_with('.')
            || part.contains(':')
            || part.contains('\0')
            || !matches!(
                Path::new(part).components().collect::<Vec<_>>().as_slice(),
                [Component::Normal(_)]
            )
        {
            return Ok(false);
        }
        path.push(part);
        let meta = match plain(&path) {
            Ok(Some(meta)) => meta,
            Ok(None) | Err(crate::Error::Message(_)) => return Ok(false),
            Err(e) => return Err(e),
        };
        if index + 1 == parts.len() {
            return Ok(meta.is_file());
        }
        if !meta.is_dir() {
            return Ok(false);
        }
    }
    Ok(false)
}

impl Device {
    /// Read the reader's catalog independently of OkuuManga's transfer ledger.
    pub fn catalog_books(&self) -> Result<(Vec<ReaderBook>, bool)> {
        let conn = Connection::open_with_flags(self.database()?, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        self.catalog_books_from(&conn)
    }

    /// Read only the named books, so a cover request does not check every file on the reader.
    pub fn catalog_books_by_id(&self, ids: &[String]) -> Result<Vec<ReaderBook>> {
        let conn = Connection::open_with_flags(self.database()?, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Ok(self.select_books(&conn, Some(ids))?.0)
    }

    pub(crate) fn catalog_books_from(&self, conn: &Connection) -> Result<(Vec<ReaderBook>, bool)> {
        self.select_books(conn, None)
    }

    fn select_books(
        &self,
        conn: &Connection,
        only: Option<&[String]>,
    ) -> Result<(Vec<ReaderBook>, bool)> {
        let cols = database::columns(conn)?;
        if !["contentid", "bookid", "contenttype", "title"]
            .iter()
            .all(|c| cols.contains(*c))
        {
            return fail("The reader catalog is missing book identity fields.");
        }
        let writable = database::schema(conn, false).is_ok_and(|info| info.writable);
        let optional = |col: &'static str| if cols.contains(col) { col } else { "NULL" };
        let filter = installed_filter(&cols);
        let named = only.map_or(String::new(), |ids| {
            format!(" AND ContentID IN ({})", vec!["?"; ids.len()].join(","))
        });
        let sql = format!("SELECT ContentID,Title,{},CAST({} AS TEXT),{},{},{} FROM content
            WHERE ContentType=6 AND BookID IS NULL AND ContentID IS NOT NULL{filter}{named} ORDER BY ContentID",
            optional("series"),optional("seriesnumber"),optional("readstatus"),optional("___percentread"),optional("attribution"));
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(only.unwrap_or_default()))?;
        let mut books = Vec::new();
        let mut ids = HashSet::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            if !ids.insert(id.clone()) {
                return fail("The reader catalog contains duplicate book IDs.");
            }
            let relative = id.strip_prefix("file:///mnt/onboard/");
            let mut folder = None;
            let mut relative_path = None;
            if let Some(raw) = relative {
                let decoded = percent_decode_str(raw).decode_utf8_lossy();
                let path = if installed(self.root(), raw)? {
                    raw
                } else if decoded != raw && installed(self.root(), &decoded)? {
                    decoded.as_ref()
                } else {
                    continue;
                };
                folder = path.rsplit_once('/').map(|(parent, _)| parent.to_owned());
                relative_path = Some(path.into());
            }
            let title: Option<String> = row.get(1)?;
            let editable = writable
                && relative.is_some()
                && title.as_ref().is_some_and(|t| !t.trim().is_empty());
            books.push(ReaderBook {
                author: row.get(6)?,
                title: title
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| id.rsplit('/').next().unwrap_or(&id).to_owned()),
                id,
                series: row.get(2)?,
                number: row.get(3)?,
                folder,
                relative_path,
                editable,
                state: match row.get::<_, Option<i64>>(4)? {
                    Some(0) => Some("Unread"),
                    Some(1) => Some("Reading"),
                    Some(2) => Some("Finished"),
                    _ => None,
                },
                percent: row
                    .get::<_, Option<f64>>(5)?
                    .filter(|v| (0.0..=100.0).contains(v)),
            });
        }
        self.verify()?;
        Ok((
            books,
            cols.contains("readstatus") || cols.contains("___percentread"),
        ))
    }
}
