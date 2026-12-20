use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use smol_str::SmolStr;
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::client::{validate_stream_url, NetClient};
use crate::error::NetError;

const MAX_PLAYLIST_BYTES: usize = 2 * 1024 * 1024;
const MAX_SEGMENT_BYTES: usize = 64 * 1024 * 1024;
const DOWNLOAD_BUF_BYTES: usize = 256 * 1024;
const HLS_DOWNLOAD_CONCURRENCY: usize = 4;
const SEGMENT_MAX_RETRIES: usize = 2;

/// Temporary file shared by download, cancellation and cleanup paths.
#[must_use]
pub fn part_path_for(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

/// Pure-Rust fallback downloader supporting direct media URLs and HLS (`.m3u8`) playlists.
pub async fn download_stream_http<F>(
    net: &NetClient,
    url: &str,
    referer: Option<&str>,
    dest: &Path,
    cancel: &CancellationToken,
    mut on_progress: F,
) -> Result<u64, NetError>
where
    F: FnMut(u8, u64, Option<u64>),
{
    if net.https_only() {
        let _ = validate_stream_url(url)?;
    }
    if crate::is_hls_playlist_url(url) {
        download_hls_playlist(net, url, referer, dest, cancel, &mut on_progress).await
    } else {
        download_direct_file(net, url, referer, dest, cancel, &mut on_progress).await
    }
}

async fn fetch_bytes_client(
    client: &reqwest::Client,
    url: &str,
    referer: Option<&str>,
    max_bytes: usize,
    cancel: &CancellationToken,
) -> Result<(bytes::Bytes, Option<u64>), NetError> {
    let mut last_err = NetError::Transport(SmolStr::new_static("download request failed"));
    for attempt in 0..=SEGMENT_MAX_RETRIES {
        if cancel.is_cancelled() {
            return Err(NetError::Cancelled);
        }
        let mut req = client.get(url);
        if let Some(ref_url) = referer {
            if !ref_url.is_empty() {
                req = req.header(reqwest::header::REFERER, ref_url);
            }
        }
        let resp_res = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(NetError::Cancelled),
            r = req.send() => r,
        };
        let resp = match resp_res {
            Ok(r) => r,
            Err(e) => {
                last_err = NetError::from(e);
                if attempt < SEGMENT_MAX_RETRIES {
                    let backoff = Duration::from_millis(150 * (1u64 << attempt));
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => return Err(NetError::Cancelled),
                        () = tokio::time::sleep(backoff) => continue,
                    }
                }
                break;
            }
        };
        let status = resp.status();
        if !status.is_success() {
            let err = NetError::HttpStatus {
                status: status.as_u16(),
                message: status.canonical_reason().unwrap_or("HTTP error").into(),
            };
            if matches!(status.as_u16(), 502..=504) && attempt < SEGMENT_MAX_RETRIES {
                last_err = err;
                let backoff = Duration::from_millis(150 * (1u64 << attempt));
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(NetError::Cancelled),
                    () = tokio::time::sleep(backoff) => continue,
                }
            }
            return Err(err);
        }
        let total = resp.content_length();
        let read_res = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(NetError::Cancelled),
            b = NetClient::read_response_limited(resp, max_bytes) => b,
        };
        match read_res {
            Ok(bytes) => return Ok((bytes, total)),
            Err(e) => {
                last_err = e;
                if attempt < SEGMENT_MAX_RETRIES {
                    let backoff = Duration::from_millis(150 * (1u64 << attempt));
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => return Err(NetError::Cancelled),
                        () = tokio::time::sleep(backoff) => continue,
                    }
                }
            }
        }
    }
    Err(last_err)
}

async fn fetch_bytes(
    net: &NetClient,
    url: &str,
    referer: Option<&str>,
    max_bytes: usize,
    cancel: &CancellationToken,
) -> Result<(bytes::Bytes, Option<u64>), NetError> {
    fetch_bytes_client(net.stream_http(), url, referer, max_bytes, cancel).await
}

async fn download_direct_file<F>(
    net: &NetClient,
    url: &str,
    referer: Option<&str>,
    dest: &Path,
    cancel: &CancellationToken,
    on_progress: &mut F,
) -> Result<u64, NetError>
where
    F: FnMut(u8, u64, Option<u64>),
{
    let mut req = net.stream_http().get(url);
    if let Some(ref_url) = referer {
        if !ref_url.is_empty() {
            req = req.header(reqwest::header::REFERER, ref_url);
        }
    }
    let mut resp = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(NetError::Cancelled),
        r = req.send() => r?,
    };
    let status = resp.status();
    if !status.is_success() {
        return Err(NetError::HttpStatus {
            status: status.as_u16(),
            message: status.canonical_reason().unwrap_or("HTTP error").into(),
        });
    }
    let total = resp.content_length();
    let part = part_path_for(dest);
    let file = tokio::fs::File::create(&part)
        .await
        .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?;
    let mut writer = BufWriter::with_capacity(DOWNLOAD_BUF_BYTES, file);
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = u8::MAX;
    let mut last_emit = Instant::now();

    let res: Result<u64, NetError> = async {
        loop {
            let chunk_opt = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(NetError::Cancelled),
                c = resp.chunk() => c?,
            };
            let Some(chunk) = chunk_opt else {
                break;
            };
            writer
                .write_all(&chunk)
                .await
                .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?;
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            let pct = total
                .filter(|&t| t > 0)
                .map_or(0, |t| ((downloaded.saturating_mul(100)) / t).min(99) as u8);
            if pct != last_pct || last_emit.elapsed() >= Duration::from_millis(250) {
                last_pct = pct;
                last_emit = Instant::now();
                on_progress(pct, downloaded, total);
            }
        }
        writer
            .flush()
            .await
            .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?;
        drop(writer);
        tokio::fs::rename(&part, dest)
            .await
            .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?;
        Ok(downloaded)
    }
    .await;

    if res.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    res
}

async fn download_hls_playlist<F>(
    net: &NetClient,
    playlist_url: &str,
    referer: Option<&str>,
    dest: &Path,
    cancel: &CancellationToken,
    on_progress: &mut F,
) -> Result<u64, NetError>
where
    F: FnMut(u8, u64, Option<u64>),
{
    let (mut body, _) =
        fetch_bytes(net, playlist_url, referer, MAX_PLAYLIST_BYTES, cancel).await?;
    let mut active_url = playlist_url.to_owned();
    let text = std::str::from_utf8(&body)
        .map_err(|_| NetError::Decode(SmolStr::new_static("m3u8 not utf-8")))?;

    if text.contains("#EXT-X-STREAM-INF") {
        if let Some(best_variant) = pick_best_master_variant(text, &active_url) {
            if net.https_only() {
                let _ = validate_stream_url(&best_variant)?;
            }
            active_url = best_variant;
            (body, _) =
                fetch_bytes(net, &active_url, referer, MAX_PLAYLIST_BYTES, cancel).await?;
        }
    }

    let media_text = std::str::from_utf8(&body)
        .map_err(|_| NetError::Decode(SmolStr::new_static("m3u8 media playlist not utf-8")))?;
    if has_encrypted_hls_key(media_text) {
        return Err(NetError::Decode(SmolStr::new_static(
            "encrypted HLS streams (#EXT-X-KEY) are not supported by HTTP fallback",
        )));
    }
    let segments = parse_media_segments(media_text, &active_url);
    if segments.is_empty() {
        return Err(NetError::Decode(SmolStr::new_static(
            "m3u8 contains no segments",
        )));
    }
    if net.https_only() {
        for seg in &segments {
            let _ = validate_stream_url(seg)?;
        }
    }

    let part = part_path_for(dest);
    let file = tokio::fs::File::create(&part)
        .await
        .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?;
    let mut writer = BufWriter::with_capacity(DOWNLOAD_BUF_BYTES, file);
    let total_segs = segments.len();
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = u8::MAX;
    let mut last_emit = Instant::now();

    let res: Result<u64, NetError> = async {
        let seg_cancel = cancel.child_token();
        let client = net.stream_http().clone();
        let referer_owned: Option<Box<str>> = referer
            .filter(|s| !s.is_empty())
            .map(Box::from);
        let mut join_set: JoinSet<(usize, Result<bytes::Bytes, NetError>)> = JoinSet::new();
        let mut completed: BTreeMap<usize, bytes::Bytes> = BTreeMap::new();
        let mut next_to_spawn = 0usize;
        let mut next_to_write = 0usize;

        while next_to_write < total_segs {
            while join_set.len() < HLS_DOWNLOAD_CONCURRENCY && next_to_spawn < total_segs {
                let idx = next_to_spawn;
                let seg_url = segments[idx].clone();
                let seg_client = client.clone();
                let seg_ref = referer_owned.clone();
                let tok = seg_cancel.clone();
                next_to_spawn += 1;
                join_set.spawn(async move {
                    let res = fetch_bytes_client(
                        &seg_client,
                        &seg_url,
                        seg_ref.as_deref(),
                        MAX_SEGMENT_BYTES,
                        &tok,
                    )
                    .await
                    .map(|(b, _)| b);
                    (idx, res)
                });
            }

            let joined = tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    seg_cancel.cancel();
                    join_set.abort_all();
                    return Err(NetError::Cancelled);
                }
                next = join_set.join_next() => next,
            };

            let Some(task_res) = joined else {
                break;
            };
            let (idx, seg_res) = task_res.map_err(|e| {
                seg_cancel.cancel();
                join_set.abort_all();
                NetError::Transport(SmolStr::from(e.to_string()))
            })?;
            let seg_bytes = match seg_res {
                Ok(b) => b,
                Err(err) => {
                    seg_cancel.cancel();
                    join_set.abort_all();
                    return Err(err);
                }
            };
            completed.insert(idx, seg_bytes);

            while let Some(ordered_bytes) = completed.remove(&next_to_write) {
                writer
                    .write_all(&ordered_bytes)
                    .await
                    .map_err(|e| {
                        seg_cancel.cancel();
                        join_set.abort_all();
                        NetError::Transport(SmolStr::from(e.to_string()))
                    })?;
                downloaded = downloaded.saturating_add(ordered_bytes.len() as u64);
                next_to_write += 1;
                let pct = ((next_to_write * 99) / total_segs.max(1)).min(99) as u8;
                if pct != last_pct || last_emit.elapsed() >= Duration::from_millis(250) {
                    last_pct = pct;
                    last_emit = Instant::now();
                    on_progress(pct, downloaded, None);
                }
            }
        }

        writer
            .flush()
            .await
            .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?;
        drop(writer);
        tokio::fs::rename(&part, dest)
            .await
            .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?;
        Ok(downloaded)
    }
    .await;

    if res.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    res
}

fn has_encrypted_hls_key(m3u8: &str) -> bool {
    m3u8.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with("#EXT-X-KEY:")
            && !trimmed.contains("METHOD=NONE")
    })
}

#[must_use]
pub fn pick_best_master_variant(m3u8: &str, base_url: &str) -> Option<String> {
    let mut best_bw: u64 = 0;
    let mut best_uri: Option<String> = None;
    let mut pending_bw: Option<u64> = None;

    for raw_line in m3u8.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending_bw = Some(parse_bandwidth(rest).unwrap_or(0));
        } else if !line.starts_with('#') {
            if let Some(bw) = pending_bw.take() {
                if best_uri.is_none() || bw >= best_bw {
                    best_bw = bw;
                    best_uri = Some(resolve_relative_url(base_url, line));
                }
            }
        }
    }
    best_uri
}

fn parse_bandwidth(attrs: &str) -> Option<u64> {
    for part in attrs.split(',') {
        let trimmed = part.trim();
        if let Some(val) = trimmed.strip_prefix("BANDWIDTH=") {
            if let Ok(bw) = val.trim().parse::<u64>() {
                return Some(bw);
            }
        }
    }
    None
}

#[must_use]
pub fn parse_media_segments(m3u8: &str, base_url: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw_line in m3u8.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            if let Some(uri) = extract_quoted_uri(rest) {
                out.push(resolve_relative_url(base_url, uri));
            }
            continue;
        }
        if !line.starts_with('#') {
            out.push(resolve_relative_url(base_url, line));
        }
    }
    out
}

fn extract_quoted_uri(attrs: &str) -> Option<&str> {
    let idx = attrs.find("URI=\"")?;
    let after = &attrs[idx + 5..];
    let end = after.find('"')?;
    Some(&after[..end])
}

#[must_use]
pub fn resolve_relative_url(base: &str, rel: &str) -> String {
    let trimmed = rel.trim();
    if let Ok(base_url) = reqwest::Url::parse(base) {
        if let Ok(joined) = base_url.join(trimmed) {
            return joined.into();
        }
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_root_and_absolute_hls_urls() {
        let base = "https://cdn.example.com/videos/ep1/index.m3u8?token=abc";
        assert_eq!(
            resolve_relative_url(base, "seg01.ts"),
            "https://cdn.example.com/videos/ep1/seg01.ts"
        );
        assert_eq!(
            resolve_relative_url(base, "/hls/seg02.ts"),
            "https://cdn.example.com/hls/seg02.ts"
        );
        assert_eq!(
            resolve_relative_url(base, "https://other.cdn/seg03.ts"),
            "https://other.cdn/seg03.ts"
        );
    }

    #[test]
    fn picks_highest_bandwidth_master_variant_and_segments() {
        let master = "#EXTM3U\n\
            #EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=854x480\n\
            480p/index.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2400000,RESOLUTION=1920x1080\n\
            1080p/index.m3u8\n";
        assert_eq!(
            pick_best_master_variant(master, "https://cdn.example.com/ep1/master.m3u8").as_deref(),
            Some("https://cdn.example.com/ep1/1080p/index.m3u8")
        );

        let media = "#EXTM3U\n\
            #EXT-X-MAP:URI=\"init.mp4\"\n\
            #EXTINF:6.0,\n\
            seg_000.ts\n\
            #EXTINF:6.0,\n\
            seg_001.ts\n";
        let segs = parse_media_segments(media, "https://cdn.example.com/ep1/1080p/index.m3u8");
        assert_eq!(
            segs,
            vec![
                "https://cdn.example.com/ep1/1080p/init.mp4",
                "https://cdn.example.com/ep1/1080p/seg_000.ts",
                "https://cdn.example.com/ep1/1080p/seg_001.ts",
            ]
        );
    }

    #[tokio::test]
    async fn parallel_hls_download_preserves_segment_order() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let (ct, body): (&str, Vec<u8>) = if req.contains("GET /index.m3u8") {
                        (
                            "application/vnd.apple.mpegurl",
                            b"#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXTINF:4.0,\nseg1.ts\n#EXTINF:4.0,\nseg2.ts\n#EXTINF:4.0,\nseg3.ts\n".to_vec(),
                        )
                    } else if req.contains("seg0.ts") {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                        ("video/mp2t", b"AAAA".to_vec())
                    } else if req.contains("seg1.ts") {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        ("video/mp2t", b"BBBB".to_vec())
                    } else if req.contains("seg2.ts") {
                        tokio::time::sleep(Duration::from_millis(40)).await;
                        ("video/mp2t", b"CCCC".to_vec())
                    } else {
                        ("video/mp2t", b"DDDD".to_vec())
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });

        let net = NetClient::new(&crate::client::NetConfig {
            https_only: false,
            ..Default::default()
        })
        .unwrap();
        let dir = std::env::temp_dir().join(format!("aniwatch-dl-par-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("ep1.ts");
        let url = format!("http://{addr}/index.m3u8");
        let mut last_pct = 0u8;
        let bytes = download_stream_http(
            &net,
            &url,
            None,
            &dest,
            &CancellationToken::new(),
            |pct, _, _| last_pct = pct,
        )
        .await
        .unwrap();

        assert_eq!(bytes, 16);
        assert_eq!(last_pct, 99);
        assert_eq!(std::fs::read(&dest).unwrap(), b"AAAABBBBCCCCDDDD");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
