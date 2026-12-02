use serde::Serialize;

/// A top-level book as presented by a reader adapter. The provider owns its stable ID.
#[derive(Debug, Clone, Serialize)]
pub struct ReaderBook {
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub series: Option<String>,
    pub number: Option<String>,
    pub folder: Option<String>,
    /// Trusted reader-relative location resolved by the adapter. Never accepted from the UI.
    #[serde(skip)]
    pub relative_path: Option<std::path::PathBuf>,
    pub state: Option<&'static str>,
    pub percent: Option<f64>,
    pub editable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BookEdit {
    pub id: String,
    pub old_title: String,
    pub old_series: Option<String>,
    pub old_number: Option<String>,
    pub title: String,
    pub number: Option<String>,
}

/// The catalog fields an author review was based on. Reading progress may change independently.
#[derive(Debug, Clone, Serialize)]
pub struct AuthorEdit {
    pub id: String,
    pub title: String,
    pub current: String,
    pub series: Option<String>,
    pub number: Option<String>,
}

impl AuthorEdit {
    pub fn from_book(book: &ReaderBook) -> Self {
        Self {
            id: book.id.clone(),
            title: book.title.clone(),
            current: book.author.clone().unwrap_or_default(),
            series: book.series.clone(),
            number: book.number.clone(),
        }
    }
}
