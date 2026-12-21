use aniwatch_types::video::{DownloadStatus, DownloadedEpisode, VideoQuality, VideoSourceKind};
use aniwatch_types::{EpisodeNumber, MediaId, SafeImageUrl};
use rusqlite::{params, OptionalExtension, Row};
use smol_str::SmolStr;

use crate::error::StoreError;

use super::SqliteStore;

fn source_to_u8(src: VideoSourceKind) -> u8 {
    src as u8
}

fn source_from_u8(v: u8) -> VideoSourceKind {
    match v {
        1 => VideoSourceKind::Kodik,
        _ => VideoSourceKind::Aniliberty,
    }
}

fn quality_to_u8(q: VideoQuality) -> u8 {
    q as u8
}

fn quality_from_u8(v: u8) -> VideoQuality {
    match v {
        0 => VideoQuality::Q480,
        1 => VideoQuality::Q720,
        _ => VideoQuality::Q1080,
    }
}

fn status_to_u8(st: DownloadStatus) -> u8 {
    st as u8
}

fn status_from_u8(v: u8) -> DownloadStatus {
    match v {
        0 => DownloadStatus::Queued,
        1 => DownloadStatus::Downloading,
        2 => DownloadStatus::Completed,
        3 => DownloadStatus::Failed,
        _ => DownloadStatus::Cancelled,
    }
}

fn row_to_downloaded(row: &Row<'_>) -> rusqlite::Result<Option<DownloadedEpisode>> {
    let media_raw: u32 = row.get(0)?;
    let ep_raw: u16 = row.get(1)?;
    let Ok(media_id) = MediaId::try_from(media_raw) else {
        return Ok(None);
    };
    let Ok(episode) = EpisodeNumber::try_from(ep_raw) else {
        return Ok(None);
    };
    let source = source_from_u8(row.get::<_, u8>(2)?);
    let translation_id = SmolStr::from(row.get::<_, String>(3)?);
    let translation_title = SmolStr::from(row.get::<_, String>(4)?);
    let quality = quality_from_u8(row.get::<_, u8>(5)?);
    let media_title = SmolStr::from(row.get::<_, String>(6)?);
    let russian_title = row.get::<_, Option<String>>(7)?.map(SmolStr::from);
    let episode_title = SmolStr::from(row.get::<_, String>(8)?);
    let thumb_url = row
        .get::<_, Option<String>>(9)?
        .and_then(|u| SafeImageUrl::try_from(u).ok());
    let file_path = row.get::<_, String>(10)?.into_boxed_str();
    let status = status_from_u8(row.get::<_, u8>(11)?);
    let progress_pct: u8 = row.get::<_, u8>(12)?.min(100);
    let downloaded_bytes: u64 = row.get::<_, i64>(13)?.max(0) as u64;
    let total_bytes: Option<u64> = row
        .get::<_, Option<i64>>(14)?
        .map(|v| v.max(0) as u64);
    let duration_sec: u32 = row.get::<_, u32>(15)?;
    let opening_start_sec: Option<u32> = row.get(16)?;
    let opening_end_sec: Option<u32> = row.get(17)?;
    let error_msg = row.get::<_, Option<String>>(18)?.map(SmolStr::from);
    let created_at_ms: u64 = row.get::<_, i64>(19)?.max(0) as u64;
    let updated_at_ms: u64 = row.get::<_, i64>(20)?.max(0) as u64;

    Ok(Some(DownloadedEpisode {
        media_id,
        episode,
        source,
        translation_id,
        translation_title,
        quality,
        media_title,
        russian_title,
        episode_title,
        thumb_url,
        file_path,
        status,
        progress_pct,
        downloaded_bytes,
        total_bytes,
        duration_sec,
        opening_start_sec,
        opening_end_sec,
        error_msg,
        created_at_ms,
        updated_at_ms,
    }))
}

macro_rules! download_select_sql {
    ($suffix:literal) => {
        concat!(
            "SELECT media_id, episode, source, translation_id, translation_title, quality, ",
            "media_title, russian_title, episode_title, thumb_url, file_path, ",
            "status, progress_pct, downloaded_bytes, total_bytes, duration_sec, ",
            "opening_start_sec, opening_end_sec, error_msg, created_at_ms, updated_at_ms ",
            "FROM downloaded_episodes ",
            $suffix
        )
    };
}

impl SqliteStore {
    pub fn upsert_download(&self, item: &DownloadedEpisode) -> Result<(), StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO downloaded_episodes (
                media_id, episode, source, translation_id, translation_title, quality,
                media_title, russian_title, episode_title, thumb_url, file_path,
                status, progress_pct, downloaded_bytes, total_bytes, duration_sec,
                opening_start_sec, opening_end_sec, error_msg, created_at_ms, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
            ON CONFLICT(media_id, episode) DO UPDATE SET
                source = excluded.source,
                translation_id = excluded.translation_id,
                translation_title = excluded.translation_title,
                quality = excluded.quality,
                media_title = excluded.media_title,
                russian_title = excluded.russian_title,
                episode_title = excluded.episode_title,
                thumb_url = excluded.thumb_url,
                file_path = excluded.file_path,
                status = excluded.status,
                progress_pct = excluded.progress_pct,
                downloaded_bytes = excluded.downloaded_bytes,
                total_bytes = excluded.total_bytes,
                duration_sec = excluded.duration_sec,
                opening_start_sec = excluded.opening_start_sec,
                opening_end_sec = excluded.opening_end_sec,
                error_msg = excluded.error_msg,
                updated_at_ms = excluded.updated_at_ms",
        )?;
        stmt.execute(params![
                item.media_id.get(),
                item.episode.get(),
                source_to_u8(item.source),
                item.translation_id.as_str(),
                item.translation_title.as_str(),
                quality_to_u8(item.quality),
                item.media_title.as_str(),
                item.russian_title.as_deref(),
                item.episode_title.as_str(),
                item.thumb_url.as_ref().map(SafeImageUrl::as_str),
                item.file_path.as_ref(),
                status_to_u8(item.status),
                item.progress_pct,
                item.downloaded_bytes.min(i64::MAX as u64) as i64,
                item.total_bytes.map(|b| b.min(i64::MAX as u64) as i64),
                item.duration_sec,
                item.opening_start_sec,
                item.opening_end_sec,
                item.error_msg.as_deref(),
                item.created_at_ms.min(i64::MAX as u64) as i64,
                item.updated_at_ms.min(i64::MAX as u64) as i64,
            ],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_download_progress(
        &self,
        media_id: MediaId,
        episode: EpisodeNumber,
        status: DownloadStatus,
        progress_pct: u8,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        file_path: Option<&str>,
        error_msg: Option<&str>,
        updated_at_ms: u64,
    ) -> Result<(), StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "UPDATE downloaded_episodes
             SET status = ?3,
                 progress_pct = ?4,
                 downloaded_bytes = ?5,
                 total_bytes = COALESCE(?6, total_bytes),
                 file_path = COALESCE(?7, file_path),
                 error_msg = ?8,
                 updated_at_ms = ?9
             WHERE media_id = ?1 AND episode = ?2",
        )?;
        stmt.execute(params![
                media_id.get(),
                episode.get(),
                status_to_u8(status),
                progress_pct.min(100),
                downloaded_bytes.min(i64::MAX as u64) as i64,
                total_bytes.map(|b| b.min(i64::MAX as u64) as i64),
                file_path,
                error_msg,
                updated_at_ms.min(i64::MAX as u64) as i64,
            ],
        )?;
        Ok(())
    }

    pub fn get_download(
        &self,
        media_id: MediaId,
        episode: EpisodeNumber,
    ) -> Result<Option<DownloadedEpisode>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(download_select_sql!(
            "WHERE media_id = ?1 AND episode = ?2"
        ))?;
        let row = stmt
            .query_row(params![media_id.get(), episode.get()], row_to_downloaded)
            .optional()?;
        Ok(row.flatten())
    }

    pub fn list_downloads(&self) -> Result<Vec<DownloadedEpisode>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(download_select_sql!(
            "ORDER BY updated_at_ms DESC, media_id ASC, episode ASC"
        ))?;
        let rows = stmt.query_map([], row_to_downloaded)?;
        let mut out = Vec::new();
        for row in rows {
            if let Some(item) = row? {
                out.push(item);
            }
        }
        Ok(out)
    }

    /// Counts completed downloaded episodes using the `idx_downloads_status` index (zero row allocations).
    pub fn count_completed_downloads(&self) -> Result<u32, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT COUNT(*) FROM downloaded_episodes WHERE status = ?1",
        )?;
        let count: i64 = stmt.query_row(params![status_to_u8(DownloadStatus::Completed)], |r| r.get(0))?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    pub fn list_downloads_for_media(
        &self,
        media_id: MediaId,
    ) -> Result<Vec<DownloadedEpisode>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(download_select_sql!(
            "WHERE media_id = ?1 ORDER BY episode ASC"
        ))?;
        let rows = stmt.query_map(params![media_id.get()], row_to_downloaded)?;
        let mut out = Vec::new();
        for row in rows {
            if let Some(item) = row? {
                out.push(item);
            }
        }
        Ok(out)
    }

    pub fn delete_download(
        &self,
        media_id: MediaId,
        episode: EpisodeNumber,
    ) -> Result<Option<String>, StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "DELETE FROM downloaded_episodes WHERE media_id = ?1 AND episode = ?2 RETURNING file_path",
        )?;
        stmt.query_row(params![media_id.get(), episode.get()], |r| r.get(0))
            .optional()
            .map_err(Into::into)
    }

    pub fn mark_interrupted_downloads_failed(&self, now_ms: u64) -> Result<usize, StoreError> {
        let conn = self.conn.lock();
        let changed = conn.execute(
            "UPDATE downloaded_episodes
             SET status = ?1,
                 error_msg = 'Прервано при закрытии приложения',
                 updated_at_ms = ?2
             WHERE status IN (?3, ?4)",
            params![
                status_to_u8(DownloadStatus::Failed),
                now_ms.min(i64::MAX as u64) as i64,
                status_to_u8(DownloadStatus::Queued),
                status_to_u8(DownloadStatus::Downloading),
            ],
        )?;
        Ok(changed)
    }
}
