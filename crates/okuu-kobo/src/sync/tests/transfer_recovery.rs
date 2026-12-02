use super::*;
use okuu_metadata::library::{ItemEdits, save_edits};

#[test]
fn first_sync_budgets_each_missing_directory_once() {
    let fixture = Fixture::new();
    let id = fixture.volume("New folders", 1, false);
    let manager = fixture.manager();
    let selection = select(&id);
    let first = manager.preview(&selection).unwrap();
    let book = &first.incoming[0];
    let cluster = fs2::allocation_granularity(manager.device.root()).unwrap();
    let payload = book.bytes.div_ceil(cluster) * cluster;
    let path = fixture.mount.join(&book.path);
    assert_eq!(first.staging_bytes, payload + 2 * cluster);
    let short = manager.build(&selection, payload).unwrap().preview;
    assert_eq!(short.remaining_shortfall_bytes, 2 * cluster);
    assert!(
        manager
            .apply_with(&selection, &short.token, false, payload, &mut |_| Ok(()))
            .is_err()
    );
    assert!(!fixture.mount.join("OkuuManga").exists());
    fs::create_dir(fixture.mount.join("OkuuManga")).unwrap();
    assert_eq!(
        manager
            .build(&selection, payload)
            .unwrap()
            .preview
            .shortfall_bytes,
        cluster
    );
    fs::create_dir(path.parent().unwrap()).unwrap();
    let fits = manager.build(&selection, payload).unwrap().preview;
    assert_eq!((fits.staging_bytes, fits.shortfall_bytes), (payload, 0));
    manager
        .apply_with(&selection, &fits.token, false, payload, &mut |_| Ok(()))
        .unwrap();
    drop(manager);
    assert_eq!(fixture.manager().status(false).unwrap().books.len(), 1);
    assert_eq!(fingerprint(&path).unwrap().1, book.bytes);
}

#[test]
fn changed_partial_is_preserved_after_the_conversion_cache_is_cleared() {
    let fixture = Fixture::new();
    let id = fixture.volume("Verify partial", 1, true);
    let selection = select(&id);
    let manager = fixture.manager();
    interrupt_copy(&manager, &selection);
    let receipt = manager.by_id(&id).unwrap();
    let stage = manager.stage_path(&receipt, false).unwrap();
    let series = manager.library.list_series().unwrap().remove(0);
    fs::remove_file(receipt.source.unwrap()).unwrap();
    fs::write(&stage, b"externally changed").unwrap();
    manager
        .library
        .rename_series(&series.id, "Revised title")
        .unwrap();
    drop(manager);
    assert!(fixture.manager().preview(&selection).is_err());
    assert_eq!(fs::read(stage).unwrap(), b"externally changed");
}

#[test]
fn a_legacy_partial_without_a_verification_source_gets_a_fresh_stage() {
    let fixture = Fixture::new();
    let id = fixture.volume("Legacy stage", 1, true);
    let selection = select(&id);
    let manager = fixture.manager();
    interrupt_copy(&manager, &selection);
    let receipt = manager.by_id(&id).unwrap();
    let original_stage = manager.stage_path(&receipt, false).unwrap();
    let old_bytes = fingerprint(&original_stage).unwrap();
    manager.unpin(&receipt).unwrap();
    fs::remove_file(receipt.source.unwrap()).unwrap();
    manager
        .ledger
        .execute_batch("ALTER TABLE kobo_recovery_inputs DROP COLUMN digest")
        .unwrap();
    let series = manager.library.list_series().unwrap().remove(0);
    manager
        .library
        .rename_series(&series.id, "Corrected legacy title")
        .unwrap();
    drop(manager);

    let manager = fixture.manager();
    let retry = manager.preview(&selection).unwrap();
    assert_eq!(retry.discarded_partials[0].bytes, 0);
    manager.apply(&selection, &retry.token, false).unwrap();
    assert_eq!(fingerprint(&original_stage).unwrap(), old_bytes);
    assert_ne!(
        manager
            .stage_path(&manager.by_id(&id).unwrap(), false)
            .unwrap(),
        original_stage
    );
    assert_eq!(
        manager.status(false).unwrap().books[0].state,
        "Copied — eject to import"
    );
}

#[test]
fn unrelated_sends_and_partial_retries_keep_the_exchange_recoverable() {
    let fixture = Fixture::new();
    let old = fixture.volume("Old exchange", 1, true);
    let a = fixture.volume("First exchange input", 2, false);
    let b = fixture.volume("Second exchange input", 3, false);
    let unrelated = fixture.volume("Unrelated", 4, false);
    let manager = fixture.manager();
    let finished = send(&manager, &old);
    fixture.imported(&finished.path, 2, 100.0);
    let batch = Selection {
        volumes: vec![a.clone(), b.clone()],
        remove_finished: true,
        ..Default::default()
    };
    let low = manager.preview(&batch).unwrap().staging_bytes - 123;
    let preview = manager.build(&batch, low).unwrap().preview;
    let version = fixture.mount.join(".kobo/version");
    let unplugged = version.with_extension("unplugged");
    assert!(
        manager
            .apply_with(&batch, &preview.token, true, low, &mut |_| {
                fs::rename(&version, &unplugged)?;
                Err(io::Error::other("fixture disconnected"))
            })
            .is_err()
    );
    drop(manager);

    fs::rename(unplugged, version).unwrap();
    let manager = fixture.manager();
    send(&manager, &unrelated);
    send(&manager, &a);
    assert_eq!(manager.status(false).unwrap().recoverable.len(), 1);
    let second = manager
        .library
        .list_series()
        .unwrap()
        .into_iter()
        .find(|s| s.title == "Second exchange input")
        .unwrap();
    manager
        .library
        .rename_series(&second.id, "Revised second exchange input")
        .unwrap();
    send(&manager, &b);
    drop(manager);
    assert!(
        fixture
            .manager()
            .status(false)
            .unwrap()
            .recoverable
            .is_empty()
    );
    assert!(!fixture.mount.join(finished.path).exists());
}

#[test]
fn an_ambiguous_merge_preserves_both_reader_paths_until_the_chapters_match_again() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    let mut sources = Vec::new();
    for n in [1, 2] {
        let folder = fixture.temp.path().join(format!("Outline_v{n:02}_c{n:03}"));
        fs::create_dir(&folder).unwrap();
        RgbImage::from_pixel(32, 48, Rgb([40 * n as u8; 3]))
            .save(folder.join("1.bmp"))
            .unwrap();
        sources.push(register_source(&manager.library, &folder).unwrap());
    }
    let catalog = manager.catalog().unwrap();
    let old = send(
        &manager,
        &catalog.iter().find(|b| b.number == 1.0).unwrap().id,
    );
    let reading = send(
        &manager,
        &catalog.iter().find(|b| b.number == 2.0).unwrap().id,
    );
    fixture.imported(&old.path, 2, 100.0);
    fixture.imported(&reading.path, 1, 18.0);
    let pages = first_page_hash(&fixture.mount.join(&reading.path));
    renumber(&manager, &sources[1].id, 1.0);
    let clean = Selection {
        remove_finished: true,
        ..Default::default()
    };
    assert!(manager.preview(&clean).unwrap().removals.is_empty());
    assert_eq!(manager.repair(false).unwrap().updated, 0);
    let merged = send(&manager, &manager.catalog().unwrap()[0].id);
    assert_ne!(merged.path, old.path);
    assert_ne!(merged.path, reading.path);
    assert_eq!(first_page_hash(&fixture.mount.join(&reading.path)), pages);
    renumber(&manager, &sources[1].id, 2.0);
    drop(manager);
    let manager = fixture.manager();
    let removals = manager.preview(&clean).unwrap().removals;
    assert_eq!(removals.len(), 1);
    assert_eq!(removals[0].path, old.path);
    assert_eq!(
        manager
            .status(false)
            .unwrap()
            .books
            .iter()
            .find(|b| b.path == reading.path)
            .unwrap()
            .percent,
        Some(18.0)
    );
}

fn renumber(manager: &Manager, source_id: &str, index: f64) {
    let source = manager.library.get_source_item(source_id).unwrap();
    let series = manager.library.get_series(&source.series_id).unwrap();
    save_edits(
        &manager.library,
        &ItemEdits {
            item_id: source.id,
            title: String::new(),
            series: series.title,
            series_index: index,
            reading_direction: series.reading_direction,
            lock_assignment: true,
            authors: None,
        },
    )
    .unwrap();
}

fn first_page_hash(path: &Path) -> String {
    let mut book = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
    let name = book
        .file_names()
        .map(|name| name.unwrap())
        .find(|name| name.starts_with("OEBPS/images/"))
        .unwrap()
        .into_owned();
    let mut image = Vec::new();
    book.by_name(&name)
        .unwrap()
        .read_to_end(&mut image)
        .unwrap();
    key(image)
}

fn interrupt_copy(manager: &Manager, selection: &Selection) {
    let preview = manager.preview(selection).unwrap();
    let mut interrupted = |_| Err(io::Error::other("fixture interrupted the transfer"));
    assert!(
        manager
            .apply_with(selection, &preview.token, false, u64::MAX, &mut interrupted)
            .is_err()
    );
}

#[test]
fn swapped_numbers_keep_bookmarks_and_finished_cleanup_with_the_same_chapters() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    let mut sources = Vec::new();
    for (number, invert) in [(1, false), (2, true)] {
        let dir = fixture
            .temp
            .path()
            .join(format!("Tide Atlas_v{number:02}_c{number:03}"));
        fs::create_dir(&dir).unwrap();
        let image = RgbImage::from_fn(48, 72, |x, y| {
            let sample = (x * 3 + y) as u8;
            let tone = if invert { 255 - sample } else { sample };
            Rgb([tone, tone, tone])
        });
        image.save(dir.join("1.bmp")).unwrap();
        sources.push(register_source(&manager.library, &dir).unwrap());
    }
    assert_eq!(sources[0].series_id, sources[1].series_id);
    let library = manager.status(false).unwrap().library;
    let first = send(
        &manager,
        &library.iter().find(|v| v.number == 1.0).unwrap().id,
    );
    let second = send(
        &manager,
        &library.iter().find(|v| v.number == 2.0).unwrap().id,
    );
    let first_path = fixture.mount.join(&first.path);
    let second_path = fixture.mount.join(&second.path);
    let finished_art = first_page_hash(&first_path);
    let reading_art = first_page_hash(&second_path);
    assert_ne!(finished_art, reading_art);
    fixture.imported(&first.path, 2, 100.0);
    fixture.imported(&second.path, 1, 18.0);
    fixture
        .index()
        .execute(
            "INSERT INTO Bookmark VALUES(?, 'Panel B')",
            [content_id(&second.path)],
        )
        .unwrap();

    renumber(&manager, &sources[0].id, 3.0);
    renumber(&manager, &sources[1].id, 1.0);
    renumber(&manager, &sources[0].id, 2.0);
    drop(manager);

    let manager = fixture.manager();
    let volumes = manager
        .status(false)
        .unwrap()
        .library
        .into_iter()
        .map(|v| v.id)
        .collect();
    let selection = Selection {
        volumes,
        ..Default::default()
    };
    let preview = manager.preview(&selection).unwrap();
    manager.apply(&selection, &preview.token, false).unwrap();
    manager.repair(false).unwrap();
    let bookmark: String = fixture
        .index()
        .query_row(
            "SELECT VolumeID FROM Bookmark WHERE Annotation='Panel B'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(bookmark, content_id(&second.path));
    let art_at_bookmark = first_page_hash(&second_path);
    let still_reading = manager
        .status(false)
        .unwrap()
        .books
        .into_iter()
        .find(|b| b.path == second.path)
        .unwrap();
    assert_eq!(still_reading.percent, Some(18.0));

    let cleanup = Selection {
        remove_finished: true,
        ..Default::default()
    };
    let preview = manager.preview(&cleanup).unwrap();
    assert_eq!(preview.removals.len(), 1);
    manager.apply(&cleanup, &preview.token, false).unwrap();
    let retained_art: Vec<_> = [first_path, second_path]
        .iter()
        .filter(|p| p.is_file())
        .map(|p| first_page_hash(p))
        .collect();
    assert_eq!(
        fs::read(fixture.mount.join("Calibre/Other.epub")).unwrap(),
        b"foreign bytes"
    );
    assert_eq!(
        retained_art.as_slice(),
        std::slice::from_ref(&reading_art),
        "cleanup must keep the book that was 18% read"
    );
    assert_eq!(
        art_at_bookmark, reading_art,
        "the bookmark must still reference the same artwork"
    );
}

#[test]
fn an_unapplied_preview_cannot_claim_the_path_for_a_later_number_correction() {
    let fixture = Fixture::new();
    let initial = fixture.volume("Canceled preview", 2, false);
    let manager = fixture.manager();
    let series = manager.library.list_series().unwrap().remove(0);
    let source = manager
        .library
        .list_source_items_for_series(&series.id)
        .unwrap()
        .remove(0);
    let unused = manager.preview(&select(&initial)).unwrap();
    assert!(!fixture.mount.join(&unused.incoming[0].path).exists());

    renumber(&manager, &source.id, 1.0);
    let volume = manager.status(false).unwrap().library.remove(0);
    let sent = send(&manager, &volume.id);
    fixture.imported(&sent.path, 1, 43.0);
    renumber(&manager, &source.id, 2.0);
    drop(manager);

    let manager = fixture.manager();
    let corrected = manager.status(false).unwrap().library.remove(0);
    assert_eq!(send(&manager, &corrected.id).path, sent.path);
    let books = manager.status(false).unwrap().books;
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].percent, Some(43.0));
}

#[test]
fn an_intact_original_can_restart_a_revised_transfer_after_cache_eviction() {
    let fixture = Fixture::new();
    let id = fixture.volume("Cache retry", 1, true);
    let selection = select(&id);
    let manager = fixture.manager();
    interrupt_copy(&manager, &selection);
    let receipt = manager.by_id(&id).unwrap();
    let stage = manager.stage_path(&receipt, false).unwrap();
    let before = fingerprint(&stage).unwrap();
    let cached = PathBuf::from(receipt.source.unwrap());
    assert!(cached.starts_with(fixture.cache.canonicalize().unwrap()));
    fs::remove_file(cached).unwrap();
    let series = manager.library.list_series().unwrap().remove(0);
    manager
        .library
        .rename_series(&series.id, "New catalog title")
        .unwrap();
    drop(manager);

    let manager = fixture.manager();
    assert_eq!(fingerprint(&stage).unwrap(), before);
    let preview = manager.preview(&selection).unwrap();
    manager.apply(&selection, &preview.token, false).unwrap();
    assert!(fixture.mount.join(&preview.incoming[0].path).is_file());
}

#[test]
fn reverting_an_interrupted_update_releases_its_stage_and_unlocks_cleanup() {
    let fixture = Fixture::new();
    let id = fixture.volume("Release pending", 1, true);
    let selection = select(&id);
    let manager = fixture.manager();
    let sent = send(&manager, &id);
    fixture.imported(&sent.path, 2, 100.0);
    let series = manager.library.list_series().unwrap().remove(0);
    manager
        .library
        .rename_series(&series.id, "Temporary revised title")
        .unwrap();
    interrupt_copy(&manager, &selection);
    manager
        .library
        .rename_series(&series.id, &series.title)
        .unwrap();
    drop(manager);

    let manager = fixture.manager();
    let reverted = manager.preview(&selection).unwrap();
    assert_eq!(reverted.discarded_partials.len(), 1);
    let partial = &reverted.discarded_partials[0];
    assert!(partial.path.ends_with(".part") && fixture.mount.join(&partial.path).is_file());
    assert_eq!(partial.bytes, 65_536);
    manager.apply(&selection, &reverted.token, false).unwrap();
    let cleanup = manager
        .preview(&Selection {
            remove_finished: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        cleanup.removals.len(),
        1,
        "the indexed book is finished and its installed file is current"
    );
    assert!(
        !manager
            .stage_path(&manager.by_id(&id).unwrap(), false)
            .unwrap()
            .exists()
    );
}

#[test]
fn a_verified_obsolete_partial_counts_towards_the_space_for_its_replacement() {
    let fixture = Fixture::new();
    let id = fixture.volume("Reuse stage capacity", 1, true);
    let selection = select(&id);
    let manager = fixture.manager();
    interrupt_copy(&manager, &selection);
    let receipt = manager.by_id(&id).unwrap();
    let stage = manager.stage_path(&receipt, false).unwrap();
    let source = PathBuf::from(receipt.source.unwrap());
    assert!(prefix_matches(&stage, &source).unwrap());
    let length = fs::metadata(&stage).unwrap().len();
    assert_eq!(length, 65_536);
    let cluster = fs2::allocation_granularity(manager.device.root()).unwrap();
    let old_allocation = length.div_ceil(cluster) * cluster;
    let series = manager.library.list_series().unwrap().remove(0);
    manager
        .library
        .rename_series(&series.id, "Changed catalog title")
        .unwrap();
    let incoming_bytes = manager.preview(&selection).unwrap().incoming[0].bytes;
    let available = incoming_bytes.div_ceil(cluster) * cluster - old_allocation;
    let preview = manager.build(&selection, available).unwrap().preview;
    manager
        .apply_with(
            &selection,
            &preview.token,
            false,
            available,
            &mut |_| Ok(()),
        )
        .unwrap();
}

#[test]
fn completing_an_interrupted_low_space_exchange_finalizes_its_recovery() {
    let fixture = Fixture::new();
    let old = fixture.volume("Finished journal", 1, true);
    let incoming = fixture.volume("New journal", 2, true);
    let manager = fixture.manager();
    let finished = send(&manager, &old);
    fixture.imported(&finished.path, 2, 100.0);
    let selection = Selection {
        remove_finished: true,
        ..select(&incoming)
    };
    let available = manager.preview(&selection).unwrap().staging_bytes - 123;
    let preview = manager.build(&selection, available).unwrap().preview;
    let version = fixture.mount.join(".kobo/version");
    let disconnected = version.with_extension("disconnected");
    let mut unplug = |_| {
        fs::rename(&version, &disconnected)?;
        Err(io::Error::other("fixture disconnected the reader"))
    };
    assert!(
        manager
            .apply_with(&selection, &preview.token, true, available, &mut unplug)
            .is_err()
    );
    drop(manager);

    fs::rename(disconnected, version).unwrap();
    let manager = fixture.manager();
    assert_eq!(manager.status(false).unwrap().recoverable.len(), 1);
    let retry = manager.preview(&selection).unwrap();
    manager.apply(&selection, &retry.token, false).unwrap();
    assert!(fixture.mount.join(&retry.incoming[0].path).is_file());
    assert!(!fixture.mount.join(&finished.path).exists());
    drop(manager);
    let reopened = fixture.manager();
    assert!(reopened.status(false).unwrap().recoverable.is_empty());
    assert_eq!(
        fs::read_dir(reopened.state.join("recovery"))
            .unwrap()
            .count(),
        0,
        "the completed exchange must release its recovery bytes"
    );
    assert_eq!(
        fs::read_dir(reopened.state.join("pending"))
            .unwrap()
            .count(),
        0,
        "the completed transfer must release its local input"
    );
}
