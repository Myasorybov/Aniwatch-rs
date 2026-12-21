use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use aniwatch_core::{CoreCommand, CoreHandle, HlsProxySession};
use aniwatch_store::StoredPlayerState;
use aniwatch_types::{EpisodeNumber, PlayerUpscaleMode, SkipSegment};
use parking_lot::Mutex as PlMutex;
use rust_glass::Waker;
use smol_str::SmolStr;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use super::amd_sr;
#[cfg(target_os = "linux")]
use super::egl_gl::{EglOffscreenContext, egl_get_proc_address};
use super::libmpv_ffi::{
    DecodedMpvEvent, DecodedMpvProperty, MPV_END_FILE_REASON_EOF, MPV_END_FILE_REASON_ERROR,
    MPV_FORMAT_DOUBLE, MPV_FORMAT_FLAG, MPV_FORMAT_INT64, MPV_RENDER_UPDATE_FRAME,
    MpvGlRenderer, MpvInstance, MpvSwRenderer, error_string,
};
use super::{
    MediaTrack, MediaTrackKind, MpvLaunchRequest, PlayerIpcCmd, PlayerState, RTX_VSR_VF,
    STREAM_USER_AGENT, VideoFrame, effective_upscale_mode, resolve_shader_chain, shader_cache_dir,
};

const MAX_RENDER_W: u32 = 1920;
const MAX_RENDER_H: u32 = 1080;
const UPSCALE_RENDER_W: u32 = 2560;
const UPSCALE_RENDER_H: u32 = 1440;

const PROP_TIME_POS: u64 = 1;
const PROP_DURATION: u64 = 2;
const PROP_PAUSE: u64 = 3;
const PROP_EOF: u64 = 4;
const PROP_BUFFERING: u64 = 5;
const PROP_CACHE_TIME: u64 = 6;
const PROP_VOLUME: u64 = 7;
const PROP_MUTE: u64 = 8;
const PROP_SPEED: u64 = 9;
const PROP_VIDEO_W: u64 = 10;
const PROP_VIDEO_H: u64 = 11;
const PROP_OUTPUT_W: u64 = 12;
const PROP_TRACK_COUNT: u64 = 13;

fn parse_track_list(json: &str) -> Vec<MediaTrack> {
    let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(json) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let kind = match item.get("type").and_then(serde_json::Value::as_str) {
            Some("audio") => MediaTrackKind::Audio,
            Some("sub") => MediaTrackKind::Sub,
            _ => continue,
        };
        let Some(id) = item.get("id").and_then(serde_json::Value::as_i64) else {
            continue;
        };
        let lang = item
            .get("lang")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(SmolStr::from);
        let title = item
            .get("title")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(SmolStr::from);
        let selected = item
            .get("selected")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        out.push(MediaTrack {
            id,
            kind,
            lang,
            title,
            selected,
        });
    }
    out
}

fn refresh_tracks(mpv: &MpvInstance, tracks_slot: &Arc<PlMutex<Vec<MediaTrack>>>) {
    if let Some(json) = mpv.get_property_string("track-list") {
        *tracks_slot.lock() = parse_track_list(&json);
    }
}

struct RenderSignal {
    dirty: Mutex<bool>,
    cv: Condvar,
    stop: AtomicBool,
    force_render: AtomicBool,
}

struct RenderDims {
    w: AtomicU32,
    h: AtomicU32,
}

impl RenderDims {
    fn update(&self, width: u32, height: u32, is_gpu: bool, mode: PlayerUpscaleMode) {
        if width == 0 || height == 0 {
            return;
        }
        let (w, h) = fit_video_dimensions_for_upscale(width, height, render_upscaled(is_gpu, mode));
        self.w.store(w, Ordering::Relaxed);
        self.h.store(h, Ordering::Relaxed);
    }
}

unsafe extern "C" fn on_render_update(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    // SAFETY: `cb_ctx` points to an `Arc<RenderSignal>` kept alive until callback is cleared.
    let sig = unsafe { &*cb_ctx.cast::<RenderSignal>() };
    if let Ok(mut guard) = sig.dirty.lock() {
        *guard = true;
        sig.cv.notify_one();
    }
}

fn wake_ui(waker: &PlMutex<Option<Waker>>) {
    if let Some(wk) = waker.lock().as_ref() {
        wk.wake();
    }
}

fn wake_render(signal: &RenderSignal, force_frame: bool) {
    if force_frame {
        signal.force_render.store(true, Ordering::Release);
    }
    if let Ok(mut guard) = signal.dirty.lock() {
        *guard = true;
        signal.cv.notify_one();
    }
}

fn render_upscaled(is_gpu: bool, mode: PlayerUpscaleMode) -> bool {
    // AMF processes video before both the OpenGL and software renderers.
    mode == PlayerUpscaleMode::AmdVideoSr || (is_gpu && mode != PlayerUpscaleMode::Off)
}

fn apply_embedded_upscale_mode(
    mpv: &MpvInstance,
    mode: PlayerUpscaleMode,
    is_gpu: bool,
) -> Result<(), String> {
    let mode = effective_upscale_mode(mode);
    if is_gpu {
        if mode == PlayerUpscaleMode::RtxVsr {
            let _ = mpv.command(&["change-list", "glsl-shaders", "clr", ""]);
            let _ = mpv.command(&["set", "dscale", "mitchell"]);
            let _ = mpv.command(&["set", "deband", "yes"]);
            if let Err(err) = mpv.command(&["vf", "set", RTX_VSR_VF]) {
                tracing::warn!(error = %err, "d3d11vpp RTX VSR filter failed; clearing vf");
                let _ = mpv.command(&["vf", "clr", ""]);
                return Err(err);
            }
            return Ok(());
        }

        let _ = mpv.command(&["vf", "clr", ""]);
        for (name, value) in super::scale_properties(mode) {
            let _ = mpv.command(&["set", name, value]);
        }
        if let Some(chain) = resolve_shader_chain(mode) {
            mpv.command(&["change-list", "glsl-shaders", "set", &chain])?;
        } else {
            let _ = mpv.command(&["change-list", "glsl-shaders", "clr", ""]);
        }
        Ok(())
    } else {
        let (fast, scaler, vf) = match mode {
            PlayerUpscaleMode::Off => ("yes", "bilinear", None),
            PlayerUpscaleMode::Anime4kFast => ("no", "lanczos", Some("lavfi=[unsharp=5:5:0.75:5:5:0.0]")),
            PlayerUpscaleMode::HighQuality | PlayerUpscaleMode::Anime4kQuality => {
                ("no", "spline", Some("lavfi=[unsharp=5:5:1.1:5:5:0.0]"))
            }
            PlayerUpscaleMode::Anime4kDenoise => (
                "no",
                "spline",
                Some("lavfi=[hqdn3d=2:2:4:4,unsharp=5:5:0.8:5:5:0.0]"),
            ),
            PlayerUpscaleMode::RtxVsr => ("no", "lanczos", Some(RTX_VSR_VF)),
            PlayerUpscaleMode::AmdVideoSr => ("no", "lanczos", None),
        };
        let _ = mpv.command(&["set", "sws-fast", fast]);
        let _ = mpv.command(&["set", "sws-scaler", scaler]);
        match vf {
            Some(filter) => {
                if let Err(err) = mpv.command(&["vf", "set", filter]) {
                    let _ = mpv.command(&["vf", "clr", ""]);
                    return Err(err);
                }
            }
            None => {
                let _ = mpv.command(&["vf", "clr", ""]);
            }
        }
        Ok(())
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[must_use]
pub fn fit_video_dimensions(src_w: u32, src_h: u32) -> (u32, u32) {
    fit_video_dimensions_for_upscale(src_w, src_h, false)
}

#[must_use]
pub fn fit_video_dimensions_for_upscale(
    src_w: u32,
    src_h: u32,
    upscale_active: bool,
) -> (u32, u32) {
    let (max_w, max_h) = if upscale_active {
        (UPSCALE_RENDER_W, UPSCALE_RENDER_H)
    } else {
        (MAX_RENDER_W, MAX_RENDER_H)
    };
    if src_w == 0 || src_h == 0 {
        return (max_w, max_h);
    }
    let fit_scale =
        (f64::from(max_w) / f64::from(src_w)).min(f64::from(max_h) / f64::from(src_h));
    let scale = if upscale_active {
        fit_scale
    } else {
        fit_scale.min(1.0)
    };
    let raw_w = (f64::from(src_w) * scale).round() as u32;
    let raw_h = (f64::from(src_h) * scale).round() as u32;
    let w = ((raw_w.max(16) + 8) / 16 * 16).clamp(16, max_w);
    let h = ((raw_h.max(16) + 8) / 16 * 16).clamp(16, max_h);
    (w, h)
}

enum ActiveRenderer {
    #[cfg(target_os = "linux")]
    Gpu {
        gl: MpvGlRenderer,
        egl: EglOffscreenContext,
    },
    Sw(MpvSwRenderer),
}

impl ActiveRenderer {
    fn create(mpv: &MpvInstance) -> Result<(Self, bool), String> {
        #[cfg(target_os = "linux")]
        {
            match EglOffscreenContext::new() {
                Ok(egl) => match mpv.create_gl_renderer(Some(egl_get_proc_address), std::ptr::null_mut()) {
                    Ok(gl) => {
                        tracing::info!("embedded libmpv initialized with GPU OpenGL + EGL FBO");
                        return Ok((Self::Gpu { gl, egl }, true));
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "GPU OpenGL renderer init failed, falling back to SW");
                        drop(egl);
                    }
                },
                Err(err) => {
                    tracing::warn!(error = %err, "EGL offscreen init failed, falling back to SW");
                }
            }
        }
        let sw = mpv.create_sw_renderer()?;
        tracing::info!("embedded libmpv initialized with CPU SW renderer");
        Ok((Self::Sw(sw), false))
    }

    fn set_update_callback(&self, cb: super::libmpv_ffi::MpvRenderUpdateFn, ctx: *mut c_void) {
        match self {
            #[cfg(target_os = "linux")]
            Self::Gpu { gl, .. } => gl.set_update_callback(cb, ctx),
            Self::Sw(sw) => sw.set_update_callback(cb, ctx),
        }
    }

    fn update(&self) -> u64 {
        match self {
            #[cfg(target_os = "linux")]
            Self::Gpu { gl, .. } => gl.update(),
            Self::Sw(sw) => sw.update(),
        }
    }

    fn render_rgba(&mut self, w: u32, h: u32, buf: &mut [u8]) -> Result<(), String> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Gpu { gl, egl } => {
                let fbo = egl.ensure_fbo(w, h)?;
                gl.render_fbo(fbo, w, h, false)?;
                egl.readback_rgba(w, h, buf);
                Ok(())
            }
            Self::Sw(sw) => {
                sw.render_sw_rgba(w, h, buf)?;
                for px in buf.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
                Ok(())
            }
        }
    }
}

struct AliveGuard(Arc<AtomicBool>);

impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_embedded_session(
    mut req: MpvLaunchRequest,
    core: &CoreHandle,
    mut hls_session: Option<HlsProxySession>,
    state_tx: &watch::Sender<PlayerState>,
    frame_slot: &Arc<PlMutex<Option<VideoFrame>>>,
    frame_pool: &Arc<PlMutex<Vec<Vec<u8>>>>,
    tracks_slot: &Arc<PlMutex<Vec<MediaTrack>>>,
    waker: &Arc<PlMutex<Option<Waker>>>,
    mut ipc_rx: mpsc::UnboundedReceiver<PlayerIpcCmd>,
    cancel: &CancellationToken,
    embedded_alive: Arc<AtomicBool>,
) {
    let _alive_guard = AliveGuard(embedded_alive);
    let is_proxied = hls_session.is_some();
    let prefs = core.get_player_state_prefs().unwrap_or_default();
    let adv_prefs = core.get_player_advanced_prefs().unwrap_or_default();
    let init_vol = if adv_prefs.remember_volume {
        prefs.volume.min(100)
    } else {
        100
    };
    let init_muted = adv_prefs.remember_volume && prefs.muted;
    let init_speed = if adv_prefs.remember_speed {
        prefs.speed_x100.clamp(25, 300)
    } else {
        100
    };

    let mpv = match MpvInstance::create() {
        Ok(m) => Arc::new(m),
        Err(err) => {
            tracing::warn!(error = %err, "embedded mpv create failed");
            if !cancel.is_cancelled() {
                state_tx.send_replace(PlayerState::Error(SmolStr::from(err)));
                wake_ui(waker);
            }
            return;
        }
    };

    let init_res = (|| -> Result<(), String> {
        mpv.set_option("vo", "libmpv")?;
        #[cfg(windows)]
        let hwdec_opt = if effective_upscale_mode(req.upscale_mode) == PlayerUpscaleMode::RtxVsr {
            "d3d11va-copy"
        } else {
            "auto-copy"
        };
        #[cfg(not(windows))]
        let hwdec_opt = "auto-copy";
        mpv.set_option("hwdec", hwdec_opt)?;
        mpv.set_option("keep-open", "yes")?;
        mpv.set_option("idle", "yes")?;
        mpv.set_option("osc", "no")?;
        mpv.set_option("osd-bar", "no")?;
        mpv.set_option("input-default-bindings", "no")?;
        mpv.set_option("input-vo-keyboard", "no")?;
        mpv.set_option("ytdl", "no")?;
        mpv.set_option("cache", "yes")?;
        mpv.set_option("demuxer-max-bytes", "64MiB")?;
        mpv.set_option("demuxer-max-back-bytes", "32MiB")?;
        let _ = mpv.set_option("demuxer-readahead-secs", "30");
        let _ = mpv.set_option("cache-pause-initial", "no");
        let _ = mpv.set_option("cache-pause-wait", "0.5");
        let _ = mpv.set_option("gpu-shader-cache", "yes");
        if let Some(cache_dir) = shader_cache_dir() {
            let _ = mpv.set_option("gpu-shader-cache-dir", &cache_dir.to_string_lossy());
        }
        mpv.set_option("audio-client-name", "Aniwatch")?;
        mpv.set_option("force-media-title", req.title.as_str())?;
        mpv.set_option("volume", &init_vol.to_string())?;
        mpv.set_option("mute", if init_muted { "yes" } else { "no" })?;
        mpv.set_option("speed", &format!("{:.2}", f64::from(init_speed) / 100.0))?;
        let _ = mpv.set_option(
            "sub-scale",
            &format!("{:.2}", f64::from(adv_prefs.sub_scale_pct.clamp(50, 200)) / 100.0),
        );
        let _ = mpv.set_option("sub-pos", &adv_prefs.sub_pos.clamp(50, 100).to_string());
        let _ = mpv.set_option(
            "sub-delay",
            &format!("{:.3}", f64::from(adv_prefs.sub_delay_ms) / 1000.0),
        );
        if adv_prefs.audio_normalize {
            let _ = mpv.set_option("af", "dynaudnorm");
        }
        if req.resume_sec > 0 {
            mpv.set_option("start", &req.resume_sec.to_string())?;
        }
        if !req.source.is_local() {
            // Avoid FFmpeg HLS demuxer blocking synchronously on seg[n+1] during open/seek.
            let _ = mpv.set_option(
                "demuxer-lavf-o",
                "http_multiple=0,http_persistent=1,seg_max_retry=3",
            );
            let _ = mpv.set_option("demuxer-lavf-probesize", "1048576");
            let _ = mpv.set_option("demuxer-lavf-analyzeduration", "1");
            mpv.set_option("network-timeout", "15")?;
            if !is_proxied {
                mpv.set_option("user-agent", STREAM_USER_AGENT)?;
                let _ = mpv.set_option("curl-http-version", "2");
                let _ = mpv.set_option(
                    "stream-lavf-o",
                    "reconnect=1,reconnect_streamed=1,reconnect_on_network_error=1,reconnect_delay_max=5",
                );
                if let Ok(proxy) = core.get_proxy_config() {
                    if matches!(
                        proxy.mode,
                        aniwatch_store::StoredProxyMode::Http
                            | aniwatch_store::StoredProxyMode::Socks5
                    ) && !proxy.url.is_empty()
                    {
                        mpv.set_option("http-proxy", proxy.url.as_str())?;
                    }
                }
                if let Some(referer) = &req.referer {
                    if !referer.is_empty() {
                        mpv.set_option("referrer", referer)?;
                    }
                }
            }
        }
        mpv.initialize()?;
        mpv.observe(PROP_TIME_POS, "time-pos", MPV_FORMAT_DOUBLE)?;
        mpv.observe(PROP_DURATION, "duration", MPV_FORMAT_DOUBLE)?;
        mpv.observe(PROP_PAUSE, "pause", MPV_FORMAT_FLAG)?;
        mpv.observe(PROP_EOF, "eof-reached", MPV_FORMAT_FLAG)?;
        mpv.observe(PROP_BUFFERING, "paused-for-cache", MPV_FORMAT_FLAG)?;
        mpv.observe(PROP_CACHE_TIME, "demuxer-cache-time", MPV_FORMAT_DOUBLE)?;
        mpv.observe(PROP_VOLUME, "volume", MPV_FORMAT_DOUBLE)?;
        mpv.observe(PROP_MUTE, "mute", MPV_FORMAT_FLAG)?;
        mpv.observe(PROP_SPEED, "speed", MPV_FORMAT_DOUBLE)?;
        mpv.observe(PROP_VIDEO_W, "video-params/w", MPV_FORMAT_INT64)?;
        mpv.observe(PROP_VIDEO_H, "video-params/h", MPV_FORMAT_INT64)?;
        mpv.observe(PROP_OUTPUT_W, "video-out-params/w", MPV_FORMAT_INT64)?;
        mpv.observe(PROP_TRACK_COUNT, "track-list/count", MPV_FORMAT_INT64)?;
        Ok(())
    })();

    if let Err(err) = init_res {
        tracing::warn!(error = %err, "embedded mpv init failed");
        if !cancel.is_cancelled() {
            state_tx.send_replace(PlayerState::Error(SmolStr::from(err)));
            wake_ui(waker);
        }
        return;
    }

    let signal = Arc::new(RenderSignal {
        dirty: Mutex::new(true),
        cv: Condvar::new(),
        stop: AtomicBool::new(false),
        force_render: AtomicBool::new(false),
    });
    let dims = Arc::new(RenderDims {
        w: AtomicU32::new(MAX_RENDER_W),
        h: AtomicU32::new(MAX_RENDER_H),
    });

    let (init_tx, init_rx) = std::sync::mpsc::sync_channel::<Result<bool, String>>(1);
    let render_mpv = Arc::clone(&mpv);
    let render_signal = Arc::clone(&signal);
    let render_dims = Arc::clone(&dims);
    let render_frames = Arc::clone(frame_slot);
    let render_pool = Arc::clone(frame_pool);
    let render_waker = Arc::clone(waker);
    let render_cancel = cancel.clone();
    let render_join = std::thread::Builder::new()
        .name("aniwatch-mpv-render".to_owned())
        .spawn(move || {
            let (mut renderer, _is_gpu) = match ActiveRenderer::create(&render_mpv) {
                Ok(pair) => {
                    let _ = init_tx.send(Ok(pair.1));
                    pair
                }
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                    return;
                }
            };

            let sig_ptr = Arc::as_ptr(&render_signal).cast_mut().cast::<c_void>();
            renderer.set_update_callback(Some(on_render_update), sig_ptr);

            loop {
                if render_signal.stop.load(Ordering::Acquire) {
                    break;
                }
                {
                    let Ok(mut dirty) = render_signal.dirty.lock() else {
                        break;
                    };
                    while !*dirty && !render_signal.stop.load(Ordering::Acquire) {
                        let (guard, _) = render_signal
                            .cv
                            .wait_timeout(dirty, Duration::from_millis(50))
                            .unwrap_or_else(|e| e.into_inner());
                        dirty = guard;
                    }
                    if render_signal.stop.load(Ordering::Acquire) {
                        break;
                    }
                    *dirty = false;
                }

                let flags = renderer.update();
                let forced = render_signal.force_render.swap(false, Ordering::AcqRel);
                if (flags & MPV_RENDER_UPDATE_FRAME) != 0 || forced {
                    let w = render_dims.w.load(Ordering::Relaxed);
                    let h = render_dims.h.load(Ordering::Relaxed);
                    let Some(byte_len) = (w as usize)
                        .checked_mul(h as usize)
                        .and_then(|px| px.checked_mul(4))
                    else {
                        continue;
                    };
                    let mut buf = render_pool.lock().pop().unwrap_or_default();
                    if buf.len() != byte_len {
                        buf.resize(byte_len, 0);
                    }
                    if renderer.render_rgba(w, h, &mut buf).is_ok()
                        && !render_cancel.is_cancelled()
                    {
                        if let Some(prev) = render_frames.lock().replace(VideoFrame {
                            width: w,
                            height: h,
                            rgba: buf,
                        }) {
                            let mut pool = render_pool.lock();
                            if pool.len() < 3 {
                                pool.push(prev.rgba);
                            }
                        }
                        if let Some(wk) = render_waker.lock().as_ref() {
                            wk.wake();
                        }
                    } else {
                        let mut pool = render_pool.lock();
                        if pool.len() < 3 {
                            pool.push(buf);
                        }
                    }
                }
            }

            // Explicit drop order: MpvGlRenderer frees before EglOffscreenContext drops.
            drop(renderer);
        })
        .ok();

    let is_gpu = match init_rx.recv() {
        Ok(Ok(gpu)) => gpu,
        Ok(Err(err)) => {
            signal.stop.store(true, Ordering::Release);
            signal.cv.notify_all();
            if let Some(handle) = render_join {
                let _ = handle.join();
            }
            tracing::warn!(error = %err, "embedded mpv render init failed");
            if !cancel.is_cancelled() {
                state_tx.send_replace(PlayerState::Error(SmolStr::from(err)));
                wake_ui(waker);
            }
            return;
        }
        Err(_) => {
            tracing::warn!("embedded mpv render thread exited");
            if !cancel.is_cancelled() {
                state_tx.send_replace(PlayerState::Error(SmolStr::new("render thread exited")));
                wake_ui(waker);
            }
            return;
        }
    };

    let mut current_upscale = effective_upscale_mode(req.upscale_mode);
    if render_upscaled(is_gpu, current_upscale) {
        dims.w.store(UPSCALE_RENDER_W, Ordering::Relaxed);
        dims.h.store(UPSCALE_RENDER_H, Ordering::Relaxed);
    }

    if let Err(err) = apply_embedded_upscale_mode(&mpv, current_upscale, is_gpu) {
        tracing::warn!(error = %err, "initial upscale mode apply failed");
    }

    let source_arg = hls_session
        .as_ref()
        .map(|s| s.local_url().to_owned())
        .unwrap_or_else(|| req.source.as_mpv_arg());
    if let Err(err) = mpv.command(&["loadfile", &source_arg, "replace"]) {
        signal.stop.store(true, Ordering::Release);
        signal.cv.notify_all();
        if let Some(handle) = render_join {
            let _ = handle.join();
        }
        if !cancel.is_cancelled() {
            *frame_slot.lock() = None;
            tracing::warn!(error = %err, source = %source_arg, "embedded mpv loadfile failed");
            state_tx.send_replace(PlayerState::Error(SmolStr::from(err)));
            wake_ui(waker);
        }
        return;
    }

    let mut episode_num = EpisodeNumber::try_from(req.episode).ok();
    let mut position_sec: u32 = req.resume_sec;
    let mut position_ms: u64 = u64::from(req.resume_sec) * 1000;
    let mut duration_sec: u32 = 0;
    let mut buffered_sec: u32 = 0;
    let mut paused = false;
    let mut buffering = false;
    let mut volume: u8 = init_vol;
    let mut muted = init_muted;
    let mut speed_x100: u16 = init_speed;
    let mut persisted_prefs = StoredPlayerState {
        volume: init_vol,
        muted: init_muted,
        speed_x100: init_speed,
    };
    let mut last_pref_save = Instant::now();
    let mut video_w: u32 = 0;
    let mut video_h: u32 = 0;
    let mut op_skipped = false;
    let mut active_opening_skip: Option<SkipSegment> = req
        .opening_skip
        .and_then(|(s, e)| SkipSegment::new(u32::from(s), u32::from(e)));
    let mut active_ending_skip: Option<SkipSegment> = None;
    let mut file_loaded = false;
    let mut finished_emitted = false;
    let mut last_save = Instant::now();
    let mut save_position_needed = false;
    let mut amd_probe = amd_sr::Probe::new(current_upscale);
    let mut output_w = 0;
    let mut last_emit = Instant::now();

    loop {
        if cancel.is_cancelled() {
            let _ = mpv.command(&["quit"]);
            break;
        }

        let mut force_emit = false;
        let mut pending_seek_to: Option<u32> = None;
        let mut pending_seek_ms: Option<u64> = None;
        let mut pending_seek_rel: i32 = 0;
        let mut pending_volume: Option<u8> = None;

        while let Ok(cmd) = ipc_rx.try_recv() {
            match cmd {
                PlayerIpcCmd::LoadMedia {
                    req: next_req,
                    hls_session: next_hls,
                } => {
                    if duration_sec > 0 && position_sec > 0 && !finished_emitted {
                        if let Some(ep) = episode_num {
                            core.dispatch(CoreCommand::SaveWatchPosition {
                                media_id: req.media_id,
                                episode: ep,
                                position_sec,
                                duration_sec,
                            });
                        }
                    }
                    hls_session = next_hls;
                    req = *next_req;
                    episode_num = EpisodeNumber::try_from(req.episode).ok();
                    position_sec = req.resume_sec;
                    position_ms = u64::from(req.resume_sec) * 1000;
                    duration_sec = 0;
                    buffered_sec = 0;
                    paused = false;
                    buffering = true;
                    file_loaded = false;
                    finished_emitted = false;
                    op_skipped = false;
                    active_opening_skip = req
                        .opening_skip
                        .and_then(|(s, e)| SkipSegment::new(u32::from(s), u32::from(e)));
                    active_ending_skip = None;
                    tracks_slot.lock().clear();

                    let next_upscale = effective_upscale_mode(req.upscale_mode);
                    if next_upscale != current_upscale {
                        current_upscale = next_upscale;
                        amd_probe = amd_sr::Probe::new(current_upscale);
                        let _ = apply_embedded_upscale_mode(&mpv, current_upscale, is_gpu);
                        dims.update(video_w, video_h, is_gpu, current_upscale);
                    }
                    let _ = mpv.set_option("force-media-title", req.title.as_str());
                    let start_val = if req.resume_sec > 0 {
                        req.resume_sec.to_string()
                    } else {
                        "0".to_owned()
                    };
                    let _ = mpv.set_option("start", &start_val);
                    if !req.source.is_local() && hls_session.is_none() {
                        let ref_val = req.referer.as_deref().unwrap_or("");
                        let _ = mpv.set_option("referrer", ref_val);
                    } else {
                        let _ = mpv.set_option("referrer", "");
                    }
                    let _ = mpv.set_flag_async("pause", false);

                    let next_source_arg = hls_session
                        .as_ref()
                        .map(|s| s.local_url().to_owned())
                        .unwrap_or_else(|| req.source.as_mpv_arg());
                    if let Err(err) = mpv.command(&["loadfile", &next_source_arg, "replace"]) {
                        tracing::warn!(error = %err, source = %next_source_arg, "embedded mpv loadfile replace failed");
                        if !cancel.is_cancelled() {
                            state_tx.send_replace(PlayerState::Error(SmolStr::from(err)));
                            wake_ui(waker);
                        }
                    }
                    last_save = Instant::now();
                    force_emit = false;
                }
                PlayerIpcCmd::TogglePause => {
                    paused = !paused;
                    if let Err(err) = mpv.set_flag_async("pause", paused) {
                        tracing::warn!(error = %err, paused, "failed to toggle pause");
                    }
                    save_position_needed = true;
                    wake_render(&signal, true);
                    force_emit = true;
                }
                PlayerIpcCmd::SetPaused(next_paused) => {
                    paused = next_paused;
                    if let Err(err) = mpv.set_flag_async("pause", paused) {
                        tracing::warn!(error = %err, paused, "failed to set pause");
                    }
                    save_position_needed = true;
                    wake_render(&signal, true);
                    force_emit = true;
                }
                PlayerIpcCmd::SeekTo(sec) => {
                    pending_seek_to = Some(sec);
                    pending_seek_ms = None;
                    pending_seek_rel = 0;
                    save_position_needed = true;
                }
                PlayerIpcCmd::SeekToMs(ms) => {
                    pending_seek_ms = Some(ms);
                    pending_seek_to = None;
                    pending_seek_rel = 0;
                    save_position_needed = true;
                }
                PlayerIpcCmd::SeekRelative(delta) => {
                    pending_seek_rel = pending_seek_rel.saturating_add(delta);
                    save_position_needed = true;
                }
                PlayerIpcCmd::SetVolume(vol) => {
                    pending_volume = Some(vol);
                }
                PlayerIpcCmd::ToggleMute => {
                    muted = !muted;
                    if let Err(err) = mpv.set_flag_async("mute", muted) {
                        tracing::warn!(error = %err, muted, "failed to toggle mute");
                    }
                    persisted_prefs.muted = muted;
                    let _ = core.save_player_state_prefs(persisted_prefs);
                    last_pref_save = Instant::now();
                    force_emit = true;
                }
                PlayerIpcCmd::SetSpeed(s_x100) => {
                    let clamped = s_x100.clamp(25, 300);
                    speed_x100 = clamped;
                    if let Err(err) = mpv.set_double_async("speed", f64::from(clamped) / 100.0) {
                        tracing::warn!(error = %err, speed_x100 = clamped, "failed to set speed");
                    }
                    persisted_prefs.speed_x100 = clamped;
                    let _ = core.save_player_state_prefs(persisted_prefs);
                    last_pref_save = Instant::now();
                    force_emit = true;
                }
                PlayerIpcCmd::SetEphemeralSpeed(s_x100) => {
                    let clamped = s_x100.clamp(25, 300);
                    speed_x100 = clamped;
                    if let Err(err) = mpv.set_double_async("speed", f64::from(clamped) / 100.0) {
                        tracing::warn!(error = %err, speed_x100 = clamped, "failed to set ephemeral speed");
                    }
                    force_emit = true;
                }
                PlayerIpcCmd::SetUpscaleMode(mode) => {
                    let effective = effective_upscale_mode(mode);
                    current_upscale = effective;
                    amd_probe = amd_sr::Probe::new(effective);
                    if let Err(err) = apply_embedded_upscale_mode(&mpv, effective, is_gpu) {
                        tracing::warn!(error = %err, ?effective, "failed to switch upscale mode");
                    }
                    dims.update(video_w, video_h, is_gpu, current_upscale);
                    wake_render(&signal, true);
                    force_emit = true;
                }
                PlayerIpcCmd::SetSkipTimes { opening, ending } => {
                    if opening.is_some() {
                        active_opening_skip = opening;
                    }
                    if ending.is_some() {
                        active_ending_skip = ending;
                    }
                    force_emit = true;
                }
                PlayerIpcCmd::SetAudioTrack(id) => {
                    let id_s = id.to_string();
                    if let Err(err) = mpv.command_async(&["set", "aid", &id_s]) {
                        tracing::warn!(error = %err, id, "failed to set audio track");
                    }
                    {
                        let mut list = tracks_slot.lock();
                        for t in list.iter_mut() {
                            if t.kind == MediaTrackKind::Audio {
                                t.selected = t.id == id;
                            }
                        }
                    }
                    force_emit = true;
                }
                PlayerIpcCmd::SetSubTrack(maybe_id) => {
                    let val = maybe_id.map_or_else(|| "no".to_owned(), |id| id.to_string());
                    if let Err(err) = mpv.command_async(&["set", "sid", &val]) {
                        tracing::warn!(error = %err, ?maybe_id, "failed to set sub track");
                    }
                    {
                        let mut list = tracks_slot.lock();
                        for t in list.iter_mut() {
                            if t.kind == MediaTrackKind::Sub {
                                t.selected = maybe_id == Some(t.id);
                            }
                        }
                    }
                    force_emit = true;
                }
                PlayerIpcCmd::SetSubScale(pct) => {
                    let val = format!("{:.2}", f64::from(pct.clamp(50, 200)) / 100.0);
                    let _ = mpv.command_async(&["set", "sub-scale", &val]);
                }
                PlayerIpcCmd::SetSubPos(pos) => {
                    let val = pos.clamp(50, 100).to_string();
                    let _ = mpv.command_async(&["set", "sub-pos", &val]);
                }
                PlayerIpcCmd::SetSubDelayMs(ms) => {
                    let val = format!("{:.3}", f64::from(ms) / 1000.0);
                    let _ = mpv.command_async(&["set", "sub-delay", &val]);
                }
                PlayerIpcCmd::SetAudioNormalize(on) => {
                    let val = if on { "dynaudnorm" } else { "" };
                    let _ = mpv.command_async(&["set", "af", val]);
                }
            }
        }

        if let Some(sec) = pending_seek_to {
            let target = if duration_sec > 0 {
                sec.min(duration_sec)
            } else {
                sec
            };
            let target_str = target.to_string();
            if let Err(err) = mpv.command_async(&["seek", &target_str, "absolute"]) {
                tracing::warn!(error = %err, target, "failed to seek_to");
            }
            position_sec = target;
            position_ms = u64::from(target) * 1000;
            wake_render(&signal, true);
            force_emit = true;
        }
        if let Some(ms) = pending_seek_ms {
            let max_ms = if duration_sec > 0 {
                u64::from(duration_sec) * 1000
            } else {
                ms
            };
            let target_ms = ms.min(max_ms);
            let target_str = format!("{:.3}", target_ms as f64 / 1000.0);
            if let Err(err) = mpv.command_async(&["seek", &target_str, "absolute", "exact"]) {
                tracing::warn!(error = %err, target_ms, "failed to seek_to_ms");
            }
            position_ms = target_ms;
            position_sec = (target_ms / 1000) as u32;
            wake_render(&signal, true);
            force_emit = true;
        }
        if pending_seek_rel != 0 {
            let delta_str = pending_seek_rel.to_string();
            if let Err(err) = mpv.command_async(&["seek", &delta_str, "relative"]) {
                tracing::warn!(error = %err, delta = pending_seek_rel, "failed to seek_relative");
            }
            let max_pos = i64::from(duration_sec.max(position_sec));
            position_sec = (i64::from(position_sec) + i64::from(pending_seek_rel))
                .clamp(0, max_pos) as u32;
            position_ms = u64::from(position_sec) * 1000;
            wake_render(&signal, true);
            force_emit = true;
        }
        if let Some(vol) = pending_volume {
            let clamped = vol.min(100);
            volume = clamped;
            if let Err(err) = mpv.set_double_async("volume", f64::from(clamped)) {
                tracing::warn!(error = %err, volume = clamped, "failed to set volume");
            }
            if muted && clamped > 0 {
                muted = false;
                if let Err(err) = mpv.set_flag_async("mute", false) {
                    tracing::warn!(error = %err, "failed to unmute on volume change");
                }
            }
            force_emit = true;
        }

        let mut dirty_state = force_emit;
        let mut should_exit = false;
        for step in 0..64 {
            match mpv.wait_event(if step == 0 { 0.01 } else { 0.0 }) {
                DecodedMpvEvent::None => break,
                DecodedMpvEvent::Shutdown => {
                    should_exit = true;
                    break;
                }
                DecodedMpvEvent::FileLoaded => {
                    file_loaded = true;
                    refresh_tracks(&mpv, tracks_slot);
                    dirty_state = true;
                }
                DecodedMpvEvent::EndFile { reason, error } => {
                    if reason == MPV_END_FILE_REASON_EOF {
                        if file_loaded && !finished_emitted {
                            finished_emitted = true;
                            if duration_sec > 0 {
                                if let Some(ep) = episode_num {
                                    core.dispatch(CoreCommand::SaveWatchPosition {
                                        media_id: req.media_id,
                                        episode: ep,
                                        position_sec: duration_sec,
                                        duration_sec,
                                    });
                                }
                            }
                            if !cancel.is_cancelled() {
                                state_tx.send_replace(PlayerState::Finished {
                                    media_id: req.media_id,
                                    episode: req.episode,
                                });
                                wake_ui(waker);
                            }
                        }
                    } else if reason == MPV_END_FILE_REASON_ERROR {
                        let msg = error_string(error);
                        tracing::warn!(error = %msg, "embedded mpv playback error");
                        if !cancel.is_cancelled() {
                            state_tx.send_replace(PlayerState::Error(SmolStr::from(msg)));
                            wake_ui(waker);
                        }
                    }
                }
                DecodedMpvEvent::PropertyChange {
                    reply_userdata,
                    value,
                } => match (reply_userdata, value) {
                    (PROP_TIME_POS, DecodedMpvProperty::Double(val)) => {
                        let clamped = val.max(0.0);
                        position_sec = clamped as u32;
                        position_ms = (clamped * 1000.0).round() as u64;
                        if val > 0.0 {
                            file_loaded = true;
                        }
                    }
                    (PROP_DURATION, DecodedMpvProperty::Double(val)) => {
                        let next_dur = val.max(0.0) as u32;
                        if duration_sec == 0 && next_dur > 0 {
                            save_position_needed = true;
                        }
                        duration_sec = next_dur;
                        if val > 0.0 {
                            file_loaded = true;
                        }
                        dirty_state = true;
                    }
                    (PROP_PAUSE, DecodedMpvProperty::Flag(val)) => {
                        if paused != val {
                            save_position_needed = true;
                        }
                        paused = val;
                        dirty_state = true;
                    }
                    (PROP_EOF, DecodedMpvProperty::Flag(val)) => {
                        if val && file_loaded && !finished_emitted {
                            finished_emitted = true;
                            if duration_sec > 0 {
                                if let Some(ep) = episode_num {
                                    core.dispatch(CoreCommand::SaveWatchPosition {
                                        media_id: req.media_id,
                                        episode: ep,
                                        position_sec: duration_sec,
                                        duration_sec,
                                    });
                                }
                            }
                            if !cancel.is_cancelled() {
                                state_tx.send_replace(PlayerState::Finished {
                                    media_id: req.media_id,
                                    episode: req.episode,
                                });
                                wake_ui(waker);
                            }
                        }
                    }
                    (PROP_BUFFERING, DecodedMpvProperty::Flag(val)) => {
                        buffering = val;
                        dirty_state = true;
                    }
                    (PROP_CACHE_TIME, DecodedMpvProperty::Double(val)) => {
                        // `demuxer-cache-time` is already the absolute buffered end timestamp.
                        buffered_sec = (val.max(0.0) as u32).max(position_sec);
                    }
                    (PROP_VOLUME, DecodedMpvProperty::Double(val)) => {
                        volume = (val.round() as u8).min(100);
                        dirty_state = true;
                    }
                    (PROP_MUTE, DecodedMpvProperty::Flag(val)) => {
                        muted = val;
                        dirty_state = true;
                    }
                    (PROP_SPEED, DecodedMpvProperty::Double(val)) => {
                        speed_x100 = ((val * 100.0).round() as u16).clamp(25, 300);
                        dirty_state = true;
                    }
                    (PROP_OUTPUT_W, DecodedMpvProperty::Int64(val)) => {
                        output_w = u32::try_from(val).unwrap_or_default();
                    }
                    (PROP_TRACK_COUNT, DecodedMpvProperty::Int64(_)) if file_loaded => {
                        refresh_tracks(&mpv, tracks_slot);
                        dirty_state = true;
                    }
                    (PROP_VIDEO_W, DecodedMpvProperty::Int64(val)) if val > 0 => {
                        video_w = u32::try_from(val).unwrap_or(MAX_RENDER_W);
                        dims.update(video_w, video_h, is_gpu, current_upscale);
                    }
                    (PROP_VIDEO_H, DecodedMpvProperty::Int64(val)) if val > 0 => {
                        video_h = u32::try_from(val).unwrap_or(MAX_RENDER_H);
                        dims.update(video_w, video_h, is_gpu, current_upscale);
                    }
                    _ => {}
                },
                DecodedMpvEvent::Other(_) => {}
            }
        }
        if should_exit {
            break;
        }

        if let Some(action) = amd_probe.poll(video_w, output_w, paused || buffering, Instant::now()) {
            if action == amd_sr::Action::Disable
                || mpv.command(&["vf", "set", amd_sr::FILTER]).is_err()
            {
                tracing::warn!("AMD Video SR did not upscale the video, disabling for this session");
                amd_probe = amd_sr::Probe::Done;
                current_upscale = PlayerUpscaleMode::Off;
                let _ = apply_embedded_upscale_mode(&mpv, current_upscale, is_gpu);
                dims.update(video_w, video_h, is_gpu, current_upscale);
                wake_render(&signal, true);
                dirty_state = true;
            }
        }

        if duration_sec > 0
            && (save_position_needed || last_save.elapsed() >= Duration::from_secs(3))
        {
            save_position_needed = false;
            last_save = Instant::now();
            if let Some(ep) = episode_num {
                core.dispatch(CoreCommand::SaveWatchPosition {
                    media_id: req.media_id,
                    episode: ep,
                    position_sec,
                    duration_sec,
                });
            }
        }

        let mut in_opening = false;
        let mut opening_end_sec = None;
        if let Some(op) = active_opening_skip {
            opening_end_sec = Some(u16::try_from(op.end_sec).unwrap_or(u16::MAX));
            if op.contains(position_sec) {
                if req.auto_skip_opening && !op_skipped {
                    op_skipped = true;
                    let _ = mpv.set_double("time-pos", f64::from(op.end_sec));
                } else {
                    in_opening = true;
                }
            }
        }
        let mut in_ending = false;
        let mut ending_end_sec = None;
        if let Some(ed) = active_ending_skip {
            ending_end_sec = Some(u16::try_from(ed.end_sec).unwrap_or(u16::MAX));
            if ed.contains(position_sec) {
                in_ending = true;
            }
        }

        if file_loaded && (dirty_state || last_emit.elapsed() >= Duration::from_millis(250)) {
            last_emit = Instant::now();
            let next_state = if paused {
                PlayerState::Paused {
                    title: req.title.clone(),
                    episode: req.episode,
                    position_sec,
                    position_ms,
                    duration_sec,
                    buffered_sec,
                    buffering,
                    volume,
                    muted,
                    speed_x100,
                    upscale_mode: current_upscale,
                    in_opening,
                    opening_end_sec,
                    in_ending,
                    ending_end_sec,
                    is_offline: req.source.is_local(),
                }
            } else {
                PlayerState::Playing {
                    title: req.title.clone(),
                    episode: req.episode,
                    position_sec,
                    position_ms,
                    duration_sec,
                    buffered_sec,
                    buffering,
                    volume,
                    muted,
                    speed_x100,
                    upscale_mode: current_upscale,
                    in_opening,
                    opening_end_sec,
                    in_ending,
                    ending_end_sec,
                    is_offline: req.source.is_local(),
                }
            };
            if !cancel.is_cancelled() {
                state_tx.send_replace(next_state);
                wake_ui(waker);
            }
        }

        let current_prefs = StoredPlayerState {
            volume,
            muted,
            speed_x100,
        };
        if current_prefs != persisted_prefs && last_pref_save.elapsed() >= Duration::from_millis(300) {
            persisted_prefs = current_prefs;
            let _ = core.save_player_state_prefs(persisted_prefs);
            last_pref_save = Instant::now();
        }
    }

    let final_prefs = StoredPlayerState {
        volume,
        muted,
        speed_x100,
    };
    if final_prefs != persisted_prefs {
        let _ = core.save_player_state_prefs(final_prefs);
    }
    if duration_sec > 0 && position_sec > 0 {
        if let Some(ep) = episode_num {
            core.dispatch(CoreCommand::SaveWatchPosition {
                media_id: req.media_id,
                episode: ep,
                position_sec,
                duration_sec,
            });
        }
    }

    signal.stop.store(true, Ordering::Release);
    signal.cv.notify_all();
    if let Some(handle) = render_join {
        let _ = handle.join();
    }
    if !cancel.is_cancelled() {
        *frame_slot.lock() = None;
    }
    drop(mpv);
    drop(hls_session);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_mpv_initializes_and_shuts_down_cleanly() {
        let mpv = MpvInstance::create().expect("create libmpv instance");
        mpv.set_option("vo", "libmpv").expect("set vo=libmpv");
        mpv.set_option("idle", "yes").expect("set idle=yes");
        mpv.initialize().expect("initialize libmpv");
        let renderer = mpv.create_sw_renderer().expect("create sw renderer");
        drop(renderer);
        drop(mpv);
    }

    #[test]
    fn async_commands_succeed_on_idle_mpv() {
        let mpv = MpvInstance::create().expect("create libmpv instance");
        mpv.set_option("vo", "libmpv").expect("set vo=libmpv");
        mpv.set_option("idle", "yes").expect("set idle=yes");
        mpv.initialize().expect("initialize libmpv");

        mpv.set_flag_async("pause", true)
            .expect("set_flag_async(pause)");
        mpv.set_double_async("volume", 50.0)
            .expect("set_double_async(volume)");
        mpv.set_double_async("speed", 1.25)
            .expect("set_double_async(speed)");
        mpv.command_async(&["stop"]).expect("command_async(stop)");
        let _ = mpv.wait_event(0.01);
        drop(mpv);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn egl_gl_renderer_initializes_and_loads_anime4k_shaders() {
        let mpv = MpvInstance::create().expect("create libmpv instance");
        mpv.set_option("vo", "libmpv").expect("set vo=libmpv");
        mpv.set_option("idle", "yes").expect("set idle=yes");
        mpv.initialize().expect("initialize libmpv");

        let mut egl = EglOffscreenContext::new().expect("init headless EGL context");
        let gl = mpv
            .create_gl_renderer(Some(egl_get_proc_address), std::ptr::null_mut())
            .expect("create libmpv OpenGL renderer");
        let fbo = egl.ensure_fbo(2560, 1440).expect("create 1440p GL FBO");
        assert!(fbo > 0);
        let mut small = vec![0u8; 64 * 64 * 4];
        let small_fbo = egl.ensure_fbo(64, 64).expect("create 64x64 GL FBO");
        assert!(small_fbo > 0);
        egl.readback_rgba(64, 64, &mut small);
        egl.readback_rgba(64, 64, &mut small);
        assert!(small.chunks_exact(4).all(|px| px[3] == 255));

        apply_embedded_upscale_mode(&mpv, PlayerUpscaleMode::Anime4kQuality, true)
            .expect("load Anime4kQuality shaders on GPU renderer");

        drop(gl);
        drop(egl);
        drop(mpv);
    }

    #[test]
    fn fit_video_dimensions_preserves_aspect_and_bounds() {
        assert_eq!(fit_video_dimensions(1920, 1080), (1920, 1080));
        assert_eq!(fit_video_dimensions(3840, 2160), (1920, 1080));
        assert_eq!(fit_video_dimensions(640, 480), (640, 480));
        assert_eq!(fit_video_dimensions(0, 0), (1920, 1080));
    }

    #[test]
    fn parse_track_list_extracts_audio_and_sub_tracks() {
        let json = r#"[
          {"id":1,"type":"video","selected":true},
          {"id":1,"type":"audio","lang":"rus","title":"AniLiberty","selected":true},
          {"id":2,"type":"audio","lang":"jpn","selected":false},
          {"id":1,"type":"sub","lang":"rus","title":"Full","selected":false}
        ]"#;
        let tracks = parse_track_list(json);
        assert_eq!(tracks.len(), 3);
        assert_eq!(tracks[0].kind, MediaTrackKind::Audio);
        assert_eq!(tracks[0].id, 1);
        assert_eq!(tracks[0].title.as_deref(), Some("AniLiberty"));
        assert!(tracks[0].selected);
        assert_eq!(tracks[1].lang.as_deref(), Some("jpn"));
        assert_eq!(tracks[2].kind, MediaTrackKind::Sub);
        assert!(!tracks[2].selected);
    }

    #[test]
    fn fit_video_dimensions_for_upscale_supersamples_to_1440p() {
        assert_eq!(
            fit_video_dimensions_for_upscale(1920, 1080, true),
            (2560, 1440)
        );
        assert_eq!(
            fit_video_dimensions_for_upscale(1280, 720, true),
            (2560, 1440)
        );
        assert_eq!(
            fit_video_dimensions_for_upscale(1920, 1080, false),
            (1920, 1080)
        );
        assert_eq!(
            fit_video_dimensions_for_upscale(1280, 720, false),
            (1280, 720)
        );
    }
}
