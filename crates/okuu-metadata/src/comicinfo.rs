use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use okuu_core::ReadingDirection;
use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ComicInfoMetadata {
    pub title: Option<String>,
    pub series: Option<String>,
    pub number: Option<f64>,
    pub volume: Option<u32>,
    pub summary: Option<String>,
    pub authors: Vec<String>,
    pub language_iso: Option<String>,
    pub reading_direction: Option<ReadingDirection>,
}

/// Reads `ComicInfo.xml` if present inside a directory or `.cbz`/`.zip` archive.
pub fn read_comic_info_from_path(path: &Path) -> Option<ComicInfoMetadata> {
    if path.is_dir() {
        let candidate = path.join("ComicInfo.xml");
        let xml = fs::read_to_string(candidate).ok()?;
        return parse_comic_info_xml(&xml).ok();
    }

    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).ok()?;
        let name = entry.name().ok()?.replace('\\', "/");
        let leaf = name.rsplit('/').next().unwrap_or(&name);
        if leaf.eq_ignore_ascii_case("ComicInfo.xml") && entry.size() <= 2 * 1024 * 1024 {
            let mut xml = String::new();
            entry.read_to_string(&mut xml).ok()?;
            return parse_comic_info_xml(&xml).ok();
        }
    }
    None
}

/// Parses `ComicInfo.xml` into plain-text fields (never interpreting embedded HTML).
pub fn parse_comic_info_xml(xml: &str) -> Result<ComicInfoMetadata, String> {
    let mut reader = Reader::from_str(xml);
    let mut out = ComicInfoMetadata::default();
    let mut depth = 0usize;
    let mut text = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(_)) => {
                depth += 1;
                if depth == 2 {
                    text.clear();
                }
            }
            Ok(Event::Text(t)) if depth == 2 => {
                text.push_str(
                    &t.unescape()
                        .map_err(|e| format!("Invalid ComicInfo text: {e}"))?,
                );
            }
            Ok(Event::CData(t)) if depth == 2 => {
                text.push_str(
                    &t.decode()
                        .map_err(|e| format!("Invalid ComicInfo text: {e}"))?,
                );
            }
            Ok(Event::End(e)) => {
                depth = depth.saturating_sub(1);
                let val = text.trim();
                if depth != 1 || val.is_empty() {
                    continue;
                }

                match e.local_name().as_ref() {
                    b"Title" => out.title = Some(val.to_owned()),
                    b"Series" => out.series = Some(val.to_owned()),
                    b"Number" => {
                        out.number = val
                            .parse::<f64>()
                            .ok()
                            .filter(|n| n.is_finite() && *n >= 0.0)
                    }
                    b"Volume" => {
                        out.volume = val.parse::<i32>().ok().filter(|&v| v > 0).map(|v| v as u32);
                    }
                    b"Summary" => out.summary = Some(val.to_owned()),
                    b"Writer" | b"Penciller" => {
                        for person in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                            if !out.authors.iter().any(|a| a.eq_ignore_ascii_case(person)) {
                                out.authors.push(person.to_string());
                            }
                        }
                    }
                    b"LanguageISO" => out.language_iso = Some(val.to_owned()),
                    b"Manga" => {
                        out.reading_direction = match val {
                            "Yes" | "YesAndRightToLeft" => Some(ReadingDirection::Rtl),
                            "No" => Some(ReadingDirection::Ltr),
                            _ => None,
                        };
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("Malformed ComicInfo.xml: {e}")),
            _ => {}
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comic_info_fields_and_preserves_literal_html_strings_as_text() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <ComicInfo>
          <Title>Chapter 12.5 &amp; Bonus</Title>
          <Series>Moon &lt;img onerror=alert(1)&gt;</Series>
          <Number>12.5</Number>
          <Volume>2</Volume>
          <Writer>Yamada Kanehito, Abe Tsukasa</Writer>
          <LanguageISO>en</LanguageISO>
          <Manga>YesAndRightToLeft</Manga>
        </ComicInfo>"#;

        let info = parse_comic_info_xml(xml).unwrap();
        assert_eq!(info.title.as_deref(), Some("Chapter 12.5 & Bonus"));
        assert_eq!(info.series.as_deref(), Some("Moon <img onerror=alert(1)>"));
        assert_eq!(info.number, Some(12.5));
        assert_eq!(info.volume, Some(2));
        assert_eq!(info.authors, vec!["Yamada Kanehito", "Abe Tsukasa"]);
        assert_eq!(info.reading_direction, Some(ReadingDirection::Rtl));
    }
}
