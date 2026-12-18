use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConvertError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Unknown Kobo device profile '{0}'")]
    UnknownProfile(String),

    #[error("Input path does not exist: {0}")]
    InputNotFound(String),

    #[error("The output {0} is the input itself. Choose another output file.")]
    OutputIsInput(String),

    #[error("The output {0} is inside a source folder. Choose a destination outside that folder.")]
    OutputInSource(String),

    #[error(
        "RAR/CBR archive '{0}' requires an external extractor; OkuuManga defaults to pure-Rust CBZ/ZIP/7z/folders"
    )]
    UnsupportedRarArchive(String),

    #[error("Unsupported input archive format '{0}' (expected .cbz, .zip, .7z, or a folder)")]
    UnsupportedArchiveFormat(String),

    #[error("Archive error: {0}")]
    Archive(String),

    #[error("Archive exceeds safety cap: {0}")]
    ArchiveSafetyLimit(String),

    #[error("No manga image pages found in '{0}'")]
    EmptySource(String),

    #[error("Failed to decode page '{entry_name}': {reason}")]
    CorruptOrUnsupportedPage { entry_name: String, reason: String },

    #[error("Source page {page} is outside this source (it has {total} pages).")]
    PageOutOfRange { page: usize, total: usize },

    #[error("Image processing error on '{entry_name}': {reason}")]
    ImageProcessing { entry_name: String, reason: String },
}
