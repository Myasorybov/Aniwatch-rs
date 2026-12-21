use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use aniwatch_core::{CoreCommand, CoreHandle};
use aniwatch_types::{EpisodeNumber, PlayerUpscaleMode};
use parking_lot::Mutex as PlMutex;
use rust_glass::Waker;
use smol_str::SmolStr;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::UnixStream;
#[cfg(windows)]
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use super::amd_sr;
use super::{
    MediaSource, MpvLaunchRequest, NEXT_SOCK_ID, PlayerIpcCmd, PlayerState, RTX_VSR_VF,
    STREAM_USER_AGENT, effective_upscale_mode, merged_no_proxy_value, resolve_shader_chain,
    shader_cache_dir, upscale_mode_label,
};

fn wake_ui(waker: &Arc<PlMutex<Option<Waker>>>) {
    if let Some(w) = waker.lock().as_ref() {
        w.wake();
    }
}

fn resolve_mpv_binary() -> PathBuf {
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for rel in ["mpv.exe", "mpv/mpv.exe"] {
                let candidate = dir.join(rel);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    PathBuf::from("mpv")
}

fn ipc_endpoint_path(sock_id: u64) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(format!(
            r"\\.\pipe\aniwatch-mpv-{}-{sock_id}",
            std::process::id()
        ))
    }
    #[cfg(not(windows))]
    {
        std::env::temp_dir().join(format!(
            "aniwatch-mpv-{}-{sock_id}.sock",
            std::process::id()
        ))
    }
}

pub(super) async fn run_mpv_session(
    req: MpvLaunchRequest,
    core: CoreHandle,
    state_tx: watch::Sender<PlayerState>,
    waker: Arc<PlMutex<Option<Waker>>>,
    ipc_rx: mpsc::UnboundedReceiver<PlayerIpcCmd>,
    cancel: CancellationToken,
) {
    let sock_id = NEXT_SOCK_ID.fetch_add(1, Ordering::Relaxed);
    let sock_path = ipc_endpoint_path(sock_id);
    #[cfg(unix)]
    let _ = tokio::fs::remove_file(&sock_path).await;

    let hls_session = match &req.source {
        MediaSource::Remote(url) => {
            core.start_hls_proxy_session(url, req.referer.as_deref(), req.resume_sec)
        }
        MediaSource::LocalFile(_) => None,
    };

    let args = build_mpv_args_for_source(
        &req,
        &sock_path,
        hls_session.as_ref().map(|s| s.local_url()),
        hls_session.is_some(),
    );
    let mut cmd = Command::new(resolve_mpv_binary());
    cmd.args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    if hls_session.is_some() {
        let no_proxy = merged_no_proxy_value(std::env::var("NO_PROXY").ok().as_deref());
        cmd.env("NO_PROXY", &no_proxy).env("no_proxy", &no_proxy);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            let msg = if err.kind() == std::io::ErrorKind::NotFound {
                #[cfg(windows)]
                {
                    SmolStr::new_static(
                        "mpv.exe не найден (установите mpv в PATH или положите рядом с приложением)",
                    )
                }
                #[cfg(not(windows))]
                {
                    SmolStr::new_static("mpv не найден в PATH")
                }
            } else {
                SmolStr::from(format!("ошибка запуска mpv: {err}"))
            };
            if !cancel.is_cancelled() {
                state_tx.send_replace(PlayerState::Error(msg));
                wake_ui(&waker);
            }
            return;
        }
    };

    let stream = match connect_ipc_with_retry(&sock_path, &mut child, &cancel).await {
        Some(s) => s,
        None => {
            let _ = child.kill().await;
            #[cfg(unix)]
            let _ = tokio::fs::remove_file(&sock_path).await;
            if !cancel.is_cancelled() {
                state_tx.send_replace(PlayerState::Idle);
                wake_ui(&waker);
            }
            return;
        }
    };

    run_ipc_loop(stream, &req, &core, &state_tx, &waker, ipc_rx, &cancel, &mut child).await;

    drop(hls_session);
    #[cfg(unix)]
    let _ = tokio::fs::remove_file(&sock_path).await;
}

#[allow(clippy::too_many_arguments)]
async fn run_ipc_loop<S>(
    stream: S,
    req: &MpvLaunchRequest,
    core: &CoreHandle,
    state_tx: &watch::Sender<PlayerState>,
    waker: &Arc<PlMutex<Option<Waker>>>,
    mut ipc_rx: mpsc::UnboundedReceiver<PlayerIpcCmd>,
    cancel: &CancellationToken,
    child: &mut tokio::process::Child,
) where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (reader, mut writer) = tokio::io::split(stream);
    let mut lines = BufReader::new(reader).lines();
    let mut interval = tokio::time::interval(Duration::from_secs(2));
    let mut req_seq: u64 = 1;
    let episode_num = EpisodeNumber::try_from(req.episode).ok();
    let mut current_mode = effective_upscale_mode(req.upscale_mode);
    let mut amd_probe = amd_sr::Probe::new(current_mode);
    let started_with_d3d11 = cfg!(windows) && current_mode == PlayerUpscaleMode::RtxVsr;
    let default_hwdec = if started_with_d3d11 { "d3d11va" } else { "auto-safe" };
    let mut volume: u8 = 100;
    let mut muted = false;
    let mut speed_x100: u16 = 100;
    let mut op_skipped = false;
    let mut active_opening_skip = req
        .opening_skip
        .and_then(|(s, e)| aniwatch_types::SkipSegment::new(u32::from(s), u32::from(e)));
    let mut active_ending_skip: Option<aniwatch_types::SkipSegment> = None;
    let mut finished_emitted = false;

    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let _ = writer.write_all(b"{\"command\":[\"quit\"]}\n").await;
                let _ = child.kill().await;
                break;
            }
            Some(ipc_cmd) = ipc_rx.recv() => {
                match ipc_cmd {
                    PlayerIpcCmd::TogglePause => {
                        let _ = writer.write_all(b"{\"command\":[\"cycle\",\"pause\"]}\n").await;
                    }
                    PlayerIpcCmd::SetPaused(p) => {
                        let msg = format!("{{\"command\":[\"set_property\",\"pause\",{p}]}}\n");
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    PlayerIpcCmd::SeekTo(sec) => {
                        let msg = format!("{{\"command\":[\"seek\",{sec},\"absolute\"]}}\n");
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    PlayerIpcCmd::SeekToMs(ms) => {
                        let secs = ms as f64 / 1000.0;
                        let msg = format!("{{\"command\":[\"seek\",{secs:.3},\"absolute\",\"exact\"]}}\n");
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    PlayerIpcCmd::SeekRelative(delta) => {
                        let msg = format!("{{\"command\":[\"seek\",{delta},\"relative\"]}}\n");
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    PlayerIpcCmd::SetVolume(vol) => {
                        volume = vol.min(100);
                        let msg = format!("{{\"command\":[\"set_property\",\"volume\",{volume}]}}\n");
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    PlayerIpcCmd::ToggleMute => {
                        muted = !muted;
                        let msg = format!("{{\"command\":[\"set_property\",\"mute\",{muted}]}}\n");
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    PlayerIpcCmd::SetSpeed(s) | PlayerIpcCmd::SetEphemeralSpeed(s) => {
                        speed_x100 = s.clamp(25, 300);
                        let rate = f64::from(speed_x100) / 100.0;
                        let msg = format!("{{\"command\":[\"set_property\",\"speed\",{rate:.2}]}}\n");
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    PlayerIpcCmd::SetUpscaleMode(mode) => {
                        let previous = current_mode;
                        current_mode = effective_upscale_mode(mode);
                        amd_probe = amd_sr::Probe::new(current_mode);
                        if current_mode == PlayerUpscaleMode::AmdVideoSr {
                            send_command(&mut writer, &["set_property", "hwdec", "auto-copy"]).await;
                        } else if previous == PlayerUpscaleMode::AmdVideoSr {
                            send_command(&mut writer, &["set_property", "hwdec", default_hwdec]).await;
                        }
                        apply_upscale_mode(&mut writer, current_mode).await;
                        let message = if current_mode == PlayerUpscaleMode::RtxVsr && !started_with_d3d11 {
                            "RTX VSR применится при следующем запуске серии (требуется D3D11)".to_owned()
                        } else {
                            format!("Апскейл: {}", upscale_mode_label(current_mode))
                        };
                        send_command(&mut writer, &["show-text", &message, "2500"]).await;
                    }
                    PlayerIpcCmd::SetSkipTimes { opening, ending } => {
                        if opening.is_some() {
                            active_opening_skip = opening;
                        }
                        if ending.is_some() {
                            active_ending_skip = ending;
                        }
                    }
                    PlayerIpcCmd::SetAudioTrack(id) => {
                        let msg = format!("{{\"command\":[\"set_property\",\"aid\",{id}]}}\n");
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    PlayerIpcCmd::SetSubTrack(maybe_id) => {
                        let msg = match maybe_id {
                            Some(id) => format!("{{\"command\":[\"set_property\",\"sid\",{id}]}}\n"),
                            None => "{\"command\":[\"set_property\",\"sid\",\"no\"]}\n".to_owned(),
                        };
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    PlayerIpcCmd::SetSubScale(pct) => {
                        let val = f64::from(pct.clamp(50, 200)) / 100.0;
                        let msg = format!("{{\"command\":[\"set_property\",\"sub-scale\",{val:.2}]}}\n");
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    PlayerIpcCmd::SetSubPos(pos) => {
                        let val = pos.clamp(50, 100);
                        let msg = format!("{{\"command\":[\"set_property\",\"sub-pos\",{val}]}}\n");
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    PlayerIpcCmd::SetSubDelayMs(ms) => {
                        let val = f64::from(ms) / 1000.0;
                        let msg = format!("{{\"command\":[\"set_property\",\"sub-delay\",{val:.3}]}}\n");
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    PlayerIpcCmd::SetAudioNormalize(on) => {
                        let val = if on { "dynaudnorm" } else { "" };
                        let msg = format!("{{\"command\":[\"set_property\",\"af\",\"{val}\"]}}\n");
                        let _ = writer.write_all(msg.as_bytes()).await;
                    }
                    #[cfg(feature = "embedded-mpv")]
                    PlayerIpcCmd::LoadMedia { .. } => {}
                }
            }
            status = child.wait() => {
                if !finished_emitted && !cancel.is_cancelled() {
                    if let Err(err) = status {
                        state_tx.send_replace(PlayerState::Error(SmolStr::from(err.to_string())));
                    } else {
                        state_tx.send_replace(PlayerState::Idle);
                    }
                    wake_ui(waker);
                }
                break;
            }
            _ = interval.tick() => {
                let pos = query_f64(&mut writer, &mut lines, &mut req_seq, "time-pos").await;
                let dur = query_f64(&mut writer, &mut lines, &mut req_seq, "duration").await;
                let cache_time =
                    query_f64(&mut writer, &mut lines, &mut req_seq, "demuxer-cache-time").await;
                let paused = query_bool(&mut writer, &mut lines, &mut req_seq, "pause").await.unwrap_or(false);
                let buffering = query_bool(&mut writer, &mut lines, &mut req_seq, "paused-for-cache")
                    .await
                    .unwrap_or(false);
                let eof = query_bool(&mut writer, &mut lines, &mut req_seq, "eof-reached").await.unwrap_or(false);

                if !matches!(amd_probe, amd_sr::Probe::Done) {
                    let input = query_f64(&mut writer, &mut lines, &mut req_seq, "video-params/w").await;
                    let output = query_f64(&mut writer, &mut lines, &mut req_seq, "video-out-params/w").await;
                    if let (Some(input), Some(output)) = (input, output) {
                        match amd_probe.poll(input as u32, output as u32, paused || buffering, Instant::now()) {
                            Some(amd_sr::Action::Install) => {
                                send_command(&mut writer, &["vf", "set", amd_sr::FILTER]).await;
                            }
                            Some(amd_sr::Action::Disable) => {
                                current_mode = PlayerUpscaleMode::Off;
                                apply_upscale_mode(&mut writer, current_mode).await;
                                send_command(&mut writer, &["set_property", "hwdec", default_hwdec]).await;
                                send_command(&mut writer, &["show-text", "AMD Video SR не применён. Апскейл выключен.", "3000"]).await;
                            }
                            None => {}
                        }
                    }
                }

                let position_sec = pos.map_or(0, |v| v.max(0.0) as u32);
                let position_ms = pos.map_or(0, |v| (v.max(0.0) * 1000.0).round() as u64);
                let duration_sec = dur.map_or(0, |v| v.max(0.0) as u32);
                let buffered_sec = cache_time
                    .map_or(position_sec, |v| (v.max(0.0) as u32).max(position_sec));

                if duration_sec > 0 {
                    if let Some(ep) = episode_num {
                        let save_pos = if eof { duration_sec } else { position_sec };
                        core.dispatch(CoreCommand::SaveWatchPosition {
                            media_id: req.media_id,
                            episode: ep,
                            position_sec: save_pos,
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
                            let seek_cmd =
                                format!("{{\"command\":[\"seek\",{},\"absolute\"]}}\n", op.end_sec);
                            let _ = writer.write_all(seek_cmd.as_bytes()).await;
                            let _ = writer
                                .write_all(
                                    "{\"command\":[\"show-text\",\"Опенинг пропущен\",2000]}\n"
                                        .as_bytes(),
                                )
                                .await;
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

                if eof && !finished_emitted {
                    finished_emitted = true;
                    if !cancel.is_cancelled() {
                        state_tx.send_replace(PlayerState::Finished {
                            media_id: req.media_id,
                            episode: req.episode,
                        });
                        wake_ui(waker);
                    }
                    let _ = writer.write_all(b"{\"command\":[\"quit\"]}\n").await;
                } else if !finished_emitted && !cancel.is_cancelled() {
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
                            upscale_mode: current_mode,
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
                            upscale_mode: current_mode,
                            in_opening,
                            opening_end_sec,
                            in_ending,
                            ending_end_sec,
                            is_offline: req.source.is_local(),
                        }
                    };
                    state_tx.send_replace(next_state);
                    wake_ui(waker);
                }
            }
        }
    }
}

#[cfg(unix)]
async fn connect_ipc_with_retry(
    sock_path: &Path,
    child: &mut tokio::process::Child,
    cancel: &CancellationToken,
) -> Option<UnixStream> {
    for _ in 0..25 {
        if cancel.is_cancelled() {
            return None;
        }
        if let Ok(Some(_)) = child.try_wait() {
            return None;
        }
        if let Ok(stream) = UnixStream::connect(sock_path).await {
            return Some(stream);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

#[cfg(windows)]
async fn connect_ipc_with_retry(
    sock_path: &Path,
    child: &mut tokio::process::Child,
    cancel: &CancellationToken,
) -> Option<NamedPipeClient> {
    for _ in 0..25 {
        if cancel.is_cancelled() {
            return None;
        }
        if let Ok(Some(_)) = child.try_wait() {
            return None;
        }
        if let Ok(client) = ClientOptions::new().open(sock_path) {
            return Some(client);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

async fn send_command(writer: &mut (impl AsyncWrite + Unpin), args: &[&str]) {
    let mut msg = serde_json::json!({ "command": args }).to_string();
    msg.push('\n');
    let _ = writer.write_all(msg.as_bytes()).await;
}

async fn apply_upscale_mode(writer: &mut (impl AsyncWrite + Unpin), mode: PlayerUpscaleMode) {
    if let Some(chain) = resolve_shader_chain(mode) {
        send_command(writer, &["change-list", "glsl-shaders", "set", &chain]).await;
    } else {
        send_command(writer, &["change-list", "glsl-shaders", "clr", ""]).await;
    }
    if mode == PlayerUpscaleMode::RtxVsr {
        send_command(writer, &["vf", "set", RTX_VSR_VF]).await;
    } else {
        send_command(writer, &["vf", "clr", ""]).await;
        for (name, value) in super::scale_properties(mode) {
            send_command(writer, &["set_property", name, value]).await;
        }
    }
}

async fn query_property<R, W>(
    writer: &mut W,
    lines: &mut tokio::io::Lines<BufReader<R>>,
    req_seq: &mut u64,
    prop: &str,
) -> Option<serde_json::Value>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let id = *req_seq;
    *req_seq = req_seq.wrapping_add(1);
    let payload = format!("{{\"command\":[\"get_property\",\"{prop}\"],\"request_id\":{id}}}\n");
    if writer.write_all(payload.as_bytes()).await.is_err() {
        return None;
    }

    let deadline = tokio::time::Instant::now() + Duration::from_millis(400);
    while tokio::time::Instant::now() < deadline {
        let Ok(Ok(Some(line))) =
            tokio::time::timeout(Duration::from_millis(200), lines.next_line()).await
        else {
            break;
        };
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) {
            if val.get("request_id").and_then(serde_json::Value::as_u64) == Some(id) {
                return val.get("data").cloned();
            }
        }
    }
    None
}

async fn query_f64<R, W>(
    writer: &mut W,
    lines: &mut tokio::io::Lines<BufReader<R>>,
    req_seq: &mut u64,
    prop: &str,
) -> Option<f64>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    query_property(writer, lines, req_seq, prop)
        .await
        .and_then(|v| v.as_f64())
}

async fn query_bool<R, W>(
    writer: &mut W,
    lines: &mut tokio::io::Lines<BufReader<R>>,
    req_seq: &mut u64,
    prop: &str,
) -> Option<bool>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    query_property(writer, lines, req_seq, prop)
        .await
        .and_then(|v| v.as_bool())
}

#[must_use]
pub fn build_mpv_args(req: &MpvLaunchRequest, sock_path: &Path) -> Vec<String> {
    build_mpv_args_for_source(req, sock_path, None, false)
}

fn build_mpv_args_for_source(
    req: &MpvLaunchRequest,
    sock_path: &Path,
    source_override: Option<&str>,
    is_proxied: bool,
) -> Vec<String> {
    build_mpv_args_for_target(
        req,
        sock_path,
        source_override,
        is_proxied,
        super::available_upscale_modes(),
    )
}

pub(super) fn build_mpv_args_for_target(
    req: &MpvLaunchRequest,
    sock_path: &Path,
    source_override: Option<&str>,
    is_proxied: bool,
    modes: &[PlayerUpscaleMode],
) -> Vec<String> {
    let mut args = Vec::with_capacity(24);
    args.push(format!("--input-ipc-server={}", sock_path.display()));
    args.push(format!("--force-media-title={}", req.title));
    if req.resume_sec > 0 {
        args.push(format!("--start={}", req.resume_sec));
    }
    if !req.source.is_local() {
        if !is_proxied {
            if let Some(referer) = &req.referer {
                if !referer.is_empty() {
                    args.push(format!("--referrer={referer}"));
                }
            }
            args.push(format!("--user-agent={STREAM_USER_AGENT}"));
            args.push(
                "--stream-lavf-o=reconnect=1,reconnect_streamed=1,reconnect_on_network_error=1,reconnect_delay_max=5"
                    .to_owned(),
            );
        }
        args.push("--cache=yes".to_owned());
        args.push("--demuxer-readahead-secs=30".to_owned());
        args.push("--cache-pause-initial=no".to_owned());
        args.push("--cache-pause-wait=0.5".to_owned());
        args.push("--demuxer-lavf-o=http_multiple=0,http_persistent=1,seg_max_retry=3".to_owned());
        args.push("--demuxer-lavf-analyzeduration=2".to_owned());
        args.push("--network-timeout=15".to_owned());
    }

    let mode = super::supported_mode(req.upscale_mode, modes);

    if mode == PlayerUpscaleMode::RtxVsr {
        // NVIDIA RTX Video Super Resolution (Windows + D3D11 + mpv >= 0.39).
        args.push("--vo=gpu-next".to_owned());
        args.push("--gpu-api=d3d11".to_owned());
        args.push("--hwdec=d3d11va".to_owned());
        args.push(format!("--vf={RTX_VSR_VF}"));
        args.push("--dscale=mitchell".to_owned());
        args.push("--deband=yes".to_owned());
        args.push("--correct-downscaling=yes".to_owned());
    } else if mode != PlayerUpscaleMode::Off {
        args.push("--vo=gpu-next".to_owned());
        args.push("--gpu-api=vulkan".to_owned());
        if mode == PlayerUpscaleMode::AmdVideoSr {
            // The AMF filter is attached via IPC once the video has started.
            args.push("--hwdec=auto-copy".to_owned());
        } else {
            args.push("--hwdec=auto-safe".to_owned());
        }
        for (name, value) in super::scale_properties(mode) {
            args.push(format!("--{name}={value}"));
        }
        args.push("--gpu-shader-cache=yes".to_owned());
        if let Some(cache_dir) = shader_cache_dir() {
            args.push(format!("--gpu-shader-cache-dir={}", cache_dir.display()));
        }

        if let Some(shaders) = super::shader_chain_for_mode(mode) {
            args.push(format!("--glsl-shaders={shaders}"));
        }
    }

    args.push(
        source_override
            .map(str::to_owned)
            .unwrap_or_else(|| req.source.as_mpv_arg()),
    );
    args
}
