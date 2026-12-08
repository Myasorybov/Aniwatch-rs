use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aniwatch_net::{select_smallest_variant, NetClient};
use aniwatch_store::BlobStore;
use aniwatch_types::{
    ImageId, ImageKey, ImageVariant, LoadPriority, MediaId, SafeImageUrl, ViewportRange,
};
use bytes::Bytes;
use parking_lot::Mutex;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::{CoreEvent, ImageTarget};

/// L2 disk (`BlobStore`) -> L3 network (`Singleflight` + `PriorityScheduler`) image pipeline.
pub struct ImagePipeline {
    blobs: Arc<BlobStore>,
    net: Arc<NetClient>,
    active: Mutex<HashMap<(MediaId, ImageVariant), CancellationToken>>,
}

impl ImagePipeline {
    #[must_use]
    pub fn new(blobs: Arc<BlobStore>, net: Arc<NetClient>) -> Self {
        Self {
            blobs,
            net,
            active: Mutex::new(HashMap::new()),
        }
    }

    #[must_use]
    pub fn active_count(&self) -> usize {
        self.active.lock().len()
    }

    pub fn cancel_all(&self) {
        let mut active = self.active.lock();
        for (_, token) in active.drain() {
            token.cancel();
        }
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
        let disk_hit =
            tokio::task::spawn_blocking(move || blobs.get_bytes(media_id, variant, now_ms))
                .await??;

        if let Some(bytes) = disk_hit {
            return Ok(bytes);
        }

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

    /// Cancels obsolete in-flight image tokens scrolled out of view and schedules
    /// `Visible` > `Preload` fetches (smallest variant `Thumb` first).
    pub fn update_viewport(
        self: &Arc<Self>,
        _range: ViewportRange,
        visible: &[ImageTarget],
        preload: &[ImageTarget],
        event_tx: &broadcast::Sender<CoreEvent>,
    ) {
        let mut desired: Vec<(MediaId, ImageVariant, SafeImageUrl, LoadPriority)> =
            Vec::with_capacity(visible.len() + preload.len());
        let mut desired_keys: HashSet<(MediaId, ImageVariant)> =
            HashSet::with_capacity(visible.len() + preload.len());

        for target in visible {
            if let Some((variant, url)) = select_smallest_variant(
                target.thumb_url.as_ref(),
                target.cover_url.as_ref(),
                target.banner_url.as_ref(),
            ) {
                let key = (target.media_id, variant);
                if desired_keys.insert(key) {
                    desired.push((target.media_id, variant, url.clone(), LoadPriority::Visible));
                }
            }
        }

        for target in preload {
            if let Some((variant, url)) = select_smallest_variant(
                target.thumb_url.as_ref(),
                target.cover_url.as_ref(),
                target.banner_url.as_ref(),
            ) {
                let key = (target.media_id, variant);
                if desired_keys.insert(key) {
                    desired.push((target.media_id, variant, url.clone(), LoadPriority::Preload));
                }
            }
        }

        let to_spawn = {
            let mut active = self.active.lock();
            active.retain(|key, token| {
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
                    let token = CancellationToken::new();
                    entry.insert(token.clone());
                    spawn_list.push((media_id, variant, url, priority, token));
                }
            }
            spawn_list
        };

        for (media_id, variant, url, priority, token) in to_spawn {
            let pipeline = Arc::clone(self);
            let tx = event_tx.clone();
            tokio::spawn(async move {
                let res = pipeline
                    .request_image(media_id, variant, &url, priority, &token)
                    .await;
                pipeline.active.lock().remove(&(media_id, variant));

                if res.is_ok() {
                    let blobs = Arc::clone(&pipeline.blobs);
                    if let Ok(Ok(Some(path))) = tokio::task::spawn_blocking(move || {
                        blobs.get_path(media_id, variant, now_unix_ms())
                    })
                    .await
                    {
                        let _ = tx.send(CoreEvent::ImageReady {
                            key: ImageKey {
                                id: ImageId::new(media_id.as_nonzero()),
                                variant,
                            },
                            path: path.to_string_lossy().into_owned().into_boxed_str(),
                        });
                    }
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
        self.active.lock().insert((media_id, variant), token);
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
