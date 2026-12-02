use okuu_readers::{Reader, discover};
use std::path::PathBuf;

pub fn run(args: &[String]) -> Result<(), String> {
    let (action, rest) = args
        .split_first()
        .ok_or("Choose a reader action. See okuu --help.")?;
    let mut db = PathBuf::from("out/library.sqlite");
    let mut mount = None;
    let mut review = None;
    let mut file = None;
    let mut draft_path = None;
    let mut book = None;
    let mut author = None;
    let mut author_review = None;
    let mut flags = rest.iter();
    while let Some(flag) = flags.next() {
        let value = flags
            .next()
            .ok_or_else(|| format!("Missing value for {flag}."))?;
        match flag.as_str() {
            "--db" => db = PathBuf::from(value),
            "--mount" => mount = Some(PathBuf::from(value)),
            "--review" => review = Some(value),
            "--file" => file = Some(PathBuf::from(value)),
            "--draft" => draft_path = Some(PathBuf::from(value)),
            "--book" => book = Some(value.as_str()),
            "--author" => author = Some(value.as_str()),
            "--author-review" => author_review = Some(value.as_str()),
            _ => return Err(format!("Unknown reader option {flag}.")),
        }
    }
    let mut connected = if let Some(root) = mount {
        vec![Reader::at(&root).map_err(|e| e.to_string())?]
    } else {
        discover()
    };
    let value = if action == "devices" {
        serde_json::to_value(connected.iter().map(Reader::info).collect::<Vec<_>>())
    } else {
        if connected.len() != 1 {
            return Err("Select a connected reader with --mount <books folder>.".into());
        }
        let reader = connected.remove(0);
        let cache = db.with_file_name("cache");
        match action.as_str() {
            "collections" | "collection-preview" | "collection-apply" => {
                let Reader::Kobo(device) = reader else {
                    return Err("Native collections require a Kobo catalog.".into());
                };
                let manager =
                    okuu_kobo::Manager::open(device, &db, &cache).map_err(|e| e.to_string())?;
                if action == "collections" {
                    serde_json::to_value(manager.collections().map_err(|e| e.to_string())?)
                } else {
                    let path =
                        draft_path.ok_or("Supply a collection membership --draft JSON file.")?;
                    let draft =
                        serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
                            .map_err(|e| e.to_string())?;
                    if action == "collection-preview" {
                        serde_json::to_value(
                            manager
                                .preview_collection(&draft)
                                .map_err(|e| e.to_string())?,
                        )
                    } else {
                        serde_json::to_value(
                            manager
                                .apply_collection(
                                    &draft,
                                    review.ok_or("Supply the --review token from the preview.")?,
                                )
                                .map_err(|e| e.to_string())?,
                        )
                    }
                }
            }
            "author-preview" => serde_json::to_value(
                reader
                    .preview_author(&db, book.ok_or("Supply --book <id>.")?, author)
                    .map_err(|e| e.to_string())?,
            ),
            "author-apply" => serde_json::to_value(
                reader
                    .apply_author(
                        &db,
                        &cache,
                        book.ok_or("Supply --book <id>.")?,
                        author.ok_or("Supply the reviewed --author name.")?,
                        review.ok_or("Supply the --review token.")?,
                    )
                    .map_err(|e| e.to_string())?,
            ),
            "series-author-preview" | "series-author-apply" => {
                let id = book.ok_or("Supply --book <id>.")?;
                let name = author.ok_or("Supply the reviewed --author name.")?;
                let anchor = author_review
                    .ok_or("Supply --author-review from the individual author preview.")?;
                if action == "series-author-preview" {
                    serde_json::to_value(
                        reader
                            .preview_series_authors(&db, id, name, anchor)
                            .map_err(|e| e.to_string())?,
                    )
                } else {
                    serde_json::to_value(
                        reader
                            .apply_series_authors(
                                &db,
                                &cache,
                                id,
                                name,
                                anchor,
                                review
                                    .ok_or("Supply --review from the matching chapters preview.")?,
                            )
                            .map_err(|e| e.to_string())?,
                    )
                }
            }
            "eject" => {
                reader.eject(&db, &cache).map_err(|e| e.to_string())?;
                serde_json::to_value("Safe to unplug")
            }
            "catalog" => serde_json::to_value(reader.catalog(&db).map_err(|e| e.to_string())?),
            "check-pages" => {
                serde_json::to_value(reader.catalog_with_pages(&db).map_err(|e| e.to_string())?)
            }
            "apply" => serde_json::to_value(
                reader
                    .apply(
                        &db,
                        &db.with_file_name("cache"),
                        review.ok_or("Supply the reviewed --review token.")?,
                        None,
                    )
                    .map_err(|e| e.to_string())?,
            ),
            "copy" => serde_json::to_value(
                reader
                    .copy_file(&file.ok_or("Supply a --file to copy.")?)
                    .map_err(|e| e.to_string())?,
            ),
            _ => return Err(format!("Unknown reader action {action}.")),
        }
    }
    .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
    );
    Ok(())
}
