use crate::{Reader, Result, error};
use std::path::Path;

impl Reader {
    pub(super) fn eject_volume(&self) -> Option<(char, String)> {
        #[cfg(windows)]
        {
            use std::path::{Component, Prefix};
            use windows_sys::Win32::Storage::FileSystem::{
                GetDriveTypeW, GetVolumeNameForVolumeMountPointW,
            };
            let root = self.root();
            if matches!(self, Self::Kobo(_)) && root.parent().is_some() {
                return None;
            }
            let Component::Prefix(p) = root.components().next()? else {
                return None;
            };
            let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = p.kind() else {
                return None;
            };
            let drive = char::from(letter.to_ascii_uppercase());
            if !drive.is_ascii_uppercase() {
                return None;
            }
            let mount: Vec<_> = format!("{drive}:\\")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let mut id = [0u16; 64];
            // Windows reports DRIVE_REMOVABLE as 2. Never offer to eject a PC disk or network share.
            if unsafe { GetDriveTypeW(mount.as_ptr()) } != 2
                || unsafe {
                    GetVolumeNameForVolumeMountPointW(
                        mount.as_ptr(),
                        id.as_mut_ptr(),
                        id.len() as u32,
                    )
                } == 0
            {
                return None;
            }
            Some((
                drive,
                String::from_utf16(&id[..id.iter().position(|c| *c == 0)?]).ok()?,
            ))
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    pub fn eject(&self, db: &Path, cache: &Path) -> Result<()> {
        self.verify_mount()?;
        let (drive, volume) = self
            .eject_volume()
            .ok_or_else(|| error("Choose a removable Windows reader volume to eject."))?;
        let _sync = if let Reader::Kobo(device) = self {
            let manager = okuu_kobo::Manager::open(device.clone(), db, cache)?;
            manager.check_idle_for_eject()?;
            Some(manager)
        } else {
            None
        };
        self.verify_mount()?;
        if self.eject_volume().as_ref() != Some(&(drive, volume.clone())) {
            return Err(error("The selected volume changed. Refresh My Reader."));
        }
        request_release(drive, &volume)
    }
}

#[cfg(windows)]
fn request_release(drive: char, volume: &str) -> Result<()> {
    use std::{os::windows::process::CommandExt, process::Command};
    let system = std::env::var_os("SystemRoot")
        .ok_or_else(|| error("Windows system directory is unavailable."))?;
    let shell = Path::new(&system).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let script = concat!(
        include_str!("eject.ps1"),
        "\ntry { Invoke-ReaderEject $env:OKUU_EJECT_DRIVE $env:OKUU_EJECT_VOLUME } catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }"
    );
    let result = Command::new(shell)
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("OKUU_EJECT_DRIVE", format!("{drive}:"))
        .env("OKUU_EJECT_VOLUME", volume)
        .creation_flags(0x08000000)
        .output()?;
    if !result.status.success() || String::from_utf8_lossy(&result.stdout).trim() != "RELEASED" {
        let detail = String::from_utf8_lossy(&result.stderr);
        return Err(error(if detail.trim().is_empty() {
            "Windows could not confirm safe removal. Refresh and retry."
        } else {
            detail.trim()
        }));
    }
    Ok(())
}
#[cfg(not(windows))]
fn request_release(_: char, _: &str) -> Result<()> {
    Err(error("Use the operating system to eject this reader."))
}
