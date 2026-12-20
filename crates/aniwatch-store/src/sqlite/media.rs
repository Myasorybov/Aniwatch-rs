use aniwatch_types::{
    MalId, MediaCard, MediaCardTable, MediaDetail, MediaFormat, MediaId, SafeImageUrl, Score100,
    WatchStatus,
};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use smol_str::SmolStr;

use crate::error::StoreError;

use super::SqliteStore;

const UPSERT_MEDIA_CARD: &str =
    "INSERT INTO media_cards (media_id, mal_id, payload_blob, updated_at_ms)
     VALUES (?1, ?2, ?3, ?4)
     ON CONFLICT(media_id) DO UPDATE SET
         mal_id = excluded.mal_id,
         payload_blob = excluded.payload_blob,
         updated_at_ms = excluded.updated_at_ms";

/// Zero-copy borrowed serialization mirror of `aniwatch_types::MediaCard`.
/// Field order MUST stay identical to `MediaCard` for `postcard` wire parity.
#[derive(Serialize)]
struct MediaCardSer<'a> {
    id: MediaId,
    mal_id: Option<MalId>,
    title: &'a str,
    thumb_url: Option<&'a SafeImageUrl>,
    cover_url: Option<&'a SafeImageUrl>,
    genres: &'a [SmolStr],
    episodes: Option<u16>,
    year: Option<u16>,
    score: Option<Score100>,
    format: MediaFormat,
    watch_status: Option<WatchStatus>,
}

impl SqliteStore {
    /// Inserts or updates a cached `MediaCard`.
    pub fn upsert_media_card(&self, card: &MediaCard, now_ms: u64) -> Result<(), StoreError> {
        let blob = postcard::to_allocvec(card)?;
        let media_id = i64::from(card.id.get());
        let mal_id = card.mal_id.map(|m| i64::from(m.get()));
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);

        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(UPSERT_MEDIA_CARD)?;
        stmt.execute(params![media_id, mal_id, blob, now_i64])?;
        Ok(())
    }

    /// Fetches a cached `MediaCard` by `MediaId`.
    pub fn get_media_card(&self, media_id: MediaId) -> Result<Option<MediaCard>, StoreError> {
        let blob: Option<Vec<u8>> = {
            let conn = self.read_conn();
            let mut stmt = conn.prepare_cached(
                "SELECT payload_blob FROM media_cards WHERE media_id = ?1",
            )?;
            stmt.query_row(params![i64::from(media_id.get())], |r| r.get(0))
                .optional()?
        };
        let Some(b) = blob else {
            return Ok(None);
        };
        self.decode_card_or_evict(media_id, &b, "get_media_card")
    }

    pub(super) fn decode_card_or_evict(
        &self,
        media_id: MediaId,
        bytes: &[u8],
        context: &str,
    ) -> Result<Option<MediaCard>, StoreError> {
        match postcard::from_bytes(bytes) {
            Ok(card) => Ok(Some(card)),
            Err(err) => {
                tracing::warn!(
                    media_id = media_id.get(),
                    context,
                    error = %err,
                    "evicting incompatible or corrupt media_cards entry"
                );
                let conn = self.conn.lock();
                let mut stmt =
                    conn.prepare_cached("DELETE FROM media_cards WHERE media_id = ?1")?;
                stmt.execute(params![i64::from(media_id.get())])?;
                Ok(None)
            }
        }
    }

    /// Inserts or updates a cached `MediaDetail`.
    pub fn upsert_media_detail(&self, detail: &MediaDetail, now_ms: u64) -> Result<(), StoreError> {
        let blob = postcard::to_allocvec(detail)?;
        let media_id = i64::from(detail.card.id.get());
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);

        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO media_details (media_id, payload_blob, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(media_id) DO UPDATE SET
                 payload_blob = excluded.payload_blob,
                 updated_at_ms = excluded.updated_at_ms",
        )?;
        stmt.execute(params![media_id, blob, now_i64])?;
        Ok(())
    }

    /// Fetches a cached `MediaDetail` and its `updated_at_ms` timestamp by `MediaId`.
    pub fn get_media_detail_with_age(
        &self,
        media_id: MediaId,
    ) -> Result<Option<(MediaDetail, u64)>, StoreError> {
        let row: Option<(Vec<u8>, i64)> = {
            let conn = self.read_conn();
            let mut stmt = conn.prepare_cached(
                "SELECT payload_blob, updated_at_ms FROM media_details WHERE media_id = ?1",
            )?;
            stmt.query_row(params![i64::from(media_id.get())], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
        };
        let Some((b, updated_at_i64)) = row else {
            return Ok(None);
        };
        match postcard::from_bytes(&b) {
            Ok(detail) => Ok(Some((detail, u64::try_from(updated_at_i64).unwrap_or(0)))),
            Err(err) => {
                tracing::warn!(
                    media_id = media_id.get(),
                    error = %err,
                    "evicting incompatible or corrupt media_details entry"
                );
                let conn = self.conn.lock();
                let mut stmt =
                    conn.prepare_cached("DELETE FROM media_details WHERE media_id = ?1")?;
                stmt.execute(params![i64::from(media_id.get())])?;
                Ok(None)
            }
        }
    }

    /// Fetches a cached `MediaDetail` by `MediaId`.
    pub fn get_media_detail(&self, media_id: MediaId) -> Result<Option<MediaDetail>, StoreError> {
        Ok(self.get_media_detail_with_age(media_id)?.map(|(d, _)| d))
    }

    /// Batch-upserts all cards in a `MediaCardTable` inside a single SQLite transaction
    /// using a reused serialization buffer (zero per-row `MediaCard` or `Vec<u8>` allocations).
    pub fn upsert_media_card_table(
        &self,
        table: &MediaCardTable,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);
        let mut buf = Vec::with_capacity(512);
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(UPSERT_MEDIA_CARD)?;
            for i in 0..table.len() {
                let Some(card) = table.get(i) else {
                    continue;
                };
                buf.clear();
                let ser = MediaCardSer {
                    id: card.id,
                    mal_id: card.mal_id,
                    title: card.title,
                    thumb_url: card.thumb_url,
                    cover_url: card.cover_url,
                    genres: card.genres,
                    episodes: card.episodes,
                    year: card.year,
                    score: card.score,
                    format: card.format,
                    watch_status: card.watch_status,
                };
                buf = postcard::to_extend(&ser, buf)?;
                stmt.execute(params![
                    i64::from(card.id.get()),
                    card.mal_id.map(|m| i64::from(m.get())),
                    buf.as_slice(),
                    now_i64,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}
