use regex::Regex;
use std::sync::LazyLock;

pub fn author_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut result = Vec::<String>::new();
    for name in names {
        let name = name.trim();
        if !name.is_empty()
            && !name.eq_ignore_ascii_case("unknown")
            && !is_converter_credit(name)
            && !result
                .iter()
                .any(|other| other.to_lowercase() == name.to_lowercase())
        {
            result.push(name.to_owned());
        }
    }
    result
}

pub(crate) fn import_authors(
    embedded: &[String],
    supplied: &[String],
    saved: &[String],
) -> Vec<String> {
    let embedded = author_names(embedded.iter().map(String::as_str));
    let supplied = author_names(supplied.iter().map(String::as_str));
    if embedded.is_empty() {
        // The library retains an earlier credit only for the same source fingerprint.
        return supplied;
    }
    let structured = if supplied.is_empty() {
        saved
    } else {
        &supplied
    };
    // ComicInfo writes one comma-separated field per role. Provider records can
    // distinguish a byline containing a comma from two different people.
    if embedded == author_names(structured.iter().flat_map(|name| name.split(','))) {
        structured.to_vec()
    } else {
        embedded
    }
}

pub fn is_converter_credit(name: &str) -> bool {
    static TOOL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:KCC|Kindle Comic Converter|calibre)(?:\s+v?\d+(?:\.\d+){0,3})?$")
            .unwrap()
    });
    TOOL.is_match(name.trim())
}
