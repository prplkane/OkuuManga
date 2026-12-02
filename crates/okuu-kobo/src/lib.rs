mod catalog;
mod database;
mod device;
mod sync;

pub use database::DatabaseInfo;
pub use device::{Device, DeviceInfo, discover, discover_at};
pub use sync::shelves::{
    AuthorCollectionSuggestion, Collection, CollectionDraft, CollectionReview, Collections,
};
pub use sync::{
    BookStatus, CatalogVolume, Change, Manager, Preview, RepairResult, Selection, Status,
};

use sha2::{Digest, Sha256};
use std::{fs::File, io, path::Path};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Library(#[from] okuu_core::LibraryError),
    #[error(transparent)]
    Pack(#[from] okuu_metadata::library::PackError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

fn fail<T>(reason: impl Into<String>) -> Result<T> {
    Err(Error::Message(reason.into()))
}

fn key(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes.as_ref()))
}

fn fingerprint(path: &Path) -> Result<(String, u64)> {
    let mut hash = Sha256::new();
    let size = io::copy(&mut File::open(path)?, &mut hash)?;
    Ok((format!("{:x}", hash.finalize()), size))
}
