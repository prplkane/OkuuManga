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
}
