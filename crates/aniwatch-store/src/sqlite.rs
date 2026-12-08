use std::path::Path;

use aniwatch_types::{
    AppSettings, CollectionEntry, MalId, MediaCard, MediaDetail, MediaId, Score100, WatchStatus,
};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::error::StoreError;

const CURRENT_SCHEMA_VERSION: u32 = 1;
const JITTER_SPREAD: f64 = 0.20;

/// Result of an SWR cache lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheLookup<T> {
    Fresh(T),
    Stale(T),
    Miss,
}

/// Thread-safe synchronous SQLite WAL store.
pub struct SqliteStore {
    conn: Mutex<Connection>,
}

impl SqliteStore {
    /// Opens or creates a SQLite database at `path` in WAL mode and runs migrations.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        Self::init_connection(conn)
    }

    /// Opens an isolated in-memory database (for unit tests).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn)
    }

    fn init_connection(conn: Connection) -> Result<Self, StoreError> {
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA temp_store = MEMORY;
            PRAGMA mmap_size = 67108864;
            PRAGMA foreign_keys = ON;
            ",
        )?;

        let store = Self {
            conn: Mutex::new(conn),
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<(), StoreError> {
        let mut conn = self.conn.lock();
        let version: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version >= CURRENT_SCHEMA_VERSION {
            return Ok(());
        }

        let tx = conn.transaction()?;
        if version < 1 {
            tx.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS swr_cache (
                    key TEXT PRIMARY KEY NOT NULL,
                    payload_blob BLOB NOT NULL,
                    fetched_at_ms INTEGER NOT NULL,
                    ttl_secs INTEGER NOT NULL,
                    etag TEXT
                );

                CREATE TABLE IF NOT EXISTS media_cards (
                    media_id INTEGER PRIMARY KEY NOT NULL,
                    mal_id INTEGER,
                    payload_blob BLOB NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_media_cards_mal ON media_cards(mal_id);

                CREATE TABLE IF NOT EXISTS media_details (
                    media_id INTEGER PRIMARY KEY NOT NULL,
                    payload_blob BLOB NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS collection_entries (
                    media_id INTEGER PRIMARY KEY NOT NULL,
                    mal_id INTEGER,
                    status INTEGER NOT NULL,
                    progress INTEGER NOT NULL,
                    score INTEGER,
                    updated_at_ms INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_collection_status ON collection_entries(status);

                CREATE TABLE IF NOT EXISTS settings_kv (
                    key TEXT PRIMARY KEY NOT NULL,
                    value_blob BLOB NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS blob_index (
                    blob_key TEXT PRIMARY KEY NOT NULL,
                    size_bytes INTEGER NOT NULL,
                    last_accessed_at_ms INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_blob_lru ON blob_index(last_accessed_at_ms ASC);

                CREATE TABLE IF NOT EXISTS rate_limit_state (
                    source TEXT PRIMARY KEY NOT NULL,
                    pause_until_ms INTEGER NOT NULL,
                    fail_streak INTEGER NOT NULL
                );
                ",
            )?;
        }
        tx.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
        tx.commit()?;
        Ok(())
    }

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

    /// Looks up an SWR-cached value, returning `Fresh`, `Stale`, or `Miss`.
    pub fn swr_get<T: DeserializeOwned>(
        &self,
        key: &str,
        now_ms: u64,
    ) -> Result<CacheLookup<T>, StoreError> {
        if key.is_empty() {
            return Err(StoreError::InvalidKey("empty SWR key"));
        }

        let row: Option<(Vec<u8>, i64, i64)> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT payload_blob, fetched_at_ms, ttl_secs FROM swr_cache WHERE key = ?1",
            )?;
            stmt.query_row(params![key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()?
        };

        let Some((blob, fetched_at_raw, ttl_raw)) = row else {
            return Ok(CacheLookup::Miss);
        };

        let value: T = postcard::from_bytes(&blob)?;
        let fetched_at_ms = u64::try_from(fetched_at_raw).unwrap_or(0);
        let ttl_secs = u64::try_from(ttl_raw).unwrap_or(0);

        if ttl_secs == u64::MAX || now_ms < fetched_at_ms {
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

    /// Reads the stored ETag for an SWR key if present.
    pub fn swr_etag(&self, key: &str) -> Result<Option<String>, StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("SELECT etag FROM swr_cache WHERE key = ?1")?;
        let etag: Option<Option<String>> = stmt
            .query_row(params![key], |r| r.get(0))
            .optional()?;
        Ok(etag.flatten())
    }

    /// Inserts or updates a cached `MediaCard`.
    pub fn upsert_media_card(&self, card: &MediaCard, now_ms: u64) -> Result<(), StoreError> {
        let blob = postcard::to_allocvec(card)?;
        let media_id = i64::from(card.id.get());
        let mal_id = card.mal_id.map(|m| i64::from(m.get()));
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);

        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO media_cards (media_id, mal_id, payload_blob, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(media_id) DO UPDATE SET
                 mal_id = excluded.mal_id,
                 payload_blob = excluded.payload_blob,
                 updated_at_ms = excluded.updated_at_ms",
        )?;
        stmt.execute(params![media_id, mal_id, blob, now_i64])?;
        Ok(())
    }

    /// Fetches a cached `MediaCard` by `MediaId`.
    pub fn get_media_card(&self, media_id: MediaId) -> Result<Option<MediaCard>, StoreError> {
        let blob: Option<Vec<u8>> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT payload_blob FROM media_cards WHERE media_id = ?1",
            )?;
            stmt.query_row(params![i64::from(media_id.get())], |r| r.get(0))
                .optional()?
        };
        blob.map(|b| Ok(postcard::from_bytes(&b)?)).transpose()
    }

    /// Inserts or updates a cached `MediaDetail`.
    pub fn upsert_media_detail(&self, detail: &MediaDetail, now_ms: u64) -> Result<(), StoreError> {
        let blob = postcard::to_allocvec(detail)?;
        let media_id = i64::from(detail.card.id.get());
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);

        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO media_details (media_id, payload_blob, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(media_id) DO UPDATE SET
                 payload_blob = excluded.payload_blob,
                 updated_at_ms = excluded.updated_at_ms",
        )?;
        stmt.execute(params![media_id, blob, now_i64])?;
        Ok(())
    }

    /// Fetches a cached `MediaDetail` by `MediaId`.
    pub fn get_media_detail(&self, media_id: MediaId) -> Result<Option<MediaDetail>, StoreError> {
        let blob: Option<Vec<u8>> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT payload_blob FROM media_details WHERE media_id = ?1",
            )?;
            stmt.query_row(params![i64::from(media_id.get())], |r| r.get(0))
                .optional()?
        };
        blob.map(|b| Ok(postcard::from_bytes(&b)?)).transpose()
    }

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

    /// Reads a typed setting from `settings_kv`.
    pub fn get_setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, StoreError> {
        let blob: Option<Vec<u8>> = {
            let conn = self.conn.lock();
            let mut stmt =
                conn.prepare_cached("SELECT value_blob FROM settings_kv WHERE key = ?1")?;
            stmt.query_row(params![key], |r| r.get(0)).optional()?
        };
        blob.map(|b| Ok(postcard::from_bytes(&b)?)).transpose()
    }

    /// Writes a typed setting to `settings_kv`.
    pub fn set_setting<T: Serialize>(
        &self,
        key: &str,
        value: &T,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        if key.is_empty() {
            return Err(StoreError::InvalidKey("empty setting key"));
        }
        let blob = postcard::to_allocvec(value)?;
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);

        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO settings_kv (key, value_blob, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
                 value_blob = excluded.value_blob,
                 updated_at_ms = excluded.updated_at_ms",
        )?;
        stmt.execute(params![key, blob, now_i64])?;
        Ok(())
    }

    /// Loads `AppSettings` or returns `AppSettings::default()`.
    pub fn get_app_settings(&self) -> Result<AppSettings, StoreError> {
        Ok(self.get_setting("app_settings")?.unwrap_or_default())
    }

    /// Persists `AppSettings`.
    pub fn set_app_settings(&self, settings: &AppSettings, now_ms: u64) -> Result<(), StoreError> {
        self.set_setting("app_settings", settings, now_ms)
    }

    /// Reads persisted rate-limit backoff `(pause_until_ms, fail_streak)` for a source.
    pub fn get_rate_limit(&self, source: &str) -> Result<Option<(u64, u32)>, StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT pause_until_ms, fail_streak FROM rate_limit_state WHERE source = ?1",
        )?;
        let row: Option<(i64, i64)> = stmt
            .query_row(params![source], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        Ok(row.map(|(until, streak)| {
            (
                u64::try_from(until).unwrap_or(0),
                u32::try_from(streak).unwrap_or(0),
            )
        }))
    }

    /// Persists rate-limit backoff state for a source.
    pub fn set_rate_limit(
        &self,
        source: &str,
        pause_until_ms: u64,
        fail_streak: u32,
    ) -> Result<(), StoreError> {
        if source.is_empty() {
            return Err(StoreError::InvalidKey("empty rate_limit source"));
        }
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO rate_limit_state (source, pause_until_ms, fail_streak)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(source) DO UPDATE SET
                 pause_until_ms = excluded.pause_until_ms,
                 fail_streak = excluded.fail_streak",
        )?;
        stmt.execute(params![
            source,
            i64::try_from(pause_until_ms).unwrap_or(i64::MAX),
            i64::from(fail_streak)
        ])?;
        Ok(())
    }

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

    pub(crate) fn touch_blob(&self, blob_key: &str, now_ms: u64) -> Result<(), StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "UPDATE blob_index SET last_accessed_at_ms = ?2 WHERE blob_key = ?1",
        )?;
        stmt.execute(params![
            blob_key,
            i64::try_from(now_ms).unwrap_or(i64::MAX)
        ])?;
        Ok(())
    }

    pub(crate) fn blob_totals(&self) -> Result<(usize, u64), StoreError> {
        let conn = self.conn.lock();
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
        let conn = self.conn.lock();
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

    pub(crate) fn delete_blob_index(&self, blob_key: &str) -> Result<(), StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("DELETE FROM blob_index WHERE blob_key = ?1")?;
        stmt.execute(params![blob_key])?;
        Ok(())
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
