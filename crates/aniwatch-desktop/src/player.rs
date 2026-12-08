use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use aniwatch_core::{CoreCommand, CoreHandle};
use aniwatch_types::{EpisodeNumber, MediaId, SafeImageUrl};
use smol_str::SmolStr;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::runtime::Runtime;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

static NEXT_SOCK_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerState {
    Idle,
    Launching,
    Playing {
        title: SmolStr,
        episode: u16,
        position_sec: u32,
        duration_sec: u32,
    },
    Paused {
        title: SmolStr,
        episode: u16,
        position_sec: u32,
        duration_sec: u32,
    },
    Error(SmolStr),
}

#[derive(Debug, Clone)]
pub struct MpvLaunchRequest {
    pub media_id: MediaId,
    pub episode: u16,
    pub title: SmolStr,
    pub url: SafeImageUrl,
    pub resume_sec: u32,
    pub referer: Option<Box<str>>,
}

/// Native MPV process + Unix-socket JSON IPC controller.
pub struct MpvController {
    state_tx: watch::Sender<PlayerState>,
    active_cancel: Option<CancellationToken>,
}

impl Default for MpvController {
    fn default() -> Self {
        Self::new()
    }
}

impl MpvController {
    #[must_use]
    pub fn new() -> Self {
        let (state_tx, _) = watch::channel(PlayerState::Idle);
        Self {
            state_tx,
            active_cancel: None,
        }
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<PlayerState> {
        self.state_tx.subscribe()
    }

    pub fn stop(&mut self) {
        if let Some(cancel) = self.active_cancel.take() {
            cancel.cancel();
        }
        let _ = self.state_tx.send(PlayerState::Idle);
    }

    /// Spawns `mpv` on the background Tokio runtime and polls IPC every 2s.
    pub fn launch(&mut self, runtime: &Runtime, req: MpvLaunchRequest, core: CoreHandle) {
        self.stop();

        let cancel = CancellationToken::new();
        self.active_cancel = Some(cancel.clone());
        let _ = self.state_tx.send(PlayerState::Launching);

        let state_tx = self.state_tx.clone();
        runtime.spawn(async move {
            run_mpv_session(req, core, state_tx, cancel).await;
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

async fn run_mpv_session(
    req: MpvLaunchRequest,
    core: CoreHandle,
    state_tx: watch::Sender<PlayerState>,
    cancel: CancellationToken,
) {
    let sock_id = NEXT_SOCK_ID.fetch_add(1, Ordering::Relaxed);
    let sock_path = std::env::temp_dir().join(format!(
        "aniwatch-mpv-{}-{sock_id}.sock",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&sock_path);

    let args = build_mpv_args(&req, &sock_path);
    let mut cmd = Command::new("mpv");
    cmd.args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            let msg = if err.kind() == std::io::ErrorKind::NotFound {
                SmolStr::new_static("mpv binary not found in PATH")
            } else {
                SmolStr::from(format!("failed to launch mpv: {err}"))
            };
            let _ = state_tx.send(PlayerState::Error(msg));
            return;
        }
    };

    let stream = match connect_ipc_with_retry(&sock_path, &mut child, &cancel).await {
        Some(s) => s,
        None => {
            let _ = child.kill().await;
            let _ = std::fs::remove_file(&sock_path);
            if !cancel.is_cancelled() {
                let _ = state_tx.send(PlayerState::Idle);
            }
            return;
        }
    };

    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    let mut interval = tokio::time::interval(Duration::from_secs(2));
    let mut req_seq: u64 = 1;
    let episode_num = EpisodeNumber::try_from(req.episode).ok();

    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let _ = writer.write_all(b"{\"command\":[\"quit\"]}\n").await;
                let _ = child.kill().await;
                break;
            }
            status = child.wait() => {
                if let Err(err) = status {
                    let _ = state_tx.send(PlayerState::Error(SmolStr::from(err.to_string())));
                } else {
                    let _ = state_tx.send(PlayerState::Idle);
                }
                break;
            }
            _ = interval.tick() => {
                let pos = query_f64(&mut writer, &mut lines, &mut req_seq, "time-pos").await;
                let dur = query_f64(&mut writer, &mut lines, &mut req_seq, "duration").await;
                let paused = query_bool(&mut writer, &mut lines, &mut req_seq, "pause").await.unwrap_or(false);
                let eof = query_bool(&mut writer, &mut lines, &mut req_seq, "eof-reached").await.unwrap_or(false);

                let position_sec = pos.map_or(0, |v| v.max(0.0) as u32);
                let duration_sec = dur.map_or(0, |v| v.max(0.0) as u32);

                let next_state = if paused {
                    PlayerState::Paused {
                        title: req.title.clone(),
                        episode: req.episode,
                        position_sec,
                        duration_sec,
                    }
                } else {
                    PlayerState::Playing {
                        title: req.title.clone(),
                        episode: req.episode,
                        position_sec,
                        duration_sec,
                    }
                };
                let _ = state_tx.send(next_state);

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
            }
        }
    }

    let _ = std::fs::remove_file(&sock_path);
}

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

async fn query_property(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    lines: &mut tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    req_seq: &mut u64,
    prop: &str,
) -> Option<serde_json::Value> {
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

async fn query_f64(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    lines: &mut tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    req_seq: &mut u64,
    prop: &str,
) -> Option<f64> {
    query_property(writer, lines, req_seq, prop)
        .await
        .and_then(|v| v.as_f64())
}

async fn query_bool(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    lines: &mut tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    req_seq: &mut u64,
    prop: &str,
) -> Option<bool> {
    query_property(writer, lines, req_seq, prop)
        .await
        .and_then(|v| v.as_bool())
}

#[must_use]
pub fn build_mpv_args(req: &MpvLaunchRequest, sock_path: &Path) -> Vec<String> {
    let mut args = Vec::with_capacity(6);
    args.push(format!("--input-ipc-server={}", sock_path.display()));
    args.push(format!("--force-media-title={}", req.title));
    if req.resume_sec > 0 {
        args.push(format!("--start={}", req.resume_sec));
    }
    if let Some(referer) = &req.referer {
        if !referer.is_empty() {
            args.push(format!("--referrer={referer}"));
        }
    }
    args.push(req.url.as_str().to_owned());
    args
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn build_mpv_args_includes_ipc_title_resume_and_referer() {
        let req = MpvLaunchRequest {
            media_id: MediaId::new(NonZeroU32::new(42).unwrap()),
            episode: 3,
            title: SmolStr::new("Frieren Ep 3"),
            url: SafeImageUrl::try_from("https://cdn.example.com/ep3.m3u8".to_owned()).unwrap(),
            resume_sec: 125,
            referer: Some("https://kodik.example/".into()),
        };
        let args = build_mpv_args(&req, &PathBuf::from("/tmp/mpv-test.sock"));
        assert_eq!(args[0], "--input-ipc-server=/tmp/mpv-test.sock");
        assert_eq!(args[1], "--force-media-title=Frieren Ep 3");
        assert_eq!(args[2], "--start=125");
        assert_eq!(args[3], "--referrer=https://kodik.example/");
        assert_eq!(args[4], "https://cdn.example.com/ep3.m3u8");
    }
}
