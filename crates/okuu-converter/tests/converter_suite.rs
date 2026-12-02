use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use image::{DynamicImage, GenericImageView, ImageFormat, ImageReader, Rgb, RgbImage};
use okuu_converter::pipeline::{auto_crop_guarded, is_meaningfully_color};
use okuu_converter::{ConvertError, convert_to_kepub};
use okuu_core::{BookMetadata, ConversionOptions, KepubExtension, ReadingDirection, SpreadMode};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("okuu-test-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn encode_png_bytes(img: &RgbImage) -> Vec<u8> {
    let mut buf = Vec::new();
    DynamicImage::ImageRgb8(img.clone())
        .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
        .unwrap();
    buf
}

fn solid_page(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut img = RgbImage::from_pixel(w, h, Rgb(rgb));
    // Add a dark inner frame so auto-crop sees real content inside the page.
    for x in (w / 6)..(w * 5 / 6) {
        img.put_pixel(x, h / 6, Rgb([20, 20, 20]));
        img.put_pixel(x, h * 5 / 6, Rgb([20, 20, 20]));
    }
    encode_png_bytes(&img)
}

#[test]
fn natural_sort_nested_chapters_skip_list_and_valid_ocf_structure() {
    let tmp = TempDirGuard::new("natural-ocf");
    let cbz_path = tmp.path().join("messy.cbz");
    let out_path = tmp.path().join("clean.kepub.epub");

    {
        let f = File::create(&cbz_path).unwrap();
        let mut zw = ZipWriter::new(f);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        // Intentionally out-of-order paths + sidecar junk that must be ignored.
        let entries: &[(&str, Vec<u8>)] = &[
            ("__MACOSX/._01.png", b"not-an-image".to_vec()),
            ("Thumbs.db", b"junk".to_vec()),
            (
                "ComicInfo.xml",
                b"<ComicInfo><Title>Test</Title></ComicInfo>".to_vec(),
            ),
            ("Chapter 10/1.png", solid_page(600, 800, [40, 40, 40])),
            ("Chapter 2/10.png", solid_page(600, 800, [90, 90, 90])),
            ("Chapter 2/2.png", solid_page(600, 800, [140, 140, 140])),
            ("Chapter 1/1.png", solid_page(600, 800, [210, 210, 210])),
        ];

        for (name, bytes) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(bytes).unwrap();
        }
        zw.finish().unwrap();
    }

    let mut meta = BookMetadata::from_title("Moon <img onerror=alert(1)> Vol. 1");
    meta.series = Some("Moon & Stars".to_string());
    meta.series_index = Some(1.0);
    meta.authors = vec!["K. Author".to_string()];

    let opts = ConversionOptions {
        gamma: 1.0, // Keep exact relative brightness for order assertion
        auto_crop: false,
        ..Default::default()
    };

    let report = convert_to_kepub(&cbz_path, &out_path, &meta, &opts).unwrap();
    assert_eq!(report.source_pages, 4);
    assert_eq!(report.output_pages, 4);
    assert_eq!(report.chapters_count, 3);
    assert_eq!(
        (report.viewport_width, report.viewport_height),
        (1072, 1448)
    );

    // OCF: entry 0 is `mimetype`, stored uncompressed.
    let mut epub = ZipArchive::new(File::open(&out_path).unwrap()).unwrap();
    {
        let first = epub.by_index(0).unwrap();
        assert_eq!(first.name().unwrap(), "mimetype");
        assert_eq!(first.compression(), CompressionMethod::Stored);
    }

    // Natural page order shows as center-pixel brightness 210, 140, 90, 40.
    let mut center_lumas = Vec::new();
    for p in 1..=4 {
        let mut entry = epub
            .by_name(&format!("OEBPS/images/page-{p:04}.jpg"))
            .unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        let decoded = ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .unwrap()
            .decode()
            .unwrap()
            .to_luma8();
        center_lumas.push(decoded.get_pixel(536, 724).0[0]);
    }
    assert!(
        center_lumas[0] > center_lumas[1]
            && center_lumas[1] > center_lumas[2]
            && center_lumas[2] > center_lumas[3],
        "expected descending brightness in natural chapter/page order, got {center_lumas:?}"
    );

    // content.opf escapes XML and carries the same series in EPUB 3 and Calibre form.
    let mut opf = String::new();
    epub.by_name("OEBPS/content.opf")
        .unwrap()
        .read_to_string(&mut opf)
        .unwrap();
    assert!(opf.contains("&lt;img onerror=alert(1)&gt;"));
    assert!(!opf.contains("<img onerror"));
    assert!(opf.contains("<meta property=\"rendition:layout\">pre-paginated</meta>"));
    assert!(opf.contains(
        "<meta property=\"belongs-to-collection\" id=\"series-collection\">Moon &amp; Stars</meta>"
    ));
    assert!(opf.contains("<meta name=\"calibre:series\" content=\"Moon &amp; Stars\"/>"));
    assert!(opf.contains("<meta name=\"calibre:series_index\" content=\"1.0\"/>"));
    assert!(
        opf.contains("<itemref idref=\"page-0001\" properties=\"rendition:page-spread-center\"/>")
    );

    let mut nav = String::new();
    epub.by_name("OEBPS/nav.xhtml")
        .unwrap()
        .read_to_string(&mut nav)
        .unwrap();
    assert!(nav.contains("epub:type=\"toc\""));
    assert!(nav.contains("epub:type=\"page-list\""));
    assert!(!nav.contains("landmarks"));

    let mut page1 = String::new();
    epub.by_name("OEBPS/text/page-0001.xhtml")
        .unwrap()
        .read_to_string(&mut page1)
        .unwrap();
    assert!(!page1.contains("koboSpan"));
    assert!(page1.contains("class=\"okuu-img\""));
}

#[test]
fn fails_closed_on_zero_byte_corrupt_or_unsupported_page_and_rar() {
    let tmp = TempDirGuard::new("fail-closed");

    // A zero-byte image inside a CBZ fails with the entry name.
    let zero_cbz = tmp.path().join("zero.cbz");
    {
        let mut zw = ZipWriter::new(File::create(&zero_cbz).unwrap());
        let opts = SimpleFileOptions::default();
        zw.start_file("001.png", opts).unwrap();
        zw.write_all(&solid_page(400, 600, [200, 200, 200]))
            .unwrap();
        zw.start_file("002_broken.png", opts).unwrap();
        zw.finish().unwrap();
    }
    let err = convert_to_kepub(
        &zero_cbz,
        &tmp.path().join("out.kepub.epub"),
        &BookMetadata::from_title("Broken"),
        &ConversionOptions::default(),
    )
    .unwrap_err();
    match err {
        ConvertError::CorruptOrUnsupportedPage { entry_name, .. } => {
            assert_eq!(entry_name, "002_broken.png");
        }
        other => panic!("expected CorruptOrUnsupportedPage, got {other:?}"),
    }

    // An unsupported page format (`.jxl`) stops the conversion instead of dropping the page.
    let jxl_cbz = tmp.path().join("unsupported.cbz");
    {
        let mut zw = ZipWriter::new(File::create(&jxl_cbz).unwrap());
        let opts = SimpleFileOptions::default();
        zw.start_file("page01.jxl", opts).unwrap();
        zw.write_all(b"fake-jxl-bytes").unwrap();
        zw.finish().unwrap();
    }
    let err2 = convert_to_kepub(
        &jxl_cbz,
        &tmp.path().join("out2.kepub.epub"),
        &BookMetadata::from_title("Unsupported"),
        &ConversionOptions::default(),
    )
    .unwrap_err();
    assert!(err2.to_string().contains("page01.jxl"));

    // A RAR or CBR header reports UnsupportedRarArchive.
    let fake_cbr = tmp.path().join("vol1.cbr");
    fs::write(&fake_cbr, b"Rar!\x1a\x07\x01\x00dummy").unwrap();
    let err3 = convert_to_kepub(
        &fake_cbr,
        &tmp.path().join("out3.kepub.epub"),
        &BookMetadata::from_title("RAR"),
        &ConversionOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(err3, ConvertError::UnsupportedRarArchive(_)));
}

#[test]
fn splits_double_page_spread_in_rtl_and_ltr_order() {
    let tmp = TempDirGuard::new("spread-dir");
    let spread_cbz = tmp.path().join("spread.cbz");

    // A 1600x1000 spread with a dark left half (30) and a bright right half (220).
    let mut spread = RgbImage::new(1600, 1000);
    for y in 0..1000 {
        for x in 0..1600 {
            let v = if x < 800 { 30 } else { 220 };
            spread.put_pixel(x, y, Rgb([v, v, v]));
        }
    }
    {
        let mut zw = ZipWriter::new(File::create(&spread_cbz).unwrap());
        zw.start_file("001_spread.png", SimpleFileOptions::default())
            .unwrap();
        zw.write_all(&encode_png_bytes(&spread)).unwrap();
        zw.finish().unwrap();
    }

    let read_first_page_luma = |epub_path: &std::path::Path| -> u8 {
        let mut za = ZipArchive::new(File::open(epub_path).unwrap()).unwrap();
        let mut buf = Vec::new();
        za.by_name("OEBPS/images/page-0001.jpg")
            .unwrap()
            .read_to_end(&mut buf)
            .unwrap();
        ImageReader::new(Cursor::new(&buf))
            .with_guessed_format()
            .unwrap()
            .decode()
            .unwrap()
            .to_luma8()
            .get_pixel(536, 724)
            .0[0]
    };

    // Right-to-left: the bright right half comes first.
    let rtl_out = tmp.path().join("rtl.kepub.epub");
    let mut rtl_opts = ConversionOptions {
        reading_direction: ReadingDirection::Rtl,
        spread_mode: SpreadMode::Split,
        auto_crop: false,
        gamma: 1.0,
        ..ConversionOptions::default()
    };
    let rtl_rep = convert_to_kepub(
        &spread_cbz,
        &rtl_out,
        &BookMetadata::from_title("RTL Spread"),
        &rtl_opts,
    )
    .unwrap();
    assert_eq!(rtl_rep.output_pages, 2);
    assert_eq!(rtl_rep.spreads_processed, 1);
    assert!(read_first_page_luma(&rtl_out) > 180);

    // Left-to-right: the dark left half comes first.
    let ltr_out = tmp.path().join("ltr.fxl.kepub.epub");
    rtl_opts.reading_direction = ReadingDirection::Ltr;
    rtl_opts.extension = KepubExtension::FxlKepubEpub;
    convert_to_kepub(
        &spread_cbz,
        &ltr_out,
        &BookMetadata::from_title("LTR Spread"),
        &rtl_opts,
    )
    .unwrap();
    assert!(read_first_page_luma(&ltr_out) < 70);
}

#[test]
fn slices_tall_vertical_webtoon_strip_along_gutters() {
    let tmp = TempDirGuard::new("webtoon");
    let strip_cbz = tmp.path().join("webtoon.cbz");

    // 800x4800 vertical strip (`aspect = 6.0 > 3.0`) with dark panels separated by clean white gutters.
    let mut strip = RgbImage::from_pixel(800, 4800, Rgb([45, 45, 45]));
    for gutter_center in [1050u32, 2100, 3150, 4200] {
        for y in (gutter_center - 20)..(gutter_center + 20) {
            for x in 0..800 {
                strip.put_pixel(x, y, Rgb([255, 255, 255]));
            }
        }
    }

    {
        let mut zw = ZipWriter::new(File::create(&strip_cbz).unwrap());
        zw.start_file("episode_01.png", SimpleFileOptions::default())
            .unwrap();
        zw.write_all(&encode_png_bytes(&strip)).unwrap();
        zw.finish().unwrap();
    }

    let out = tmp.path().join("webtoon.kepub.epub");
    let rep = convert_to_kepub(
        &strip_cbz,
        &out,
        &BookMetadata::from_title("Webtoon Ep 1"),
        &ConversionOptions::default(),
    )
    .unwrap();

    assert_eq!(rep.strips_sliced, 1);
    assert!(
        rep.output_pages >= 4 && rep.output_pages <= 6,
        "expected 4..=6 sliced pages, got {}",
        rep.output_pages
    );
}

#[test]
fn chroma_threshold_keeps_yellowed_scans_grayscale_and_caps_auto_crop() {
    // A yellowed sepia scan (`R=244, G=236, B=225`, chroma 19 <= 24) does not count as color.
    let yellowed = DynamicImage::ImageRgb8(RgbImage::from_pixel(400, 600, Rgb([244, 236, 225])));
    assert!(!is_meaningfully_color(&yellowed, 24));

    // A mostly gray page with a small vivid red seal (40x40 = 0.66% of pixels, chroma 200) counts as color.
    let mut spot_color = RgbImage::from_pixel(400, 600, Rgb([180, 180, 180]));
    for y in 100..140 {
        for x in 100..140 {
            spot_color.put_pixel(x, y, Rgb([220, 20, 20]));
        }
    }
    assert!(is_meaningfully_color(
        &DynamicImage::ImageRgb8(spot_color),
        24
    ));

    // A sparse black page (1000x1400) with a 60x60 speech bubble in the center:
    // with an 8% cap, auto-crop never shrinks the width below `1000 * (1 - 0.16) = 840`.
    let mut sparse = RgbImage::from_pixel(1000, 1400, Rgb([0, 0, 0]));
    for y in 670..730 {
        for x in 470..530 {
            sparse.put_pixel(x, y, Rgb([255, 255, 255]));
        }
    }
    let cropped = auto_crop_guarded(&DynamicImage::ImageRgb8(sparse), 0.08);
    let (cw, ch) = cropped.dimensions();
    assert!(
        cw >= 840 && ch >= 1176,
        "sparse page over-cropped to {cw}x{ch}"
    );
}
