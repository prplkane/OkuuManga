use okuu_readers::{ManualEdit, Reader};
use rusqlite::{Connection, params};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::{TempDir, tempdir};

#[path = "workflows/management.rs"]
mod management;
#[path = "workflows/opening.rs"]
mod opening;

struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
    db: PathBuf,
    cache: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("reader");
        fs::create_dir(&root).unwrap();
        Self {
            root,
            db: tmp.path().join("library.sqlite"),
            cache: tmp.path().join("cache"),
            _tmp: tmp,
        }
    }
    fn kobo(&self, version: i64) -> Connection {
        let private = self.root.join(".kobo");
        fs::create_dir(&private).unwrap();
        fs::write(
            private.join("version"),
            "N365-SYNTHETIC,0,4.45,0,0,00000000-0000-0000-0000-000000000391",
        )
        .unwrap();
        let conn = Connection::open(private.join("KoboReader.sqlite")).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE dbversion(version INTEGER);
        CREATE TABLE content(ContentID TEXT, BookID TEXT, ContentType INTEGER, Title TEXT, Series TEXT, SeriesNumber TEXT,
        SeriesID TEXT, SeriesNumberFloat REAL, ReadStatus INTEGER, ___PercentRead REAL, IsDownloaded, DateLastRead TEXT);
        CREATE TABLE Bookmark(VolumeID TEXT, position TEXT);").unwrap();
        conn.execute("INSERT INTO dbversion VALUES(?)", [version])
            .unwrap();
        conn
    }
    fn reader(&self) -> Reader {
        Reader::at(&self.root).unwrap()
    }
    fn file(&self, relative: &str) -> PathBuf {
        let path = self.root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"fixture book").unwrap();
        path
    }
}
fn index(conn: &Connection, rel: &str, title: &str) -> String {
    let id = format!("file:///mnt/onboard/{rel}");
    conn.execute("INSERT INTO content(ContentID,ContentType,Title,ReadStatus,___PercentRead,IsDownloaded,DateLastRead) VALUES(?,6,?,1,37.5,'true','last week')", params![id,title]).unwrap();
    id
}
fn bookmark(conn: &Connection, id: &str) -> (i64, f64, String, String) {
    conn.query_row("SELECT ReadStatus,___PercentRead,DateLastRead,position FROM content JOIN Bookmark ON ContentID=VolumeID WHERE ContentID=?",[id],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap()
}

#[test]
fn kobo_catalog_includes_installed_books_and_only_reviewed_metadata_changes() {
    let f = Fixture::new();
    let c = f.kobo(176);
    let a = f.file("Books/Moon Garden/part 1.epub");
    f.file("Books/Moon Garden/part 2.epub");
    let id = index(
        &c,
        "Books/Moon%20Garden/part%201.epub",
        "Vol.01 Ch.001 — Arrival",
    );
    let other = index(&c, "Books/Moon Garden/part 2.epub", "Vol.01 Ch.002 — Storm");
    index(&c, "Books/Missing.epub", "Deleted");
    c.execute("INSERT INTO Bookmark VALUES(?,'chapter-2:42')", [&id])
        .unwrap();
    c.execute("INSERT INTO Bookmark VALUES(?,'chapter-3:17')", [&other])
        .unwrap();
    c.execute_batch("INSERT INTO content(ContentID,BookID,ContentType,Title,IsDownloaded) VALUES
      ('chapter','parent',9,'Chapter record','true'),('cloud',NULL,6,'Undownloaded','false'),('store',NULL,6,'Store Book',1);").unwrap();
    let r = f.reader();
    let catalog = r.catalog(&f.db).unwrap();
    assert!(catalog.progress_available);
    assert_eq!(catalog.books.len(), 3);
    assert!(
        !catalog
            .books
            .iter()
            .find(|b| b.id == "store")
            .unwrap()
            .editable
    );
    let book = catalog.books.iter().find(|b| b.id == id).unwrap();
    assert_eq!((book.state, book.percent), (Some("Reading"), Some(37.5)));
    let group = &catalog.suggestions[0];
    assert_eq!(group.series.as_deref(), Some("Moon Garden"));
    assert_eq!(
        group.edits[0].title,
        "Moon Garden · Vol. 1 · Ch. 1 — Arrival"
    );
    let position = bookmark(&c, &id);
    let second = bookmark(&c, &other);
    let before = fs::read(&a).unwrap();
    let applied = r.apply(&f.db, &f.cache, &group.token, None).unwrap();
    assert_eq!(applied.updated, 2);
    let backup = Connection::open(applied.backup.unwrap()).unwrap();
    assert_eq!(
        backup
            .query_row("SELECT Title FROM content WHERE ContentID=?", [&id], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
        "Vol.01 Ch.001 — Arrival"
    );
    assert_eq!(bookmark(&c, &id), position);
    assert_eq!(bookmark(&c, &other), second);
    assert_eq!(fs::read(a).unwrap(), before);
    assert!(f.reader().catalog(&f.db).unwrap().suggestions.is_empty());
    assert!(r.apply(&f.db, &f.cache, &group.token, None).is_err());
    assert_eq!(
        c.query_row(
            "SELECT COUNT(*) FROM content WHERE Series='Moon Garden'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
}

#[test]
fn kobo_preview_groups_unknown_volumes_with_the_series_in_chapter_order() {
    let f = Fixture::new();
    let db = f.kobo(176);
    for (chapter, label) in [
        (327, "Vol.TBD"),
        (323, "Vol.TBD"),
        (322, "Vol.32"),
        (325, "vol. tbd"),
        (324, "Glass Harbor — Volume TBD"),
        (326, "Vol.TBD"),
    ] {
        let path = format!("Books/Glass Harbor/{chapter}.epub");
        f.file(&path);
        let id = index(&db, &path, &format!("{label} Ch.{chapter} - Crossing"));
        if chapter == 326 {
            db.execute(
                "UPDATE content SET Series='Vol.TBD' WHERE ContentID=?",
                [&id],
            )
            .unwrap();
        }
    }
    let preview = f.reader().catalog(&f.db).unwrap();
    assert_eq!(preview.suggestions.len(), 1);
    let group = &preview.suggestions[0];
    assert_eq!(group.series.as_deref(), Some("Glass Harbor"));
    assert_eq!(group.edits.len(), 6);
    for (edit, chapter) in group.edits.iter().zip(322..=327) {
        assert_eq!(edit.number.as_ref().unwrap(), &chapter.to_string());
        let volume = if chapter == 322 { " · Vol. 32" } else { "" };
        assert_eq!(
            edit.title,
            format!("Glass Harbor{volume} · Ch. {chapter} — Crossing")
        );
    }
}

#[test]
fn unknown_volume_requires_series_evidence_and_preserves_literal_title_text() {
    let f = Fixture::new();
    let db = f.kobo(176);
    for n in 1..=2 {
        for (path, title, series) in [
            (
                format!("Books/known{n}.epub"),
                format!("Vol.TBD Ch.{n}"),
                Some("Other Shore"),
            ),
            (
                format!("Books/unknown{n}.epub"),
                format!("Vol.TBD Ch.{n}"),
                None,
            ),
            (
                format!("Vol.TBD/unknown{n}.epub"),
                format!("Vol.TBD Ch.{n}"),
                None,
            ),
            (
                format!("Books/literal{n}.epub"),
                format!("The Vol.TBD Club Ch.{n} - Vol.TBD"),
                None,
            ),
        ] {
            f.file(&path);
            let id = index(&db, &path, &title);
            if let Some(series) = series {
                db.execute(
                    "UPDATE content SET Series=? WHERE ContentID=?",
                    params![series, id],
                )
                .unwrap();
            }
        }
    }
    let groups = f.reader().catalog(&f.db).unwrap().suggestions;
    let names: Vec<_> = groups
        .iter()
        .map(|g| g.series.as_deref().unwrap())
        .collect();
    assert_eq!(names, ["Other Shore", "The Vol.TBD Club"]);
    assert!(groups.iter().all(|g| g.edits.len() == 2));
    assert_eq!(
        groups[1].edits[0].title,
        "The Vol.TBD Club · Ch. 1 — Vol.TBD"
    );
}

#[test]
fn manual_rename_preserves_custom_series_identity_and_rejects_stale_preview() {
    let f = Fixture::new();
    let c = f.kobo(176);
    f.file("item.epub");
    let id = index(&c, "item.epub", "Original");
    c.execute("UPDATE content SET Series='Existing',SeriesNumber='02',SeriesID='custom-id',SeriesNumberFloat=2.0",[]).unwrap();
    let r = f.reader();
    let draft = ManualEdit {
        id: id.clone(),
        title: "User title".into(),
        series: Some("Existing".into()),
        number: Some("02".into()),
    };
    let p = r.preview_edit(&f.db, &draft).unwrap();
    c.execute("UPDATE content SET Title='Elsewhere'", [])
        .unwrap();
    assert!(r.apply(&f.db, &f.cache, &p.token, Some(&draft)).is_err());
    let p = r.preview_edit(&f.db, &draft).unwrap();
    r.apply(&f.db, &f.cache, &p.token, Some(&draft)).unwrap();
    assert_eq!(
        c.query_row(
            "SELECT Title,SeriesID,SeriesNumber FROM content WHERE ContentID=?",
            [&id],
            |r| Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?
            ))
        )
        .unwrap(),
        ("User title".into(), "custom-id".into(), "02".into())
    );
}

#[test]
fn rolls_back_all_members_when_one_kobo_edit_fails() {
    let f = Fixture::new();
    let c = f.kobo(176);
    for (i, t) in [(1, "001 - Garden Vol. 1"), (2, "002 - Garden Vol. 2")] {
        let p = format!("s/{i}.epub");
        f.file(&p);
        index(&c, &p, t);
    }
    let r = f.reader();
    let group = r.catalog(&f.db).unwrap().suggestions.remove(0);
    c.execute_batch("CREATE TRIGGER stop_edit BEFORE UPDATE ON content WHEN NEW.SeriesNumber='2' BEGIN SELECT RAISE(ABORT,'simulation'); END;").unwrap();
    assert!(r.apply(&f.db, &f.cache, &group.token, None).is_err());
    assert_eq!(
        c.query_row(
            "SELECT COUNT(*) FROM content WHERE Series IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn newer_schema_is_readable_and_unknown_progress_is_preserved() {
    let f = Fixture::new();
    let c = f.kobo(999);
    f.file("a.epub");
    index(&c, "a.epub", "Volume 1");
    c.execute("UPDATE content SET ReadStatus=NULL,___PercentRead=NULL", [])
        .unwrap();
    let catalog = f.reader().catalog(&f.db).unwrap();
    assert_eq!(catalog.books.len(), 1);
    let b = &catalog.books[0];
    assert!(!b.editable);
    assert_eq!((b.state, b.percent), (None, None));
    drop(c);
    fs::remove_file(f.root.join(".kobo/KoboReader.sqlite")).unwrap();
    let fallback = f.reader().catalog(&f.db).unwrap();
    assert!(!fallback.progress_available);
    assert!(fallback.notice.is_some());
    assert!(!fallback.books[0].editable);
}

#[test]
fn folder_edits_persist_for_the_selected_reader_and_copy_never_overwrites() {
    let f = Fixture::new();
    let a = f.file("Story/001 - Story Vol. 01.pdf");
    f.file("Story/002 - Story Vol. 02.pdf");
    f.file(".private/invisible.epub");
    f.file("System Volume Information/hidden.pdf");
    let r = f.reader();
    let raw = fs::read(&a).unwrap();
    let catalog = r.catalog(&f.db).unwrap();
    assert_eq!(catalog.books.len(), 2);
    assert!(!catalog.progress_available);
    assert!(
        catalog
            .books
            .iter()
            .all(|b| b.percent.is_none() && b.state.is_none())
    );
    let group = &catalog.suggestions[0];
    let result = r.apply(&f.db, &f.cache, &group.token, None).unwrap();
    assert!(result.backup.is_none());
    assert_eq!(result.updated, 2);
    let reopened = f.reader().catalog(&f.db).unwrap();
    assert!(reopened.suggestions.is_empty());
    assert_eq!(reopened.books[0].series.as_deref(), Some("Story"));
    assert_eq!(reopened.books[0].title, "Story · Vol. 1");
    assert_eq!(fs::read(a).unwrap(), raw);
    let another = Fixture::new();
    another.file("Story/001 - Story Vol. 01.pdf");
    assert!(
        another.reader().catalog(&f.db).unwrap().books[0]
            .series
            .is_none()
    );
    let src = f._tmp.path().join("Book.epub");
    fs::write(&src, b"edition one").unwrap();
    assert!(r.copy_file(&src).unwrap());
    assert!(!r.copy_file(&src).unwrap());
    fs::write(&src, b"edition two").unwrap();
    assert!(r.copy_file(&src).is_err());
    assert_eq!(fs::read(f.root.join("Book.epub")).unwrap(), b"edition one");
    assert_eq!(r.catalog(&f.db).unwrap().books.len(), 3);
    assert!(r.copy_file(Path::new("unknown.exe")).is_err());
}

#[test]
fn ambiguous_numbers_editions_and_generic_folder_names_do_not_merge() {
    let f = Fixture::new();
    for p in [
        "Books/Vol.01.epub",
        "Books/Vol.02.epub",
        "A/Garden Ch.1 — first.cbz",
        "A/Garden Ch.1 — alt.cbz",
        "Other/999 - Series Vol.1.pdf",
        "Other/998 - Series Vol.2.pdf",
        "Films/Space 2001.epub",
        "Films/Space 2010.epub",
        "B/Garden Deluxe Vol.1.epub",
        "B/Garden Color Vol.2.epub",
    ] {
        f.file(p);
    }
    assert!(f.reader().catalog(&f.db).unwrap().suggestions.is_empty());
}

#[test]
fn mixed_case_series_stays_grouped_and_a_custom_order_survives_refresh() {
    let f = Fixture::new();
    f.file("moon Vol.1.epub");
    f.file("Moon Vol.2.epub");
    let r = f.reader();
    let p = r.catalog(&f.db).unwrap().suggestions.remove(0);
    r.apply(&f.db, &f.cache, &p.token, None).unwrap();
    let current = f.reader().catalog(&f.db).unwrap();
    assert!(current.suggestions.is_empty());
    let b = &current.books[0];
    let draft = ManualEdit {
        id: b.id.clone(),
        title: b.title.clone(),
        series: b.series.clone(),
        number: Some("17".into()),
    };
    let edit = r.preview_edit(&f.db, &draft).unwrap();
    r.apply(&f.db, &f.cache, &edit.token, Some(&draft)).unwrap();
    assert!(f.reader().catalog(&f.db).unwrap().suggestions.is_empty());
}
