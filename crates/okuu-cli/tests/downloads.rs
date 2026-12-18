#[path = "downloads/server.rs"]
mod server;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use okuu_core::LibraryDb;
use okuu_sources::{Endpoints, Queue, Source};
use rusqlite::Connection;
use serde_json::{Value, json};
use server::{Reply, Server};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tempfile::tempdir;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn image_bytes(seed: u8) -> Vec<u8> {
    let image = RgbImage::from_fn(384, 320, |x, y| Rgb([(x + y) as u8, seed, x as u8]));
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut out, ImageFormat::Bmp)
        .unwrap();
    out.into_inner()
}
fn book(seed: u8) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("001.bmp", opts).unwrap();
    zip.write_all(&image_bytes(seed)).unwrap();
    zip.start_file("ComicInfo.xml", opts).unwrap();
    write!(zip,"<ComicInfo><Series>Fixture Series</Series><Volume>1</Volume><Number>{seed}</Number></ComicInfo>").unwrap();
    zip.finish().unwrap().into_inner()
}
fn cmd(db: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_okuu"));
    command.arg("download").args(args).arg("--db").arg(db);
    command
}
fn output(db: &Path, args: &[&str]) -> Output {
    cmd(db, args).output().unwrap()
}
fn cli(db: &Path, args: &[&str]) -> Value {
    let out = output(db, args);
    assert!(
        out.status.success(),
        "{:?}: {} {}",
        args,
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn utc_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}
fn chapter_id(n: u8) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}
fn chapter_info(id: &str) -> Reply {
    Reply::new(200,json!({"data":{"id":id,"attributes":{"chapter":id[id.len()-1..].to_owned(),"volume":"1","translatedLanguage":"en","externalUrl":null},
        "relationships":[{"type":"manga","attributes":{"title":{"en":"Lantern & Tide"}}}]}}).to_string())
}

#[test]
fn mangadex_fetches_the_linked_series_creators_and_keeps_them_in_the_archive_and_library() {
    let tmp = tempdir().unwrap();
    let db = tmp.path().join("library.sqlite");
    let server = Server::new(|req, base| {
        let path = req.path.split('?').next().unwrap();
        let series = chapter_id(8);
        if let Some(id) = path.strip_prefix("/chapter/") {
            return Reply::new(200, json!({"data":{"id":id,"attributes":{"chapter":"1","title":"Day 1","translatedLanguage":"en"},
                "relationships":[{"type":"manga","id":series,"attributes":{"title":{"en":"Lantern"}}}]}}).to_string());
        }
        if path == format!("/manga/{series}") {
            assert!(req.path.contains("author") && req.path.contains("artist"));
            return Reply::new(
                200,
                json!({"data":{"id":series,"relationships":[
                    {"type":"author","attributes":{"name":"A & B"}},
                    {"type":"artist","attributes":{"name":"A & B"}},
                    {"type":"artist","attributes":{"name":"Lin, Mei"}},
                    {"type":"creator","attributes":{"name":"Uploader"}}
                ]}})
                .to_string(),
            );
        }
        if path.starts_with("/at-home/server/") {
            return Reply::new(200, json!({"result":"ok","baseUrl":base,"chapter":{"hash":"pages","data":["cover.bmp"]}}).to_string());
        }
        if path == "/data/pages/cover.bmp" {
            return Reply::new(200, image_bytes(8));
        }
        if path == "/report" {
            return Reply::new(200, "{}");
        }
        Reply::new(404, "")
    });
    let q = queue_at(&db, &server.url);
    q.enqueue(
        Source::MangaDex {
            chapter: chapter_id(1).parse().unwrap(),
        },
        None,
    )
    .unwrap();
    let job = q.run().unwrap().remove(0);
    assert_eq!(job.state, "complete");
    assert_eq!(job.title, "Lantern - Chapter 1 · Day 1");
    let archive =
        okuu_metadata::read_comic_info_from_path(job.output_path.as_ref().unwrap()).unwrap();
    assert_eq!(archive.number, Some(1.0));
    assert!(archive.authors.contains(&"A & B".to_owned()));
    let library = LibraryDb::open(&db).unwrap();
    let source =
        okuu_metadata::library::register_source(&library, job.output_path.as_ref().unwrap())
            .unwrap();
    assert_eq!(Some(&source.id), job.source_id.as_ref());
    assert_eq!(
        source.imported_authors.as_ref().unwrap(),
        &["A & B", "Lin, Mei"]
    );
    let (plan, volumes) =
        okuu_metadata::library::LibraryPlan::reconciled(&library, &source.series_id).unwrap();
    assert_eq!(plan.volumes[0].display_title, job.title);
    assert_eq!(
        plan.volumes[0].chapters[0].chapter_label,
        "Chapter 1 · Day 1"
    );
    let (report, _) = plan
        .pack(
            &library,
            &volumes[0],
            &tmp.path().join("export"),
            &Default::default(),
        )
        .unwrap();
    let mut epub = ZipArchive::new(fs::File::open(report.output_path).unwrap()).unwrap();
    let mut opf = String::new();
    epub.by_name("OEBPS/content.opf")
        .unwrap()
        .read_to_string(&mut opf)
        .unwrap();
    assert!(opf.contains("<dc:title>Lantern - Chapter 1 · Day 1</dc:title>"));
    assert!(opf.contains(">Lin, Mei</dc:creator>"));
    assert_eq!(opf.matches("<dc:creator ").count(), 2);

    // A completed download from the older beta can recover its credits without replacing its archive.
    let original = fs::read(job.output_path.as_ref().unwrap()).unwrap();
    let legacy = Connection::open(&db).unwrap();
    legacy.execute("UPDATE download_jobs SET title='Day 1',metadata=json_remove(metadata,'$.credits_checked','$.writers','$.artists') WHERE id=?", [&job.id]).unwrap();
    legacy
        .execute(
            "UPDATE source_metadata SET authors='[]', title=NULL WHERE source_id=?",
            [&source.id],
        )
        .unwrap();
    library
        .set_source_authors(&source, &["Reviewed byline".into()])
        .unwrap();
    let before = server.calls().len();
    assert!(q.list().unwrap()[0].can_refresh_credits);
    let refreshed = q.refresh_chapter_credits(&job.id).unwrap();
    assert_eq!(refreshed.title, job.title);
    assert!(!refreshed.can_refresh_credits);
    assert_eq!(refreshed.source_id, job.source_id);
    assert_eq!(q.list().unwrap().len(), 1);
    let updated = library.get_source_item(&source.id).unwrap();
    assert_eq!(updated.imported_authors, source.imported_authors);
    assert_eq!(updated.author_override.unwrap(), ["Reviewed byline"]);
    assert_eq!(fs::read(job.output_path.unwrap()).unwrap(), original);
    let calls = server.calls();
    assert_eq!(calls.len() - before, 2);
    assert!(
        calls[before..]
            .iter()
            .all(|r| r.path.starts_with("/chapter/") || r.path.starts_with("/manga/"))
    );
    q.refresh_chapter_credits(&job.id).unwrap();
    assert_eq!(server.calls().len(), calls.len());
    // Some releases initially had no listed creators. A later provider correction
    // should be available through the same explicit lookup as a pre-upgrade job.
    legacy.execute("UPDATE download_jobs SET metadata=json_set(metadata,'$.writers',json('[]'),'$.artists',json('[]')) WHERE id=?", [&job.id]).unwrap();
    assert!(q.list().unwrap()[0].can_refresh_credits);
    assert!(
        !q.refresh_chapter_credits(&job.id)
            .unwrap()
            .can_refresh_credits
    );
    assert_eq!(
        library
            .get_source_item(&source.id)
            .unwrap()
            .author_override
            .unwrap(),
        ["Reviewed byline"]
    );
    legacy
        .execute(
            "UPDATE download_jobs SET metadata='unreadable' WHERE id=?",
            [&job.id],
        )
        .unwrap();
    assert!(!q.list().unwrap()[0].can_refresh_credits);
}
fn queue_at(db: &Path, base: &str) -> Queue {
    Queue::with_endpoints(
        db,
        Endpoints {
            mangadex: base.into(),
            reports: format!("{base}/report"),
        },
    )
    .unwrap()
}

#[test]
fn mangadex_guest_quota_on_chapter_three_survives_a_process_restart() {
    const WORKER: &str = "OKUU_TEST_GUEST_QUEUE";
    if let Some(db) = std::env::var_os(WORKER) {
        queue_at(
            Path::new(&db),
            &std::env::var("OKUU_TEST_GUEST_SERVER").unwrap(),
        )
        .run()
        .unwrap();
        return;
    }
    let temp = tempdir().unwrap();
    let db = temp.path().join("library.sqlite");
    let first_three = AtomicUsize::new(0);
    let page = image_bytes(9);
    let server = Server::new(move |req, base| {
        let path = req.path.split('?').next().unwrap();
        if let Some(id) = path.strip_prefix("/chapter/") {
            return chapter_info(id);
        }
        if let Some(id) = path.strip_prefix("/at-home/server/") {
            if id == chapter_id(3) && first_three.fetch_add(1, Ordering::SeqCst) == 0 {
                return Reply::new(
                    403,
                    r#"{"errors":[{"detail":"Daily guest chapter quota exceeded"}]}"#,
                )
                .header("Retry-After", "3");
            }
            return Reply::new(200,json!({"result":"ok","baseUrl":format!("{base}/token"),"chapter":{"hash":format!("h{id}"),"data":["page.bmp"]}}).to_string());
        }
        if path.contains("/data/") {
            return Reply::new(200, page.clone()).header("X-Cache", "HIT from fixture");
        }
        if path == "/report" {
            return Reply::new(200, "{}");
        }
        Reply::new(404, vec![])
    });
    let q = queue_at(&db, &server.url);
    for n in 1..=3 {
        q.enqueue(
            Source::MangaDex {
                chapter: chapter_id(n).parse().unwrap(),
            },
            None,
        )
        .unwrap();
    }
    drop(q);
    let worker = || {
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "mangadex_guest_quota_on_chapter_three_survives_a_process_restart",
            ])
            .env(WORKER, &db)
            .env("OKUU_TEST_GUEST_SERVER", &server.url)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };
    worker();
    let state = cli(&db, &["list"]);
    assert_eq!(state[0]["state"], "complete");
    assert_eq!(state[1]["state"], "complete");
    assert_eq!(state[2]["state"], "paused");
    assert!(
        state[2]["reason"]
            .as_str()
            .unwrap()
            .contains("Guest chapter quota")
    );
    let count = server.calls().len();
    worker();
    assert_eq!(server.calls().len(), count);
    let local = temp.path().join("local.cbz");
    fs::write(&local, book(8)).unwrap();
    okuu_metadata::library::register_source(&LibraryDb::open(&db).unwrap(), &local).unwrap();
    assert_eq!(server.calls().len(), count);
    let wait = state[2]["retry_at"].as_i64().unwrap() - utc_ms();
    assert!(wait <= 3_000, "unexpected quota deadline: {wait} ms");
    thread::sleep(Duration::from_millis(wait.max(0) as u64 + 25));
    worker();
    let done = cli(&db, &["list"]);
    assert!(
        done.as_array()
            .unwrap()
            .iter()
            .all(|j| j["state"] == "complete")
    );
    let calls = server.calls();
    for n in 1..=3 {
        let id = chapter_id(n);
        assert_eq!(
            calls
                .iter()
                .filter(|r| r.path == format!("/token/data/h{id}/page.bmp"))
                .count(),
            1
        );
        assert_eq!(
            calls
                .iter()
                .filter(|r| r.path == format!("/at-home/server/{id}"))
                .count(),
            if n == 3 { 2 } else { 1 }
        );
    }
    let homes = calls
        .iter()
        .filter(|r| r.path.starts_with("/at-home/"))
        .collect::<Vec<_>>();
    assert!(
        homes
            .windows(2)
            .all(|w| w[1].at.duration_since(w[0].at) >= Duration::from_millis(1450))
    );
    let reports: Vec<_> = calls.iter().filter(|r| r.path == "/report").collect();
    assert_eq!(reports.len(), 3);
    for report in reports {
        assert_eq!(report.method, "POST");
        assert_eq!(report.headers["content-type"], "application/json");
        let body: Value = serde_json::from_slice(&report.body).unwrap();
        assert_eq!(body["success"], true);
        assert_eq!(body["cached"], true);
        assert_eq!(body["bytes"], image_bytes(9).len());
    }
    let path = done[2]["output_path"].as_str().unwrap();
    let mut z = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    let mut xml = String::new();
    z.by_name("ComicInfo.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("Lantern &amp; Tide"));
}

#[test]
fn mangadex_refresh_reuses_completed_pages_only_for_the_same_manifest() {
    for replacement in [false, true] {
        let tmp = tempdir().unwrap();
        let db = tmp.path().join("q.sqlite");
        let homes = AtomicUsize::new(0);
        let second = AtomicUsize::new(0);
        let a = image_bytes(1);
        let b = image_bytes(2);
        let server = Server::new(move |req, base| {
            let path = req.path.split('?').next().unwrap();
            if let Some(id) = path.strip_prefix("/chapter/") {
                return chapter_info(id);
            }
            if path.starts_with("/at-home/") {
                let attempt = homes.fetch_add(1, Ordering::SeqCst);
                let h = if replacement && attempt > 0 {
                    "changed"
                } else {
                    "original"
                };
                return Reply::new(200,json!({"result":"ok","baseUrl":format!("{base}/node{attempt}"),"chapter":{"hash":h,"data":["001.bmp","002.bmp"]}}).to_string());
            }
            if path.ends_with("/001.bmp") {
                return Reply::new(
                    200,
                    if path.contains("changed") {
                        b.clone()
                    } else {
                        a.clone()
                    },
                );
            }
            if path.ends_with("/002.bmp") {
                if second.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Reply::new(200, b.clone()).cut(80_000, false);
                }
                return Reply::new(200, b.clone());
            }
            if path == "/report" {
                return Reply::new(200, "{}");
            }
            Reply::new(404, vec![])
        });
        let q = queue_at(&db, &server.url);
        q.enqueue(
            Source::MangaDex {
                chapter: chapter_id(1).parse().unwrap(),
            },
            None,
        )
        .unwrap();
        let partial = q.run().unwrap();
        assert_eq!(partial[0].finished_parts, 1);
        assert_eq!(partial[0].state, "interrupted");
        drop(q);
        let done = queue_at(&db, &server.url).run().unwrap();
        assert_eq!(done[0].state, "complete");
        let calls = server.calls();
        assert_eq!(
            calls.iter().filter(|r| r.path.ends_with("001.bmp")).count(),
            if replacement { 2 } else { 1 }
        );
        assert!(calls.iter().any(|r| r.path == "/report"
            && serde_json::from_slice::<Value>(&r.body).unwrap()["success"] == false));
        let mut z = ZipArchive::new(fs::File::open(done[0].output_path.as_ref().unwrap()).unwrap())
            .unwrap();
        let mut image = vec![];
        z.by_name("00001.bmp")
            .unwrap()
            .read_to_end(&mut image)
            .unwrap();
        assert_eq!(image, image_bytes(if replacement { 2 } else { 1 }));
    }
}

#[test]
fn killed_cli_resumes_the_opds_chapter_from_its_verified_byte_offset() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("library.sqlite");
    let first = book(1);
    let second = book(2);
    let expected = second.clone();
    let server = Server::new(move |req, _| match req.path.as_str() {
        "/catalog" => Reply::new(
            200,
            r#"<feed xmlns="http://www.w3.org/2005/Atom" xml:base="/files/">
            <entry><id>ch1</id><title>One</title><link rel="http://opds-spec.org/acquisition" type="application/vnd.comicbook+zip" href="one.cbz"/></entry>
            <entry><id>ch2</id><title>Two &amp; Three</title><author><name>Catalog Writer</name></author><author><name><![CDATA[Catalog Artist]]></name></author><link rel="http://opds-spec.org/acquisition/open-access" type="application/x-cbr" href="/api/v1/chapter/2/download?markAsRead=false&amp;opds=true"/></entry>
            </feed>"#,
        ),
        "/files/one.cbz" => Reply::new(200, first.clone()),
        "/api/v1/chapter/2/download?markAsRead=false&opds=true" => {
            if let Some(range) = req.headers.get("range") {
                let from: usize = range
                    .strip_prefix("bytes=")
                    .unwrap()
                    .strip_suffix('-')
                    .unwrap()
                    .parse()
                    .unwrap();
                Reply::new(206, second[from..].to_vec())
                    .header("ETag", "\"chapter-two\"")
                    .header(
                        "Content-Range",
                        format!("bytes {from}-{}/{}", second.len() - 1, second.len()),
                    )
            } else {
                Reply::new(200, second.clone())
                    .header("ETag", "\"chapter-two\"")
                    .cut(131_072, true)
            }
        }
        _ => Reply::new(404, vec![]),
    });
    let feed = format!("{}/catalog", server.url);
    assert_eq!(cli(&db, &["catalog", &feed])[1]["title"], "Two & Three");
    let a = cli(&db, &["add", "opds", &feed, "ch1"]);
    let b = cli(&db, &["add", "opds", &feed, "ch2"]);
    let mut child = Running(
        cmd(&db, &["run"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let jobs = cli(&db, &["list"]);
        if jobs[0]["state"] == "complete" && jobs[1]["saved_bytes"] == 131_072 {
            break;
        }
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "The download worker exited before its checkpoint: {jobs}"
        );
        assert!(
            Instant::now() < deadline,
            "checkpoint was not reached: {jobs}"
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !output(&db, &["run"]).status.success(),
        "a second worker must not race the first"
    );
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let paused = cli(&db, &["list"]);
    assert_eq!(paused[1]["state"], "interrupted");
    assert_eq!(paused[1]["saved_bytes"], 131_072);
    assert!(paused[1]["output_path"].is_null());
    let jobs = cli(&db, &["run"]);
    assert_eq!(jobs[0]["id"], a["id"]);
    assert_eq!(jobs[1]["id"], b["id"]);
    assert_eq!(jobs[1]["state"], "complete");
    let library = LibraryDb::open(&db).unwrap();
    let source = library
        .get_source_item(jobs[1]["source_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(source.chapter_title.as_deref(), Some("Two & Three"));
    assert_eq!(
        source.imported_authors.unwrap(),
        ["Catalog Writer", "Catalog Artist"]
    );
    assert_eq!(
        fs::read(jobs[1]["output_path"].as_str().unwrap()).unwrap(),
        expected
    );
    let calls = server.calls();
    assert_eq!(
        calls.iter().filter(|r| r.path == "/files/one.cbz").count(),
        1
    );
    let two: Vec<_> = calls
        .iter()
        .filter(|r| r.path == "/api/v1/chapter/2/download?markAsRead=false&opds=true")
        .collect();
    assert_eq!(two.len(), 2);
    assert_eq!(two[1].headers["range"], "bytes=131072-");
    assert_eq!(two[1].headers["if-range"], "\"chapter-two\"");
    assert!(
        calls
            .iter()
            .all(|c| c.headers["user-agent"].starts_with("OkuuManga/"))
    );
    eprintln!(
        "OPDS restarted at byte 131072 of {}, accepted HTTP 206, first chapter fetched once",
        expected.len()
    );
    // Simulate a crash after the verified rename and import but before the completion receipt.
    Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE download_jobs SET state='downloading',source_id=NULL WHERE id=?",
            [b["id"].as_str().unwrap()],
        )
        .unwrap();
    assert_eq!(cli(&db, &["run"])[1]["source_id"], jobs[1]["source_id"]);
    assert_eq!(server.calls().len(), calls.len());
    let library = LibraryDb::open(&db).unwrap();
    assert_eq!(
        library
            .list_source_items_for_series(&library.list_series().unwrap()[0].id)
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn two_acquisitions_share_one_export_without_merging_another_edition() {
    use okuu_core::{ConversionOptions, SpreadMode};
    use okuu_metadata::library::LibraryPlan;
    let tmp = tempdir().unwrap();
    let db = tmp.path().join("library.sqlite");
    let first = book(21);
    let other = book(199);
    let server = Server::new(move |req, _| match req.path.as_str() {
        "/catalog" => Reply::new(
            200,
            r#"<feed xmlns="http://www.w3.org/2005/Atom"><entry><id>chapter-one</id><title>First chapter</title><link href="/publisher-copy.cbz" type="application/vnd.comicbook+zip" rel="http://opds-spec.org/acquisition"/></entry></feed>"#,
        ),
        "/first.cbz" | "/publisher-copy.cbz" => Reply::new(200, first.clone()),
        "/other.cbz" => Reply::new(200, other.clone()),
        _ => Reply::new(404, ""),
    });
    let q = queue_at(&db, &server.url);
    let direct = || Source::Archive {
        url: format!("{}/first.cbz", server.url),
    };
    let job = q.enqueue(direct(), None).unwrap();
    assert_eq!(q.enqueue(direct(), None).unwrap().id, job.id);
    q.enqueue(
        Source::Opds {
            feed: format!("{}/catalog", server.url),
            entry: "chapter-one".into(),
        },
        None,
    )
    .unwrap();
    let jobs = q.run().unwrap();
    assert_eq!(jobs.len(), 2);
    assert!(jobs.iter().all(|j| j.state == "complete"));
    assert_eq!(jobs[0].source_id, jobs[1].source_id);
    assert_ne!(jobs[0].id, jobs[1].id);
    let library = LibraryDb::open(&db).unwrap();
    let item = library
        .get_source_item(jobs[0].source_id.as_ref().unwrap())
        .unwrap();
    let (plan, volumes) = LibraryPlan::reconciled(&library, &item.series_id).unwrap();
    let settings = ConversionOptions {
        spread_mode: SpreadMode::Keep,
        ..Default::default()
    };
    let (report, _) = plan
        .pack(&library, &volumes[0], &tmp.path().join("cache"), &settings)
        .unwrap();
    assert_eq!((report.output_pages, report.chapters_count), (1, 1));
    drop(library);
    let reopened = LibraryDb::open(&db).unwrap();
    let plan = LibraryPlan::load(&reopened, &item.series_id).unwrap();
    assert_eq!(
        plan.current_conversion(&reopened, &plan.volumes[0], &volumes[0].id, &settings)
            .unwrap()
            .unwrap()
            .output_path,
        report.output_path
    );
    q.enqueue(
        Source::Archive {
            url: format!("{}/other.cbz", server.url),
        },
        None,
    )
    .unwrap();
    let jobs = q.run().unwrap();
    assert_eq!(jobs[2].state, "complete");
    assert_ne!(jobs[2].source_id, jobs[0].source_id);
    assert_eq!(
        reopened
            .list_source_items_for_series(&item.series_id)
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn saved_series_uses_exact_editions_and_commits_only_complete_feeds() {
    let tmp = tempdir().unwrap();
    let db = tmp.path().join("library.sqlite");
    let phase = std::sync::Arc::new(AtomicUsize::new(0));
    let state = phase.clone();
    let series = chapter_id(90);
    let server = Server::new(move |req, _| {
        let step = state.load(Ordering::SeqCst);
        let (path, query) = req.path.split_once('?').unwrap_or((&req.path, ""));
        let card = json!({"id":chapter_id(90),"attributes":{"title":{"en":"River"},"availableTranslatedLanguages":["en","ja"]},
            "relationships":[{"type":"cover_art","attributes":{"fileName":"cover.jpg"}},{"type":"author","attributes":{"name":"Author"}}]});
        if path == "/manga" {
            return Reply::new(200, json!({"data":[card]}).to_string());
        }
        if path == format!("/manga/{}", chapter_id(90)) {
            return Reply::new(200, json!({"data":card}).to_string());
        }
        if path.ends_with("/feed") {
            assert!(query.contains("translatedLanguage%5B%5D=en"));
            let offset: usize = query
                .split('&')
                .find_map(|part| part.strip_prefix("offset="))
                .unwrap()
                .parse()
                .unwrap();
            if step == 2 && offset > 0 {
                return Reply::new(503, "");
            }
            let records:Vec<_>=(1..=if step==0 {3}else{4}).map(|i| json!({"id":chapter_id(i),
                "attributes":{"chapter":if i<=2{"6"}else if i==3{"7"}else{"8"},"translatedLanguage":"en","volume":"1","externalUrl":if i==3{Some("https://publisher.example/read")}else{None}},
                "relationships":[{"type":"manga","id":chapter_id(90)}]})).collect();
            return Reply::new(200,json!({"offset":offset,"total":records.len(),"data":records.iter().skip(offset).take(2).collect::<Vec<_>>()}).to_string());
        }
        Reply::new(404, "")
    });
    let q = queue_at(&db, &server.url);
    let title = q.search_series("River").unwrap().remove(0);
    assert!(title.cover_url.unwrap().ends_with("cover.jpg.256.jpg"));
    assert_eq!(title.authors, ["Author"]);
    assert_eq!(
        q.search_series(&format!("https://mangadex.org/title/{series}/river"))
            .unwrap()[0]
            .id,
        title.id
    );
    assert!(q.search_series("https://other.example/title/42").is_err());
    let feed = q.refresh_series(title.id, "en").unwrap();
    assert_eq!(feed.releases.len(), 3);
    let prefs = LibraryDb::open(&db).unwrap();
    Connection::open(&db)
        .unwrap()
        .execute(
            "INSERT INTO last_reader VALUES(1,'reader-a','Clara BW')",
            [],
        )
        .unwrap();
    prefs.set_reader_name("reader-b", "Desk reader").unwrap();
    let inventory_name = || {
        q.cached_series(title.id, "en")
            .unwrap()
            .unwrap()
            .last_reader
            .unwrap()
    };
    assert_eq!(inventory_name(), "Clara BW");
    prefs
        .set_reader_name("reader-a", "  Travel reader  ")
        .unwrap();
    assert_eq!(inventory_name(), "Travel reader");
    assert!(prefs.set_reader_name("reader-a", "Line\nbreak").is_err());
    assert_eq!(
        LibraryDb::open(&db)
            .unwrap()
            .reader_name("reader-a")
            .unwrap()
            .as_deref(),
        Some("Travel reader")
    );
    prefs.set_reader_name("reader-a", "").unwrap();
    assert_eq!(inventory_name(), "Clara BW");
    assert_eq!(
        prefs.reader_name("reader-b").unwrap().as_deref(),
        Some("Desk reader")
    );
    let a = &feed.releases[0];
    let b = &feed.releases[1];
    assert_eq!(a.group_key, b.group_key);
    assert_ne!(a.id, b.id);
    assert_ne!(a.edition, b.edition);
    assert!(q.download_missing(title.id, "en", &[a.id, b.id]).is_err());
    assert!(
        q.download_missing(title.id, "en", &[a.id, feed.releases[2].id])
            .is_err()
    );
    assert!(q.list().unwrap().is_empty());
    q.save_series(title.id, "en", true).unwrap();
    assert_eq!(q.download_missing(title.id, "en", &[b.id]).unwrap(), 1);
    assert_eq!(q.download_missing(title.id, "en", &[b.id]).unwrap(), 0);
    drop(q);
    phase.store(2, Ordering::SeqCst);
    let reopened = queue_at(&db, &server.url);
    assert_eq!(reopened.saved_series().unwrap()[0].language, "en");
    assert!(reopened.refresh_series(title.id, "en").is_err());
    let cached = reopened.cached_series(title.id, "en").unwrap().unwrap();
    assert_eq!(cached.releases.len(), 3);
    assert!(cached.releases[0].state.is_none());
    assert!(cached.releases[1].preferred);
    assert_eq!(cached.releases[1].state.as_deref(), Some("queued"));
    phase.store(1, Ordering::SeqCst);
    let new = reopened.refresh_series(title.id, "en").unwrap();
    assert_eq!(
        new.releases
            .iter()
            .filter(|e| e.is_new)
            .map(|e| e.chapter.as_deref())
            .collect::<Vec<_>>(),
        [Some("8")]
    );
    assert_eq!(reopened.list().unwrap().len(), 1);
}

#[test]
fn a_replacement_direct_link_keeps_the_receipt_and_deadline_but_never_splices_editions() {
    let tmp = tempdir().unwrap();
    let db = tmp.path().join("library.sqlite");
    let old = book(44);
    let fresh = book(188);
    let actual = fresh.clone();
    let server = Server::new(move |req, _| match req.path.as_str() {
        "/expired" => Reply::new(200, old.clone())
            .header("ETag", "\"generic\"")
            .cut(98_304, false),
        "/fresh" => {
            assert!(!req.headers.contains_key("range"));
            Reply::new(200, actual.clone()).header("ETag", "\"generic\"")
        }
        _ => Reply::new(404, ""),
    });
    let direct = |part: &str| format!("{}/{}", server.url, part);
    let queue = queue_at(&db, &server.url);
    let job = queue
        .enqueue(
            Source::Archive {
                url: direct("expired"),
            },
            Some("Publisher chapter"),
        )
        .unwrap();
    assert!(
        queue
            .replace_archive_link(&job.id, &direct("fresh"))
            .is_err()
    );
    let first = queue.run().unwrap();
    assert!(first[0].can_replace_link);
    assert_eq!(first[0].saved_bytes, 98_304);
    let ledger = Connection::open(&db).unwrap();
    let deadline = utc_ms() + 60_000;
    ledger
        .execute(
            "UPDATE download_jobs SET state='paused',reason='Provider wait',retry_at=? WHERE id=?",
            rusqlite::params![deadline, job.id],
        )
        .unwrap();
    assert!(
        queue
            .replace_archive_link(&job.id, &direct("expired"))
            .is_err()
    );
    let replaced = queue
        .replace_archive_link(&job.id, &direct("fresh"))
        .unwrap();
    assert_eq!(replaced.id, job.id);
    assert_eq!(replaced.saved_bytes, 0);
    assert_eq!(replaced.title, "Publisher chapter");
    assert_eq!(replaced.retry_at, Some(deadline));
    assert_eq!(queue.run().unwrap()[0].state, "paused");
    assert_eq!(server.calls().len(), 1);
    ledger
        .execute(
            "UPDATE download_jobs SET retry_at=? WHERE id=?",
            rusqlite::params![utc_ms() - 1, job.id],
        )
        .unwrap();
    drop(queue);
    let q = queue_at(&db, &server.url);
    let done = q.run().unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].state, "complete");
    assert!(!done[0].can_replace_link);
    assert_eq!(
        fs::read(done[0].output_path.as_ref().unwrap()).unwrap(),
        fresh
    );
    assert_eq!(
        q.enqueue(
            Source::Archive {
                url: direct("fresh")
            },
            None
        )
        .unwrap()
        .id,
        job.id
    );
}

#[test]
fn range_fallback_never_splices_different_or_misaligned_archives() {
    for mode in [
        "changed",
        "wrong-offset",
        "wrong-etag",
        "unsatisfiable",
        "no-validator",
        "altered-prefix",
    ] {
        let tmp = tempdir().unwrap();
        let db = tmp.path().join("lib.sqlite");
        let a = book(4);
        let b = book(5);
        let target = b.clone();
        let visits = AtomicUsize::new(0);
        let server = Server::new(move |req, _| match visits.fetch_add(1, Ordering::SeqCst) {
            0 => {
                let mut reply = Reply::new(200, a.clone()).cut(98_304, false);
                if mode != "no-validator" {
                    reply = reply.header("ETag", "\"one\"");
                }
                reply
            }
            1 if mode == "wrong-offset" => Reply::new(206, b[10..].to_vec())
                .header("ETag", "\"one\"")
                .header(
                    "Content-Range",
                    format!("bytes 10-{}/{}", b.len() - 1, b.len()),
                ),
            1 if mode == "wrong-etag" => Reply::new(206, b[98_304..].to_vec())
                .header("ETag", "\"two\"")
                .header(
                    "Content-Range",
                    format!("bytes 98304-{}/{}", b.len() - 1, b.len()),
                ),
            1 if mode == "unsatisfiable" => {
                Reply::new(416, vec![]).header("Content-Range", format!("bytes */{}", b.len()))
            }
            _ => {
                let _ = req;
                Reply::new(200, b.clone()).header("ETag", "\"two\"")
            }
        });
        cli(
            &db,
            &["add", "archive", &format!("{}/chapter.cbz", server.url)],
        );
        let aborted = output(&db, &["run"]);
        assert!(!aborted.status.success());
        let stored = cli(&db, &["list"]);
        assert_eq!(stored[0]["saved_bytes"], 98_304, "{mode}: {stored}");
        if mode == "altered-prefix" {
            let part = tmp
                .path()
                .join("lib.downloads/staging")
                .join(stored[0]["id"].as_str().unwrap())
                .join("00000.part");
            fs::OpenOptions::new()
                .write(true)
                .open(part)
                .unwrap()
                .write_all(b"X")
                .unwrap();
        }
        let done = cli(&db, &["run"]);
        assert_eq!(
            fs::read(done[0]["output_path"].as_str().unwrap()).unwrap(),
            target,
            "{mode}"
        );
        let calls = server.calls();
        assert_eq!(
            calls[1].headers.contains_key("range"),
            !matches!(mode, "no-validator" | "altered-prefix"),
            "{mode}"
        );
        if matches!(mode, "wrong-offset" | "wrong-etag" | "unsatisfiable") {
            assert_eq!(calls.len(), 3);
            assert!(!calls[2].headers.contains_key("range"));
        }
    }
}

#[test]
fn last_modified_resumes_only_when_it_is_a_strong_validator() {
    const MODIFIED: &str = "Mon, 01 Jan 2024 00:00:00 GMT";
    for (date, strong) in [
        ("Mon, 01 Jan 2024 00:01:00 GMT", true),
        ("Mon, 01 Jan 2024 00:00:59 GMT", false),
    ] {
        let temp = tempdir().unwrap();
        let db = temp.path().join("read.sqlite");
        let archive = book(4);
        let expected = archive.clone();
        let visits = AtomicUsize::new(0);
        let server = Server::new(move |req, _| {
            if visits.fetch_add(1, Ordering::SeqCst) == 0 {
                return Reply::new(200, archive.clone())
                    .cut(98_304, false)
                    .header("Date", date)
                    .header("Last-Modified", MODIFIED);
            }
            if req.headers.contains_key("range") {
                return Reply::new(206, archive[98_304..].to_vec())
                    .header("Last-Modified", MODIFIED)
                    .header(
                        "Content-Range",
                        format!("bytes 98304-{}/{}", archive.len() - 1, archive.len()),
                    );
            }
            Reply::new(200, archive.clone())
        });
        cli(&db, &["add", "archive", &format!("{}/archive", server.url)]);
        assert!(!output(&db, &["run"]).status.success());
        let done = cli(&db, &["run"]);
        assert_eq!(
            fs::read(done[0]["output_path"].as_str().unwrap()).unwrap(),
            expected
        );
        let calls = server.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[1].headers.get("if-range").map(String::as_str),
            strong.then_some(MODIFIED)
        );
        assert_eq!(
            calls[1].headers.get("range").map(String::as_str),
            strong.then_some("bytes=98304-")
        );
    }
}

#[test]
fn retry_after_is_durable_and_wait_restarts_only_when_due() {
    let tmp = tempdir().unwrap();
    let db = tmp.path().join("q.sqlite");
    let payload = book(1);
    let visits = AtomicUsize::new(0);
    let server = Server::new(move |_, _| {
        if visits.fetch_add(1, Ordering::SeqCst) == 0 {
            Reply::new(429, "rate limited").header("Retry-After", "2")
        } else {
            Reply::new(200, payload.clone())
        }
    });
    let added = cli(
        &db,
        &["add", "archive", &format!("{}/retry.cbz", server.url)],
    );
    let paused = cli(&db, &["run"]);
    assert_eq!(paused[0]["state"], "paused");
    assert!(paused[0]["reason"].as_str().unwrap().contains("rate limit"));
    assert!((1..=2_000).contains(&(paused[0]["retry_at"].as_i64().unwrap() - utc_ms())));
    cli(&db, &["retry", added["id"].as_str().unwrap()]);
    cli(&db, &["run"]);
    assert_eq!(server.calls().len(), 1);
    assert_eq!(cli(&db, &["run", "--wait"])[0]["state"], "complete");
    let calls = server.calls();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].at.duration_since(calls[0].at) >= Duration::from_millis(1950));
}

#[test]
fn access_denials_wait_for_explicit_retry_or_a_server_deadline() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("library.sqlite");
    let visits = AtomicUsize::new(0);
    let archive = book(6);
    let server = Server::new(move |_, _| match visits.fetch_add(1, Ordering::SeqCst) {
        0 => Reply::new(401, "Authentication required"),
        1 => Reply::new(403, "Temporarily restricted").header("Retry-After", "2"),
        _ => Reply::new(200, archive.clone()),
    });
    let added = cli(&db, &["add", "archive", &format!("{}/six.cbz", server.url)]);
    let blocked = cli(&db, &["run"]);
    assert_eq!(blocked[0]["state"], "paused");
    assert!(blocked[0]["retry_at"].is_null());
    cli(&db, &["run", "--wait"]);
    assert_eq!(server.calls().len(), 1);
    cli(&db, &["retry", added["id"].as_str().unwrap()]);
    let timed = cli(&db, &["run"]);
    assert_eq!(timed[0]["state"], "paused");
    assert!((1..=2_000).contains(&(timed[0]["retry_at"].as_i64().unwrap() - utc_ms())));
    assert_eq!(cli(&db, &["run", "--wait"])[0]["state"], "complete");
    assert_eq!(server.calls().len(), 3);
}

#[test]
fn unreadable_page_is_reported_and_retried_before_it_enters_the_library() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("library.sqlite");
    let requests = AtomicUsize::new(0);
    let page = image_bytes(3);
    let server = Server::new(move |req, base| {
        if req.path.starts_with("/chapter/") {
            return chapter_info(&chapter_id(3));
        }
        if req.path.starts_with("/at-home/server/") {
            return Reply::new(200, json!({
                "result": "ok", "baseUrl": base, "chapter": {"hash": "book", "data": ["page.bmp"]}
            }).to_string());
        }
        if req.path == "/data/book/page.bmp" {
            let bad = requests.fetch_add(1, Ordering::SeqCst) == 0;
            return Reply::new(
                200,
                if bad {
                    page[..64].to_vec()
                } else {
                    page.clone()
                },
            )
            .header("ETag", "\"page\"");
        }
        if req.path == "/report" {
            return Reply::new(200, "{}");
        }
        Reply::new(404, "")
    });
    let queue = queue_at(&db, &server.url);
    let added = queue
        .enqueue(
            Source::MangaDex {
                chapter: chapter_id(3).parse().unwrap(),
            },
            None,
        )
        .unwrap();
    let failed = queue.run().unwrap();
    assert_eq!(failed[0].state, "failed");
    assert_eq!(failed[0].saved_bytes, 0);
    assert!(failed[0].source_id.is_none());
    assert!(failed[0].output_path.is_none());
    let reopened = queue_at(&db, &server.url);
    reopened.retry(&added.id).unwrap();
    assert_eq!(reopened.run().unwrap()[0].state, "complete");
    let calls = server.calls();
    let reports: Vec<Value> = calls
        .iter()
        .filter(|r| r.path == "/report")
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0]["success"], false);
    assert_eq!(reports[0]["bytes"], 64);
    assert_eq!(reports[1]["success"], true);
    assert!(
        calls
            .iter()
            .filter(|r| r.path == "/data/book/page.bmp")
            .all(|r| !r.headers.contains_key("range"))
    );
}

#[test]
fn invalid_page_in_valid_zip_is_retryable_at_the_same_url() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("library.sqlite");
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("1.bmp", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(&image_bytes(9)).unwrap();
    zip.start_file("02.png", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"truncated page").unwrap();
    let bad = zip.finish().unwrap().into_inner();
    let good = book(9);
    let calls = AtomicUsize::new(0);
    let server = Server::new(move |_, _| {
        Reply::new(
            200,
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                bad.clone()
            } else {
                good.clone()
            },
        )
    });
    let url = format!("{}/test.cbz", server.url);
    let job = cli(&db, &["add", "archive", &url]);
    assert!(!output(&db, &["run"]).status.success());
    let failed = cli(&db, &["list"]);
    assert_eq!(failed[0]["state"], "failed");
    assert!(
        failed[0]["reason"].as_str().unwrap().contains("02.png"),
        "{}",
        failed[0]["reason"]
    );
    assert!(
        LibraryDb::open(&db)
            .unwrap()
            .list_series()
            .unwrap()
            .is_empty()
    );
    cli(&db, &["retry", job["id"].as_str().unwrap()]);
    let done = cli(&db, &["run"]);
    assert_eq!(done[0]["state"], "complete");
    assert_eq!(
        fs::read(done[0]["output_path"].as_str().unwrap()).unwrap(),
        book(9)
    );
    assert_eq!(cli(&db, &["add", "archive", &url])["id"], job["id"]);
    assert_eq!(cli(&db, &["list"]).as_array().unwrap().len(), 1);
}
