use super::*;
use okuu_core::LibraryError;
use okuu_metadata::library::{ReplacedArchiveChoice, archive_at_path, resolve_replaced_archive};

/// A one-page CBZ whose ComicInfo names its series and writer.
fn archive(path: &Path, series: &str, writer: &str, tone: u8) {
    let mut page = io::Cursor::new(Vec::new());
    RgbImage::from_pixel(48, 72, Rgb([tone; 3]))
        .write_to(&mut page, image::ImageFormat::Bmp)
        .unwrap();
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    zip.start_file("1.bmp", opts).unwrap();
    zip.write_all(page.get_ref()).unwrap();
    zip.start_file("ComicInfo.xml", opts).unwrap();
    write!(
        zip,
        "<ComicInfo><Series>{series}</Series><Number>1</Number><Writer>{writer}</Writer></ComicInfo>"
    )
    .unwrap();
    zip.finish().unwrap();
}

/// The OPF metadata and first page of a KEPUB on the reader.
fn opened(path: &Path) -> (String, Vec<u8>) {
    let mut zip = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
    let mut opf = String::new();
    zip.by_name("OEBPS/content.opf")
        .unwrap()
        .read_to_string(&mut opf)
        .unwrap();
    let mut page = Vec::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).unwrap();
        if file.name().unwrap().starts_with("OEBPS/images/page-0001.") {
            file.read_to_end(&mut page).unwrap();
        }
    }
    assert!(!page.is_empty());
    (opf, page)
}

fn digest(path: &Path) -> String {
    fingerprint(path).unwrap().0
}

/// Send the first series, then replace its archive at the same path with another series.
fn sent_then_replaced(f: &Fixture) -> (PathBuf, String, Change) {
    let path = f.temp.path().join("Lantern.cbz");
    archive(&path, "Lantern", "First Writer", 60);
    let m = f.manager();
    let source = register_source(&m.library, &path).unwrap();
    let (_, volumes) = LibraryPlan::reconciled(&m.library, &source.series_id).unwrap();
    let sent = send(&m, &volumes[0].id);
    archive(&path, "Orchard", "Second Writer", 190);
    (path, volumes[0].id.clone(), sent)
}

#[test]
fn a_replaced_archive_is_not_sent_as_an_update_until_the_reader_chooses() {
    let f = Fixture::new();
    let (_, id, sent) = sent_then_replaced(&f);
    let on_reader = f.mount.join(&sent.path);
    let before = digest(&on_reader);
    let m = f.manager();
    let error = m.preview(&select(&id)).unwrap_err().to_string();
    assert!(error.contains("Lantern.cbz"), "{error}");
    assert_eq!(digest(&on_reader), before);
    let (opf, _) = opened(&on_reader);
    assert!(opf.contains("Lantern") && opf.contains("First Writer"));
}

#[test]
fn updating_the_book_replaces_its_pages_at_the_same_reader_path() {
    let f = Fixture::new();
    let (path, id, sent) = sent_then_replaced(&f);
    let on_reader = f.mount.join(&sent.path);
    let (_, old_page) = opened(&on_reader);
    let m = f.manager();
    let book = archive_at_path(&m.library, &path).unwrap();
    resolve_replaced_archive(&m.library, &book.id, ReplacedArchiveChoice::UpdateBook).unwrap();
    let update = send(&m, &id);
    assert_eq!(update.path, sent.path);
    let (opf, page) = opened(&on_reader);
    assert_ne!(page, old_page);
    // The reader chose to keep this book, so its series and place stay; credits follow the pages.
    assert!(
        opf.contains("Lantern") && opf.contains("Second Writer"),
        "{opf}"
    );
    assert!(m.preview(&select(&id)).unwrap().incoming.is_empty());
    let book = m.library.get_source_item(&book.id).unwrap();
    assert!(!m.library.archive_replaced(&book, Some(&id)).unwrap());
}

#[test]
fn a_separate_book_leaves_the_sent_book_unchanged_and_gets_its_own_reader_path() {
    let f = Fixture::new();
    let (path, id, sent) = sent_then_replaced(&f);
    let on_reader = f.mount.join(&sent.path);
    let before = digest(&on_reader);
    let m = f.manager();
    let previous = archive_at_path(&m.library, &path).unwrap();
    let separate = resolve_replaced_archive(
        &m.library,
        &previous.id,
        ReplacedArchiveChoice::SeparateBook,
    )
    .unwrap();
    assert_ne!(separate.id, previous.id);
    assert_ne!(separate.series_id, previous.series_id);
    assert!(
        m.library
            .get_source_item(&previous.id)
            .unwrap()
            .source_missing
    );
    assert_eq!(archive_at_path(&m.library, &path).unwrap().id, separate.id);

    // The sent book is current: nothing to copy and no change reported on the reader.
    assert!(m.preview(&select(&id)).unwrap().incoming.is_empty());
    let status = m.status(false).unwrap();
    let book = status.books.iter().find(|b| b.volume_id == id).unwrap();
    assert_eq!(book.state, "Copied — eject to import");
    assert_eq!(digest(&on_reader), before);

    let (_, volumes) = LibraryPlan::reconciled(&m.library, &separate.series_id).unwrap();
    assert_ne!(volumes[0].id, id);
    let added = send(&m, &volumes[0].id);
    assert_ne!(added.path, sent.path);
    let (opf, _) = opened(&f.mount.join(&added.path));
    assert!(
        opf.contains("Orchard") && opf.contains("Second Writer"),
        "{opf}"
    );
    assert!(!opf.contains("Lantern") && !opf.contains("First Writer"));
    let (opf, _) = opened(&on_reader);
    assert!(opf.contains("Lantern") && opf.contains("First Writer"));
    assert_eq!(digest(&on_reader), before);
}

#[test]
fn reimporting_a_replaced_archive_waits_for_the_choice() {
    let f = Fixture::new();
    let (path, id, _) = sent_then_replaced(&f);
    let m = f.manager();
    let book = archive_at_path(&m.library, &path).unwrap();
    assert!(m.library.archive_replaced(&book, Some(&id)).unwrap());
    let error = register_source(&m.library, &path).unwrap_err();
    assert!(
        matches!(error, LibraryError::ReplacedArchive { ref source_id, .. } if *source_id == book.id)
    );
    assert_eq!(m.library.get_source_item(&book.id).unwrap(), book);
}
