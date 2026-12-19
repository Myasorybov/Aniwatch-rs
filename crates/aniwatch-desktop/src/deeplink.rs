use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex as PlMutex;
use rust_glass::Waker;

/// Thread-safe inbox for incoming `aniwatch://` or HTTPS magic links delivered by OS/IPC.
#[derive(Clone, Default)]
pub struct DeepLinkInbox {
    queue: Arc<PlMutex<VecDeque<String>>>,
}

impl DeepLinkInbox {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, url: String) {
        self.queue.lock().push_back(url);
    }

    #[must_use]
    pub fn pop(&self) -> Option<String> {
        self.queue.lock().pop_front()
    }
}

/// Finds the first CLI argument that looks like a magic link URL.
#[must_use]
pub fn extract_cli_link(args: impl IntoIterator<Item = String>) -> Option<String> {
    args.into_iter().find(|arg| {
        let s = arg.trim();
        let lower = s.to_ascii_lowercase();
        lower.starts_with("aniwatch://")
            || lower.starts_with("https://")
            || lower.starts_with("http://")
    })
}

#[cfg(unix)]
fn socket_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(dir).join("aniwatch-desktop.sock");
    }
    crate::runtime::default_data_dir().join("aniwatch-desktop.sock")
}

#[cfg(windows)]
fn ipc_info_path() -> PathBuf {
    crate::runtime::default_data_dir().join("deeplink.ipc")
}

/// Attempts to forward a magic link URL to an already-running desktop instance.
/// Returns `true` if the link was delivered successfully.
#[must_use]
pub fn try_forward_to_running_instance(url: &str) -> bool {
    #[cfg(unix)]
    {
        try_forward_unix(&socket_path(), url)
    }
    #[cfg(windows)]
    {
        use std::io::Write;
        let Ok(raw) = std::fs::read_to_string(ipc_info_path()) else {
            return false;
        };
        let mut lines = raw.lines();
        let Some(port_str) = lines.next() else {
            return false;
        };
        let Some(token) = lines.next() else {
            return false;
        };
        let Ok(port) = port_str.trim().parse::<u16>() else {
            return false;
        };
        let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port)) else {
            return false;
        };
        let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(500)));
        writeln!(stream, "{token} {url}").is_ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = url;
        false
    }
}

#[cfg(unix)]
fn try_forward_unix(path: &std::path::Path, url: &str) -> bool {
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    if !path.exists() {
        return false;
    }
    match UnixStream::connect(path) {
        Ok(mut stream) => {
            let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(500)));
            writeln!(stream, "{url}").is_ok()
        }
        Err(_) => {
            // Stale socket file from a crashed instance.
            let _ = std::fs::remove_file(path);
            false
        }
    }
}

/// Starts a background listener receiving magic links forwarded from secondary launches.
pub fn start_deeplink_listener(inbox: DeepLinkInbox, waker: Waker) {
    #[cfg(unix)]
    {
        start_unix_listener(&socket_path(), inbox, waker);
    }
    #[cfg(windows)]
    {
        use std::io::{BufRead, BufReader};
        let Ok(listener) = std::net::TcpListener::bind("127.0.0.1:0") else {
            return;
        };
        let Ok(addr) = listener.local_addr() else {
            return;
        };
        let token = format!(
            "{:x}{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        let info_path = ipc_info_path();
        if let Some(parent) = info_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&info_path, format!("{}\n{}\n", addr.port(), token));
        let _ = std::thread::Builder::new()
            .name("aniwatch-deeplink-ipc".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut line = String::new();
                    let mut reader = BufReader::new(stream);
                    if reader.read_line(&mut line).is_ok() {
                        let trimmed = line.trim();
                        if let Some(url) = trimmed.strip_prefix(&format!("{token} ")) {
                            if !url.is_empty() {
                                inbox.push(url.to_owned());
                                waker.wake();
                            }
                        }
                    }
                }
            });
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (inbox, waker);
    }
}

#[cfg(unix)]
fn start_unix_listener(path: &std::path::Path, inbox: DeepLinkInbox, waker: Waker) {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;

    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::remove_file(path);
    let Ok(listener) = UnixListener::bind(path) else {
        tracing::warn!(path = %path.display(), "failed to bind deeplink IPC socket");
        return;
    };
    let _ = std::thread::Builder::new()
        .name("aniwatch-deeplink-ipc".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                let mut reader = BufReader::new(stream);
                if reader.read_line(&mut line).is_ok() {
                    let url = line.trim();
                    if !url.is_empty() {
                        inbox.push(url.to_owned());
                        waker.wake();
                    }
                }
            }
        });
}

/// Best-effort registration of the `aniwatch://` OS URL scheme handler.
pub fn register_url_scheme_handler() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe_str = exe.to_string_lossy();
    if exe_str.contains("/deps/") || exe_str.contains("\\deps\\") {
        return;
    }

    #[cfg(target_os = "linux")]
    {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let apps_dir = PathBuf::from(home).join(".local/share/applications");
        if std::fs::create_dir_all(&apps_dir).is_err() {
            return;
        }
        let desktop_path = apps_dir.join("aniwatch.desktop");
        let escaped_exe = exe_str.replace('"', "\\\"");
        let contents = format!(
            "[Desktop Entry]\nType=Application\nName=Aniwatch\nComment=Просмотр и учёт аниме\nExec=\"{escaped_exe}\" %u\nIcon=aniwatch\nTerminal=false\nNoDisplay=false\nCategories=AudioVideo;Video;Player;\nMimeType=x-scheme-handler/aniwatch;\nStartupWMClass=aniwatch-desktop\n"
        );
        if std::fs::write(&desktop_path, contents).is_ok() {
            let _ = std::process::Command::new("xdg-mime")
                .args(["default", "aniwatch.desktop", "x-scheme-handler/aniwatch"])
                .status();
        }
    }

    #[cfg(windows)]
    {
        let key = r"HKCU\Software\Classes\aniwatch";
        let _ = std::process::Command::new("reg.exe")
            .args(["add", key, "/ve", "/d", "URL:Aniwatch Protocol", "/f"])
            .status();
        let _ = std::process::Command::new("reg.exe")
            .args(["add", key, "/v", "URL Protocol", "/d", "", "/f"])
            .status();
        let cmd_key = format!(r"{key}\shell\open\command");
        let cmd_val = format!("\"{exe_str}\" \"%1\"");
        let _ = std::process::Command::new("reg.exe")
            .args(["add", &cmd_key, "/ve", "/d", &cmd_val, "/f"])
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_cli_link_finds_magic_url() {
        let args = vec![
            "--flag".to_owned(),
            "aniwatch://anime/154587?m=52991".to_owned(),
        ];
        assert_eq!(
            extract_cli_link(args).as_deref(),
            Some("aniwatch://anime/154587?m=52991")
        );
        let web = vec!["https://myasorybov.github.io/Aniwatch-rs/open/?a=1".to_owned()];
        assert_eq!(
            extract_cli_link(web).as_deref(),
            Some("https://myasorybov.github.io/Aniwatch-rs/open/?a=1")
        );
        assert!(extract_cli_link(vec!["--capture".to_owned(), "/tmp/out".to_owned()]).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_forwards_link_between_instances() {
        use std::io::{BufRead, BufReader};
        use std::os::unix::net::UnixListener;

        let sock = std::env::temp_dir().join(format!(
            "aniwatch-dl-test-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let jh = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream).read_line(&mut line).unwrap();
            tx.send(line.trim().to_owned()).unwrap();
        });

        assert!(try_forward_unix(&sock, "aniwatch://anime/42"));
        assert_eq!(rx.recv().unwrap(), "aniwatch://anime/42");
        jh.join().unwrap();
        let _ = std::fs::remove_file(&sock);
    }
}
