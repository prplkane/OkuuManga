use crate::{Result, digest, error};
use okuu_core::reader::ReaderBook;
use rusqlite::{Connection, OpenFlags, params};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

pub const FORMATS: &[&str] = &[
    "epub", "kepub", "pdf", "cbz", "cbr", "mobi", "azw", "azw3", "fb2", "djvu", "txt",
];

#[derive(Clone)]
pub struct Folder {
    pub(crate) root: PathBuf,
    pub(crate) id: String,
}

#[cfg(windows)]
fn directory_key(root: &Path) -> Result<String> {
    use std::{
        mem::MaybeUninit,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
    };
    let dir = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)?;
    let mut info = MaybeUninit::uninit();
    if unsafe { GetFileInformationByHandle(dir.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let info = unsafe { info.assume_init() };
    // FAT can return a zero file index. Keep the relative directory in the identity as well.
    let suffix: PathBuf = root
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(p) => Some(p),
            _ => None,
        })
        .collect();
    Ok(format!(
        "{}:{}:{}:{}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        suffix.to_string_lossy().to_lowercase()
    ))
}

#[cfg(unix)]
fn directory_key(root: &Path) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(root)?;
    Ok(format!("{}:{}", meta.dev(), meta.ino()))
}

pub(crate) fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| FORMATS.contains(&s.to_ascii_lowercase().as_str()))
}

fn title(name: &str) -> String {
    for suffix in [".fxl.kepub.epub", ".kepub.epub"] {
        if name.to_ascii_lowercase().ends_with(suffix) {
            return name[..name.len() - suffix.len()].into();
        }
    }
    Path::new(name)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl Folder {
    pub(crate) fn new(root: &Path) -> Result<Self> {
        if !root.is_dir() || linked(&fs::symlink_metadata(root)?) {
            return Err(error("Choose a mounted book folder."));
        }
        let root = fs::canonicalize(root)?;
        Ok(Self {
            id: digest(format!("folder\0{}", directory_key(&root)?)),
            root,
        })
    }
    pub(crate) fn verify(&self) -> Result<()> {
        if Self::new(&self.root)?.id != self.id {
            return Err(error(
                "The selected folder changed. Choose the reader again.",
            ));
        }
        Ok(())
    }
    pub(crate) fn books(&self) -> Result<(Vec<ReaderBook>, usize)> {
        self.verify()?;
        let mut pending = vec![self.root.clone()];
        let mut books = Vec::new();
        let mut skipped = 0;
        while let Some(parent) = pending.pop() {
            let entries = match fs::read_dir(&parent) {
                Ok(v) => v,
                Err(_) if parent != self.root => {
                    skipped += 1;
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    skipped += 1;
                    continue;
                };
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    skipped += 1;
                    continue;
                };
                let lower = name.to_ascii_lowercase();
                if name.starts_with(['.', '$'])
                    || matches!(lower.as_str(), "system volume information" | "lost+found")
                    || lower.ends_with(".sdr")
                {
                    continue;
                }
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    skipped += 1;
                    continue;
                };
                if linked(&meta) {
                    continue;
                }
                if meta.is_dir() {
                    pending.push(path);
                    continue;
                }
                if !meta.is_file() || !supported(&path) {
                    continue;
                }
                let relative = path.strip_prefix(&self.root).expect("walked below root");
                let file_key = relative
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/");
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|s| s.as_secs())
                    .unwrap_or(0);
                books.push(ReaderBook {
                    author: None,
                    id: digest(format!("{file_key}\0{}\0{mtime}", meta.len())),
                    title: title(name),
                    series: None,
                    number: None,
                    folder: file_key.rsplit_once('/').map(|(p, _)| p.into()),
                    relative_path: Some(relative.to_owned()),
                    state: None,
                    percent: None,
                    editable: true,
                });
            }
        }
        self.verify()?;
        Ok((books, skipped))
    }

    pub(crate) fn labels(&self, db: &Path, books: &mut [ReaderBook]) -> Result<()> {
        if !db.try_exists()? {
            return Ok(());
        }
        let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        if !conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='reader_labels')", [], |r| r.get::<_,bool>(0))? {return Ok(());}
        let mut stmt =
            conn.prepare("SELECT book,title,series,number FROM reader_labels WHERE reader=?1")?;
        let rows = stmt.query_map([&self.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ),
            ))
        })?;
        let mut labels = rows.collect::<rusqlite::Result<HashMap<_, _>>>()?;
        for book in books {
            if let Some((title, series, number)) = labels.remove(&book.id) {
                book.title = title;
                book.series = series;
                book.number = number;
            }
        }
        Ok(())
    }

    pub(crate) fn copy(&self, source: &Path) -> Result<bool> {
        self.verify()?;
        let name = source
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| error("Choose a book file."))?;
        if name.starts_with(['.', '$'])
            || !supported(source)
            || linked(&fs::symlink_metadata(source)?)
            || !source.is_file()
        {
            return Err(error("Choose a supported book file."));
        }
        let to = self.root.join(name);
        let identical = || -> Result<bool> {
            let meta = fs::symlink_metadata(&to)?;
            if !linked(&meta)
                && meta.is_file()
                && meta.len() == fs::metadata(source)?.len()
                && file_hash(&to)? == file_hash(source)?
            {
                Ok(false)
            } else {
                Err(error(
                    "A different file already has that name in this folder.",
                ))
            }
        };
        match fs::symlink_metadata(&to) {
            Ok(_) => return identical(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        let mut stage = tempfile::Builder::new()
            .prefix(".okuumanga-copy-")
            .tempfile_in(&self.root)?;
        io::copy(&mut File::open(source)?, stage.as_file_mut())?;
        stage.as_file().sync_all()?;
        if file_hash(stage.path())? != file_hash(source)? {
            return Err(error("The book changed while copying. Try again."));
        }
        self.verify()?;
        match stage.persist_noclobber(to.clone()) {
            Ok(_) => {
                #[cfg(unix)]
                File::open(&self.root)?.sync_all()?;
                Ok(true)
            }
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => identical(),
            Err(e) => Err(e.error.into()),
        }
    }

    pub(crate) fn apply_labels(
        &self,
        db: &Path,
        p: &crate::Suggestion,
        books: &[ReaderBook],
    ) -> Result<()> {
        self.verify()?;
        let parent = db
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let absolute = std::path::absolute(db)?;
        let nearest = absolute
            .ancestors()
            .find(|p| p.exists())
            .ok_or_else(|| error("The local library path is unavailable."))?;
        if fs::canonicalize(nearest)?.starts_with(&self.root) {
            return Err(error(
                "Choose a local library database outside the reader folder.",
            ));
        }
        fs::create_dir_all(parent)?;
        let mut conn = Connection::open(db)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS reader_labels(reader TEXT NOT NULL,book TEXT NOT NULL,title TEXT NOT NULL,series TEXT,number TEXT,PRIMARY KEY(reader,book));")?;
        for change in &p.edits {
            use rusqlite::OptionalExtension;
            let previous = tx
                .query_row(
                    "SELECT title,series,number FROM reader_labels WHERE reader=?1 AND book=?2",
                    params![self.id, change.id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .optional()?;
            let base = books
                .iter()
                .find(|b| b.id == change.id)
                .ok_or_else(|| error("A book disappeared after review."))?;
            if previous.unwrap_or_else(|| (base.title.clone(), None, None))
                != (
                    change.old_title.clone(),
                    change.old_series.clone(),
                    change.old_number.clone(),
                )
            {
                return Err(error("The book labels changed. Review the changes again."));
            }
            tx.execute("INSERT INTO reader_labels(reader,book,title,series,number) VALUES(?1,?2,?3,?4,?5)
                ON CONFLICT(reader,book) DO UPDATE SET title=excluded.title,series=excluded.series,number=excluded.number",
                params![self.id,change.id,change.title,p.series,change.number])?;
        }
        self.verify()?;
        tx.commit()?;
        Ok(())
    }
}

fn file_hash(path: &Path) -> Result<Vec<u8>> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hash.finalize().to_vec())
}
