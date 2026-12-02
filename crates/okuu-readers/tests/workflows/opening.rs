use super::{Fixture, bookmark, index};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use std::{
    fs,
    io::{Cursor, Write},
    path::Path,
};
use zip::{ZipWriter, write::SimpleFileOptions};

fn archive(path: &Path, files: &[(&str, &[u8])]) {
    let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
    for (name, data) in files {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

pub(super) fn epub(path: &Path, metadata: &str, body: &str) {
    let package = format!(
        "<package><metadata>{metadata}</metadata><manifest><item id='p' href='first.xhtml' media-type='application/xhtml+xml'/></manifest><spine><itemref idref='p'/></spine></package>"
    );
    let page = format!("<html><body>{body}</body></html>");
    archive(path, &[
        ("META-INF/container.xml", b"<container><rootfiles><rootfile full-path='book/package.opf'/></rootfiles></container>"),
        ("book/package.opf", package.as_bytes()), ("book/first.xhtml", page.as_bytes()),
    ]);
}

#[test]
fn opening_title_peers_extend_a_preview_and_a_changed_kobo_book_invalidates_it() {
    let f = Fixture::new();
    let db = f.kobo(176);
    let mut ids = Vec::new();
    let body = "<p>Opening illustration</p><span role='doc-pagebreak'/><h1>Moon Garden</h1>";
    for n in 1..=2 {
        let path = f.file(&format!("Books/Part {n}.kepub.epub"));
        epub(&path, "", body);
        ids.push(index(
            &db,
            &format!("Books/Part%20{n}.kepub.epub"),
            &format!("Ch.{n}"),
        ));
    }
    let reader = f.reader();
    assert!(reader.catalog(&f.db).unwrap().suggestions.is_empty());
    let original = fs::read(f.root.join("Books/Part 1.kepub.epub")).unwrap();
    db.execute("INSERT INTO Bookmark VALUES(?,'chapter-4:19')", [&ids[0]])
        .unwrap();
    let before = bookmark(&db, &ids[0]);
    let snapshot = reader.catalog_with_pages(&f.db).unwrap();
    assert_eq!(snapshot.page_scan.unwrap().checked, 2);
    assert_eq!(snapshot.suggestions.len(), 1);
    let group = &snapshot.suggestions[0];
    assert_eq!(group.book_count, 2);
    assert_eq!(group.edits[1].title, "Moon Garden · Ch. 2");
    assert!(
        group
            .evidence
            .values()
            .all(|v| v == "Opening page 2 · printed text · Moon Garden")
    );
    assert_eq!(group.cover_ids, ids);
    assert_eq!(
        fs::read(f.root.join("Books/Part 1.kepub.epub")).unwrap(),
        original
    );
    let other = f.root.join("Books/Part 2.kepub.epub");
    epub(&other, "", "<h1>Other Shore</h1>");
    assert!(reader.apply(&f.db, &f.cache, &group.token, None).is_err());
    assert_eq!(bookmark(&db, &ids[0]), before);
    epub(&other, "", body);
    let result = reader.apply(&f.db, &f.cache, &group.token, None).unwrap();
    assert_eq!(result.updated, 2);
    assert!(result.backup.unwrap().is_file());
    assert_eq!(bookmark(&db, &ids[0]), before);
    assert!(
        reader
            .catalog_with_pages(&f.db)
            .unwrap()
            .suggestions
            .is_empty()
    );
}

#[test]
fn fourth_pages_repeated_prose_duplicates_and_conflicting_names_do_not_group() {
    let f = Fixture::new();
    let reader = f.reader();
    for n in 1..=2 {
        let path = f.file(&format!("Books/Vol.{n}.epub"));
        epub(
            &path,
            "",
            "<p>Common words</p><span role='doc-pagebreak'/><p>Second</p><span role='doc-pagebreak'/><p>Third</p><span role='doc-pagebreak'/><h1>Fourth Shore</h1>",
        );
    }
    let check = || {
        assert!(
            reader
                .catalog_with_pages(&f.db)
                .unwrap()
                .suggestions
                .is_empty()
        )
    };
    check();
    let one = f.root.join("Books/Vol.1.epub");
    let two = f.root.join("Books/Vol.2.epub");
    for (path, word) in [(&one, "Aster"), (&two, "Birch")] {
        let body = format!(
            "<div role='heading'>{word}<span role='doc-pagebreak'/>{word}<span role='doc-pagebreak'/>{word}<span role='doc-pagebreak'/>Fourth Shore</div>"
        );
        epub(path, "", &body);
    }
    check();
    let long = format!("<p>{}</p><h1>Fourth Shore</h1>", "word ".repeat(600));
    epub(&one, "", &long);
    epub(&two, "", &long);
    check();
    epub(&one, "", "<h1>Moon Garden</h1><h1>Moon Garden</h1>");
    epub(&two, "", "<h1>Other Shore</h1>");
    check();
    for path in [&one, &two] {
        epub(path, "", "<h1>Moon Garden</h1><h2>Other Shore</h2>");
    }
    check();
    for path in [&one, &two] {
        epub(
            path,
            "<creator>Robin Lane</creator><publisher>Island Press</publisher>",
            "<h1>Robin Lane</h1><h2>Island Press</h2>",
        );
    }
    check();
    for path in [&one, &two] {
        epub(path, "", "<h1>Moon Garden</h1>");
    }
    let duplicate = f.file("Books/Vol.01.epub");
    epub(&duplicate, "", "<h1>Moon Garden</h1>");
    check();
}

#[test]
fn a_catalog_series_can_corroborate_one_book_and_the_review_counts_existing_members() {
    let f = Fixture::new();
    let db = f.kobo(176);
    f.file("Books/one.epub");
    let known = index(&db, "Books/one.epub", "Moon Garden · Ch. 1");
    db.execute(
        "UPDATE content SET Series='Moon Garden',SeriesNumber='1' WHERE ContentID=?",
        [&known],
    )
    .unwrap();
    let second = f.file("Books/two.epub");
    epub(&second, "", "<p>Moon Garden</p>");
    index(&db, "Books/two.epub", "Ch.2");
    let reader = f.reader();
    let mut result = reader.catalog_with_pages(&f.db).unwrap();
    assert_eq!(result.suggestions.len(), 1);
    let group = result.suggestions.pop().unwrap();
    assert_eq!(group.book_count, 2);
    assert_eq!(group.edits.len(), 1);
    assert_eq!(group.edits[0].title, "Moon Garden · Ch. 2");
    db.execute(
        "UPDATE content SET SeriesNumber='7' WHERE ContentID=?",
        [&known],
    )
    .unwrap();
    assert!(
        reader
            .catalog_with_pages(&f.db)
            .unwrap()
            .suggestions
            .is_empty()
    );
}

#[test]
fn opening_headings_can_supply_an_index_for_opaque_files_but_conflicts_stop_the_match() {
    let f = Fixture::new();
    let one = f.file("Books/alpha.epub");
    let two = f.file("Books/beta.epub");
    epub(&one, "", "<h1>Discover the Moon · Chapter 2</h1>");
    epub(&two, "", "<h1>Discover the Moon · Chapter 10</h1>");
    let reader = f.reader();
    let result = reader.catalog_with_pages(&f.db).unwrap();
    let group = &result.suggestions[0];
    assert_eq!(group.series.as_deref(), Some("Discover the Moon"));
    assert_eq!(group.edits[0].title, "alpha");
    assert_eq!(group.edits[1].number.as_deref(), Some("10"));
    let alternate = "<meta name='calibre:series' content='Discover the Moon'/><meta name='calibre:series_index' content='9'/>";
    epub(&two, alternate, "<h1>Discover the Moon · Chapter 10</h1>");
    assert!(
        reader
            .catalog_with_pages(&f.db)
            .unwrap()
            .suggestions
            .is_empty()
    );
}

fn picture(color: [u8; 3]) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(RgbImage::from_pixel(30, 40, Rgb(color)))
        .write_to(&mut bytes, ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

#[test]
fn epub_uses_spine_order_ignores_non_linear_extras_and_prefers_the_declared_cover() {
    let f = Fixture::new();
    let first = picture([5, 5, 245]);
    let cover = picture([5, 245, 5]);
    let opf = br#"<package><metadata/><manifest>
        <item id="extra" href="extra.xhtml" media-type="application/xhtml+xml"/>
        <item id="late" href="late.xhtml" media-type="application/xhtml+xml"/>
        <item id="front" href="art/green%20cover.png" properties="cover-image" media-type="image/png"/>
        <item id="a" href="a.png" media-type="image/png"/>
        <item id="b" href="b.xhtml" media-type="application/xhtml+xml"/>
        <item id="c" href="c.xhtml" media-type="application/xhtml+xml"/>
        </manifest><spine><itemref idref="extra" linear="no"/><itemref idref="a"/><itemref idref="b"/>
        <itemref idref="c"/><itemref idref="late"/></spine></package>"#;
    for n in [1, 2] {
        archive(&f.file(&format!("Books/Ch.{n}.epub")), &[
            ("META-INF/container.xml", b"<container><rootfile full-path='OPS/book.opf'/></container>"),
            ("META-INF/encryption.xml", b"<encryption><EncryptedData><EncryptionMethod Algorithm='http://www.idpf.org/2008/embedding'/><CipherReference URI='OPS/font.otf'/></EncryptedData></encryption>"),
            ("OPS/book.opf", opf), ("OPS/a.png", &first), ("OPS/art/green cover.png", &cover),
            ("OPS/b.xhtml", b"<html><body><p>Another page</p></body></html>"),
            ("OPS/c.xhtml", b"<html><body><div class='series-title'>Silver Lake</div></body></html>"),
            ("OPS/extra.xhtml", b"<html><h1>Credits Club</h1></html>"),
            ("OPS/late.xhtml", b"<html><h1>Fourth Shore</h1></html>"),
        ]);
    }
    let reader = f.reader();
    let result = reader.catalog_with_pages(&f.db).unwrap();
    let group = &result.suggestions[0];
    assert_eq!(group.series.as_deref(), Some("Silver Lake"));
    assert!(
        group
            .evidence
            .values()
            .all(|v| v.starts_with("Opening page 3"))
    );
    let art = reader.covers(&f.db, &f.cache, &group.cover_ids).unwrap();
    for id in &group.cover_ids {
        let jpg = STANDARD
            .decode(art[id].strip_prefix("data:image/jpeg;base64,").unwrap())
            .unwrap();
        assert!(
            image::load_from_memory(&jpg)
                .unwrap()
                .into_rgb8()
                .get_pixel(4, 5)[1]
                > 230
        );
    }
}

#[test]
fn kobo_covers_are_reused_from_disk_until_the_book_file_changes() {
    let f = Fixture::new();
    let db = f.kobo(176);
    let cache = f.cache.join("covers");
    let path = f.file("Books/Moon Garden 1.cbz");
    archive(&path, &[("1.png", &picture([5, 245, 5]))]);
    let id = index(&db, "Books/Moon%20Garden%201.cbz", "Moon Garden 1");
    archive(
        &f.file("Books/Unlisted.cbz"),
        &[("1.png", &picture([5, 245, 5]))],
    );
    let unlisted = "file:///mnt/onboard/Books/Unlisted.cbz".to_owned();
    let reader = f.reader();
    let pixel = || {
        let art = reader
            .covers(&f.db, &cache, &[unlisted.clone(), id.clone()])
            .unwrap();
        assert_eq!(art.len(), 1);
        let jpg = STANDARD
            .decode(art[&id].strip_prefix("data:image/jpeg;base64,").unwrap())
            .unwrap();
        image::load_from_memory(&jpg)
            .unwrap()
            .into_rgb8()
            .get_pixel(5, 5)
            .0
    };
    let saved = || {
        fs::read_dir(&cache)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect::<Vec<_>>()
    };
    assert!(pixel()[1] > 220);
    let first = saved();
    assert_eq!(first.len(), 1);

    // The next request is answered from the saved file.
    let mut marker = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(RgbImage::from_pixel(30, 40, Rgb([245, 5, 5])))
        .write_to(&mut marker, ImageFormat::Jpeg)
        .unwrap();
    fs::write(&first[0], marker.into_inner()).unwrap();
    assert!(pixel()[0] > 220);

    // A damaged saved file is rebuilt from the book.
    fs::write(&first[0], b"damaged").unwrap();
    assert!(pixel()[1] > 220);

    // The Kobo keeps the book ID when its file is replaced, and the cover still follows the file.
    archive(
        &path,
        &[
            ("1.png", &picture([5, 5, 245])),
            ("2.png", &picture([5, 5, 245])),
        ],
    );
    assert!(pixel()[2] > 220);
    assert_eq!(saved().len(), 2);
}

#[test]
fn covers_still_load_when_the_kobo_index_cannot_list_its_books() {
    let f = Fixture::new();
    let db = f.kobo(176);
    archive(
        &f.file("Books/One.cbz"),
        &[("1.png", &picture([5, 245, 5]))],
    );
    index(&db, "Books/One.cbz", "One");
    index(&db, "Books/One.cbz", "One again");
    let reader = f.reader();
    let catalog = reader.catalog(&f.db).unwrap();
    assert!(catalog.notice.is_some());
    let ids = catalog
        .books
        .iter()
        .map(|b| b.id.clone())
        .collect::<Vec<_>>();
    let covers = reader.covers(&f.db, &f.cache.join("covers"), &ids).unwrap();
    assert_eq!((ids.len(), covers.len()), (1, 1));
}

#[test]
fn comicinfo_metadata_orders_a_group_and_its_named_cover_wins_over_the_first_page() {
    let f = Fixture::new();
    let first = picture([10, 20, 240]);
    let front = picture([240, 20, 10]);
    for n in [2, 10] {
        let file = f.file(&format!("Books/{n:03}.cbz"));
        let metadata = format!(
            "<ComicInfo><Series>Glass Harbor</Series><Number>{n}</Number><Pages><Page Image='1' Type='FrontCover'/></Pages></ComicInfo>"
        );
        archive(
            &file,
            &[
                ("10.png", &front),
                ("2.png", &first),
                ("ComicInfo.xml", metadata.as_bytes()),
            ],
        );
    }
    let broken = f.file("Books/broken.epub");
    fs::write(broken, b"truncated book").unwrap();
    f.file("Books/chapter.pdf");
    let protected = f.file("Books/secured.epub");
    archive(&protected, &[("META-INF/encryption.xml", b"<encryption/>")]);
    let reader = f.reader();
    let result = reader.catalog_with_pages(&f.db).unwrap();
    let scan = result.page_scan.unwrap();
    assert_eq!((scan.checked, scan.unavailable), (2, 3));
    let group = &result.suggestions[0];
    assert!(
        group
            .evidence
            .values()
            .all(|v| v == "Embedded series metadata · Glass Harbor")
    );
    assert_eq!(group.edits[0].number.as_deref(), Some("2"));
    let ids = result
        .books
        .iter()
        .map(|b| b.id.clone())
        .collect::<Vec<_>>();
    let covers = reader.covers(&f.db, &f.cache, &ids).unwrap();
    assert_eq!(covers.len(), 2);
    assert_eq!(reader.covers(&f.db, &f.cache, &ids).unwrap(), covers);
    for cover in covers.values() {
        let jpg = STANDARD
            .decode(cover.strip_prefix("data:image/jpeg;base64,").unwrap())
            .unwrap();
        let rgb = image::load_from_memory(&jpg).unwrap().into_rgb8();
        assert!(rgb.width() <= 180 && rgb.height() <= 252);
        assert!(rgb.get_pixel(5, 5)[0] > 220);
    }
    assert!(
        reader
            .covers(&f.db, &f.cache, &vec![String::new(); 25])
            .is_err()
    );
    let applied = reader.apply(&f.db, &f.cache, &group.token, None).unwrap();
    assert_eq!(applied.updated, 2);
    assert!(
        reader
            .catalog_with_pages(&f.db)
            .unwrap()
            .suggestions
            .is_empty()
    );
}
