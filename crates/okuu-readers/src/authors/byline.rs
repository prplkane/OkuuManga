use crate::{opening::Evidence, organize};
use okuu_core::reader::ReaderBook;
use regex::Regex;
use std::sync::LazyLock;

static ROLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)^(?:(?:written|story(?: (?:and|&) art)?|art|illustrated|manga) by\s+|(?:author|writer|artist|illustrator|story|art)\s*[:：]\s*)(.+)$"
).unwrap()
});
static BY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^by\s+(.+)$").unwrap());
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{M}][\p{L}\p{M}.'’★☆·・-]*$").unwrap());
static SPECIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:one[- ]?shot|stand[- ]?alone|anthology|guest (?:art|artist|chapter|story))\b",
    )
    .unwrap()
});

pub(super) fn special(text: &str) -> bool {
    SPECIAL.is_match(text)
}

pub(super) fn same_title(text: &str, title: &str) -> bool {
    let text = text.trim();
    if text.eq_ignore_ascii_case(title.trim()) {
        return true;
    }
    organize::label(text)
        .zip(organize::label(title))
        .is_some_and(|(a, b)| a.0 == b.0)
}

fn name_words(name: &str) -> bool {
    let mut words = name.split_whitespace().peekable();
    if words.peek().is_none() || name.split_whitespace().count() > 7 {
        return false;
    }
    words.all(|word| {
        let lower = word.to_lowercase();
        if matches!(
            lower.as_str(),
            "the"
                | "way"
                | "yourself"
                | "my"
                | "then"
                | "your"
                | "you"
                | "being"
                | "too"
                | "buying"
                | "copy"
                | "original"
                | "please"
                | "support"
        ) {
            return false;
        }
        WORD.is_match(word)
            && (matches!(
                word,
                "de" | "del" | "da" | "di" | "van" | "von" | "der" | "la" | "al" | "bin" | "le"
            ) || word.chars().next().is_some_and(|c| !c.is_lowercase()))
    })
}

pub(super) fn printed<'a>(book: &ReaderBook, e: &'a Evidence, index: usize) -> Option<&'a str> {
    let line = &e.lines[index];
    let text = line.text.trim();
    if let Some(c) = ROLE.captures(text) {
        let name = c.get(1)?.as_str().trim();
        return name.split(['&', ';', ',']).all(name_words).then_some(name);
    }
    let name = BY.captures(text)?.get(1)?.as_str().trim();
    if !name_words(name) {
        return None;
    }
    // Bare “by” occurs in dialogue. Require an adjacent title on this same printed page,
    // or an independent bibliographic credit for the very same name.
    let adjacent_title = [index.checked_sub(1), index.checked_add(1)]
        .into_iter()
        .flatten()
        .filter_map(|n| e.lines.get(n))
        .any(|other| {
            if other.source != line.source {
                return false;
            }
            let label = SPECIAL.replace_all(&other.text, "");
            let label = label.trim_matches(|c: char| c.is_whitespace() || "()[]-".contains(c));
            std::iter::once(book.title.as_str())
                .chain(book.series.as_deref())
                .any(|t| same_title(label, t))
        });
    (adjacent_title || e.authors.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))).then_some(name)
}
