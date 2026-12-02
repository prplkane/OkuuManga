use okuu_kobo::{Manager, Preview, RepairResult, Selection, Status};
use tauri::Manager as _;

async fn with_device<T: Send + 'static>(
    app: tauri::AppHandle,
    id: String,
    work: impl FnOnce(Manager) -> okuu_kobo::Result<T> + Send + 'static,
) -> Result<T, String> {
    let db = super::database_path(&app).map_err(|e| e.to_string())?;
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("converted");
    tauri::async_runtime::spawn_blocking(move || {
        let access = app.state::<super::readers::Folders>();
        // Status and collections both open a Manager with an exclusive sync file lock.
        // Queue the app's requests before acquiring it, including on first connection.
        let _exclusive = access.1.write().map_err(|_| "Reader access is busy.")?;
        let okuu_readers::Reader::Kobo(device) = super::readers::selected(&app, &id)? else {
            return Err("This reader uses folder transfers.".into());
        };
        work(Manager::open(device, &db, &cache).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn kobo_collections(
    app: tauri::AppHandle,
    device_id: String,
) -> Result<okuu_kobo::Collections, String> {
    with_device(app, device_id, |m| m.collections()).await
}
#[tauri::command]
pub async fn kobo_collection_preview(
    app: tauri::AppHandle,
    device_id: String,
    draft: okuu_kobo::CollectionDraft,
) -> Result<okuu_kobo::CollectionReview, String> {
    with_device(app, device_id, move |m| m.preview_collection(&draft)).await
}
#[tauri::command]
pub async fn kobo_collection_apply(
    app: tauri::AppHandle,
    device_id: String,
    draft: okuu_kobo::CollectionDraft,
    token: String,
) -> Result<RepairResult, String> {
    with_device(app, device_id, move |m| m.apply_collection(&draft, &token)).await
}

#[tauri::command]
pub async fn kobo_status(
    app: tauri::AppHandle,
    device_id: String,
    allow_newer: bool,
) -> Result<Status, String> {
    with_device(app, device_id, move |m| m.status(allow_newer)).await
}

#[tauri::command]
pub async fn kobo_preview(
    app: tauri::AppHandle,
    device_id: String,
    selection: Selection,
) -> Result<Preview, String> {
    with_device(app, device_id, move |m| m.preview(&selection)).await
}

#[tauri::command]
pub async fn kobo_apply(
    app: tauri::AppHandle,
    device_id: String,
    selection: Selection,
    token: String,
    free_first: bool,
) -> Result<Preview, String> {
    with_device(app, device_id, move |m| {
        m.apply(&selection, &token, free_first)
    })
    .await
}

#[tauri::command]
pub async fn kobo_repair(
    app: tauri::AppHandle,
    device_id: String,
    allow_newer: bool,
) -> Result<RepairResult, String> {
    with_device(app, device_id, move |m| m.repair(allow_newer)).await
}

#[tauri::command]
pub async fn kobo_restore(app: tauri::AppHandle, device_id: String) -> Result<usize, String> {
    with_device(app, device_id, |m| m.restore()).await
}
