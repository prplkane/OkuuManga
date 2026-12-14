use okuu_kobo::{Device, Manager, Selection, discover};
use std::path::PathBuf;

pub fn run(args: &[String]) -> Result<(), String> {
    let Some((action, rest)) = args.split_first() else {
        return Err("Choose devices, status, preview, apply, repair or restore.".into());
    };
    if !["devices", "status", "preview", "apply", "repair", "restore"].contains(&action.as_str()) {
        return Err(format!("Unknown Kobo action '{action}'."));
    }
    let mut mount = None;
    let mut device_id = None;
    let mut db = PathBuf::from("out/library.sqlite");
    let mut cache = PathBuf::from("out/cache");
    let mut selection = Selection::default();
    let mut token = None;
    let mut free_first = false;
    let mut flags = rest.iter();
    while let Some(flag) = flags.next() {
        let mut value = || {
            flags
                .next()
                .cloned()
                .ok_or_else(|| format!("Missing value for {flag}."))
        };
        match flag.as_str() {
            "--mount" => mount = Some(PathBuf::from(value()?)),
            "--device" => device_id = Some(value()?),
            "--db" => db = PathBuf::from(value()?),
            "--cache-dir" => cache = PathBuf::from(value()?),
            "--volume" => selection.volumes.push(value()?),
            "--remove-finished" => selection.remove_finished = true,
            "--no-crop" => selection.auto_crop = Some(false),
            "--no-strip-slice" => selection.slice_long_strips = Some(false),
            "--allow-newer-schema" => selection.allow_newer_schema = true,
            "--profile" => selection.fallback_profile = Some(value()?),
            "--fxl-ext" => selection.extension = okuu_core::KepubExtension::FxlKepubEpub,
            "--preview-id" => token = Some(value()?),
            "--free-space-first" => free_first = true,
            _ => return Err(format!("Unknown Kobo option '{flag}'.")),
        }
    }
    let mut devices = if let Some(root) = mount {
        vec![Device::at(&root).map_err(|e| e.to_string())?]
    } else {
        discover()
    };
    if let Some(id) = device_id {
        devices.retain(|d| d.info.id == id);
    }
    let value = if action == "devices" {
        serde_json::to_value(devices.into_iter().map(|d| d.info).collect::<Vec<_>>())
    } else {
        if devices.len() != 1 {
            return Err(
                "Select one connected Kobo with --device <id> or --mount <directory>.".into(),
            );
        }
        let manager = Manager::open(devices.remove(0), &db, &cache).map_err(|e| e.to_string())?;
        match action.as_str() {
            "status" => serde_json::to_value(
                manager
                    .status(selection.allow_newer_schema)
                    .map_err(|e| e.to_string())?,
            ),
            "preview" => serde_json::to_value(manager.preview(&selection).map_err(transfer_error)?),
            "apply" => serde_json::to_value(
                manager
                    .apply(
                        &selection,
                        token
                            .as_deref()
                            .ok_or("Supply the reviewed --preview-id.")?,
                        free_first,
                    )
                    .map_err(transfer_error)?,
            ),
            "repair" => serde_json::to_value(
                manager
                    .repair(selection.allow_newer_schema)
                    .map_err(|e| e.to_string())?,
            ),
            "restore" => serde_json::to_value(manager.restore().map_err(|e| e.to_string())?),
            _ => unreachable!(),
        }
    }
    .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn transfer_error(error: okuu_kobo::Error) -> String {
    match error {
        okuu_kobo::Error::Pack(okuu_metadata::library::PackError::Library(e)) => {
            crate::library_error(&e)
        }
        other => other.to_string(),
    }
}
