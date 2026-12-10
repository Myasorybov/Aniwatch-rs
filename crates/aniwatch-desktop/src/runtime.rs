use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aniwatch_core::{CoreCommand, CoreConfig, CoreError, CoreEvent, CoreHandle, ImageTarget};
use aniwatch_types::{ImageKey, ImageVariant, LoadPriority, MediaId, SafeImageUrl, ViewportRange};
use gpui::{App, Entity, RenderImage};
use tokio::runtime::Runtime;
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;

use crate::image_cache::{DecodedImageKey, L1ImageCache, decode_and_resize_to_render_image};
use crate::player::{MpvController, MpvLaunchRequest, PlayerState};
use crate::upscaler::{NcnnUpscaler, UpscalerStatus};

/// Parameters for fetching and off-thread decoding an image.
pub struct ImageDecodeRequest {
    pub media_id: MediaId,
    pub variant: ImageVariant,
    pub url: SafeImageUrl,
    pub priority: LoadPriority,
    pub target_width: u16,
    pub target_height: u16,
    pub upscale: bool,
    pub cancel: CancellationToken,
}

/// Bridges `aniwatch-core` (Tokio) with GPUI's foreground UI thread without blocking.
#[derive(Clone)]
pub struct CoreBridge {
    runtime: Arc<Runtime>,
    core: CoreHandle,
    image_cache: Entity<L1ImageCache>,
    player: Arc<Mutex<MpvController>>,
    upscaler: Arc<NcnnUpscaler>,
}

impl CoreBridge {
    pub fn start(image_cache: Entity<L1ImageCache>) -> Result<Self, CoreError> {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .thread_name("aniwatch-core")
                .build()?,
        );

        let data_dir = default_data_dir();
        let db_path = data_dir.join("aniwatch.db");
        let blob_dir = data_dir.join("blobs");
        let config = CoreConfig::new(db_path, blob_dir);
        let core = CoreHandle::new(&config)?;

        Ok(Self {
            runtime,
            core,
            image_cache,
            player: Arc::new(Mutex::new(MpvController::new())),
            upscaler: Arc::new(NcnnUpscaler::new()),
        })
    }

    #[must_use]
    pub fn upscaler_status(&self) -> UpscalerStatus {
        self.upscaler.status()
    }

    #[must_use]
    pub fn core(&self) -> &CoreHandle {
        &self.core
    }

    #[must_use]
    pub fn image_cache(&self) -> &Entity<L1ImageCache> {
        &self.image_cache
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.core.subscribe()
    }

    #[must_use]
    pub fn subscribe_player(&self) -> watch::Receiver<PlayerState> {
        self.player
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .subscribe()
    }

    pub fn play_in_mpv(&self, req: MpvLaunchRequest) {
        if let Ok(mut guard) = self.player.lock() {
            guard.launch(&self.runtime, req, self.core.clone());
        }
    }

    pub fn stop_player(&self) {
        if let Ok(mut guard) = self.player.lock() {
            guard.stop();
        }
    }

    /// Dispatches a command onto the background Tokio runtime without blocking the UI thread.
    pub fn dispatch(&self, cmd: CoreCommand) {
        let _guard = self.runtime.enter();
        self.core.dispatch(cmd);
    }

    pub fn update_viewport(
        &self,
        range: ViewportRange,
        visible: &[ImageTarget],
        preload: &[ImageTarget],
    ) {
        let _guard = self.runtime.enter();
        self.core.update_viewport(range, visible, preload);
    }

    /// Fetches image bytes via `aniwatch-core` (on Tokio) and decodes/resizes to BGRA
    /// `RenderImage` off-thread, returning `None` if cancelled or failed.
    pub async fn fetch_and_decode_image(
        &self,
        req: ImageDecodeRequest,
    ) -> Option<(DecodedImageKey, Arc<RenderImage>)> {
        let key = DecodedImageKey {
            key: ImageKey {
                id: aniwatch_types::ImageId::new(req.media_id.as_nonzero()),
                variant: req.variant,
            },
            target_width: req.target_width,
            target_height: req.target_height,
            upscaled: req.upscale,
        };

        let core = self.core.clone();
        let upscaler = Arc::clone(&self.upscaler);
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.runtime.spawn(async move {
            let res = core
                .request_image(req.media_id, req.variant, req.url, req.priority, req.cancel)
                .await;
            let decoded = match res {
                Ok(bytes) => tokio::task::spawn_blocking(move || {
                    let up = req.upscale.then_some(upscaler.as_ref());
                    decode_and_resize_to_render_image(
                        &bytes,
                        u32::from(req.target_width),
                        u32::from(req.target_height),
                        up,
                    )
                })
                .await
                .ok()
                .and_then(Result::ok),
                Err(_) => None,
            };
            let _ = tx.send(decoded);
        });

        let render_img = rx.await.ok().flatten()?;
        Some((key, render_img))
    }

    pub fn clear_l1_cache(&self, cx: &mut App) {
        self.image_cache.update(cx, |cache, cx| {
            cache.clear(None, cx);
        });
    }
}

fn default_data_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("aniwatch");
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".local/share/aniwatch");
        }
    }
    std::env::temp_dir().join("aniwatch")
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use aniwatch_types::{MediaId, SafeImageUrl};

    use super::*;

    #[test]
    fn update_viewport_entered_from_std_thread_does_not_panic() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("build tokio runtime");
        let tmp = std::env::temp_dir().join(format!("aniwatch-rt-test-{}", std::process::id()));
        let core = CoreHandle::new(&CoreConfig::in_memory(tmp.clone())).expect("core handle");

        let range = ViewportRange::new(0, 0, 4, 0, 8).expect("valid range");
        let target = ImageTarget {
            media_id: MediaId::new(NonZeroU32::new(1).unwrap()),
            thumb_url: Some(
                SafeImageUrl::try_from("https://s4.anilist.co/file/anilistcdn/media/anime/small/1.jpg".to_owned())
                    .unwrap(),
            ),
            cover_url: None,
            banner_url: None,
        };

        // Calling from a plain std thread (like GPUI's UI thread) with runtime.enter() must not panic.
        std::thread::spawn(move || {
            let _guard = runtime.enter();
            core.update_viewport(range, &[target], &[]);
        })
        .join()
        .expect("std thread panicked");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
