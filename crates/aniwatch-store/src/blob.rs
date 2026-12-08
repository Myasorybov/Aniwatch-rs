use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aniwatch_types::{ImageVariant, MediaId};
use bytes::Bytes;
use sha2::{Digest, Sha256};

use crate::error::StoreError;
use crate::sqlite::SqliteStore;

/// Default disk budget for cached cover/banner images (256 MiB).
pub const DEFAULT_BLOB_BUDGET_BYTES: u64 = 256 * 1024 * 1024;

/// Maximum size of a single cached image asset (5 MiB).
pub const MAX_SINGLE_BLOB_BYTES: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlobStats {
    pub count: usize,
    pub total_bytes: u64,
    pub max_bytes: u64,
}

/// Bounded disk image cache storing raw compressed bytes (zero base64) with LRU eviction.
pub struct BlobStore {
    root_dir: PathBuf,
    max_bytes: u64,
    db: Arc<SqliteStore>,
}

impl BlobStore {
    /// Creates a new `BlobStore` under `root_dir` backed by `db` for LRU accounting.
    pub fn new(root_dir: impl AsRef<Path>, max_bytes: u64, db: Arc<SqliteStore>) -> Result<Self, StoreError> {
        let root_dir = root_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&root_dir)?;
        Ok(Self {
            root_dir,
            max_bytes,
            db,
        })
    }

    /// Computes a deterministic, filesystem-safe hex key for `(MediaId, ImageVariant)`.
    pub fn blob_key(media_id: MediaId, variant: ImageVariant) -> String {
        let mut hasher = Sha256::new();
        hasher.update(media_id.get().to_le_bytes());
        hasher.update([variant as u8]);
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }

    fn path_for_key(&self, blob_key: &str) -> PathBuf {
        self.root_dir.join(format!("{blob_key}.bin"))
    }

    /// Atomically writes compressed image bytes to disk and evicts LRU entries if over budget.
    pub fn put(
        &self,
        media_id: MediaId,
        variant: ImageVariant,
        bytes: &[u8],
        now_ms: u64,
    ) -> Result<PathBuf, StoreError> {
        if bytes.is_empty() {
            return Err(StoreError::InvalidKey("empty image payload"));
        }
        if bytes.len() > MAX_SINGLE_BLOB_BYTES {
            return Err(StoreError::AssetTooLarge {
                size: bytes.len(),
                max: MAX_SINGLE_BLOB_BYTES,
            });
        }

        let key = Self::blob_key(media_id, variant);
        let final_path = self.path_for_key(&key);
        let tmp_path = self
            .root_dir
            .join(format!("{key}.{}.tmp", std::process::id()));

        {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        std::fs::rename(&tmp_path, &final_path)?;

        let size_u64 = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        self.db.record_blob_put(&key, size_u64, now_ms)?;
        self.evict_to_budget(Some(&key))?;

        Ok(final_path)
    }

    /// Returns the local path if cached on disk and updates its LRU timestamp.
    pub fn get_path(
        &self,
        media_id: MediaId,
        variant: ImageVariant,
        now_ms: u64,
    ) -> Result<Option<PathBuf>, StoreError> {
        let key = Self::blob_key(media_id, variant);
        let path = self.path_for_key(&key);
        if path.is_file() {
            self.db.touch_blob(&key, now_ms)?;
            Ok(Some(path))
        } else {
            self.db.delete_blob_index(&key)?;
            Ok(None)
        }
    }

    /// Reads raw compressed image bytes from disk and updates its LRU timestamp.
    pub fn get_bytes(
        &self,
        media_id: MediaId,
        variant: ImageVariant,
        now_ms: u64,
    ) -> Result<Option<Bytes>, StoreError> {
        let Some(path) = self.get_path(media_id, variant, now_ms)? else {
            return Ok(None);
        };
        let raw = std::fs::read(path)?;
        Ok(Some(Bytes::from(raw)))
    }

    /// Returns current blob count, total bytes, and configured budget.
    pub fn stats(&self) -> Result<BlobStats, StoreError> {
        let (count, total_bytes) = self.db.blob_totals()?;
        Ok(BlobStats {
            count,
            total_bytes,
            max_bytes: self.max_bytes,
        })
    }

    fn evict_to_budget(&self, keep_key: Option<&str>) -> Result<(), StoreError> {
        let (_, mut total) = self.db.blob_totals()?;
        if total <= self.max_bytes {
            return Ok(());
        }

        let candidates = self.db.oldest_blobs(64)?;
        for (key, size) in candidates {
            if total <= self.max_bytes {
                break;
            }
            if keep_key == Some(key.as_str()) {
                continue;
            }
            let path = self.path_for_key(&key);
            if path.exists() {
                let _ = std::fs::remove_file(&path);
            }
            self.db.delete_blob_index(&key)?;
            total = total.saturating_sub(size);
        }
        Ok(())
    }
}
