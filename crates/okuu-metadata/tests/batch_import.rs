use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use okuu_core::LibraryDb;
use okuu_metadata::batch::{
    ApprovedSource, ImportStatus, import_reviewed, review_sources, scan_folder,
};
use okuu_metadata::library::{LibraryPlan, register_source};
use std::{
    fs::{self, File},
    io::{Cursor, Write},
    path::Path,
};
use zip::{ZipWriter, write::SimpleFileOptions};

fn archive(path: &Path, tone: u8, broken: bool) {
    let mut cbz = ZipWriter::new(File::create(path).unwrap());
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(RgbImage::from_pixel(64, 96, Rgb([tone; 3])))
        .write_to(&mut bytes, ImageFormat::Png)
        .unwrap();
    cbz.start_file("1.png", SimpleFileOptions::default())
        .unwrap();
    cbz.write_all(bytes.get_ref()).unwrap();
    if broken {
        cbz.start_file("2.png", SimpleFileOptions::default())
            .unwrap();
        cbz.write_all(b"incomplete page").unwrap();
    }
    cbz.finish().unwrap();
}

#[test]
fn review_and_retry_one_changed_or_damaged_source_without_replacing_good_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db_path = root.join("library.sqlite");
    let db = LibraryDb::open(&db_path).unwrap();
    let originals = root.join("books");
    fs::create_dir(&originals).unwrap();
    let first = root.join("First v01.cbz");
    archive(&first, 60, false);
    let existing = register_source(&db, &first).unwrap();
    let (plan, volumes) = LibraryPlan::reconciled(&db, &existing.series_id).unwrap();
    let (book, _) = plan
        .pack(&db, &volumes[0], &root.join("cache"), &Default::default())
        .unwrap();
    let copy = originals.join("1.cbz");
    fs::copy(&first, &copy).unwrap();
    let new = originals.join("2.cbz");
    archive(&new, 130, false);
    let broken = originals.join("3.cbz");
    archive(&broken, 75, true);
    let paths = scan_folder(&originals).unwrap();
    let checked = review_sources(&db, &paths);
    assert_eq!(
        checked.iter().map(|r| &r.status).collect::<Vec<_>>(),
        [
            &ImportStatus::Existing,
            &ImportStatus::New,
            &ImportStatus::Damaged
        ]
    );
    assert!(checked[2].detail.as_ref().unwrap().contains("2.png"));
    assert_eq!(db.list_series().unwrap().len(), 1);
    let expected = checked[1].fingerprint.clone().unwrap();
    let admitted = import_reviewed(
        &db,
        &[ApprovedSource {
            path: new.clone(),
            fingerprint: expected.clone(),
        }],
    );
    let new_id = admitted[0].item_id.clone().unwrap();
    archive(&broken, 190, false);
    let retry = review_sources(&db, std::slice::from_ref(&broken)).remove(0);
    assert_eq!(retry.status, ImportStatus::New);
    let both = import_reviewed(
        &db,
        &[
            ApprovedSource {
                path: new.clone(),
                fingerprint: expected,
            },
            ApprovedSource {
                path: broken.clone(),
                fingerprint: "stale review".into(),
            },
        ],
    );
    assert_eq!(both[0].item_id.as_ref(), Some(&new_id));
    assert!(
        both[1]
            .error
            .as_ref()
            .unwrap()
            .contains("changed after review")
    );
    assert!(
        import_reviewed(
            &db,
            &[ApprovedSource {
                path: broken,
                fingerprint: retry.fingerprint.unwrap()
            }]
        )[0]
        .item_id
        .is_some()
    );
    drop(db);
    let db = LibraryDb::open(&db_path).unwrap();
    assert!(
        review_sources(&db, &paths)
            .iter()
            .all(|r| r.status == ImportStatus::Existing)
    );
    let (plan, volumes) = LibraryPlan::reconciled(&db, &existing.series_id).unwrap();
    let (again, hit) = plan
        .pack(&db, &volumes[0], &root.join("cache"), &Default::default())
        .unwrap();
    assert!(hit);
    assert_eq!(again.output_path, book.output_path);
    assert_eq!(again.output_pages, 1);
}

#[test]
fn reconnect_preserves_the_missing_book_and_rechecks_its_hash() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let db_path = root.join("library.sqlite");
    let db = LibraryDb::open(&db_path).unwrap();
    let path = root.join("Ch 1.cbz");
    archive(&path, 40, false);
    let old = register_source(&db, &path).unwrap();
    db.set_source_authors(&old, &["Reviewed".into()]).unwrap();
    db.lock_source_item_assignment(&old.id, "vol:7", 1.0)
        .unwrap();
    let moved = root.join("Elsewhere.cbz");
    fs::rename(path, &moved).unwrap();
    let row = review_sources(&db, std::slice::from_ref(&moved)).remove(0);
    assert_eq!(row.status, ImportStatus::Reconnect);
    let approved = [ApprovedSource {
        path: moved.clone(),
        fingerprint: row.fingerprint.unwrap(),
    }];
    let bytes = fs::read(&moved).unwrap();
    archive(&moved, 170, false);
    assert!(import_reviewed(&db, &approved)[0].error.is_some());
    fs::write(&moved, bytes).unwrap();
    assert_eq!(
        import_reviewed(&db, &approved)[0].item_id.as_ref(),
        Some(&old.id)
    );
    drop(db);
    let db = LibraryDb::open(&db_path).unwrap();
    let (plan, volumes) = LibraryPlan::reconciled(&db, &old.series_id).unwrap();
    assert_eq!(plan.sources.len(), 1);
    assert_eq!(plan.sources[&old.id].authors(&plan.series), ["Reviewed"]);
    assert_eq!(volumes[0].volume_key, "vol:7");
    plan.pack(&db, &volumes[0], &root.join("cache"), &Default::default())
        .unwrap();
}

#[test]
fn folder_with_loose_cover_and_nested_chapters_imports_every_page() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Book");
    fs::create_dir_all(folder.join("Chapter 1")).unwrap();
    for (path, tone) in [
        ("00-cover.png", 50),
        ("Chapter 1/2.png", 110),
        ("Chapter 1/10.png", 160),
    ] {
        RgbImage::from_pixel(48, 72, Rgb([tone; 3]))
            .save(folder.join(path))
            .unwrap();
    }
    let db = LibraryDb::open_in_memory().unwrap();
    let paths = scan_folder(&folder).unwrap();
    assert_eq!(paths, std::slice::from_ref(&folder));
    assert_eq!(review_sources(&db, &paths)[0].pages, Some(3));
    let src = register_source(&db, &folder).unwrap();
    let (plan, v) = LibraryPlan::reconciled(&db, &src.series_id).unwrap();
    let (report, _) = plan
        .pack(&db, &v[0], &temp.path().join("cache"), &Default::default())
        .unwrap();
    assert_eq!(report.output_pages, 3);
    let mut zip = zip::ZipArchive::new(File::open(report.output_path).unwrap()).unwrap();
    let tones: Vec<_> = (1..=3)
        .map(|i| {
            use std::io::Read;
            let mut bytes = vec![];
            zip.by_name(&format!("OEBPS/images/page-{i:04}.jpg"))
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            image::load_from_memory(&bytes)
                .unwrap()
                .to_luma8()
                .get_pixel(536, 724)[0]
        })
        .collect();
    assert!(tones.windows(2).all(|v| v[0] < v[1]));
}
