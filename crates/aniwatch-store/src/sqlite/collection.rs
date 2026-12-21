use std::collections::HashMap;

use aniwatch_types::{
    CollectionEntry, CollectionTable, MalId, MediaCardTable, MediaId, Score100, WatchStatus,
};
use rusqlite::{params, OptionalExtension};
use smol_str::SmolStr;

use crate::error::StoreError;

use super::{prepare_id_query, SqliteStore, ID_BATCH_SIZE};

struct CollectionRow {
    media_id: i64,
    mal_id: Option<i64>,
    status: i64,
    progress: i64,
    score: Option<i64>,
    updated_at_ms: i64,
}

impl CollectionRow {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            media_id: row.get(0)?,
            mal_id: row.get(1)?,
            status: row.get(2)?,
            progress: row.get(3)?,
            score: row.get(4)?,
            updated_at_ms: row.get(5)?,
        })
    }

    fn decode(self) -> Result<CollectionEntry, StoreError> {
        Ok(CollectionEntry {
            media_id: MediaId::try_from(self.media_id)?,
            mal_id: self.mal_id.map(MalId::try_from).transpose()?,
            status: decode_watch_status(self.status)?,
            progress: u16::try_from(self.progress).unwrap_or(u16::MAX),
            score: self.score.map(Score100::try_from).transpose()?,
            updated_at_ms: u64::try_from(self.updated_at_ms).unwrap_or(0),
        })
    }
}

impl SqliteStore {
    /// Lists all offline-first collection entries ordered by `updated_at_ms` descending.
    pub fn list_collection(&self) -> Result<Vec<CollectionEntry>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT media_id, mal_id, status, progress, score, updated_at_ms
             FROM collection_entries ORDER BY updated_at_ms DESC",
        )?;
        let rows = stmt.query_map([], CollectionRow::read)?;
        rows.map(|row| row?.decode()).collect()
    }

    /// Looks up a single collection entry by primary key.
    pub fn get_collection_entry(
        &self,
        media_id: MediaId,
    ) -> Result<Option<CollectionEntry>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT media_id, mal_id, status, progress, score, updated_at_ms
             FROM collection_entries WHERE media_id = ?1",
        )?;
        stmt.query_row([media_id.get()], CollectionRow::read)
            .optional()?
            .map(CollectionRow::decode)
            .transpose()
    }

    /// Refreshes only the requested cards, including duplicate IDs and removed entries.
    pub fn apply_watch_statuses(&self, cards: &mut MediaCardTable) -> Result<(), StoreError> {
        if cards.is_empty() {
            return Ok(());
        }
        let mut statuses = HashMap::with_capacity(cards.len());
        {
            let conn = self.read_conn();
            for chunk in cards.ids.chunks(ID_BATCH_SIZE) {
                let mut stmt = prepare_id_query(
                    &conn,
                    "SELECT media_id, status FROM collection_entries WHERE media_id",
                    chunk.len(),
                )?;
                let ids = chunk.iter().map(|id| id.get());
                let mut rows = stmt.query(rusqlite::params_from_iter(ids))?;
                while let Some(row) = rows.next()? {
                    let id = MediaId::try_from(row.get::<_, i64>(0)?)?;
                    statuses.insert(id, decode_watch_status(row.get(1)?)?);
                }
            }
        }
        for (id, status) in cards.ids.iter().zip(&mut cards.watch_statuses) {
            *status = statuses.get(id).copied();
        }
        Ok(())
    }

    /// Inserts or updates a collection entry.
    pub fn upsert_collection(&self, entry: &CollectionEntry) -> Result<(), StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO collection_entries (media_id, mal_id, status, progress, score, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(media_id) DO UPDATE SET
                 mal_id = excluded.mal_id,
                 status = excluded.status,
                 progress = excluded.progress,
                 score = excluded.score,
                 updated_at_ms = excluded.updated_at_ms",
        )?;
        let ts = i64::try_from(entry.updated_at_ms).unwrap_or(i64::MAX);
        stmt.execute(params![
            i64::from(entry.media_id.get()),
            entry.mal_id.map(|m| i64::from(m.get())),
            i64::from(entry.status as u8),
            i64::from(entry.progress),
            entry.score.map(|s| i64::from(s.get())),
            ts,
        ])?;
        let mut del_tomb = conn.prepare_cached(
            "DELETE FROM sync_tombstones
             WHERE entity_kind = ?1 AND entity_key = ?2 AND deleted_at_ms <= ?3",
        )?;
        del_tomb.execute(params![
            super::SYNC_TOMBSTONE_COLLECTION,
            entry.media_id.get().to_string(),
            ts,
        ])?;
        Ok(())
    }

    /// Deletes a collection entry, returning `true` if a row was removed.
    pub fn delete_collection(&self, media_id: MediaId) -> Result<bool, StoreError> {
        let now_ts = i64::try_from(aniwatch_types::now_unix_ms()).unwrap_or(i64::MAX);
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("DELETE FROM collection_entries WHERE media_id = ?1")?;
        let changed = stmt.execute(params![i64::from(media_id.get())])?;
        if changed > 0 {
            let mut tomb = conn.prepare_cached(
                "INSERT INTO sync_tombstones (entity_kind, entity_key, deleted_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(entity_kind, entity_key) DO UPDATE SET
                     deleted_at_ms = MAX(sync_tombstones.deleted_at_ms, excluded.deleted_at_ms)",
            )?;
            tomb.execute(params![
                super::SYNC_TOMBSTONE_COLLECTION,
                media_id.get().to_string(),
                now_ts,
            ])?;
        }
        Ok(changed > 0)
    }

    /// Batch-updates `status` (and `updated_at_ms`) for multiple collection entries in one transaction.
    pub fn batch_set_watch_status(
        &self,
        media_ids: &[MediaId],
        status: WatchStatus,
        now_ms: u64,
    ) -> Result<usize, StoreError> {
        if media_ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut changed = 0usize;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE collection_entries SET status = ?1, updated_at_ms = ?2 WHERE media_id = ?3",
            )?;
            let st_raw = i64::from(status as u8);
            let ts = i64::try_from(now_ms).unwrap_or(i64::MAX);
            for &id in media_ids {
                changed += stmt.execute(params![st_raw, ts, i64::from(id.get())])?;
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Batch-deletes collection entries in one transaction.
    pub fn batch_delete_collection(&self, media_ids: &[MediaId]) -> Result<usize, StoreError> {
        if media_ids.is_empty() {
            return Ok(0);
        }
        let now_ts = i64::try_from(aniwatch_types::now_unix_ms()).unwrap_or(i64::MAX);
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut changed = 0usize;
        {
            let mut stmt = tx.prepare_cached("DELETE FROM collection_entries WHERE media_id = ?1")?;
            let mut tomb = tx.prepare_cached(
                "INSERT INTO sync_tombstones (entity_kind, entity_key, deleted_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(entity_kind, entity_key) DO UPDATE SET
                     deleted_at_ms = MAX(sync_tombstones.deleted_at_ms, excluded.deleted_at_ms)",
            )?;
            for &id in media_ids {
                let removed = stmt.execute(params![i64::from(id.get())])?;
                if removed > 0 {
                    tomb.execute(params![
                        super::SYNC_TOMBSTONE_COLLECTION,
                        id.get().to_string(),
                        now_ts,
                    ])?;
                    changed += removed;
                }
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Computes local "Wrapped"-style library insights strictly from cached SQLite metadata.
    pub fn compute_library_insights(&self) -> Result<aniwatch_types::LibraryInsights, StoreError> {
        use std::collections::HashMap;

        type InsightRow = (i64, Option<i64>, i64, Option<Vec<u8>>, Option<Vec<u8>>);
        let rows: Vec<InsightRow> = {
            let conn = self.read_conn();
            let mut stmt = conn.prepare_cached(
                "SELECT c.media_id, c.score, c.updated_at_ms, mc.payload_blob, md.payload_blob
                 FROM collection_entries c
                 LEFT JOIN media_cards mc ON mc.media_id = c.media_id
                 LEFT JOIN media_details md ON md.media_id = c.media_id",
            )?;
            let iter = stmt.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            iter.collect::<rusqlite::Result<Vec<InsightRow>>>()?
        };

        let mut genre_counts: HashMap<SmolStr, u32> = HashMap::new();
        let mut genre_weights: HashMap<SmolStr, u32> = HashMap::new();
        let mut studio_counts: HashMap<SmolStr, u32> = HashMap::new();
        let mut year_counts: HashMap<u16, u32> = HashMap::new();
        let mut month_counts: HashMap<SmolStr, u32> = HashMap::new();

        for (_mid, score_opt, updated_raw, card_blob, detail_blob) in rows {
            let weight = match score_opt.and_then(|s| u32::try_from(s).ok()) {
                Some(s) if s >= 80 => 3,
                Some(s) if s >= 60 => 2,
                _ => 1,
            };
            if let Ok(updated_ms) = u64::try_from(updated_raw) {
                if updated_ms > 0 {
                    let secs = updated_ms / 1000;
                    let (season, year) = aniwatch_types::season_and_year_from_unix_secs(secs);
                    let month_key = match season {
                        aniwatch_types::MediaSeason::Winter => format!("{year} Зима"),
                        aniwatch_types::MediaSeason::Spring => format!("{year} Весна"),
                        aniwatch_types::MediaSeason::Summer => format!("{year} Лето"),
                        aniwatch_types::MediaSeason::Fall => format!("{year} Осень"),
                    };
                    *month_counts.entry(SmolStr::from(month_key)).or_insert(0) += 1;
                }
            }
            if let Some(ref b) = detail_blob {
                if let Ok(detail) = postcard::from_bytes::<aniwatch_types::MediaDetail>(b) {
                    for g in detail.card.genres.iter() {
                        *genre_counts.entry(g.clone()).or_insert(0) += 1;
                        *genre_weights.entry(g.clone()).or_insert(0) += weight;
                    }
                    for s in &detail.studios {
                        *studio_counts.entry(s.clone()).or_insert(0) += 1;
                    }
                    if let Some(y) = detail.card.year {
                        *year_counts.entry(y).or_insert(0) += 1;
                    }
                    continue;
                }
            }
            if let Some(ref b) = card_blob {
                if let Ok(card) = postcard::from_bytes::<aniwatch_types::MediaCard>(b) {
                    for g in card.genres.iter() {
                        *genre_counts.entry(g.clone()).or_insert(0) += 1;
                        *genre_weights.entry(g.clone()).or_insert(0) += weight;
                    }
                    if let Some(y) = card.year {
                        *year_counts.entry(y).or_insert(0) += 1;
                    }
                }
            }
        }

        let mut top_genres: Vec<_> = genre_counts.into_iter().collect();
        top_genres.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top_genres.truncate(8);

        let mut rec_genres: Vec<_> = genre_weights.into_iter().collect();
        rec_genres.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let recommended_genres = rec_genres.into_iter().take(2).map(|(g, _)| g).collect();

        let mut top_studios: Vec<_> = studio_counts.into_iter().collect();
        top_studios.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top_studios.truncate(8);

        let mut by_year: Vec<_> = year_counts.into_iter().collect();
        by_year.sort_by_key(|b| std::cmp::Reverse(b.0));
        by_year.truncate(8);

        let mut by_month: Vec<_> = month_counts.into_iter().collect();
        by_month.sort_by_key(|b| std::cmp::Reverse(b.0.clone()));
        by_month.truncate(8);

        Ok(aniwatch_types::LibraryInsights {
            top_genres,
            top_studios,
            by_year,
            by_month,
            recommended_genres,
        })
    }

    /// Loads the user's collection as an SoA `CollectionTable`, joining cached `media_cards`
    /// and `dataset_titles` / `dataset_mal_map` for titles and thumbnails.
    pub fn load_collection_table(&self) -> Result<CollectionTable, StoreError> {
        type JoinedRow = (CollectionRow, Option<Vec<u8>>, Option<String>);
        let rows = {
            let conn = self.read_conn();
            let mut stmt = conn.prepare_cached(
                "SELECT c.media_id,
                        COALESCE(c.mal_id, m.mal_id, dm.mal_id) AS resolved_mal_id,
                        c.status,
                        c.progress,
                        c.score,
                        c.updated_at_ms,
                        m.payload_blob,
                        dt.ru_title
                 FROM collection_entries c
                 LEFT JOIN media_cards m ON m.media_id = c.media_id
                 LEFT JOIN dataset_mal_map dm ON dm.anilist_id = c.media_id
                 LEFT JOIN dataset_titles dt ON dt.mal_id = COALESCE(c.mal_id, m.mal_id, dm.mal_id)
                 ORDER BY c.updated_at_ms DESC",
            )?;
            let iter =
                stmt.query_map([], |r| Ok((CollectionRow::read(r)?, r.get(6)?, r.get(7)?)))?;
            iter.collect::<rusqlite::Result<Vec<JoinedRow>>>()?
        };

        let mut table = CollectionTable::with_capacity(rows.len());
        for (row, card_blob, ru) in rows {
            let entry = row.decode()?;
            let media_id = entry.media_id;
            let card = match card_blob.as_deref() {
                Some(b) => self.decode_card_or_evict(media_id, b, "load_collection_table")?,
                None => None,
            };
            let (episodes, title, thumb_url) = match card {
                Some(c) => (c.episodes, c.title, c.thumb_url),
                None => (None, SmolStr::new(format!("#{}", media_id.get())), None),
            };
            let russian_title = ru.filter(|s| !s.is_empty()).map(SmolStr::from);

            table.push(&entry, episodes, title, russian_title, thumb_url);
        }
        Ok(table)
    }

    /// Merges remote collection entries into SQLite using last-write-wins by `updated_at_ms`.
    /// Returns `(imported, skipped)`.
    pub fn merge_collection_entries(
        &self,
        incoming: &[CollectionEntry],
    ) -> Result<(u32, u32), StoreError> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut imported = 0u32;
        let mut skipped = 0u32;

        {
            let mut upsert_stmt = tx.prepare_cached(
                "INSERT INTO collection_entries (media_id, mal_id, status, progress, score, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(media_id) DO UPDATE SET
                    mal_id = COALESCE(excluded.mal_id, collection_entries.mal_id),
                    status = excluded.status,
                    progress = excluded.progress,
                    score = excluded.score,
                    updated_at_ms = excluded.updated_at_ms
                 WHERE excluded.updated_at_ms >= collection_entries.updated_at_ms",
            )?;

            for entry in incoming {
                let media_id = i64::from(entry.media_id.get());
                let incoming_ts = i64::try_from(entry.updated_at_ms).unwrap_or(i64::MAX);
                let mal_id = entry.mal_id.map(|m| i64::from(m.get()));
                let status = i64::from(entry.status as u8);
                let progress = i64::from(entry.progress);
                let score = entry.score.map(|s| i64::from(s.get()));
                let changed = upsert_stmt.execute(params![
                    media_id,
                    mal_id,
                    status,
                    progress,
                    score,
                    incoming_ts,
                ])?;
                if changed > 0 {
                    imported = imported.saturating_add(1);
                } else {
                    skipped = skipped.saturating_add(1);
                }
            }
        }

        tx.commit()?;
        Ok((imported, skipped))
    }
}

fn decode_watch_status(raw: i64) -> Result<WatchStatus, StoreError> {
    match raw {
        0 => Ok(WatchStatus::Watching),
        1 => Ok(WatchStatus::Completed),
        2 => Ok(WatchStatus::Paused),
        3 => Ok(WatchStatus::Dropped),
        4 => Ok(WatchStatus::Planning),
        5 => Ok(WatchStatus::Repeating),
        _ => Err(StoreError::InvalidKey("unknown WatchStatus in SQLite")),
    }
}
