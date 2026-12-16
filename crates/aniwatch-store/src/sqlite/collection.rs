use aniwatch_types::{CollectionEntry, CollectionTable, MalId, MediaId, Score100, WatchStatus};
use rusqlite::{params, OptionalExtension};
use smol_str::SmolStr;

use crate::error::StoreError;

use super::SqliteStore;

impl SqliteStore {
    /// Lists all offline-first collection entries ordered by `updated_at_ms` descending.
    pub fn list_collection(&self) -> Result<Vec<CollectionEntry>, StoreError> {
        type RawCollectionRow = (i64, Option<i64>, i64, i64, Option<i64>, i64);
        let rows: Vec<RawCollectionRow> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT media_id, mal_id, status, progress, score, updated_at_ms
                 FROM collection_entries
                 ORDER BY updated_at_ms DESC",
            )?;
            let mut iter = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
            let mut out = Vec::new();
            for item in &mut iter {
                out.push(item?);
            }
            out
        };

        let mut entries = Vec::with_capacity(rows.len());
        for (media_raw, mal_raw, status_raw, progress_raw, score_raw, updated_raw) in rows {
            let media_id = MediaId::try_from(media_raw)?;
            let mal_id = mal_raw.map(MalId::try_from).transpose()?;
            let status = decode_watch_status(status_raw)?;
            let progress = u16::try_from(progress_raw).unwrap_or(u16::MAX);
            let score = score_raw.map(Score100::try_from).transpose()?;
            let updated_at_ms = u64::try_from(updated_raw).unwrap_or(0);
            entries.push(CollectionEntry {
                media_id,
                mal_id,
                status,
                progress,
                score,
                updated_at_ms,
            });
        }
        Ok(entries)
    }

    /// Looks up a single collection entry by `MediaId` primary key in O(1).
    pub fn get_collection_entry(
        &self,
        media_id: MediaId,
    ) -> Result<Option<CollectionEntry>, StoreError> {
        type RawSingleRow = (Option<i64>, i64, i64, Option<i64>, i64);
        let row: Option<RawSingleRow> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT mal_id, status, progress, score, updated_at_ms
                 FROM collection_entries WHERE media_id = ?1",
            )?;
            stmt.query_row(params![i64::from(media_id.get())], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?
        };
        let Some((mal_raw, status_raw, progress_raw, score_raw, updated_raw)) = row else {
            return Ok(None);
        };
        Ok(Some(CollectionEntry {
            media_id,
            mal_id: mal_raw.map(MalId::try_from).transpose()?,
            status: decode_watch_status(status_raw)?,
            progress: u16::try_from(progress_raw).unwrap_or(u16::MAX),
            score: score_raw.map(Score100::try_from).transpose()?,
            updated_at_ms: u64::try_from(updated_raw).unwrap_or(0),
        }))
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
        stmt.execute(params![
            i64::from(entry.media_id.get()),
            entry.mal_id.map(|m| i64::from(m.get())),
            i64::from(entry.status as u8),
            i64::from(entry.progress),
            entry.score.map(|s| i64::from(s.get())),
            i64::try_from(entry.updated_at_ms).unwrap_or(i64::MAX),
        ])?;
        Ok(())
    }

    /// Deletes a collection entry, returning `true` if a row was removed.
    pub fn delete_collection(&self, media_id: MediaId) -> Result<bool, StoreError> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("DELETE FROM collection_entries WHERE media_id = ?1")?;
        let changed = stmt.execute(params![i64::from(media_id.get())])?;
        Ok(changed > 0)
    }

    /// Loads the user's collection as an SoA `CollectionTable`, joining cached `media_cards`
    /// and `dataset_titles` / `dataset_mal_map` for titles and thumbnails.
    pub fn load_collection_table(&self) -> Result<CollectionTable, StoreError> {
        type RawJoinedRow = (
            i64,
            Option<i64>,
            i64,
            i64,
            Option<i64>,
            i64,
            Option<Vec<u8>>,
            Option<String>,
        );
        let rows: Vec<RawJoinedRow> = {
            let conn = self.conn.lock();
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
            let mut iter = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            })?;
            let mut out = Vec::new();
            for item in &mut iter {
                out.push(item?);
            }
            out
        };

        let mut table = CollectionTable::with_capacity(rows.len());
        for (media_raw, mal_raw, status_raw, progress_raw, score_raw, updated_raw, card_blob, ru) in
            rows
        {
            let media_id = MediaId::try_from(media_raw)?;
            let mal_id = mal_raw.map(MalId::try_from).transpose()?;
            let status = decode_watch_status(status_raw)?;
            let progress = u16::try_from(progress_raw).unwrap_or(u16::MAX);
            let score = score_raw.map(Score100::try_from).transpose()?;
            let updated_at_ms = u64::try_from(updated_raw).unwrap_or(0);

            let card = match card_blob.as_deref() {
                Some(b) => self.decode_card_or_evict(media_id, b, "load_collection_table")?,
                None => None,
            };
            let (episodes, title, thumb_url) = match card {
                Some(c) => (c.episodes, c.title, c.thumb_url),
                None => (None, SmolStr::new(format!("#{}", media_id.get())), None),
            };
            let russian_title = ru.filter(|s| !s.is_empty()).map(SmolStr::from);

            let entry = CollectionEntry {
                media_id,
                mal_id,
                status,
                progress,
                score,
                updated_at_ms,
            };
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
