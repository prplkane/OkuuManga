use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use okuu_converter::{ChapterSourceInput, convert_chapters_to_kepub};
use okuu_core::{
    BookMetadata, CacheLookupKey, ConversionOptions, LibraryDb, ReadingDirection, SourceItemInput,
    compute_cache_key, compute_source_fingerprint,
};
use okuu_metadata::{
    MatchProposal, PackingItem, evaluate_match_proposal, parse_anilist_search_json,
    parse_manga_filename, parse_mangadex_aggregate_json, parse_mangadex_search_json,
    plan_series_volumes, read_comic_info_from_path,
};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("okuu-p2-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_sample_cbz(path: &Path, rgb: [u8; 3], comic_info_xml: Option<&str>) {
    let mut img = RgbImage::from_pixel(500, 700, Rgb(rgb));
    for x in 80..420 {
        img.put_pixel(x, 120, Rgb([20, 20, 20]));
    }
    let mut png_bytes = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .unwrap();

    let mut zw = ZipWriter::new(File::create(path).unwrap());
    let opts = SimpleFileOptions::default();
    if let Some(xml) = comic_info_xml {
        zw.start_file("ComicInfo.xml", opts).unwrap();
        zw.write_all(xml.as_bytes()).unwrap();
    }
    zw.start_file("001.png", opts).unwrap();
    zw.write_all(&png_bytes).unwrap();
    zw.finish().unwrap();
}

#[test]
fn reimport_preserves_user_locked_assignments_editions_extras_and_relocates_moved_folder() {
    let tmp = TempDirGuard::new("reimport-relocate");
    let db_path = tmp.path().join("library.sqlite");
    let dir_a = tmp.path().join("Downloads_A");
    fs::create_dir_all(&dir_a).unwrap();

    let files = [
        ("[ScanA] Frieren_c001.cbz", [230, 230, 230]),
        ("[ScanA] Frieren_c002.cbz", [210, 210, 210]),
        ("[ScanB] Frieren_c002 (v2).cbz", [195, 195, 195]), // duplicate Ch. 2 edition
        ("[ScanA] Frieren_c002.5_extra.cbz", [180, 180, 180]), // .5 extra chapter
    ];
    for (name, color) in files {
        write_sample_cbz(&dir_a.join(name), color, None);
    }

    let import_folder = |db: &LibraryDb, folder: &Path| -> String {
        let mut series_id = String::new();
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let raw_name = path.file_name().unwrap().to_string_lossy().into_owned();
            let parsed = parse_manga_filename(&raw_name, None);
            let series = db
                .ensure_series_by_title(&parsed.clean_title, ReadingDirection::Rtl)
                .unwrap();
            series_id = series.id.clone();

            let fp = compute_source_fingerprint(&path).unwrap();
            let proposed_vol = parsed
                .volume
                .map(|v| format!("vol:{v}"))
                .unwrap_or_else(|| "batch:1".to_string());
            let proposed_order = parsed.chapter.unwrap_or(999.0);

            db.upsert_source_item(
                &series.id,
                &SourceItemInput {
                    source_path: path.to_string_lossy().into_owned(),
                    source_fingerprint: fp,
                    raw_name,
                    scan_group: parsed.scan_group,
                    language: parsed.language.unwrap_or_else(|| "en".to_string()),
                    detected_chapter: parsed.chapter,
                    detected_volume: parsed.volume,
                    proposed_volume_key: proposed_vol,
                    proposed_sort_order: proposed_order,
                },
            )
            .unwrap();
        }
        series_id
    };

    // Import, inspect the duplicate Ch. 2 warning and lock Ch. 2.5 to `vol:2`.
    let series_id = {
        let db = LibraryDb::open(&db_path).unwrap();
        let sid = import_folder(&db, &dir_a);
        let stored = db.list_source_items_for_series(&sid).unwrap();
        assert_eq!(stored.len(), 4);

        let pack_inputs: Vec<PackingItem> = stored
            .iter()
            .map(|s| PackingItem {
                id: s.id.clone(),
                raw_name: s.raw_name.clone(),
                scan_group: s.scan_group.clone(),
                language: s.language.clone(),
                detected_chapter: s.detected_chapter,
                detected_volume: s.detected_volume,
                assigned_volume_key: Some(s.assigned_volume_key.clone()),
                sort_order: Some(s.sort_order),
                user_locked: s.user_locked,
            })
            .collect();

        let planned = plan_series_volumes("Frieren", 10, None, &pack_inputs);
        assert_eq!(planned.len(), 1);
        // Both Ch. 2 editions are flagged as uncertain placements.
        let uncertain_count = planned[0]
            .chapters
            .iter()
            .filter(|c| c.uncertain_placement)
            .count();
        assert_eq!(uncertain_count, 2);

        // The reader moves Ch. 2.5 to `vol:2` and confirms the series metadata.
        let extra = stored
            .iter()
            .find(|s| s.detected_chapter == Some(2.5))
            .unwrap();
        db.lock_source_item_assignment(&extra.id, "vol:2", 2.5)
            .unwrap();
        db.apply_confirmed_metadata(
            &sid,
            okuu_core::library::SeriesMetadata {
                title: "Frieren: Beyond Journey's End",
                authors: &["Yamada Kanehito".to_string(), "Abe Tsukasa".to_string()],
                synopsis: Some("Elf mage journey."),
                reading_direction: Some(ReadingDirection::Rtl),
                anilist_id: Some(118586),
                mangadex_id: None,
            },
        )
        .unwrap();
        sid
    };

    // Reopen the database and import the same folder again. The confirmed metadata and the locked Ch. 2.5 survive.
    {
        let db = LibraryDb::open(&db_path).unwrap();
        let _ = import_folder(&db, &dir_a);

        let series = db.get_series(&series_id).unwrap();
        assert_eq!(series.title, "Frieren: Beyond Journey's End");
        assert!(series.metadata_confirmed);

        let stored = db.list_source_items_for_series(&series_id).unwrap();
        assert_eq!(stored.len(), 4);
        let extra = stored
            .iter()
            .find(|s| s.detected_chapter == Some(2.5))
            .unwrap();
        assert!(extra.user_locked);
        assert_eq!(extra.assigned_volume_key, "vol:2");
    }

    // Move the folder on disk. `refresh_missing_sources` marks four items missing and `relocate_sources_prefix` restores them.
    let dir_b = tmp.path().join("Moved_Archive_B");
    fs::rename(&dir_a, &dir_b).unwrap();
    {
        let db = LibraryDb::open(&db_path).unwrap();
        assert_eq!(db.refresh_missing_sources().unwrap(), 4);
        let relocated = db.relocate_sources_prefix(&dir_a, &dir_b).unwrap();
        assert_eq!(relocated, 4);
        assert_eq!(db.refresh_missing_sources().unwrap(), 0);
    }
}

#[test]
fn multi_device_cache_separates_clara_vs_libra_and_packs_multi_chapter_toc() {
    let tmp = TempDirGuard::new("multi-cache");
    let db = LibraryDb::open_in_memory().unwrap();

    let ch1_path = tmp.path().join("Ch_001.cbz");
    let ch2_path = tmp.path().join("Ch_002.cbz");
    let comic_xml =
        "<ComicInfo><Series>Dungeon Meshi</Series><Volume>1</Volume><Number>1</Number></ComicInfo>";
    write_sample_cbz(&ch1_path, [240, 80, 60], Some(comic_xml));
    write_sample_cbz(&ch2_path, [200, 200, 200], None);

    let parsed_xml = read_comic_info_from_path(&ch1_path).unwrap();
    assert_eq!(parsed_xml.series.as_deref(), Some("Dungeon Meshi"));
    assert_eq!(parsed_xml.volume, Some(1));

    let series = db
        .ensure_series_by_title("Dungeon Meshi", ReadingDirection::Rtl)
        .unwrap();
    let vols = db
        .sync_packed_volumes(
            &series.id,
            &[(
                "vol:1".to_string(),
                "Dungeon Meshi - Vol. 01".to_string(),
                1.0,
            )],
        )
        .unwrap();
    let vol_id = &vols[0].id;

    let fps = vec![
        compute_source_fingerprint(&ch1_path).unwrap(),
        compute_source_fingerprint(&ch2_path).unwrap(),
    ];
    let mut meta = BookMetadata::from_title("Dungeon Meshi - Vol. 01");
    meta.series = Some("Dungeon Meshi".to_string());
    meta.series_index = Some(1.0);

    let sources = vec![
        ChapterSourceInput {
            chapter_title: "Chapter 1".to_string(),
            path: ch1_path.clone(),
        },
        ChapterSourceInput {
            chapter_title: "Chapter 2".to_string(),
            path: ch2_path.clone(),
        },
    ];

    // Build for Kobo Clara BW (`1072x1448`, monochrome)
    let clara_opts = ConversionOptions {
        profile_id: "clara-bw".to_string(),
        ..ConversionOptions::default()
    };
    let clara_key = compute_cache_key(&CacheLookupKey {
        source_fingerprints: &fps,
        profile_id: "clara-bw",
        options: &clara_opts,
        metadata: &meta,
    });
    let clara_out = tmp.path().join(format!("{clara_key}.kepub.epub"));
    let r_clara = convert_chapters_to_kepub(&sources, &clara_out, &meta, &clara_opts).unwrap();
    assert_eq!(r_clara.chapters_count, 2);
    assert_eq!(r_clara.color_pages_preserved, 0);
    db.put_cached_conversion(
        &clara_key,
        vol_id,
        "clara-bw",
        &clara_out,
        r_clara.output_bytes,
        r_clara.output_pages,
    )
    .unwrap();

    // Kobo Libra Colour (`1264x1680`, Kaleido 3) gets its own cache key and keeps the color cover.
    let libra_opts = ConversionOptions {
        profile_id: "libra-colour".to_string(),
        ..ConversionOptions::default()
    };
    let libra_key = compute_cache_key(&CacheLookupKey {
        source_fingerprints: &fps,
        profile_id: "libra-colour",
        options: &libra_opts,
        metadata: &meta,
    });
    assert_ne!(clara_key, libra_key);

    let libra_out = tmp.path().join(format!("{libra_key}.kepub.epub"));
    let r_libra = convert_chapters_to_kepub(&sources, &libra_out, &meta, &libra_opts).unwrap();
    assert_eq!(
        (r_libra.viewport_width, r_libra.viewport_height),
        (1264, 1680)
    );
    assert_eq!(r_libra.color_pages_preserved, 1);
    db.put_cached_conversion(
        &libra_key,
        vol_id,
        "libra-colour",
        &libra_out,
        r_libra.output_bytes,
        r_libra.output_pages,
    )
    .unwrap();

    // Both cached outputs coexist. Toggling `auto_crop` invalidates only that combination of settings.
    assert!(
        db.get_valid_cached_conversion(&clara_key)
            .unwrap()
            .is_some()
    );
    assert!(
        db.get_valid_cached_conversion(&libra_key)
            .unwrap()
            .is_some()
    );

    let mut uncropped_clara = clara_opts.clone();
    uncropped_clara.auto_crop = false;
    let uncropped_key = compute_cache_key(&CacheLookupKey {
        source_fingerprints: &fps,
        profile_id: "clara-bw",
        options: &uncropped_clara,
        metadata: &meta,
    });
    assert_ne!(clara_key, uncropped_key);
    assert!(
        db.get_valid_cached_conversion(&uncropped_key)
            .unwrap()
            .is_none()
    );

    // The packed KEPUB's `nav.xhtml` links Chapter 1 to `page-0001` and Chapter 2 to `page-0002`.
    let mut za = ZipArchive::new(File::open(&clara_out).unwrap()).unwrap();
    let mut nav = String::new();
    za.by_name("OEBPS/nav.xhtml")
        .unwrap()
        .read_to_string(&mut nav)
        .unwrap();
    assert!(nav.contains("href=\"text/page-0001.xhtml\">Chapter 1</a>"));
    assert!(nav.contains("href=\"text/page-0002.xhtml\">Chapter 2</a>"));
}

#[test]
fn offline_recorded_api_fixtures_enforce_confirmation_filter_novels_and_map_aggregate_volumes() {
    // The recorded AniList response includes a NOVEL to filter out, a Korean manhwa (`KR` -> `LTR`)
    // and two close sequel or spin-off matches that need confirmation.
    let anilist_fixture = r#"{
      "data": {
        "Page": {
          "media": [
            {
              "id": 1001,
              "format": "NOVEL",
              "countryOfOrigin": "JP",
              "volumes": 14,
              "chapters": null,
              "description": "Light novel version.",
              "title": { "english": "Solo Leveling", "romaji": "Ore dake Level Up na Ken", "native": null },
              "coverImage": { "extraLarge": "https://example.test/novel.jpg" },
              "staff": { "nodes": [{ "name": { "full": "Chugong" } }] }
            },
            {
              "id": 1002,
              "format": "MANGA",
              "countryOfOrigin": "KR",
              "volumes": 11,
              "chapters": 200,
              "description": "<i>Hunter</i> Jinwoo awakens.<br>Plain text check.",
              "title": { "english": "Solo Leveling", "romaji": "Na Honjaman Level Up", "native": "나 혼자만 레벨업" },
              "coverImage": { "extraLarge": "https://example.test/manhwa.jpg" },
              "staff": { "nodes": [{ "name": { "full": "DUBU" } }] }
            },
            {
              "id": 1003,
              "format": "MANGA",
              "countryOfOrigin": "KR",
              "volumes": null,
              "chapters": 45,
              "description": "Sequel series.",
              "title": { "english": "Solo Leveling: Ragnarok", "romaji": null, "native": null },
              "coverImage": { "extraLarge": "https://example.test/ragnarok.jpg" },
              "staff": { "nodes": [] }
            }
          ]
        }
      }
    }"#;

    let candidates = parse_anilist_search_json(anilist_fixture, "Solo Leveling").unwrap();
    assert_eq!(candidates.len(), 2, "NOVEL format must be excluded");
    assert_eq!(candidates[0].external_id, "1002");
    assert_eq!(candidates[0].suggested_direction, ReadingDirection::Ltr);
    assert_eq!(
        candidates[0].synopsis.as_deref(),
        Some("Hunter Jinwoo awakens. Plain text check.")
    );

    // Exact match `1.0` vs sequel `0.66` (>= 0.12 margin) -> HighConfidence;
    // whereas fuzzy query `"Solo"` (`0.50` vs `0.33`) -> NeedsConfirmation.
    assert!(matches!(
        evaluate_match_proposal(candidates.clone()),
        MatchProposal::HighConfidence(_)
    ));
    let fuzzy_candidates = parse_anilist_search_json(anilist_fixture, "Solo").unwrap();
    assert!(matches!(
        evaluate_match_proposal(fuzzy_candidates),
        MatchProposal::NeedsConfirmation(_)
    ));

    // The recorded MangaDex search and `/aggregate` response has exact volume boundaries and an uncollected `"none"` group.
    let md_search_fixture = r#"{
      "data": [
        {
          "id": "b0b721ff-c388-4486-aa0f-c2b0bb321512",
          "attributes": {
            "originalLanguage": "ja",
            "title": { "en": "Frieren: Beyond Journey's End", "ja-ro": "Sousou no Frieren" },
            "description": { "en": "After the party defeated the Demon King..." }
          },
          "relationships": [
            { "type": "author", "attributes": { "name": "Yamada Kanehito" } },
            { "type": "cover_art", "attributes": { "fileName": "cover01.jpg" } }
          ]
        }
      ]
    }"#;
    let md_cands = parse_mangadex_search_json(md_search_fixture, "Sousou no Frieren").unwrap();
    assert_eq!(md_cands.len(), 1);
    assert_eq!(md_cands[0].confidence_score, 1.0);
    assert!(
        md_cands[0]
            .cover_url
            .as_deref()
            .unwrap()
            .contains("cover01.jpg.512.jpg")
    );

    let md_aggregate_fixture = r#"{
      "result": "ok",
      "volumes": {
        "1": {
          "volume": "1",
          "count": 2,
          "chapters": {
            "1": { "chapter": "1", "id": "c1" },
            "2": { "chapter": "2", "id": "c2" }
          }
        },
        "2": {
          "volume": "2",
          "count": 1,
          "chapters": {
            "3": { "chapter": "3", "id": "c3" }
          }
        },
        "none": {
          "volume": "none",
          "count": 1,
          "chapters": {
            "99": { "chapter": "99", "id": "c99" }
          }
        }
      }
    }"#;

    let boundary_map = parse_mangadex_aggregate_json(md_aggregate_fixture).unwrap();
    let items = vec![
        PackingItem {
            id: "i1".to_string(),
            raw_name: "c001.cbz".to_string(),
            scan_group: None,
            language: "en".to_string(),
            detected_chapter: Some(1.0),
            detected_volume: None,
            assigned_volume_key: None,
            sort_order: None,
            user_locked: false,
        },
        PackingItem {
            id: "i25".to_string(),
            raw_name: "c002.5.cbz".to_string(),
            scan_group: None,
            language: "en".to_string(),
            detected_chapter: Some(2.5), // fractional extra inferred onto Vol. 1
            detected_volume: None,
            assigned_volume_key: None,
            sort_order: None,
            user_locked: false,
        },
        PackingItem {
            id: "i3".to_string(),
            raw_name: "c003.cbz".to_string(),
            scan_group: None,
            language: "en".to_string(),
            detected_chapter: Some(3.0),
            detected_volume: None,
            assigned_volume_key: None,
            sort_order: None,
            user_locked: false,
        },
    ];

    let planned = plan_series_volumes("Frieren", 10, Some(&boundary_map), &items);
    assert_eq!(planned.len(), 2);
    assert_eq!(planned[0].volume_key, "vol:1");
    assert_eq!(planned[0].chapters.len(), 2);
    assert!(
        planned[0].chapters[1].uncertain_placement,
        "inferred .5 extra should be flagged for glance review"
    );
    assert_eq!(planned[1].volume_key, "vol:2");
}
