use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use aniwatch_core::CoreHandle;
use aniwatch_types::{MediaId, PlayerUpscaleMode, SafeImageUrl, SkipSegment};
use parking_lot::Mutex as PlMutex;
use rust_glass::Waker;
use smol_str::SmolStr;
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

mod amd_sr;
#[cfg(all(feature = "embedded-mpv", target_os = "linux"))]
mod egl_gl;
#[cfg(feature = "embedded-mpv")]
mod embedded;
mod external;
#[cfg(feature = "embedded-mpv")]
mod libmpv_ffi;

#[cfg(feature = "embedded-mpv")]
pub use libmpv_ffi::ensure_c_numeric_locale;
#[cfg(not(feature = "embedded-mpv"))]
pub fn ensure_c_numeric_locale() {}
pub use external::build_mpv_args;

pub(super) static NEXT_SOCK_ID: AtomicU64 = AtomicU64::new(1);
pub(super) const STREAM_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36";

/// Ensures `127.0.0.1` and `localhost` are present in `NO_PROXY` / `no_proxy` before spawning
/// worker threads so desktop `libmpv` (`stream_curl`) never routes local HLS proxy traffic
/// through a system/shell `http_proxy`.
pub fn ensure_loopback_no_proxy() {
    for key in ["NO_PROXY", "no_proxy"] {
        let updated = merged_no_proxy_value(std::env::var(key).ok().as_deref());
        std::env::set_var(key, updated);
    }
}

pub(super) fn merged_no_proxy_value(existing: Option<&str>) -> String {
    let mut entries: Vec<String> = existing
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    for host in ["127.0.0.1", "localhost"] {
        if !entries.iter().any(|e| e.eq_ignore_ascii_case(host)) {
            entries.push(host.to_owned());
        }
    }
    entries.join(",")
}

pub(super) fn shader_cache_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if !local.is_empty() {
            let dir = PathBuf::from(local).join("aniwatch/mpv-shaders");
            std::fs::create_dir_all(&dir).ok()?;
            return Some(dir);
        }
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".cache"))
        })
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("aniwatch/mpv-shaders");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

const SHADERS_FAST: [&str; 6] = [
    "Anime4K_Clamp_Highlights.glsl",
    "Anime4K_Restore_CNN_M.glsl",
    "Anime4K_Upscale_CNN_x2_M.glsl",
    "Anime4K_AutoDownscalePre_x2.glsl",
    "Anime4K_AutoDownscalePre_x4.glsl",
    "Anime4K_Upscale_CNN_x2_M.glsl",
];

const SHADERS_QUALITY: [&str; 6] = [
    "Anime4K_Clamp_Highlights.glsl",
    "Anime4K_Restore_CNN_VL.glsl",
    "Anime4K_Upscale_CNN_x2_VL.glsl",
    "Anime4K_AutoDownscalePre_x2.glsl",
    "Anime4K_AutoDownscalePre_x4.glsl",
    "Anime4K_Upscale_CNN_x2_M.glsl",
];

const SHADERS_DENOISE: [&str; 6] = [
    "Anime4K_Clamp_Highlights.glsl",
    "Anime4K_Restore_CNN_Soft_VL.glsl",
    "Anime4K_Upscale_Denoise_CNN_x2_VL.glsl",
    "Anime4K_AutoDownscalePre_x2.glsl",
    "Anime4K_AutoDownscalePre_x4.glsl",
    "Anime4K_Upscale_CNN_x2_M.glsl",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaTrackKind {
    Audio,
    Sub,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaTrack {
    pub id: i64,
    pub kind: MediaTrackKind,
    pub lang: Option<SmolStr>,
    pub title: Option<SmolStr>,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerState {
    Idle,
    Launching,
    Playing {
        title: SmolStr,
        episode: u16,
        position_sec: u32,
        position_ms: u64,
        duration_sec: u32,
        buffered_sec: u32,
        buffering: bool,
        volume: u8,
        muted: bool,
        speed_x100: u16,
        upscale_mode: PlayerUpscaleMode,
        in_opening: bool,
        opening_end_sec: Option<u16>,
        in_ending: bool,
        ending_end_sec: Option<u16>,
        is_offline: bool,
    },
    Paused {
        title: SmolStr,
        episode: u16,
        position_sec: u32,
        position_ms: u64,
        duration_sec: u32,
        buffered_sec: u32,
        buffering: bool,
        volume: u8,
        muted: bool,
        speed_x100: u16,
        upscale_mode: PlayerUpscaleMode,
        in_opening: bool,
        opening_end_sec: Option<u16>,
        in_ending: bool,
        ending_end_sec: Option<u16>,
        is_offline: bool,
    },
    Finished {
        media_id: MediaId,
        episode: u16,
    },
    Error(SmolStr),
}

pub enum PlayerIpcCmd {
    #[cfg(feature = "embedded-mpv")]
    LoadMedia {
        req: Box<MpvLaunchRequest>,
        hls_session: Option<aniwatch_core::HlsProxySession>,
    },
    TogglePause,
    SetPaused(bool),
    SeekTo(u32),
    SeekToMs(u64),
    SeekRelative(i32),
    SetVolume(u8),
    ToggleMute,
    SetSpeed(u16),
    SetEphemeralSpeed(u16),
    SetUpscaleMode(PlayerUpscaleMode),
    SetSkipTimes {
        opening: Option<SkipSegment>,
        ending: Option<SkipSegment>,
    },
    SetAudioTrack(i64),
    SetSubTrack(Option<i64>),
    SetSubScale(u16),
    SetSubPos(u8),
    SetSubDelayMs(i32),
    SetAudioNormalize(bool),
}

#[derive(Debug, Clone)]
pub enum MediaSource {
    Remote(SafeImageUrl),
    LocalFile(PathBuf),
}

impl MediaSource {
    #[must_use]
    pub fn as_mpv_arg(&self) -> String {
        match self {
            Self::Remote(url) => url.as_str().to_owned(),
            Self::LocalFile(path) => path.to_string_lossy().into_owned(),
        }
    }

    #[must_use]
    pub const fn is_local(&self) -> bool {
        matches!(self, Self::LocalFile(_))
    }
}

#[derive(Debug, Clone)]
pub struct MpvLaunchRequest {
    pub media_id: MediaId,
    pub episode: u16,
    pub title: SmolStr,
    pub source: MediaSource,
    pub resume_sec: u32,
    pub referer: Option<Box<str>>,
    pub opening_skip: Option<(u16, u16)>,
    pub upscale_mode: PlayerUpscaleMode,
    pub auto_skip_opening: bool,
}

#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Hybrid MPV controller: embedded `libmpv` GL/SW render by default, external IPC fallback on request.
pub struct MpvController {
    state_tx: watch::Sender<PlayerState>,
    _state_rx: watch::Receiver<PlayerState>,
    latest_frame: Arc<PlMutex<Option<VideoFrame>>>,
    frame_pool: Arc<PlMutex<Vec<Vec<u8>>>>,
    tracks: Arc<PlMutex<Vec<MediaTrack>>>,
    waker: Arc<PlMutex<Option<Waker>>>,
    ipc_tx: Option<mpsc::UnboundedSender<PlayerIpcCmd>>,
    active_cancel: Option<CancellationToken>,
    embedded_alive: Arc<std::sync::atomic::AtomicBool>,
}

impl Default for MpvController {
    fn default() -> Self {
        Self::new()
    }
}

impl MpvController {
    #[must_use]
    pub fn new() -> Self {
        let (state_tx, _state_rx) = watch::channel(PlayerState::Idle);
        Self {
            state_tx,
            _state_rx,
            latest_frame: Arc::new(PlMutex::new(None)),
            frame_pool: Arc::new(PlMutex::new(Vec::with_capacity(3))),
            tracks: Arc::new(PlMutex::new(Vec::new())),
            waker: Arc::new(PlMutex::new(None)),
            ipc_tx: None,
            active_cancel: None,
            embedded_alive: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    pub fn attach_waker(&self, waker: Option<Waker>) {
        *self.waker.lock() = waker;
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<PlayerState> {
        self.state_tx.subscribe()
    }

    #[must_use]
    pub fn latest_state(&self) -> PlayerState {
        self.state_tx.borrow().clone()
    }

    #[must_use]
    pub fn tracks(&self) -> Vec<MediaTrack> {
        self.tracks.lock().clone()
    }

    pub fn take_latest_frame(&self) -> Option<VideoFrame> {
        self.latest_frame.lock().take()
    }

    pub fn recycle_frame_buffer(&self, buf: Vec<u8>) {
        if buf.capacity() == 0 {
            return;
        }
        let mut pool = self.frame_pool.lock();
        if pool.len() < 3 {
            pool.push(buf);
        }
    }

    pub fn stop(&mut self) {
        self.embedded_alive
            .store(false, std::sync::atomic::Ordering::Release);
        if let Some(cancel) = self.active_cancel.take() {
            cancel.cancel();
        }
        self.ipc_tx = None;
        *self.latest_frame.lock() = None;
        self.frame_pool.lock().clear();
        self.tracks.lock().clear();
        self.state_tx.send_replace(PlayerState::Idle);
        if let Some(w) = self.waker.lock().as_ref() {
            w.wake();
        }
    }

    pub fn toggle_pause(&self) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::TogglePause);
        }
    }

    pub fn set_paused(&self, paused: bool) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SetPaused(paused));
        }
    }

    pub fn seek_to(&self, sec: u32) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SeekTo(sec));
        }
    }

    pub fn seek_to_ms(&self, pos_ms: u64) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SeekToMs(pos_ms));
        }
    }

    pub fn seek_relative(&self, delta_sec: i32) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SeekRelative(delta_sec));
        }
    }

    pub fn set_volume(&self, vol: u8) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SetVolume(vol));
        }
    }

    pub fn toggle_mute(&self) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::ToggleMute);
        }
    }

    pub fn set_speed(&self, speed_x100: u16) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SetSpeed(speed_x100));
        }
    }

    pub fn set_ephemeral_speed(&self, speed_x100: u16) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SetEphemeralSpeed(speed_x100));
        }
    }

    pub fn set_upscale_mode(&self, mode: PlayerUpscaleMode) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SetUpscaleMode(mode));
        }
    }

    pub fn set_skip_times(&self, opening: Option<SkipSegment>, ending: Option<SkipSegment>) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SetSkipTimes { opening, ending });
        }
    }

    pub fn set_audio_track(&self, id: i64) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SetAudioTrack(id));
        }
    }

    pub fn set_sub_track(&self, id: Option<i64>) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SetSubTrack(id));
        }
    }

    pub fn set_sub_scale(&self, scale_pct: u16) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SetSubScale(scale_pct));
        }
    }

    pub fn set_sub_pos(&self, pos: u8) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SetSubPos(pos));
        }
    }

    pub fn set_sub_delay_ms(&self, delay_ms: i32) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SetSubDelayMs(delay_ms));
        }
    }

    pub fn set_audio_normalize(&self, enabled: bool) {
        if let Some(tx) = &self.ipc_tx {
            let _ = tx.send(PlayerIpcCmd::SetAudioNormalize(enabled));
        }
    }

    /// Launches the in-app embedded `libmpv` player (or external IPC if `embedded-mpv` is off).
    /// Reuses an existing live `libmpv` + EGL session when switching episodes, qualities, or translations.
    pub fn launch(&mut self, runtime: &Runtime, req: MpvLaunchRequest, core: CoreHandle) {
        #[cfg(feature = "embedded-mpv")]
        {
            let hls_session = match &req.source {
                MediaSource::Remote(url) => {
                    let _rt_guard = runtime.enter();
                    core.start_hls_proxy_session(url, req.referer.as_deref(), req.resume_sec)
                }
                MediaSource::LocalFile(_) => None,
            };

            let (req, hls_session) = if self
                .embedded_alive
                .load(std::sync::atomic::Ordering::Acquire)
            {
                if let Some(tx) = &self.ipc_tx {
                    match tx.send(PlayerIpcCmd::LoadMedia {
                        req: Box::new(req),
                        hls_session,
                    }) {
                        Ok(()) => {
                            self.tracks.lock().clear();
                            self.state_tx.send_replace(PlayerState::Launching);
                            if let Some(w) = self.waker.lock().as_ref() {
                                w.wake();
                            }
                            return;
                        }
                        Err(err) => match err.0 {
                            PlayerIpcCmd::LoadMedia { req, hls_session } => (*req, hls_session),
                            _ => unreachable!(),
                        },
                    }
                } else {
                    (req, hls_session)
                }
            } else {
                (req, hls_session)
            };

            if let Some(cancel) = self.active_cancel.take() {
                cancel.cancel();
            }
            *self.latest_frame.lock() = None;
            self.tracks.lock().clear();
            let cancel = CancellationToken::new();
            self.active_cancel = Some(cancel.clone());
            let (ipc_tx, ipc_rx) = mpsc::unbounded_channel();
            self.ipc_tx = Some(ipc_tx);
            self.embedded_alive
                .store(true, std::sync::atomic::Ordering::Release);
            self.state_tx.send_replace(PlayerState::Launching);
            if let Some(w) = self.waker.lock().as_ref() {
                w.wake();
            }

            let state_tx = self.state_tx.clone();
            let frame_slot = Arc::clone(&self.latest_frame);
            let frame_pool = Arc::clone(&self.frame_pool);
            let tracks_slot = Arc::clone(&self.tracks);
            let waker = Arc::clone(&self.waker);
            let alive = Arc::clone(&self.embedded_alive);
            let rt_handle = runtime.handle().clone();
            let _ = std::thread::Builder::new()
                .name("aniwatch-mpv-ctrl".to_owned())
                .spawn(move || {
                    let _rt_guard = rt_handle.enter();
                    embedded::run_embedded_session(
                        req,
                        &core,
                        hls_session,
                        &state_tx,
                        &frame_slot,
                        &frame_pool,
                        &tracks_slot,
                        &waker,
                        ipc_rx,
                        &cancel,
                        alive,
                    );
                });
        }
        #[cfg(not(feature = "embedded-mpv"))]
        {
            self.launch_external(runtime, req, core);
        }
    }

    /// Launches external `mpv` with the selected video filters and JSON IPC.
    pub fn launch_external(&mut self, runtime: &Runtime, req: MpvLaunchRequest, core: CoreHandle) {
        self.stop();

        let cancel = CancellationToken::new();
        self.active_cancel = Some(cancel.clone());
        let (ipc_tx, ipc_rx) = mpsc::unbounded_channel();
        self.ipc_tx = Some(ipc_tx);
        self.state_tx.send_replace(PlayerState::Launching);

        let state_tx = self.state_tx.clone();
        let waker = Arc::clone(&self.waker);
        runtime.spawn(async move {
            external::run_mpv_session(req, core, state_tx, waker, ipc_rx, cancel).await;
        });
    }
}

impl Drop for MpvController {
    fn drop(&mut self) {
        if let Some(cancel) = self.active_cancel.take() {
            cancel.cancel();
        }
    }
}

#[must_use]
pub fn anime4k_shaders_installed() -> bool {
    let Some(dir) = discover_shader_dir() else {
        return false;
    };
    SHADERS_FAST
        .iter()
        .chain(SHADERS_QUALITY.iter())
        .chain(SHADERS_DENOISE.iter())
        .all(|name| dir.join(name).is_file())
}

fn discover_shader_dir() -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::with_capacity(4);
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if !local.is_empty() {
            dirs.push(PathBuf::from(local).join("aniwatch/shaders"));
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            dirs.push(PathBuf::from(xdg).join("aniwatch/shaders"));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            dirs.push(PathBuf::from(home).join(".local/share/aniwatch/shaders"));
        }
    }
    dirs.push(PathBuf::from("./assets/shaders"));

    dirs.into_iter()
        .find(|d| d.join("Anime4K_Clamp_Highlights.glsl").is_file())
}

#[cfg(windows)]
const SHADER_LIST_SEP: &str = ";";
#[cfg(not(windows))]
const SHADER_LIST_SEP: &str = ":";

pub const RTX_VSR_VF: &str = "d3d11vpp=scale=2:scaling-mode=nvidia";

fn upscale_modes(rtx: bool, amd: bool) -> smallvec::SmallVec<[PlayerUpscaleMode; 6]> {
    use PlayerUpscaleMode::*;
    let mut modes = smallvec::smallvec![Off, Anime4kFast, Anime4kQuality, Anime4kDenoise];
    if rtx {
        modes.push(RtxVsr);
    }
    if amd {
        modes.push(AmdVideoSr);
    }
    modes
}

#[must_use]
pub fn available_upscale_modes() -> &'static [PlayerUpscaleMode] {
    static MODES: std::sync::OnceLock<smallvec::SmallVec<[PlayerUpscaleMode; 6]>> =
        std::sync::OnceLock::new();
    MODES.get_or_init(|| upscale_modes(cfg!(windows), amd_sr::available()))
}

fn supported_mode(mode: PlayerUpscaleMode, modes: &[PlayerUpscaleMode]) -> PlayerUpscaleMode {
    if modes.contains(&mode) {
        mode
    } else {
        // Keep the stored preference intact across machines and driver updates.
        PlayerUpscaleMode::Anime4kQuality
    }
}

#[must_use]
pub fn effective_upscale_mode(mode: PlayerUpscaleMode) -> PlayerUpscaleMode {
    supported_mode(mode, available_upscale_modes())
}

fn scale_properties(mode: PlayerUpscaleMode) -> [(&'static str, &'static str); 7] {
    let (scale, cscale, dscale, enabled, antiring) = if mode == PlayerUpscaleMode::Off {
        ("bilinear", "bilinear", "bilinear", "no", "0")
    } else {
        ("ewa_lanczossharp", "ewa_lanczos", "mitchell", "yes", "0.6")
    };
    [
        ("scale", scale),
        ("cscale", cscale),
        ("dscale", dscale),
        ("deband", enabled),
        ("sigmoid-upscaling", enabled),
        ("correct-downscaling", enabled),
        ("scale-antiring", antiring),
    ]
}

#[must_use]
pub fn resolve_shader_chain(mode: PlayerUpscaleMode) -> Option<String> {
    shader_chain_for_mode(effective_upscale_mode(mode))
}

fn shader_chain_for_mode(mode: PlayerUpscaleMode) -> Option<String> {
    let names = match mode {
        PlayerUpscaleMode::Off | PlayerUpscaleMode::RtxVsr | PlayerUpscaleMode::AmdVideoSr => {
            return None;
        }
        PlayerUpscaleMode::Anime4kFast => &SHADERS_FAST,
        PlayerUpscaleMode::HighQuality | PlayerUpscaleMode::Anime4kQuality => &SHADERS_QUALITY,
        PlayerUpscaleMode::Anime4kDenoise => &SHADERS_DENOISE,
    };
    let dir = discover_shader_dir()?;
    let mut paths = Vec::with_capacity(names.len());
    for name in names {
        let p = dir.join(name);
        if !p.is_file() {
            return None;
        }
        paths.push(p.to_string_lossy().into_owned());
    }
    Some(paths.join(SHADER_LIST_SEP))
}

#[must_use]
pub const fn upscale_mode_label(mode: PlayerUpscaleMode) -> &'static str {
    match mode {
        PlayerUpscaleMode::Off => "Выкл",
        PlayerUpscaleMode::Anime4kFast => "Anime4K Fast",
        PlayerUpscaleMode::HighQuality | PlayerUpscaleMode::Anime4kQuality => "Anime4K HQ",
        PlayerUpscaleMode::Anime4kDenoise => "Anime4K Soft",
        PlayerUpscaleMode::RtxVsr => "RTX VSR",
        PlayerUpscaleMode::AmdVideoSr => "AMD Video SR",
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::path::PathBuf;

    use super::*;

    fn sample_req(mode: PlayerUpscaleMode) -> MpvLaunchRequest {
        MpvLaunchRequest {
            media_id: MediaId::new(NonZeroU32::new(42).unwrap()),
            episode: 3,
            title: SmolStr::new("Frieren Ep 3"),
            source: MediaSource::Remote(
                SafeImageUrl::try_from("https://cdn.example.com/ep3.m3u8".to_owned()).unwrap(),
            ),
            resume_sec: 125,
            referer: Some("https://kodik.example/".into()),
            opening_skip: Some((90, 180)),
            upscale_mode: mode,
            auto_skip_opening: false,
        }
    }

    #[test]
    fn build_mpv_args_includes_ipc_title_resume_and_referer() {
        let req = sample_req(PlayerUpscaleMode::Off);
        let args = build_mpv_args(&req, &PathBuf::from("/tmp/mpv-test.sock"));
        assert_eq!(args[0], "--input-ipc-server=/tmp/mpv-test.sock");
        assert_eq!(args[1], "--force-media-title=Frieren Ep 3");
        assert_eq!(args[2], "--start=125");
        assert_eq!(args[3], "--referrer=https://kodik.example/");
        assert!(args.iter().any(|a| a == "--demuxer-lavf-o=http_multiple=0,http_persistent=1,seg_max_retry=3"));
        assert!(args.iter().any(|a| a == "--cache-pause-wait=0.5"));
        assert_eq!(
            args.last().map(String::as_str),
            Some("https://cdn.example.com/ep3.m3u8")
        );
    }

    #[test]
    fn merged_no_proxy_preserves_existing_and_adds_loopback() {
        assert_eq!(merged_no_proxy_value(None), "127.0.0.1,localhost");
        assert_eq!(
            merged_no_proxy_value(Some("example.com, localhost")),
            "example.com,localhost,127.0.0.1"
        );
    }

    #[test]
    fn build_mpv_args_local_file_omits_referer() {
        let mut req = sample_req(PlayerUpscaleMode::Off);
        req.source = MediaSource::LocalFile(PathBuf::from("/tmp/frieren_ep3.mp4"));
        let args = build_mpv_args(&req, &PathBuf::from("/tmp/mpv-local.sock"));
        assert!(!args.iter().any(|a| a.starts_with("--referrer=")));
        assert_eq!(args.last().map(String::as_str), Some("/tmp/frieren_ep3.mp4"));
    }

    #[test]
    fn unavailable_presets_use_anime4k_for_both_menu_and_playback() {
        use PlayerUpscaleMode::*;
        let modes = upscale_modes(false, false);
        assert_eq!(modes.as_slice(), &[Off, Anime4kFast, Anime4kQuality, Anime4kDenoise]);
        for mode in [HighQuality, AmdVideoSr, RtxVsr] {
            assert_eq!(supported_mode(mode, &modes), Anime4kQuality);
        }
        let both = upscale_modes(true, true);
        assert_eq!(supported_mode(AmdVideoSr, &both), AmdVideoSr);
        assert_eq!(supported_mode(RtxVsr, &both), RtxVsr);
        for &mode in available_upscale_modes() {
            assert_eq!(mode, effective_upscale_mode(mode));
        }
    }

    #[test]
    fn saved_amd_mode_uses_the_same_capabilities_as_the_player_menu() {
        use PlayerUpscaleMode::*;
        let socket = PathBuf::from("mpv-saved-amd.sock");
        let args = build_mpv_args(&sample_req(AmdVideoSr), &socket);
        if available_upscale_modes().contains(&AmdVideoSr) {
            assert!(args.iter().any(|arg| arg == "--hwdec=auto-copy"));
        } else {
            assert_eq!(args, build_mpv_args(&sample_req(Anime4kQuality), &socket));
            assert!(matches!(
                amd_sr::Probe::new(effective_upscale_mode(AmdVideoSr)),
                amd_sr::Probe::Done
            ));
        }
    }

    #[test]
    fn legacy_quality_uses_anime4k_hq_without_changing_the_renderer() {
        let socket = PathBuf::from("/tmp/mpv-hq.sock");
        let hq = build_mpv_args(&sample_req(PlayerUpscaleMode::Anime4kQuality), &socket);
        assert_eq!(build_mpv_args(&sample_req(PlayerUpscaleMode::HighQuality), &socket), hq);
        assert!(hq.iter().any(|a| a == "--vo=gpu-next"));
        assert!(hq.iter().any(|a| a == "--gpu-api=vulkan"));
        assert!(hq.iter().any(|a| a == "--scale=ewa_lanczossharp"));
        assert!(hq.iter().any(|a| a == "--scale-antiring=0.6"));
        if anime4k_shaders_installed() {
            assert!(hq.iter().any(|a| a.contains("Anime4K_Restore_CNN_VL.glsl")));
        }

        let fast = build_mpv_args(
            &sample_req(PlayerUpscaleMode::Anime4kFast),
            &PathBuf::from("/tmp/mpv-a4k.sock"),
        );
        assert!(fast.iter().any(|a| a == "--vo=gpu-next"));
        if anime4k_shaders_installed() {
            assert!(fast.iter().any(|a| a.starts_with("--glsl-shaders=")));
        }
    }

    #[test]
    #[cfg(any(target_os = "linux", windows))]
    fn amd_video_sr_uses_copy_decoding_and_defers_filter_until_video_is_ready() {
        let mode = PlayerUpscaleMode::AmdVideoSr;
        assert_eq!(supported_mode(mode, &upscale_modes(false, true)), mode);
        assert_eq!(upscale_mode_label(mode), "AMD Video SR");
        assert!(shader_chain_for_mode(mode).is_none());
        for windows in [false, true] {
            let args = external::build_mpv_args_for_target(
                &sample_req(mode),
                &PathBuf::from("mpv-amd.sock"),
                None,
                false,
                &upscale_modes(windows, true),
            );
            assert!(args.iter().any(|arg| arg == "--hwdec=auto-copy"));
            assert!(!args.iter().any(|arg| arg.starts_with("--vf=")));
            assert!(!args.iter().any(|arg| arg.starts_with("--glsl-shaders=")));
        }
    }

    #[test]
    fn build_mpv_args_rtx_vsr_uses_d3d11vpp_on_windows_and_falls_back_on_unix() {
        let win_args = external::build_mpv_args_for_target(
            &sample_req(PlayerUpscaleMode::RtxVsr),
            &PathBuf::from("/tmp/mpv-rtx.sock"),
            None,
            false,
            &upscale_modes(true, false),
        );
        assert!(win_args.iter().any(|a| a == "--vo=gpu-next"));
        assert!(win_args.iter().any(|a| a == "--gpu-api=d3d11"));
        assert!(win_args.iter().any(|a| a == "--hwdec=d3d11va"));
        assert!(
            win_args
                .iter()
                .any(|a| a == &format!("--vf={RTX_VSR_VF}"))
        );
        assert!(!win_args.iter().any(|a| a == "--gpu-api=vulkan"));
        assert!(!win_args.iter().any(|a| a.starts_with("--glsl-shaders=")));

        let unix_args = external::build_mpv_args_for_target(
            &sample_req(PlayerUpscaleMode::RtxVsr),
            &PathBuf::from("/tmp/mpv-rtx-unix.sock"),
            None,
            false,
            &upscale_modes(false, false),
        );
        assert!(unix_args.iter().any(|a| a == "--gpu-api=vulkan"));
        assert!(!unix_args.iter().any(|a| a.starts_with("--vf=d3d11vpp")));
    }

    #[test]
    fn mpv_controller_updates_state_without_subscribers() {
        let mut ctrl = MpvController::new();
        assert!(matches!(ctrl.latest_state(), PlayerState::Idle));

        ctrl.state_tx.send_replace(PlayerState::Playing {
            title: SmolStr::new_static("Test"),
            episode: 1,
            position_sec: 45,
            position_ms: 45_000,
            duration_sec: 1400,
            buffered_sec: 60,
            buffering: false,
            volume: 80,
            muted: false,
            speed_x100: 125,
            upscale_mode: PlayerUpscaleMode::Off,
            in_opening: false,
            opening_end_sec: None,
            in_ending: false,
            ending_end_sec: None,
            is_offline: false,
        });
        assert!(matches!(
            ctrl.latest_state(),
            PlayerState::Playing {
                position_sec: 45,
                speed_x100: 125,
                ..
            }
        ));

        ctrl.stop();
        assert!(matches!(ctrl.latest_state(), PlayerState::Idle));
    }
}
