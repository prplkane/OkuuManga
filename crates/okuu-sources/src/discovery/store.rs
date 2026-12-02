use super::*;
use rusqlite::{Transaction, TransactionBehavior};

pub(in crate::discovery) fn initialize(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS discovery_feeds(
        series TEXT NOT NULL,language TEXT NOT NULL,card TEXT NOT NULL,checked INTEGER NOT NULL,saved INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(series,language));
        CREATE TABLE IF NOT EXISTS discovery_editions(
        series TEXT NOT NULL,language TEXT NOT NULL,id TEXT NOT NULL,position INTEGER NOT NULL,edition TEXT NOT NULL,is_new INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(series,language,id),FOREIGN KEY(series,language) REFERENCES discovery_feeds(series,language) ON DELETE CASCADE);
        CREATE TABLE IF NOT EXISTS discovery_choices(series TEXT NOT NULL,language TEXT NOT NULL,group_key TEXT NOT NULL,release TEXT NOT NULL,
        PRIMARY KEY(series,language,group_key),FOREIGN KEY(series,language) REFERENCES discovery_feeds(series,language) ON DELETE CASCADE);")
}
impl Queue {
    pub(super) fn store_feed(
        &self,
        card: &SeriesCard,
        language: &str,
        releases: &[Edition],
        started: i64,
    ) -> Result<()> {
        let id = card.id.to_string();
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let previous: Option<(bool, i64)> = tx
            .query_row(
                "SELECT saved,checked FROM discovery_feeds WHERE series=? AND language=?",
                params![id, language],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if previous.is_some_and(|(_, t)| t > started) {
            return Ok(());
        }
        let saved = previous.is_some_and(|(saved, _)| saved);
        let flags: BTreeMap<String, bool> = tx
            .prepare("SELECT id,is_new FROM discovery_editions WHERE series=? AND language=?")?
            .query_map(params![id, language], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        tx.execute(
            "INSERT INTO discovery_feeds(series,language,card,checked) VALUES(?,?,?,?)
            ON CONFLICT(series,language) DO UPDATE SET card=excluded.card,checked=excluded.checked",
            params![id, language, serde_json::to_string(card)?, started],
        )?;
        tx.execute(
            "DELETE FROM discovery_editions WHERE series=? AND language=?",
            params![id, language],
        )?;
        {
            let mut insert=tx.prepare("INSERT INTO discovery_editions(series,language,id,position,edition,is_new) VALUES(?,?,?,?,?,?)")?;
            for (pos, release) in releases.iter().enumerate() {
                let release_id = release.id.to_string();
                let new = saved && flags.get(&release_id).copied().unwrap_or(true);
                insert.execute(params![
                    id,
                    language,
                    release_id,
                    pos,
                    serde_json::to_string(release)?,
                    new
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
    pub fn saved_series(&self) -> Result<Vec<SavedSeries>> {
        let mut s=self.db.prepare("SELECT card,language FROM discovery_feeds WHERE saved=1 ORDER BY json_extract(card,'$.title') COLLATE NOCASE,language")?;
        let mut rows = s.query([])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            items.push(SavedSeries {
                series: serde_json::from_str(&row.get::<_, String>(0)?)?,
                language: row.get(1)?,
            });
        }
        Ok(items)
    }
    pub fn save_series(&self, id: Uuid, language: &str, saved: bool) -> Result<SeriesFeed> {
        let id_text = id.to_string();
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let previous: bool = tx
            .query_row(
                "SELECT saved FROM discovery_feeds WHERE series=? AND language=?",
                params![id_text, language],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| invalid("Open the series in this language first."))?;
        if previous != saved {
            tx.execute(
                "UPDATE discovery_feeds SET saved=? WHERE series=? AND language=?",
                params![saved, id_text, language],
            )?;
            tx.execute(
                "UPDATE discovery_editions SET is_new=0 WHERE series=? AND language=?",
                params![id_text, language],
            )?;
        }
        tx.commit()?;
        self.cached_series(id, language)?
            .ok_or_else(|| invalid("Series unavailable."))
    }
    pub fn cached_series(&self, id: Uuid, language: &str) -> Result<Option<SeriesFeed>> {
        let key = id.to_string();
        let tx = self.db.unchecked_transaction()?;
        let Some((json, saved, checked_at)) = tx
            .query_row(
                "SELECT card,saved,checked FROM discovery_feeds WHERE series=? AND language=?",
                params![key, language],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, bool>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        let series: SeriesCard = serde_json::from_str(&json)?;
        let last_reader = tx
            .query_row(
                "SELECT COALESCE(n.name,l.model) FROM last_reader l
                LEFT JOIN reader_names n ON n.device=l.device WHERE l.slot=1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let mut possible = BTreeSet::new();
        let mut local=tx.prepare("SELECT s.detected_chapter FROM source_items s JOIN series t ON t.id=s.series_id
            WHERE (t.mangadex_id=? OR t.title=? COLLATE NOCASE) AND s.language=? AND s.detected_chapter IS NOT NULL
            AND s.id NOT IN(SELECT old_id FROM source_redirects)
            AND NOT EXISTS(SELECT 1 FROM download_jobs j LEFT JOIN source_redirects r ON r.old_id=j.source_id
              WHERE coalesce(r.canonical_id,j.source_id)=s.id AND j.state='complete'
              AND CASE WHEN json_valid(j.source) THEN json_extract(j.source,'$.kind') END='manga_dex')")?;
        for value in
            local.query_map(params![key, series.title, language], |r| r.get::<_, f64>(0))?
        {
            possible.insert(value?.to_string());
        }
        let mut lookup=tx.prepare("SELECT e.edition,e.is_new,j.state,
          EXISTS(SELECT 1 FROM last_reader_outputs d JOIN reader_output_sources m ON m.digest=d.digest
                 LEFT JOIN source_redirects mr ON mr.old_id=m.source_id
                 WHERE coalesce(mr.canonical_id,m.source_id)=s.id AND m.fingerprint=s.source_fingerprint),
          EXISTS(SELECT 1 FROM discovery_choices pref WHERE pref.series=e.series AND pref.language=e.language AND pref.release=e.id)
          FROM discovery_editions e LEFT JOIN download_jobs j ON j.source=json_object('kind','manga_dex','chapter',e.id)
          LEFT JOIN source_redirects r ON r.old_id=j.source_id LEFT JOIN source_items s ON s.id=coalesce(r.canonical_id,j.source_id)
          WHERE e.series=? AND e.language=? ORDER BY e.position")?;
        let mut rows = lookup.query(params![key, language])?;
        let mut releases = Vec::new();
        while let Some(row) = rows.next()? {
            let mut entry: Edition = serde_json::from_str(&row.get::<_, String>(0)?)?;
            entry.state = row.get(2)?;
            entry.on_reader = row.get(3)?;
            entry.preferred = row.get(4)?;
            entry.is_new = row.get::<_, bool>(1)? && entry.state.is_none();
            entry.possible_local = entry.state.is_none()
                && entry
                    .chapter
                    .as_deref()
                    .is_some_and(|v| possible.contains(&normalized_index(v)));
            releases.push(entry);
        }
        Ok(Some(SeriesFeed {
            series,
            language: language.into(),
            saved,
            checked_at,
            last_reader,
            releases,
        }))
    }

    /// Validate every ID against the reviewed feed and enqueue all selected missing releases in one transaction.
    pub fn download_missing(&self, id: Uuid, language: &str, selected: &[Uuid]) -> Result<usize> {
        let key = id.to_string();
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let card: String = tx
            .query_row(
                "SELECT card FROM discovery_feeds WHERE series=? AND language=?",
                params![key, language],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| invalid("Open the chapter list before downloading."))?;
        let series: SeriesCard = serde_json::from_str(&card)?;
        let mut groups = BTreeSet::new();
        let mut added = 0;
        for release_id in selected.iter().collect::<BTreeSet<_>>() {
            let release = release_id.to_string();
            let raw: String = tx
                .query_row(
                    "SELECT edition FROM discovery_editions WHERE series=? AND language=? AND id=?",
                    params![key, language, release],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| {
                    invalid(
                        "A selected release is no longer in this feed. Review the chapter list.",
                    )
                })?;
            let entry: Edition = serde_json::from_str(&raw)?;
            if entry.external {
                return Err(invalid(
                    "This release is available only through its publisher.",
                ));
            }
            if !groups.insert(entry.group_key.clone()) {
                return Err(invalid("Select one edition for each chapter."));
            }
            let label = entry
                .chapter
                .as_deref()
                .map(|s| format!("{} - Chapter {s}", series.title))
                .or(entry.title)
                .unwrap_or_else(|| series.title.clone());
            let spec = serde_json::to_string(&Source::MangaDex {
                chapter: *release_id,
            })?;
            added+=tx.execute("INSERT INTO download_jobs(id,source,title) VALUES(?,?,?) ON CONFLICT(source) DO NOTHING",
                params![Uuid::new_v4().to_string(),spec,label])?;
            tx.execute(
                "INSERT INTO discovery_choices(series,language,group_key,release) VALUES(?,?,?,?)
                ON CONFLICT(series,language,group_key) DO UPDATE SET release=excluded.release",
                params![key, language, entry.group_key, release],
            )?;
        }
        tx.commit()?;
        Ok(added)
    }
}
