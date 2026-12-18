use okuu_readers::{Applied, Catalog, Info, ManualEdit, Reader, Suggestion, discover};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Mutex, RwLock},
};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

#[derive(Default)]
pub struct Folders {
    known: Mutex<BTreeMap<String, PathBuf>>,
    pub(crate) access: RwLock<()>,
    manager: Mutex<()>,
}

#[derive(serde::Serialize)]
pub struct NamedReader {
    #[serde(flatten)]
    info: Info,
    nickname: Option<String>,
}

fn named_reader(reader: &Reader, db: &okuu_core::LibraryDb) -> okuu_readers::Result<NamedReader> {
    Ok(NamedReader {
        nickname: db.reader_name(reader.id())?,
        info: reader.info(),
    })
}

fn connected(app: &AppHandle) -> Result<Vec<Reader>, String> {
    let mut found = discover();
    let folders = app.state::<Folders>();
    let mut known = folders
        .known
        .lock()
        .map_err(|_| "Reader selection is busy.")?;
    known.retain(|id, path| {
        let Ok(reader) = Reader::at(path) else {
            return false;
        };
        if reader.id() != id {
            return false;
        }
        if !found.iter().any(|d| d.root() == reader.root()) {
            found.push(reader);
        }
        true
    });
    Ok(found)
}

pub(crate) fn selected(app: &AppHandle, id: &str) -> Result<Reader, String> {
    let mut matches = connected(app)?.into_iter().filter(|d| d.id() == id);
    let device = matches
        .next()
        .ok_or("The selected reader disconnected. Refresh My Reader.")?;
    if matches.next().is_some() {
        return Err("Two mounts report the same reader. Select a single mount.".into());
    }
    Ok(device)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> okuu_readers::Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || work().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn reader_devices(app: AppHandle) -> Result<Vec<NamedReader>, String> {
    blocking(move || {
        let db = okuu_core::LibraryDb::open(&super::database_path(&app)?)?;
        connected(&app)?
            .iter()
            .map(|r| named_reader(r, &db))
            .collect()
    })
    .await
}

async fn reading<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppHandle) -> okuu_readers::Result<T> + Send + 'static,
) -> Result<T, String> {
    blocking(move || {
        let state = app.state::<Folders>();
        let _read = state.access.read().map_err(|_| "Reader access is busy.")?;
        work(&app)
    })
    .await
}

/// These operations use the Manager's per-reader file lock. Serialize them
/// while still letting catalog and cover reads proceed during a long hash.
pub(crate) async fn managing<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppHandle) -> okuu_readers::Result<T> + Send + 'static,
) -> Result<T, String> {
    reading(app, move |app| {
        let state = app.state::<Folders>();
        let _manager = state.manager.lock().map_err(|_| "Reader access is busy.")?;
        work(app)
    })
    .await
}

#[tauri::command]
pub async fn reader_choose_folder(app: AppHandle) -> Result<Option<NamedReader>, String> {
    blocking(move || {
        let Some(path) = app
            .dialog()
            .file()
            .set_title("Choose the folder where this reader keeps books")
            .blocking_pick_folder()
        else {
            return Ok(None);
        };
        let reader = Reader::at(&path.into_path()?)?;
        app.state::<Folders>()
            .known
            .lock()
            .map_err(|_| "Reader selection is busy.")?
            .insert(reader.id().into(), reader.root().to_owned());
        let db = okuu_core::LibraryDb::open(&super::database_path(&app)?)?;
        Ok(Some(named_reader(&reader, &db)?))
    })
    .await
}

#[tauri::command]
pub async fn reader_set_name(
    app: AppHandle,
    device_id: String,
    name: String,
) -> Result<Option<String>, String> {
    reading(app, move |app| {
        let reader = selected(app, &device_id)?;
        let db = okuu_core::LibraryDb::open(&super::database_path(app)?)?;
        Ok(db.set_reader_name(reader.id(), &name)?)
    })
    .await
}

#[tauri::command]
pub async fn reader_catalog(app: AppHandle, device_id: String) -> Result<Catalog, String> {
    reading(app, move |app| {
        selected(app, &device_id)?.catalog(&super::database_path(app)?)
    })
    .await
}

#[tauri::command]
pub async fn reader_check_pages(app: AppHandle, device_id: String) -> Result<Catalog, String> {
    reading(app, move |app| {
        selected(app, &device_id)?.catalog_with_pages(&super::database_path(app)?)
    })
    .await
}

#[tauri::command]
pub async fn reader_covers(
    app: AppHandle,
    device_id: String,
    ids: Vec<String>,
) -> Result<BTreeMap<String, String>, String> {
    reading(app, move |app| {
        selected(app, &device_id)?.covers(
            &super::database_path(app)?,
            &app.path().app_cache_dir()?.join("covers"),
            &ids,
        )
    })
    .await
}

#[tauri::command]
pub async fn reader_preview_edit(
    app: AppHandle,
    device_id: String,
    draft: ManualEdit,
) -> Result<Suggestion, String> {
    reading(app, move |app| {
        selected(app, &device_id)?.preview_edit(&super::database_path(app)?, &draft)
    })
    .await
}

#[tauri::command]
pub async fn reader_apply(
    app: AppHandle,
    device_id: String,
    token: String,
    draft: Option<ManualEdit>,
) -> Result<Applied, String> {
    managing(app, move |app| {
        selected(app, &device_id)?.apply(
            &super::database_path(app)?,
            &app.path().app_cache_dir()?.join("converted"),
            &token,
            draft.as_ref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn reader_copy_file(app: AppHandle, device_id: String) -> Result<Option<bool>, String> {
    reading(app, move |app| {
        let reader = selected(app, &device_id)?;
        if !matches!(reader, Reader::Folder(_)) {
            return Err("Choose a mounted book folder to copy a file.".into());
        }
        let Some(file) = app
            .dialog()
            .file()
            .set_title("Copy a book into the selected reader folder")
            .add_filter("Book files", okuu_readers::FORMATS)
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        reader.copy_file(&file.into_path()?).map(Some)
    })
    .await
}

#[tauri::command]
pub async fn reader_author_review(
    app: AppHandle,
    device_id: String,
    id: String,
    replacement: Option<String>,
) -> Result<okuu_readers::AuthorReview, String> {
    reading(app, move |app| {
        selected(app, &device_id)?.preview_author(
            &super::database_path(app)?,
            &id,
            replacement.as_deref(),
        )
    })
    .await
}
#[tauri::command]
pub async fn reader_author_apply(
    app: AppHandle,
    device_id: String,
    id: String,
    name: String,
    token: String,
) -> Result<Applied, String> {
    managing(app, move |app| {
        selected(app, &device_id)?.apply_author(
            &super::database_path(app)?,
            &app.path().app_cache_dir()?.join("converted"),
            &id,
            &name,
            &token,
        )
    })
    .await
}
#[tauri::command]
pub async fn reader_series_author_review(
    app: AppHandle,
    device_id: String,
    id: String,
    name: String,
    author_token: String,
) -> Result<okuu_readers::SeriesAuthorReview, String> {
    reading(app, move |app| {
        selected(app, &device_id)?.preview_series_authors(
            &super::database_path(app)?,
            &id,
            &name,
            &author_token,
        )
    })
    .await
}
#[tauri::command]
pub async fn reader_series_author_apply(
    app: AppHandle,
    device_id: String,
    id: String,
    name: String,
    author_token: String,
    token: String,
) -> Result<Applied, String> {
    managing(app, move |app| {
        selected(app, &device_id)?.apply_series_authors(
            &super::database_path(app)?,
            &app.path().app_cache_dir()?.join("converted"),
            &id,
            &name,
            &author_token,
            &token,
        )
    })
    .await
}
#[tauri::command]
pub async fn reader_eject(app: AppHandle, device_id: String) -> Result<(), String> {
    blocking(move || {
        let state = app.state::<Folders>();
        let _exclusive = state.access.write().map_err(|_| "Reader access is busy.")?;
        selected(&app, &device_id)?.eject(
            &super::database_path(&app)?,
            &app.path().app_cache_dir()?.join("converted"),
        )
    })
    .await
}
