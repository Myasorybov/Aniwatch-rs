use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use aniwatch_core::{CoreCommand, CoreConfig, CoreError, CoreEvent, CoreHandle, ImageTarget};
use aniwatch_types::{
    ImageKey, ImageVariant, LoadPriority, MediaId, PlayerUpscaleMode, SafeImageUrl, ViewportRange,
};
use parking_lot::Mutex as PlMutex;
use rust_glass::Waker;
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

use crate::image_cache::{DecodedImageKey, DecodedRgbaImage, decode_and_resize_to_rgba};
use crate::player::{MpvController, MpvLaunchRequest, PlayerState, VideoFrame};
use crate::upscaler::{NcnnUpscaler, UpscalerStatus};

const IMAGE_RETRY_COOLDOWN: Duration = Duration::from_secs(10);

const fn priority_rank(priority: LoadPriority) -> u8 {
    match priority {
        LoadPriority::Background => 0,
        LoadPriority::Preload => 1,
        LoadPriority::Visible => 2,
    }
}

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

struct ImageQueue {
    rx: mpsc::Receiver<(DecodedImageKey, DecodedRgbaImage)>,
    pending: Option<(DecodedImageKey, DecodedRgbaImage)>,
}

struct InFlightEntry {
    priority: LoadPriority,
    cancel: CancellationToken,
    gen: u64,
}

struct InFlightGuard {
    in_flight: Arc<PlMutex<HashMap<DecodedImageKey, InFlightEntry>>>,
    key: DecodedImageKey,
    gen: u64,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut map = self.in_flight.lock();
        if map.get(&self.key).is_some_and(|entry| entry.gen == self.gen) {
            map.remove(&self.key);
        }
    }
}

/// Bridges `aniwatch-core` (Tokio) with `rust-glass`'s immediate-mode UI thread without blocking.
#[derive(Clone)]
pub struct CoreBridge {
    runtime: Arc<Runtime>,
    core: CoreHandle,
    player: Arc<PlMutex<MpvController>>,
    upscaler: Arc<NcnnUpscaler>,
    waker: Arc<PlMutex<Option<Waker>>>,
    event_rx: Arc<PlMutex<mpsc::Receiver<CoreEvent>>>,
    image_tx: mpsc::Sender<(DecodedImageKey, DecodedRgbaImage)>,
    image_queue: Arc<PlMutex<ImageQueue>>,
    in_flight: Arc<PlMutex<HashMap<DecodedImageKey, InFlightEntry>>>,
    failed_until: Arc<PlMutex<HashMap<DecodedImageKey, Instant>>>,
    next_image_gen: Arc<AtomicU64>,
    decode_sem: Arc<Semaphore>,
}

impl CoreBridge {
    pub fn start() -> Result<Self, CoreError> {
        Self::start_with_data_dir(&default_data_dir())
    }

    #[cfg(test)]
    pub(crate) fn start_for_test(data_dir: &std::path::Path) -> Result<Self, CoreError> {
        Self::start_with_data_dir(data_dir)
    }

    fn start_with_data_dir(data_dir: &std::path::Path) -> Result<Self, CoreError> {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .thread_name("aniwatch-core")
                .build()?,
        );

        let db_path = data_dir.join("aniwatch.db");
        let blob_dir = data_dir.join("blobs");
        let mut config = CoreConfig::new(db_path, blob_dir);
        config.downloads_dir = data_dir.join("downloads");
        let core = {
            let _guard = runtime.enter();
            CoreHandle::new(&config)?
        };
        core.attach_runtime(runtime.handle().clone());

        let waker: Arc<PlMutex<Option<Waker>>> = Arc::new(PlMutex::new(None));
        let (event_tx, event_rx) = mpsc::channel();
        let (image_tx, image_rx) = mpsc::channel();

        let mut core_rx = core.subscribe();
        let pump_waker = Arc::clone(&waker);
        runtime.spawn(async move {
            loop {
                match core_rx.recv().await {
                    Ok(ev) => {
                        if event_tx.send(ev).is_err() {
                            break;
                        }
                        if let Some(wk) = pump_waker.lock().as_ref() {
                            wk.wake();
                        }
                    }
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
        });

        Ok(Self {
            runtime,
            core,
            player: Arc::new(PlMutex::new(MpvController::new())),
            upscaler: Arc::new(NcnnUpscaler::new()),
            waker,
            event_rx: Arc::new(PlMutex::new(event_rx)),
            image_tx,
            image_queue: Arc::new(PlMutex::new(ImageQueue {
                rx: image_rx,
                pending: None,
            })),
            in_flight: Arc::new(PlMutex::new(HashMap::new())),
            failed_until: Arc::new(PlMutex::new(HashMap::new())),
            next_image_gen: Arc::new(AtomicU64::new(1)),
            decode_sem: Arc::new(Semaphore::new(6)),
        })
    }

    pub fn attach_waker(&self, waker: Option<Waker>) {
        *self.waker.lock() = waker.clone();
        self.player.lock().attach_waker(waker);
    }

    pub fn wake_ui(&self) {
        if let Some(wk) = self.waker.lock().as_ref() {
            wk.wake();
        }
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
    pub fn drain_events(&self) -> Vec<CoreEvent> {
        let mut out = Vec::new();
        let rx = self.event_rx.lock();
        while let Ok(ev) = rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Drains up to `limit` decoded images per frame to keep GPU upload within frame budget.
    /// Returns `(drained, has_more)`.
    #[must_use]
    pub fn drain_decoded_images(&self, limit: usize) -> (Vec<(DecodedImageKey, DecodedRgbaImage)>, bool) {
        let mut out = Vec::with_capacity(limit.min(16));
        let mut queue = self.image_queue.lock();
        if out.len() < limit {
            if let Some(pending) = queue.pending.take() {
                out.push(pending);
            }
        }
        while out.len() < limit {
            match queue.rx.try_recv() {
                Ok(item) => out.push(item),
                Err(_) => return (out, false),
            }
        }
        let has_more = if queue.pending.is_some() {
            true
        } else if let Ok(next) = queue.rx.try_recv() {
            queue.pending = Some(next);
            true
        } else {
            false
        };
        (out, has_more)
    }

    #[must_use]
    pub fn latest_player_state(&self) -> PlayerState {
        self.player.lock().latest_state()
    }

    #[must_use]
    pub fn take_latest_video_frame(&self) -> Option<VideoFrame> {
        self.player.lock().take_latest_frame()
    }

    pub fn recycle_video_frame_buffer(&self, buf: Vec<u8>) {
        self.player.lock().recycle_frame_buffer(buf);
    }

    pub fn play_in_mpv(&self, req: MpvLaunchRequest) {
        self.player
            .lock()
            .launch(&self.runtime, req, self.core.clone());
    }

    pub fn play_in_external_mpv(&self, req: MpvLaunchRequest) {
        self.player
            .lock()
            .launch_external(&self.runtime, req, self.core.clone());
    }

    pub fn stop_player(&self) {
        self.player.lock().stop();
    }

    pub fn toggle_pause(&self) {
        self.player.lock().toggle_pause();
    }

    pub fn seek_to(&self, sec: u32) {
        self.player.lock().seek_to(sec);
    }

    pub fn seek_relative(&self, delta_sec: i32) {
        self.player.lock().seek_relative(delta_sec);
    }

    pub fn set_volume(&self, vol: u8) {
        self.player.lock().set_volume(vol);
    }

    pub fn toggle_mute(&self) {
        self.player.lock().toggle_mute();
    }

    pub fn set_speed(&self, speed_x100: u16) {
        self.player.lock().set_speed(speed_x100);
    }

    pub fn skip_opening(&self, end_sec: u16) {
        self.player.lock().seek_to(u32::from(end_sec));
    }

    pub fn set_player_upscale(&self, mode: PlayerUpscaleMode) {
        self.player.lock().set_upscale_mode(mode);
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

    /// Clears temporary per-image error retry cooldowns (e.g. on manual refresh or cache clear).
    pub fn clear_image_cooldowns(&self) {
        self.failed_until.lock().clear();
    }

    /// Requests an image fetch + off-thread RGBA decode, coalescing duplicate in-flight keys
    /// and promoting lower-priority requests when a higher-priority caller needs the image.
    pub fn request_image(&self, req: ImageDecodeRequest) {
        if req.cancel.is_cancelled() {
            return;
        }
        let key = DecodedImageKey {
            key: ImageKey {
                id: aniwatch_types::ImageId::new(req.media_id.as_nonzero()),
                variant: req.variant,
            },
            target_width: req.target_width,
            target_height: req.target_height,
            upscaled: req.upscale,
        };

        {
            let now = Instant::now();
            let mut failed = self.failed_until.lock();
            if let Some(&until) = failed.get(&key) {
                if now < until {
                    return;
                }
                failed.remove(&key);
            }
        }

        let gen = self.next_image_gen.fetch_add(1, Ordering::Relaxed);
        {
            let mut guard = self.in_flight.lock();
            if let Some(existing) = guard.get(&key) {
                if priority_rank(existing.priority) >= priority_rank(req.priority) {
                    return;
                }
                existing.cancel.cancel();
            }
            guard.insert(
                key,
                InFlightEntry {
                    priority: req.priority,
                    cancel: req.cancel.clone(),
                    gen,
                },
            );
        }

        let core = self.core.clone();
        let upscaler = Arc::clone(&self.upscaler);
        let tx = self.image_tx.clone();
        let waker = Arc::clone(&self.waker);
        let in_flight = Arc::clone(&self.in_flight);
        let failed_until = Arc::clone(&self.failed_until);
        let decode_sem = Arc::clone(&self.decode_sem);

        self.runtime.spawn(async move {
            let _in_flight_guard = InFlightGuard {
                in_flight,
                key,
                gen,
            };
            let cancel = req.cancel.clone();
            let res = core
                .request_image(req.media_id, req.variant, req.url, req.priority, req.cancel)
                .await;
            let bytes = match res {
                Ok(bytes) => bytes,
                Err(CoreError::Cancelled) => return,
                Err(_) => {
                    if !cancel.is_cancelled() {
                        record_image_failure(&failed_until, key);
                    }
                    return;
                }
            };
            if cancel.is_cancelled() {
                return;
            }
            let Ok(permit) = decode_sem.acquire_owned().await else {
                return;
            };
            if cancel.is_cancelled() {
                return;
            }
            let decoded = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let up = req.upscale.then_some(upscaler.as_ref());
                decode_and_resize_to_rgba(
                    &bytes,
                    u32::from(req.target_width),
                    u32::from(req.target_height),
                    up,
                )
            })
            .await
            .ok()
            .and_then(Result::ok);
            if let Some(img) = decoded {
                let _ = tx.send((key, img));
                if let Some(wk) = waker.lock().as_ref() {
                    wk.wake();
                }
            } else if !cancel.is_cancelled() {
                record_image_failure(&failed_until, key);
            }
        });
    }
}

fn record_image_failure(
    failed_until: &PlMutex<HashMap<DecodedImageKey, Instant>>,
    key: DecodedImageKey,
) {
    let now = Instant::now();
    let mut map = failed_until.lock();
    if map.len() >= 512 {
        map.retain(|_, &mut until| until > now);
    }
    map.insert(key, now + IMAGE_RETRY_COOLDOWN);
}

fn default_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            if !local.is_empty() {
                return PathBuf::from(local).join("aniwatch");
            }
        }
        if let Some(roaming) = std::env::var_os("APPDATA") {
            if !roaming.is_empty() {
                return PathBuf::from(roaming).join("aniwatch");
            }
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            if !profile.is_empty() {
                return PathBuf::from(profile).join("AppData/Local/aniwatch");
            }
        }
    }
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
                SafeImageUrl::try_from(
                    "https://s4.anilist.co/file/anilistcdn/media/anime/small/1.jpg".to_owned(),
                )
                .unwrap(),
            ),
            cover_url: None,
            banner_url: None,
        };

        std::thread::spawn(move || {
            let _guard = runtime.enter();
            core.update_viewport(range, &[target], &[]);
        })
        .join()
        .expect("std thread panicked");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn image_cooldown_blocks_immediate_retry_until_cleared() {
        let tmp = std::env::temp_dir().join(format!("aniwatch-cd-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let bridge = CoreBridge::start_for_test(&tmp).unwrap();

        let key = DecodedImageKey {
            key: ImageKey {
                id: aniwatch_types::ImageId::new(NonZeroU32::new(77).unwrap()),
                variant: ImageVariant::Thumb,
            },
            target_width: 112,
            target_height: 156,
            upscaled: false,
        };
        record_image_failure(&bridge.failed_until, key);
        assert!(bridge.failed_until.lock().contains_key(&key));

        bridge.clear_image_cooldowns();
        assert!(bridge.failed_until.lock().is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
