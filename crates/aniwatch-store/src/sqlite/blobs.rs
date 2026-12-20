use rusqlite::params;

use crate::error::StoreError;

use super::SqliteStore;

impl SqliteStore {
    pub(crate) fn record_blob_put(
        &self,
        blob_key: &str,
        size_bytes: u64,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO blob_index (blob_key, size_bytes, last_accessed_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(blob_key) DO UPDATE SET
                 size_bytes = excluded.size_bytes,
                 last_accessed_at_ms = excluded.last_accessed_at_ms",
        )?;
        stmt.execute(params![
            blob_key,
            i64::try_from(size_bytes).unwrap_or(i64::MAX),
            i64::try_from(now_ms).unwrap_or(i64::MAX)
        ])?;
        Ok(())
    }

    pub(crate) fn touch_blobs_batch(&self, touches: &[(String, u64)]) -> Result<(), StoreError> {
        if touches.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE blob_index SET last_accessed_at_ms = ?2 WHERE blob_key = ?1",
            )?;
            for (blob_key, now_ms) in touches {
                stmt.execute(params![
                    blob_key.as_str(),
                    i64::try_from(*now_ms).unwrap_or(i64::MAX)
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn blob_totals(&self) -> Result<(usize, u64), StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM blob_index",
        )?;
        let (count, total): (i64, i64) = stmt.query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok((
            usize::try_from(count).unwrap_or(0),
            u64::try_from(total).unwrap_or(0),
        ))
    }

    pub(crate) fn oldest_blobs(&self, limit: usize) -> Result<Vec<(String, u64)>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT blob_key, size_bytes FROM blob_index
             ORDER BY last_accessed_at_ms ASC
             LIMIT ?1",
        )?;
        let mut iter = stmt.query_map(params![i64::try_from(limit).unwrap_or(i64::MAX)], |r| {
            let key: String = r.get(0)?;
            let size: i64 = r.get(1)?;
            Ok((key, u64::try_from(size).unwrap_or(0)))
        })?;
        let mut out = Vec::new();
        for item in &mut iter {
            out.push(item?);
        }
        Ok(out)
    }

    pub(crate) fn delete_blob_indices(&self, blob_keys: &[String]) -> Result<(), StoreError> {
        if blob_keys.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached("DELETE FROM blob_index WHERE blob_key = ?1")?;
            for key in blob_keys {
                stmt.execute(params![key.as_str()])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn clear_caches(&self) -> Result<(), StoreError> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute_batch(
            "DELETE FROM blob_index;
             DELETE FROM swr_cache;
             DELETE FROM media_cards;
             DELETE FROM media_details;
             DELETE FROM rate_limit_state;",
        )?;
        tx.commit()?;
        Ok(())
    }
}
