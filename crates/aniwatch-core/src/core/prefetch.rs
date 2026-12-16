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

        let db = Arc::clone(&self.0.db);
        let id = target.media_id;
        let mut detail = tokio::task::spawn_blocking(move || db.get_media_detail(id))
            .await
            .ok()
            .and_then(Result::ok)
            .flatten();

        if detail.is_none() && !cancel.is_cancelled() {
            detail = self.fetch_and_store_detail_inner(id, false, cancel).await.ok();
        }

        if !cancel.is_cancelled() {
            let cover_url = target
                .cover_url
                .as_ref()
                .or_else(|| detail.as_ref().and_then(|d| d.card.cover_url.as_ref()));
            if let Some(cover_url) = cover_url {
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

        if let Some(ref detail) = detail {
            self.warm_banner_blob(detail, LoadPriority::Background, cancel)
                .await;
        }

        if !cancel.is_cancelled() {
            let _ = self
                .load_video_sources_inner(id, target.mal_id, &target.title, false, cancel)
                .await;
        }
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
