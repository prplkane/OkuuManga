use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::providers::canonical_chapter_key;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeBoundaryMap {
    /// Maps canonical chapter key (`"1"`, `"12"`, `"12.5"`) -> 1-based official volume number.
    pub chapter_to_volume: BTreeMap<String, u32>,
}

impl VolumeBoundaryMap {
    pub fn lookup_volume(&self, chapter: f64) -> Option<(u32, bool)> {
        let exact_key = canonical_chapter_key(chapter);
        if let Some(&vol) = self.chapter_to_volume.get(&exact_key) {
            return Some((vol, false));
        }

        // Fractional extra (e.g. `12.5`) not explicitly in `/aggregate`: attach to its base chapter's
        // volume (`12`), but mark `inferred_extra = true` so the packing preview highlights it.
        if (chapter - chapter.floor()).abs() > 1e-6 {
            let base_key = canonical_chapter_key(chapter.floor());
            if let Some(&vol) = self.chapter_to_volume.get(&base_key) {
                return Some((vol, true));
            }
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackingItem {
    pub id: String,
    pub raw_name: String,
    pub scan_group: Option<String>,
    pub language: String,
    pub detected_chapter: Option<f64>,
    pub detected_volume: Option<u32>,
    pub assigned_volume_key: Option<String>,
    pub sort_order: Option<f64>,
    pub user_locked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedChapterItem {
    pub id: String,
    pub number: Option<f64>,
    pub chapter_label: String,
    pub sort_order: f64,
    pub user_locked: bool,
    /// True when placement required a heuristic (e.g. duplicate chapter number from two scanlation
    /// groups or an unmapped `.5` extra) so the UI prompts the reader to glance at it.
    pub uncertain_placement: bool,
    pub uncertainty_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedVolume {
    pub volume_key: String,
    pub display_title: String,
    pub series_index: f64,
    pub chapters: Vec<PlannedChapterItem>,
}

/// Groups imports by volume or by chapter batch, and names each group from its contents.
/// Reader-locked assignments keep their original filing location.
pub fn plan_series_volumes(
    series_title: &str,
    batch_size: u32,
    boundary_map: Option<&VolumeBoundaryMap>,
    items: &[PackingItem],
) -> Vec<PlannedVolume> {
    plan_with_maps(series_title, batch_size, items, |_| boundary_map)
}

pub(crate) fn plan_with_maps<'a>(
    series_title: &str,
    batch_size: u32,
    items: &[PackingItem],
    lookup: impl Fn(&str) -> Option<&'a VolumeBoundaryMap>,
) -> Vec<PlannedVolume> {
    let effective_batch = batch_size.max(1);

    // Detect duplicate chapter numbers across different scanlation groups or editions.
    let mut chapter_counts: HashMap<String, usize> = HashMap::new();
    for it in items {
        if let Some(ch) = it.detected_chapter {
            *chapter_counts.entry(canonical_chapter_key(ch)).or_insert(0) += 1;
        }
    }

    let mut buckets: BTreeMap<(u8, u32, String), Vec<PlannedChapterItem>> = BTreeMap::new();

    for (idx, it) in items.iter().enumerate() {
        let boundary_map = lookup(&it.language);
        let fallback_order = it
            .sort_order
            .or(it.detected_chapter)
            .or_else(|| it.detected_volume.map(|v| v as f64 * 1000.0))
            .unwrap_or((idx + 1) as f64 * 1000.0);

        let mut uncertain = false;
        let mut reasons: Vec<String> = Vec::new();

        if let Some(ch) = it.detected_chapter {
            let key = canonical_chapter_key(ch);
            if chapter_counts.get(&key).copied().unwrap_or(0) > 1 {
                uncertain = true;
                reasons.push(format!("Multiple editions of Ch. {key}"));
            }
        }

        let chosen_vol_key = if it.user_locked
            && let Some(locked_key) = it.assigned_volume_key.as_ref()
        {
            uncertain = false;
            reasons.clear();
            locked_key.clone()
        } else if let Some(key) = it
            .assigned_volume_key
            .as_deref()
            .filter(|k| k.starts_with("vol:"))
        {
            // A reader can edit an unlocked placement until the next import replaces it.
            key.to_owned()
        } else if let Some(v) = it.detected_volume {
            format!("vol:{v}")
        } else if let Some(ch) = it.detected_chapter {
            if let Some(map) = boundary_map
                && let Some((vol_num, inferred_extra)) = map.lookup_volume(ch)
            {
                if inferred_extra {
                    uncertain = true;
                    reasons.push(format!(
                        "Extra Ch. {} attached to Vol. {vol_num:02}",
                        canonical_chapter_key(ch)
                    ));
                }
                format!("vol:{vol_num}")
            } else {
                // Batch mode (`batch:1` = Ch 1..=10, `batch:2` = Ch 11..=20, etc.). A `.5` extra stays with its base chapter.
                let base_ch = ch.floor().max(1.0) as u32;
                let batch_idx = ((base_ch - 1) / effective_batch) + 1;
                if (ch - ch.floor()).abs() > 1e-6 && boundary_map.is_some() {
                    uncertain = true;
                    reasons.push(format!(
                        "Uncollected Ch. {} placed in batch {batch_idx}",
                        canonical_chapter_key(ch)
                    ));
                }
                format!("batch:{batch_idx}")
            }
        } else {
            uncertain = true;
            reasons.push("No volume or chapter number detected".to_string());
            "special:1".to_string()
        };

        let chapter_label = build_chapter_toc_label(it);
        let bucket_sort = volume_key_sort_tuple(&chosen_vol_key);

        buckets
            .entry(bucket_sort)
            .or_default()
            .push(PlannedChapterItem {
                id: it.id.clone(),
                number: it.detected_chapter,
                chapter_label,
                sort_order: fallback_order,
                user_locked: it.user_locked,
                uncertain_placement: uncertain,
                uncertainty_reason: if reasons.is_empty() {
                    None
                } else {
                    Some(reasons.join("; "))
                },
            });
    }

    let mut volumes = Vec::with_capacity(buckets.len());
    for ((kind_rank, num, vol_key), mut chapters) in buckets {
        chapters.sort_by(|a, b| {
            a.sort_order
                .partial_cmp(&b.sort_order)
                .unwrap_or(std::cmp::Ordering::Equal)
                // Legacy locked desktop rows may share the volume number as their sort order.
                .then_with(|| okuu_core::natural_cmp(&a.chapter_label, &b.chapter_label))
                .then_with(|| a.id.cmp(&b.id))
        });

        let (fallback_title, series_index) = match kind_rank {
            0 => {
                let index = vol_key[4..].parse::<f64>().expect("numeric volume key");
                (format!("{series_title} - Vol. {index:02}"), index)
            }
            1 => (format!("{series_title} - Batch {num}"), num as f64),
            _ if chapters.len() == 1 => (series_title.to_owned(), 999.0),
            _ => (format!("{series_title} - Specials"), 999.0),
        };

        let display_title = chapter_numbers(&chapters)
            .map(|label| format!("{series_title} - {label}"))
            .unwrap_or(fallback_title);
        volumes.push(PlannedVolume {
            volume_key: vol_key,
            display_title,
            series_index,
            chapters,
        });
    }

    volumes
}

/// A batch is a filing location. Its title describes the chapters actually present.
fn chapter_numbers(chapters: &[PlannedChapterItem]) -> Option<String> {
    let mut numbers = chapters
        .iter()
        .map(|c| c.number.filter(|n| n.is_finite()))
        .collect::<Option<Vec<_>>>()?;
    numbers.sort_by(f64::total_cmp);
    numbers.dedup();
    if let [only] = numbers.as_slice() {
        return Some(format!("Chapter {}", canonical_chapter_key(*only)));
    }
    let mut ranges = Vec::new();
    let mut iter = numbers.into_iter().peekable();
    while let Some(start) = iter.next() {
        let mut end = start;
        while end.fract() == 0.0 && iter.next_if(|next| *next == end + 1.0).is_some() {
            end += 1.0;
        }
        let mut label = canonical_chapter_key(start);
        if start != end {
            label.push('–');
            label.push_str(&canonical_chapter_key(end));
        }
        ranges.push(label);
    }
    Some(format!("Chapters {}", ranges.join(", ")))
}

fn volume_key_sort_tuple(key: &str) -> (u8, u32, String) {
    if let Some(rest) = key.strip_prefix("vol:")
        && let Ok(n) = rest.parse::<f64>()
        && n.is_finite()
        && (0.0..=u32::MAX as f64).contains(&n)
    {
        return (0, n.floor() as u32, key.to_string());
    }
    if let Some(rest) = key.strip_prefix("batch:")
        && let Ok(n) = rest.parse::<u32>()
    {
        return (1, n, key.to_string());
    }
    (2, 999, key.to_string())
}

fn build_chapter_toc_label(it: &PackingItem) -> String {
    if let Some(ch) = it.detected_chapter {
        let num = canonical_chapter_key(ch);
        if let Some(group) = it.scan_group.as_deref() {
            format!("Chapter {num} ({group})")
        } else {
            format!("Chapter {num}")
        }
    } else if let Some(v) = it.detected_volume {
        format!("Volume {v:02}")
    } else {
        it.raw_name.clone()
    }
}
