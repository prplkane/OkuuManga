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
