use okuu_metadata::network::now_ms;
use okuu_sources::{Job, Queue, Source};
use serde::Serialize;
use std::{error::Error, path::PathBuf, thread, time::Duration};

pub fn run(args: &[String]) -> Result<(), String> {
    execute(args).map_err(|error| error.to_string())
}

fn execute(args: &[String]) -> Result<(), Box<dyn Error>> {
    let mut words = Vec::new();
    let mut db = PathBuf::from("out/library.sqlite");
    let mut title = None;
    let mut wait = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" => {
                db = args
                    .next()
                    .ok_or("Supply a library path after --db.")?
                    .into()
            }
            "--title" => title = Some(args.next().ok_or("Supply a title after --title.")?.as_str()),
            "--wait" => wait = true,
            flag if flag.starts_with("--") => {
                return Err(format!("Unknown download option {flag}.").into());
            }
            word => words.push(word),
        }
    }
    if wait && words.as_slice() != ["run"] {
        return Err("Use --wait with download run.".into());
    }
    if title.is_some() && !words.starts_with(&["add", "archive"]) {
        return Err("Use --title when adding a direct archive URL.".into());
    }

    let queue = Queue::open(&db)?;
    match words.as_slice() {
        ["list"] => print_json(&queue.list()?)?,
        ["catalog", url] => print_json(&queue.catalog(url)?)?,
        ["retry", id] => print_json(&queue.retry(id)?)?,
        ["replace-link", id, url] => print_json(&queue.replace_archive_link(id, url)?)?,
        ["credits", id] => print_json(&queue.refresh_chapter_credits(id)?)?,
        ["add", rest @ ..] => {
            let source = match rest {
                ["mangadex", id] => Source::MangaDex {
                    chapter: id.parse().map_err(|_| "Supply a valid MangaDex chapter UUID.")?,
                },
                ["opds", feed, id] => Source::Opds { feed: (*feed).into(), entry: (*id).into() },
                ["archive", url] => Source::Archive { url: (*url).into() },
                _ => return Err("Choose mangadex <chapter UUID>, opds <feed URL> <entry ID>, or archive <CBZ URL>.".into()),
            };
            print_json(&queue.enqueue(source, title)?)?;
        }
        ["run"] => {
            let jobs = run_jobs(&queue, wait)?;
            print_json(&jobs)?;
            if jobs
                .iter()
                .any(|j| matches!(j.state.as_str(), "interrupted" | "failed"))
            {
                return Err(
                    "Some downloads need another attempt. See the job reasons above.".into(),
                );
            }
        }
        _ => {
            return Err(
                "Choose download add, catalog, run, list, credits, replace-link or retry. See okuu --help."
                    .into(),
            );
        }
    }
    Ok(())
}

fn run_jobs(queue: &Queue, wait: bool) -> okuu_sources::Result<Vec<Job>> {
    loop {
        let jobs = queue.run()?;
        let deadline = jobs
            .iter()
            .filter(|j| j.state == "paused")
            .filter_map(|j| j.retry_at)
            .min();
        match deadline {
            Some(at) if wait => {
                eprintln!("Download queue paused until Unix time {at} ms.");
                let delay = at.saturating_sub(now_ms()).max(0) as u64;
                thread::sleep(Duration::from_millis(delay));
            }
            _ => return Ok(jobs),
        }
    }
}

fn print_json(value: &impl Serialize) -> serde_json::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}
