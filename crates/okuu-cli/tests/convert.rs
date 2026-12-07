use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;
use std::process::Command;

use image::{ImageFormat, Rgb, RgbImage};
use okuu_core::compute_source_fingerprint;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn archive(path: &Path) {
    let mut page = Cursor::new(Vec::new());
    RgbImage::from_pixel(48, 72, Rgb([90; 3]))
        .write_to(&mut page, ImageFormat::Png)
        .unwrap();
    let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
    zip.start_file("1.png", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(page.get_ref()).unwrap();
    zip.finish().unwrap();
}

fn convert(dir: &Path, output: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_okuu"))
        .current_dir(dir)
        .args(["convert", "book.cbz", "-o", output])
        .output()
        .unwrap()
}

fn is_epub(path: &Path) -> bool {
    let mut zip = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    zip.by_name("OEBPS/content.opf").is_ok()
}

#[test]
fn converting_onto_the_input_is_refused_under_any_spelling_and_keeps_the_archive() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("sub")).unwrap();
    let input = dir.join("book.cbz");
    archive(&input);
    let before = compute_source_fingerprint(&input).unwrap();

    let absolute = input.to_string_lossy().into_owned();
    let mut spellings = vec![
        "book.cbz",
        "./book.cbz",
        "sub/../book.cbz",
        absolute.as_str(),
    ];
    // A different case names the same file only where the file system ignores case.
    if dir.join("BOOK.CBZ").exists() {
        spellings.push("BOOK.CBZ");
    }
    for output in spellings {
        let result = convert(dir, output);
        assert!(!result.status.success(), "{output} was accepted");
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains("is the input itself"), "{output}: {error}");
        assert_eq!(compute_source_fingerprint(&input).unwrap(), before);
    }
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["book.cbz", "sub"]);

    // Another output is still written, and a second export replaces the first.
    assert!(convert(dir, "book.kepub.epub").status.success());
    assert!(convert(dir, "./sub/../book.kepub.epub").status.success());
    assert!(is_epub(&dir.join("book.kepub.epub")));
    assert_eq!(compute_source_fingerprint(&input).unwrap(), before);
}
