use std::fs::File;
use std::io::Write;
use std::path::Path;

use okuu_core::{BookMetadata, ChapterMarker, ConversionOptions, KoboModelProfile};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::error::ConvertError;
use crate::pipeline::{EncodedOutputPage, PageSpreadHint};

pub fn write_kepub_package(
    output_path: &Path,
    metadata: &BookMetadata,
    profile: &KoboModelProfile,
    options: &ConversionOptions,
    pages: &[EncodedOutputPage],
    chapters: &[ChapterMarker],
    content_sha256_hex: &str,
) -> Result<(), ConvertError> {
    stream_package(output_path, metadata, profile, options, |write| {
        for page in pages {
            write(page)?;
        }
        Ok((content_sha256_hex.to_owned(), chapters.to_vec()))
    })
}

// Only the spine and manifest fields survive after each page has been written.
struct ManifestPage {
    file_ext: &'static str,
    media_type: &'static str,
    spread_hint: PageSpreadHint,
}

type PageSink<'a> = dyn FnMut(&EncodedOutputPage) -> Result<(), ConvertError> + 'a;

/// Write beside the destination and rename the finished file into place, so an interrupted
/// export leaves any previous file at `output_path` as it was.
fn publish(
    output_path: &Path,
    write: impl FnOnce(&mut File) -> Result<(), ConvertError>,
) -> Result<(), ConvertError> {
    let parent = match output_path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let mut staged = tempfile::Builder::new()
        .prefix(".okuu-export-")
        .suffix(".part")
        .tempfile_in(parent)?;
    write(staged.as_file_mut())?;
    staged.as_file().sync_all()?;
    staged.persist(output_path).map_err(|e| e.error)?;
    Ok(())
}

pub(crate) fn stream_package(
    output_path: &Path,
    metadata: &BookMetadata,
    profile: &KoboModelProfile,
    options: &ConversionOptions,
    produce: impl FnOnce(&mut PageSink<'_>) -> Result<(String, Vec<ChapterMarker>), ConvertError>,
) -> Result<(), ConvertError> {
    publish(output_path, |file| {
        let mut zip = ZipWriter::new(file);
        // OCF requires `mimetype` to be the first entry, stored uncompressed.
        let stored_opts =
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated_opts =
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        zip.start_file("mimetype", stored_opts)
            .map_err(|e| ConvertError::Archive(e.to_string()))?;
        zip.write_all(b"application/epub+zip")?;

        zip.start_file("META-INF/container.xml", deflated_opts)
            .map_err(|e| ConvertError::Archive(e.to_string()))?;
        zip.write_all(CONTAINER_XML.as_bytes())?;

        let css = build_manga_css(profile.width_px, profile.height_px);
        zip.start_file("OEBPS/styles/manga.css", deflated_opts)
            .map_err(|e| ConvertError::Archive(e.to_string()))?;
        zip.write_all(css.as_bytes())?;

        // Page images are stored as they are because JPEG and PNG are already compressed.
        let mut pages = Vec::new();
        let (content_hash, chapters) = produce(&mut |page| {
            let num = pages.len() + 1;
            let img_rel = format!("OEBPS/images/page-{num:04}.{}", page.file_ext);
            zip.start_file(&img_rel, stored_opts)
                .map_err(|e| ConvertError::Archive(e.to_string()))?;
            zip.write_all(&page.bytes)?;

            let xhtml_rel = format!("OEBPS/text/page-{num:04}.xhtml");
            let xhtml = build_page_xhtml(
                num,
                &metadata.language,
                page.file_ext,
                page.width,
                page.height,
            );
            zip.start_file(&xhtml_rel, deflated_opts)
                .map_err(|e| ConvertError::Archive(e.to_string()))?;
            zip.write_all(xhtml.as_bytes())?;
            pages.push(ManifestPage {
                file_ext: page.file_ext,
                media_type: page.media_type,
                spread_hint: page.spread_hint,
            });
            Ok(())
        })?;

        let book_uuid = deterministic_uuid(&content_hash, &metadata.title, profile.id);
        let nav_xhtml = build_nav_xhtml(metadata, &chapters, pages.len());
        zip.start_file("OEBPS/nav.xhtml", deflated_opts)
            .map_err(|e| ConvertError::Archive(e.to_string()))?;
        zip.write_all(nav_xhtml.as_bytes())?;

        // The EPUB 2 NCX is kept for Kobo's older table-of-contents handling.
        let toc_ncx = build_toc_ncx(&book_uuid, metadata, &chapters, pages.len());
        zip.start_file("OEBPS/toc.ncx", deflated_opts)
            .map_err(|e| ConvertError::Archive(e.to_string()))?;
        zip.write_all(toc_ncx.as_bytes())?;

        let opf = build_content_opf(&book_uuid, metadata, options, &pages);
        zip.start_file("OEBPS/content.opf", deflated_opts)
            .map_err(|e| ConvertError::Archive(e.to_string()))?;
        zip.write_all(opf.as_bytes())?;

        zip.finish()
            .map_err(|e| ConvertError::Archive(e.to_string()))?;
        Ok(())
    })
}

const CONTAINER_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>
"#;

pub fn escape_xml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\n' && c != '\r' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

fn deterministic_uuid(content_hash: &str, title: &str, profile_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"okuu-manga-v1:");
    hasher.update(content_hash.as_bytes());
    hasher.update(b":");
    hasher.update(title.as_bytes());
    hasher.update(b":");
    hasher.update(profile_id.as_bytes());
    let b = hasher.finalize();

    // Format as RFC 4122 version 4/5-compliant UUID string (`8-4-4-4-12`).
    let b6 = (b[6] & 0x0f) | 0x50;
    let b8 = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b6,
        b[7],
        b8,
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

fn build_manga_css(width: u32, height: u32) -> String {
    // Per Kobo `epub-spec` ("Choosing Selectors"), avoid bare `div`/`span` type selectors because
    // Kobo's WebKit engine injects its own wrapper `div`/`span` elements at runtime.
    format!(
        "@page {{ margin: 0; padding: 0; }}\n\
         html, body {{\n\
           display: block;\n\
           margin: 0;\n\
           padding: 0;\n\
           width: {width}px;\n\
           height: {height}px;\n\
           overflow: hidden;\n\
         }}\n\
         div.okuu-page {{\n\
           margin: 0;\n\
           padding: 0;\n\
           width: {width}px;\n\
           height: {height}px;\n\
           text-align: center;\n\
         }}\n\
         img.okuu-img {{\n\
           display: block;\n\
           margin: 0;\n\
           padding: 0;\n\
           width: {width}px;\n\
           height: {height}px;\n\
         }}\n"
    )
}

fn build_page_xhtml(page_num: usize, lang: &str, img_ext: &str, width: u32, height: u32) -> String {
    // Per Kobo `epub-spec` ("Image-Based FXL Reader") and KCC (`comic2ebook.py`), Fixed-Layout
    // image pages must not wrap `<img>` inside `<span class="koboSpan">`, which is intended for
    // reflowable text sentences and can interfere with FXL double-tap/pinch zoom targets.
    let safe_lang = escape_xml(if lang.trim().is_empty() { "en" } else { lang });
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE html>\n\
         <html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" xml:lang=\"{safe_lang}\">\n\
         <head>\n\
           <meta charset=\"UTF-8\"/>\n\
           <title>Page {page_num}</title>\n\
           <meta name=\"viewport\" content=\"width={width}, height={height}\"/>\n\
           <link rel=\"stylesheet\" type=\"text/css\" href=\"../styles/manga.css\"/>\n\
         </head>\n\
         <body>\n\
           <div class=\"okuu-page\"><img class=\"okuu-img\" src=\"../images/page-{page_num:04}.{img_ext}\" alt=\"Page {page_num}\" width=\"{width}\" height=\"{height}\"/></div>\n\
         </body>\n\
         </html>\n"
    )
}

fn build_nav_xhtml(
    metadata: &BookMetadata,
    chapters: &[ChapterMarker],
    total_pages: usize,
) -> String {
    let safe_lang = escape_xml(if metadata.language.trim().is_empty() {
        "en"
    } else {
        &metadata.language
    });
    let safe_title = escape_xml(&metadata.title);

    let mut toc_items = String::new();
    for ch in chapters {
        let page_num = ch
            .start_output_page
            .saturating_add(1)
            .clamp(1, total_pages.max(1));
        let label = escape_xml(&ch.title);
        toc_items.push_str(&format!(
            "        <li><a href=\"text/page-{page_num:04}.xhtml\">{label}</a></li>\n"
        ));
    }

    // Per Kobo `epub-spec` ("EPUB3 TOCs"), omit `<nav epub:type="landmarks">` (which Kobo surfaces
    // as extra TOC entries) and provide `page-list` alongside `toc` (matching KCC).
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE html>\n\
         <html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" xml:lang=\"{safe_lang}\">\n\
         <head>\n\
           <meta charset=\"UTF-8\"/>\n\
           <title>{safe_title}</title>\n\
         </head>\n\
         <body>\n\
           <nav epub:type=\"toc\" id=\"toc\">\n\
             <h1>{safe_title}</h1>\n\
             <ol>\n\
         {toc_items}\
             </ol>\n\
           </nav>\n\
           <nav epub:type=\"page-list\" hidden=\"hidden\">\n\
             <ol>\n\
         {toc_items}\
             </ol>\n\
           </nav>\n\
         </body>\n\
         </html>\n"
    )
}

fn build_toc_ncx(
    book_uuid: &str,
    metadata: &BookMetadata,
    chapters: &[ChapterMarker],
    total_pages: usize,
) -> String {
    let safe_title = escape_xml(&metadata.title);
    let mut nav_points = String::new();
    for (i, ch) in chapters.iter().enumerate() {
        let order = i + 1;
        let page_num = ch
            .start_output_page
            .saturating_add(1)
            .clamp(1, total_pages.max(1));
        let label = escape_xml(&ch.title);
        nav_points.push_str(&format!(
            "    <navPoint id=\"navpoint-{order}\" playOrder=\"{order}\">\n\
                   <navLabel><text>{label}</text></navLabel>\n\
                   <content src=\"text/page-{page_num:04}.xhtml\"/>\n\
                 </navPoint>\n"
        ));
    }

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">\n\
           <head>\n\
             <meta name=\"dtb:uid\" content=\"urn:uuid:{book_uuid}\"/>\n\
             <meta name=\"dtb:depth\" content=\"1\"/>\n\
             <meta name=\"dtb:totalPageCount\" content=\"0\"/>\n\
             <meta name=\"dtb:maxPageNumber\" content=\"0\"/>\n\
           </head>\n\
           <docTitle><text>{safe_title}</text></docTitle>\n\
           <navMap>\n\
         {nav_points}\
           </navMap>\n\
         </ncx>\n"
    )
}

fn build_content_opf(
    book_uuid: &str,
    metadata: &BookMetadata,
    options: &ConversionOptions,
    pages: &[ManifestPage],
) -> String {
    let safe_title = escape_xml(&metadata.title);
    let safe_lang = escape_xml(if metadata.language.trim().is_empty() {
        "en"
    } else {
        &metadata.language
    });

    let mut creators_xml = String::new();
    if metadata.authors.is_empty() {
        creators_xml.push_str("    <dc:creator>Unknown</dc:creator>\n");
    } else {
        for (i, author) in metadata.authors.iter().enumerate() {
            let safe_author = escape_xml(author);
            let id = i + 1;
            creators_xml.push_str(&format!(
                "    <dc:creator id=\"creator-{id}\">{safe_author}</dc:creator>\n"
            ));
        }
    }

    let description_xml = metadata
        .description
        .as_deref()
        .filter(|d| !d.trim().is_empty())
        .map(|d| format!("    <dc:description>{}</dc:description>\n", escape_xml(d)))
        .unwrap_or_default();

    // Emit both EPUB 3 `belongs-to-collection` and `calibre:series` from the same source
    // values so NickelSeries and Calibre never disagree.
    let mut series_xml = String::new();
    if let Some(series_raw) = metadata
        .series
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let safe_series = escape_xml(series_raw);
        let idx_val = metadata.series_index.unwrap_or(1.0);
        let formatted_idx = format_series_index(idx_val);
        let calibre_idx = format!("{idx_val:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string();
        let calibre_float = if calibre_idx.contains('.') {
            calibre_idx
        } else {
            format!("{calibre_idx}.0")
        };

        series_xml.push_str(&format!(
            "    <meta property=\"belongs-to-collection\" id=\"series-collection\">{safe_series}</meta>\n\
                 <meta refines=\"#series-collection\" property=\"collection-type\">series</meta>\n\
                 <meta refines=\"#series-collection\" property=\"group-position\">{formatted_idx}</meta>\n\
                 <meta name=\"calibre:series\" content=\"{safe_series}\"/>\n\
                 <meta name=\"calibre:series_index\" content=\"{calibre_float}\"/>\n"
        ));
    }

    let mut manifest_items = String::new();
    manifest_items.push_str(
        "    <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n\
             <item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n\
             <item id=\"css\" href=\"styles/manga.css\" media-type=\"text/css\"/>\n",
    );

    let mut spine_items = String::new();
    let rtl = options.reading_direction == okuu_core::ReadingDirection::Rtl;

    let spine_props = compute_spine_spread_properties(pages, rtl);

    for (idx, page) in pages.iter().enumerate() {
        let num = idx + 1;
        let cover_prop = if idx == 0 {
            " properties=\"cover-image\""
        } else {
            ""
        };
        manifest_items.push_str(&format!(
            "    <item id=\"img-{num:04}\" href=\"images/page-{num:04}.{ext}\" media-type=\"{mt}\"{cover_prop}/>\n\
                 <item id=\"page-{num:04}\" href=\"text/page-{num:04}.xhtml\" media-type=\"application/xhtml+xml\"/>\n",
            ext = page.file_ext,
            mt = page.media_type,
        ));

        let spread_prop = spine_props[idx];
        spine_items.push_str(&format!(
            "    <itemref idref=\"page-{num:04}\" properties=\"{spread_prop}\"/>\n"
        ));
    }

    // Use `rendition:spread = landscape` (per Kobo `epub-spec` "Synthetic Spreads" and KCC):
    // displays 1 full-screen page in Portrait (Kobo Clara BW default) while pairing facing halves
    // cleanly if a reader rotates a Libra/Sage into Landscape.
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"book-id\" prefix=\"rendition: http://www.idpf.org/vocab/rendition/# calibre: https://calibre-ebook.com\">\n\
           <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n\
             <dc:identifier id=\"book-id\">urn:uuid:{book_uuid}</dc:identifier>\n\
             <dc:title>{safe_title}</dc:title>\n\
             <dc:language>{safe_lang}</dc:language>\n\
         {creators_xml}\
         {description_xml}\
             <meta property=\"dcterms:modified\">2026-11-27T00:00:00Z</meta>\n\
             <meta property=\"rendition:layout\">pre-paginated</meta>\n\
             <meta property=\"rendition:orientation\">auto</meta>\n\
             <meta property=\"rendition:spread\">landscape</meta>\n\
             <meta name=\"cover\" content=\"img-0001\"/>\n\
         {series_xml}\
           </metadata>\n\
           <manifest>\n\
         {manifest_items}\
           </manifest>\n\
           <spine toc=\"ncx\" page-progression-direction=\"{dir}\">\n\
         {spine_items}\
           </spine>\n\
         </package>\n",
        dir = options.reading_direction.as_opf_str(),
    )
}

/// Assigns `rendition:page-spread-center`, `rendition:page-spread-right`, and `rendition:page-spread-left`
/// across spine items (matching KCC's backward-aligned spread algorithm and Kobo's `epub-spec` cover rule)
/// so split double-page spreads always pair together in landscape mode and covers stand alone.
fn compute_spine_spread_properties(pages: &[ManifestPage], rtl: bool) -> Vec<&'static str> {
    let mut props = Vec::with_capacity(pages.len());
    let first_flowing = if rtl {
        "rendition:page-spread-right"
    } else {
        "rendition:page-spread-left"
    };
    let mut next_side = first_flowing;

    for page in pages {
        match page.spread_hint {
            PageSpreadHint::Center => {
                props.push("rendition:page-spread-center");
                next_side = first_flowing;
            }
            PageSpreadHint::SpreadRight => {
                props.push("rendition:page-spread-right");
                next_side = "rendition:page-spread-left";
            }
            PageSpreadHint::SpreadLeft => {
                props.push("rendition:page-spread-left");
                next_side = "rendition:page-spread-right";
            }
            PageSpreadHint::Auto => {
                props.push(next_side);
                next_side = if next_side == "rendition:page-spread-right" {
                    "rendition:page-spread-left"
                } else {
                    "rendition:page-spread-right"
                };
            }
        }
    }

    // Walk backward from any explicit split spread (`SpreadRight` / `SpreadLeft`) up to the
    // nearest preceding `Center` boundary so an odd number of single pages before a double-page
    // spread never shifts the spread onto opposite landscape turns (KCC backward-pass fix).
    let mut anchored_prev: Option<&'static str> = None;
    for i in (0..pages.len()).rev() {
        match pages[i].spread_hint {
            PageSpreadHint::Center => {
                anchored_prev = None;
            }
            PageSpreadHint::SpreadRight => {
                anchored_prev = Some("rendition:page-spread-left");
            }
            PageSpreadHint::SpreadLeft => {
                anchored_prev = Some("rendition:page-spread-right");
            }
            PageSpreadHint::Auto => {
                if let Some(side) = anchored_prev {
                    props[i] = side;
                    anchored_prev = Some(if side == "rendition:page-spread-right" {
                        "rendition:page-spread-left"
                    } else {
                        "rendition:page-spread-right"
                    });
                }
            }
        }
    }

    props
}

fn format_series_index(val: f64) -> String {
    if (val - val.round()).abs() < 1e-6 {
        format!("{}", val.round() as i64)
    } else {
        format!("{val:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;
    use std::fs;
    use std::io::Read;

    fn digest(path: &Path) -> String {
        format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
    }

    fn readable(path: &Path) -> bool {
        let mut zip = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
        let mut opf = String::new();
        zip.by_name("OEBPS/content.opf")
            .unwrap()
            .read_to_string(&mut opf)
            .unwrap();
        opf.contains("Previous export")
    }

    #[test]
    fn an_interrupted_replacement_leaves_the_previous_export_readable() {
        let temp = tempfile::tempdir().unwrap();
        let pages = temp.path().join("pages");
        fs::create_dir(&pages).unwrap();
        image::RgbImage::from_pixel(48, 72, image::Rgb([90; 3]))
            .save(pages.join("1.png"))
            .unwrap();
        let output = temp.path().join("book.kepub.epub");
        let metadata = BookMetadata::from_title("Previous export");
        crate::convert_to_kepub(&pages, &output, &metadata, &ConversionOptions::default()).unwrap();
        let before = digest(&output);

        // Part of a new ZIP is written before the export stops.
        let new = fs::read(&output).unwrap();
        let stopped = publish(&output, |file| {
            file.write_all(&new[..new.len() / 2])?;
            Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "stopped").into())
        });
        assert!(stopped.is_err());
        assert_eq!(digest(&output), before);
        assert!(readable(&output));
        let mut left: Vec<_> = fs::read_dir(temp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(left, ["book.kepub.epub", "pages"]);

        // A completed export replaces the previous one in a single rename.
        let renamed = BookMetadata::from_title("Replacement");
        crate::convert_to_kepub(&pages, &output, &renamed, &ConversionOptions::default()).unwrap();
        assert_ne!(digest(&output), before);
        assert!(!readable(&output));
    }
}
