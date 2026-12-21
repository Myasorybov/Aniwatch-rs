use std::fmt;
use std::path::Path;
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::error::StoreError;
use crate::vault::TokenVault;

mod blobs;
mod collection;
mod dataset;
use dataset::NormalizedRuTitle;
pub use dataset::{DatasetStats, RussianTitleMatches};
mod downloads;
mod history;
mod media;
mod oauth;
mod schema;
mod settings;
pub use settings::{
    StoredMediaTranslation, StoredPlayerAdvancedPrefs, StoredPlayerExtraPrefs, StoredPlayerState,
    StoredWindowSize,
};
mod swr;
mod wifi_sync;
pub use wifi_sync::{StoredPairedDevice, SYNC_TOMBSTONE_COLLECTION, SYNC_TOMBSTONE_WATCH_POSITION};

#[cfg(test)]
mod tests;

const ID_BATCH_SIZE: usize = 64;

/// Only the placeholder count varies. IDs are always bound as parameters.
fn prepare_id_query<'a>(
    conn: &'a Connection,
    prefix: &'static str,
    count: usize,
) -> rusqlite::Result<rusqlite::CachedStatement<'a>> {
    debug_assert!((1..=ID_BATCH_SIZE).contains(&count));
    let mut sql = String::with_capacity(prefix.len() + count * 2 + 5);
    sql.push_str(prefix);
    sql.push_str(" IN (?");
    for _ in 1..count {
        sql.push_str(",?");
    }
    sql.push(')');
    conn.prepare_cached(&sql)
}

/// Result of an SWR cache lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheLookup<T> {
    Fresh(T),
    Stale(T),
    Miss,
}

impl<T> CacheLookup<T> {
    /// Returns the cached value and whether it needs a background refresh.
    pub fn into_hit(self) -> Option<(T, bool)> {
        match self {
            Self::Fresh(value) => Some((value, false)),
            Self::Stale(value) => Some((value, true)),
            Self::Miss => None,
        }
    }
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

#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StoredProxyConfig {
    pub mode: StoredProxyMode,
    pub url: SmolStr,
    pub username: Option<SmolStr>,
    pub password: Option<SmolStr>,
}

impl fmt::Debug for StoredProxyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredProxyConfig")
            .field("mode", &self.mode)
            .field("url", &self.url)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Thread-safe synchronous SQLite WAL store with a dedicated read-only connection on disk.
pub struct SqliteStore {
    pub(super) conn: Mutex<Connection>,
    read_conn: Option<Mutex<Connection>>,
    pub(super) vault: TokenVault,
    ru_search_index: RwLock<Option<Arc<[NormalizedRuTitle]>>>,
}

impl SqliteStore {
    /// Opens or creates a SQLite database at `path` in WAL mode and runs migrations.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let vault = TokenVault::open_for_db(path)?;
        let conn = Connection::open(path)?;
        let mut store = Self::init_connection(conn, vault)?;
        let ro = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Self::init_read_connection(&ro)?;
        store.read_conn = Some(Mutex::new(ro));
        Ok(store)
    }

    /// Opens an isolated in-memory database (for unit tests).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn, TokenVault::ephemeral())
    }

    pub(super) fn read_conn(&self) -> parking_lot::MutexGuard<'_, Connection> {
        self.read_conn.as_ref().unwrap_or(&self.conn).lock()
    }

    fn init_read_connection(conn: &Connection) -> Result<(), StoreError> {
        conn.execute_batch(
            "
            PRAGMA busy_timeout = 5000;
            PRAGMA temp_store = MEMORY;
            PRAGMA mmap_size = 67108864;
            PRAGMA cache_size = -16000;
            PRAGMA query_only = ON;
            ",
        )?;
        Ok(())
    }

    fn init_connection(conn: Connection, vault: TokenVault) -> Result<Self, StoreError> {
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA busy_timeout = 5000;
            PRAGMA temp_store = MEMORY;
            PRAGMA mmap_size = 67108864;
            PRAGMA cache_size = -16000;
            PRAGMA wal_autocheckpoint = 1000;
            PRAGMA foreign_keys = ON;
            ",
        )?;

        let store = Self {
            conn: Mutex::new(conn),
            read_conn: None,
            vault,
            ru_search_index: RwLock::new(None),
        };
        store.migrate()?;
        Ok(store)
    }
}
