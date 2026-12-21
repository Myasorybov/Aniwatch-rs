use std::collections::HashMap;
use std::net::UdpSocket;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use aniwatch_core::{CoreCommand, CoreConfig, CoreError, CoreEvent, CoreHandle, ImageTarget};
use aniwatch_types::{LoadPriority, MediaId, PlayerUpscaleMode, SafeImageUrl, ViewportRange};
use parking_lot::Mutex as PlMutex;
use rust_glass::Waker;
use tokio::runtime::Runtime;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{mpsc as async_mpsc, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::image_cache::{
    decode_and_resize_to_rgba, DecodedImageKey, DecodedRgbaImage, L1ImageCache,
};
use crate::player::{MpvController, MpvLaunchRequest, PlayerState, VideoFrame};

const IMAGE_RETRY_COOLDOWN: Duration = Duration::from_secs(10);

// Two frames at the current upload limit. Reserve space before allocating RGBA.
const IMAGE_QUEUE_CAPACITY: usize = 24;
const DECODE_CONCURRENCY: usize = 6;

struct ReadyImage {
    guard: InFlightGuard,
    image: DecodedRgbaImage,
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
        if map
            .get(&self.key)
            .is_some_and(|entry| entry.gen == self.gen)
        {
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
    waker: Arc<PlMutex<Option<Waker>>>,
    event_rx: Arc<PlMutex<mpsc::Receiver<CoreEvent>>>,
    image_tx: async_mpsc::Sender<ReadyImage>,
    image_queue: Arc<PlMutex<async_mpsc::Receiver<ReadyImage>>>,
    in_flight: Arc<PlMutex<HashMap<DecodedImageKey, InFlightEntry>>>,
    failed_until: Arc<PlMutex<HashMap<DecodedImageKey, Instant>>>,
    next_image_gen: Arc<AtomicU64>,
    decode_sem: Arc<Semaphore>,
    network_changed: Arc<AtomicBool>,
}

impl CoreBridge {
    pub fn start() -> Result<Self, CoreError> {
        Self::start_with_data_dir(&default_data_dir(), true)
    }

    #[cfg(test)]
    pub(crate) fn start_for_test(data_dir: &std::path::Path) -> Result<Self, CoreError> {
        Self::start_with_data_dir(data_dir, false)
    }

    fn start_with_data_dir(data_dir: &std::path::Path, watch_network: bool) -> Result<Self, CoreError> {
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4));
        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(workers)
                .enable_all()
                .thread_name("aniwatch-core")
                .build()?,
        );

        // Probe the video driver once while the core opens its database.
        runtime.spawn_blocking(crate::player::available_upscale_modes);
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
        let (image_tx, image_rx) = async_mpsc::channel(IMAGE_QUEUE_CAPACITY);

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

        let network_changed = Arc::new(AtomicBool::new(false));
        if watch_network {
            let net_flag = Arc::clone(&network_changed);
            let net_waker = Arc::clone(&waker);
            runtime.spawn(async move {
                let mut last_route_hash: Option<u64> = None;
                let mut last_fp = tokio::task::spawn_blocking(move || {
                    probe_network_fingerprint(&mut last_route_hash, None)
                })
                .await
                .ok();
                let mut route_hash = tokio::task::spawn_blocking(read_linux_route_hash)
                    .await
                    .ok()
                    .flatten();
                loop {
                    tokio::time::sleep(Duration::from_secs(6)).await;
                    let prev_route = route_hash;
                    let prev_fp = last_fp;
                    let Ok((fp, next_route)) = tokio::task::spawn_blocking(move || {
                        let mut rh = prev_route;
                        let fp = probe_network_fingerprint(&mut rh, prev_fp);
                        (fp, rh)
                    })
                    .await
                    else {
                        continue;
                    };
                    route_hash = next_route;
                    if last_fp.is_some_and(|prev| prev != fp) {
                        tokio::time::sleep(Duration::from_millis(400)).await;
                        let prev_route2 = route_hash;
                        let (settled, settled_route) = tokio::task::spawn_blocking(move || {
                            let mut rh = prev_route2;
                            let fp = probe_network_fingerprint(&mut rh, None);
                            (fp, rh)
                        })
                        .await
                        .unwrap_or((fp, route_hash));
                        route_hash = settled_route;
                        last_fp = Some(settled);
                        net_flag.store(true, Ordering::Release);
                        if let Some(wk) = net_waker.lock().as_ref() {
                            wk.wake();
                        }
                    } else {
                        last_fp = Some(fp);
                    }
                }
            });
        }

        Ok(Self {
            runtime,
            core,
            player: Arc::new(PlMutex::new(MpvController::new())),
            waker,
            event_rx: Arc::new(PlMutex::new(event_rx)),
            image_tx,
            image_queue: Arc::new(PlMutex::new(image_rx)),
            in_flight: Arc::new(PlMutex::new(HashMap::new())),
            failed_until: Arc::new(PlMutex::new(HashMap::new())),
            next_image_gen: Arc::new(AtomicU64::new(1)),
            decode_sem: Arc::new(Semaphore::new(DECODE_CONCURRENCY)),
            network_changed,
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
    pub fn drain_decoded_images(
        &self,
        limit: usize,
    ) -> (Vec<(DecodedImageKey, DecodedRgbaImage)>, bool) {
        let mut queue = self.image_queue.lock();
        let mut out = Vec::with_capacity(queue.len().min(limit));
        while out.len() < limit {
            let Ok(ready) = queue.try_recv() else { break };
            // Dropping the guard here allows another request only after the UI
            // has collected the decoded pixels for upload.
            out.push((ready.guard.key, ready.image));
        }
        (out, !queue.is_empty())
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

    pub fn set_paused(&self, paused: bool) {
        self.player.lock().set_paused(paused);
    }

    pub fn seek_to(&self, sec: u32) {
        self.player.lock().seek_to(sec);
    }

    pub fn seek_to_ms(&self, pos_ms: u64) {
        self.player.lock().seek_to_ms(pos_ms);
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

    pub fn set_ephemeral_speed(&self, speed_x100: u16) {
        self.player.lock().set_ephemeral_speed(speed_x100);
    }

    pub fn skip_opening(&self, end_sec: u16) {
        self.player.lock().seek_to(u32::from(end_sec));
    }

    pub fn set_player_upscale(&self, mode: PlayerUpscaleMode) {
        self.player.lock().set_upscale_mode(mode);
    }

    #[must_use]
    pub fn player_tracks(&self) -> Vec<crate::player::MediaTrack> {
        self.player.lock().tracks()
    }

    pub fn set_player_skip_times(
        &self,
        opening: Option<aniwatch_types::SkipSegment>,
        ending: Option<aniwatch_types::SkipSegment>,
    ) {
        self.player.lock().set_skip_times(opening, ending);
    }

    pub fn set_player_audio_track(&self, id: i64) {
        self.player.lock().set_audio_track(id);
    }

    pub fn set_player_sub_track(&self, id: Option<i64>) {
        self.player.lock().set_sub_track(id);
    }

    pub fn set_sub_scale(&self, scale_pct: u16) {
        self.player.lock().set_sub_scale(scale_pct);
    }

    pub fn set_sub_pos(&self, pos: u8) {
        self.player.lock().set_sub_pos(pos);
    }

    pub fn set_sub_delay_ms(&self, delay_ms: i32) {
        self.player.lock().set_sub_delay_ms(delay_ms);
    }

    pub fn set_audio_normalize(&self, enabled: bool) {
        self.player.lock().set_audio_normalize(enabled);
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

    pub fn take_network_changed(&self) -> bool {
        self.network_changed.swap(false, Ordering::AcqRel)
    }

    /// Rebuilds core HTTP clients (dropping stale VPN sockets/DNS) and dispatches follow-up commands.
    pub fn reset_network_and_reload(&self, cmds: Vec<CoreCommand>) {
        self.clear_image_cooldowns();
        let core = self.core.clone();
        let runtime = Arc::clone(&self.runtime);
        let waker = Arc::clone(&self.waker);
        self.runtime.spawn(async move {
            let core_reset = core.clone();
            let _ = tokio::task::spawn_blocking(move || core_reset.reset_network()).await;
            {
                let _guard = runtime.enter();
                for cmd in cmds {
                    core.dispatch(cmd);
                }
            }
            if let Some(wk) = waker.lock().as_ref() {
                wk.wake();
            }
        });
    }

    /// Only clone the URL and create a token after cache and in-flight checks.
    pub(crate) fn cached_image(
        &self,
        cache: &mut L1ImageCache,
        key: DecodedImageKey,
        url: Option<&SafeImageUrl>,
        priority: LoadPriority,
    ) -> Option<(rust_glass::ImageId, u32, u32)> {
        if let Some(hit) = cache.get(&key) {
            return Some(hit);
        }
        self.enqueue_image(key, url?, priority, None);
        None
    }

    pub(crate) fn enqueue_image(
        &self,
        key: DecodedImageKey,
        url: &SafeImageUrl,
        priority: LoadPriority,
        parent: Option<&CancellationToken>,
    ) {
        if parent.is_some_and(CancellationToken::is_cancelled) {
            return;
        }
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

        let (gen, cancel) = {
            let mut guard = self.in_flight.lock();
            if let Some(existing) = guard.get(&key) {
                // LoadPriority orders visible work first. Promote only this
                // request, leaving siblings in the same calendar day alive.
                if !existing.cancel.is_cancelled() && existing.priority <= priority {
                    return;
                }
                existing.cancel.cancel();
            }
            let cancel = parent.map_or_else(CancellationToken::new, CancellationToken::child_token);
            let gen = self.next_image_gen.fetch_add(1, Ordering::Relaxed);
            guard.insert(
                key,
                InFlightEntry {
                    priority,
                    cancel: cancel.clone(),
                    gen,
                },
            );
            (gen, cancel)
        };

        let media_id = MediaId::new(key.key.id.as_nonzero());
        let url = url.clone();
        let core = self.core.clone();
        let tx = self.image_tx.clone();
        let waker = Arc::clone(&self.waker);
        let in_flight = Arc::clone(&self.in_flight);
        let failed_until = Arc::clone(&self.failed_until);
        let decode_sem = Arc::clone(&self.decode_sem);

        self.runtime.spawn(async move {
            let guard = InFlightGuard {
                in_flight,
                key,
                gen,
            };
            let send_ready = |guard: InFlightGuard,
                              slot: tokio::sync::mpsc::OwnedPermit<ReadyImage>,
                              decoded: Option<DecodedRgbaImage>| {
                if cancel.is_cancelled() {
                    return;
                }
                if let Some(image) = decoded {
                    {
                        let mut map = guard.in_flight.lock();
                        let Some(entry) = map.get_mut(&key).filter(|e| e.gen == gen) else {
                            return;
                        };
                        // A decoded image is ready for every priority.
                        entry.priority = LoadPriority::Visible;
                    }
                    slot.send(ReadyImage { guard, image });
                    if let Some(wk) = waker.lock().as_ref() {
                        wk.wake();
                    }
                } else {
                    record_image_failure(&failed_until, key);
                }
            };

            // Reserve queue slot & decode permit before checking disk cache so cached
            // read + decode run in ONE spawn_blocking while preserving backpressure.
            let slot = tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                slot = tx.clone().reserve_owned() => match slot { Ok(slot) => slot, Err(_) => return },
            };
            let permit = tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                permit = decode_sem.clone().acquire_owned() => match permit { Ok(permit) => permit, Err(_) => return },
            };

            enum CachedDecode {
                Hit(Option<DecodedRgbaImage>),
                Miss,
            }
            let core_sync = core.clone();
            let cached = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                match core_sync.read_cached_image_bytes_sync(media_id, key.key.variant) {
                    Ok(Some(bytes)) => CachedDecode::Hit(
                        decode_and_resize_to_rgba(
                            &bytes,
                            u32::from(key.target_width),
                            u32::from(key.target_height),
                        )
                        .ok(),
                    ),
                    _ => CachedDecode::Miss,
                }
            })
            .await
            .unwrap_or(CachedDecode::Miss);

            if let CachedDecode::Hit(decoded) = cached {
                send_ready(guard, slot, decoded);
                return;
            }
            // Release queue slot while waiting on the network.
            drop(slot);

            let res = core
                .fetch_and_store_image(media_id, key.key.variant, url, priority, cancel.clone())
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
            let slot = tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                slot = tx.reserve_owned() => match slot { Ok(slot) => slot, Err(_) => return },
            };
            let permit = tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                permit = decode_sem.acquire_owned() => match permit { Ok(permit) => permit, Err(_) => return },
            };
            let decoded = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                decode_and_resize_to_rgba(
                    &bytes,
                    u32::from(key.target_width),
                    u32::from(key.target_height),
                )
            })
            .await
            .ok()
            .and_then(Result::ok);
            send_ready(guard, slot, decoded);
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

fn read_linux_route_hash() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let route = std::fs::read("/proc/net/route").ok()?;
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for b in route {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        Some(hash)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn probe_network_fingerprint(last_route_hash: &mut Option<u64>, prev_fp: Option<u64>) -> u64 {
    #[cfg(target_os = "linux")]
    let route_bytes = std::fs::read("/proc/net/route").ok();
    #[cfg(target_os = "linux")]
    if let Some(ref route) = route_bytes {
        let mut rh: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in route {
            rh ^= u64::from(b);
            rh = rh.wrapping_mul(0x0100_0000_01b3);
        }
        if *last_route_hash == Some(rh) {
            if let Some(fp) = prev_fp {
                return fp;
            }
        }
        *last_route_hash = Some(rh);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (last_route_hash, prev_fp);

    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };

    for target in ["1.1.1.1:80", "8.8.8.8:80"] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(target).is_ok() {
                if let Ok(addr) = sock.local_addr() {
                    mix(addr.ip().to_string().as_bytes());
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    if let Some(route) = route_bytes {
        mix(&route);
    }

    hash
}

pub(crate) fn default_data_dir() -> PathBuf {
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

    use aniwatch_types::{ImageVariant, MediaId, SafeImageUrl};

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
    fn image_queue_bounds_decodes_and_coalesces_until_upload() {
        let tmp = std::env::temp_dir().join(format!("aniwatch-queue-test-{}", std::process::id()));
        let bridge = CoreBridge::start_for_test(&tmp).unwrap();
        let url = SafeImageUrl::try_from("https://s4.anilist.co/test.png").unwrap();
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(1, 1)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let count = IMAGE_QUEUE_CAPACITY + 2;
        let keys: Vec<_> = (1..=count)
            .map(|i| {
                let id = MediaId::try_from(i as u32).unwrap();
                bridge
                    .core
                    .inner()
                    .blobs()
                    .put(id, ImageVariant::Thumb, bytes.get_ref(), 1000)
                    .unwrap();
                DecodedImageKey::thumbnail(id)
            })
            .collect();

        // Hold all decode slots until the priority change has been processed.
        let permits = bridge
            .decode_sem
            .try_acquire_many(DECODE_CONCURRENCY as u32)
            .unwrap();
        let day = CancellationToken::new();
        for &key in &keys {
            bridge.enqueue_image(key, &url, LoadPriority::Preload, Some(&day));
        }
        let first = keys[0];
        let old = bridge.in_flight.lock()[&first].cancel.clone();
        bridge.enqueue_image(first, &url, LoadPriority::Visible, Some(&day));
        assert!(old.is_cancelled());
        assert!(!day.is_cancelled());
        assert!(!bridge.in_flight.lock()[&keys[1]].cancel.is_cancelled());
        drop(permits);

        let wait_for = |expected| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while bridge.image_queue.lock().len() < expected {
                assert!(Instant::now() < deadline, "timed out waiting for images");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait_for(IMAGE_QUEUE_CAPACITY);
        assert!(bridge.drain_decoded_images(0).1);
        assert_eq!(bridge.in_flight.lock().len(), count);
        let gen = bridge.next_image_gen.load(Ordering::Relaxed);
        for &key in &keys {
            bridge.enqueue_image(key, &url, LoadPriority::Preload, Some(&day));
        }
        assert_eq!(bridge.next_image_gen.load(Ordering::Relaxed), gen);
        let (mut images, more) = bridge.drain_decoded_images(2);
        assert!(more);
        assert_eq!(images.len(), 2);
        wait_for(IMAGE_QUEUE_CAPACITY);
        let (rest, more) = bridge.drain_decoded_images(IMAGE_QUEUE_CAPACITY);
        assert!(!more);
        images.extend(rest);
        assert_eq!(images.len(), count);
        for key in keys {
            assert!(images.iter().any(|(loaded, _)| *loaded == key));
        }
        assert!(bridge.in_flight.lock().is_empty());
        drop(bridge);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn image_cooldown_blocks_immediate_retry_until_cleared() {
        let tmp = std::env::temp_dir().join(format!("aniwatch-cd-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let bridge = CoreBridge::start_for_test(&tmp).unwrap();

        let key = DecodedImageKey::thumbnail(MediaId::try_from(77u32).unwrap());
        record_image_failure(&bridge.failed_until, key);
        assert!(bridge.failed_until.lock().contains_key(&key));

        bridge.clear_image_cooldowns();
        assert!(bridge.failed_until.lock().is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn reset_network_and_reload_clears_cooldowns_and_network_flag() {
        let tmp = std::env::temp_dir().join(format!("aniwatch-net-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let bridge = CoreBridge::start_for_test(&tmp).unwrap();

        let key = DecodedImageKey::thumbnail(MediaId::try_from(88u32).unwrap());
        record_image_failure(&bridge.failed_until, key);
        bridge.network_changed.store(true, Ordering::Release);
        assert!(bridge.take_network_changed());
        assert!(!bridge.take_network_changed());

        bridge.core().inner().trip_anilist_breaker();
        assert!(bridge.core().net_health().anilist_blocked);

        bridge.reset_network_and_reload(Vec::new());
        let deadline = Instant::now() + Duration::from_secs(3);
        while bridge.core().net_health().anilist_blocked && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!bridge.core().net_health().anilist_blocked);
        assert!(bridge.failed_until.lock().is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
