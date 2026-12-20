use std::sync::Arc;

use aniwatch_types::{ImageVariant, LoadPriority, MediaId, SafeImageUrl, ViewportRange};
use bytes::Bytes;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::{ImageTarget, PrefetchTarget};

use super::CoreHandle;

impl CoreHandle {
    pub(super) async fn prefetch_media(&self, target: PrefetchTarget) {
        let health = self.net_health();
        if !health.online || health.anilist_rate_limited {
            return;
        }

        self.0.cancel_idle_prefetch();
        let cancel = CancellationToken::new();
        {
            let mut guard = self.0.hover_cancel.lock();
            if let Some(prev) = guard.replace(cancel.clone()) {
                prev.cancel();
            }
        }

        let Ok(_permit) = tokio::select! (
            biased;
            () = cancel.cancelled() => return,
            p = self.0.speculative_sem.acquire() => p,
        ) else {
            return;
        };

        self.warm_target(&target, &cancel).await;
    }

    pub(super) async fn idle_prefetch(&self, targets: &[PrefetchTarget]) {
        let health = self.net_health();
        if !health.online || health.anilist_rate_limited || targets.is_empty() {
            return;
        }

        let cancel = CancellationToken::new();
        {
            let mut guard = self.0.idle_cancel.lock();
            if let Some(prev) = guard.replace(cancel.clone()) {
                prev.cancel();
            }
        }

        let Ok(_permit) = tokio::select! (
            biased;
            () = cancel.cancelled() => return,
            p = self.0.speculative_sem.acquire() => p,
        ) else {
            return;
        };

        for target in targets.iter().take(3) {
            if cancel.is_cancelled() {
                break;
            }
            self.warm_target(target, &cancel).await;
        }
    }

    async fn warm_target(&self, target: &PrefetchTarget, cancel: &CancellationToken) {
        if cancel.is_cancelled() {
            return;
        }

        let id = target.media_id;
        let detail_fut = async {
            let db = Arc::clone(&self.0.db);
            let cached = tokio::task::spawn_blocking(move || db.get_media_detail(id))
                .await
                .ok()
                .and_then(Result::ok)
                .flatten();
            if cached.is_some() || cancel.is_cancelled() {
                cached
            } else {
                self.fetch_and_store_detail_inner(id, false, cancel)
                    .await
                    .ok()
            }
        };
        let cover_fut = async {
            if let Some(ref cover_url) = target.cover_url {
                let images = self.0.images();
                let _ = images
                    .request_image(
                        id,
                        ImageVariant::Cover,
                        cover_url,
                        LoadPriority::Background,
                        cancel,
                    )
                    .await;
            }
        };
        let video_fut = self.load_video_sources_inner(
            id,
            target.mal_id,
            &target.title,
            false,
            cancel,
        );

        let (detail, (), _) = tokio::join!(detail_fut, cover_fut, video_fut);

        if let Some(ref detail) = detail {
            if !cancel.is_cancelled() {
                let fallback_cover = async {
                    if target.cover_url.is_none() {
                        if let Some(ref cover_url) = detail.card.cover_url {
                            let images = self.0.images();
                            let _ = images
                                .request_image(
                                    id,
                                    ImageVariant::Cover,
                                    cover_url,
                                    LoadPriority::Background,
                                    cancel,
                                )
                                .await;
                        }
                    }
                };
                tokio::join!(
                    self.warm_banner_blob(detail, LoadPriority::Background, cancel),
                    fallback_cover,
                );
            }
        }
    }

    /// Synchronously reads cached image bytes from L2 disk `BlobStore`.
    pub fn read_cached_image_bytes_sync(
        &self,
        media_id: MediaId,
        variant: ImageVariant,
    ) -> Result<Option<Bytes>, CoreError> {
        self.0.images().read_cached_bytes_sync(media_id, variant)
    }

    /// Downloads an image from L3 network and persists it to L2 `BlobStore`.
    pub async fn fetch_and_store_image(
        &self,
        media_id: MediaId,
        variant: ImageVariant,
        url: SafeImageUrl,
        priority: LoadPriority,
        cancel: CancellationToken,
    ) -> Result<Bytes, CoreError> {
        self.0
            .images()
            .fetch_and_store_image(media_id, variant, &url, priority, &cancel)
            .await
    }

    /// Requests an image via L2 `BlobStore` -> L3 `Singleflight` + `PriorityScheduler`.
    pub async fn request_image(
        &self,
        media_id: MediaId,
        variant: ImageVariant,
        url: SafeImageUrl,
        priority: LoadPriority,
        cancel: CancellationToken,
    ) -> Result<Bytes, CoreError> {
        self.0
            .images()
            .request_image(media_id, variant, &url, priority, &cancel)
            .await
    }

    /// Updates active viewport, cancelling obsolete image fetches and scheduling visible/preload ones.
    pub fn update_viewport(
        &self,
        range: ViewportRange,
        visible: &[ImageTarget],
        preload: &[ImageTarget],
    ) {
        let rt_handle = self.0.runtime_handle();
        let _guard = rt_handle.as_ref().map(|rt| rt.enter());
        self.0
            .images()
            .update_viewport(range, visible, preload, &self.0.events_tx);
    }
}
