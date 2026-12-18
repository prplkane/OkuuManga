mod downloads;
mod kobo;
mod reader;

use std::env;
use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use okuu_converter::convert_to_kepub;
use okuu_core::{
    BookMetadata, ConversionOptions, KepubExtension, KoboModelProfile, LibraryDb, LibraryError,
    ReadingDirection, SpreadMode,
};
use okuu_metadata::library::{
    LibraryPlan, ReplacedArchiveChoice, archive_at_path, register_source, resolve_replaced_archive,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" || args[0] == "help" {
        print_usage();
        return ExitCode::SUCCESS;
    }

    let result = match args[0].as_str() {
        "profiles" => cmd_profiles(),
        "kobo" => kobo::run(&args[1..]),
        "reader" => reader::run(&args[1..]),
        "download" => downloads::run(&args[1..]),
        "convert" => cmd_convert(&args[1..]),
        "scan-folder" => cmd_scan_folder(&args[1..]),
        "replaced-archive" => cmd_replaced_archive(&args[1..]),
        "pack-series" => cmd_pack_series(&args[1..]),
        "hardware-fixture" => cmd_hardware_fixture(&args[1..]),
        "bench" => cmd_bench(&args[1..]),
        other => Err(format!(
            "Unknown subcommand '{other}'. Run `okuu --help` for usage."
        )),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!(
        "OkuuManga CLI\n\
         \n\
         USAGE:\n\
           okuu profiles\n\
           okuu download catalog <OPDS feed URL> [--db <path>]\n\
           okuu download add mangadex <chapter UUID> | opds <feed URL> <entry ID> | archive <CBZ URL> [--title <name>] [--db <path>]\n\
           okuu download list | run [--wait] | retry <job ID> | credits <job ID> | replace-link <job ID> <CBZ URL> [--db <path>]\n\
           okuu reader devices|catalog|check-pages|apply|copy [--mount <books folder>] [--db <path>] [--review <token>] [--file <book>]\n\
           okuu reader collections|collection-preview|collection-apply [--draft <json file>] [--review <token>]\n\
           okuu reader author-preview|author-apply --book <id> [--author <name>] [--review <token>]\n\
           okuu reader series-author-preview|series-author-apply --book <id> --author <name> --author-review <token> [--review <token>]\n\
           okuu reader eject [--mount <removable reader>]\n\
             All reader actions accept --mount <path> and --db <library.sqlite>.\n\
           okuu kobo devices|status|preview|apply|repair|restore [--device <id> | --mount <dir>]\n\
             [--db <path>] [--cache-dir <dir>] [--volume <id> ...] [--remove-finished]\n\
             [--preview-id <token>] [--free-space-first] [--allow-newer-schema] [--profile <id>] [--fxl-ext]\n\
             [--no-crop] [--no-strip-slice]\n\
           okuu convert <input> -o <output> [options]\n\
           okuu scan-folder <folder> [--as-book] [--db <library.sqlite>]\n\
           okuu replaced-archive <archive> --update | --separate [--db <library.sqlite>]\n\
             After an archive is replaced by different pages, update its book or import it as another.\n\
           okuu pack-series <series_id> [--profile <id>] [--db <library.sqlite>] [--cache-dir <dir>]\n\
           okuu hardware-fixture [output_dir]\n\
           okuu bench [page_count]\n\
         \n\
         CONVERT OPTIONS:\n\
           -o, --output <path>       Output KEPUB path (default: archive stem or full folder name + .kepub.epub)\n\
           --profile <id>            Kobo profile ID (default: clara-bw)\n\
           --title <title>           Book display title\n\
           --series <name>           Series name for OPF collection & Calibre tags\n\
           --index <number>          Volume / series number (e.g. 1, 2.5)\n\
           --author <name>           Creator / mangaka name\n\
           --rtl | --ltr             Override ComicInfo direction (fallback: --rtl)\n\
           --spread <mode>           split | rotate | both | keep (default: split)\n\
           --fxl-ext                 Use .fxl.kepub.epub suffix instead of .kepub.epub\n\
           --no-crop                 Disable guarded margin auto-crop\n\
           --no-strip-slice          Disable automatic vertical webtoon strip slicing\n\
           --json                    Print structured JSON ConversionReport\n"
    );
}

fn cmd_profiles() -> Result<(), String> {
    println!(
        "{:<14}  {:<20}  {:>11}  {:>5}  {:<12}",
        "PROFILE ID", "MODEL", "VIEWPORT", "PPI", "COLOR MODE"
    );
    println!("{}", "-".repeat(70));
    for p in KoboModelProfile::all() {
        let default_tag = if p.id == KoboModelProfile::DEFAULT_ID {
            " *"
        } else {
            ""
        };
        let mode = match p.color_mode {
            okuu_core::ColorMode::Monochrome => "Monochrome",
            okuu_core::ColorMode::Kaleido3Color => "Kaleido 3",
        };
        println!(
            "{:<14}  {:<20}  {:>4}x{:<6}  {:>5}  {:<12}",
            format!("{}{default_tag}", p.id),
            p.display_name,
            p.width_px,
            p.height_px,
            p.ppi,
            mode
        );
    }
    Ok(())
}

fn cmd_convert(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err("Missing <input> archive or folder path.".to_string());
    }

    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut options = ConversionOptions::default();
    let mut title: Option<String> = None;
    let mut series: Option<String> = None;
    let mut series_index: Option<f64> = None;
    let mut authors: Vec<String> = Vec::new();
    let mut emit_json = false;
    let mut direction = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                i += 1;
                output = Some(PathBuf::from(
                    args.get(i).ok_or("Missing value for --output")?,
                ));
            }
            "--profile" => {
                i += 1;
                options.profile_id = args.get(i).ok_or("Missing value for --profile")?.clone();
            }
            "--title" => {
                i += 1;
                title = Some(args.get(i).ok_or("Missing value for --title")?.clone());
            }
            "--series" => {
                i += 1;
                series = Some(args.get(i).ok_or("Missing value for --series")?.clone());
            }
            "--index" => {
                i += 1;
                let raw = args.get(i).ok_or("Missing value for --index")?;
                series_index = Some(
                    raw.parse::<f64>()
                        .map_err(|_| format!("Invalid series index '{raw}'"))?,
                );
            }
            "--author" => {
                i += 1;
                authors.push(args.get(i).ok_or("Missing value for --author")?.clone());
            }
            "--rtl" => direction = Some(ReadingDirection::Rtl),
            "--ltr" => direction = Some(ReadingDirection::Ltr),
            "--spread" => {
                i += 1;
                let m = args.get(i).ok_or("Missing value for --spread")?.as_str();
                options.spread_mode = match m {
                    "split" => SpreadMode::Split,
                    "rotate" => SpreadMode::Rotate,
                    "both" | "rotate_and_split" => SpreadMode::RotateAndSplit,
                    "keep" => SpreadMode::Keep,
                    _ => return Err(format!("Invalid --spread mode '{m}'")),
                };
            }
            "--fxl-ext" => options.extension = KepubExtension::FxlKepubEpub,
            "--no-crop" => options.auto_crop = false,
            "--no-strip-slice" => options.slice_long_strips = false,
            "--json" => emit_json = true,
            arg if arg.starts_with('-') => return Err(format!("Unknown flag '{arg}'")),
            positional => {
                if input.is_some() {
                    return Err(format!("Unexpected positional argument '{positional}'"));
                }
                input = Some(PathBuf::from(positional));
            }
        }
        i += 1;
    }

    let input_path = input.ok_or("Missing <input> path")?;
    let input_path = if input_path.is_dir() {
        std::path::absolute(input_path).map_err(|e| e.to_string())?
    } else {
        input_path
    };
    let stem = if input_path.is_dir() {
        input_path.file_name()
    } else {
        input_path.file_stem()
    }
    .and_then(|s| s.to_str())
    .unwrap_or("book");

    let out_path = output.unwrap_or_else(|| {
        let file_name = format!("{stem}{}", options.extension.suffix());
        input_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(file_name)
    });

    let embedded = okuu_metadata::read_comic_info_from_path(&input_path).unwrap_or_default();
    options.reading_direction = direction.or(embedded.reading_direction).unwrap_or_default();
    if authors.is_empty() {
        authors = okuu_metadata::author::author_names(embedded.authors.iter().map(String::as_str));
    }
    let meta = BookMetadata {
        title: title
            .or_else(|| okuu_metadata::library::standalone_book_title(&embedded))
            .unwrap_or_else(|| stem.to_owned()),
        series: series.or(embedded.series),
        series_index: series_index.or(embedded.volume.map(f64::from)),
        authors,
        language: embedded.language_iso.unwrap_or_else(|| "en".into()),
        description: embedded.summary,
    };

    let report =
        convert_to_kepub(&input_path, &out_path, &meta, &options).map_err(|e| e.to_string())?;

    if emit_json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    } else {
        println!(
            "Converted '{}' -> '{}'\n  Device:   {} ({}x{})\n  Pages:    {} source -> {} output ({} spreads, {} sliced strips, {} chapters)\n  Size:     {:.1} KiB in {} ms",
            input_path.display(),
            report.output_path,
            report.profile_name,
            report.viewport_width,
            report.viewport_height,
            report.source_pages,
            report.output_pages,
            report.spreads_processed,
            report.strips_sliced,
            report.chapters_count,
            report.output_bytes as f64 / 1024.0,
            report.elapsed_ms,
        );
    }
    Ok(())
}

/// Writes a labeled two-chapter test CBZ with a double-page spread and converts it to both
/// KEPUB filename variants for the Kobo Clara BW (`1072x1448`).
fn cmd_hardware_fixture(args: &[String]) -> Result<(), String> {
    let out_dir = args
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("out/hardware-check"));
    fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;

    let cbz_path = out_dir.join("okuu-clara-bw-test-source.cbz");
    build_labeled_two_chapter_cbz(&cbz_path)?;

    let mut meta = BookMetadata::from_title("OkuuManga Clara BW Test - Vol. 01");
    meta.series = Some("OkuuManga Hardware Check".to_string());
    meta.series_index = Some(1.0);
    meta.authors = vec!["OkuuManga".to_string()];

    let std_path = out_dir.join("okuu-clara-bw-test.kepub.epub");
    let std_opts = ConversionOptions {
        profile_id: "clara-bw".to_string(),
        extension: KepubExtension::KepubEpub,
        ..ConversionOptions::default()
    };
    let r1 = convert_to_kepub(&cbz_path, &std_path, &meta, &std_opts).map_err(|e| e.to_string())?;

    let mut fxl_meta = meta.clone();
    fxl_meta.title = "OkuuManga Clara BW Test (FXL) - Vol. 01".to_string();
    fxl_meta.series_index = Some(2.0);
    let fxl_path = out_dir.join("okuu-clara-bw-test.fxl.kepub.epub");
    let fxl_opts = ConversionOptions {
        profile_id: "clara-bw".to_string(),
        extension: KepubExtension::FxlKepubEpub,
        ..ConversionOptions::default()
    };
    let r2 =
        convert_to_kepub(&cbz_path, &fxl_path, &fxl_meta, &fxl_opts).map_err(|e| e.to_string())?;

    println!("Generated Kobo Clara BW (1072x1448) A/B sideload fixtures:");
    println!(
        "  1. {} ({} pages, {} chapters, {:.1} KiB)",
        r1.output_path,
        r1.output_pages,
        r1.chapters_count,
        r1.output_bytes as f64 / 1024.0
    );
    println!(
        "  2. {} ({} pages, {} chapters, {:.1} KiB)",
        r2.output_path,
        r2.output_pages,
        r2.chapters_count,
        r2.output_bytes as f64 / 1024.0
    );
    Ok(())
}

/// Runs a timed conversion of a synthetic N-page (default 200) 1400x2000 volume.
fn cmd_bench(args: &[String]) -> Result<(), String> {
    let page_count: usize = args
        .first()
        .map(|s| s.parse().map_err(|_| format!("Invalid page count '{s}'")))
        .transpose()?
        .unwrap_or(200);

    let bench_dir = tempfile::Builder::new()
        .prefix("okuu-bench-")
        .tempdir()
        .map_err(|e| e.to_string())?;

    let cbz_path = bench_dir.path().join("bench-source.cbz");
    let out_path = bench_dir.path().join("bench-out.kepub.epub");

    let page_a = encode_png(&draw_glyph_page(1400, 2000, [248, 248, 246], '1'));
    let page_b = encode_png(&draw_glyph_page(1400, 2000, [244, 244, 242], '2'));

    {
        let mut zw = ZipWriter::new(File::create(&cbz_path).map_err(|e| e.to_string())?);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for idx in 1..=page_count {
            zw.start_file(format!("page_{idx:04}.png"), opts)
                .map_err(|e| e.to_string())?;
            let buf = if idx % 2 == 1 { &page_a } else { &page_b };
            zw.write_all(buf).map_err(|e| e.to_string())?;
        }
        zw.finish().map_err(|e| e.to_string())?;
    }

    let meta = BookMetadata::from_title("Benchmark Volume");
    let opts = ConversionOptions::default();
    let report = convert_to_kepub(&cbz_path, &out_path, &meta, &opts).map_err(|e| e.to_string())?;

    let secs = (report.elapsed_ms.max(1) as f64) / 1000.0;
    println!(
        "Benchmark ({page_count} pages @ 1400x2000 -> {} {}x{}):\n  Elapsed:  {} ms ({:.1} pages/sec)\n  Output:   {:.2} MiB ({} pages)",
        report.profile_name,
        report.viewport_width,
        report.viewport_height,
        report.elapsed_ms,
        (page_count as f64) / secs,
        (report.output_bytes as f64) / (1024.0 * 1024.0),
        report.output_pages,
    );
    Ok(())
}

fn cmd_scan_folder(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err("Missing <folder> path to scan.".to_string());
    }
    let folder = PathBuf::from(&args[0]);
    let mut as_book = false;
    let mut db_path = PathBuf::from("out/library.sqlite");
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--as-book" => as_book = true,
            "--db" => {
                i += 1;
                db_path = PathBuf::from(args.get(i).ok_or("Missing value for --db")?);
            }
            flag => return Err(format!("Unknown option '{flag}'")),
        }
        i += 1;
    }

    let db = LibraryDb::open(&db_path).map_err(|e| e.to_string())?;
    let mut touched_series = Vec::new();
    let paths = if as_book {
        vec![folder]
    } else {
        okuu_metadata::batch::scan_folder(&folder).map_err(|e| e.to_string())?
    };
    for path in paths {
        let source = match register_source(&db, &path) {
            Ok(source) => source,
            Err(e @ LibraryError::ReplacedArchive { .. }) => {
                eprintln!(
                    "skipped: {e}\n  Run `okuu replaced-archive \"{}\" --update` or `--separate`.",
                    path.display()
                );
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        if !touched_series.contains(&source.series_id) {
            touched_series.push(source.series_id);
        }
    }

    for sid in touched_series {
        let (plan, _) = LibraryPlan::reconciled(&db, &sid).map_err(|e| e.to_string())?;
        let series = &plan.series;
        let items = &plan.sources;
        let planned = plan.volumes;
        println!(
            "Series '{}' [{}] ({} chapters -> {} packed volumes):",
            series.title,
            series.id,
            items.len(),
            planned.len()
        );
        for vol in &planned {
            println!(
                "  - {} [{}] ({} chapters)",
                vol.display_title,
                vol.volume_key,
                vol.chapters.len()
            );
        }
    }
    Ok(())
}

/// Name the command that settles a replaced archive.
fn library_error(error: &LibraryError) -> String {
    match error {
        LibraryError::ReplacedArchive { .. } => format!(
            "{error}\n  Run `okuu replaced-archive <archive> --update` or `--separate` with its path."
        ),
        other => other.to_string(),
    }
}

fn cmd_replaced_archive(args: &[String]) -> Result<(), String> {
    let mut archive = None;
    let mut choice = None;
    let mut db_path = PathBuf::from("out/library.sqlite");
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--update" => choice = Some(ReplacedArchiveChoice::UpdateBook),
            "--separate" => choice = Some(ReplacedArchiveChoice::SeparateBook),
            "--db" => {
                i += 1;
                db_path = PathBuf::from(args.get(i).ok_or("Missing value for --db")?);
            }
            flag if flag.starts_with('-') => return Err(format!("Unknown option '{flag}'")),
            path if archive.is_none() => archive = Some(PathBuf::from(path)),
            extra => return Err(format!("Unexpected argument '{extra}'")),
        }
        i += 1;
    }
    let archive = archive.ok_or("Missing <archive> path.")?;
    let choice = choice.ok_or("Choose --update or --separate.")?;
    let db = LibraryDb::open(&db_path).map_err(|e| e.to_string())?;
    let book = archive_at_path(&db, &archive).map_err(|e| e.to_string())?;
    let source = resolve_replaced_archive(&db, &book.id, choice).map_err(|e| e.to_string())?;
    let plan = LibraryPlan::load(&db, &source.series_id).map_err(|e| e.to_string())?;
    let volume = plan
        .volume_for_source(&source.id)
        .map_err(|e| e.to_string())?;
    match choice {
        ReplacedArchiveChoice::UpdateBook => println!(
            "Updated '{}' from the new pages. Its next transfer replaces the copy on each reader.",
            volume.display_title
        ),
        ReplacedArchiveChoice::SeparateBook => println!(
            "Imported '{}' [{}] as a separate book. The previous book is unchanged.",
            volume.display_title, plan.series.id
        ),
    }
    Ok(())
}

fn cmd_pack_series(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err("Missing <series_id>.".to_string());
    }
    let series_id = &args[0];
    let mut profile_id = "clara-bw".to_string();
    let mut db_path = PathBuf::from("out/library.sqlite");
    let mut cache_dir = PathBuf::from("out/cache");

    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--profile" => {
                i += 1;
                profile_id = args.get(i).ok_or("Missing value for --profile")?.clone();
            }
            "--db" => {
                i += 1;
                db_path = PathBuf::from(args.get(i).ok_or("Missing value for --db")?);
            }
            "--cache-dir" => {
                i += 1;
                cache_dir = PathBuf::from(args.get(i).ok_or("Missing value for --cache-dir")?);
            }
            flag => return Err(format!("Unknown option '{flag}'")),
        }
        i += 1;
    }

    let db = LibraryDb::open(&db_path).map_err(|e| e.to_string())?;
    let (plan, volumes) = LibraryPlan::reconciled(&db, series_id).map_err(|e| e.to_string())?;
    let options = ConversionOptions {
        profile_id,
        reading_direction: plan.series.reading_direction,
        auto_crop: plan.series.auto_crop,
        ..ConversionOptions::default()
    };
    for volume in volumes {
        let (report, hit) = plan
            .pack(&db, &volume, &cache_dir, &options)
            .map_err(|e| match e {
                okuu_metadata::library::PackError::Library(e) => library_error(&e),
                other => other.to_string(),
            })?;
        if hit {
            println!(
                "[CACHE HIT] {} -> {} ({} pages)",
                volume.display_title, report.output_path, report.output_pages
            );
        } else {
            println!(
                "[BUILT]     {} -> {} ({} pages, {} chapters in {} ms)",
                volume.display_title,
                report.output_path,
                report.output_pages,
                report.chapters_count,
                report.elapsed_ms
            );
        }
    }
    Ok(())
}

fn build_labeled_two_chapter_cbz(cbz_path: &Path) -> Result<(), String> {
    let mut zw = ZipWriter::new(File::create(cbz_path).map_err(|e| e.to_string())?);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);

    let cover = draw_glyph_page(1200, 1620, [220, 72, 54], 'C');
    let ch1_p1 = draw_glyph_page(1200, 1620, [250, 250, 248], '1');

    // L is on the left half and R on the right, so a right-to-left book shows R first.
    let left_half = draw_glyph_page(1200, 1620, [235, 235, 235], 'L');
    let right_half = draw_glyph_page(1200, 1620, [250, 250, 250], 'R');
    let mut spread = RgbImage::new(2400, 1620);
    image::imageops::replace(&mut spread, &left_half, 0, 0);
    image::imageops::replace(&mut spread, &right_half, 1200, 0);

    let ch2_p1 = draw_glyph_page(1200, 1620, [250, 250, 248], '2');
    let ch2_p2 = draw_glyph_page(1200, 1620, [245, 245, 242], '3');

    let items = [
        ("Chapter 1/01_cover.png", encode_png(&cover)),
        ("Chapter 1/02_page1.png", encode_png(&ch1_p1)),
        ("Chapter 1/03_spread.png", encode_png(&spread)),
        ("Chapter 2/01_page2.png", encode_png(&ch2_p1)),
        ("Chapter 2/02_page3.png", encode_png(&ch2_p2)),
    ];

    for (name, bytes) in items {
        zw.start_file(name, opts).map_err(|e| e.to_string())?;
        zw.write_all(&bytes).map_err(|e| e.to_string())?;
    }
    zw.finish().map_err(|e| e.to_string())?;
    Ok(())
}

fn encode_png(img: &RgbImage) -> Vec<u8> {
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img.clone())
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

/// Draws a test page with a panel border and a large 5x7 block glyph in the center.
fn draw_glyph_page(w: u32, h: u32, bg: [u8; 3], ch: char) -> RgbImage {
    let mut img = RgbImage::from_pixel(w, h, Rgb(bg));
    let margin_x = w / 12;
    let margin_y = h / 12;

    for t in 0..8 {
        for x in margin_x..(w - margin_x) {
            img.put_pixel(x, margin_y + t, Rgb([20, 20, 20]));
            img.put_pixel(x, h - margin_y - 1 - t, Rgb([20, 20, 20]));
        }
        for y in margin_y..(h - margin_y) {
            img.put_pixel(margin_x + t, y, Rgb([20, 20, 20]));
            img.put_pixel(w - margin_x - 1 - t, y, Rgb([20, 20, 20]));
        }
    }

    let bitmap: [&str; 7] = match ch {
        'C' => [
            " ### ", "#   #", "#    ", "#    ", "#    ", "#   #", " ### ",
        ],
        '1' => [
            "  #  ", " ##  ", "  #  ", "  #  ", "  #  ", "  #  ", " ### ",
        ],
        '2' => [
            " ### ", "#   #", "    #", "  ## ", " #   ", "#    ", "#####",
        ],
        '3' => [
            " ### ", "#   #", "    #", " ### ", "    #", "#   #", " ### ",
        ],
        'L' => [
            "#    ", "#    ", "#    ", "#    ", "#    ", "#    ", "#####",
        ],
        'R' => [
            "#### ", "#   #", "#   #", "#### ", "# #  ", "#  # ", "#   #",
        ],
        _ => [
            "#####", "#   #", "#   #", "#   #", "#   #", "#   #", "#####",
        ],
    };

    let cell = (w.min(h) / 14).max(8);
    let gw = cell * 5;
    let gh = cell * 7;
    let ox = (w - gw) / 2;
    let oy = (h - gh) / 2;

    for (row_idx, row_str) in bitmap.iter().enumerate() {
        for (col_idx, c) in row_str.chars().enumerate() {
            if c == '#' {
                for dy in 0..cell {
                    for dx in 0..cell {
                        img.put_pixel(
                            ox + (col_idx as u32) * cell + dx,
                            oy + (row_idx as u32) * cell + dy,
                            Rgb([18, 18, 18]),
                        );
                    }
                }
            }
        }
    }

    img
}
