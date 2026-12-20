use rusqlite::{params, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::error::StoreError;

use super::{CacheLookup, SqliteStore};

const JITTER_SPREAD: f64 = 0.20;

impl SqliteStore {
    /// Deterministic per-key ±20% TTL jitter factor in `[0.80, 1.20]` so cached entries do not expire in a thundering herd.
    pub fn ttl_spread_factor(key: &str) -> f64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for b in key.as_bytes() {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        let steps = (JITTER_SPREAD * 200.0) as u64 + 1; // 41 steps: -0.20..=+0.20
        let shift = (hash % steps) as f64 / 100.0 - JITTER_SPREAD;
        1.0 + shift
    }

    /// Non-generic raw SWR lookup to avoid monomorphization bloat.
    pub fn swr_get_raw(&self, key: &str) -> Result<Option<(Vec<u8>, i64, i64)>, StoreError> {
        if key.is_empty() {
            return Err(StoreError::InvalidKey("empty SWR key"));
        }
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT payload_blob, fetched_at_ms, ttl_secs FROM swr_cache WHERE key = ?1",
        )?;
        stmt.query_row(params![key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .map_err(Into::into)
    }

    fn delete_swr_key(&self, key: &str) -> Result<(), StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("DELETE FROM swr_cache WHERE key = ?1")?;
        stmt.execute(params![key])?;
        Ok(())
    }

    /// Removes all `swr_cache` rows whose key starts with `prefix`.
    pub fn delete_swr_prefix(&self, prefix: &str) -> Result<usize, StoreError> {
        if prefix.is_empty() {
            return Err(StoreError::InvalidKey("empty SWR prefix"));
        }
        let pattern = format!("{prefix}%");
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("DELETE FROM swr_cache WHERE key LIKE ?1")?;
        Ok(stmt.execute(params![pattern])?)
    }

    /// Looks up an SWR-cached value, returning `Fresh`, `Stale`, or `Miss`.
    pub fn swr_get<T: DeserializeOwned>(
        &self,
        key: &str,
        now_ms: u64,
    ) -> Result<CacheLookup<T>, StoreError> {
        let Some((blob, fetched_at_raw, ttl_raw)) = self.swr_get_raw(key)? else {
            return Ok(CacheLookup::Miss);
        };

        let value: T = match postcard::from_bytes(&blob) {
            Ok(v) => v,
            Err(err) => {
                tracing::warn!(
                    key,
                    error = %err,
                    "evicting incompatible or corrupt swr_cache entry"
                );
                self.delete_swr_key(key)?;
                return Ok(CacheLookup::Miss);
            }
        };
        let fetched_at_ms = u64::try_from(fetched_at_raw).unwrap_or(0);
        let ttl_secs = u64::try_from(ttl_raw).unwrap_or(0);

        if ttl_raw == i64::MAX || now_ms < fetched_at_ms {
            return Ok(CacheLookup::Fresh(value));
        }

        let spread = Self::ttl_spread_factor(key);
        let effective_ttl_ms = ((ttl_secs as f64) * 1000.0 * spread) as u64;
        let age_ms = now_ms.saturating_sub(fetched_at_ms);

        if age_ms < effective_ttl_ms {
            Ok(CacheLookup::Fresh(value))
        } else {
            Ok(CacheLookup::Stale(value))
        }
    }

    /// Non-generic raw SWR write to avoid monomorphization bloat.
    pub fn swr_set_raw(
        &self,
        key: &str,
        blob: &[u8],
        fetched_at_ms: u64,
        ttl_secs: u64,
        etag: Option<&str>,
    ) -> Result<(), StoreError> {
        if key.is_empty() {
            return Err(StoreError::InvalidKey("empty SWR key"));
        }
        let fetched_i64 = i64::try_from(fetched_at_ms).unwrap_or(i64::MAX);
        let ttl_i64 = i64::try_from(ttl_secs).unwrap_or(i64::MAX);

        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO swr_cache (key, payload_blob, fetched_at_ms, ttl_secs, etag)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(key) DO UPDATE SET
                 payload_blob = excluded.payload_blob,
                 fetched_at_ms = excluded.fetched_at_ms,
                 ttl_secs = excluded.ttl_secs,
                 etag = excluded.etag",
        )?;
        stmt.execute(params![key, blob, fetched_i64, ttl_i64, etag])?;
        Ok(())
    }

    /// Stores or updates an SWR-cached entry.
    pub fn swr_set<T: Serialize>(
        &self,
        key: &str,
        value: &T,
        fetched_at_ms: u64,
        ttl_secs: u64,
        etag: Option<&str>,
    ) -> Result<(), StoreError> {
        if key.is_empty() {
            return Err(StoreError::InvalidKey("empty SWR key"));
        }
        let blob = postcard::to_allocvec(value)?;
        self.swr_set_raw(key, &blob, fetched_at_ms, ttl_secs, etag)
    }

    /// Prunes up to `max_rows` expired `swr_cache` rows (excluding permanent `ttl_secs = i64::MAX` rows).
    pub fn prune_expired_swr(&self, now_ms: u64, max_rows: usize) -> Result<usize, StoreError> {
        if max_rows == 0 {
            return Ok(0);
        }
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);
        let limit_i64 = i64::try_from(max_rows).unwrap_or(i64::MAX);
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "DELETE FROM swr_cache
             WHERE key IN (
                 SELECT key FROM swr_cache
                 WHERE ttl_secs < ?1 AND (?2 - fetched_at_ms) > (ttl_secs * 1200)
                 ORDER BY fetched_at_ms ASC
                 LIMIT ?3
             )",
        )?;
        let removed = stmt.execute(params![i64::MAX, now_i64, limit_i64])?;
        Ok(removed)
    }

    /// Reads the stored ETag for an SWR key if present.
    pub fn swr_etag(&self, key: &str) -> Result<Option<String>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached("SELECT etag FROM swr_cache WHERE key = ?1")?;
        let etag: Option<Option<String>> = stmt
            .query_row(params![key], |r| r.get(0))
            .optional()?;
        Ok(etag.flatten())
    }
}
