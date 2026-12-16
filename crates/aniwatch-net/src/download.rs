use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use smol_str::SmolStr;
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio_util::sync::CancellationToken;

use crate::client::{validate_stream_url, NetClient};
use crate::error::NetError;

const MAX_PLAYLIST_BYTES: usize = 2 * 1024 * 1024;
const MAX_SEGMENT_BYTES: usize = 64 * 1024 * 1024;
const DOWNLOAD_BUF_BYTES: usize = 256 * 1024;

fn part_path_for(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn is_hls_url(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.to_ascii_lowercase().ends_with(".m3u8")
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
    if is_hls_url(url) {
        download_hls_playlist(net, url, referer, dest, cancel, &mut on_progress).await
    } else {
        download_direct_file(net, url, referer, dest, cancel, &mut on_progress).await
    }
}

async fn fetch_bytes(
    net: &NetClient,
    url: &str,
    referer: Option<&str>,
    max_bytes: usize,
    cancel: &CancellationToken,
) -> Result<(bytes::Bytes, Option<u64>), NetError> {
    if cancel.is_cancelled() {
        return Err(NetError::Cancelled);
    }
    let mut req = net.http().get(url);
    if let Some(ref_url) = referer {
        if !ref_url.is_empty() {
            req = req.header(reqwest::header::REFERER, ref_url);
        }
    }
    let resp = tokio::select! {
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
    let bytes = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(NetError::Cancelled),
        b = NetClient::read_response_limited(resp, max_bytes) => b?,
    };
    Ok((bytes, total))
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
    let mut req = net.http().get(url);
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
        for (idx, seg_url) in segments.into_iter().enumerate() {
            let (seg_bytes, _) =
                fetch_bytes(net, &seg_url, referer, MAX_SEGMENT_BYTES, cancel).await?;
            writer
                .write_all(&seg_bytes)
                .await
                .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?;
            downloaded = downloaded.saturating_add(seg_bytes.len() as u64);
            let pct = (((idx + 1) * 99) / total_segs.max(1)).min(99) as u8;
            if pct != last_pct || last_emit.elapsed() >= Duration::from_millis(250) {
                last_pct = pct;
                last_emit = Instant::now();
                on_progress(pct, downloaded, None);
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
}
