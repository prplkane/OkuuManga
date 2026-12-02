use crate::opening::Evidence;
use crate::{Result, digest, error};
use okuu_core::reader::{BookEdit, ReaderBook};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    sync::LazyLock,
};

#[derive(Debug, Clone, Serialize)]
pub struct Suggestion {
    pub token: String,
    pub series: Option<String>,
    pub reason: &'static str,
    pub book_count: usize,
    pub edits: Vec<BookEdit>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub evidence: BTreeMap<String, String>,
    pub cover_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ManualEdit {
    pub id: String,
    pub title: String,
    pub series: Option<String>,
    pub number: Option<String>,
}

fn proposal(
    reader: &str,
    series: Option<String>,
    edits: Vec<BookEdit>,
    reason: &'static str,
) -> Suggestion {
    let token =
        digest(serde_json::to_vec(&(reader, &series, &edits)).expect("serializable book metadata"));
    Suggestion {
        token,
        series,
        book_count: edits.len(),
        cover_ids: edits.iter().take(3).map(|e| e.id.clone()).collect(),
        edits,
        reason,
        evidence: BTreeMap::new(),
    }
}

fn edit(book: &ReaderBook, title: String, number: Option<String>) -> BookEdit {
    BookEdit {
        id: book.id.clone(),
        old_title: book.title.clone(),
        old_series: book.series.clone(),
        old_number: book.number.clone(),
        title,
        number,
    }
}

pub(crate) fn manual(reader: &str, books: &[ReaderBook], draft: &ManualEdit) -> Result<Suggestion> {
    let book = books
        .iter()
        .find(|b| b.id == draft.id && b.editable)
        .ok_or_else(|| error("This book is unavailable for editing. Refresh the reader."))?;
    let title = draft.title.trim();
    let clean = |s: &Option<String>| {
        s.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let series = clean(&draft.series);
    let number = clean(&draft.number);
    if title.is_empty()
        || [Some(title), series.as_deref()]
            .into_iter()
            .flatten()
            .any(|s| s.len() > 1024 || s.chars().any(char::is_control))
    {
        return Err(error(
            "Enter a title and use up to 1,024 bytes of plain text for each name.",
        ));
    }
    if let Some(n) = &number
        && (Some(n) != book.number.as_ref()
            && (n.len() > 24 || !n.parse::<f64>().is_ok_and(|v| v.is_finite() && v >= 0.0)))
    {
        return Err(error(
            "Enter a non-negative series number or leave it blank.",
        ));
    }
    if title == book.title && series == book.series && number == book.number {
        return Err(error(
            "Change the title, series or number to preview an edit.",
        ));
    }
    Ok(proposal(
        reader,
        series,
        vec![edit(book, title.into(), number)],
        "Manual book edit",
    ))
}

// Recognize labeled volume/chapter markers, including the common "Vol.01 Ch.012 — subtitle" form.
static MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:^|[\s.·:–—-])(?P<unit>volume|vol|v|chapter|chap|ch|c)\.?\s*(?P<n>[0-9]{1,5}(?:\.[0-9]{1,3})?)\b").unwrap()
});
static PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:\[([0-9]{1,5})\]\s*|([0-9]{1,5})\s*[-.)]\s+)").unwrap());
static BARE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.+?)\s+[-–—]\s+([0-9]{1,3})$").unwrap());
static UNKNOWN_VOLUME_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[\s._·:–—-])vol(?:ume)?(?:\.[\s_]*|[\s_]+)tbd\z").unwrap()
});

fn trim_sep(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || "·:-–—".contains(c))
}
fn numeric(raw: &str) -> String {
    raw.parse::<f64>().expect("bounded decimal").to_string()
}

fn without_unknown_volume(label: &str) -> &str {
    match UNKNOWN_VOLUME_SUFFIX.find(label) {
        Some(marker) => trim_sep(&label[..marker.start()]),
        None => label,
    }
}

fn known_series(label: &str) -> Option<&str> {
    (!without_unknown_volume(label.trim()).is_empty()).then_some(label)
}

fn folder_hint(folder: &str) -> Option<&str> {
    let name = known_series(folder.rsplit('/').next()?.trim())?;
    let lower = name.to_lowercase();
    (name.chars().any(char::is_alphabetic)
        && ![
            "books",
            "ebooks",
            "documents",
            "downloads",
            "manga",
            "comics",
            "okuumanga",
            "digital editions",
            "library",
            "content",
            "onboard",
        ]
        .contains(&lower.as_str())
        && !MARKER.is_match(name))
    .then_some(name)
}

struct Candidate<'a> {
    book: &'a ReaderBook,
    series: String,
    title: String,
    number: String,
    unit: &'static str,
    folder_inferred: bool,
    proof: Option<String>,
}

struct Hint {
    series: String,
    number: Option<String>,
    printed: Option<(&'static str, String)>,
    proof: String,
}

fn candidate<'a>(book: &'a ReaderBook, hint: Option<&Hint>) -> Option<Candidate<'a>> {
    let name = book.title.replace('_', " ");
    let prefix = PREFIX.captures(&name);
    let after = prefix
        .as_ref()
        .map_or(name.as_str(), |p| &name[p.get(0).unwrap().end()..]);
    let mut markers = MARKER.captures_iter(after);
    let recorded_series = book.series.as_deref().and_then(known_series);
    let proof = hint.map(|h| h.proof.clone());
    if let (Some(h), Some(recorded)) = (hint, recorded_series)
        && h.series.to_lowercase() != recorded.trim().to_lowercase()
    {
        return None;
    }
    let Some(first) = markers.next() else {
        // A delimited ordinal supports grouping, but is still part of the book's title.
        let (series, number, unit) = if let Some(caps) = BARE.captures(&name) {
            let named = known_series(caps[1].trim())?;
            if recorded_series.is_some_and(|s| s.trim().to_lowercase() != named.to_lowercase()) {
                return None;
            }
            (
                recorded_series.unwrap_or(named).to_owned(),
                numeric(&caps[2]),
                "ordinal",
            )
        } else {
            let h = hint?;
            if prefix.is_some() {
                return None;
            }
            let filename = valid_number(&name);
            let printed = h.printed.as_ref().map(|(_, n)| n.as_str());
            let mut numbers = [
                h.number.as_deref(),
                book.number.as_deref(),
                filename.as_deref(),
                printed,
            ]
            .into_iter()
            .flatten()
            .map(valid_number);
            let number = numbers.next()??;
            if numbers.any(|n| n.as_ref() != Some(&number)) {
                return None;
            }
            (
                h.series.clone(),
                number,
                h.printed.as_ref().map_or("ordinal", |(unit, _)| *unit),
            )
        };
        return Some(Candidate {
            book,
            series,
            title: book.title.clone(),
            number,
            unit,
            folder_inferred: false,
            proof,
        });
    };
    let mut volume = None;
    let mut chapter = None;
    let start = first.get(0)?.start();
    let mut end = start;
    for m in std::iter::once(first).chain(markers) {
        let pos = m.get(0)?;
        if !trim_sep(&after[end..pos.start()]).is_empty() {
            break;
        }
        let slot = if m["unit"].to_ascii_lowercase().starts_with('v') {
            &mut volume
        } else {
            &mut chapter
        };
        if slot.is_some() {
            break;
        }
        *slot = Some(numeric(&m["n"]));
        end = pos.end();
    }
    let title_series = without_unknown_volume(trim_sep(&after[..start]));
    let inferred = title_series.is_empty() && recorded_series.is_none();
    let series = recorded_series
        .or_else(|| (!title_series.is_empty()).then_some(title_series))
        .or_else(|| book.folder.as_deref().and_then(folder_hint))
        .or_else(|| hint.map(|h| h.series.as_str()))?;
    // Existing series and title may refer to different editions or story arcs.
    if (!title_series.is_empty() && title_series.to_lowercase() != series.to_lowercase())
        || hint.is_some_and(|h| h.series.to_lowercase() != series.to_lowercase())
    {
        return None;
    }
    if series.len() < 2 || !series.chars().any(char::is_alphabetic) {
        return None;
    }
    let number = chapter.as_ref().or(volume.as_ref())?.clone();
    if let Some(raw) = hint.and_then(|h| h.number.as_deref()) {
        let internal = valid_number(raw)?;
        if Some(&internal) != chapter.as_ref() && Some(&internal) != volume.as_ref() {
            return None;
        }
    }
    if let Some((unit, n)) = hint.and_then(|h| h.printed.as_ref()) {
        let expected = if *unit == "chapter" {
            chapter.as_ref()
        } else {
            volume.as_ref()
        };
        if expected.is_some_and(|v| v != n) {
            return None;
        }
    }
    if let Some(p) = prefix {
        let leading = numeric(p.get(1).or_else(|| p.get(2))?.as_str());
        if Some(&leading) != chapter.as_ref() && Some(&leading) != volume.as_ref() {
            return None;
        }
    }
    let mut title = series.to_owned();
    if let Some(v) = &volume {
        title.push_str(&format!(" · Vol. {v}"));
    }
    if let Some(c) = &chapter {
        title.push_str(&format!(" · Ch. {c}"));
    }
    let subtitle = trim_sep(&after[end..]);
    if !subtitle.is_empty() {
        title.push_str(&format!(" — {subtitle}"));
    }
    Some(Candidate {
        book,
        series: series.into(),
        title,
        number,
        unit: if chapter.is_some() {
            "chapter"
        } else {
            "volume"
        },
        folder_inferred: inferred,
        proof,
    })
}

fn valid_number(value: &str) -> Option<String> {
    static NUMBER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[0-9]{1,5}(?:\.[0-9]{1,3})?$").unwrap());
    NUMBER.is_match(value.trim()).then(|| numeric(value.trim()))
}

pub(crate) fn unresolved(b: &ReaderBook) -> bool {
    b.editable && candidate(b, None).is_none()
}

pub(crate) fn numbered_chapter(book: &ReaderBook) -> bool {
    book.series.is_some()
        && candidate(book, None).is_some_and(|c| {
            c.unit == "chapter"
                && book.number.as_deref().and_then(valid_number).as_ref() == Some(&c.number)
        })
}

pub(crate) fn printed_volume(title: &str) -> Option<String> {
    MARKER
        .captures_iter(title)
        .find(|m| m["unit"].to_ascii_lowercase().starts_with('v'))
        .map(|m| numeric(&m["n"]))
}

pub(crate) fn label(s: &str) -> Option<(String, String)> {
    let trimmed = s.trim();
    let end = MARKER.find(trimmed).map_or(trimmed.len(), |m| m.start());
    let name = without_unknown_volume(trim_sep(&trimmed[..end]));
    if !(2..=80).contains(&name.chars().count())
        || name.chars().any(char::is_control)
        || !name.chars().any(char::is_alphabetic)
    {
        return None;
    }
    let key = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    static BOILERPLATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)\b(?:front cover|back cover|contents|copyright|all rights reserved|credits|title page|published by|scanlations?|translations?|translated by|publisher|presents|illustrated by|written by|read right to left|thank you|isbn)\b|https?://|www\."
    ).unwrap()
    });
    if key.split_whitespace().count() > 10
        || folder_hint(&key).is_none()
        || matches!(
            key.as_str(),
            "cover"
                | "chapter"
                | "volume"
                | "untitled"
                | "unknown"
                | "prologue"
                | "introduction"
                | "preface"
                | "foreword"
                | "epilogue"
                | "dedication"
        )
        || BOILERPLATE.is_match(&key)
    {
        return None;
    }
    Some((key, name.to_owned()))
}

pub(crate) fn with_evidence(
    reader: &str,
    books: &[ReaderBook],
    inspected: &BTreeMap<String, Evidence>,
) -> Vec<Suggestion> {
    let mut known = BTreeMap::new();
    let mut witnesses: BTreeMap<_, HashSet<&str>> = BTreeMap::new();
    for b in books {
        if let Some(series) = candidate(b, None)
            .map(|c| c.series)
            .or_else(|| b.series.clone())
            && let Some((key, name)) = label(&series)
        {
            known.entry(key).or_insert(name);
        }
        if let Some(e) = inspected.get(&b.id) {
            for s in &e.series {
                if let Some((key, name)) = label(s) {
                    known.entry(key).or_insert(name);
                }
            }
            for l in e.lines.iter().filter(|l| l.prominent) {
                if let Some((key, _)) = label(&l.text) {
                    witnesses
                        .entry((b.folder.as_deref(), key))
                        .or_default()
                        .insert(&b.id);
                }
            }
        }
    }
    let mut hints = BTreeMap::new();
    for b in books {
        let Some(e) = inspected.get(&b.id) else {
            continue;
        };
        let mut matches = BTreeMap::new();
        for s in &e.series {
            if let Some((key, name)) = label(s) {
                matches.insert(key, (name, "Embedded series metadata".to_owned()));
            }
        }
        for l in &e.lines {
            let Some((key, name)) = label(&l.text) else {
                continue;
            };
            let peer = l.prominent
                && witnesses
                    .get(&(b.folder.as_deref(), key.clone()))
                    .is_some_and(|ids| ids.len() >= 2);
            if known.contains_key(&key) || peer {
                let name = known.get(&key).cloned().unwrap_or(name);
                matches
                    .entry(key)
                    .or_insert_with(|| (name, l.source.clone()));
            }
        }
        if matches.len() == 1
            && let Some((key, (series, source))) = matches.into_iter().next()
            && let Some(hint) = opening_hint(&key, series, &source, e)
        {
            hints.insert(b.id.as_str(), hint);
        }
    }
    grouped(reader, books, &hints)
}

fn opening_hint(key: &str, series: String, source: &str, evidence: &Evidence) -> Option<Hint> {
    // Only a prominent title or numbered heading can supply a missing index.
    let mut numbers = BTreeMap::new();
    for line in evidence.lines.iter().filter(|line| line.prominent) {
        let Some(first) = MARKER.find(&line.text) else {
            continue;
        };
        if !trim_sep(&line.text[..first.start()]).is_empty()
            && label(&line.text).is_none_or(|(name, _)| name != key)
        {
            continue;
        }
        let mut end = first.start();
        for marker in MARKER.captures_iter(&line.text) {
            let pos = marker.get(0)?;
            if !trim_sep(&line.text[end..pos.start()]).is_empty() {
                break;
            }
            let unit = if marker["unit"].to_ascii_lowercase().starts_with('v') {
                "volume"
            } else {
                "chapter"
            };
            let number = numeric(&marker["n"]);
            if numbers
                .insert(unit, number.clone())
                .is_some_and(|old| old != number)
            {
                return None;
            }
            end = pos.end();
        }
    }
    let printed = numbers
        .remove_entry("chapter")
        .or_else(|| numbers.remove_entry("volume"));
    Some(Hint {
        proof: format!("{source} · {series}"),
        series,
        number: evidence.number.clone(),
        printed,
    })
}

pub(crate) fn suggestions(reader: &str, books: &[ReaderBook]) -> Vec<Suggestion> {
    grouped(reader, books, &BTreeMap::new())
}

fn grouped(reader: &str, books: &[ReaderBook], hints: &BTreeMap<&str, Hint>) -> Vec<Suggestion> {
    let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for c in books
        .iter()
        .filter(|b| b.editable)
        .filter_map(|b| candidate(b, hints.get(b.id.as_str())))
    {
        // Folder context keeps unrelated editions in separate review batches.
        groups
            .entry((c.series.to_lowercase(), c.book.folder.as_deref(), c.unit))
            .or_default()
            .push(c);
    }
    let mut output = Vec::new();
    for mut group in groups.into_values() {
        let mut seen = HashSet::new();
        if group.len() < 2 || group.iter().any(|c| !seen.insert(c.number.clone())) {
            continue;
        }
        group.sort_by(|a, b| {
            a.number
                .parse::<f64>()
                .unwrap()
                .total_cmp(&b.number.parse::<f64>().unwrap())
                .then_with(|| a.book.id.cmp(&b.book.id))
        });
        if group.iter().any(|c| {
            c.book.number.as_deref().is_some_and(|n| {
                !n.trim().is_empty() && n.parse::<f64>().ok() != c.number.parse::<f64>().ok()
            })
        }) {
            continue; // An existing custom series order is stronger evidence than the filename.
        }
        let series = group
            .iter()
            .find_map(|c| c.book.series.as_deref().and_then(known_series))
            .unwrap_or(&group[0].series)
            .to_owned();
        for c in &mut group {
            if c.unit != "ordinal"
                && c.series != series
                && let Some(suffix) = c.title.strip_prefix(&c.series)
            {
                c.title = format!("{series}{suffix}");
            }
        }
        let evidence: BTreeMap<_, _> = group
            .iter()
            .filter_map(|c| Some((c.book.id.clone(), c.proof.clone()?)))
            .collect();
        let covers = group.iter().take(3).map(|c| c.book.id.clone()).collect();
        let reason = if !evidence.is_empty() {
            "The opening pages or embedded metadata identify the series. Each book has a distinct number."
        } else if group.iter().any(|c| c.folder_inferred) {
            "The folder identifies the series and each book has a distinct chapter or volume number."
        } else {
            "These titles share a series name and have distinct numbers. Matching duplicate indexes can be dropped."
        };
        let book_count = group.len();
        let edits: Vec<_> = group
            .into_iter()
            .filter(|c| {
                c.book.title != c.title
                    || c.book.series.as_deref() != Some(&series)
                    || c.book.number.as_deref().and_then(|n| n.parse::<f64>().ok())
                        != c.number.parse::<f64>().ok()
            })
            .map(|c| edit(c.book, c.title, Some(c.number)))
            .collect();
        if !edits.is_empty() {
            let mut item = proposal(reader, Some(series), edits, reason);
            item.cover_ids = covers;
            item.book_count = book_count;
            if !evidence.is_empty() {
                item.token = format!(
                    "pages-{}",
                    digest(serde_json::to_vec(&(&item.token, &evidence)).unwrap())
                );
                item.evidence = evidence;
            }
            output.push(item);
        }
    }
    output
}
