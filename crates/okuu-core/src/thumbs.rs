//! Rebuildable JPEG thumbnails kept in the app cache folder.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const LIMIT: u64 = 1024 * 1024;
static STAGED: AtomicU64 = AtomicU64::new(0);

fn path(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{:x}.jpg", Sha256::digest(key.as_bytes())))
}

/// Returns a saved thumbnail. A missing, oversized or non-JPEG file is a miss.
pub fn load(dir: &Path, key: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path(dir, key))
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= LIMIT && bytes.starts_with(&[0xff, 0xd8, 0xff])).then_some(bytes)
}

/// Saves a thumbnail through a sibling file so a concurrent `load` never reads a partial image.
pub fn store(dir: &Path, key: &str, jpeg: &[u8]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let target = path(dir, key);
    let stage = target.with_extension(format!(
        "{}-{}.tmp",
        std::process::id(),
        STAGED.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&stage, jpeg)
        .and_then(|()| fs::rename(&stage, &target))
        .inspect_err(|_| {
            let _ = fs::remove_file(&stage);
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_thumbnail_is_reread_and_a_damaged_one_is_a_miss() {
        let dir = std::env::temp_dir().join(format!("okuu-thumbs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let jpeg = [0xff, 0xd8, 0xff, 0xe0, 1, 2, 3];
        assert_eq!(load(&dir, "a"), None);
        store(&dir, "a", &jpeg).unwrap();
        store(&dir, "a", &jpeg).unwrap();
        assert_eq!(load(&dir, "a").as_deref(), Some(&jpeg[..]));
        assert_eq!(load(&dir, "b"), None);
        fs::write(path(&dir, "a"), b"<html>").unwrap();
        assert_eq!(load(&dir, "a"), None);
        let mut oversized = vec![0; LIMIT as usize + 1];
        oversized[..3].copy_from_slice(&jpeg[..3]);
        fs::write(path(&dir, "a"), oversized).unwrap();
        assert_eq!(load(&dir, "a"), None);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
