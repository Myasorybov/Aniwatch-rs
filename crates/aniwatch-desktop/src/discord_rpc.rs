//! Minimal Discord Rich Presence IPC client using pure `std` Unix sockets / Windows Named Pipes.
//! Zero extra crate dependencies.

use std::io::{Read, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

/// Discord application client ID (configurable via `ANIWATCH_DISCORD_CLIENT_ID`).
const DEFAULT_CLIENT_ID: &str = "1320000000000000000";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenceActivity {
    pub title: String,
    pub episode: u16,
    pub is_playing: bool,
    pub position_sec: u32,
    pub duration_sec: u32,
    pub is_adult: bool,
}

enum RpcMsg {
    Update(Option<PresenceActivity>),
    Config { enabled: bool, hide_adult: bool },
}

/// Non-blocking handle dispatching Discord RPC updates to a dedicated background thread.
#[derive(Clone)]
pub struct DiscordRpc {
    tx: Sender<RpcMsg>,
}

impl Default for DiscordRpc {
    fn default() -> Self {
        Self::new()
    }
}

impl DiscordRpc {
    #[must_use]
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("aniwatch-discord-rpc".into())
            .spawn(move || run_worker(&rx));
        Self { tx }
    }

    pub fn configure(&self, enabled: bool, hide_adult: bool) {
        let _ = self.tx.send(RpcMsg::Config {
            enabled,
            hide_adult,
        });
    }

    pub fn set_activity(&self, activity: Option<PresenceActivity>) {
        let _ = self.tx.send(RpcMsg::Update(activity));
    }
}

fn encode_frame(opcode: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn build_handshake(client_id: &str) -> Vec<u8> {
    let json = format!(r#"{{"v":1,"client_id":"{client_id}"}}"#);
    encode_frame(0, json.as_bytes())
}

fn build_activity_frame(act: Option<&PresenceActivity>) -> Vec<u8> {
    let pid = std::process::id();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let json = match act {
        None => format!(r#"{{"cmd":"SET_ACTIVITY","args":{{"pid":{pid},"activity":null}},"nonce":"{nonce}"}}"#),
        Some(a) => {
            let details = serde_json::to_string(&a.title).unwrap_or_else(|_| "\"Aniwatch\"".to_owned());
            let state_text = if a.is_playing {
                format!("Серия {} · Смотрит", a.episode)
            } else {
                format!("Серия {} · Пауза", a.episode)
            };
            let state = serde_json::to_string(&state_text).unwrap_or_else(|_| "\"Смотрит\"".to_owned());
            let timestamps = if a.is_playing && a.duration_sec > a.position_sec {
                let now_s = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let start = now_s.saturating_sub(u64::from(a.position_sec));
                let end = start.saturating_add(u64::from(a.duration_sec));
                format!(r#","timestamps":{{"start":{start},"end":{end}}}"#)
            } else {
                String::new()
            };
            format!(
                r#"{{"cmd":"SET_ACTIVITY","args":{{"pid":{pid},"activity":{{"details":{details},"state":{state},"type":3{timestamps}}}}},"nonce":"{nonce}"}}"#
            )
        }
    };
    encode_frame(1, json.as_bytes())
}

fn run_worker(rx: &Receiver<RpcMsg>) {
    let client_id = std::env::var("ANIWATCH_DISCORD_CLIENT_ID")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CLIENT_ID.to_owned());

    let mut enabled = false;
    let mut hide_adult = true;
    let mut last_activity: Option<PresenceActivity> = None;
    let mut conn: Option<IpcConn> = None;

    while let Ok(msg) = rx.recv() {
        match msg {
            RpcMsg::Config {
                enabled: e,
                hide_adult: h,
            } => {
                enabled = e;
                hide_adult = h;
                if !enabled {
                    if let Some(mut c) = conn.take() {
                        let _ = c.send(&build_activity_frame(None));
                    }
                    continue;
                }
            }
            RpcMsg::Update(act) => {
                last_activity = act;
            }
        }
        if !enabled {
            continue;
        }
        let filtered = last_activity
            .as_ref()
            .filter(|a| !(hide_adult && a.is_adult));
        if conn.is_none() {
            conn = IpcConn::connect(&client_id);
        }
        if let Some(c) = conn.as_mut() {
            if c.send(&build_activity_frame(filtered)).is_err() {
                conn = None;
            }
        }
    }
}

struct IpcConn {
    #[cfg(unix)]
    stream: std::os::unix::net::UnixStream,
    #[cfg(windows)]
    file: std::fs::File,
}

impl IpcConn {
    fn connect(client_id: &str) -> Option<Self> {
        let mut conn = Self::open_transport()?;
        if conn.send(&build_handshake(client_id)).is_err() {
            return None;
        }
        // Drain handshake reply best-effort so Discord acknowledges the session.
        let mut hdr = [0u8; 8];
        if conn.read_exact(&mut hdr).is_ok() {
            let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
            if len <= 64 * 1024 {
                let mut buf = vec![0u8; len];
                let _ = conn.read_exact(&mut buf);
            }
        }
        Some(conn)
    }

    #[cfg(unix)]
    fn open_transport() -> Option<Self> {
        use std::os::unix::net::UnixStream;
        use std::path::PathBuf;
        use std::time::Duration;

        let mut dirs: Vec<PathBuf> = Vec::new();
        for key in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
            if let Some(val) = std::env::var_os(key).filter(|v| !v.is_empty()) {
                dirs.push(PathBuf::from(val));
            }
        }
        dirs.push(PathBuf::from("/tmp"));

        for dir in dirs {
            for idx in 0..10 {
                let path = dir.join(format!("discord-ipc-{idx}"));
                if let Ok(stream) = UnixStream::connect(&path) {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                    return Some(Self { stream });
                }
            }
        }
        None
    }

    #[cfg(windows)]
    fn open_transport() -> Option<Self> {
        use std::fs::OpenOptions;

        for idx in 0..10 {
            let path = format!(r"\\.\pipe\discord-ipc-{idx}");
            if let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) {
                return Some(Self { file });
            }
        }
        None
    }

    fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            self.stream.write_all(bytes)?;
            self.stream.flush()
        }
        #[cfg(windows)]
        {
            self.file.write_all(bytes)?;
            self.file.flush()
        }
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            self.stream.read_exact(buf)
        }
        #[cfg(windows)]
        {
            self.file.read_exact(buf)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{build_activity_frame, encode_frame, PresenceActivity};

    #[test]
    fn encodes_discord_ipc_frame_with_little_endian_header() {
        let frame = encode_frame(1, br#"{"ok":true}"#);
        assert_eq!(u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]), 1);
        assert_eq!(
            u32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]),
            11
        );
        assert_eq!(&frame[8..], br#"{"ok":true}"#);
    }

    #[test]
    fn activity_frame_contains_title_and_episode() {
        let act = PresenceActivity {
            title: "Frieren".to_owned(),
            episode: 12,
            is_playing: true,
            position_sec: 120,
            duration_sec: 1440,
            is_adult: false,
        };
        let frame = build_activity_frame(Some(&act));
        let body = std::str::from_utf8(&frame[8..]).unwrap();
        assert!(body.contains("Frieren"));
        assert!(body.contains("Серия 12"));
    }
}
