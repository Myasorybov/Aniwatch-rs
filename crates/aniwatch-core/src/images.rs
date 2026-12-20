use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use aniwatch_net::{select_smallest_variant, NetClient};
use aniwatch_store::BlobStore;
use aniwatch_types::{
    ImageId, ImageKey, ImageVariant, LoadPriority, MediaId, SafeImageUrl, ViewportRange,
};
use bytes::Bytes;
use parking_lot::Mutex;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::core::now_unix_ms;
use crate::error::CoreError;
use crate::events::{CoreEvent, ImageTarget};

/// Derives a collision-free synthetic `MediaId` (with top bit set) for arbitrary image URLs
/// (banners, portraits, screenshots) so L1/L2 blob caching never collides with anime cover/thumb IDs.
#[must_use]
pub fn synthetic_image_media_id(url: &str) -> MediaId {
    let mut hash: u32 = 0x811C_9DC5;
    for b in url.as_bytes() {
        hash ^= u32::from(*b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let raw = hash | 0x8000_0000;
    MediaId::try_from(raw).unwrap_or_else(|_| MediaId::try_from(0x8000_0001u32).expect("non-zero"))
}

/// L2 disk (`BlobStore`) -> L3 network (`Singleflight` + `PriorityScheduler`) image pipeline.
pub struct ImagePipeline {
    blobs: Arc<BlobStore>,
    net: Arc<NetClient>,
    next_gen: AtomicU64,
    active: Mutex<HashMap<(MediaId, ImageVariant), (u64, CancellationToken)>>,
}

impl ImagePipeline {
    #[must_use]
    pub fn new(blobs: Arc<BlobStore>, net: Arc<NetClient>) -> Self {
        Self {
            blobs,
            net,
            next_gen: AtomicU64::new(1),
            active: Mutex::new(HashMap::new()),
        }
    }

    #[must_use]
    pub fn active_count(&self) -> usize {
        self.active.lock().len()
    }

    pub fn cancel_all(&self) {
        let mut active = self.active.lock();
        for (_, (_, token)) in active.drain() {
            token.cancel();
        }
    }

    /// Synchronously reads cached image bytes from L2 disk `BlobStore` (falling back
    /// from `Thumb` to `Cover` so Calendar/Lists reuse cached covers).
    pub fn read_cached_bytes_sync(
        &self,
        media_id: MediaId,
        variant: ImageVariant,
    ) -> Result<Option<Bytes>, CoreError> {
        let now_ms = now_unix_ms();
        if let Some(bytes) = self.blobs.get_bytes(media_id, variant, now_ms)? {
            return Ok(Some(bytes));
        }
        if variant == ImageVariant::Thumb {
            return Ok(self.blobs.get_bytes(media_id, ImageVariant::Cover, now_ms)?);
        }
        Ok(None)
    }

    /// Downloads an image from L3 network (`Singleflight` + `PriorityScheduler`) and persists
    /// the downloaded bytes to `BlobStore`.
    pub async fn fetch_and_store_image(
        &self,
        media_id: MediaId,
        variant: ImageVariant,
        url: &SafeImageUrl,
        priority: LoadPriority,
        cancel: &CancellationToken,
    ) -> Result<Bytes, CoreError> {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let bytes = self
            .net
            .fetch_image_bytes(url, priority, cancel)
            .await?;

        let blobs = Arc::clone(&self.blobs);
        let to_store = bytes.clone();
        let put_res = tokio::task::spawn_blocking(move || {
            blobs.put(media_id, variant, &to_store, now_unix_ms())
        })
        .await?;

        if let Err(err) = put_res {
            tracing::warn!(media_id = media_id.get(), ?variant, %err, "failed to persist image blob");
        }

        Ok(bytes)
    }

    /// Resolves an image from L2 disk `BlobStore`, or falls back to L3 network fetch
    /// (`Singleflight` + `PriorityScheduler`) and persists the downloaded bytes to `BlobStore`.
    pub async fn request_image(
        &self,
        media_id: MediaId,
        variant: ImageVariant,
        url: &SafeImageUrl,
        priority: LoadPriority,
        cancel: &CancellationToken,
    ) -> Result<Bytes, CoreError> {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let blobs = Arc::clone(&self.blobs);
        let now_ms = now_unix_ms();
        let disk_hit = tokio::task::spawn_blocking(move || {
            if let Some(bytes) = blobs.get_bytes(media_id, variant, now_ms)? {
                return Ok::<_, aniwatch_store::StoreError>(Some(bytes));
            }
            // Reuse an already-cached Cover poster for Thumb requests so Calendar/Lists skip network.
            if variant == ImageVariant::Thumb {
                return blobs.get_bytes(media_id, ImageVariant::Cover, now_ms);
            }
            Ok(None)
        })
        .await??;

        if let Some(bytes) = disk_hit {
            return Ok(bytes);
        }

        self.fetch_and_store_image(media_id, variant, url, priority, cancel)
            .await
    }

    /// Ensures an image is cached on disk and returns its `PathBuf` without reading
    /// the cached file back into RAM on hit or re-hashing on miss.
    pub async fn ensure_image_path(
        &self,
        media_id: MediaId,
        variant: ImageVariant,
        url: &SafeImageUrl,
        priority: LoadPriority,
        cancel: &CancellationToken,
    ) -> Result<PathBuf, CoreError> {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let blobs = Arc::clone(&self.blobs);
        let now_ms = now_unix_ms();
        if let Some(path) = tokio::task::spawn_blocking(move || {
            if let Some(path) = blobs.get_path(media_id, variant, now_ms)? {
                return Ok::<_, aniwatch_store::StoreError>(Some(path));
            }
            if variant == ImageVariant::Thumb {
                return blobs.get_path(media_id, ImageVariant::Cover, now_ms);
            }
            Ok(None)
        })
        .await??
        {
            return Ok(path);
        }

        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let bytes = self
            .net
            .fetch_image_bytes(url, priority, cancel)
            .await?;

        let blobs = Arc::clone(&self.blobs);
        let path = tokio::task::spawn_blocking(move || {
            blobs.put(media_id, variant, &bytes, now_unix_ms())
        })
        .await??;

        Ok(path)
    }

    /// Cancels obsolete in-flight image tokens scrolled out of view and schedules
    /// `Visible` > `Preload` fetches (smallest variant `Thumb` first).
    pub fn update_viewport(
        self: &Arc<Self>,
        _range: ViewportRange,
        visible: &[ImageTarget],
        preload: &[ImageTarget],
        event_tx: &broadcast::Sender<CoreEvent>,
    ) {
        let capacity = visible.len() + preload.len();
        let mut desired = Vec::with_capacity(capacity);
        let mut desired_keys = HashSet::with_capacity(capacity);

        // Visit visible rows first so duplicates in the preload range cannot
        // lower their priority. Borrow URLs until a new task is actually needed.
        for (targets, priority) in [
            (visible, LoadPriority::Visible),
            (preload, LoadPriority::Preload),
        ] {
            for target in targets {
                if let Some((variant, url)) = select_smallest_variant(
                    target.thumb_url.as_ref(),
                    target.cover_url.as_ref(),
                    target.banner_url.as_ref(),
                ) {
                    if desired_keys.insert((target.media_id, variant)) {
                        desired.push((target.media_id, variant, url, priority));
                    }
                }
            }
        }

        let to_spawn = {
            let mut active = self.active.lock();
            active.retain(|key, (_, token)| {
                if desired_keys.contains(key) {
                    true
                } else {
                    token.cancel();
                    false
                }
            });

            let mut spawn_list = Vec::new();
            for (media_id, variant, url, priority) in desired {
                let key = (media_id, variant);
                if let std::collections::hash_map::Entry::Vacant(entry) = active.entry(key) {
                    let gen = self.next_gen.fetch_add(1, Ordering::Relaxed);
                    let token = CancellationToken::new();
                    entry.insert((gen, token.clone()));
                    spawn_list.push((media_id, variant, url.clone(), priority, gen, token));
                }
            }
            spawn_list
        };

        for (media_id, variant, url, priority, gen, token) in to_spawn {
            let pipeline = Arc::clone(self);
            let tx = event_tx.clone();
            tokio::spawn(async move {
                let res = pipeline
                    .ensure_image_path(media_id, variant, &url, priority, &token)
                    .await;
                {
                    let mut active = pipeline.active.lock();
                    if !active
                        .get(&(media_id, variant))
                        .is_some_and(|(g, _)| *g == gen)
                    {
                        return;
                    }
                    active.remove(&(media_id, variant));
                }

                if let Ok(path) = res {
                    let _ = tx.send(CoreEvent::ImageReady {
                        key: ImageKey {
                            id: ImageId::new(media_id.as_nonzero()),
                            variant,
                        },
                        path: path.to_string_lossy().into_owned().into_boxed_str(),
                    });
                }
            });
        }
    }

    /// Registers a cancellation token for `(media_id, variant)` (used in tests and direct scheduling).
    #[cfg(test)]
    pub(crate) fn track_token_for_test(
        &self,
        media_id: MediaId,
        variant: ImageVariant,
        token: CancellationToken,
    ) {
        let gen = self.next_gen.fetch_add(1, Ordering::Relaxed);
        self.active.lock().insert((media_id, variant), (gen, token));
    }
}
