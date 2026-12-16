use std::sync::Arc;

use aniwatch_types::soa::CollectionTable;
use aniwatch_types::video::WatchPosition;
use aniwatch_types::{
    CollectionEntry, EpisodeNumber, MediaId, OAuthProvider, WatchStatus,
};
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::CoreEvent;

use super::{now_unix_ms, CoreHandle};

impl CoreHandle {
    /// Saves episode watch position to SQLite and auto-advances `CollectionEntry.progress`
    /// when `duration_sec > 60` and `position_sec * 100 >= duration_sec * 85`.
    pub fn save_watch_position(
        &self,
        media_id: MediaId,
        episode: EpisodeNumber,
        position_sec: u32,
        duration_sec: u32,
    ) -> Result<(), CoreError> {
        let now_ms = now_unix_ms();
        self.0.db.upsert_watch_position(&WatchPosition {
            media_id,
            episode,
            position_sec,
            duration_sec,
            updated_at_ms: now_ms,
        })?;

        let watched = duration_sec > 60
            && u64::from(position_sec) * 100 >= u64::from(duration_sec) * 85;
        if watched {
            let existing = self.0.db.get_collection_entry(media_id)?;
            let ep_num = episode.get();
            let should_advance = existing
                .as_ref()
                .is_none_or(|e| ep_num > e.progress);
            if should_advance {
                let entry = CollectionEntry {
                    media_id,
                    mal_id: existing.as_ref().and_then(|e| e.mal_id),
                    status: existing
                        .as_ref()
                        .map_or(WatchStatus::Watching, |e| e.status),
                    progress: ep_num,
                    score: existing.and_then(|e| e.score),
                    updated_at_ms: now_ms,
                };
                self.upsert_collection(&entry)?;
            }
        }
        Ok(())
    }

    pub fn list_collection(&self) -> Result<Vec<CollectionEntry>, CoreError> {
        Ok(self.0.db.list_collection()?)
    }

    pub fn load_collection_table(&self) -> Result<CollectionTable, CoreError> {
        Ok(self.0.db.load_collection_table()?)
    }

    pub fn upsert_collection(&self, entry: &CollectionEntry) -> Result<(), CoreError> {
        self.0.db.upsert_collection(entry)?;
        let table = self.0.db.load_collection_table()?;
        self.0
            .emit(CoreEvent::CollectionUpdated(Arc::new(table)));
        self.spawn_background_push(entry.clone());
        Ok(())
    }

    fn spawn_background_push(&self, entry: CollectionEntry) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let core = self.clone();
        handle.spawn(async move {
            let cancel = CancellationToken::new();
            let clients = core.0.clients();
            let db = Arc::clone(&core.0.db);
            let media_id = entry.media_id;
            let existing_mal = entry.mal_id;
            let Ok(Ok((al_tok_opt, sh_tok_opt, resolved_mal))) =
                tokio::task::spawn_blocking(move || -> Result<_, aniwatch_store::StoreError> {
                    let al = db
                        .load_oauth_token(OAuthProvider::AniList)?
                        .and_then(|(_, tok, _, _)| tok);
                    let sh = db
                        .load_oauth_token(OAuthProvider::Shikimori)?
                        .and_then(|(prof, tok, _, _)| tok.map(|t| (prof.user_id, t)));
                    let mal = match existing_mal {
                        Some(m) => Some(m),
                        None if sh.is_some() => db.lookup_mal_id(media_id)?,
                        None => None,
                    };
                    Ok((al, sh, mal))
                })
                .await
            else {
                return;
            };

            if let Some(al_tok) = al_tok_opt {
                if let Err(err) = clients
                    .oauth
                    .push_anilist_entry(&al_tok, &entry, &cancel)
                    .await
                {
                    tracing::warn!(%err, "background AniList entry push failed");
                }
            }
            if let Some((user_id, sh_tok)) = sh_tok_opt {
                if let Some(mal_id) = resolved_mal {
                    if let Err(err) = clients
                        .oauth
                        .push_shikimori_rate(user_id, mal_id, &sh_tok, &entry, &cancel)
                        .await
                    {
                        tracing::warn!(%err, "background Shikimori rate push failed");
                    }
                } else {
                    tracing::warn!(
                        media_id = entry.media_id.get(),
                        "skipping Shikimori rate push: unknown MAL ID"
                    );
                }
            }
        });
    }

    pub fn delete_collection(&self, media_id: MediaId) -> Result<bool, CoreError> {
        let deleted = self.0.db.delete_collection(media_id)?;
        let table = self.0.db.load_collection_table()?;
        self.0
            .emit(CoreEvent::CollectionUpdated(Arc::new(table)));
        Ok(deleted)
    }

    pub fn set_watch_status(
        &self,
        media_id: MediaId,
        status: WatchStatus,
        progress: u16,
    ) -> Result<(), CoreError> {
        let existing = self.0.db.get_collection_entry(media_id)?;
        let entry = CollectionEntry {
            media_id,
            mal_id: existing.as_ref().and_then(|e| e.mal_id),
            status,
            progress,
            score: existing.and_then(|e| e.score),
            updated_at_ms: now_unix_ms(),
        };
        self.upsert_collection(&entry)
    }

    pub async fn load_watch_history(&self) -> Result<(), CoreError> {
        let db = Arc::clone(&self.0.db);
        let history =
            tokio::task::spawn_blocking(move || db.list_recent_watch_history(50)).await??;
        self.0
            .emit(CoreEvent::WatchHistoryLoaded(history.into_boxed_slice()));
        Ok(())
    }
}
