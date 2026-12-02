use crate::{Error, Result, fail, key};
use okuu_core::KoboModelProfile;
use serde::Serialize;
use std::{
    collections::HashSet,
    env, fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone, Serialize)]
pub struct DeviceInfo {
    pub id: String,
    pub model: String,
    pub profile_id: Option<String>,
    pub firmware: String,
}

#[derive(Debug, Clone)]
pub struct Device {
    root: PathBuf,
    pub info: DeviceInfo,
}

// Refuse links (including Windows junctions) at each component on the device.
pub(crate) fn plain(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            #[cfg(windows)]
            let link = std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0;
            #[cfg(not(windows))]
            let link = m.file_type().is_symlink();
            if link || !(m.is_file() || m.is_dir()) {
                return fail("A Kobo path is a link or special file. Operation stopped.");
            }
            Ok(Some(m))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

impl Device {
    pub fn at(root: &Path) -> Result<Self> {
        let root = fs::canonicalize(root)?;
        let kobo = root.join(".kobo");
        if !plain(&kobo)?.is_some_and(|m| m.is_dir()) {
            return fail("Kobo disconnected or missing .kobo directory.");
        }
        let version = kobo.join("version");
        if !plain(&version)?.is_some_and(|m| m.is_file() && m.len() <= 4096) {
            return fail("Kobo disconnected or invalid .kobo/version.");
        }
        let mut data = String::new();
        fs::File::open(version)?
            .take(4097)
            .read_to_string(&mut data)?;
        let line = data.trim();
        let serial = line.split(',').next().unwrap_or("").trim();
        let parsed = KoboModelProfile::detect_from_version_line(line)
            .filter(|v| {
                serial.len() > 4
                    && serial.len() <= 128
                    && serial.is_ascii()
                    && !serial.chars().any(char::is_control)
                    && !v.firmware_version.is_empty()
                    && !line.contains(['\r', '\n'])
            })
            .ok_or_else(|| Error::Message("Invalid Kobo version record.".into()))?;
        let profile = parsed.matched_profile_id.and_then(KoboModelProfile::by_id);
        let info = DeviceInfo {
            id: key(format!("OkuuManga Kobo device\0{serial}")),
            model: profile
                .map_or("Unrecognized Kobo", |p| p.display_name)
                .into(),
            profile_id: parsed.matched_profile_id.map(String::from),
            firmware: parsed.firmware_version,
        };
        Ok(Self { root, info })
    }

    pub(crate) fn verify(&self) -> Result<()> {
        if Self::at(&self.root)?.info.id != self.info.id {
            return fail("The reader at this mount changed. Reconnect the selected Kobo.");
        }
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn database(&self) -> Result<PathBuf> {
        self.verify()?;
        let base = self.root.join(".kobo");
        for name in [
            "KoboReader.sqlite",
            "KoboReader.sqlite-wal",
            "KoboReader.sqlite-shm",
            "KoboReader.sqlite-journal",
        ] {
            if plain(&base.join(name))?.is_some_and(|m| !m.is_file()) {
                return fail("Unexpected Kobo database file type.");
            }
        }
        Ok(base.join("KoboReader.sqlite"))
    }

    pub(crate) fn book_path(&self, relative: &str, create_parents: bool) -> Result<PathBuf> {
        self.verify()?;
        let parts: Vec<_> = relative.split('/').collect();
        if parts.len() != 3
            || parts[0] != "OkuuManga"
            || !parts[2].ends_with(".kepub.epub")
            || parts[1..].iter().any(|s| {
                s.is_empty()
                    || s.len() > 96
                    || s.starts_with('.')
                    || s.ends_with('.')
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
            })
            || Path::new(relative)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return fail("Invalid managed book path in library ledger.");
        }
        let mut path = self.root.clone();
        for component in &parts[..2] {
            path.push(component);
            match plain(&path)? {
                Some(m) if !m.is_dir() => {
                    return fail("A managed book directory is occupied by a file.");
                }
                None if create_parents => fs::create_dir(&path)?,
                _ => (),
            }
        }
        path.push(parts[2]);
        if plain(&path)?.is_some_and(|m| !m.is_file()) {
            return fail("A managed book path is occupied by a directory.");
        }
        Ok(path)
    }
}

pub fn discover_at(roots: impl IntoIterator<Item = PathBuf>) -> Vec<Device> {
    let mut seen = HashSet::new();
    roots
        .into_iter()
        .filter_map(|r| Device::at(&r).ok())
        .filter(|d| seen.insert(d.root.clone()))
        .collect()
}

pub fn discover() -> Vec<Device> {
    // A native launch override also lets integration tests exercise discovery without scanning personal drives.
    if let Some(roots) = env::var_os("OKUU_KOBO_MOUNTS") {
        return discover_at(env::split_paths(&roots));
    }
    discover_at(mounts())
}

#[cfg(windows)]
fn mounts() -> Vec<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| {
            let root = format!("{}:\\", char::from(b'A' + i));
            let wide: Vec<_> = root.encode_utf16().chain(Some(0)).collect();
            matches!(unsafe { GetDriveTypeW(wide.as_ptr()) }, 2 | 3).then(|| PathBuf::from(root))
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn mounts() -> Vec<PathBuf> {
    fs::read_dir("/Volumes")
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect()
}

#[cfg(target_os = "linux")]
fn mounts() -> Vec<PathBuf> {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let listing = fs::read("/proc/self/mountinfo").unwrap_or_default();
    listing
        .split(|&b| b == b'\n')
        .filter_map(|line| {
            let field = line.split(|&b| b == b' ').nth(4)?;
            let mut decoded = Vec::new();
            let mut i = 0;
            while i < field.len() {
                let escaped = match field.get(i..i + 4) {
                    Some(br"\040") => Some(b' '),
                    Some(br"\011") => Some(b'\t'),
                    Some(br"\012") => Some(b'\n'),
                    Some(br"\134") => Some(b'\\'),
                    _ => None,
                };
                if let Some(byte) = escaped {
                    decoded.push(byte);
                    i += 4;
                } else {
                    decoded.push(field[i]);
                    i += 1;
                }
            }
            Some(PathBuf::from(OsString::from_vec(decoded)))
        })
        .collect()
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn mounts() -> Vec<PathBuf> {
    Vec::new()
}
