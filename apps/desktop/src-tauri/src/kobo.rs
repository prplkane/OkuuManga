use okuu_kobo::{Manager, Preview, RepairResult, Selection, Status};
use tauri::Manager as _;

fn manager(app: &tauri::AppHandle, id: &str) -> okuu_readers::Result<Manager> {
    let db = super::database_path(app)?;
    let cache = app.path().app_cache_dir()?.join("converted");
    let okuu_readers::Reader::Kobo(device) = super::readers::selected(app, id)? else {
        return Err("This reader uses folder transfers.".into());
    };
    Ok(Manager::open(device, &db, &cache)?)
}

async fn with_device<T: Send + 'static>(
    app: tauri::AppHandle,
    id: String,
    work: impl FnOnce(Manager) -> okuu_kobo::Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<super::readers::Folders>();
        let _exclusive = state.access.write().map_err(|_| "Reader access is busy.")?;
        work(manager(&app, &id).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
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
    verify: Option<bool>,
) -> Result<Status, String> {
    with_device(app, device_id, move |m| {
        if verify.unwrap_or(true) {
            m.status(allow_newer)
        } else {
            m.browse_status(allow_newer)
        }
    })
    .await
}

#[tauri::command]
pub async fn kobo_verify_book(
    app: tauri::AppHandle,
    device_id: String,
    volume_id: String,
) -> Result<(), String> {
    super::readers::managing(app, move |app| {
        manager(app, &device_id)?.verify_status_book(&volume_id)?;
        Ok(())
    })
    .await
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
