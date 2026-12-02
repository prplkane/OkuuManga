use okuu_metadata::batch::{self, ApprovedSource, ImportResult, ReviewedSource};
use std::path::PathBuf;

#[tauri::command]
pub(super) async fn review_library_import(
    app: tauri::AppHandle,
    paths: Vec<PathBuf>,
    folder: Option<PathBuf>,
) -> Result<Vec<ReviewedSource>, String> {
    super::with_library(app, move |db| {
        let paths = match folder {
            Some(root) => batch::scan_folder(&root).map_err(|err| err.to_string())?,
            None => paths,
        };
        Ok(batch::review_sources(db, &paths))
    })
    .await
}

#[tauri::command]
pub(super) async fn import_reviewed_sources(
    app: tauri::AppHandle,
    sources: Vec<ApprovedSource>,
) -> Result<Vec<ImportResult>, String> {
    super::with_library(app, move |db| Ok(batch::import_reviewed(db, &sources))).await
}
