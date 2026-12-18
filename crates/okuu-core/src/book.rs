use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ReadingDirection {
    /// Right-to-left (Japanese manga default).
    #[default]
    Rtl,
    /// Left-to-right (Korean manhwa, Chinese manhua, Western comics).
    Ltr,
}

impl ReadingDirection {
    pub fn as_opf_str(self) -> &'static str {
        match self {
            Self::Rtl => "rtl",
            Self::Ltr => "ltr",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SpreadMode {
    /// Split double-page spreads into two full-height pages ordered by `ReadingDirection`.
    #[default]
    Split,
    /// Rotate double-page spreads 90 degrees clockwise to fit a single screen.
    Rotate,
    /// Output the rotated spread followed by the two split halves (KCC "Rotate and Split").
    RotateAndSplit,
    /// Keep double-page spreads intact on a single letterboxed page.
    Keep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum KepubExtension {
    /// `.kepub.epub` (standard KEPUB container with `rendition:layout = pre-paginated`).
    #[default]
    KepubEpub,
    /// `.fxl.kepub.epub` (explicit fixed-layout filename suffix per Kobo sideload spec).
    FxlKepubEpub,
}

impl KepubExtension {
    pub fn suffix(self) -> &'static str {
        match self {
            Self::KepubEpub => ".kepub.epub",
            Self::FxlKepubEpub => ".fxl.kepub.epub",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PageImageFormat {
    Jpeg { quality: u8 },
    Png,
}

impl Default for PageImageFormat {
    fn default() -> Self {
        Self::Jpeg { quality: 85 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversionOptions {
    pub profile_id: String,
    pub reading_direction: ReadingDirection,
    pub auto_crop: bool,
    /// Maximum fraction (0.0..=0.25) trimmed from any single edge so speech bubbles or
    /// sparse dream-sequence pages are never over-cropped.
    pub max_crop_ratio: f32,
    pub spread_mode: SpreadMode,
    /// Automatically slice tall webtoon strips (`height / width > 3.0`) along horizontal gutters.
    pub slice_long_strips: bool,
    /// Gamma curve (> 1.0 deepens e-ink midtones/blacks; 1.0 disables adjustment).
    pub gamma: f32,
    /// 99.5th-percentile RGB `max - min` chroma threshold (0..=255) separating real color pages
    /// from yellowed/sepia black-and-white scans on color Kobo profiles.
    pub chroma_threshold: u8,
    pub image_format: PageImageFormat,
    pub extension: KepubExtension,
    /// Upper bound on total concurrent decoded pixel bytes across Rayon worker threads.
    pub memory_budget_bytes: usize,
}

impl Default for ConversionOptions {
    fn default() -> Self {
        Self {
            profile_id: "clara-bw".to_string(),
            reading_direction: ReadingDirection::Rtl,
            auto_crop: true,
            max_crop_ratio: 0.08,
            spread_mode: SpreadMode::Split,
            slice_long_strips: true,
            gamma: 1.8,
            chroma_threshold: 24,
            image_format: PageImageFormat::default(),
            extension: KepubExtension::KepubEpub,
            memory_budget_bytes: 256 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChapterMarker {
    pub title: String,
    /// Zero-based index into the output KEPUB page sequence.
    pub start_output_page: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookMetadata {
    pub title: String,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    pub authors: Vec<String>,
    pub language: String,
    pub description: Option<String>,
}

impl BookMetadata {
    pub fn from_title(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            series: None,
            series_index: None,
            authors: Vec::new(),
            language: "en".to_string(),
            description: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversionReport {
    pub output_path: String,
    pub profile_id: String,
    pub profile_name: String,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub source_pages: usize,
    pub output_pages: usize,
    pub color_pages_preserved: usize,
    pub spreads_processed: usize,
    pub strips_sliced: usize,
    pub chapters_count: usize,
    pub output_bytes: u64,
    /// Digest of the finished package. Older cache entries need rebuilding before transfer.
    #[serde(default)]
    pub output_sha256: String,
    pub elapsed_ms: u128,
}

impl ConversionReport {
    pub fn verify_output(&self) -> std::io::Result<bool> {
        if self.output_sha256.is_empty() {
            return Ok(false);
        }
        let (digest, size) = Self::hash_output(std::path::Path::new(&self.output_path))?;
        Ok(digest == self.output_sha256 && size == self.output_bytes)
    }

    pub fn hash_output(path: &std::path::Path) -> std::io::Result<(String, u64)> {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let size = std::io::copy(&mut std::fs::File::open(path)?, &mut hash)?;
        Ok((format!("{:x}", hash.finalize()), size))
    }
}
