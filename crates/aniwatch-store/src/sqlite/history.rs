use aniwatch_types::{EpisodeNumber, MediaId, WatchHistoryEntry, WatchPosition};
use rusqlite::params;
use smol_str::SmolStr;

use crate::error::StoreError;

use super::SqliteStore;

impl SqliteStore {
    /// Inserts or updates a playback watch position for `(media_id, episode)`.
    pub fn upsert_watch_position(&self, pos: &WatchPosition) -> Result<(), StoreError> {
        let ts = i64::try_from(pos.updated_at_ms).unwrap_or(i64::MAX);
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO watch_positions (media_id, episode, position_sec, duration_sec, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(media_id, episode) DO UPDATE SET
                 position_sec = excluded.position_sec,
                 duration_sec = excluded.duration_sec,
                 updated_at_ms = excluded.updated_at_ms",
        )?;
        stmt.execute(params![
            i64::from(pos.media_id.get()),
            i64::from(pos.episode.get()),
            i64::from(pos.position_sec),
            i64::from(pos.duration_sec),
            ts,
        ])?;
        let mut del_tomb = conn.prepare_cached(
            "DELETE FROM sync_tombstones
             WHERE entity_kind = ?1 AND entity_key = ?2 AND deleted_at_ms <= ?3",
        )?;
        del_tomb.execute(params![
            super::SYNC_TOMBSTONE_WATCH_POSITION,
            format!("{}:{}", pos.media_id.get(), pos.episode.get()),
            ts,
        ])?;
        Ok(())
    }

    /// Deletes a single watch history entry for `(media_id, episode)`.
    pub fn delete_watch_position(
        &self,
        media_id: MediaId,
        episode: EpisodeNumber,
    ) -> Result<bool, StoreError> {
        let now_ts = i64::try_from(aniwatch_types::now_unix_ms()).unwrap_or(i64::MAX);
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "DELETE FROM watch_positions WHERE media_id = ?1 AND episode = ?2",
        )?;
        let changed = stmt.execute(params![i64::from(media_id.get()), i64::from(episode.get())])?;
        if changed > 0 {
            let mut tomb = conn.prepare_cached(
                "INSERT INTO sync_tombstones (entity_kind, entity_key, deleted_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(entity_kind, entity_key) DO UPDATE SET
                     deleted_at_ms = MAX(sync_tombstones.deleted_at_ms, excluded.deleted_at_ms)",
            )?;
            tomb.execute(params![
                super::SYNC_TOMBSTONE_WATCH_POSITION,
                format!("{}:{}", media_id.get(), episode.get()),
                now_ts,
            ])?;
        }
        Ok(changed > 0)
    }

    /// Removes all saved playback history entries.
    pub fn clear_watch_history(&self) -> Result<usize, StoreError> {
        let now_ts = i64::try_from(aniwatch_types::now_unix_ms()).unwrap_or(i64::MAX);
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let changed = {
            let mut tomb = tx.prepare_cached(
                "INSERT INTO sync_tombstones (entity_kind, entity_key, deleted_at_ms)
                 SELECT ?1, media_id || ':' || episode, ?2 FROM watch_positions
                 ON CONFLICT(entity_kind, entity_key) DO UPDATE SET
                     deleted_at_ms = MAX(sync_tombstones.deleted_at_ms, excluded.deleted_at_ms)",
            )?;
            tomb.execute(params![super::SYNC_TOMBSTONE_WATCH_POSITION, now_ts])?;
            tx.execute("DELETE FROM watch_positions", [])?
        };
        tx.commit()?;
        Ok(changed)
    }

    /// Lists all saved playback positions across all titles (for backup/sync export).
    pub fn list_all_watch_positions(&self) -> Result<Vec<WatchPosition>, StoreError> {
        let rows: Vec<(i64, i64, i64, i64, i64)> = {
            let conn = self.read_conn();
            let mut stmt = conn.prepare_cached(
                "SELECT media_id, episode, position_sec, duration_sec, updated_at_ms
                 FROM watch_positions
                 ORDER BY updated_at_ms DESC
                 LIMIT 2000",
            )?;
            let mut iter = stmt.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            let mut out = Vec::new();
            for item in &mut iter {
                out.push(item?);
            }
            out
        };
        let mut out = Vec::with_capacity(rows.len());
        for (mid_raw, ep_raw, pos_raw, dur_raw, updated_raw) in rows {
            let Ok(media_id) = MediaId::try_from(mid_raw) else {
                continue;
            };
            let Ok(episode) = EpisodeNumber::try_from(ep_raw) else {
                continue;
            };
            out.push(WatchPosition {
                media_id,
                episode,
                position_sec: u32::try_from(pos_raw).unwrap_or(0),
                duration_sec: u32::try_from(dur_raw).unwrap_or(0),
                updated_at_ms: u64::try_from(updated_raw).unwrap_or(0),
            });
        }
        Ok(out)
    }

    /// Batch-upserts watch positions inside a single SQLite transaction.
    pub fn upsert_watch_positions_batch(&self, items: &[WatchPosition]) -> Result<usize, StoreError> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut count = 0usize;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO watch_positions (media_id, episode, position_sec, duration_sec, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(media_id, episode) DO UPDATE SET
                     position_sec = CASE WHEN excluded.updated_at_ms >= watch_positions.updated_at_ms
                         THEN excluded.position_sec ELSE watch_positions.position_sec END,
                     duration_sec = CASE WHEN excluded.updated_at_ms >= watch_positions.updated_at_ms
                         THEN excluded.duration_sec ELSE watch_positions.duration_sec END,
                     updated_at_ms = MAX(watch_positions.updated_at_ms, excluded.updated_at_ms)",
            )?;
            for pos in items {
                stmt.execute(params![
                    i64::from(pos.media_id.get()),
                    i64::from(pos.episode.get()),
                    i64::from(pos.position_sec),
                    i64::from(pos.duration_sec),
                    i64::try_from(pos.updated_at_ms).unwrap_or(i64::MAX),
                ])?;
                count += 1;
            }
        }
        tx.commit()?;
        Ok(count)
    }

    /// Lists all saved playback positions for `media_id` ordered by episode ascending.
    pub fn list_watch_positions(&self, media_id: MediaId) -> Result<Vec<WatchPosition>, StoreError> {
        let rows: Vec<(i64, i64, i64, i64)> = {
            let conn = self.read_conn();
            let mut stmt = conn.prepare_cached(
                "SELECT episode, position_sec, duration_sec, updated_at_ms
                 FROM watch_positions
                 WHERE media_id = ?1
                 ORDER BY episode ASC",
            )?;
            let mut iter = stmt.query_map(params![i64::from(media_id.get())], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
            let mut out = Vec::new();
            for item in &mut iter {
                out.push(item?);
            }
            out
        };

        let mut out = Vec::with_capacity(rows.len());
        for (ep_raw, pos_raw, dur_raw, updated_raw) in rows {
            out.push(WatchPosition {
                media_id,
                episode: EpisodeNumber::try_from(ep_raw)?,
                position_sec: u32::try_from(pos_raw).unwrap_or(0),
                duration_sec: u32::try_from(dur_raw).unwrap_or(0),
                updated_at_ms: u64::try_from(updated_raw).unwrap_or(0),
            });
        }
        Ok(out)
    }

    /// Lists recent watch history entries joined with `media_cards` and `dataset_titles`,
    /// ordered by `updated_at_ms` descending.
    pub fn list_recent_watch_history(
        &self,
        limit: usize,
    ) -> Result<Vec<WatchHistoryEntry>, StoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        type RawHistoryRow = (i64, i64, i64, i64, i64, Option<Vec<u8>>, Option<String>);
        let rows: Vec<RawHistoryRow> = {
            let conn = self.read_conn();
            let mut stmt = conn.prepare_cached(
                "SELECT w.media_id, w.episode, w.position_sec, w.duration_sec, w.updated_at_ms,
                        m.payload_blob, dt.ru_title
                 FROM watch_positions w
                 LEFT JOIN media_cards m ON m.media_id = w.media_id
                 LEFT JOIN dataset_mal_map dm ON dm.anilist_id = w.media_id
                 LEFT JOIN dataset_titles dt ON dt.mal_id = COALESCE(m.mal_id, dm.mal_id)
                 ORDER BY w.updated_at_ms DESC
                 LIMIT ?1",
            )?;
            let mut iter = stmt.query_map(
                params![i64::try_from(limit).unwrap_or(i64::MAX)],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )?;
            let mut out = Vec::new();
            for item in &mut iter {
                out.push(item?);
            }
            out
        };

        let mut out = Vec::with_capacity(rows.len());
        for (media_raw, ep_raw, pos_raw, dur_raw, updated_raw, card_blob, ru) in rows {
            let media_id = MediaId::try_from(media_raw)?;
            let episode = EpisodeNumber::try_from(ep_raw)?;
            let card = match card_blob.as_deref() {
                Some(b) => self.decode_card_or_evict(media_id, b, "list_recent_watch_history")?,
                None => None,
            };

            let (title, thumb_url) = match card {
                Some(c) => (c.title, c.thumb_url),
                None => (SmolStr::new(format!("#{}", media_id.get())), None),
            };
            let russian_title = ru.filter(|s| !s.is_empty()).map(SmolStr::from);

            out.push(WatchHistoryEntry {
                media_id,
                episode,
                position_sec: u32::try_from(pos_raw).unwrap_or(0),
                duration_sec: u32::try_from(dur_raw).unwrap_or(0),
                updated_at_ms: u64::try_from(updated_raw).unwrap_or(0),
                title,
                russian_title,
                thumb_url,
            });
        }
        Ok(out)
    }
}
