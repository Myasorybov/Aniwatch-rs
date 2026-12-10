//! Local-first SQLite WAL storage, SWR cache, and bounded disk BlobStore.

pub mod blob;
pub mod error;
pub mod sqlite;

pub use blob::{BlobStats, BlobStore, DEFAULT_BLOB_BUDGET_BYTES, MAX_SINGLE_BLOB_BYTES};
pub use error::StoreError;
pub use sqlite::{CacheLookup, SqliteStore, StoredProxyConfig, StoredProxyMode};
