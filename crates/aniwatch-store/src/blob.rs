use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use aniwatch_types::{ImageVariant, MediaId};
use bytes::Bytes;
use parking_lot::Mutex;
use sha2::{Digest, Sha256};

use crate::error::StoreError;
use crate::sqlite::SqliteStore;

static NEXT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

const TOUCH_FLUSH_INTERVAL_MS: u64 = 5_000;
const TOUCH_FLUSH_BATCH_SIZE: usize = 64;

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
    max_bytes: AtomicU64,
    db: Arc<SqliteStore>,
    pending_touches: Mutex<HashMap<String, u64>>,
    last_touch_flush_ms: AtomicU64,
}

impl Drop for BlobStore {
    fn drop(&mut self) {
        let _ = self.flush_touches();
    }
}

impl BlobStore {
    /// Creates a new `BlobStore` under `root_dir` backed by `db` for LRU accounting.
    pub fn new(root_dir: impl AsRef<Path>, max_bytes: u64, db: Arc<SqliteStore>) -> Result<Self, StoreError> {
        let root_dir = root_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&root_dir)?;
        Ok(Self {
            root_dir,
            max_bytes: AtomicU64::new(max_bytes),
            db,
            pending_touches: Mutex::new(HashMap::new()),
            last_touch_flush_ms: AtomicU64::new(0),
        })
    }

    /// Persists buffered LRU touch timestamps to SQLite in a single transaction.
    pub fn flush_touches(&self) -> Result<(), StoreError> {
        let batch: Vec<(String, u64)> = {
            let mut pending = self.pending_touches.lock();
            if pending.is_empty() {
                return Ok(());
            }
            pending.drain().collect()
        };
        let max_ts = batch.iter().map(|(_, ts)| *ts).max().unwrap_or(0);
        self.db.touch_blobs_batch(&batch)?;
        if max_ts > 0 {
            self.last_touch_flush_ms.fetch_max(max_ts, Ordering::Relaxed);
        }
        Ok(())
    }

    #[must_use]
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes.load(Ordering::Relaxed)
    }

    pub fn set_max_bytes(&self, max_bytes: u64) {
        self.max_bytes.store(max_bytes, Ordering::Relaxed);
    }

    /// Computes a deterministic, filesystem-safe hex key for `(MediaId, ImageVariant)`.
    pub fn blob_key(media_id: MediaId, variant: ImageVariant) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut hasher = Sha256::new();
        hasher.update(media_id.get().to_le_bytes());
        hasher.update([variant as u8]);
        let digest = hasher.finalize();
        let mut buf = [0u8; 64];
        for (i, &byte) in digest.iter().enumerate() {
            buf[i * 2] = HEX[(byte >> 4) as usize];
            buf[i * 2 + 1] = HEX[(byte & 0x0f) as usize];
        }
        // SAFETY: `HEX` contains only ASCII hex digits.
        unsafe { String::from_utf8_unchecked(buf.to_vec()) }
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

        if !self.root_dir.exists() {
            std::fs::create_dir_all(&self.root_dir)?;
        }

        let key = Self::blob_key(media_id, variant);
        let final_path = self.path_for_key(&key);
        let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = self
            .root_dir
            .join(format!("{key}.{}.{seq}.tmp", std::process::id()));

        {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(bytes)?;
        }
        std::fs::rename(&tmp_path, &final_path)?;

        let size_u64 = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        self.pending_touches.lock().remove(&key);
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
            let should_flush = {
                let mut pending = self.pending_touches.lock();
                pending.insert(key, now_ms);
                let last_flush = self.last_touch_flush_ms.load(Ordering::Relaxed);
                pending.len() >= TOUCH_FLUSH_BATCH_SIZE
                    || (last_flush > 0
                        && now_ms.saturating_sub(last_flush) >= TOUCH_FLUSH_INTERVAL_MS)
            };
            if should_flush {
                self.flush_touches()?;
            } else {
                let _ = self
                    .last_touch_flush_ms
                    .compare_exchange(0, now_ms, Ordering::Relaxed, Ordering::Relaxed);
            }
            Ok(Some(path))
        } else {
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
            max_bytes: self.max_bytes(),
        })
    }

    fn evict_to_budget(&self, keep_key: Option<&str>) -> Result<(), StoreError> {
        let _ = self.flush_touches();
        let max_bytes = self.max_bytes();
        let (_, mut total) = self.db.blob_totals()?;
        if total <= max_bytes {
            return Ok(());
        }

        let mut evicted_keys: Vec<String> = Vec::new();
        while total > max_bytes {
            let candidates = self.db.oldest_blobs(64)?;
            if candidates.is_empty() {
                break;
            }
            let batch_start_len = evicted_keys.len();
            for (key, size) in candidates {
                if total <= max_bytes {
                    break;
                }
                if keep_key == Some(key.as_str()) {
                    continue;
                }
                let path = self.path_for_key(&key);
                if path.exists() {
                    let _ = std::fs::remove_file(&path);
                }
                total = total.saturating_sub(size);
                evicted_keys.push(key);
            }
            if evicted_keys.len() == batch_start_len {
                break;
            }
            self.db.delete_blob_indices(&evicted_keys[batch_start_len..])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    #[test]
    fn concurrent_puts_same_key_do_not_collide() {
        let dir = std::env::temp_dir().join(format!("aniwatch-blob-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = Arc::new(SqliteStore::open_in_memory().expect("in-memory sqlite"));
        let store = Arc::new(BlobStore::new(&dir, 8 * 1024 * 1024, db).expect("blob store"));
        let id = MediaId::new(NonZeroU32::new(16498).unwrap());

        let handles: Vec<_> = (0..8)
            .map(|i| {
                let s = Arc::clone(&store);
                std::thread::spawn(move || {
                    let payload = vec![b'A' + i; 128];
                    s.put(id, ImageVariant::Cover, &payload, 1000 + u64::from(i))
                        .expect("concurrent put should succeed");
                })
            })
            .collect();
        for h in handles {
            h.join().expect("thread join");
        }

        let got = store
            .get_bytes(id, ImageVariant::Cover, 2000)
            .expect("get_bytes")
            .expect("cached bytes");
        assert_eq!(got.len(), 128);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_path_batches_touches_and_preserves_lru_eviction() {
        let dir = std::env::temp_dir().join(format!("aniwatch-blob-touch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = Arc::new(SqliteStore::open_in_memory().expect("in-memory sqlite"));
        let store = BlobStore::new(&dir, 250, Arc::clone(&db)).expect("blob store");

        let id1 = MediaId::new(NonZeroU32::new(1).unwrap());
        let id2 = MediaId::new(NonZeroU32::new(2).unwrap());
        let id3 = MediaId::new(NonZeroU32::new(3).unwrap());
        let payload = [42u8; 100];

        store.put(id1, ImageVariant::Cover, &payload, 1000).unwrap();
        store.put(id2, ImageVariant::Cover, &payload, 2000).unwrap();

        // Touch id1 within the flush interval: should be buffered in memory, not written yet.
        assert!(store.get_path(id1, ImageVariant::Cover, 3000).unwrap().is_some());
        assert_eq!(store.pending_touches.lock().len(), 1);

        // Explicit flush persists touch timestamp.
        store.flush_touches().unwrap();
        assert!(store.pending_touches.lock().is_empty());

        // Inserting id3 triggers eviction (300 > 250). id2 (ts=2000) must be evicted, not id1 (ts=3000).
        store.put(id3, ImageVariant::Cover, &payload, 4000).unwrap();
        assert!(store.get_path(id1, ImageVariant::Cover, 4100).unwrap().is_some());
        assert!(store.get_path(id2, ImageVariant::Cover, 4100).unwrap().is_none());
        assert!(store.get_path(id3, ImageVariant::Cover, 4100).unwrap().is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
