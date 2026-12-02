use super::{outputs::RenderSettings, with_library};
use base64::{Engine, engine::general_purpose::STANDARD};
use okuu_converter::{
    archive::source_page,
    preview::{self, PagePreview},
};
use okuu_core::{KoboModelProfile, LibraryDb, ReadingDirection, thumbs};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::Mutex};
use tauri::Manager;

struct CachedPage {
    key: [u8; 32],
    page: PagePreview,
}
#[derive(Default)]
pub(super) struct PreviewCache(Mutex<Option<CachedPage>>);
#[derive(Serialize)]
pub(super) struct PageComparison {
    source_name: String,
    source_pages: usize,
    source_width: u32,
    source_height: u32,
    source_image: String,
    profile_name: String,
    output_width: u32,
    output_height: u32,
    output_parts: usize,
    output_image: String,
}
fn data_url(media: &str, bytes: &[u8]) -> String {
    format!("data:{media};base64,{}", STANDARD.encode(bytes))
}
fn source_path(db: &LibraryDb, id: &str) -> Result<PathBuf, String> {
    let item = db.get_source_item(id).map_err(|e| e.to_string())?;
    if item.source_missing {
        return Err("This source is unavailable. Reconnect or reimport the original file.".into());
    }
    Ok(item.source_path.into())
}
#[tauri::command]
pub(super) async fn preview_library_page(
    app: tauri::AppHandle,
    item_id: String,
    index: usize,
    part: usize,
    settings: RenderSettings,
    direction: ReadingDirection,
) -> Result<PageComparison, String> {
    with_library(app.clone(), move |db| {
        let (raw, total) =
            source_page(&source_path(db, &item_id)?, index).map_err(|e| e.to_string())?;
        let source_name = raw.entry_name.clone();
        let options = settings.options(direction);
        let mut hash = Sha256::new();
        hash.update(serde_json::to_vec(&options).map_err(|e| e.to_string())?);
        hash.update(&raw.bytes);
        let key = hash.finalize().into();
        let state = app.state::<PreviewCache>();
        let mut cache = state.0.lock().map_err(|_| "Page preview is unavailable.")?;
        if cache.as_ref().is_none_or(|v| v.key != key) {
            *cache = None;
            *cache = Some(CachedPage {
                key,
                page: preview::render_page(raw, &options).map_err(|e| e.to_string())?,
            });
        }
        let page = &cache.as_ref().unwrap().page;
        let frame = page
            .outputs
            .get(part)
            .ok_or("Choose an available output page.")?;
        let profile =
            KoboModelProfile::by_id(&options.profile_id).ok_or("Unknown reader model.")?;
        Ok(PageComparison {
            source_name,
            source_pages: total,
            source_width: page.source_width,
            source_height: page.source_height,
            source_image: data_url(page.source.media_type, &page.source.bytes),
            profile_name: profile.display_name.into(),
            output_width: frame.width,
            output_height: frame.height,
            output_parts: page.outputs.len(),
            output_image: data_url(frame.media_type, &frame.bytes),
        })
    })
    .await
}
#[tauri::command]
pub(super) async fn library_cover(
    app: tauri::AppHandle,
    item_id: String,
) -> Result<String, String> {
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("covers");
    with_library(app, move |db| {
        // The fingerprint follows the source's bytes, so a saved cover also shows while its drive is away.
        let fingerprint = db
            .get_source_item(&item_id)
            .map_err(|e| e.to_string())?
            .source_fingerprint;
        let key = format!("library-cover-240\0{fingerprint}");
        if let Some(jpg) = thumbs::load(&cache, &key) {
            return Ok(data_url("image/jpeg", &jpg));
        }
        let (raw, _) = source_page(&source_path(db, &item_id)?, 0).map_err(|e| e.to_string())?;
        let image = preview::thumbnail(&raw, 240).map_err(|e| e.to_string())?;
        // The cover is still shown when the cache folder cannot be written.
        let _ = thumbs::store(&cache, &key, &image.bytes);
        Ok(data_url(image.media_type, &image.bytes))
    })
    .await
}
