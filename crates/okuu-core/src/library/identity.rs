use super::*;

impl LibraryDb {
    pub(super) fn init_source_identity(&self) -> Result<(), LibraryError> {
        self.conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS sources_by_content ON source_items(source_fingerprint);
             CREATE TABLE IF NOT EXISTS source_locations(
               path TEXT PRIMARY KEY, source_id TEXT NOT NULL REFERENCES source_items(id), fingerprint TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS source_redirects(
               old_id TEXT PRIMARY KEY REFERENCES source_items(id), canonical_id TEXT NOT NULL REFERENCES source_items(id));
             CREATE TABLE IF NOT EXISTS library_migrations(name TEXT PRIMARY KEY);"
        )?;
        let done: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM library_migrations WHERE name='archive-identity-v1')",
            [],
            |r| r.get(0),
        )?;
        if !done {
            self.transaction(|db| {
                // Earlier downloads used different physical filenames for identical bytes. Retain their paths,
                // original rows and historical IDs so receipts and completed download links remain readable.
                db.conn.execute_batch("WITH ranked AS (
                  SELECT s.id, first_value(s.id) OVER (PARTITION BY s.source_fingerprint
                    ORDER BY s.user_locked DESC, (m.author_override IS NOT NULL) DESC, s.rowid) canonical
                  FROM source_items s LEFT JOIN source_metadata m ON m.source_id=s.id
                  WHERE s.source_fingerprint LIKE 'v2:%' AND (lower(s.raw_name) LIKE '%.cbz' OR lower(s.raw_name) LIKE '%.zip' OR lower(s.raw_name) LIKE '%.7z' OR lower(s.raw_name) LIKE '%.cb7'))
                  INSERT OR IGNORE INTO source_redirects SELECT id,canonical FROM ranked WHERE id<>canonical;
                  INSERT OR IGNORE INTO source_locations SELECT s.source_path,r.canonical_id,s.source_fingerprint FROM source_items s JOIN source_redirects r ON r.old_id=s.id;
                  INSERT INTO source_metadata(source_id,fingerprint,title,authors,author_override)
                  SELECT r.canonical_id,m.fingerprint,m.title,m.authors,m.author_override
                  FROM source_redirects r JOIN source_items s ON s.id=r.old_id
                  JOIN source_metadata m ON m.source_id=s.id AND m.fingerprint=s.source_fingerprint
                  WHERE r.canonical_id<>r.old_id ORDER BY s.user_locked DESC,s.rowid
                  ON CONFLICT(source_id) DO UPDATE SET
                    title=coalesce(source_metadata.title,excluded.title),
                    authors=CASE WHEN source_metadata.authors='[]' THEN excluded.authors ELSE source_metadata.authors END,
                    author_override=coalesce(source_metadata.author_override,excluded.author_override);
                  INSERT OR IGNORE INTO library_migrations VALUES('archive-identity-v1');")?;
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Whole-file hashes recognize other acquisition paths. Filename and chapter numbers are not identities.
    pub fn exact_archive(
        &self,
        fingerprint: &str,
    ) -> Result<Option<SourceItemRecord>, LibraryError> {
        let id: Option<String> = self.conn.query_row("SELECT id FROM source_items WHERE source_fingerprint=? AND id NOT IN (SELECT old_id FROM source_redirects) ORDER BY rowid LIMIT 1",
            [fingerprint], |r| r.get(0)).optional()?;
        id.map(|id| self.get_source_item(&id)).transpose()
    }

    /// Directory imports retain their individual source path.
    pub fn has_directory_source(
        &self,
        path: &Path,
        fingerprint: &str,
    ) -> Result<bool, LibraryError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM source_items WHERE source_path=? AND source_fingerprint=?)",
            params![path.to_string_lossy(),fingerprint], |row| row.get(0),
        )?)
    }

    pub fn reuse_archive(
        &self,
        input: &SourceItemInput,
    ) -> Result<Option<SourceItemRecord>, LibraryError> {
        // If one copy was replaced, keep the previous book attached to a surviving copy.
        let previous: Option<(String, String)> = self.conn.query_row(
            "SELECT id,source_fingerprint FROM source_items s WHERE source_path=?1
             AND id NOT IN (SELECT old_id FROM source_redirects)
             AND NOT EXISTS(SELECT 1 FROM source_locations l WHERE l.path=?1 AND l.source_id<>s.id)",
            [&input.source_path], |r| Ok((r.get(0)?,r.get(1)?)),
        ).optional()?;
        if let Some((id, old_hash)) = previous
            && old_hash != input.source_fingerprint
            && let Some(other) = self.verified_copy(&id, &old_hash, &input.source_path)?
        {
            self.conn.execute(
                "UPDATE source_items SET source_path=? WHERE id=?",
                params![other, id],
            )?;
        }
        let Some(source) = self.exact_archive(&input.source_fingerprint)? else {
            return Ok(None);
        };
        let primary: String = self.conn.query_row(
            "SELECT source_path FROM source_items WHERE id=?",
            [&source.id],
            |r| r.get(0),
        )?;
        if primary == input.source_path {
            return Ok(None);
        }
        if source.source_missing {
            self.conn.execute(
                "INSERT OR IGNORE INTO source_locations VALUES(?,?,?)",
                params![primary, source.id, input.source_fingerprint],
            )?;
            self.conn.execute(
                "UPDATE source_items SET source_path=?,source_missing=0 WHERE id=?",
                params![input.source_path, source.id],
            )?;
        }
        self.record_archive_location(&source.id, input)?;
        Ok(Some(self.get_source_item(&source.id)?))
    }

    pub fn record_archive_location(
        &self,
        id: &str,
        input: &SourceItemInput,
    ) -> Result<(), LibraryError> {
        self.set_archive_location(id, &input.source_path, &input.source_fingerprint)
    }

    fn set_archive_location(
        &self,
        id: &str,
        path: &str,
        fingerprint: &str,
    ) -> Result<(), LibraryError> {
        self.conn.execute(
            "INSERT INTO source_locations(path,source_id,fingerprint) VALUES(?,?,?)
             ON CONFLICT(path) DO UPDATE SET source_id=excluded.source_id,fingerprint=excluded.fingerprint",
            params![path, id, fingerprint],
        )?;
        Ok(())
    }

    /// The book whose archive was recorded at this path, unless another book took the path over.
    pub fn archive_at_path(&self, path: &str) -> Result<Option<SourceItemRecord>, LibraryError> {
        let id: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM source_items s WHERE source_path=?1
             AND id NOT IN (SELECT old_id FROM source_redirects)
             AND NOT EXISTS(SELECT 1 FROM source_locations l WHERE l.path=?1 AND l.source_id<>s.id)
             ORDER BY rowid LIMIT 1",
                [path],
                |r| r.get(0),
            )
            .optional()?;
        id.map(|id| self.get_source_item(&id)).transpose()
    }

    /// True when the archive at the source's path holds other bytes than its book was made from.
    /// Folder sources rebuild the same book when their pages are edited.
    pub fn replaced_archive(
        &self,
        source: &SourceItemRecord,
        current: &str,
    ) -> Result<bool, LibraryError> {
        let path = Path::new(&source.source_path);
        if source.source_missing || current == source.source_fingerprint || !path.is_file() {
            return Ok(false);
        }
        if !source.source_fingerprint.starts_with("v2:") {
            // Earlier libraries sampled each archive. A matching sample is the same archive.
            return Ok(legacy_fingerprint(path)? != source.source_fingerprint);
        }
        Ok(true)
    }

    /// Check an archive by its size and modified time, reading its bytes only when they changed.
    /// Listing skips an archive the library hasn't read in full or built into `volume_id`, so it
    /// doesn't read every file. Converting that archive still checks it.
    pub fn archive_replaced(
        &self,
        source: &SourceItemRecord,
        volume_id: Option<&str>,
    ) -> Result<bool, LibraryError> {
        let path = Path::new(&source.source_path);
        if source.source_missing || !path.is_file() {
            return Ok(false);
        }
        let known: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM source_stamps WHERE path=?1)
                OR EXISTS(SELECT 1 FROM conversion_cache WHERE volume_id=?2)",
            params![source.source_path, volume_id],
            |row| row.get(0),
        )?;
        Ok(known && self.replaced_archive(source, &self.current_fingerprint(path)?)?)
    }

    /// Keep the book and its place on readers, and build it from the archive's new pages.
    pub fn adopt_replaced_archive(
        &self,
        source: &SourceItemRecord,
        current: &str,
    ) -> Result<(), LibraryError> {
        self.refresh_fingerprint(source, current)?;
        self.set_archive_location(&source.id, &source.source_path, current)
    }

    fn verified_copy(
        &self,
        id: &str,
        hash: &str,
        exclude: &str,
    ) -> Result<Option<String>, LibraryError> {
        let mut q=self.conn.prepare("SELECT path FROM source_locations WHERE source_id=? AND fingerprint=? AND path<>? ORDER BY path")?;
        for path in q.query_map(params![id, hash, exclude], |r| r.get::<_, String>(0))? {
            let path = path?;
            if compute_source_fingerprint(Path::new(&path)).is_ok_and(|actual| actual == hash) {
                return Ok(Some(path));
            }
        }
        Ok(None)
    }
    pub(super) fn available_source(
        &self,
        mut source: SourceItemRecord,
    ) -> Result<SourceItemRecord, LibraryError> {
        let displaced: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM source_locations WHERE path=? AND source_id<>?)",
            params![source.source_path, source.id],
            |row| row.get(0),
        )?;
        source.source_missing = displaced || !Path::new(&source.source_path).exists();
        if source.source_missing
            && let Some(copy) =
                self.verified_copy(&source.id, &source.source_fingerprint, &source.source_path)?
        {
            source.source_path = copy;
            source.source_missing = false;
        }
        Ok(source)
    }
}

pub(super) fn replaced_archive_error(source: &SourceItemRecord) -> LibraryError {
    LibraryError::ReplacedArchive {
        source_id: source.id.clone(),
        name: source.raw_name.clone(),
    }
}
