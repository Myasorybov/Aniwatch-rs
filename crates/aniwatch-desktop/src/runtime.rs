use std::path::PathBuf;
use std::sync::Arc;

use aniwatch_core::{CoreCommand, CoreConfig, CoreError, CoreEvent, CoreHandle, ImageTarget};
use aniwatch_types::{ImageKey, ImageVariant, LoadPriority, MediaId, SafeImageUrl, ViewportRange};
use gpui::{App, Entity, RenderImage};
use tokio::runtime::Runtime;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::image_cache::{DecodedImageKey, L1ImageCache, decode_and_resize_to_render_image};

/// Parameters for fetching and off-thread decoding an image.
pub struct ImageDecodeRequest {
    pub media_id: MediaId,
    pub variant: ImageVariant,
    pub url: SafeImageUrl,
    pub priority: LoadPriority,
    pub target_width: u16,
    pub target_height: u16,
    pub cancel: CancellationToken,
}

/// Bridges `aniwatch-core` (Tokio) with GPUI's foreground UI thread without blocking.
#[derive(Clone)]
pub struct CoreBridge {
    runtime: Arc<Runtime>,
    core: CoreHandle,
    image_cache: Entity<L1ImageCache>,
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
        })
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

    /// Dispatches a command onto the background Tokio runtime without blocking the UI thread.
    pub fn dispatch(&self, cmd: CoreCommand) {
        let core = self.core.clone();
        self.runtime.spawn(async move {
            if let Err(err) = core.execute(cmd).await {
                tracing::warn!(error = %err, "core command failed");
            }
        });
    }

    pub fn update_viewport(
        &self,
        range: ViewportRange,
        visible: &[ImageTarget],
        preload: &[ImageTarget],
    ) {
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
        };

        let core = self.core.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.runtime.spawn(async move {
            let res = core
                .request_image(req.media_id, req.variant, req.url, req.priority, req.cancel)
                .await;
            let decoded = match res {
                Ok(bytes) => tokio::task::spawn_blocking(move || {
                    decode_and_resize_to_render_image(
                        &bytes,
                        u32::from(req.target_width),
                        u32::from(req.target_height),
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
