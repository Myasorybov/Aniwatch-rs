//! Local-first SQLite WAL storage, SWR cache, and bounded disk BlobStore.

pub mod blob;
pub mod error;
pub mod sqlite;
pub mod vault;

pub use blob::{BlobStats, BlobStore, DEFAULT_BLOB_BUDGET_BYTES, MAX_SINGLE_BLOB_BYTES};
pub use error::StoreError;
pub use sqlite::{
    CacheLookup, DatasetStats, RussianTitleMatches, SqliteStore, StoredMediaTranslation,
    StoredPairedDevice, StoredPlayerAdvancedPrefs, StoredPlayerExtraPrefs, StoredPlayerState,
    StoredProxyConfig, StoredProxyMode, StoredWindowSize,
};
pub use vault::TokenVault;
