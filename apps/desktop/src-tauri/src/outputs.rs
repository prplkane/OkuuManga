use std::path::Path;

use okuu_core::{ConversionOptions, KepubExtension, LibraryDb, ReadingDirection, SpreadMode};
use okuu_metadata::library::LibraryPlan;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub(super) struct RenderSettings {
    profile_id: String,
    spread_mode: SpreadMode,
    extension: KepubExtension,
    auto_crop: bool,
    slice_long_strips: bool,
    neutral_contrast: bool,
}

impl Default for RenderSettings {
    fn default() -> Self {
        let options = ConversionOptions::default();
        Self {
            profile_id: options.profile_id,
            spread_mode: options.spread_mode,
            extension: options.extension,
            auto_crop: options.auto_crop,
            slice_long_strips: options.slice_long_strips,
            neutral_contrast: false,
        }
    }
}

impl RenderSettings {
    pub(super) fn options(&self, direction: ReadingDirection) -> ConversionOptions {
        let defaults = ConversionOptions::default();
        ConversionOptions {
            profile_id: self.profile_id.clone(),
            spread_mode: self.spread_mode,
            extension: self.extension,
            auto_crop: self.auto_crop,
            slice_long_strips: self.slice_long_strips,
            gamma: if self.neutral_contrast {
                1.0
            } else {
                defaults.gamma
            },
            reading_direction: direction,
            ..defaults
        }
    }
}

pub(super) fn current_output(
    db: &LibraryDb,
    item_id: &str,
    settings: &RenderSettings,
) -> Result<std::path::PathBuf, String> {
    let source = db.get_source_item(item_id).map_err(|e| e.to_string())?;
    let plan = LibraryPlan::load(db, &source.series_id).map_err(|e| e.to_string())?;
    let target = plan
        .volume_for_source(&source.id)
        .map_err(|e| e.to_string())?;
    let volume = db
        .list_packed_volumes(&source.series_id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|v| v.volume_key == target.volume_key)
        .ok_or("Convert this volume first.")?;
    let report = plan
        .current_conversion(
            db,
            target,
            &volume.id,
            &settings.options(plan.series.reading_direction),
        )
        .map_err(|e| e.to_string())?
        .ok_or("Convert this volume for the current settings first.")?;
    let file = Path::new(&report.output_path);
    if !report.verify_output().map_err(|e| e.to_string())?
        || !file.is_file()
        || !file
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".kepub.epub"))
    {
        return Err("The converted KEPUB is unavailable. Convert the volume again.".into());
    }
    file.canonicalize().map_err(|e| e.to_string())
}

#[tauri::command]
pub(super) async fn open_library_output(
    app: tauri::AppHandle,
    item_id: String,
    settings: RenderSettings,
) -> Result<String, String> {
    super::with_library(app, move |db| {
        open_book(&current_output(db, &item_id, &settings)?)
    })
    .await
}

#[cfg(windows)]
fn open_book(path: &Path) -> Result<String, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    fn open(path: &Path) -> isize {
        let name: Vec<u16> = dunce::simplified(path)
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        // A single Unicode filename is passed directly to the Windows file association.
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                windows_sys::core::w!("open"),
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            ) as isize
        }
    }
    if open(path) > 32 {
        return Ok("Opened the converted book.".into());
    }
    if let Some(parent) = path.parent()
        && open(parent) > 32
    {
        return Ok("Opened the output folder. Choose an EPUB reader to open the book.".into());
    }
    Err("Windows could not open the book or its output folder.".into())
}

#[cfg(not(windows))]
fn open_book(path: &Path) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(target_os = "macos"))]
    let program = "xdg-open";
    std::process::Command::new(program)
        .arg(path)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok("Opened the converted book.".into())
}
