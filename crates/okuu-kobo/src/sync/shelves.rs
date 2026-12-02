use super::{Manager, RepairResult};
use crate::{Error, Result, database, fail, key};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod authors;
pub use authors::AuthorCollectionSuggestion;

#[derive(Debug, Serialize)]
pub struct Collection {
    pub name: String,
    pub identity: String,
    pub members: Vec<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CollectionDraft {
    pub name: String,
    /// None means the user selected New collection.
    pub identity: Option<String>,
    pub add: Vec<String>,
    pub remove: Vec<String>,
    #[serde(default)]
    pub author_suggestion: bool,
}
#[derive(Debug, Serialize)]
pub struct Collections {
    pub shelves: Vec<Collection>,
    pub author_suggestions: Vec<AuthorCollectionSuggestion>,
    pub undo: Option<CollectionDraft>,
}
#[derive(Debug, Serialize)]
pub struct CollectionBook {
    pub id: String,
    pub title: String,
}
#[derive(Debug, Serialize)]
pub struct CollectionReview {
    pub token: String,
    pub name: String,
    pub creates: bool,
    pub add: Vec<CollectionBook>,
    pub remove: Vec<CollectionBook>,
}

const UNDO_TABLE: &str = "CREATE TABLE IF NOT EXISTS kobo_collection_history(
    seq INTEGER PRIMARY KEY, device TEXT NOT NULL, undo TEXT NOT NULL)";
const USER_SHELF: &str = "lower(CAST(_IsDeleted AS TEXT)) IN ('false','0')
    AND lower(CAST(_IsVisible AS TEXT)) IN ('true','1') AND (Type='UserTag' OR Type IS NULL)
    AND lower(COALESCE(InternalName, Name)) NOT IN ('shortlist','wishlist')";
const ACTIVE: &str = "lower(CAST(_IsDeleted AS TEXT)) IN ('false','0')";

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.chars().count() <= 100
        && !name.chars().any(char::is_control)
}

fn shape(db: &Connection) -> Result<()> {
    if !database::schema(db, false)?.writable {
        return fail("This Kobo catalog does not support collection changes.");
    }
    for (table, fields) in [
        (
            "Shelf",
            &[
                "Id",
                "Name",
                "InternalName",
                "Type",
                "CreationDate",
                "LastModified",
                "_IsDeleted",
                "_IsVisible",
                "_IsSynced",
            ][..],
        ),
        (
            "ShelfContent",
            &[
                "ShelfName",
                "ContentId",
                "DateModified",
                "_IsDeleted",
                "_IsSynced",
            ][..],
        ),
    ] {
        let mut stmt = db.prepare(&format!("PRAGMA table_info({table})"))?;
        let cols: BTreeSet<_> = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .collect::<rusqlite::Result<_>>()?;
        if !fields
            .iter()
            .all(|name| cols.iter().any(|c| c.eq_ignore_ascii_case(name)))
        {
            return fail("This Kobo catalog does not expose editable collections.");
        }
    }
    Ok(())
}

fn list(db: &Connection) -> Result<Vec<Collection>> {
    let mut stmt = db.prepare(&format!(
        "SELECT Id,Name,CreationDate FROM Shelf WHERE {USER_SHELF}
         AND Id IS NOT NULL AND Name IS NOT NULL ORDER BY Name COLLATE NOCASE, Id"
    ))?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    })?;
    let mut members = db.prepare(&format!(
        "SELECT ContentId FROM ShelfContent WHERE ShelfName=? AND {ACTIVE} ORDER BY ContentId"
    ))?;
    let mut shelves = Vec::new();
    for row in rows {
        let (id, name, date) = row?;
        let identity = key(serde_json::to_vec(&(id, &name, date))?);
        let books = members
            .query_map([&name], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        shelves.push(Collection {
            name,
            identity,
            members: books,
        });
    }
    Ok(shelves)
}

fn review(
    db: &Connection,
    device: &str,
    draft: &CollectionDraft,
    installed: &BTreeMap<String, String>,
) -> Result<CollectionReview> {
    shape(db)?;
    let name = draft.name.as_str();
    if !valid_name(name) {
        return fail("Enter a collection name of 1 to 100 characters without surrounding spaces.");
    }
    let shelves = list(db)?;
    if draft.author_suggestion {
        authors::check_additions(db, &shelves, draft)?;
    }
    if ["Shortlist", "Wishlist"]
        .iter()
        .any(|v| name.eq_ignore_ascii_case(v))
    {
        return fail("This name belongs to a built-in Kobo collection. Choose another name.");
    }
    let existing = shelves.iter().find(|s| s.name == name);
    let collisions: i64 = db.query_row(
        "SELECT COUNT(*) FROM Shelf WHERE Name=?1 COLLATE NOCASE OR Id=?1 COLLATE NOCASE
         OR InternalName=?1 COLLATE NOCASE",
        [name],
        |r| r.get(0),
    )?;
    let creates = match (&draft.identity, existing, collisions) {
        (None, None, 0) => true,
        (Some(identity), Some(s), 1) if identity == &s.identity => false,
        _ => {
            return fail(
                "The collection name is in use or its identity changed. Reload collections and review again.",
            );
        }
    };
    if creates
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM ShelfContent WHERE ShelfName=? COLLATE NOCASE)",
            [name],
            |r| r.get::<_, bool>(0),
        )?
    {
        return fail(
            "This name has previous Kobo membership records. Choose another collection name.",
        );
    }
    let members: BTreeSet<_> = existing
        .into_iter()
        .flat_map(|s| s.members.iter())
        .collect();
    let filter = crate::catalog::installed_filter(&database::columns(db)?);
    let book_sql = format!(
        "SELECT COUNT(*) FROM content WHERE ContentID=?1 AND BookID IS NULL AND ContentType=6
         AND (CASE WHEN Title IS NULL OR trim(Title)='' THEN ?3 ELSE Title END) IS ?2{filter}"
    );
    let mut book_row = db.prepare(&book_sql)?;
    let mut seen = BTreeSet::new();
    let mut changes = |ids: &[String], adding: bool| -> Result<Vec<CollectionBook>> {
        let mut result = Vec::new();
        for id in ids {
            let title = installed.get(id).ok_or_else(|| {
                Error::Message("A selected book is no longer installed. Reload collections.".into())
            })?;
            if !seen.insert(id.clone()) || members.contains(id) == adding {
                return fail("Collection membership changed. Reload collections and review again.");
            }
            // Recheck the top-level catalog row inside the write transaction.
            let fallback = id.rsplit('/').next().unwrap_or(id);
            let rows: i64 = book_row.query_row(params![id, title, fallback], |r| r.get(0))?;
            if rows != 1 {
                return fail("A selected book changed. Reload collections and review again.");
            }
            result.push(CollectionBook {
                id: id.clone(),
                title: title.clone(),
            });
        }
        result.sort_by(|a, b| okuu_core::natural_cmp(&a.title, &b.title).then(a.id.cmp(&b.id)));
        Ok(result)
    };
    let add = changes(&draft.add, true)?;
    let remove = changes(&draft.remove, false)?;
    if add.is_empty() && remove.is_empty() {
        return fail("Select at least one membership change.");
    }
    let token = key(serde_json::to_vec(&(
        device,
        name,
        &draft.identity,
        &add,
        &remove,
    ))?);
    let token = if draft.author_suggestion {
        key(format!("author additions/{token}"))
    } else {
        token
    };
    Ok(CollectionReview {
        token,
        name: name.into(),
        creates,
        add,
        remove,
    })
}

impl Manager {
    fn shelf_db(&self) -> Result<Connection> {
        Ok(Connection::open_with_flags(
            self.device.database()?,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?)
    }
    fn shelf_books(&self) -> Result<BTreeMap<String, String>> {
        Ok(self
            .device
            .catalog_books()?
            .0
            .into_iter()
            .map(|b| (b.id, b.title))
            .collect())
    }
    pub fn collections(&self) -> Result<Collections> {
        let mut read = self.shelf_db()?;
        let db = read.transaction()?;
        shape(&db)?;
        let shelves = list(&db)?;
        let (books, _) = self.device.catalog_books_from(&db)?;
        let author_suggestions = authors::suggestions(&db, &books, &shelves)?;
        let installed = books.into_iter().map(|b| (b.id, b.title)).collect();
        self.ledger.execute_batch(UNDO_TABLE)?;
        let mut history = self
            .ledger
            .prepare("SELECT undo FROM kobo_collection_history WHERE device=? ORDER BY seq DESC")?;
        let mut rows = history.query([&self.device.info.id])?;
        let mut undo = None;
        while let Some(row) = rows.next()? {
            let raw: String = row.get(0)?;
            let draft: CollectionDraft = serde_json::from_str(&raw)?;
            // An interrupted transaction or a later manual edit must never offer a stale undo.
            if review(&db, &self.device.info.id, &draft, &installed).is_ok() {
                undo = Some(draft);
                break;
            }
        }
        self.device.verify()?;
        Ok(Collections {
            shelves,
            author_suggestions,
            undo,
        })
    }
    pub fn preview_collection(&self, draft: &CollectionDraft) -> Result<CollectionReview> {
        let result = review(
            &self.shelf_db()?,
            &self.device.info.id,
            draft,
            &self.shelf_books()?,
        )?;
        self.device.verify()?;
        Ok(result)
    }
    pub fn apply_collection(&self, draft: &CollectionDraft, token: &str) -> Result<RepairResult> {
        let read = self.shelf_db()?;
        let books = self.shelf_books()?;
        let device = &self.device.info.id;
        if review(&read, device, draft, &books)?.token != token {
            return fail("The collection review expired. Preview the changes again.");
        }
        self.ledger.execute_batch(UNDO_TABLE)?;
        let mut history_id = 0;
        let result = database::backed_up_update(
            &self.device,
            &self.state.join("backups"),
            &read,
            false,
            |tx| {
                let plan = review(tx, device, draft, &books)?;
                if plan.token != token {
                    return fail("The collection changed after review.");
                }
                let name = &plan.name;
                let now: String =
                    tx.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ','now')", [], |r| {
                        r.get(0)
                    })?;
                if plan.creates {
                    tx.execute(
                        "INSERT INTO Shelf(Id,InternalName,Name,Type,CreationDate,LastModified,
                                           _IsDeleted,_IsVisible,_IsSynced)
                         VALUES(?1,?1,?1,'UserTag',?2,?2,'false','true','false')",
                        params![name, now],
                    )?;
                }
                for entry in &plan.add {
                    let revived = tx.execute(
                        "UPDATE ShelfContent SET _IsDeleted='false',DateModified=?3
                         WHERE ShelfName=?1 AND ContentId=?2 AND lower(CAST(_IsDeleted AS TEXT)) IN ('true','1')",
                        params![name, entry.id, now],
                    )?;
                    if revived == 0 {
                        tx.execute(
                            "INSERT INTO ShelfContent(ShelfName,ContentId,DateModified,_IsDeleted,_IsSynced)
                             VALUES(?,?,?,'false','false')",
                            params![name, entry.id, now],
                        )?;
                    } else if revived != 1 {
                        return fail("Ambiguous collection membership.");
                    }
                }
                for entry in &plan.remove {
                    let changed = tx.execute(
                        &format!(
                            "UPDATE ShelfContent SET _IsDeleted='true',DateModified=?3
                                  WHERE ShelfName=?1 AND ContentId=?2 AND {ACTIVE}"
                        ),
                        params![name, entry.id, now],
                    )?;
                    if changed != 1 {
                        return fail("Collection membership changed during the edit.");
                    }
                }
                let identity = list(tx)?
                    .into_iter()
                    .find(|s| s.name == *name)
                    .ok_or_else(|| Error::Message("Could not verify the new collection.".into()))?
                    .identity;
                let undo = CollectionDraft {
                    name: name.clone(),
                    identity: Some(identity),
                    add: draft.remove.clone(),
                    remove: draft.add.clone(),
                    author_suggestion: false,
                };
                review(tx, device, &undo, &books)?;
                // Save the inverse before the reader commit. It is usable only if the expected memberships exist.
                self.ledger.execute(
                    "INSERT INTO kobo_collection_history(device,undo) VALUES(?,?)",
                    params![device, serde_json::to_string(&undo)?],
                )?;
                history_id = self.ledger.last_insert_rowid();
                Ok(plan.add.len() + plan.remove.len())
            },
        );
        let (updated, backup) = result?;
        // The new receipt is already durable. A cleanup interruption leaves only extra history.
        let _ = self.ledger.execute(
            "DELETE FROM kobo_collection_history WHERE device=? AND seq<?",
            params![device, history_id],
        );
        Ok(RepairResult {
            updated,
            backup: Some(backup),
        })
    }
}
