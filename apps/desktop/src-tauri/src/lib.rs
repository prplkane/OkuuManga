use std::path::{Path, PathBuf};

use okuu_core::{ConversionReport, KoboModelProfile, LibraryDb, ReadingDirection};
use okuu_metadata::library::{
    ConfirmedMatch, ItemEdits, LibraryPlan, PackError, ReplacedArchiveChoice,
    confirm_match_with_map, register_source, resolve_replaced_archive, save_edits,
    save_volume_edits,
};
use okuu_metadata::{
    MatchProposal, ONLINE_LOOKUP_NOTICE, OnlineMetadataClient, evaluate_match_proposal,
};
use outputs::RenderSettings;
use serde::{Deserialize, Serialize};
use tauri::Manager;
mod batch;
mod outputs;
mod preview;

#[derive(Debug, Serialize)]
pub struct QueuedImportItem {
    pub id: String,
    pub series_id: String,
    pub volume_key: String,
    pub source_label: String,
    pub source_version: String,
    pub authors: Vec<String>,
    pub title: String,
    pub series: String,
    pub series_index: f64,
    pub scan_group: Option<String>,
    pub reading_direction: ReadingDirection,
    pub user_locked: bool,
    pub uncertain_note: Option<String>,
    pub status: &'static str,
    pub pages_label: String,
    pub output_path: Option<String>,
    pub error_message: Option<String>,
}

fn queue_rows(
    db: &LibraryDb,
    plan: &LibraryPlan,
    settings: &RenderSettings,
) -> Result<Vec<QueuedImportItem>, String> {
    let volumes: std::collections::HashMap<_, _> = db
        .list_packed_volumes(&plan.series.id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|v| (v.volume_key, v.id))
        .collect();
    let options = settings.options(plan.series.reading_direction);
    let mut rows = Vec::new();
    for volume in &plan.volumes {
        let volume_id = volumes.get(&volume.volume_key).map(String::as_str);
        let cached = volumes
            .get(&volume.volume_key)
            .map(|id| plan.current_conversion(db, volume, id, &options))
            .transpose();
        let (report, error) = match cached {
            Ok(report) => (report.flatten(), None),
            Err(e) => (None, Some(e.to_string())),
        };
        for chapter in &volume.chapters {
            let source = &plan.sources[&chapter.id];
            // An unreadable archive marks its own row instead of failing the Library.
            let (replaced, check_error) = match db.archive_replaced(source, volume_id) {
                Ok(replaced) => (replaced, None),
                Err(e) => (false, Some(e.to_string())),
            };
            let error = check_error.or_else(|| error.clone());
            rows.push(QueuedImportItem {
                id: source.id.clone(),
                series_id: plan.series.id.clone(),
                volume_key: volume.volume_key.clone(),
                source_label: source.raw_name.clone(),
                source_version: source.source_fingerprint.clone(),
                authors: source.authors(&plan.series).to_vec(),
                title: volume.display_title.clone(),
                series: plan.series.title.clone(),
                series_index: volume.series_index,
                scan_group: source.scan_group.clone(),
                reading_direction: plan.series.reading_direction,
                user_locked: source.user_locked,
                uncertain_note: chapter.uncertainty_reason.clone(),
                status: if replaced {
                    "replaced"
                } else if error.is_some() {
                    "error"
                } else if report.is_some() {
                    "converted"
                } else {
                    "imported"
                },
                pages_label: report
                    .as_ref()
                    .map_or_else(|| "—".into(), |r| r.output_pages.to_string()),
                output_path: report.as_ref().map(|r| r.output_path.clone()),
                error_message: if replaced {
                    Some(
                        okuu_core::LibraryError::ReplacedArchive {
                            source_id: source.id.clone(),
                            name: source.raw_name.clone(),
                        }
                        .to_string(),
                    )
                } else {
                    error.clone()
                },
            });
        }
    }
    Ok(rows)
}

#[derive(Debug, Deserialize)]
pub struct ConvertItemRequest {
    #[serde(flatten)]
    edits: ItemEdits,
    #[serde(default)]
    other_edits: Vec<ItemEdits>,
    #[serde(flatten)]
    settings: RenderSettings,
}

#[derive(Debug, Serialize)]
struct ConvertedVolume {
    #[serde(flatten)]
    report: ConversionReport,
    member_ids: Vec<String>,
    library_items: Vec<QueuedImportItem>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum ConversionResult {
    Converted(Box<ConvertedVolume>),
    Replaced {
        replaced_source_id: String,
        message: String,
    },
}

mod downloads;
mod kobo;
mod readers;

fn database_path(app: &tauri::AppHandle) -> Result<PathBuf, tauri::Error> {
    Ok(app.path().app_data_dir()?.join("library.sqlite"))
}

async fn with_library<T: Send + 'static>(
    app: tauri::AppHandle,
    work: impl FnOnce(&LibraryDb) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let path = database_path(&app).map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let db = LibraryDb::open(&path).map_err(|e| e.to_string())?;
        work(&db)
    })
    .await
    .map_err(|e| format!("Library task failed: {e}"))?
}

#[tauri::command]
fn list_kobo_profiles() -> &'static [KoboModelProfile] {
    KoboModelProfile::all()
}

#[tauri::command]
fn get_online_lookup_notice() -> &'static str {
    ONLINE_LOOKUP_NOTICE
}

#[tauri::command]
async fn list_library_items(
    app: tauri::AppHandle,
    settings: Option<RenderSettings>,
) -> Result<Vec<QueuedImportItem>, String> {
    with_library(app, move |db| {
        let settings = settings.unwrap_or_default();
        let mut rows = Vec::new();
        for series in db.list_series().map_err(|e| e.to_string())? {
            let plan = LibraryPlan::load(db, &series.id).map_err(|e| e.to_string())?;
            rows.extend(queue_rows(db, &plan, &settings)?);
        }
        Ok(rows)
    })
    .await
}

/// The reader decides whether a replaced archive updates its book or becomes another book.
#[tauri::command]
async fn resolve_replaced_source(
    app: tauri::AppHandle,
    item_id: String,
    choice: ReplacedArchiveChoice,
) -> Result<(), String> {
    with_library(app, move |db| {
        resolve_replaced_archive(db, &item_id, choice)
            .map(drop)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn register_local_source(
    app: tauri::AppHandle,
    path: String,
    settings: Option<RenderSettings>,
) -> Result<QueuedImportItem, String> {
    with_library(app, move |db| {
        let source = register_source(db, Path::new(&path)).map_err(|e| e.to_string())?;
        let plan = LibraryPlan::load(db, &source.series_id).map_err(|e| e.to_string())?;
        queue_rows(db, &plan, &settings.unwrap_or_default())?
            .into_iter()
            .find(|row| row.id == source.id)
            .ok_or_else(|| "The imported source is missing from its volume plan.".into())
    })
    .await
}

#[tauri::command]
async fn lookup_series_metadata_online(
    app: tauri::AppHandle,
    query_title: String,
) -> Result<MatchProposal, String> {
    let path = database_path(&app).map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let client = OnlineMetadataClient::for_library(&path).map_err(|e| e.to_string())?;
        let mut combined = client.search_anilist(&query_title).unwrap_or_default();
        if let Ok(mut md) = client.search_mangadex(&query_title) {
            combined.append(&mut md);
        }
        Ok(evaluate_match_proposal(combined))
    })
    .await
    .map_err(|e| format!("Metadata worker failed: {e}"))?
}

#[tauri::command]
async fn save_item_preferences(
    app: tauri::AppHandle,
    edits: ItemEdits,
    settings: Option<RenderSettings>,
) -> Result<Vec<QueuedImportItem>, String> {
    with_library(app, move |db| {
        let id = save_edits(db, &edits).map_err(|e| e.to_string())?;
        queue_rows(
            db,
            &LibraryPlan::load(db, &id).map_err(|e| e.to_string())?,
            &settings.unwrap_or_default(),
        )
    })
    .await
}

#[tauri::command]
async fn confirm_series_match(
    app: tauri::AppHandle,
    item_id: String,
    series_id: String,
    candidate: ConfirmedMatch,
    settings: Option<RenderSettings>,
) -> Result<Vec<QueuedImportItem>, String> {
    let path = database_path(&app).map_err(|e| e.to_string())?;
    with_library(app, move |db| {
        let source = db.get_source_item(&item_id).map_err(|e| e.to_string())?;
        let map = if candidate.provider == "mangadex" {
            let id = uuid::Uuid::parse_str(&candidate.external_id)
                .map_err(|_| "Invalid MangaDex series ID.")?;
            OnlineMetadataClient::for_library(&path)
                .and_then(|client| {
                    client.fetch_mangadex_volume_map(&id.to_string(), &source.language)
                })
                .ok()
        } else {
            None
        };
        let plan = confirm_match_with_map(
            db,
            &item_id,
            &series_id,
            &candidate,
            map.as_ref().map(|m| (source.language.as_str(), m)),
        )
        .map_err(|e| e.to_string())?;
        queue_rows(db, &plan, &settings.unwrap_or_default())
    })
    .await
}

#[tauri::command]
async fn convert_registered_item(
    app: tauri::AppHandle,
    request: ConvertItemRequest,
) -> Result<ConversionResult, String> {
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("converted");
    with_library(app, move |db| {
        let sid = save_volume_edits(db, &request.edits, &request.other_edits)
            .map_err(|e| e.to_string())?;
        let (plan, volumes) = LibraryPlan::reconciled(db, &sid).map_err(|e| e.to_string())?;
        let target = plan
            .volume_for_source(&request.edits.item_id)
            .map_err(|e| e.to_string())?;
        let volume = volumes
            .iter()
            .find(|v| v.volume_key == target.volume_key)
            .ok_or("The volume is no longer in the library.")?;
        let options = request.settings.options(plan.series.reading_direction);
        let (report, _) = match plan.pack(db, volume, &cache, &options) {
            Ok(packed) => packed,
            Err(PackError::Library(
                ref e @ okuu_core::LibraryError::ReplacedArchive { ref source_id, .. },
            )) => {
                return Ok(ConversionResult::Replaced {
                    replaced_source_id: source_id.clone(),
                    message: e.to_string(),
                });
            }
            Err(e) => return Err(e.to_string()),
        };
        Ok(ConversionResult::Converted(Box::new(ConvertedVolume {
            report,
            member_ids: target.chapters.iter().map(|c| c.id.clone()).collect(),
            library_items: queue_rows(db, &plan, &request.settings)?,
        })))
    })
    .await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(readers::Folders::default())
        .manage(preview::PreviewCache::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let handle = app.handle();
            app.manage(downloads::Downloads::start(
                handle.clone(),
                database_path(handle)?,
            )?);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            batch::review_library_import,
            batch::import_reviewed_sources,
            outputs::open_library_output,
            preview::preview_library_page,
            preview::library_cover,
            downloads::download_snapshot,
            downloads::download_catalog,
            downloads::list_saved_catalogs,
            downloads::save_catalog,
            downloads::remove_catalog,
            downloads::browse_saved_catalog,
            downloads::search_discover_series,
            downloads::discover_cover,
            downloads::discover_series_feed,
            downloads::saved_discover_series,
            downloads::save_discover_series,
            downloads::download_missing,
            downloads::enqueue_download,
            downloads::refresh_chapter_credits,
            downloads::retry_download,
            downloads::replace_download_link,
            readers::reader_devices,
            readers::reader_set_name,
            readers::reader_choose_folder,
            readers::reader_catalog,
            readers::reader_check_pages,
            readers::reader_covers,
            readers::reader_author_review,
            readers::reader_author_apply,
            readers::reader_series_author_review,
            readers::reader_series_author_apply,
            readers::reader_eject,
            kobo::kobo_collections,
            kobo::kobo_collection_preview,
            kobo::kobo_collection_apply,
            readers::reader_preview_edit,
            readers::reader_apply,
            readers::reader_copy_file,
            kobo::kobo_status,
            kobo::kobo_verify_book,
            kobo::kobo_preview,
            kobo::kobo_apply,
            kobo::kobo_repair,
            kobo::kobo_restore,
            list_kobo_profiles,
            get_online_lookup_notice,
            list_library_items,
            register_local_source,
            resolve_replaced_source,
            lookup_series_metadata_online,
            save_item_preferences,
            confirm_series_match,
            convert_registered_item
        ])
        .run(tauri::generate_context!())
        .expect("error while running OkuuManga desktop application");
}
