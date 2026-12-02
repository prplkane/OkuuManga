use super::{AuthorReview, byline, flagged};
use crate::{Applied, Reader, Result, digest, error, file_stamp, opening, organize};
use okuu_core::{
    natural_cmp,
    reader::{AuthorEdit, ReaderBook},
};
use okuu_kobo::Manager;
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct HeldAuthor {
    pub id: String,
    pub title: String,
    pub reason: &'static str,
}

#[derive(Debug, Serialize)]
pub struct SeriesAuthorReview {
    pub series: String,
    pub name: String,
    pub edits: Vec<AuthorEdit>,
    pub held: Vec<HeldAuthor>,
    pub token: String,
}

fn hold(
    book: &ReaderBook,
    evidence: Option<&opening::Evidence>,
    review: &AuthorReview,
    series: &str,
    name: &str,
    needs_own_credit: bool,
) -> Option<&'static str> {
    if !organize::numbered_chapter(book) {
        return Some("Review this volume or unnumbered book individually.");
    }
    let Some(e) = evidence else {
        return Some("Opening pages are unavailable.");
    };
    if byline::special(&book.title) || e.lines.iter().any(|l| byline::special(&l.text)) {
        return Some("The book identifies a one-shot, anthology or guest contribution.");
    }
    if e.artists
        .iter()
        .filter(|artist| super::usable(artist))
        .any(|artist| {
            !name
                .split([',', ';', '&'])
                .any(|credited| credited.trim().eq_ignore_ascii_case(artist))
        })
    {
        return Some("The book credits a separate artist.");
    }
    if review.conflicting
        || review
            .proposed
            .as_ref()
            .is_some_and(|n| !n.eq_ignore_ascii_case(name))
    {
        return Some("The book has a different or conflicting creator credit.");
    }
    if e.series.iter().any(|s| !byline::same_title(s, series))
        || e.lines.iter().any(|l| {
            l.source == "Embedded book title"
                && organize::label(&l.text).is_some()
                && !byline::same_title(&l.text, series)
                && !byline::same_title(&l.text, &book.title)
        })
    {
        return Some("The book names a different title or series.");
    }
    if !e
        .lines
        .iter()
        .any(|l| l.source.starts_with("Opening page ") && byline::same_title(&l.text, series))
    {
        return Some("The opening pages do not confirm this series title.");
    }
    if needs_own_credit
        && !e.authors.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
        && !e.lines.iter().enumerate().any(|(i, l)| {
            l.source.starts_with("Opening page ")
                && byline::printed(book, e, i).is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
    {
        return Some("This edition or volume needs its own matching creator credit.");
    }
    None
}

impl Reader {
    pub(super) fn review_anchor(
        &self,
        books: &[ReaderBook],
        book: &ReaderBook,
        replacement: Option<&str>,
        evidence: Option<&opening::Evidence>,
        ocr: &opening::Recognizer,
    ) -> Result<AuthorReview> {
        let direct = self.review_book(books, book, None, evidence)?;
        if !direct.conflicting
            && direct.proposed.is_none()
            && let (Some(series), Some(evidence)) = (book.series.as_deref(), evidence)
            && let Some(credit) =
                self.credited_chapter(books, book, series, evidence, &direct, ocr)?
        {
            let mut enriched = evidence.clone();
            enriched.authors.push(credit);
            return self.review_book(books, book, replacement, Some(&enriched));
        }
        if replacement.is_none() {
            return Ok(direct);
        }
        self.review_book(books, book, replacement, evidence)
    }

    fn credited_chapter(
        &self,
        books: &[ReaderBook],
        book: &ReaderBook,
        series: &str,
        evidence: &opening::Evidence,
        direct: &AuthorReview,
        ocr: &opening::Recognizer,
    ) -> Result<Option<(String, String)>> {
        let credited: Vec<_> = books
            .iter()
            .filter(|b| {
                b.editable
                    && b.folder == book.folder
                    && b.series
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(series))
            })
            .filter_map(|b| {
                b.author
                    .as_deref()
                    .filter(|a| super::usable(a))
                    .map(|a| (b, a))
            })
            .collect();
        let Some(&(_, name)) = credited.first() else {
            return Ok(None);
        };
        if credited
            .iter()
            .any(|(_, author)| !name.eq_ignore_ascii_case(author))
            || hold(book, Some(evidence), direct, series, name, false).is_some()
        {
            return Ok(None);
        }
        let volume = organize::printed_volume(&book.title);
        for (seed, _) in credited {
            if !organize::numbered_chapter(seed) || organize::printed_volume(&seed.title) != volume
            {
                continue;
            }
            let Ok(source) = opening::Book::open(self.root(), seed) else {
                continue;
            };
            let source = source.inspect(ocr);
            let proof = self.review_book(books, seed, None, Some(&source))?;
            if hold(seed, Some(&source), &proof, series, name, false).is_none() {
                return Ok(Some((
                    name.into(),
                    format!("Matching chapter credited on this reader ({})", seed.title),
                )));
            }
        }
        Ok(None)
    }

    pub fn preview_series_authors(
        &self,
        db: &Path,
        id: &str,
        name: &str,
        author_token: &str,
    ) -> Result<SeriesAuthorReview> {
        let (books, _, _) = self.read(db, None)?;
        let anchor = books
            .iter()
            .find(|b| b.id == id && flagged(b))
            .ok_or_else(|| error("Review the selected book again."))?;
        let series = anchor
            .series
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| error("The selected book has no recorded series."))?;
        let ocr = opening::Recognizer::new();
        let inspect = |b: &ReaderBook| {
            opening::Book::open(self.root(), b)
                .ok()
                .map(|p| p.inspect(&ocr))
        };
        let source = inspect(anchor);
        let verified = self.review_anchor(&books, anchor, Some(name), source.as_ref(), &ocr)?;
        if verified.token != author_token {
            return Err(error(
                "The author evidence changed. Review the selected book again.",
            ));
        }
        let name = verified.proposed.as_deref().expect("validated manual name");
        let direct = self.review_book(&books, anchor, None, source.as_ref())?;
        let anchor_reason = hold(anchor, source.as_ref(), &direct, series, name, false);
        let same_edition = |b: &ReaderBook| {
            b.folder == anchor.folder
                && b.series
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(series))
        };
        let varying = books
            .iter()
            .filter(|b| same_edition(b))
            .filter_map(|b| b.author.as_deref())
            .any(|n| super::usable(n) && !n.eq_ignore_ascii_case(name));
        let volume = organize::printed_volume(&anchor.title);
        let mut peers: Vec<_> = books
            .iter()
            .filter(|b| b.id != id && flagged(b) && same_edition(b))
            .collect();
        peers.sort_by(|a, b| {
            natural_cmp(
                a.number.as_deref().unwrap_or(""),
                b.number.as_deref().unwrap_or(""),
            )
            .then_with(|| a.id.cmp(&b.id))
        });
        let mut edits = vec![AuthorEdit::from_book(anchor)];
        let mut held = Vec::new();
        let mut proofs = vec![(verified.token.clone(), file_stamp(self.root(), anchor))];
        for b in peers {
            let reason = if anchor_reason.is_some() {
                Some(
                    "The selected book's opening pages or credits cannot establish a shared chapter author.",
                )
            } else if !organize::numbered_chapter(b) {
                Some("Review this volume or unnumbered book individually.")
            } else {
                let e = inspect(b);
                let review = self.review_book(&books, b, None, e.as_ref())?;
                let reason = hold(
                    b,
                    e.as_ref(),
                    &review,
                    series,
                    name,
                    varying || organize::printed_volume(&b.title) != volume,
                );
                if reason.is_none() {
                    proofs.push((review.token, file_stamp(self.root(), b)));
                }
                reason
            };
            if let Some(reason) = reason {
                held.push(HeldAuthor {
                    id: b.id.clone(),
                    title: b.title.clone(),
                    reason,
                });
            } else {
                edits.push(AuthorEdit::from_book(b));
            }
        }
        self.verify_mount()?;
        let token = digest(serde_json::to_vec(&(
            self.id(),
            id,
            name,
            &edits,
            &held,
            proofs,
        ))?);
        Ok(SeriesAuthorReview {
            series: series.into(),
            name: name.into(),
            edits,
            held,
            token,
        })
    }

    pub fn apply_series_authors(
        &self,
        db: &Path,
        cache: &Path,
        id: &str,
        name: &str,
        author_token: &str,
        token: &str,
    ) -> Result<Applied> {
        let Self::Kobo(device) = self else {
            return Err(error(
                "Series author edits require a supported Kobo catalog.",
            ));
        };
        let plan = self.preview_series_authors(db, id, name, author_token)?;
        if plan.token != token || plan.edits.len() < 2 {
            return Err(error("The matching chapters changed. Preview them again."));
        }
        let applied =
            Manager::open(device.clone(), db, cache)?.change_authors(&plan.edits, &plan.name)?;
        Ok(Applied {
            updated: applied.updated,
            backup: applied.backup,
        })
    }
}
