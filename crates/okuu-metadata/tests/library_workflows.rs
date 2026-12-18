use std::fs;
use std::path::{Path, PathBuf};

use image::{Rgb, RgbImage};
use okuu_core::{ConversionOptions, LibraryDb, ReadingDirection, compute_source_fingerprint};
use okuu_metadata::library::{
    ConfirmedMatch, ItemEdits, LibraryPlan, confirm_match, register_source,
    register_source_with_metadata, save_edits,
};

fn chapter(root: &Path, name: &str, tone: u8) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("nested")).unwrap();
    paint(&dir, tone);
    dir
}

fn paint(dir: &Path, tone: u8) {
    RgbImage::from_pixel(40, 60, Rgb([tone, tone, tone]))
        .save(dir.join("nested/1.bmp"))
        .unwrap();
}

#[test]
fn reopened_exports_use_actual_chapters_and_only_their_credited_creators() {
    use std::io::Read;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let db_path = root.join("library.sqlite");
    let db = LibraryDb::open(&db_path).unwrap();
    let first = chapter(root, "River_c001", 40);
    fs::write(first.join("ComicInfo.xml"), "<ComicInfo><Series>River</Series><Number>1</Number><Title>River - Crossing</Title><Writer><![CDATA[A]]> &amp; B</Writer><Penciller>Painter</Penciller></ComicInfo>").unwrap();
    let source = register_source(&db, &first).unwrap();
    let convert = |db: &LibraryDb| {
        let (plan, volumes) = LibraryPlan::reconciled(db, &source.series_id).unwrap();
        let (report, hit) = plan
            .pack(
                db,
                &volumes[0],
                &root.join("cache"),
                &ConversionOptions::default(),
            )
            .unwrap();
        let mut zip = zip::ZipArchive::new(fs::File::open(&report.output_path).unwrap()).unwrap();
        let mut opf = String::new();
        zip.by_name("OEBPS/content.opf")
            .unwrap()
            .read_to_string(&mut opf)
            .unwrap();
        (opf, report, hit)
    };
    // A pre-upgrade library can have an old packed title and no source credit records.
    rusqlite::Connection::open(&db_path)
        .unwrap()
        .execute_batch("DROP TABLE source_metadata")
        .unwrap();
    db.set_volume_title(
        &source.series_id,
        "batch:1",
        1.0,
        "River - Ch. 001–010",
        false,
    )
    .unwrap();
    drop(db);
    let db = LibraryDb::open(&db_path).unwrap();
    let (opf, first_export, hit) = convert(&db);
    assert!(!hit);
    assert!(opf.contains("<dc:title>River - Chapter 1 · Crossing</dc:title>"));
    assert!(opf.contains(">A &amp; B</dc:creator>") && opf.contains(">Painter</dc:creator>"));
    assert!(convert(&db).2);
    db.rename_series(&source.series_id, "Renamed River")
        .unwrap();
    assert!(
        convert(&db)
            .0
            .contains("<dc:title>Renamed River - Chapter 1 · Crossing</dc:title>")
    );
    db.rename_series(&source.series_id, "River").unwrap();

    for (name, n, author) in [
        ("River_c002", "2", "painter"),
        ("River_c004", "4", "Second Writer"),
        ("River_c004.5", "4.5", "Second Writer"),
        ("River_c012", "12", "Other Batch Writer"),
    ] {
        let path = chapter(root, name, 80);
        fs::write(path.join("ComicInfo.xml"), format!("<ComicInfo><Series>River</Series><Number>{n}</Number><Writer>{author}</Writer></ComicInfo>")).unwrap();
        register_source(&db, &path).unwrap();
    }
    let (opf, packed, hit) = convert(&db);
    assert!(!hit);
    assert_ne!(packed.output_path, first_export.output_path);
    assert_eq!(packed.chapters_count, 4);
    assert!(opf.contains("<dc:title>River - Chapters 1–2, 4, 4.5</dc:title>"));
    assert_eq!(opf.matches("<dc:creator ").count(), 3);
    assert!(!opf.contains("Other Batch Writer"));
    let edits = ItemEdits {
        item_id: source.id.clone(),
        title: "Collected River".into(),
        series: "River".into(),
        series_index: 1.0,
        reading_direction: ReadingDirection::Rtl,
        lock_assignment: true,
        authors: Some(vec!["Reviewed Name".into()]),
    };
    save_edits(&db, &edits).unwrap();
    register_source(&db, &first).unwrap();
    drop(db);
    let db = LibraryDb::open(&db_path).unwrap();
    let (opf, _, hit) = convert(&db);
    assert!(!hit);
    assert!(opf.contains("<dc:title>Collected River</dc:title>"));
    assert!(
        opf.contains(">Reviewed Name</dc:creator>") && !opf.contains(">A &amp; B</dc:creator>")
    );
    assert!(convert(&db).2);
    save_edits(
        &db,
        &ItemEdits {
            authors: Some(vec![]),
            ..edits
        },
    )
    .unwrap();
    assert!(convert(&db).0.contains(">A &amp; B</dc:creator>"));
}

#[test]
fn upgrading_identical_archives_keeps_the_locked_placement_and_catalog_byline() {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let db_path = root.join("library.sqlite");
    let db = LibraryDb::open(&db_path).unwrap();
    let first = root.join("River_c001.cbz");
    let copy = root.join("other-delivery.cbz");
    let pages = chapter(root, "pages", 80);
    let mut archive = zip::ZipWriter::new(fs::File::create(&first).unwrap());
    archive
        .start_file("1.bmp", zip::write::SimpleFileOptions::default())
        .unwrap();
    archive
        .write_all(&fs::read(pages.join("nested/1.bmp")).unwrap())
        .unwrap();
    archive.finish().unwrap();
    fs::copy(&first, &copy).unwrap();
    let source = register_source(&db, &first).unwrap();
    db.lock_source_item_assignment(&source.id, "batch:1", 1.0)
        .unwrap();

    let legacy = rusqlite::Connection::open(&db_path).unwrap();
    legacy.execute(
        "INSERT INTO source_items(id,series_id,source_path,source_fingerprint,raw_name,language,detected_chapter,assigned_volume_key,sort_order)
         SELECT 'second-receipt',series_id,?1,source_fingerprint,'other-delivery.cbz',language,detected_chapter,assigned_volume_key,sort_order
         FROM source_items WHERE id=?2",
        rusqlite::params![copy.to_str().unwrap(),source.id],
    ).unwrap();
    let alias = db.get_source_item("second-receipt").unwrap();
    db.record_source_metadata(&alias, Some("Crossing"), &["Publisher Writer".into()])
        .unwrap();
    db.set_source_authors(&alias, &["Reviewed Writer".into()])
        .unwrap();
    legacy
        .execute(
            "DELETE FROM library_migrations WHERE name='archive-identity-v1'",
            [],
        )
        .unwrap();
    drop(legacy);
    drop(db);

    let db = LibraryDb::open(&db_path).unwrap();
    let linked = db.get_source_item("second-receipt").unwrap();
    assert_eq!(linked.id, source.id);
    assert!(linked.user_locked);
    assert_eq!(linked.imported_authors.unwrap(), ["Publisher Writer"]);
    let (plan, volumes) = LibraryPlan::reconciled(&db, &source.series_id).unwrap();
    assert_eq!(plan.sources.len(), 1);
    assert_eq!(
        plan.volumes[0].display_title,
        "River - Chapter 1 · Crossing"
    );
    assert_eq!(
        plan.sources[&source.id].authors(&plan.series),
        ["Reviewed Writer"]
    );
    let (report, _) = plan
        .pack(&db, &volumes[0], &root.join("cache"), &Default::default())
        .unwrap();
    assert_eq!((report.chapters_count, report.output_pages), (1, 1));
    assert_eq!(fs::read(first).unwrap(), fs::read(copy).unwrap());
}

#[test]
fn editions_at_reused_paths_keep_their_own_credits_and_cached_pages() {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let db_path = root.join("library.sqlite");
    let db = LibraryDb::open(&db_path).unwrap();
    let make = |name: &str, tone, writer: &str| {
        let pages = chapter(root, name, tone);
        let path = root.join(format!("{name}.cbz"));
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("1.bmp", opts).unwrap();
        zip.write_all(&fs::read(pages.join("nested/1.bmp")).unwrap())
            .unwrap();
        zip.start_file("ComicInfo.xml", opts).unwrap();
        write!(zip,"<ComicInfo><Series>{name}</Series><Number>1</Number><Writer>{writer}</Writer></ComicInfo>").unwrap();
        zip.finish().unwrap();
        path
    };
    let a = make("First", 55, "First Writer");
    let b = make("Second", 155, "Second Writer");
    let first = register_source(&db, &a).unwrap();
    let second = register_source(&db, &b).unwrap();
    assert_ne!(first.id, second.id);
    let initial = fs::read(&a).unwrap();
    let cache = root
        .join("cache")
        .join("long-cache-directory-".repeat(8))
        .join("book-outputs");
    let (plan, volumes) = LibraryPlan::reconciled(&db, &first.series_id).unwrap();
    let opts = ConversionOptions::default();
    let (output, hit) = plan.pack(&db, &volumes[0], &cache, &opts).unwrap();
    assert!(!hit && output.output_pages == 1);
    assert!(output.output_path.len() >= 271);
    fs::copy(&b, &a).unwrap();
    assert_eq!(register_source(&db, &a).unwrap().id, second.id);
    drop(db);
    let db = LibraryDb::open(&db_path).unwrap();
    let (plan, volumes) = LibraryPlan::reconciled(&db, &first.series_id).unwrap();
    let old = &plan.sources[&first.id];
    assert!(old.source_missing);
    assert_eq!(old.authors(&plan.series), ["First Writer"]);
    assert_eq!(db.refresh_missing_sources().unwrap(), 1);
    let cached = |opts: &ConversionOptions| {
        plan.current_conversion(&db, &plan.volumes[0], &volumes[0].id, opts)
            .unwrap()
    };
    assert_eq!(cached(&opts).unwrap().output_path, output.output_path);
    assert!(plan.pack(&db, &volumes[0], &cache, &opts).unwrap().1);
    let other = ConversionOptions {
        profile_id: "libra-2".into(),
        ..opts.clone()
    };
    assert!(cached(&other).is_none());
    assert!(plan.pack(&db, &volumes[0], &cache, &other).is_err());
    // The same path previously referred to both editions. A third book at that path
    // must not inherit the first book's ID or its reviewed author.
    let third = make("Third", 210, "Third Writer");
    fs::copy(third, &a).unwrap();
    let incoming = register_source(&db, &a).unwrap();
    assert_ne!(incoming.id, first.id);
    assert_ne!(incoming.id, second.id);
    assert_eq!(incoming.imported_authors.unwrap(), ["Third Writer"]);
    assert!(db.get_source_item(&first.id).unwrap().source_missing);
    let alt = root.join("restored.cbz");
    fs::write(&alt, initial).unwrap();
    assert_eq!(register_source(&db, &alt).unwrap().id, first.id);
    assert_eq!(db.refresh_missing_sources().unwrap(), 0);
    let restored = LibraryPlan::load(&db, &first.series_id).unwrap();
    assert_eq!(Path::new(&restored.sources[&first.id].source_path), alt);
    assert_eq!(
        restored
            .pack(&db, &volumes[0], &cache, &other)
            .unwrap()
            .0
            .output_pages,
        1
    );
}

#[test]
fn reimporting_an_untagged_download_keeps_its_catalog_title_and_credits() {
    let temp = tempfile::tempdir().unwrap();
    let db = LibraryDb::open(&temp.path().join("library.sqlite")).unwrap();
    let path = chapter(temp.path(), "download-8d6a9", 65);
    let title = "Lantern #1 - The Return";
    let authors = vec!["Writer".into(), "Artist".into()];
    let downloaded = register_source_with_metadata(&db, &path, Some(title), &authors).unwrap();
    let imported = register_source(&db, &path).unwrap();
    assert_eq!(imported.id, downloaded.id);
    assert_eq!(imported.series_id, downloaded.series_id);
    let plan = LibraryPlan::load(&db, &imported.series_id).unwrap();
    assert_eq!(plan.series.title, "Lantern");
    assert_eq!(imported.authors(&plan.series), authors);
    assert_eq!(
        plan.volume_for_source(&imported.id).unwrap().display_title,
        title
    );
}

#[test]
fn converting_a_source_packs_its_whole_volume_and_invalidates_only_changed_pages() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let db = LibraryDb::open(&root.join("collection.sqlite")).unwrap();
    let second = chapter(root, "Lantern_v01_c002", 110);
    let first = chapter(root, "Lantern_v01_c001", 200);
    let third = chapter(root, "Lantern_v02_c003", 180);
    let s2 = register_source(&db, &second).unwrap();
    let s1 = register_source(&db, &first).unwrap();
    register_source(&db, &third).unwrap();
    let (plan, volumes) = LibraryPlan::reconciled(&db, &s1.series_id).unwrap();
    let planned = plan.volume_for_source(&s2.id).unwrap();
    assert_eq!(planned.chapters[0].id, s1.id);
    let pack = |volume: usize| {
        plan.pack(
            &db,
            &volumes[volume],
            &root.join("cache"),
            &ConversionOptions::default(),
        )
        .unwrap()
    };
    let (v1, _) = pack(0);
    assert_eq!(
        (v1.source_pages, v1.output_pages, v1.chapters_count),
        (2, 2, 2)
    );
    assert!(!pack(1).1);
    let (warm, hit) = pack(0);
    assert!(hit);
    assert_eq!(warm.chapters_count, 2);
    assert_eq!(warm.output_path, v1.output_path);
    let original_fingerprint = compute_source_fingerprint(&first).unwrap();
    let old_size = fs::metadata(first.join("nested/1.bmp")).unwrap().len();
    paint(&first, 55);
    assert_eq!(
        fs::metadata(first.join("nested/1.bmp")).unwrap().len(),
        old_size
    );
    assert_ne!(
        compute_source_fingerprint(&first).unwrap(),
        original_fingerprint
    );
    let (updated, hit) = pack(0);
    assert!(!hit);
    assert_ne!(updated.output_path, v1.output_path);
    assert!(pack(1).1);
    assert_eq!(register_source(&db, &first).unwrap().id, s1.id);
    assert!(pack(0).1);
}

#[test]
fn chapters_with_legacy_locked_sort_ties_follow_reader_order() {
    use okuu_metadata::{PackingItem, plan_series_volumes};
    let chapter = |id: &str, number| PackingItem {
        id: id.into(),
        raw_name: format!("Chapter {number}"),
        scan_group: None,
        language: "ja".into(),
        detected_chapter: Some(number),
        detected_volume: Some(1),
        assigned_volume_key: Some("vol:1".into()),
        sort_order: Some(1.0),
        user_locked: true,
    };
    let volumes = plan_series_volumes(
        "Lantern",
        10,
        None,
        &[chapter("a", 10.0), chapter("z", 2.0)],
    );
    assert_eq!(
        volumes[0]
            .chapters
            .iter()
            .map(|ch| ch.chapter_label.as_str())
            .collect::<Vec<_>>(),
        ["Chapter 2", "Chapter 10"]
    );
}

#[test]
fn reopened_matches_and_locked_fractional_assignments_stay_with_their_series() {
    let temp = tempfile::tempdir().unwrap();
    let db_path = temp.path().join("library.sqlite");
    let path = chapter(temp.path(), "Lantern_v01_c002", 180);
    let other = chapter(temp.path(), "Orchard_v01_c001", 80);
    let db = LibraryDb::open(&db_path).unwrap();
    let source = register_source(&db, &path).unwrap();
    let neighbor = register_source(&db, &other).unwrap();
    let candidate = ConfirmedMatch {
        provider: "anilist".into(),
        external_id: "42".into(),
        display_title: "Lantern Atlas".into(),
        authors: vec!["Author".into()],
        synopsis: Some("A recorded match".into()),
        suggested_direction: ReadingDirection::Ltr,
    };
    assert!(confirm_match(&db, &source.id, &neighbor.series_id, &candidate).is_err());
    assert!(!db.get_source_item(&source.id).unwrap().user_locked);
    confirm_match(&db, &source.id, &source.series_id, &candidate).unwrap();
    let edits = ItemEdits {
        item_id: source.id.clone(),
        title: "Collected extra".into(),
        series: "Lantern Atlas".into(),
        series_index: 7.5,
        reading_direction: ReadingDirection::Ltr,
        lock_assignment: true,
        authors: None,
    };
    save_edits(&db, &edits).unwrap();
    drop(db);
    let db = LibraryDb::open(&db_path).unwrap();
    let reimported = register_source(&db, &path).unwrap();
    assert_eq!(reimported.id, source.id);
    assert_eq!(reimported.assigned_volume_key, "vol:7.5");
    assert_eq!(reimported.sort_order, 2.0);
    let plan = LibraryPlan::load(&db, &reimported.series_id).unwrap();
    let volume = plan.volume_for_source(&source.id).unwrap();
    assert_eq!(volume.series_index, 7.5);
    assert_eq!(volume.display_title, "Collected extra");
    assert_eq!(plan.series.reading_direction, ReadingDirection::Ltr);
    assert!(plan.series.metadata_confirmed);
    assert_eq!(plan.series.anilist_id, Some(42));
    assert_eq!(plan.series.authors, vec!["Author"]);
    assert!(
        !db.get_series(&neighbor.series_id)
            .unwrap()
            .metadata_confirmed
    );
    assert!(!db.get_source_item(&neighbor.id).unwrap().user_locked);
    save_edits(
        &db,
        &ItemEdits {
            lock_assignment: false,
            ..edits
        },
    )
    .unwrap();
    let refreshed = register_source(&db, &path).unwrap();
    assert!(!refreshed.user_locked);
    assert_eq!(refreshed.assigned_volume_key, "vol:1");
}

#[test]
fn library_checks_trust_a_settled_size_and_time_and_conversion_still_reads_every_byte() {
    use std::time::{Duration, SystemTime};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let db_path = root.join("library.sqlite");
    let db = LibraryDb::open(&db_path).unwrap();
    let dir = chapter(root, "Harbor_c001", 40);
    let page = dir.join("nested/1.bmp");
    let stamp = |at: SystemTime| {
        fs::File::options()
            .write(true)
            .open(&page)
            .unwrap()
            .set_modified(at)
            .unwrap()
    };
    let source = register_source(&db, &dir).unwrap();
    let (plan, volumes) = LibraryPlan::reconciled(&db, &source.series_id).unwrap();
    let opts = ConversionOptions::default();
    let cache = root.join("cache");
    let current = |db: &LibraryDb| {
        plan.current_conversion(db, &plan.volumes[0], &volumes[0].id, &opts)
            .unwrap()
            .is_some()
    };
    assert!(!plan.pack(&db, &volumes[0], &cache, &opts).unwrap().1);

    // A file written moments ago is read in full, so a same-size edit at the same time is noticed.
    let fresh = SystemTime::now();
    stamp(fresh);
    assert!(current(&db));
    paint(&dir, 90);
    stamp(fresh);
    assert!(!current(&db));

    // Once the file has settled, its size and time stand in for its bytes.
    let settled = SystemTime::now() - Duration::from_secs(60);
    paint(&dir, 40);
    stamp(settled);
    assert!(current(&db));
    paint(&dir, 90);
    stamp(settled);
    assert!(current(&db));
    drop(db);
    let db = LibraryDb::open(&db_path).unwrap();
    assert!(current(&db));

    // Conversion reads the bytes, builds the changed book and corrects what the check remembers.
    let (edited, repacked) = LibraryPlan::reconciled(&db, &source.series_id).unwrap();
    assert!(!edited.pack(&db, &repacked[0], &cache, &opts).unwrap().1);
    assert!(!current(&db));

    // A different time alone sends the check back to the bytes.
    paint(&dir, 40);
    stamp(settled);
    assert!(!current(&db));
    stamp(settled - Duration::from_secs(60));
    assert!(current(&db));
}

/// A one-page CBZ without ComicInfo.
fn untagged(root: &Path, path: &Path, tone: u8) {
    use std::io::Write;
    let pages = chapter(root, &format!("pages-{tone}"), tone);
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    zip.start_file("1.bmp", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(&fs::read(pages.join("nested/1.bmp")).unwrap())
        .unwrap();
    zip.finish().unwrap();
}

#[test]
fn updating_from_an_untagged_replacement_keeps_the_download_title_and_credits() {
    use okuu_metadata::library::{ReplacedArchiveChoice, resolve_replaced_archive};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let db = LibraryDb::open(&root.join("library.sqlite")).unwrap();
    let path = root.join("download-41c2.cbz");
    untagged(root, &path, 70);
    let authors = vec!["Catalog Artist".to_owned()];
    let first =
        register_source_with_metadata(&db, &path, Some("Harbor - Ch. 3"), &authors).unwrap();
    untagged(root, &path, 160);
    let updated =
        resolve_replaced_archive(&db, &first.id, ReplacedArchiveChoice::UpdateBook).unwrap();
    assert_eq!(updated.id, first.id);
    assert_ne!(updated.source_fingerprint, first.source_fingerprint);
    assert_eq!(updated.imported_authors, first.imported_authors);
    assert_eq!(updated.chapter_title, first.chapter_title);
    assert_eq!(updated.series_id, first.series_id);
}

#[test]
fn a_separate_untagged_replacement_does_not_join_the_previous_book() {
    use okuu_metadata::library::{ReplacedArchiveChoice, resolve_replaced_archive};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let db = LibraryDb::open(&root.join("library.sqlite")).unwrap();
    let write = |path: &Path, tone: u8| untagged(root, path, tone);
    let path = root.join("Lantern_c001.cbz");
    let cache = root.join("cache");
    let opts = ConversionOptions::default();
    write(&path, 50);
    let first = register_source(&db, &path).unwrap();
    let (plan, volumes) = LibraryPlan::reconciled(&db, &first.series_id).unwrap();
    let (built, _) = plan.pack(&db, &volumes[0], &cache, &opts).unwrap();

    // The replacement has the same name and no ComicInfo, so only its pages tell it apart.
    write(&path, 200);
    assert!(plan.pack(&db, &volumes[0], &cache, &opts).is_err());
    let second =
        resolve_replaced_archive(&db, &first.id, ReplacedArchiveChoice::SeparateBook).unwrap();
    assert_eq!(second.series_id, first.series_id);
    let (plan, after) = LibraryPlan::reconciled(&db, &first.series_id).unwrap();
    assert_eq!(after.len(), 2);
    let previous = after.iter().find(|v| v.id == volumes[0].id).unwrap();
    let separate = after.iter().find(|v| v.id != volumes[0].id).unwrap();
    assert_eq!(
        plan.volume_for_source(&first.id).unwrap().volume_key,
        previous.volume_key
    );
    assert_eq!(
        plan.volume_for_source(&second.id).unwrap().volume_key,
        separate.volume_key
    );
    let (cached, hit) = plan.pack(&db, previous, &cache, &opts).unwrap();
    assert!(hit && cached.output_path == built.output_path);
    assert!(!plan.pack(&db, separate, &cache, &opts).unwrap().1);
}

#[test]
fn shared_series_settings_and_other_chapter_edits_commit_once_or_roll_back() {
    use okuu_metadata::library::save_volume_edits;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("library.sqlite");
    let db = LibraryDb::open(&path).unwrap();
    let a = register_source(&db, &chapter(temp.path(), "River_c001", 45)).unwrap();
    let b = register_source(&db, &chapter(temp.path(), "River_c002", 75)).unwrap();
    let edit = |id: &str, series: &str, dir| ItemEdits {
        item_id: id.into(),
        title: String::new(),
        series: series.into(),
        series_index: 1.0,
        reading_direction: dir,
        lock_assignment: false,
        authors: Some(vec!["Edited".into()]),
    };
    let mut primary = edit(&a.id, "Stream", ReadingDirection::Ltr);
    let other = edit(&b.id, "River", ReadingDirection::Rtl);
    primary.series_index = -1.0;
    assert!(save_volume_edits(&db, &primary, std::slice::from_ref(&other)).is_err());
    assert_eq!(db.get_source_item(&b.id).unwrap(), b);
    primary.series_index = 1.0;
    save_volume_edits(&db, &primary, &[other]).unwrap();
    drop(db);
    let db = LibraryDb::open(&path).unwrap();
    let plan = LibraryPlan::load(&db, &a.series_id).unwrap();
    assert_eq!(plan.series.title, "Stream");
    assert_eq!(plan.series.reading_direction, ReadingDirection::Ltr);
    assert_eq!(plan.sources[&b.id].authors(&plan.series), ["Edited"]);
}

#[test]
fn confirmed_mangadex_boundaries_survive_restart_and_respect_language_and_locks() {
    use okuu_metadata::{library::confirm_match_with_map, parse_mangadex_aggregate_json};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = root.join("library.sqlite");
    let db = LibraryDb::open(&path).unwrap();
    let item = register_source(&db, &chapter(root, "River_c009", 90)).unwrap();
    let locked = register_source(&db, &chapter(root, "River_c010", 100)).unwrap();
    db.lock_source_item_assignment(&locked.id, "vol:7", 10.0)
        .unwrap();
    let map =
        parse_mangadex_aggregate_json(r#"{"volumes":{"3":{"chapters":{"9":{},"10":{},"11":{}}}}}"#)
            .unwrap();
    let candidate = ConfirmedMatch {
        provider: "mangadex".into(),
        external_id: "recorded".into(),
        display_title: "River".into(),
        authors: vec![],
        synopsis: None,
        suggested_direction: ReadingDirection::Rtl,
    };
    let plan = confirm_match_with_map(
        &db,
        &item.id,
        &item.series_id,
        &candidate,
        Some(("en", &map)),
    )
    .unwrap();
    assert_eq!(
        plan.volume_for_source(&item.id).unwrap().volume_key,
        "vol:3"
    );
    drop(db);
    let db = LibraryDb::open(&path).unwrap();
    let next = register_source(&db, &chapter(root, "River_c011", 115)).unwrap();
    let other = register_source(&db, &chapter(root, "River_c011 [fr]", 125)).unwrap();
    let plan = LibraryPlan::load(&db, &item.series_id).unwrap();
    let volume = plan.volume_for_source(&next.id).unwrap();
    assert_eq!(volume.volume_key, "vol:3");
    assert_eq!(
        volume
            .chapters
            .iter()
            .map(|ch| ch.number.unwrap())
            .collect::<Vec<_>>(),
        [9.0, 11.0]
    );
    assert_eq!(
        plan.volume_for_source(&other.id).unwrap().volume_key,
        "batch:2"
    );
    assert_eq!(
        plan.volume_for_source(&locked.id).unwrap().volume_key,
        "vol:7"
    );
}

#[test]
fn a_cache_inside_the_book_is_rejected_before_staging() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let db = LibraryDb::open(&root.join("library.sqlite")).unwrap();
    let folder = chapter(root, "Ocean_c001", 42);
    let source = register_source(&db, &folder).unwrap();
    let (plan, volumes) = LibraryPlan::reconciled(&db, &source.series_id).unwrap();
    let cache = folder.join("nested/cache");
    let error = plan
        .pack(&db, &volumes[0], &cache, &ConversionOptions::default())
        .unwrap_err();
    assert!(error.to_string().contains("inside a source folder"));
    assert!(!cache.exists());
    assert_eq!(
        compute_source_fingerprint(&folder).unwrap(),
        source.source_fingerprint
    );
}
