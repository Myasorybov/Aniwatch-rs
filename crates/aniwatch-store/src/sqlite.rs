use std::path::Path;

use aniwatch_types::{
    AiringTable, AppSettings, CollectionEntry, CollectionTable, EpisodeNumber, MalId, MediaCard,
    MediaCardTable, MediaDetail, MediaId, Score100, WatchHistoryEntry, WatchPosition, WatchStatus,
};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::error::StoreError;

const CURRENT_SCHEMA_VERSION: u32 = 3;
const JITTER_SPREAD: f64 = 0.20;

/// Result of an SWR cache lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheLookup<T> {
    Fresh(T),
    Stale(T),
    Miss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum StoredProxyMode {
    #[default]
    None = 0,
    System = 1,
    Http = 2,
    Socks5 = 3,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StoredProxyConfig {
    pub mode: StoredProxyMode,
    pub url: SmolStr,
    pub username: Option<SmolStr>,
    pub password: Option<SmolStr>,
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
        if version < 2 {
            tx.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS dataset_titles (
                    mal_id INTEGER PRIMARY KEY NOT NULL,
                    ru_title TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS dataset_mal_map (
                    anilist_id INTEGER PRIMARY KEY NOT NULL,
                    mal_id INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS dataset_meta (
                    key TEXT PRIMARY KEY NOT NULL,
                    value TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS watch_positions (
                    media_id INTEGER NOT NULL,
                    episode INTEGER NOT NULL,
                    position_sec INTEGER NOT NULL,
                    duration_sec INTEGER NOT NULL,
                    updated_at_ms INTEGER NOT NULL,
                    PRIMARY KEY (media_id, episode)
                );
                ",
            )?;
        }
        if version < 3 {
            // Pre-SoA AoS postcard blobs in swr_cache are incompatible with SoA tables.
            tx.execute("DELETE FROM swr_cache", [])?;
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

        let value: T = match postcard::from_bytes(&blob) {
            Ok(v) => v,
            Err(err) => {
                tracing::warn!(
                    key,
                    error = %err,
                    "evicting incompatible or corrupt swr_cache entry"
                );
                let conn = self.conn.lock();
                let mut stmt = conn.prepare_cached("DELETE FROM swr_cache WHERE key = ?1")?;
                stmt.execute(params![key])?;
                return Ok(CacheLookup::Miss);
            }
        };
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
        let Some(b) = blob else {
            return Ok(None);
        };
        match postcard::from_bytes(&b) {
            Ok(card) => Ok(Some(card)),
            Err(err) => {
                tracing::warn!(
                    media_id = media_id.get(),
                    error = %err,
                    "evicting incompatible or corrupt media_cards entry"
                );
                let conn = self.conn.lock();
                let mut stmt =
                    conn.prepare_cached("DELETE FROM media_cards WHERE media_id = ?1")?;
                stmt.execute(params![i64::from(media_id.get())])?;
                Ok(None)
            }
        }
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
        let Some(b) = blob else {
            return Ok(None);
        };
        match postcard::from_bytes(&b) {
            Ok(detail) => Ok(Some(detail)),
            Err(err) => {
                tracing::warn!(
                    media_id = media_id.get(),
                    error = %err,
                    "evicting incompatible or corrupt media_details entry"
                );
                let conn = self.conn.lock();
                let mut stmt =
                    conn.prepare_cached("DELETE FROM media_details WHERE media_id = ?1")?;
                stmt.execute(params![i64::from(media_id.get())])?;
                Ok(None)
            }
        }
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
        match self.get_setting("app_settings") {
            Ok(Some(settings)) => Ok(settings),
            Ok(None) => Ok(AppSettings::default()),
            Err(StoreError::Serialization(err)) => {
                tracing::warn!(
                    error = %err,
                    "evicting incompatible or corrupt app_settings entry"
                );
                let conn = self.conn.lock();
                let mut stmt =
                    conn.prepare_cached("DELETE FROM settings_kv WHERE key = 'app_settings'")?;
                stmt.execute([])?;
                Ok(AppSettings::default())
            }
            Err(err) => Err(err),
        }
    }

    /// Persists `AppSettings`.
    pub fn set_app_settings(&self, settings: &AppSettings, now_ms: u64) -> Result<(), StoreError> {
        self.set_setting("app_settings", settings, now_ms)
    }

    /// Loads persisted `StoredProxyConfig` from `settings_kv`, falling back to `Default`.
    pub fn get_proxy_config(&self) -> Result<StoredProxyConfig, StoreError> {
        match self.get_setting("proxy_config") {
            Ok(Some(cfg)) => Ok(cfg),
            Ok(None) => Ok(StoredProxyConfig::default()),
            Err(StoreError::Serialization(err)) => {
                tracing::warn!(error = %err, "evicting corrupt proxy_config entry");
                let conn = self.conn.lock();
                let mut stmt =
                    conn.prepare_cached("DELETE FROM settings_kv WHERE key = 'proxy_config'")?;
                stmt.execute([])?;
                Ok(StoredProxyConfig::default())
            }
            Err(err) => Err(err),
        }
    }

    /// Persists `StoredProxyConfig` in `settings_kv`.
    pub fn set_proxy_config(
        &self,
        config: &StoredProxyConfig,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        self.set_setting("proxy_config", config, now_ms)
    }

    /// Loads preferred Shikimori mirror domain from `settings_kv`.
    pub fn get_shiki_mirror(&self) -> Result<Option<SmolStr>, StoreError> {
        match self.get_setting::<SmolStr>("shiki_mirror") {
            Ok(val) => Ok(val.filter(|s| !s.is_empty())),
            Err(StoreError::Serialization(err)) => {
                tracing::warn!(error = %err, "evicting corrupt shiki_mirror entry");
                let conn = self.conn.lock();
                let mut stmt =
                    conn.prepare_cached("DELETE FROM settings_kv WHERE key = 'shiki_mirror'")?;
                stmt.execute([])?;
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    /// Persists or clears preferred Shikimori mirror domain in `settings_kv`.
    pub fn set_shiki_mirror(&self, mirror: Option<&str>, now_ms: u64) -> Result<(), StoreError> {
        match mirror.map(str::trim).filter(|s| !s.is_empty()) {
            Some(domain) => self.set_setting("shiki_mirror", &SmolStr::new(domain), now_ms),
            None => {
                let conn = self.conn.lock();
                let mut stmt =
                    conn.prepare_cached("DELETE FROM settings_kv WHERE key = 'shiki_mirror'")?;
                stmt.execute([])?;
                Ok(())
            }
        }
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

    /// Batch-upserts all cards in a `MediaCardTable` inside a single SQLite transaction.
    pub fn upsert_media_card_table(
        &self,
        table: &MediaCardTable,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO media_cards (media_id, mal_id, payload_blob, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(media_id) DO UPDATE SET
                     mal_id = excluded.mal_id,
                     payload_blob = excluded.payload_blob,
                     updated_at_ms = excluded.updated_at_ms",
            )?;
            for i in 0..table.len() {
                if let Some(card) = table.to_card(i) {
                    let blob = postcard::to_allocvec(&card)?;
                    stmt.execute(params![
                        i64::from(card.id.get()),
                        card.mal_id.map(|m| i64::from(m.get())),
                        blob,
                        now_i64,
                    ])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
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

            let card: Option<MediaCard> = match card_blob.as_deref() {
                Some(b) => match postcard::from_bytes(b) {
                    Ok(c) => Some(c),
                    Err(err) => {
                        tracing::warn!(
                            media_id = media_id.get(),
                            error = %err,
                            "evicting corrupt media_cards entry during collection load"
                        );
                        let conn = self.conn.lock();
                        let mut stmt = conn.prepare_cached(
                            "DELETE FROM media_cards WHERE media_id = ?1",
                        )?;
                        stmt.execute(params![i64::from(media_id.get())])?;
                        None
                    }
                },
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

    /// Looks up a MAL ID for an AniList `MediaId` from the indexed `dataset_mal_map`.
    pub fn lookup_mal_id(&self, anilist_id: MediaId) -> Result<Option<MalId>, StoreError> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("SELECT mal_id FROM dataset_mal_map WHERE anilist_id = ?1")?;
        let raw: Option<i64> = stmt
            .query_row(params![i64::from(anilist_id.get())], |r| r.get(0))
            .optional()?;
        raw.map(MalId::try_from).transpose().map_err(Into::into)
    }

    /// Looks up a Russian title by `MalId` from `dataset_titles`.
    pub fn lookup_russian_title(&self, mal_id: MalId) -> Result<Option<SmolStr>, StoreError> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("SELECT ru_title FROM dataset_titles WHERE mal_id = ?1")?;
        let raw: Option<String> = stmt
            .query_row(params![i64::from(mal_id.get())], |r| r.get(0))
            .optional()?;
        Ok(raw.filter(|s| !s.is_empty()).map(SmolStr::from))
    }

    /// Looks up a Russian title directly by AniList `MediaId` via `dataset_mal_map` + `dataset_titles`.
    pub fn lookup_russian_title_by_anilist(
        &self,
        anilist_id: MediaId,
    ) -> Result<Option<SmolStr>, StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT dt.ru_title
             FROM dataset_mal_map dm
             JOIN dataset_titles dt ON dt.mal_id = dm.mal_id
             WHERE dm.anilist_id = ?1",
        )?;
        let raw: Option<String> = stmt
            .query_row(params![i64::from(anilist_id.get())], |r| r.get(0))
            .optional()?;
        Ok(raw.filter(|s| !s.is_empty()).map(SmolStr::from))
    }

    /// Atomically replaces the indexed `animori-data` dataset tables in a single transaction.
    pub fn bulk_replace_dataset(
        &self,
        titles: &[(u32, &str)],
        mal_map: &[(u32, u32)],
        built_at: &str,
        etag: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM dataset_titles", [])?;
        tx.execute("DELETE FROM dataset_mal_map", [])?;
        {
            let mut stmt_titles = tx.prepare_cached(
                "INSERT INTO dataset_titles (mal_id, ru_title) VALUES (?1, ?2)",
            )?;
            for &(mal_id, ru_title) in titles {
                if mal_id > 0 && !ru_title.is_empty() {
                    stmt_titles.execute(params![i64::from(mal_id), ru_title])?;
                }
            }

            let mut stmt_map = tx.prepare_cached(
                "INSERT INTO dataset_mal_map (anilist_id, mal_id) VALUES (?1, ?2)",
            )?;
            for &(mal_id, anilist_id) in mal_map {
                if mal_id > 0 && anilist_id > 0 {
                    stmt_map.execute(params![i64::from(anilist_id), i64::from(mal_id)])?;
                }
            }

            let mut stmt_meta = tx.prepare_cached(
                "INSERT INTO dataset_meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )?;
            stmt_meta.execute(params!["built_at", built_at])?;
            if let Some(tag) = etag {
                stmt_meta.execute(params!["etag", tag])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Reads a metadata value from `dataset_meta`.
    pub fn get_dataset_meta(&self, key: &str) -> Result<Option<String>, StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("SELECT value FROM dataset_meta WHERE key = ?1")?;
        stmt.query_row(params![key], |r| r.get(0))
            .optional()
            .map_err(Into::into)
    }

    /// Populates `russian_titles` (and missing `mal_ids`) on a `MediaCardTable` from SQLite.
    pub fn enrich_cards_with_russian_titles(
        &self,
        table: &mut MediaCardTable,
    ) -> Result<(), StoreError> {
        if table.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock();
        let mut stmt_map =
            conn.prepare_cached("SELECT mal_id FROM dataset_mal_map WHERE anilist_id = ?1")?;
        let mut stmt_title =
            conn.prepare_cached("SELECT ru_title FROM dataset_titles WHERE mal_id = ?1")?;

        for i in 0..table.len() {
            let mal_id = match table.mal_ids[i] {
                Some(m) => Some(m),
                None => {
                    let raw: Option<i64> = stmt_map
                        .query_row(params![i64::from(table.ids[i].get())], |r| r.get(0))
                        .optional()?;
                    let mapped = raw.and_then(|v| MalId::try_from(v).ok());
                    if mapped.is_some() {
                        table.mal_ids[i] = mapped;
                    }
                    mapped
                }
            };
            if table.russian_titles[i].is_none() {
                if let Some(m) = mal_id {
                    let ru: Option<String> = stmt_title
                        .query_row(params![i64::from(m.get())], |r| r.get(0))
                        .optional()?;
                    if let Some(s) = ru.filter(|s| !s.is_empty()) {
                        table.russian_titles[i] = Some(SmolStr::from(s));
                    }
                }
            }
        }
        Ok(())
    }

    /// Populates `russian_titles` on an `AiringTable` from `dataset_mal_map` + `dataset_titles`.
    pub fn enrich_airing_with_russian_titles(
        &self,
        table: &mut AiringTable,
    ) -> Result<(), StoreError> {
        if table.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT dt.ru_title
             FROM dataset_mal_map dm
             JOIN dataset_titles dt ON dt.mal_id = dm.mal_id
             WHERE dm.anilist_id = ?1",
        )?;
        for i in 0..table.len() {
            if table.russian_titles[i].is_none() {
                let ru: Option<String> = stmt
                    .query_row(params![i64::from(table.media_ids[i].get())], |r| r.get(0))
                    .optional()?;
                if let Some(s) = ru.filter(|s| !s.is_empty()) {
                    table.russian_titles[i] = Some(SmolStr::from(s));
                }
            }
        }
        Ok(())
    }

    /// Inserts or updates a playback watch position for `(media_id, episode)`.
    pub fn upsert_watch_position(&self, pos: &WatchPosition) -> Result<(), StoreError> {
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
            i64::try_from(pos.updated_at_ms).unwrap_or(i64::MAX),
        ])?;
        Ok(())
    }

    /// Lists all saved playback positions for `media_id` ordered by episode ascending.
    pub fn list_watch_positions(&self, media_id: MediaId) -> Result<Vec<WatchPosition>, StoreError> {
        let rows: Vec<(i64, i64, i64, i64)> = {
            let conn = self.conn.lock();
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
            let conn = self.conn.lock();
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
            let card: Option<MediaCard> = match card_blob.as_deref() {
                Some(b) => match postcard::from_bytes(b) {
                    Ok(c) => Some(c),
                    Err(err) => {
                        tracing::warn!(
                            media_id = media_id.get(),
                            error = %err,
                            "evicting corrupt media_cards entry during watch history load"
                        );
                        let conn = self.conn.lock();
                        let mut stmt = conn.prepare_cached(
                            "DELETE FROM media_cards WHERE media_id = ?1",
                        )?;
                        stmt.execute(params![i64::from(media_id.get())])?;
                        None
                    }
                },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_postcard_entries_self_heal_and_evict() {
        let store = SqliteStore::open_in_memory().unwrap();
        let bad_bytes: &[u8] = &[0xFF, 0xFF, 0xFF, 0x7F];
        let id = MediaId::try_from(42u32).unwrap();

        {
            let conn = store.conn.lock();
            conn.execute(
                "INSERT INTO swr_cache (key, payload_blob, fetched_at_ms, ttl_secs, etag)
                 VALUES ('bad:swr', ?1, 1000, 900, NULL)",
                params![bad_bytes],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO media_cards (media_id, mal_id, payload_blob, updated_at_ms)
                 VALUES (42, NULL, ?1, 1000)",
                params![bad_bytes],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO media_details (media_id, payload_blob, updated_at_ms)
                 VALUES (42, ?1, 1000)",
                params![bad_bytes],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO settings_kv (key, value_blob, updated_at_ms)
                 VALUES ('app_settings', ?1, 1000)",
                params![bad_bytes],
            )
            .unwrap();
        }

        // swr_get returns Miss and deletes the corrupt row.
        assert_eq!(
            store.swr_get::<Vec<u32>>("bad:swr", 1500).unwrap(),
            CacheLookup::Miss
        );
        {
            let conn = store.conn.lock();
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM swr_cache WHERE key = 'bad:swr'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 0);
        }

        // get_media_card, get_media_detail, get_app_settings self-heal cleanly.
        assert_eq!(store.get_media_card(id).unwrap(), None);
        assert_eq!(store.get_media_detail(id).unwrap(), None);
        assert_eq!(store.get_app_settings().unwrap(), AppSettings::default());
    }
}
