use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aniwatch_net::{download::part_path_for, download_stream_http, is_hls_playlist_url};
use aniwatch_store::StoredProxyMode;
use aniwatch_types::{
    DownloadEpisodeRequest, DownloadStatus, DownloadedEpisode, EpisodeNumber, MediaId, VideoQuality,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::CoreEvent;

use super::{now_unix_ms, CoreHandle};

const DOWNLOAD_PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(350);

impl CoreHandle {
    #[must_use]
    pub fn downloads_dir(&self) -> &Path {
        &self.0.downloads_dir
    }

    pub fn list_downloads(&self) -> Result<Vec<DownloadedEpisode>, CoreError> {
        Ok(self.0.db.list_downloads()?)
    }

    pub fn get_completed_download(
        &self,
        media_id: MediaId,
        episode: EpisodeNumber,
    ) -> Result<Option<DownloadedEpisode>, CoreError> {
        let Some(item) = self.0.db.get_download(media_id, episode)? else {
            return Ok(None);
        };
        if item.status == DownloadStatus::Completed && Path::new(item.file_path.as_ref()).is_file()
        {
            Ok(Some(item))
        } else {
            Ok(None)
        }
    }

    pub(super) fn emit_downloads_snapshot(&self) {
        if let Ok(list) = self.0.db.list_downloads() {
            self.0
                .emit(CoreEvent::DownloadsUpdated(list.into_boxed_slice()));
        }
    }

    pub fn enqueue_download(&self, req: DownloadEpisodeRequest) -> Result<(), CoreError> {
        let now_ms = now_unix_ms();
        if let Some(existing) = self.0.db.get_download(req.media_id, req.episode)? {
            if matches!(
                existing.status,
                DownloadStatus::Queued | DownloadStatus::Downloading
            ) {
                return Ok(());
            }
            if existing.status == DownloadStatus::Completed
                && Path::new(existing.file_path.as_ref()).is_file()
            {
                self.emit_downloads_snapshot();
                return Ok(());
            }
        }

        let target_path = episode_target_path(
            &self.0.downloads_dir,
            req.media_id,
            req.episode,
            req.quality,
            "mp4",
        );
        let item = DownloadedEpisode {
            media_id: req.media_id,
            episode: req.episode,
            source: req.source,
            translation_id: req.translation_id.clone(),
            translation_title: req.translation_title.clone(),
            quality: req.quality,
            media_title: req.media_title.clone(),
            russian_title: req.russian_title.clone(),
            episode_title: req.episode_title.clone(),
            thumb_url: req.thumb_url.clone(),
            file_path: target_path.to_string_lossy().into_owned().into_boxed_str(),
            status: DownloadStatus::Queued,
            progress_pct: 0,
            downloaded_bytes: 0,
            total_bytes: None,
            duration_sec: req.duration_sec,
            opening_start_sec: req.opening_start_sec,
            opening_end_sec: req.opening_end_sec,
            error_msg: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        self.0.db.upsert_download(&item)?;
        self.emit_downloads_snapshot();

        let cancel = CancellationToken::new();
        {
            let mut cancels = self.0.download_cancels.lock();
            if let Some(prev) = cancels.insert((req.media_id, req.episode), cancel.clone()) {
                prev.cancel();
            }
        }

        let Some(rt) = self.0.runtime_handle() else {
            return Ok(());
        };
        let handle = self.clone();
        rt.spawn(async move {
            handle.run_download_worker(req, target_path, cancel).await;
        });
        Ok(())
    }

    pub fn enqueue_season_downloads(
        &self,
        requests: &[DownloadEpisodeRequest],
    ) -> Result<(), CoreError> {
        for req in requests {
            self.enqueue_download(req.clone())?;
        }
        Ok(())
    }

    pub fn cancel_download(
        &self,
        media_id: MediaId,
        episode: EpisodeNumber,
    ) -> Result<(), CoreError> {
        if let Some(tok) = self.0.download_cancels.lock().remove(&(media_id, episode)) {
            tok.cancel();
        }
        let _ = self.0.db.update_download_progress(
            media_id,
            episode,
            DownloadStatus::Cancelled,
            0,
            0,
            None,
            None,
            Some("Отменено пользователем"),
            now_unix_ms(),
        );
        self.emit_downloads_snapshot();
        Ok(())
    }

    pub fn delete_download(
        &self,
        media_id: MediaId,
        episode: EpisodeNumber,
    ) -> Result<(), CoreError> {
        if let Some(tok) = self.0.download_cancels.lock().remove(&(media_id, episode)) {
            tok.cancel();
        }
        if let Some(path_str) = self.0.db.delete_download(media_id, episode)? {
            let p = PathBuf::from(&path_str);
            let _ = std::fs::remove_file(&p);
            let part = part_path_for(&p);
            let _ = std::fs::remove_file(&part);
        }
        self.emit_downloads_snapshot();
        Ok(())
    }

    pub fn retry_download(
        &self,
        media_id: MediaId,
        episode: EpisodeNumber,
    ) -> Result<(), CoreError> {
        let Some(item) = self.0.db.get_download(media_id, episode)? else {
            return Ok(());
        };
        let req = DownloadEpisodeRequest {
            media_id: item.media_id,
            mal_id: self.0.db.lookup_mal_id(item.media_id)?,
            episode: item.episode,
            source: item.source,
            translation_id: item.translation_id,
            translation_title: item.translation_title,
            quality: item.quality,
            media_title: item.media_title,
            russian_title: item.russian_title,
            episode_title: item.episode_title,
            thumb_url: item.thumb_url,
            duration_sec: item.duration_sec,
            opening_start_sec: item.opening_start_sec,
            opening_end_sec: item.opening_end_sec,
        };
        self.enqueue_download(req)
    }

    async fn run_download_worker(
        &self,
        req: DownloadEpisodeRequest,
        target_mp4: PathBuf,
        cancel: CancellationToken,
    ) {
        let permit = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                self.finish_download_cancelled(req.media_id, req.episode);
                return;
            }
            p = self.0.download_sem.acquire() => match p {
                Ok(p) => p,
                Err(_) => return,
            }
        };

        if cancel.is_cancelled() {
            drop(permit);
            self.finish_download_cancelled(req.media_id, req.episode);
            return;
        }

        let _ = self.0.db.update_download_progress(
            req.media_id,
            req.episode,
            DownloadStatus::Downloading,
            0,
            0,
            None,
            None,
            None,
            now_unix_ms(),
        );
        self.emit_downloads_snapshot();

        if let Some(parent) = target_mp4.parent() {
            if let Err(err) = tokio::fs::create_dir_all(parent).await {
                self.finish_download_failed(req.media_id, req.episode, &err.to_string());
                drop(permit);
                return;
            }
        }

        // Ensure video sources are cached (e.g. when retrying after app restart).
        let mut stream_res = self
            .resolve_stream_inner(
                req.media_id,
                req.source,
                &req.translation_id,
                req.episode,
                req.quality,
                false,
                &cancel,
            )
            .await;
        if stream_res.is_err() && !cancel.is_cancelled() {
            let _ = self
                .load_video_sources_inner(req.media_id, req.mal_id, &req.media_title, false, &cancel)
                .await;
            stream_res = self
                .resolve_stream_inner(
                    req.media_id,
                    req.source,
                    &req.translation_id,
                    req.episode,
                    req.quality,
                    false,
                    &cancel,
                )
                .await;
        }

        let stream = match stream_res {
            Ok(s) => s,
            Err(err) if err.is_cancelled() => {
                self.finish_download_cancelled(req.media_id, req.episode);
                drop(permit);
                return;
            }
            Err(err) => {
                self.finish_download_failed(req.media_id, req.episode, &err.to_string());
                drop(permit);
                return;
            }
        };

        let proxy_env = self.resolve_proxy_env();
        let part_mp4 = part_path_for(&target_mp4);
        let duration_hint = if req.duration_sec > 0 {
            req.duration_sec
        } else {
            1440
        };

        let hls_proxy_session = if is_hls_playlist_url(stream.url.as_str()) {
            self.start_hls_proxy_session(&stream.url, stream.referer.as_deref(), 0)
        } else {
            None
        };
        let is_proxied = hls_proxy_session.is_some();
        let ffmpeg_input_url = hls_proxy_session
            .as_ref()
            .map_or(stream.url.as_str(), aniwatch_net::HlsProxySession::local_url);
        let ffmpeg_referer = if is_proxied {
            None
        } else {
            stream.referer.as_deref()
        };
        let ffmpeg_proxy_env = if is_proxied {
            None
        } else {
            proxy_env.as_deref()
        };

        let ffmpeg_res = self
            .run_ffmpeg_remux(
                req.media_id,
                req.episode,
                ffmpeg_input_url,
                ffmpeg_referer,
                &part_mp4,
                duration_hint,
                ffmpeg_proxy_env,
                is_proxied,
                &cancel,
                true,
            )
            .await;

        let final_path = match ffmpeg_res {
            Ok(bytes) => {
                if tokio::fs::rename(&part_mp4, &target_mp4).await.is_ok() {
                    Some((target_mp4.clone(), bytes))
                } else {
                    None
                }
            }
            Err(FfmpegOutcome::Cancelled) => {
                drop(hls_proxy_session);
                let _ = tokio::fs::remove_file(&part_mp4).await;
                self.finish_download_cancelled(req.media_id, req.episode);
                drop(permit);
                return;
            }
            Err(FfmpegOutcome::MuxFailed) => {
                let _ = tokio::fs::remove_file(&part_mp4).await;
                let target_mkv = target_mp4.with_extension("mkv");
                let part_mkv = part_path_for(&target_mkv);
                match self
                    .run_ffmpeg_remux(
                        req.media_id,
                        req.episode,
                        ffmpeg_input_url,
                        ffmpeg_referer,
                        &part_mkv,
                        duration_hint,
                        ffmpeg_proxy_env,
                        is_proxied,
                        &cancel,
                        false,
                    )
                    .await
                {
                    Ok(bytes) => {
                        if tokio::fs::rename(&part_mkv, &target_mkv).await.is_ok() {
                            Some((target_mkv, bytes))
                        } else {
                            None
                        }
                    }
                    Err(FfmpegOutcome::Cancelled) => {
                        drop(hls_proxy_session);
                        let _ = tokio::fs::remove_file(&part_mkv).await;
                        self.finish_download_cancelled(req.media_id, req.episode);
                        drop(permit);
                        return;
                    }
                    Err(_) => {
                        let _ = tokio::fs::remove_file(&part_mkv).await;
                        None
                    }
                }
            }
            Err(FfmpegOutcome::NotAvailable) => None,
        };
        drop(hls_proxy_session);

        let resolved_final = match final_path {
            Some(v) => Ok(v),
            None => {
                let ext = if is_hls_playlist_url(stream.url.as_str()) {
                    "ts"
                } else {
                    "mp4"
                };
                let target_ts = target_mp4.with_extension(ext);
                let part_ts = part_path_for(&target_ts);
                let net = Arc::clone(&self.0.clients().net);
                let mut last_emit = Instant::now();
                let res = download_stream_http(
                    &net,
                    stream.url.as_str(),
                    stream.referer.as_deref(),
                    &part_ts,
                    &cancel,
                    |pct, downloaded, total| {
                        if last_emit.elapsed() >= DOWNLOAD_PROGRESS_EMIT_INTERVAL {
                            last_emit = Instant::now();
                            let _ = self.0.db.update_download_progress(
                                req.media_id,
                                req.episode,
                                DownloadStatus::Downloading,
                                pct,
                                downloaded,
                                total,
                                None,
                                None,
                                now_unix_ms(),
                            );
                            self.emit_downloads_snapshot();
                        }
                    },
                )
                .await;
                match res {
                    Ok(bytes) if bytes > 0 => {
                        if let Err(err) = tokio::fs::rename(&part_ts, &target_ts).await {
                            Err(err.to_string())
                        } else {
                            Ok((target_ts, bytes))
                        }
                    }
                    Ok(_) => {
                        let _ = tokio::fs::remove_file(&part_ts).await;
                        Err("Пустой видеофайл".to_owned())
                    }
                    Err(err) => {
                        let _ = tokio::fs::remove_file(&part_ts).await;
                        Err(err.to_string())
                    }
                }
            }
        };

        self.0.download_cancels.lock().remove(&(req.media_id, req.episode));
        drop(permit);

        match resolved_final {
            Ok((path, bytes)) => {
                let path_str = path.to_string_lossy().into_owned();
                let _ = self.0.db.update_download_progress(
                    req.media_id,
                    req.episode,
                    DownloadStatus::Completed,
                    100,
                    bytes,
                    Some(bytes),
                    Some(&path_str),
                    None,
                    now_unix_ms(),
                );
                self.emit_downloads_snapshot();
            }
            Err(err) => {
                if cancel.is_cancelled() {
                    self.finish_download_cancelled(req.media_id, req.episode);
                } else {
                    self.finish_download_failed(req.media_id, req.episode, &err);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_ffmpeg_remux(
        &self,
        media_id: MediaId,
        episode: EpisodeNumber,
        url: &str,
        referer: Option<&str>,
        dest_part: &Path,
        duration_hint_sec: u32,
        proxy_url: Option<&str>,
        is_proxied: bool,
        cancel: &CancellationToken,
        mp4_faststart: bool,
    ) -> Result<u64, FfmpegOutcome> {
        let mut cmd = Command::new("ffmpeg");
        cmd.arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .arg("-progress")
            .arg("pipe:1")
            .arg("-nostats")
            .arg("-y");

        if is_proxied {
            cmd.env("NO_PROXY", "127.0.0.1,localhost")
                .env("no_proxy", "127.0.0.1,localhost");
        } else {
            let mut headers = String::new();
            if let Some(ref_url) = referer {
                if !ref_url.is_empty() {
                    headers.push_str("Referer: ");
                    headers.push_str(ref_url);
                    headers.push_str("\r\n");
                }
            }
            headers.push_str("User-Agent: Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36\r\n");
            cmd.arg("-headers").arg(headers);
            cmd.arg("-http_persistent").arg("1");
        }
        cmd.arg("-i").arg(url).arg("-c").arg("copy");
        if mp4_faststart {
            cmd.arg("-movflags").arg("+faststart");
        }
        cmd.arg(dest_part)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        if let Some(proxy) = proxy_url {
            cmd.env("http_proxy", proxy)
                .env("https_proxy", proxy)
                .env("HTTP_PROXY", proxy)
                .env("HTTPS_PROXY", proxy);
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(FfmpegOutcome::NotAvailable);
            }
            Err(_) => return Err(FfmpegOutcome::MuxFailed),
        };

        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill().await;
            return Err(FfmpegOutcome::MuxFailed);
        };
        let mut lines = BufReader::new(stdout).lines();
        let mut out_time_us: u64 = 0;
        let mut total_size: u64 = 0;
        let mut last_emit = Instant::now();
        let dur_us = u64::from(duration_hint_sec.max(60)) * 1_000_000;

        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    let _ = child.kill().await;
                    return Err(FfmpegOutcome::Cancelled);
                }
                line_res = lines.next_line() => {
                    match line_res {
                        Ok(Some(line)) => {
                            if let Some(val) = line.strip_prefix("out_time_us=") {
                                if let Ok(us) = val.trim().parse::<u64>() {
                                    out_time_us = us;
                                }
                            } else if let Some(val) = line.strip_prefix("total_size=") {
                                if let Ok(sz) = val.trim().parse::<u64>() {
                                    total_size = sz;
                                }
                            } else if line.starts_with("progress=") && last_emit.elapsed() >= DOWNLOAD_PROGRESS_EMIT_INTERVAL {
                                last_emit = Instant::now();
                                let pct = ((out_time_us.saturating_mul(99)) / dur_us.max(1)).min(99) as u8;
                                let _ = self.0.db.update_download_progress(
                                    media_id,
                                    episode,
                                    DownloadStatus::Downloading,
                                    pct,
                                    total_size,
                                    None,
                                    None,
                                    None,
                                    now_unix_ms(),
                                );
                                self.emit_downloads_snapshot();
                            }
                        }
                        Ok(None) | Err(_) => break,
                    }
                }
            }
        }

        let status = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let _ = child.kill().await;
                return Err(FfmpegOutcome::Cancelled);
            }
            st = child.wait() => st,
        };

        match status {
            Ok(st) if st.success() => {
                let meta_len = tokio::fs::metadata(dest_part)
                    .await
                    .map(|m| m.len())
                    .unwrap_or(total_size);
                if meta_len > 0 {
                    Ok(meta_len)
                } else {
                    Err(FfmpegOutcome::MuxFailed)
                }
            }
            _ => Err(FfmpegOutcome::MuxFailed),
        }
    }

    fn resolve_proxy_env(&self) -> Option<String> {
        let cfg = self.0.db.get_proxy_config().ok()?;
        match cfg.mode {
            StoredProxyMode::Http | StoredProxyMode::Socks5 if !cfg.url.is_empty() => {
                Some(cfg.url.to_string())
            }
            _ => None,
        }
    }

    fn finish_download_cancelled(&self, media_id: MediaId, episode: EpisodeNumber) {
        self.0.download_cancels.lock().remove(&(media_id, episode));
        let _ = self.0.db.update_download_progress(
            media_id,
            episode,
            DownloadStatus::Cancelled,
            0,
            0,
            None,
            None,
            Some("Отменено"),
            now_unix_ms(),
        );
        self.emit_downloads_snapshot();
    }

    fn finish_download_failed(&self, media_id: MediaId, episode: EpisodeNumber, msg: &str) {
        self.0.download_cancels.lock().remove(&(media_id, episode));
        let truncated: String = msg.chars().take(180).collect();
        let _ = self.0.db.update_download_progress(
            media_id,
            episode,
            DownloadStatus::Failed,
            0,
            0,
            None,
            None,
            Some(&truncated),
            now_unix_ms(),
        );
        self.emit_downloads_snapshot();
    }
}

enum FfmpegOutcome {
    NotAvailable,
    MuxFailed,
    Cancelled,
}

fn episode_target_path(
    base_dir: &Path,
    media_id: MediaId,
    episode: EpisodeNumber,
    quality: VideoQuality,
    ext: &str,
) -> PathBuf {
    base_dir
        .join(media_id.get().to_string())
        .join(format!("ep_{:04}_{}p.{ext}", episode.get(), quality.height_px()))
}
