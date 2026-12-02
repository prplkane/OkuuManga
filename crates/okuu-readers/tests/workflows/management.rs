use super::{Fixture, bookmark, index};
use crate::opening::epub;
use okuu_kobo::{AuthorCollectionSuggestion, CollectionDraft, Manager};
use okuu_readers::Reader;
use rusqlite::{Connection, params};
use std::fs;

fn shelves(conn: &Connection) {
    conn.execute_batch("CREATE TABLE Shelf(Id TEXT PRIMARY KEY,InternalName TEXT,Name TEXT,Type TEXT,CreationDate TEXT,LastModified TEXT,_IsDeleted BOOL,_IsVisible BOOL,_IsSynced BOOL);
        CREATE TABLE ShelfContent(ShelfName TEXT,ContentId TEXT,DateModified TEXT,_IsDeleted BOOL,_IsSynced BOOL,PRIMARY KEY(ShelfName,ContentId));").unwrap();
}
fn manager(f: &Fixture) -> Manager {
    let Reader::Kobo(device) = f.reader() else {
        panic!("expected a Kobo")
    };
    Manager::open(device, &f.db, &f.cache).unwrap()
}
fn add(f: &Fixture, c: &Connection, file: &str, title: &str) -> String {
    f.file(file);
    index(c, file, title)
}
fn draft(name: &str, add: Vec<String>) -> CollectionDraft {
    CollectionDraft {
        name: name.into(),
        identity: None,
        add,
        remove: vec![],
        author_suggestion: false,
    }
}

fn credited(f: &Fixture, db: &Connection, title: &str, author: &str) -> String {
    let id = add(f, db, &format!("Books/{title}.epub"), title);
    db.execute(
        "UPDATE content SET Attribution=? WHERE ContentID=?",
        params![author, id],
    )
    .unwrap();
    id
}

fn suggested_draft(group: &AuthorCollectionSuggestion) -> CollectionDraft {
    CollectionDraft {
        name: group.name.clone(),
        identity: group.identity.clone(),
        add: group.missing.iter().map(|b| b.id.clone()).collect(),
        remove: Vec::new(),
        author_suggestion: true,
    }
}

#[test]
fn author_collections_find_missing_standalones_and_respect_existing_shelf_names() {
    let f = Fixture::new();
    let db = f.kobo(176);
    shelves(&db);
    db.execute_batch(
        "ALTER TABLE content ADD COLUMN Attribution TEXT;
        INSERT INTO Shelf(Id,Name,Type,_IsDeleted,_IsVisible) VALUES
            ('a','Éna Chen','UserTag','false','true'),('b','C  D','UserTag','true','true'),
            ('c','E F','UserTag','false','true'),('d','e f','UserTag','false','true'),
            ('system','G H','SystemTag','false','true');
        INSERT INTO ShelfContent VALUES('I  J','old','old','true','true');",
    )
    .unwrap();
    let already = credited(&f, &db, "Blue", "  ÉNA  CHEN ");
    let missing = credited(&f, &db, "Red", "éna chen");
    let series_book = credited(&f, &db, "Silver", "Éna Chen");
    let unrelated = credited(&f, &db, "Unrelated", "Single Author");
    for (n, other) in [
        "Unknown Author",
        "Kindle Comic Converter v7.1",
        "KCC",
        "calibre",
        "Various Authors",
        "A Writer & B Artist",
        "C D",
        "E F",
        "G H",
        "I J",
        "",
    ]
    .iter()
    .enumerate()
    {
        for copy in 1..=2 {
            credited(&f, &db, &format!("Example {n}-{copy}"), other);
        }
    }
    db.execute(
        "UPDATE content SET Series='Existing series',SeriesNumber='4' WHERE ContentID=?",
        [&series_book],
    )
    .unwrap();
    for id in [&already, &unrelated] {
        db.execute(
            "INSERT INTO ShelfContent VALUES('Éna Chen',?,'old','false','true')",
            [id],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO ShelfContent VALUES('Éna Chen',?,'old','true','false')",
        [&missing],
    )
    .unwrap();
    let m = manager(&f);
    let groups = m.collections().unwrap().author_suggestions;
    assert_eq!(groups.len(), 1);
    let group = &groups[0];
    assert_eq!(group.name, "Éna Chen");
    assert_eq!(group.collected.len(), 1);
    assert_eq!(group.collected[0].id, already);
    assert_eq!(group.missing.len(), 1);
    assert_eq!(group.missing[0].id, missing);
    let mut changes = suggested_draft(group);
    changes.remove.push(unrelated.clone());
    assert!(m.preview_collection(&changes).is_err());
    changes.remove.clear();
    let review = m.preview_collection(&changes).unwrap();
    assert!(!review.creates && review.remove.is_empty());
    m.apply_collection(&changes, &review.token).unwrap();
    let after = m.collections().unwrap();
    assert!(after.author_suggestions.is_empty());
    let shelf = after.shelves.iter().find(|s| s.name == group.name).unwrap();
    assert_eq!(shelf.members.len(), 3);
    assert!(shelf.members.contains(&unrelated) && !shelf.members.contains(&series_book));
    assert_eq!(after.undo.unwrap().remove, [missing]);
}

#[test]
fn author_approval_revalidates_credit_and_series_but_accepts_updated_reading_progress() {
    let f = Fixture::new();
    let db = f.kobo(176);
    shelves(&db);
    db.execute_batch("ALTER TABLE content ADD COLUMN Attribution TEXT;")
        .unwrap();
    let a = credited(&f, &db, "Night Window", "A. Lane");
    let b = credited(&f, &db, "Doorway", "A. Lane");
    db.execute(
        "UPDATE content SET SeriesNumber='2.50',SeriesNumberFloat=2.5 WHERE ContentID=?",
        [&a],
    )
    .unwrap();
    db.execute("INSERT INTO Bookmark VALUES(?,'page-17')", [&a])
        .unwrap();
    let m = manager(&f);
    let changes = suggested_draft(&m.collections().unwrap().author_suggestions[0]);
    let plan = m.preview_collection(&changes).unwrap();
    assert!(plan.creates);
    let mut manual = changes.clone();
    manual.author_suggestion = false;
    assert!(m.apply_collection(&manual, &plan.token).is_err());
    db.execute(
        "UPDATE content SET Attribution='Another Author' WHERE ContentID=?",
        [&b],
    )
    .unwrap();
    assert!(m.apply_collection(&changes, &plan.token).is_err());
    db.execute(
        "UPDATE content SET Attribution='A. Lane',Series='A series' WHERE ContentID=?",
        [&b],
    )
    .unwrap();
    assert!(m.apply_collection(&changes, &plan.token).is_err());
    assert!(m.collections().unwrap().shelves.is_empty());
    db.execute("UPDATE content SET Series=NULL WHERE ContentID=?", [&b])
        .unwrap();
    db.execute(
        "UPDATE content SET ___PercentRead=63.25 WHERE ContentID=?",
        [&a],
    )
    .unwrap();
    let saved = m.apply_collection(&changes, &plan.token).unwrap();
    assert_eq!(saved.updated, 2);
    assert!(saved.backup.unwrap().is_file());
    assert!(m.apply_collection(&changes, &plan.token).is_err());
    drop(m);
    let reopened = manager(&f).collections().unwrap();
    assert!(reopened.author_suggestions.is_empty());
    assert_eq!(reopened.shelves[0].members.len(), 2);
    assert_eq!(
        bookmark(&db, &a),
        (1, 63.25, "last week".into(), "page-17".into())
    );
    let labels: (String, Option<String>, String, f64) = db
        .query_row(
            "SELECT Title,Series,SeriesNumber,SeriesNumberFloat FROM content WHERE ContentID=?",
            [&a],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(labels, ("Night Window".into(), None, "2.50".into(), 2.5));
}

#[test]
fn collection_review_reopen_undo_and_redo_only_touch_membership() {
    let f = Fixture::new();
    let c = f.kobo(176);
    shelves(&c);
    let a = add(&f, &c, "Books/A.cbz", "A");
    let b = add(&f, &c, "Books/B.cbz", "B");
    let other = add(&f, &c, "Books/C.cbz", "C");
    c.execute("INSERT INTO Bookmark VALUES(?,'page-7')", [&a])
        .unwrap();
    c.execute(
        "UPDATE content SET Series='Night',SeriesNumber='2.5' WHERE ContentID=?",
        [&other],
    )
    .unwrap();
    let files = fs::read(f.root.join("Books/A.cbz")).unwrap();
    let changes = draft("An Author", vec![b.clone(), a.clone()]);
    let (token, backup) = {
        let m = manager(&f);
        let p = m.preview_collection(&changes).unwrap();
        assert!(p.creates);
        assert_eq!(
            p.add.iter().map(|b| &b.title).collect::<Vec<_>>(),
            ["A", "B"]
        );
        assert!(m.collections().unwrap().shelves.is_empty());
        assert!(m.apply_collection(&changes, "different").is_err());
        (
            p.token.clone(),
            m.apply_collection(&changes, &p.token)
                .unwrap()
                .backup
                .unwrap(),
        )
    };
    let before = Connection::open(backup).unwrap();
    assert_eq!(
        before
            .query_row("SELECT COUNT(*) FROM Shelf", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(manager(&f).apply_collection(&changes, &token).is_err());
    // New progress and an unrelated member appear after the app closes.
    c.execute(
        "UPDATE content SET ___PercentRead=79 WHERE ContentID=?",
        [&a],
    )
    .unwrap();
    c.execute(
        "UPDATE Bookmark SET position='page-17' WHERE VolumeID=?",
        [&a],
    )
    .unwrap();
    c.execute(
        "INSERT INTO ShelfContent VALUES('An Author',?,'later','false','true')",
        [&other],
    )
    .unwrap();
    let state = manager(&f).collections().unwrap();
    assert_eq!(state.shelves[0].members.len(), 3);
    let undo = state.undo.unwrap();
    assert_eq!(undo.remove.len(), 2);
    let m = manager(&f);
    let p = m.preview_collection(&undo).unwrap();
    assert_eq!(p.remove.len(), 2);
    m.apply_collection(&undo, &p.token).unwrap();
    let end = m.collections().unwrap();
    assert_eq!(end.shelves[0].members, vec![other.clone()]);
    let redo = end.undo.unwrap();
    let p = m.preview_collection(&redo).unwrap();
    m.apply_collection(&redo, &p.token).unwrap();
    assert_eq!(m.collections().unwrap().shelves[0].members.len(), 3);
    assert_eq!(
        bookmark(&c, &a),
        (1, 79.0, "last week".into(), "page-17".into())
    );
    assert_eq!(
        c.query_row(
            "SELECT Title,Series,SeriesNumber FROM content WHERE ContentID=?",
            [&a],
            |r| Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?
            ))
        )
        .unwrap(),
        ("A".into(), None, None)
    );
    assert_eq!(
        c.query_row(
            "SELECT SeriesNumber FROM content WHERE ContentID=?",
            [other],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "2.5"
    );
    assert_eq!(fs::read(f.root.join("Books/A.cbz")).unwrap(), files);
}

#[test]
fn stale_membership_and_mid_write_failures_are_atomic_and_retryable() {
    let f = Fixture::new();
    let c = f.kobo(176);
    shelves(&c);
    let a = add(&f, &c, "a.cbz", "A");
    let b = add(&f, &c, "b.cbz", "B");
    let m = manager(&f);
    let target = draft("Creator", vec![a.clone(), b.clone()]);
    let p = m.preview_collection(&target).unwrap();
    c.execute("UPDATE content SET Title='Changed' WHERE ContentID=?", [&b])
        .unwrap();
    assert!(m.apply_collection(&target, &p.token).is_err());
    let p = m.preview_collection(&target).unwrap();
    c.execute_batch("CREATE TRIGGER stop_second BEFORE INSERT ON ShelfContent WHEN NEW.ContentId LIKE '%b.cbz' BEGIN SELECT RAISE(ABORT,'disconnected'); END;").unwrap();
    assert!(m.apply_collection(&target, &p.token).is_err());
    assert!(m.collections().unwrap().shelves.is_empty());
    assert_eq!(
        c.query_row("SELECT count(*) FROM ShelfContent", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    c.execute_batch("DROP TRIGGER stop_second;").unwrap();
    m.apply_collection(&target, &p.token).unwrap();
    let undo = m.collections().unwrap().undo.unwrap();
    let p = m.preview_collection(&undo).unwrap();
    c.execute(
        "UPDATE ShelfContent SET _IsDeleted='true' WHERE ContentId=?",
        [&a],
    )
    .unwrap();
    assert!(m.apply_collection(&undo, &p.token).is_err());
    assert!(m.collections().unwrap().undo.is_none());
    let mut dup = draft("Dup", vec![b.clone(), b.clone()]);
    assert!(m.preview_collection(&dup).is_err());
    dup.add = vec!["uninstalled".into()];
    assert!(m.preview_collection(&dup).is_err());
    c.execute_batch("INSERT INTO Shelf(Id,Name,Type,_IsDeleted,_IsVisible) VALUES('System','System','System','false','true'),('Old','Old','UserTag','true','true')").unwrap();
    for name in ["System", "Old", "creator", "Wishlist", "shortlist"] {
        assert!(m.preview_collection(&draft(name, vec![b.clone()])).is_err());
    }
    c.execute("UPDATE dbversion SET version=999", []).unwrap();
    assert!(m.collections().is_err());
}

#[test]
fn author_evidence_distinguishes_writers_from_converters_and_rolls_back_stale_reviews() {
    let f = Fixture::new();
    let c = f.kobo(176);
    c.execute_batch("ALTER TABLE content ADD COLUMN Attribution TEXT;")
        .unwrap();
    let a = add(&f, &c, "Books/Mira Lane/First.epub", "First");
    let path = f.root.join("Books/Mira Lane/First.epub");
    let other = add(&f, &c, "Books/Mira Lane/Second.epub", "Mira Lane's Second");
    c.execute(
        "UPDATE content SET Attribution='KCC',Series='Moon',SeriesNumber='2.5' WHERE ContentID=?",
        [&a],
    )
    .unwrap();
    c.execute(
        "UPDATE content SET Attribution='Mira Lane' WHERE ContentID=?",
        [other],
    )
    .unwrap();
    c.execute("INSERT INTO Bookmark VALUES(?,'page-7')", [&a])
        .unwrap();
    let body = "<p>First</p><span role='doc-pagebreak'/><p>Written by Mira Lane</p>";
    epub(
        &path,
        "<creator>Mira Lane</creator><contributor>Other Editor</contributor>",
        body,
    );
    let r = f.reader();
    let catalogue = r.catalog(&f.db).unwrap();
    assert_eq!(catalogue.author_issues, vec![a.clone()]);
    let first = r.preview_author(&f.db, &a, None).unwrap();
    assert_eq!(first.proposed.as_deref(), Some("Mira Lane"));
    assert!(first.evidence.iter().any(|s| s.starts_with("Folder")));
    assert!(first.evidence.iter().any(|s| s.contains("Opening page 2")));
    assert!(first.evidence.iter().any(|s| s.contains("EPUB creator")));
    epub(&path, "<creator>Another Writer</creator>", body);
    let conflict = r.preview_author(&f.db, &a, None).unwrap();
    assert!(conflict.proposed.is_none());
    assert!(
        r.apply_author(&f.db, &f.cache, &a, "Mira Lane", &first.token)
            .is_err()
    );
    let manual = r.preview_author(&f.db, &a, Some("Mira Lane")).unwrap();
    assert!(
        r.apply_author(&f.db, &f.cache, &a, "Someone Else", &manual.token)
            .is_err()
    );
    let bytes = fs::read(&path).unwrap();
    let result = r
        .apply_author(&f.db, &f.cache, &a, "Mira Lane", &manual.token)
        .unwrap();
    assert!(result.backup.unwrap().is_file());
    assert_eq!(result.updated, 1);
    assert_eq!(fs::read(path).unwrap(), bytes);
    assert!(f.reader().catalog(&f.db).unwrap().author_issues.is_empty());
    assert_eq!(
        c.query_row(
            "SELECT Title,Attribution,SeriesNumber FROM content WHERE ContentID=?",
            [&a],
            |r| Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?
            ))
        )
        .unwrap(),
        ("First".into(), "Mira Lane".into(), "2.5".into())
    );
    assert_eq!(
        bookmark(&c, &a),
        (1, 37.5, "last week".into(), "page-7".into())
    );
}

#[test]
fn printed_author_requires_a_credit_and_ignores_dialogue_and_scan_notices() {
    let f = Fixture::new();
    let c = f.kobo(176);
    c.execute_batch("ALTER TABLE content ADD COLUMN Attribution TEXT;")
        .unwrap();
    let rel = "Books/Harbor/one.epub";
    let id = add(&f, &c, rel, "Harbor · Ch. 1");
    c.execute(
        "UPDATE content SET Series='Harbor',SeriesNumber='1',Attribution='KCC' WHERE ContentID=?",
        [&id],
    )
    .unwrap();
    let r = f.reader();
    for (body, expected) in [
        (
            "<p>BY THE WAY,</p><p>by YOURSELF</p><p>by MY</p><p>by then!</p><p>by Tokugawa</p>",
            None,
        ),
        (
            "<h1>Harbor</h1><p>by AKI Eda</p><p>by buying a copy of the original work</p>",
            Some("AKI Eda"),
        ),
        ("<h1>Harbor</h1><p>by THE</p>", None),
        ("<h1>Harbor</h1><p>by Shirasaya</p>", Some("Shirasaya")),
        (
            "<h1>Harbor</h1><span role='doc-pagebreak'/><p>by Tokugawa</p>",
            None,
        ),
        ("<p>Written by NON</p>", Some("NON")),
        ("<p>Art by Jinushi</p>", Some("Jinushi")),
        ("<p>Story by Mira Lane</p><p>Art by Other Artist</p>", None),
    ] {
        epub(&f.root.join(rel), "<creator>KCC</creator>", body);
        let review = r.preview_author(&f.db, &id, None).unwrap();
        assert_eq!(review.proposed.as_deref(), expected, "{body}");
    }
}

#[test]
fn series_author_preview_holds_mixed_books_and_atomically_rechecks_the_review() {
    let f = Fixture::new();
    let c = f.kobo(176);
    c.execute_batch("ALTER TABLE content ADD COLUMN Attribution TEXT;")
        .unwrap();
    let put = |file: &str, title: &str, number: &str, body: &str| {
        let rel = format!("Books/Harbor/{file}.epub");
        let id = add(&f, &c, &rel, title);
        epub(&f.root.join(rel), "<creator>KCC</creator>", body);
        c.execute(
            "UPDATE content SET Series='Harbor',SeriesNumber=?,Attribution='KCC' WHERE ContentID=?",
            params![number, id],
        )
        .unwrap();
        c.execute("INSERT INTO Bookmark VALUES(?,'my-page')", [&id])
            .unwrap();
        id
    };
    let a = put(
        "one",
        "Harbor · Vol. 1 · Ch. 1",
        "1",
        "<h1>Harbor</h1><p>by Mira Lane</p>",
    );
    let b = put(
        "two",
        "Harbor · Vol. 1 · Ch. 2",
        "2",
        "<h1>Harbor</h1><p>by buying a copy</p>",
    );
    let unconfirmed = put(
        "three",
        "Harbor · Vol. 1 · Ch. 3",
        "3",
        "<h1>Different Work</h1>",
    );
    let oneshot = put(
        "standalone",
        "Harbor · Vol. 1 · Ch. 4",
        "4",
        "<h1>Harbor (one-shot)</h1><p>by Other Artist</p>",
    );
    let collaborator = put(
        "five",
        "Harbor · Vol. 1 · Ch. 5",
        "5",
        "<h1>Harbor</h1><p>Written by Mira Lane</p><p>Art by Other Artist</p>",
    );
    let volume = put("six", "Harbor · Vol. 2", "2", "<h1>Harbor</h1>");
    let next_volume = put("seven", "Harbor · Vol. 2 · Ch. 7", "7", "<h1>Harbor</h1>");
    let own_credit = put(
        "eight",
        "Harbor · Vol. 2 · Ch. 8",
        "8",
        "<h1>Harbor</h1><p>Written by Mira Lane</p>",
    );
    let r = f.reader();
    let name = "Mira Lane";
    let first = r.preview_author(&f.db, &a, None).unwrap();
    assert_eq!(first.proposed.as_deref(), Some(name));
    let preview = || {
        r.preview_series_authors(&f.db, &a, name, &first.token)
            .unwrap()
    };
    let plan = preview();
    assert_eq!(
        plan.edits.iter().map(|e| &e.id).collect::<Vec<_>>(),
        vec![&a, &b, &own_credit]
    );
    assert_eq!(plan.held.len(), 5);
    let credit = |id: &str| {
        c.query_row(
            "SELECT Attribution FROM content WHERE ContentID=?",
            [id],
            |r| r.get::<_, String>(0),
        )
        .unwrap()
    };
    let file = f.root.join("Books/Harbor/two.epub");
    epub(&file, "<creator>KCC</creator>", "<h1>Different Work</h1>");
    assert!(
        r.apply_series_authors(&f.db, &f.cache, &a, name, &first.token, &plan.token)
            .is_err()
    );
    assert_eq!(credit(&a), "KCC");
    epub(&file, "<creator>KCC</creator>", "<h1>Harbor</h1>");
    let plan = preview();
    let bytes = fs::read(&file).unwrap();
    c.execute(
        "UPDATE content SET ___PercentRead=71.5 WHERE ContentID=?",
        [&b],
    )
    .unwrap();
    let progress = bookmark(&c, &b);
    let mut stale = plan.edits.clone();
    stale[1].number = Some("99".into());
    assert!(manager(&f).change_authors(&stale, name).is_err());
    assert_eq!(credit(&a), "KCC");
    let result = r
        .apply_series_authors(&f.db, &f.cache, &a, name, &first.token, &plan.token)
        .unwrap();
    assert_eq!(result.updated, 3);
    let backup = Connection::open(result.backup.unwrap()).unwrap();
    assert_eq!(
        backup
            .query_row(
                "SELECT COUNT(*) FROM content WHERE Attribution='KCC'",
                [],
                |r| r.get::<_, usize>(0)
            )
            .unwrap(),
        8
    );
    assert_eq!(bookmark(&c, &b), progress);
    assert_eq!(fs::read(file).unwrap(), bytes);
    for id in [&a, &b, &own_credit] {
        assert_eq!(credit(id), name);
    }
    for id in [&unconfirmed, &oneshot, &collaborator, &volume, &next_volume] {
        assert_eq!(credit(id), "KCC");
    }
    assert_eq!(f.reader().catalog(&f.db).unwrap().author_issues.len(), 5);
    assert!(
        r.apply_series_authors(&f.db, &f.cache, &a, name, &first.token, &plan.token)
            .is_err()
    );
}

#[test]
fn folder_alone_is_a_clue_and_eject_refuses_busy_or_fixed_volumes() {
    let f = Fixture::new();
    let c = f.kobo(176);
    c.execute_batch("ALTER TABLE content ADD COLUMN Attribution TEXT;")
        .unwrap();
    let a = add(&f, &c, "Books/Silver Moon/One.epub", "One");
    c.execute(
        "UPDATE content SET Attribution='Kindle Comic Converter' WHERE ContentID=?",
        [&a],
    )
    .unwrap();
    epub(
        &f.root.join("Books/Silver Moon/One.epub"),
        "<creator id='ill'>An Illustrator</creator><meta property='role' refines='#ill'>ill</meta>",
        "<h1>Silver Moon</h1>",
    );
    let r = f.reader();
    let p = r.preview_author(&f.db, &a, None).unwrap();
    assert!(p.proposed.is_none());
    assert!(p.evidence.iter().any(|s| s.contains("Folder")));
    assert!(r.preview_author(&f.db, &a, Some("KCC")).is_err());
    let m = manager(&f);
    assert!(m.check_idle_for_eject().is_ok());
    let Reader::Kobo(device) = r.clone() else {
        unreachable!()
    };
    assert!(Manager::open(device, &f.db, &f.cache).is_err());
    let ledger = Connection::open(&f.db).unwrap();
    ledger
        .execute(
            "INSERT INTO kobo_recovery(device,volume_id,digest,bytes) VALUES(?,'v','hash',1)",
            params![r.id()],
        )
        .unwrap();
    assert!(m.check_idle_for_eject().is_err());
    assert!(!r.info().can_eject);
    assert!(r.eject(&f.db, &f.cache).is_err());
    assert!(f.root.exists());
}
