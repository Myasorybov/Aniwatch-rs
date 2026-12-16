use std::fmt;
use std::path::Path;

use parking_lot::Mutex;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::error::StoreError;
use crate::vault::TokenVault;

mod blobs;
mod collection;
mod dataset;
pub use dataset::DatasetStats;
mod downloads;
mod history;
mod media;
mod oauth;
mod schema;
mod settings;
pub use settings::{StoredMediaTranslation, StoredPlayerState};
mod swr;

#[cfg(test)]
mod tests;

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

/// Thread-safe synchronous SQLite WAL store.
pub struct SqliteStore {
    pub(super) conn: Mutex<Connection>,
    pub(super) vault: TokenVault,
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
        Self::init_connection(conn, vault)
    }

    /// Opens an isolated in-memory database (for unit tests).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn, TokenVault::ephemeral())
    }

    fn init_connection(conn: Connection, vault: TokenVault) -> Result<Self, StoreError> {
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA busy_timeout = 5000;
            PRAGMA temp_store = MEMORY;
            PRAGMA mmap_size = 67108864;
            PRAGMA foreign_keys = ON;
            ",
        )?;

        let store = Self {
            conn: Mutex::new(conn),
            vault,
        };
        store.migrate()?;
        Ok(store)
    }
}
