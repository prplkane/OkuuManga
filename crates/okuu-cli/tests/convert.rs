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

fn directory_convert(folder: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_okuu"))
        .arg("convert")
        .arg(folder)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn folder_exports_protect_nested_pages_and_keep_dotted_names() {
    let temp = tempfile::tempdir().unwrap();
    let mut results = Vec::new();
    for (name, tone) in [("Sky Ch. 01", 40), ("Sky Ch. 02", 180)] {
        let folder = temp.path().join(name);
        fs::create_dir_all(folder.join("nested")).unwrap();
        RgbImage::from_pixel(48, 72, Rgb([tone; 3]))
            .save(folder.join("nested/01.png"))
            .unwrap();
        fs::write(folder.join("ComicInfo.xml"), "<ComicInfo/>").unwrap();
        let before = compute_source_fingerprint(&folder).unwrap();
        for rel in ["nested/01.png", "nested/../ComicInfo.xml", "new/book.epub"] {
            let path = folder.join(rel);
            assert!(
                !directory_convert(&folder, &["-o", path.to_str().unwrap()])
                    .status
                    .success()
            );
        }
        let alias = temp
            .path()
            .join("missing")
            .join("..")
            .join(name)
            .join("nested/01.png");
        assert!(
            !directory_convert(&folder, &["-o", alias.to_str().unwrap()])
                .status
                .success()
        );
        assert!(!temp.path().join("missing").exists());
        assert!(!folder.join("new").exists());
        assert_eq!(compute_source_fingerprint(&folder).unwrap(), before);
        assert!(directory_convert(&folder, &[]).status.success());
        let output = temp.path().join(format!("{name}.kepub.epub"));
        results.push(output);
    }
    assert!(first_tone(&results[0]) < first_tone(&results[1]));
}

fn first_tone(path: &Path) -> u8 {
    use std::io::Read;
    let mut zip = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    let mut bytes = Vec::new();
    zip.by_name("OEBPS/images/page-0001.jpg")
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    image::load_from_memory(&bytes)
        .unwrap()
        .to_luma8()
        .get_pixel(536, 724)[0]
}

#[test]
fn comic_info_controls_spread_order_unless_direction_is_explicit() {
    use std::io::Read;
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Spread");
    fs::create_dir(&folder).unwrap();
    RgbImage::from_fn(160, 110, |x, _| Rgb([if x < 80 { 20 } else { 220 }; 3]))
        .save(folder.join("1.png"))
        .unwrap();
    fs::write(
        folder.join("ComicInfo.xml"),
        "<ComicInfo><Manga>No</Manga></ComicInfo>",
    )
    .unwrap();
    let output = temp.path().join("Spread.kepub.epub");
    for (args, dir) in [
        (&[][..], "ltr"),
        (&["--rtl"][..], "rtl"),
        (&["--ltr"][..], "ltr"),
    ] {
        assert!(directory_convert(&folder, args).status.success());
        let mut zip = ZipArchive::new(fs::File::open(&output).unwrap()).unwrap();
        let mut opf = String::new();
        zip.by_name("OEBPS/content.opf")
            .unwrap()
            .read_to_string(&mut opf)
            .unwrap();
        assert!(opf.contains(&format!("page-progression-direction=\"{dir}\"")));
        assert_eq!(first_tone(&output) < 100, dir == "ltr");
    }
}

#[test]
fn linked_chapters_are_protected_by_alias_and_direct_path() {
    let root = tempfile::tempdir().unwrap();
    let book = root.path().join("Book");
    let chapter = root.path().join("Pages");
    let link = book.join("Chapter");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&chapter).unwrap();
    RgbImage::from_pixel(48, 72, Rgb([90; 3]))
        .save(chapter.join("01.png"))
        .unwrap();
    fs::write(chapter.join("ComicInfo.xml"), "<ComicInfo/>").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&chapter, &link).unwrap();
    #[cfg(windows)]
    {
        // A junction works without the Windows developer-mode symlink privilege.
        use std::os::windows::process::CommandExt;
        let linked = Command::new("powershell.exe")
            .creation_flags(0x08000000)
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "New-Item -ItemType Junction -Path $env:OKUU_LINK -Target $env:OKUU_PAGES -ErrorAction Stop | Out-Null"])
            .env("OKUU_LINK",&link)
            .env("OKUU_PAGES",&chapter)
            .status().unwrap();
        assert!(linked.success());
    }
    let before = compute_source_fingerprint(&chapter).unwrap();
    for dir in [&link, &chapter] {
        for name in ["01.png", "ComicInfo.xml", "new/book.epub"] {
            let output = dir.join(name);
            let result = directory_convert(&book, &["-o", output.to_str().unwrap()]);
            assert!(!result.status.success());
            assert!(String::from_utf8_lossy(&result.stderr).contains("inside a source folder"));
        }
    }
    assert!(!chapter.join("new").exists());
    assert_eq!(compute_source_fingerprint(&chapter).unwrap(), before);
    assert!(directory_convert(&book, &[]).status.success());
}
