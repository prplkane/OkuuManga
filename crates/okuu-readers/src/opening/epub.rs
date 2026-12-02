use super::{Archive, Book, Evidence, Page, Resource, xml};
use crate::{Result, error};
use percent_encoding::percent_decode_str;
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::HashMap;

pub(super) fn document(s: &str) -> Result<Document<'_>> {
    // Standard XHTML doctypes are common. The parser has no external entity resolver.
    Ok(Document::parse_with_options(
        s,
        ParsingOptions {
            allow_dtd: true,
            nodes_limit: 35_000,
            ..Default::default()
        },
    )?)
}

fn resolve(base: &str, href: &str) -> Option<String> {
    let path = percent_decode_str(href.split(['?', '#']).next()?)
        .decode_utf8()
        .ok()?;
    if path.is_empty() || path.starts_with('/') || path.contains([':', '\\', '\0']) {
        return None;
    }
    let mut parts: Vec<_> = base.split('/').collect();
    parts.pop();
    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    Some(parts.join("/"))
}

fn text(n: Node<'_, '_>) -> String {
    n.descendants()
        .filter(|c| c.is_text())
        .filter_map(|c| c.text())
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn open(mut archive: Archive) -> Result<Book> {
    if archive.index_for_name("META-INF/encryption.xml").is_some() {
        let manifest = xml(&mut archive, "META-INF/encryption.xml")?;
        let encryption = document(&manifest)?;
        let mut entries = encryption
            .descendants()
            .filter(|n| n.has_tag_name("EncryptedData"))
            .peekable();
        // EPUBs commonly obfuscate only embedded fonts. This preview never loads a font.
        if entries.peek().is_none()
            || !entries.all(|entry| {
                let method = entry
                    .descendants()
                    .find(|n| n.has_tag_name("EncryptionMethod"))
                    .and_then(|n| n.attribute("Algorithm"));
                let file = entry
                    .descendants()
                    .find(|n| n.has_tag_name("CipherReference"))
                    .and_then(|n| n.attribute("URI"));
                matches!(
                    method,
                    Some("http://www.idpf.org/2008/embedding" | "http://ns.adobe.com/pdf/enc#RC")
                ) && file
                    .and_then(|f| f.rsplit_once('.'))
                    .is_some_and(|(_, ext)| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "otf" | "ttf" | "ttc" | "woff" | "woff2"
                        )
                    })
            })
        {
            return Err(error("Protected EPUB previews are unavailable."));
        }
    }
    let container = xml(&mut archive, "META-INF/container.xml")?;
    let doc = document(&container)?;
    let path = doc
        .descendants()
        .find(|n| n.has_tag_name("rootfile"))
        .and_then(|n| n.attribute("full-path"))
        .and_then(|p| resolve("", p))
        .ok_or_else(|| error("EPUB package unavailable."))?;
    let raw = xml(&mut archive, &path)?;
    let package = document(&raw)?;
    let mut items = HashMap::new();
    let mut cover = None;
    let mut legacy_cover = None;
    let mut guide_cover = None;
    let mut evidence = Evidence::default();
    let mut collections = Vec::new();
    let mut types = HashMap::new();
    let mut positions = HashMap::new();
    let mut creator_roles: HashMap<&str, Vec<String>> = HashMap::new();
    for role in package
        .descendants()
        .filter(|n| n.attribute("property") == Some("role"))
    {
        if let Some(id) = role.attribute("refines").and_then(|v| v.strip_prefix('#')) {
            creator_roles.entry(id).or_default().push(text(role));
        }
    }
    for n in package.descendants().filter(Node::is_element) {
        match n.tag_name().name() {
            "item" => {
                let (Some(id), Some(name), Some(mime)) = (
                    n.attribute("id"),
                    n.attribute("href").and_then(|h| resolve(&path, h)),
                    n.attribute("media-type"),
                ) else {
                    continue;
                };
                let resource = match mime {
                    "application/xhtml+xml" | "text/html" | "image/svg+xml" => {
                        Resource::Document(name)
                    }
                    m if m.starts_with("image/") => Resource::Image(name),
                    _ => continue,
                };
                if n.attribute("properties")
                    .unwrap_or("")
                    .split_whitespace()
                    .any(|p| p == "cover-image")
                {
                    cover = Some(resource.clone());
                }
                items.insert(id, resource);
            }
            "reference" if n.attribute("type") == Some("cover") => {
                guide_cover = n
                    .attribute("href")
                    .and_then(|h| resolve(&path, h))
                    .map(Resource::Document);
            }
            "creator" | "contributor" | "publisher" => {
                let name = text(n);
                evidence.credit(&name);
                let roles = n
                    .attributes()
                    .filter(|a| a.name() == "role")
                    .map(|a| a.value())
                    .chain(
                        n.attribute("id")
                            .and_then(|id| creator_roles.get(id))
                            .into_iter()
                            .flatten()
                            .map(String::as_str),
                    );
                if matches!(n.tag_name().name(), "creator" | "contributor")
                    && roles
                        .into_iter()
                        .any(|r| matches!(r, "ill" | "art" | "pnc"))
                {
                    evidence.artists.push(name.clone());
                }
                if n.tag_name().name() == "creator"
                    && n.parent()
                        .is_some_and(|p| p.tag_name().name() == "metadata")
                    && n.attributes()
                        .filter(|a| a.name() == "role")
                        .all(|a| matches!(a.value(), "aut" | "cre"))
                    && n.attribute("id")
                        .and_then(|id| creator_roles.get(id))
                        .is_none_or(|roles| {
                            roles.iter().any(|r| matches!(r.as_str(), "aut" | "cre"))
                        })
                {
                    evidence.authors.push((name, "EPUB creator".into()));
                }
            }
            "title"
                if n.parent()
                    .is_some_and(|parent| parent.has_tag_name("metadata")) =>
            {
                evidence.book_title(text(n))
            }
            "meta" => {
                match (n.attribute("name"), n.attribute("content")) {
                    (Some("calibre:series"), Some(v)) => evidence.series.push(v.trim().into()),
                    (Some("calibre:series_index"), Some(v)) => {
                        evidence.number = Some(v.trim().into())
                    }
                    (Some("cover"), Some(v)) => legacy_cover = Some(v),
                    _ => {}
                }
                let target = n.attribute("refines").and_then(|s| s.strip_prefix('#'));
                match n.attribute("property") {
                    Some("belongs-to-collection") => collections.push((n.attribute("id"), text(n))),
                    Some("collection-type") => {
                        if let Some(id) = target {
                            types.insert(id, text(n));
                        }
                    }
                    Some("group-position") => {
                        if let Some(id) = target {
                            positions.insert(id, text(n));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    for (id, name) in collections {
        if id.and_then(|i| types.get(i)).is_some_and(|t| t == "series") {
            evidence.series.push(name);
            if let Some(position) = id.and_then(|i| positions.get(i)) {
                if evidence
                    .number
                    .as_deref()
                    .zip(Some(position.as_str()))
                    .is_some_and(|(a, b)| a.parse::<f64>().ok() != b.parse::<f64>().ok())
                {
                    return Err(error("Conflicting series positions in this EPUB."));
                }
                evidence.number = Some(position.clone());
            }
        }
    }
    let cover = cover
        .or_else(|| legacy_cover.and_then(|id| items.get(id).cloned()))
        .or(guide_cover);
    let spine = package
        .descendants()
        .filter(|n| n.has_tag_name("itemref") && n.attribute("linear") != Some("no"))
        .take(super::PAGES)
        .map(|n| {
            n.attribute("idref")
                .and_then(|id| items.get(id))
                .cloned()
                .unwrap_or_else(|| Resource::Document(String::new()))
        })
        .collect();
    Ok(Book {
        archive,
        spine,
        cover,
        evidence,
    })
}

fn heading(n: Node<'_, '_>) -> bool {
    matches!(n.tag_name().name(), "h1" | "h2")
        || n.attribute("role") == Some("heading")
        || n.attribute("class")
            .unwrap_or("")
            .split_whitespace()
            .any(|v| matches!(v, "title" | "book-title" | "series-title"))
}

pub(super) fn pages(raw: &str, path: &str, limit: usize) -> Result<Vec<Page>> {
    const REFLOW_CHARS: usize = 900;
    let doc = document(raw)?;
    let body = doc
        .descendants()
        .find(|n| n.has_tag_name("body"))
        .unwrap_or(doc.root_element());
    let mut result = Vec::new();
    let mut page = Page::default();
    let mut chars = 0;
    let mut started = false;
    let mut line = String::new();
    let mut prominent = false;
    // Visit block boundaries in reading order so text beyond a page break cannot enter an earlier heading.
    let events = std::iter::successors(Some((body, true)), |&(node, entering)| {
        if entering {
            return Some(
                node.first_child()
                    .map_or((node, false), |child| (child, true)),
            );
        }
        if node == body {
            return None;
        }
        node.next_sibling()
            .map(|next| (next, true))
            .or_else(|| node.parent().map(|parent| (parent, false)))
    });
    for (node, entering) in events {
        if node
            .ancestors()
            .any(|a| matches!(a.tag_name().name(), "nav" | "script" | "style" | "head"))
        {
            continue;
        }
        if node.is_text() && entering {
            let value = node.text().unwrap_or("").trim();
            if !value.is_empty() {
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(value);
                prominent |= node.ancestors().any(heading);
            }
            continue;
        }
        let tag = node.tag_name().name();
        let pagebreak = entering
            && (node.attribute("role") == Some("doc-pagebreak")
                || node.attributes().any(|a| {
                    a.name() == "type" && a.value().split_whitespace().any(|v| v == "pagebreak")
                }));
        let image = match (entering, tag) {
            (true, "img") => node.attribute("src"),
            (true, "image") => node
                .attributes()
                .find(|a| a.name() == "href")
                .map(|a| a.value()),
            _ => None,
        };
        let boundary = matches!(
            tag,
            "html"
                | "body"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "p"
                | "br"
                | "div"
                | "li"
                | "blockquote"
                | "section"
                | "svg"
        );
        if !boundary && !pagebreak && image.is_none() {
            continue;
        }
        if !line.is_empty() {
            let value = line.split_whitespace().collect::<Vec<_>>().join(" ");
            let count = value.chars().count();
            if (2..=100).contains(&count) && chars + count <= REFLOW_CHARS && page.lines.len() < 40
            {
                page.lines.push((value, prominent));
            }
            line.clear();
            prominent = false;
            chars += count;
            started = true;
            while chars >= REFLOW_CHARS {
                result.push(std::mem::take(&mut page));
                if result.len() == limit {
                    return Ok(result);
                }
                chars -= REFLOW_CHARS;
                started = chars > 0;
            }
        }
        if (pagebreak && started) || (image.is_some() && page.image.is_some()) {
            result.push(std::mem::take(&mut page));
            if result.len() == limit {
                return Ok(result);
            }
            chars = 0;
        }
        if let Some(href) = image {
            page.image = resolve(path, href);
        }
        started |= pagebreak || image.is_some();
    }
    if result.is_empty() || started {
        result.push(page);
    }
    Ok(result)
}
