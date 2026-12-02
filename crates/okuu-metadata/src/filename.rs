use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedFilename {
    pub clean_title: String,
    pub volume: Option<u32>,
    pub chapter: Option<f64>,
    pub is_extra: bool,
    pub scan_group: Option<String>,
    pub language: Option<String>,
    pub revision: Option<u32>,
}

/// Parses messy scanlation/downloader filenames such as:
/// `"[ScanGroup] Sousou_no_Frieren_v02_c012.5 [Digital] (v2) [a1b2c3d4].cbz"`
/// and falls back to `parent_dir_hint` when a file is named only `"Chapter 012.cbz"`.
pub fn parse_manga_filename(file_name: &str, parent_dir_hint: Option<&str>) -> ParsedFilename {
    static RE_LEADING_GROUP: OnceLock<Regex> = OnceLock::new();
    static RE_BRACKETS: OnceLock<Regex> = OnceLock::new();
    static RE_PARENS: OnceLock<Regex> = OnceLock::new();
    static RE_REVISION: OnceLock<Regex> = OnceLock::new();
    static RE_LANG: OnceLock<Regex> = OnceLock::new();
    static RE_VOL: OnceLock<Regex> = OnceLock::new();
    static RE_CHAP: OnceLock<Regex> = OnceLock::new();
    static RE_BARE_TRAILING_NUM: OnceLock<Regex> = OnceLock::new();
    static RE_EXTRA_WORD: OnceLock<Regex> = OnceLock::new();

    let re_group = RE_LEADING_GROUP.get_or_init(|| Regex::new(r"^\s*\[([^\]]+)\]").unwrap());
    let re_brackets = RE_BRACKETS.get_or_init(|| Regex::new(r"\[[^\]]*\]").unwrap());
    let re_parens = RE_PARENS.get_or_init(|| Regex::new(r"\([^)]*\)").unwrap());
    let re_rev = RE_REVISION.get_or_init(|| Regex::new(r"(?i)[\(\[\s]v([2-9])\b[\)\]]?").unwrap());
    let re_lang = RE_LANG.get_or_init(|| {
        Regex::new(r"(?i)[\(\[](en|eng|jp|jpn|ja|es|fr|de|pt-br|ru|zh|ko)[\)\]]").unwrap()
    });
    let re_vol = RE_VOL.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[\s_\-\.])(?:vol(?:ume)?\.?\s*|v)(\d{1,4})\b").unwrap()
    });
    let re_chap = RE_CHAP.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[\s_\-\.])(?:ch(?:ap(?:ter)?)?\.?\s*|c|#)(\d{1,4}(?:\.\d{1,2})?)\b")
            .unwrap()
    });
    let re_trailing = RE_BARE_TRAILING_NUM
        .get_or_init(|| Regex::new(r"(?:[\s_\-]+)(\d{1,4}(?:\.\d{1,2})?)\s*$").unwrap());
    let re_extra = RE_EXTRA_WORD.get_or_init(|| {
        Regex::new(r"(?i)\b(extra|omake|special|oneshot|side[\s_\-]?story)\b").unwrap()
    });

    // Strip the archive extension (`.kepub.epub`, `.cbz`, `.zip`, `.7z`, etc.).
    let leaf = Path::new(file_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name);
    let stem = strip_known_extensions(leaf);

    let scan_group = re_group
        .captures(stem)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
        .filter(|s| !is_noise_tag(s));

    let revision = re_rev
        .captures(stem)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<u32>().ok());

    let language = re_lang
        .captures(stem)
        .and_then(|c| c.get(1))
        .map(|m| normalize_lang_code(m.as_str()));

    let mut working = re_brackets.replace_all(stem, " ").into_owned();
    working = re_parens.replace_all(&working, " ").into_owned();
    working = working.replace('_', " ");

    // Extract the volume (`Vol. 02`, `v02`, `Volume 2`). A `(v2)` revision tag was stripped above.
    let mut earliest_marker_idx = working.len();
    let volume = re_vol.captures(&working).and_then(|c| {
        let full = c.get(0)?;
        earliest_marker_idx = earliest_marker_idx.min(full.start());
        c.get(1)?.as_str().parse::<u32>().ok()
    });

    // Extract chapter (`c012.5`, `Ch. 12`, `Chapter 001`, `#12`).
    let mut chapter = re_chap.captures(&working).and_then(|c| {
        let full = c.get(0)?;
        earliest_marker_idx = earliest_marker_idx.min(full.start());
        c.get(1)?.as_str().parse::<f64>().ok()
    });

    // If neither explicit `v` nor `c` marker matched, check trailing bare chapter number (`Frieren - 012.5`).
    if volume.is_none()
        && chapter.is_none()
        && let Some(c) = re_trailing.captures(&working)
        && let Some(m) = c.get(1)
        && let Ok(num) = m.as_str().parse::<f64>()
    {
        earliest_marker_idx = earliest_marker_idx.min(c.get(0).unwrap().start());
        chapter = Some(num);
    }

    let fractional_chapter = chapter
        .map(|ch| (ch - ch.floor()).abs() > 1e-6)
        .unwrap_or(false);
    let is_extra = fractional_chapter || re_extra.is_match(&working);

    let title_slice = &working[..earliest_marker_idx];
    let mut clean_title = collapse_whitespace_and_separators(title_slice);

    if clean_title.is_empty()
        && let Some(parent) = parent_dir_hint
    {
        let parent_clean = re_brackets.replace_all(parent, " ");
        let parent_clean = re_parens.replace_all(&parent_clean, " ");
        clean_title = collapse_whitespace_and_separators(&parent_clean.replace('_', " "));
    }

    if clean_title.is_empty() {
        clean_title = "Untitled Manga".to_string();
    }

    ParsedFilename {
        clean_title,
        volume,
        chapter,
        is_extra,
        scan_group,
        language,
        revision,
    }
}

pub(crate) fn strip_known_extensions(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for suffix in [
        ".fxl.kepub.epub",
        ".kepub.epub",
        ".cbz",
        ".cbr",
        ".cb7",
        ".zip",
        ".7z",
        ".rar",
        ".epub",
        ".pdf",
    ] {
        if lower.ends_with(suffix) {
            return &name[..name.len() - suffix.len()];
        }
    }
    name
}

fn is_noise_tag(tag: &str) -> bool {
    let lower = tag.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "digital" | "hq" | "lq" | "raw" | "uncensored" | "color" | "official"
    ) || (tag.len() == 8 && tag.chars().all(|c| c.is_ascii_hexdigit()))
}

fn normalize_lang_code(raw: &str) -> String {
    match raw.to_ascii_lowercase().as_str() {
        "en" | "eng" => "en".to_string(),
        "jp" | "jpn" | "ja" => "ja".to_string(),
        other => other.to_string(),
    }
}

fn collapse_whitespace_and_separators(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_matches(|c: char| c == '-' || c == ':' || c == '~' || c == '.' || c.is_whitespace());
    trimmed.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_messy_scanlation_archive_with_fractional_extra_chapter() {
        let p = parse_manga_filename(
            "[AnonGroup] Sousou_no_Frieren_v02_c012.5 [Digital] (v2) [DEADBEEF].cbz",
            None,
        );
        assert_eq!(p.clean_title, "Sousou no Frieren");
        assert_eq!(p.volume, Some(2));
        assert_eq!(p.chapter, Some(12.5));
        assert!(p.is_extra);
        assert_eq!(p.scan_group.as_deref(), Some("AnonGroup"));
        assert_eq!(p.revision, Some(2));
    }

    #[test]
    fn falls_back_to_parent_folder_when_filename_is_chapter_only() {
        let p = parse_manga_filename("Chapter 004.cbz", Some("[Official] Dungeon_Meshi (en)"));
        assert_eq!(p.clean_title, "Dungeon Meshi");
        assert_eq!(p.chapter, Some(4.0));
        assert_eq!(p.volume, None);
    }
}
