use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use okuu_converter::{
    archive::{source_page, validate_source},
    convert_to_kepub,
    preview::render_page,
};
use okuu_core::{BookMetadata, ConversionOptions, ReadingDirection, SpreadMode};
use std::fs::File;
use std::io::{Cursor, Read, Write};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

#[test]
fn every_preview_frame_matches_the_export_in_reading_order() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("proof.cbz");
    let mut cbz = ZipWriter::new(File::create(&source).unwrap());
    let mut first_source = Vec::new();
    for (name, w, h) in [
        ("10.png", 100, 800),
        ("2.png", 240, 150),
        ("1.png", 120, 200),
    ] {
        let img = RgbImage::from_fn(w, h, |x, y| {
            if x < 6 || x >= w - 6 || y < 6 || y >= h - 6 {
                Rgb([255, 255, 255])
            } else if x < w / 2 {
                Rgb([62, 85, 105])
            } else {
                Rgb([185, 135, 105])
            }
        });
        let mut encoded = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(img)
            .write_to(&mut encoded, ImageFormat::Png)
            .unwrap();
        if name == "1.png" {
            first_source = encoded.get_ref().clone();
        }
        cbz.start_file(name, SimpleFileOptions::default()).unwrap();
        cbz.write_all(encoded.get_ref()).unwrap();
    }
    cbz.finish().unwrap();
    assert_eq!(validate_source(&source).unwrap(), 3);
    assert!(source_page(&source, 3).is_err());
    let mut standard = Vec::new();
    for (case, opts) in [
        ("standard", ConversionOptions::default()),
        (
            "neutral",
            ConversionOptions {
                gamma: 1.0,
                ..ConversionOptions::default()
            },
        ),
        (
            "colour-rotate",
            ConversionOptions {
                profile_id: "libra-colour".into(),
                auto_crop: false,
                reading_direction: ReadingDirection::Ltr,
                spread_mode: SpreadMode::RotateAndSplit,
                slice_long_strips: false,
                ..ConversionOptions::default()
            },
        ),
    ] {
        let output = dir.path().join(format!("{case}.kepub.epub"));
        let report =
            convert_to_kepub(&source, &output, &BookMetadata::from_title("Proof"), &opts).unwrap();
        let mut book = ZipArchive::new(File::open(output).unwrap()).unwrap();
        let mut page = 0;
        for (index, name) in ["1.png", "2.png", "10.png"].iter().enumerate() {
            let (raw, total) = source_page(&source, index).unwrap();
            assert_eq!(raw.entry_name, *name);
            assert_eq!(total, 3);
            let preview = render_page(raw, &opts).unwrap();
            if index == 0 {
                assert_eq!(preview.source.bytes, first_source);
                assert_eq!((preview.source_width, preview.source_height), (120, 200));
                if case == "standard" {
                    standard = preview.outputs[0].bytes.clone();
                }
                if case == "neutral" {
                    assert_ne!(standard, preview.outputs[0].bytes);
                }
            }
            if index == 1 {
                assert!(preview.outputs.len() >= 2);
            }
            if index == 2 {
                assert_eq!(preview.outputs.len() > 1, opts.slice_long_strips);
            }
            for frame in preview.outputs {
                page += 1;
                let mut bytes = Vec::new();
                book.by_name(&format!("OEBPS/images/page-{page:04}.jpg"))
                    .unwrap()
                    .read_to_end(&mut bytes)
                    .unwrap();
                assert_eq!(bytes, frame.bytes, "{case} source {name} output {page}");
            }
        }
        assert_eq!(page, report.output_pages);
    }
}

#[test]
fn folder_and_solid_seven_zip_previews_follow_the_same_natural_order() {
    let root = tempfile::tempdir().unwrap();
    let pages = root.path().join("pages");
    std::fs::create_dir(&pages).unwrap();
    for (name, tone) in [("10.png", 80), ("2.png", 150)] {
        RgbImage::from_pixel(20, 30, Rgb([tone, tone, tone]))
            .save(pages.join(name))
            .unwrap();
    }
    let archive = root.path().join("book.cb7");
    sevenz_rust2::compress_to_path(&pages, &archive).unwrap();
    assert_eq!(validate_source(&archive).unwrap(), 2);
    for (i, name) in ["2.png", "10.png"].iter().enumerate() {
        let (directory, total) = source_page(&pages, i).unwrap();
        let (entry, compressed_total) = source_page(&archive, i).unwrap();
        assert_eq!(total, compressed_total);
        assert_eq!(directory.entry_name, *name);
        assert!(entry.entry_name.ends_with(name));
        assert_eq!(entry.bytes, directory.bytes);
    }
    // A converter running in a one-worker pool must not wait for its own worker.
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let output = root.path().join("solid.epub");
    let settings = ConversionOptions::default();
    let report = pool
        .install(|| {
            convert_to_kepub(
                &archive,
                &output,
                &BookMetadata::from_title("Solid"),
                &settings,
            )
        })
        .unwrap();
    assert_eq!(report.source_pages, 2);
    let mut zip = ZipArchive::new(File::open(output).unwrap()).unwrap();
    for index in 0..2 {
        let (raw, _) = source_page(&pages, index).unwrap();
        let preview = render_page(raw, &settings).unwrap();
        let mut bytes = Vec::new();
        zip.by_name(&format!("OEBPS/images/page-{:04}.jpg", index + 1))
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, preview.outputs[0].bytes);
    }
}

#[test]
fn streaming_preserves_spine_markers_and_previous_export_on_a_late_failure() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("Series");
    for folder in ["Chapter 2", "Chapter 10"] {
        std::fs::create_dir_all(input.join(folder)).unwrap();
    }
    for i in 1..=4 {
        let folder = if i <= 2 { "Chapter 2" } else { "Chapter 10" };
        let width = if i == 2 { 180 } else { 60 };
        RgbImage::from_pixel(width, 100, Rgb([i * 40; 3]))
            .save(input.join(folder).join(format!("{i}.png")))
            .unwrap();
    }
    let meta = BookMetadata::from_title("Series");
    let out = temp.path().join("series.epub");
    let opts = ConversionOptions::default();
    let original = convert_to_kepub(&input, &out, &meta, &opts).unwrap();
    let tiny = ConversionOptions {
        memory_budget_bytes: 1,
        ..opts
    };
    let streamed = convert_to_kepub(&input, &out, &meta, &tiny).unwrap();
    assert_eq!(streamed.output_pages, 5);
    assert_eq!(streamed.chapters_count, 2);
    assert_eq!(streamed.output_sha256, original.output_sha256);
    let mut book = ZipArchive::new(File::open(&out).unwrap()).unwrap();
    let mut nav = String::new();
    book.by_name("OEBPS/nav.xhtml")
        .unwrap()
        .read_to_string(&mut nav)
        .unwrap();
    assert!(nav.contains("page-0004.xhtml\">Chapter 10"));
    drop(book);
    std::fs::write(input.join("Chapter 10/4.png"), b"broken").unwrap();
    assert!(convert_to_kepub(&input, &out, &meta, &tiny).is_err());
    assert!(original.verify_output().unwrap());
}
