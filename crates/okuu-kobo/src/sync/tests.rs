use super::*;
use crate::database::content_id;
use crate::discover_at;
use image::{Rgb, RgbImage};
use okuu_metadata::library::register_source;
use tempfile::{TempDir, tempdir};

struct Fixture {
    temp: TempDir,
    mount: PathBuf,
    db: PathBuf,
    cache: PathBuf,
}

fn reader(mount: &Path, serial: &str) {
    fs::create_dir_all(mount.join(".kobo")).unwrap();
    fs::write(
        mount.join(".kobo/version"),
        format!("{serial},kernel,4.40.1,x,x,00000000-0000-0000-0000-000000000391"),
    )
    .unwrap();
}

impl Fixture {
    fn new() -> Self {
        let temp = tempdir().unwrap();
        let mount = temp.path().join("reader");
        reader(&mount, "N365-SYNTHETIC-A");
        let db = temp.path().join("library.sqlite");
        let cache = temp.path().join("cache");
        let f = Self {
            temp,
            mount,
            db,
            cache,
        };
        f.index().execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE dbversion(version INTEGER);
            INSERT INTO dbversion VALUES(222); CREATE TABLE content(ContentID TEXT,BookID TEXT,ContentType INTEGER,
            Title TEXT,Series TEXT,SeriesNumber TEXT,SeriesID TEXT,SeriesNumberFloat REAL,
            ReadStatus INTEGER,___PercentRead REAL,DateLastRead TEXT);
            CREATE TABLE Bookmark(VolumeID TEXT,Annotation TEXT);
            INSERT INTO content VALUES('file:///mnt/onboard/Calibre/Other.epub',NULL,6,'Foreign',NULL,NULL,NULL,NULL,2,100,'yesterday');").unwrap();
        fs::create_dir(f.mount.join("Calibre")).unwrap();
        fs::write(f.mount.join("Calibre/Other.epub"), b"foreign bytes").unwrap();
        f
    }
    fn manager(&self) -> Manager {
        Manager::open(Device::at(&self.mount).unwrap(), &self.db, &self.cache).unwrap()
    }
    fn index(&self) -> Connection {
        Connection::open(self.mount.join(".kobo/KoboReader.sqlite")).unwrap()
    }
    fn volume(&self, series: &str, number: u32, noisy: bool) -> String {
        let folder = self.temp.path().join(format!(
            "Synthetic-{number}-{}_v{number:02}_c{number:03}",
            &key(series)[..8]
        ));
        fs::create_dir(&folder).unwrap();
        let mut n = 5u32;
        let (w, h) = if noisy { (600, 800) } else { (48, 72) };
        let page = RgbImage::from_fn(w, h, |x, y| {
            n = n.wrapping_mul(1664525).wrapping_add(1013904223);
            let tone = if noisy {
                (n >> 24) as u8
            } else {
                ((x + y) % 205 + 45) as u8
            };
            Rgb([tone, tone, tone])
        });
        page.save(folder.join("1.bmp")).unwrap();
        let db = LibraryDb::open(&self.db).unwrap();
        let item = register_source(&db, &folder).unwrap();
        db.rename_series(&item.series_id, series).unwrap();
        let (_, v) = LibraryPlan::reconciled(&db, &item.series_id).unwrap();
        v[0].id.clone()
    }
    fn imported(&self, path: &str, status: i64, percent: f64) {
        let c = self.index();
        c.execute("INSERT INTO content VALUES(?1,NULL,6,'Old title','Old series','0','Old series',0,?2,?3,'last-read')",
            params![content_id(path),status,percent]).unwrap();
    }
}

fn select(id: &str) -> Selection {
    Selection {
        volumes: vec![id.into()],
        ..Default::default()
    }
}
fn send(m: &Manager, id: &str) -> Change {
    let s = select(id);
    let p = m.preview(&s).unwrap();
    m.apply(&s, &p.token, false).unwrap();
    p.incoming[0].clone()
}

#[test]
fn last_reader_inventory_requires_matching_device_bytes_and_survives_disconnect() {
    let f = Fixture::new();
    let id = f.volume("River", 1, false);
    let m = f.manager();
    let s = select(&id);
    m.preview(&s).unwrap();
    m.status(false).unwrap();
    let db = Connection::open(&f.db).unwrap();
    let observed = || {
        db.query_row(
            "SELECT count(*) FROM last_reader_outputs JOIN reader_output_sources USING(digest)",
            [],
            |r| r.get::<_, usize>(0),
        )
        .unwrap()
    };
    assert_eq!(observed(), 0);
    let copy = send(&m, &id);
    m.status(false).unwrap();
    assert_eq!(observed(), 1);
    drop(m);
    assert_eq!(observed(), 1);
    db.execute("DELETE FROM reader_output_sources", []).unwrap();
    let m = f.manager();
    m.status(false).unwrap();
    assert_eq!(
        observed(),
        1,
        "An older receipt can be recovered from the identical export"
    );
    fs::write(f.mount.join(copy.path), b"external replacement").unwrap();
    m.status(false).unwrap();
    assert_eq!(observed(), 0);
}

#[test]
fn browsing_only_reports_verified_files_and_writes_always_recheck_bytes() {
    let f = Fixture::new();
    let id = f.volume("Lake", 1, false);
    let m = f.manager();
    let sent = send(&m, &id);
    let path = f.mount.join(sent.path);
    let time = std::time::SystemTime::now() - Duration::from_secs(60);
    let set_time = |t| {
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(t)
            .unwrap()
    };
    set_time(time);
    let observed = || {
        m.ledger
            .query_row("SELECT count(*) FROM last_reader_outputs", [], |r| {
                r.get::<_, usize>(0)
            })
            .unwrap()
    };
    let first = m.browse_status(false).unwrap();
    assert_eq!(first.library[0].id, id);
    assert_eq!(first.pending_verification, [id.as_str()]);
    assert_eq!(first.books[0].state, "Checking file…");
    assert_eq!(observed(), 0);
    m.verify_status_book(&id).unwrap();
    assert!(
        m.browse_status(false)
            .unwrap()
            .pending_verification
            .is_empty()
    );
    assert_eq!(observed(), 1);
    drop(m);

    let m = f.manager();
    assert!(
        m.browse_status(false)
            .unwrap()
            .pending_verification
            .is_empty()
    );
    let mut changed = fs::read(&path).unwrap();
    changed[0] ^= 1;
    fs::write(&path, &changed).unwrap();
    // Even preserving the file size and timestamp cannot authorize a replacement or cleanup.
    set_time(time);
    assert!(m.preview(&select(&id)).is_err());
    assert_eq!(
        m.status(false).unwrap().books[0].state,
        "File changed outside OkuuManga"
    );
    f.imported(&m.by_id(&id).unwrap().path, 2, 100.);
    let remove = Selection {
        remove_finished: true,
        ..Default::default()
    };
    assert!(m.preview(&remove).unwrap().removals.is_empty());
    assert_eq!(fs::read(&path).unwrap(), changed);
    set_time(time + Duration::from_secs(10));
    assert_eq!(
        m.browse_status(false).unwrap().pending_verification,
        [id.as_str()]
    );
    let count: i64 = m
        .ledger
        .query_row("SELECT count(*) FROM last_reader_outputs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
    assert_eq!(
        m.status(false).unwrap().books[0].state,
        "File changed outside OkuuManga"
    );
    fs::remove_file(&path).unwrap();
    assert_eq!(m.browse_status(false).unwrap().books[0].state, "Missing");
}

#[test]
fn discovery_uses_physical_identity_and_rejects_mount_reuse() {
    let f = Fixture::new();
    let other = f.temp.path().join("other");
    reader(&other, "N365-SYNTHETIC-B");
    let found = discover_at([
        f.mount.clone(),
        other.clone(),
        f.temp.path().join("empty"),
        f.mount.clone(),
    ]);
    assert_eq!(found.len(), 2);
    assert_ne!(found[0].info.id, found[1].info.id);
    assert_eq!(found[0].info.profile_id, found[1].info.profile_id);
    assert!(
        !serde_json::to_string(&found[0].info)
            .unwrap()
            .contains("SYNTHETIC")
    );
    assert!(Manager::open(found[0].clone(), &f.mount.join("local.sqlite"), &f.cache).is_err());
    let m = f.manager();
    assert!(Manager::open(found[0].clone(), &f.db, &f.cache).is_err());
    reader(&f.mount, "N365-SYNTHETIC-B");
    assert!(m.preview(&Selection::default()).is_err());
    assert!(!f.mount.join("OkuuManga").exists());
}

#[test]
fn fat_names_keep_distinct_paths_and_repair_index_without_changing_progress() {
    let f = Fixture::new();
    let a = f.volume("Re:Zero ? * \"... ", 1, false);
    let b = f.volume("Re?Zero...", 2, false);
    let c = f.volume("CON. ", 3, false);
    let m = f.manager();
    let s = Selection {
        volumes: vec![a.clone(), b, c],
        extension: KepubExtension::FxlKepubEpub,
        ..Default::default()
    };
    let p = m.preview(&s).unwrap();
    let paths: BTreeSet<_> = p.incoming.iter().map(|v| &v.path).collect();
    assert_eq!(paths.len(), 3);
    for path in paths {
        assert!(path.is_ascii() && path.ends_with(".fxl.kepub.epub"));
        assert!(!path.contains([':', '?', '*', '"', '\\', '<', '>', '|']));
        assert!(path.split('/').all(|p| !p.ends_with([' ', '.'])));
    }
    m.apply(&s, &p.token, false).unwrap();
    assert!(
        m.status(false)
            .unwrap()
            .books
            .iter()
            .all(|b| b.state == "Copied — eject to import")
    );
    assert_eq!(m.repair(false).unwrap().updated, 0);
    let book = p.incoming.iter().find(|v| v.volume_id == a).unwrap();
    let old = fingerprint(&f.mount.join(&book.path)).unwrap();
    f.imported(&book.path, 1, 37.5);
    let conn = f.index();
    conn.execute_batch("PRAGMA wal_autocheckpoint=0").unwrap();
    let id = content_id(&book.path);
    conn.execute("INSERT INTO Bookmark VALUES(?,'page 7')", [&id])
        .unwrap();
    conn.execute(
        "INSERT INTO content(ContentID,BookID,ContentType,Title) VALUES(?1,?1,9,'Chapter title')",
        [&id],
    )
    .unwrap();
    conn.execute(
        "UPDATE content SET ___PercentRead=42.5 WHERE ContentID=? AND BookID IS NULL",
        [&id],
    )
    .unwrap();
    assert!(
        fs::metadata(f.mount.join(".kobo/KoboReader.sqlite-wal"))
            .unwrap()
            .len()
            > 32
    );
    let series = m
        .library
        .list_series()
        .unwrap()
        .into_iter()
        .find(|s| s.title.starts_with("Re:"))
        .unwrap();
    m.library
        .rename_series(&series.id, "Corrected series")
        .unwrap();
    let v = m.library.list_packed_volumes(&series.id).unwrap().remove(0);
    m.library
        .set_volume_title(
            &series.id,
            &v.volume_key,
            v.series_index,
            "Corrected volume",
            true,
        )
        .unwrap();
    drop(m);
    let m = f.manager();
    assert_eq!(send(&m, &a).path, book.path);
    assert_ne!(fingerprint(&f.mount.join(&book.path)).unwrap(), old);
    let mut epub = zip::ZipArchive::new(File::open(f.mount.join(&book.path)).unwrap()).unwrap();
    let opf = epub
        .file_names()
        .map(|name| name.unwrap())
        .find(|s| s.ends_with(".opf"))
        .unwrap()
        .into_owned();
    let mut xml = String::new();
    epub.by_name(&opf)
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("Corrected series") && xml.contains("Corrected volume"));
    let result = m.repair(false).unwrap();
    assert_eq!(result.updated, 1);
    let backup = Connection::open(result.backup.unwrap()).unwrap();
    let row = |db: &Connection| {
        db.query_row("SELECT Title,Series,SeriesNumber,ReadStatus,___PercentRead,DateLastRead FROM content WHERE ContentID=? AND BookID IS NULL",[&id],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?,r.get::<_,f64>(4)?,r.get::<_,String>(5)?))).unwrap()
    };
    assert_eq!(
        row(&backup),
        (
            "Old title".into(),
            "Old series".into(),
            "0".into(),
            1,
            42.5,
            "last-read".into()
        )
    );
    assert_eq!(
        row(&conn),
        (
            "Corrected volume".into(),
            "Corrected series".into(),
            "1".into(),
            1,
            42.5,
            "last-read".into()
        )
    );
    for db in [&backup, &conn] {
        assert_eq!(
            db.query_row(
                "SELECT Annotation FROM Bookmark WHERE VolumeID=?",
                [&id],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "page 7"
        );
        assert_eq!(
            db.query_row("SELECT Title FROM content WHERE BookID=?", [&id], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
            "Chapter title"
        );
        assert_eq!(
            db.query_row(
                "SELECT Title FROM content WHERE ContentID LIKE '%Calibre%'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "Foreign"
        );
    }
    let status = m.status(false).unwrap();
    assert!(
        status
            .books
            .iter()
            .any(|v| v.state == "Reading" && v.percent == Some(42.5))
    );
    assert!(m.repair(false).unwrap().backup.is_none());
}

#[test]
fn unknown_missing_and_incompatible_schemas_allow_files_but_gate_database_and_cleanup() {
    let f = Fixture::new();
    let id = f.volume("Schema book", 1, false);
    let m = f.manager();
    f.index()
        .execute("UPDATE dbversion SET version=999", [])
        .unwrap();
    let p = send(&m, &id);
    f.imported(&p.path, 2, 100.0);
    let status = m.status(false).unwrap();
    assert!(status.database.newer && !status.database.writable);
    assert!(m.repair(false).is_err());
    let clean = Selection {
        remove_finished: true,
        ..Default::default()
    };
    assert!(m.preview(&clean).is_err());
    assert_eq!(m.repair(true).unwrap().updated, 1);
    assert_eq!(
        m.preview(&Selection {
            allow_newer_schema: true,
            ..clean.clone()
        })
        .unwrap()
        .removals
        .len(),
        1
    );
    f.index()
        .execute(
            "ALTER TABLE content RENAME COLUMN Series TO Unrecognized",
            [],
        )
        .unwrap();
    assert!(!m.status(true).unwrap().database.writable);
    assert!(m.repair(true).is_err());
    let db = f.mount.join(".kobo/KoboReader.sqlite");
    fs::rename(&db, f.mount.join(".kobo/old.sqlite")).unwrap();
    let next = f.volume("Without database", 2, false);
    send(&m, &next);
    assert!(!db.exists());
    assert!(m.preview(&clean).is_err());
    fs::write(&db, b"invalid simulated database").unwrap();
    assert!(!m.status(false).unwrap().database.writable);
    assert_eq!(fs::read(&db).unwrap(), b"invalid simulated database");
}

#[test]
fn backup_failure_and_uncommitted_wal_never_change_the_reader() {
    let f = Fixture::new();
    let id = f.volume("Backup test", 1, false);
    let m = f.manager();
    let sent = send(&m, &id);
    f.imported(&sent.path, 1, 23.0);
    let backups = m.state.join("backups");
    fs::write(&backups, b"blocked directory").unwrap();
    assert!(m.repair(false).is_err());
    let mut writer = f.index();
    let read = |db: &Connection| {
        db.query_row(
            "SELECT Title,___PercentRead FROM content WHERE ContentID=?",
            [content_id(&sent.path)],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)),
        )
        .unwrap()
    };
    assert_eq!(read(&writer), ("Old title".into(), 23.0));
    fs::remove_file(&backups).unwrap();
    let tx = writer.transaction().unwrap();
    tx.execute(
        "UPDATE content SET ___PercentRead=91 WHERE ContentID=?",
        [content_id(&sent.path)],
    )
    .unwrap();
    assert!(m.repair(false).is_err());
    let backup = fs::read_dir(&backups)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        read(&Connection::open(&backup).unwrap()),
        ("Old title".into(), 23.0)
    );
    tx.rollback().unwrap();
    assert_eq!(read(&writer), ("Old title".into(), 23.0));
    assert_eq!(m.repair(false).unwrap().updated, 1);
}

#[test]
fn interrupted_stage_resumes_after_reopen_before_any_finished_or_foreign_file_is_removed() {
    let f = Fixture::new();
    let old = f.volume("Finished", 1, false);
    let next = f.volume("Next", 2, true);
    let m = f.manager();
    let done = send(&m, &old);
    f.imported(&done.path, 2, 100.0);
    let s = Selection {
        remove_finished: true,
        ..select(&next)
    };
    let p = m.preview(&s).unwrap();
    assert_eq!(p.removals.len(), 1);
    assert_eq!(
        p.net_free_bytes,
        p.reclaim_bytes as i64 - p.staging_bytes as i64
    );
    assert!(p.staging_bytes > 65536);
    let destination = f.mount.join(&p.incoming[0].path);
    let err = m.apply_with(&s, &p.token, false, u64::MAX, &mut |_| {
        Err(io::Error::other("interrupted"))
    });
    assert!(err.is_err());
    assert!(f.mount.join(&done.path).is_file() && !destination.exists());
    drop(m);
    let m = f.manager();
    let retry = m.preview(&s).unwrap();
    // The interrupted copy has already allocated its first chunk and its series directory.
    let cluster = fs2::allocation_granularity(m.device.root()).unwrap();
    assert_eq!(
        retry.staging_bytes + 65_536_u64.div_ceil(cluster) * cluster + cluster,
        p.staging_bytes
    );
    m.apply(&s, &retry.token, false).unwrap();
    assert!(destination.is_file() && !f.mount.join(&done.path).exists());
    assert_eq!(
        fs::read(f.mount.join("Calibre/Other.epub")).unwrap(),
        b"foreign bytes"
    );
    assert_eq!(
        f.index()
            .query_row("SELECT COUNT(*) FROM content", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    let again = m.preview(&s).unwrap();
    assert!(again.incoming.is_empty() && again.removals.is_empty());
}

#[test]
fn low_space_requires_exact_preview_and_separate_consent_and_recovers_after_unplug() {
    let f = Fixture::new();
    let old = f.volume("Finished recovery", 1, true);
    let next = f.volume("New recovery", 2, false);
    let m = f.manager();
    let done = send(&m, &old);
    f.imported(&done.path, 2, 100.0);
    let s = Selection {
        remove_finished: true,
        ..select(&next)
    };
    let incoming = m.preview(&s).unwrap().staging_bytes;
    let low = incoming - 123;
    let p = m.build(&s, low).unwrap().preview;
    assert_eq!((p.shortfall_bytes, p.remaining_shortfall_bytes), (123, 0));
    assert!(
        m.apply_with(&s, &p.token, false, low, &mut |_| Ok(()))
            .is_err()
    );
    assert!(f.mount.join(&done.path).is_file());
    assert!(m.recoveries().unwrap().is_empty());
    assert!(
        m.apply_with(&s, "different token", true, low, &mut |_| Ok(()))
            .is_err()
    );
    let version = f.mount.join(".kobo/version");
    let offline = version.with_extension("offline");
    let mut interrupt = |_| {
        fs::rename(&version, &offline)?;
        Err(io::Error::other("disconnect during copy"))
    };
    assert!(
        m.apply_with(&s, &p.token, true, low, &mut interrupt)
            .is_err()
    );
    assert!(!f.mount.join(&done.path).exists());
    drop(m);
    fs::rename(&offline, &version).unwrap();
    let m = f.manager();
    assert_eq!(m.status(false).unwrap().recoverable.len(), 1);
    assert_eq!(m.restore().unwrap(), 1);
    assert_eq!(
        fs::metadata(f.mount.join(&done.path)).unwrap().len(),
        done.bytes
    );
    assert!(m.status(false).unwrap().recoverable.is_empty());
    let partial = m.stage_path(&m.by_id(&next).unwrap(), false).unwrap();
    assert!(
        !partial.exists(),
        "recovery must release space occupied by the interrupted input"
    );
    // Exercise a fresh approved low-space transfer after restoring the original.
    let another = f.volume("Approved", 3, false);
    let s = Selection {
        remove_finished: true,
        ..select(&another)
    };
    let p = m.build(&s, 0).unwrap().preview;
    m.apply_with(&s, &p.token, true, 0, &mut |_| Ok(()))
        .unwrap();
    assert!(!f.mount.join(done.path).exists());
    assert!(m.recoveries().unwrap().is_empty());
}

#[test]
fn stale_finished_status_replaced_files_and_unowned_same_path_fail_closed() {
    let f = Fixture::new();
    let old = f.volume("Foreign safeguard", 1, false);
    let next = f.volume("Incoming", 2, true);
    let m = f.manager();
    let done = send(&m, &old);
    f.imported(&done.path, 2, 100.0);
    let s = Selection {
        remove_finished: true,
        ..select(&next)
    };
    let p = m.preview(&s).unwrap();
    let impossible = m.build(&s, 0).unwrap().preview;
    assert!(impossible.remaining_shortfall_bytes > 0);
    assert!(
        m.apply_with(&s, &impossible.token, true, 0, &mut |_| Ok(()))
            .is_err()
    );
    assert!(f.mount.join(&done.path).exists());
    f.index()
        .execute(
            "UPDATE content SET ReadStatus=1 WHERE ContentID=?",
            [content_id(&done.path)],
        )
        .unwrap();
    assert!(m.apply(&s, &p.token, false).is_err());
    assert!(!f.mount.join(&p.incoming[0].path).exists());
    f.index()
        .execute(
            "UPDATE content SET ReadStatus=2 WHERE ContentID=?",
            [content_id(&done.path)],
        )
        .unwrap();
    fs::write(f.mount.join(&done.path), b"externally replaced").unwrap();
    assert!(m.preview(&s).unwrap().removals.is_empty());
    assert!(m.preview(&select(&old)).is_err());
    let path = m.device.book_path(&p.incoming[0].path, true).unwrap();
    fs::write(&path, b"unowned collision").unwrap();
    assert!(m.preview(&s).is_err());
    assert_eq!(fs::read(path).unwrap(), b"unowned collision");
    assert!(m.repair(false).unwrap().backup.is_none());
}

#[test]
fn renumbering_a_complete_volume_keeps_its_content_id_and_repairs_fractional_index() {
    use okuu_metadata::library::{ItemEdits, save_edits};
    let f = Fixture::new();
    let old = f.volume("Re:Zero", 1, false);
    let m = f.manager();
    let book = send(&m, &old);
    f.imported(&book.path, 1, 51.0);
    let series = m.library.list_series().unwrap().remove(0);
    let source = m
        .library
        .list_source_items_for_series(&series.id)
        .unwrap()
        .remove(0);
    save_edits(
        &m.library,
        &ItemEdits {
            item_id: source.id,
            series: series.title,
            title: "Extra chapter".into(),
            series_index: 1.5,
            reading_direction: series.reading_direction,
            lock_assignment: true,
            authors: None,
        },
    )
    .unwrap();
    let status = m.status(false).unwrap();
    let corrected = status.library.iter().find(|v| v.number == 1.5).unwrap();
    assert_ne!(corrected.id, old);
    assert_eq!(status.books[0].volume_id, corrected.id);
    assert_eq!(send(&m, &corrected.id).path, book.path);
    assert_eq!(m.repair(false).unwrap().updated, 1);
    let row = f
        .index()
        .query_row(
            "SELECT SeriesNumber,SeriesNumberFloat,___PercentRead FROM content WHERE ContentID=?",
            [content_id(&book.path)],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, f64>(1)?,
                    r.get::<_, f64>(2)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(row, ("1.5".into(), 1.5, 51.0));
}

#[test]
fn first_transfer_commits_filename_and_unknown_hardware_requires_a_profile() {
    let f = Fixture::new();
    fs::write(
        f.mount.join(".kobo/version"),
        "XX00-SIMULATED,kernel,7.1,x,x,unknown-model",
    )
    .unwrap();
    let id = f.volume("New model", 1, false);
    let m = f.manager();
    let mut selection = select(&id);
    assert!(m.preview(&selection).is_err());
    selection.fallback_profile = Some("clara-bw".into());
    let canceled = m.preview(&selection).unwrap();
    selection.extension = KepubExtension::FxlKepubEpub;
    let committed = m.preview(&selection).unwrap();
    assert_ne!(canceled.incoming[0].path, committed.incoming[0].path);
    assert!(m.apply(&selection, &canceled.token, false).is_err());
    m.apply(&selection, &committed.token, false).unwrap();
    selection.extension = KepubExtension::KepubEpub;
    assert!(m.preview(&selection).unwrap().incoming.is_empty());
    assert!(
        m.device
            .book_path("OkuuManga/../foreign.kepub.epub", true)
            .is_err()
    );
    assert!(
        m.device
            .book_path(".kobo/archive/a.kepub.epub", true)
            .is_err()
    );
}

#[test]
fn crash_after_publish_recovers_receipt_and_keeps_second_reader_independent() {
    let f = Fixture::new();
    let id = f.volume("Crash at rename", 1, false);
    let m = f.manager();
    let s = select(&id);
    let plan = m.build(&s, u64::MAX).unwrap();
    let b = &plan.copies[0];
    m.stage(b, &mut |_| Ok(())).unwrap();
    let r = m.by_id(&id).unwrap();
    fs::rename(
        m.stage_path(&r, false).unwrap(),
        m.device.book_path(&r.path, false).unwrap(),
    )
    .unwrap();
    drop(m);
    let m = f.manager();
    assert!(m.preview(&s).unwrap().incoming.is_empty());
    assert_eq!(
        m.status(false).unwrap().books[0].state,
        "Copied — eject to import"
    );
    let other = f.temp.path().join("second");
    reader(&other, "N365-SYNTHETIC-SECOND");
    let second = Manager::open(Device::at(&other).unwrap(), &f.db, &f.cache).unwrap();
    assert!(second.status(false).unwrap().books.is_empty());
    assert_eq!(second.preview(&s).unwrap().incoming.len(), 1);
}

mod replaced_archive;
mod transfer_recovery;
