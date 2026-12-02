use super::{Collection, CollectionBook, CollectionDraft};
use crate::{Result, database, fail};
use okuu_core::{natural_cmp, reader::ReaderBook};
use okuu_metadata::author::is_converter_credit;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize)]
pub struct AuthorCollectionSuggestion {
    pub name: String,
    pub identity: Option<String>,
    pub missing: Vec<CollectionBook>,
    pub collected: Vec<CollectionBook>,
}

fn name_key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn standalone_author(credit: Option<&str>, series: Option<&str>) -> Option<String> {
    if series.is_some_and(|s| !s.trim().is_empty()) {
        return None;
    }
    let raw = credit?;
    if raw.chars().any(char::is_control) {
        return None;
    }
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let key = name.to_lowercase();
    if name.chars().count() > 100
        || !name.chars().any(char::is_alphabetic)
        || is_converter_credit(&name)
        || matches!(
            key.as_str(),
            "unknown"
                | "unknown author"
                | "anonymous"
                | "various"
                | "various authors"
                | "multiple authors"
                | "uncredited"
                | "n/a"
                | "none"
                | "tbd"
                | "shortlist"
                | "wishlist"
        )
        || name.contains([';', '|', '&', '/'])
        || key.contains(" and ")
        || name.matches(',').count() > 1
        || name.split_once(',').is_some_and(|(a, b)| {
            a.split_whitespace().count() > 1 && b.split_whitespace().count() > 1
        })
    {
        return None;
    }
    Some(name)
}

// Keep the original shelf spelling and identity. A hidden, ambiguous or orphaned name
// cannot be reused for a new author collection.
fn shelf_names<'a>(
    db: &Connection,
    shelves: &'a [Collection],
) -> Result<BTreeMap<String, Option<&'a Collection>>> {
    let active: BTreeMap<_, _> = shelves.iter().map(|s| (s.name.as_str(), s)).collect();
    let mut names = BTreeMap::new();
    let mut query = db.prepare("SELECT Name,Id,InternalName FROM Shelf")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let name: Option<String> = row.get(0)?;
        let shelf = name.as_deref().and_then(|n| active.get(n)).copied();
        let aliases = [name, row.get(1)?, row.get(2)?];
        let keys: BTreeSet<_> = aliases
            .iter()
            .flatten()
            .map(|alias| name_key(alias))
            .collect();
        for key in keys {
            let target = shelf.filter(|s| name_key(&s.name) == key && super::valid_name(&s.name));
            names
                .entry(key)
                .and_modify(|existing| *existing = None)
                .or_insert(target);
        }
    }
    let mut links =
        db.prepare("SELECT DISTINCT ShelfName FROM ShelfContent WHERE ShelfName IS NOT NULL")?;
    for name in links.query_map([], |r| r.get::<_, String>(0))? {
        let name = name?;
        let entry = names.entry(name_key(&name)).or_default();
        if entry.is_some_and(|s| s.name != name) {
            *entry = None;
        }
    }
    Ok(names)
}

pub(super) fn suggestions(
    db: &Connection,
    books: &[ReaderBook],
    shelves: &[Collection],
) -> Result<Vec<AuthorCollectionSuggestion>> {
    let mut authors = BTreeMap::new();
    for book in books {
        if let Some(name) = standalone_author(book.author.as_deref(), book.series.as_deref()) {
            let (_, titles) = authors
                .entry(name.to_lowercase())
                .or_insert_with(|| (name, Vec::new()));
            titles.push(book);
        }
    }
    let targets = shelf_names(db, shelves)?;
    let mut result = Vec::new();
    for (key, (credit, mut books)) in authors {
        if books.len() < 2 || matches!(targets.get(&key), Some(None)) {
            continue;
        }
        let shelf = targets.get(&key).copied().flatten();
        let members: BTreeSet<_> = shelf.into_iter().flat_map(|s| &s.members).collect();
        books.sort_by(|a, b| natural_cmp(&a.title, &b.title).then(a.id.cmp(&b.id)));
        let (collected, missing): (Vec<_>, Vec<_>) = books
            .into_iter()
            .map(|b| CollectionBook {
                id: b.id.clone(),
                title: b.title.clone(),
            })
            .partition(|b| members.contains(&b.id));
        if !missing.is_empty() {
            result.push(AuthorCollectionSuggestion {
                name: shelf.map_or(credit, |s| s.name.clone()),
                identity: shelf.map(|s| s.identity.clone()),
                missing,
                collected,
            });
        }
    }
    Ok(result)
}

pub(super) fn check_additions(
    db: &Connection,
    shelves: &[Collection],
    draft: &CollectionDraft,
) -> Result<()> {
    if draft.identity.is_none() && draft.add.len() < 2 {
        return fail("A new suggested author collection needs at least two matching books.");
    }
    let key = name_key(&draft.name);
    let targets = shelf_names(db, shelves)?;
    let current = match targets.get(&key) {
        Some(Some(shelf)) => {
            shelf.name == draft.name && Some(&shelf.identity) == draft.identity.as_ref()
        }
        None => draft.identity.is_none(),
        Some(None) => false,
    };
    if !current || !draft.remove.is_empty() || !database::columns(db)?.contains("attribution") {
        return fail("The author collection changed. Reload suggestions and review again.");
    }
    let mut query = db.prepare("SELECT Attribution,Series FROM content WHERE ContentID=? AND BookID IS NULL AND ContentType=6")?;
    for id in &draft.add {
        let row = query
            .query_row([id], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                ))
            })
            .optional()?;
        let author = row
            .and_then(|(credit, series)| standalone_author(credit.as_deref(), series.as_deref()));
        if author.is_none_or(|a| a.to_lowercase() != key) {
            return fail("A book’s author or series changed. Reload suggestions and review again.");
        }
    }
    Ok(())
}
