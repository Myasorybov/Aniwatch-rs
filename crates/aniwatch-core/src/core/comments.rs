use std::sync::Arc;

use aniwatch_store::CacheLookup;
use aniwatch_types::{CatalogSource, MalId, MediaId, ShikimoriCommentsPage};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::CoreEvent;

use super::{now_unix_ms, CoreHandle};

const SHIKI_TOPIC_ID_TTL_SECS: u64 = 30 * 86_400;
const SHIKI_COMMENTS_TTL_SECS: u64 = 180;
const COMMENTS_PAGE_LIMIT: u8 = 20;

impl CoreHandle {
    /// Loads Shikimori user comments for an anime with SQLite SWR caching.
    pub async fn load_comments(
        &self,
        media_id: MediaId,
        mal_id: Option<MalId>,
        page: u16,
        desc: bool,
    ) -> Result<ShikimoriCommentsPage, CoreError> {
        let page = page.max(1);
        let resolved_mal = match mal_id {
            Some(m) => Some(m),
            None => {
                let db = Arc::clone(&self.0.db);
                tokio::task::spawn_blocking(move || db.lookup_mal_id(media_id)).await??
            }
        }
        .or_else(|| {
            (self.0.effective_catalog_source().0 == CatalogSource::Shikimori)
                .then(|| MalId::new(media_id.as_nonzero()))
        });

        let Some(mal) = resolved_mal else {
            let empty = ShikimoriCommentsPage {
                media_id,
                mal_id: None,
                topic_id: None,
                page,
                desc,
                has_more: false,
                comments: Box::new([]),
            };
            self.0
                .emit(CoreEvent::CommentsLoaded(Arc::new(empty.clone())));
            return Ok(empty);
        };

        let now_ms = now_unix_ms();
        let swr_key = format!("shiki:comments:v1:m{}:p{page}:d{}", mal.get(), u8::from(desc));

        if page <= 3 {
            let db = Arc::clone(&self.0.db);
            let key_clone = swr_key.clone();
            let lookup = tokio::task::spawn_blocking(move || {
                db.swr_get::<ShikimoriCommentsPage>(&key_clone, now_ms)
            })
            .await??;

            match lookup {
                CacheLookup::Fresh(mut cached) => {
                    cached.media_id = media_id;
                    self.0
                        .emit(CoreEvent::CommentsLoaded(Arc::new(cached.clone())));
                    return Ok(cached);
                }
                CacheLookup::Stale(mut cached) => {
                    cached.media_id = media_id;
                    self.0
                        .emit(CoreEvent::CommentsLoaded(Arc::new(cached.clone())));
                    let bg = self.clone();
                    tokio::spawn(async move {
                        let _ = bg
                            .fetch_and_store_comments_network(media_id, mal, page, desc, &swr_key)
                            .await;
                    });
                    return Ok(cached);
                }
                CacheLookup::Miss => {}
            }
        }

        self.fetch_and_store_comments_network(media_id, mal, page, desc, &swr_key)
            .await
    }

    async fn fetch_and_store_comments_network(
        &self,
        media_id: MediaId,
        mal_id: MalId,
        page: u16,
        desc: bool,
        swr_key: &str,
    ) -> Result<ShikimoriCommentsPage, CoreError> {
        let cancel = CancellationToken::new();
        let clients = self.0.clients();
        let topic_key = format!("shiki:topic:v1:m{}", mal_id.get());
        let now_ms = now_unix_ms();

        let db = Arc::clone(&self.0.db);
        let topic_key_clone = topic_key.clone();
        let topic_lookup = tokio::task::spawn_blocking(move || {
            db.swr_get::<u32>(&topic_key_clone, now_ms)
        })
        .await??;

        let topic_id = match topic_lookup {
            CacheLookup::Fresh(tid) => Some(tid),
            CacheLookup::Stale(tid) => Some(tid),
            CacheLookup::Miss => {
                let fetched = clients
                    .shikimori
                    .fetch_anime_topic_id(mal_id, &cancel)
                    .await?;
                self.remember_shiki_mirror(&clients.shikimori).await;
                if let Some(tid) = fetched {
                    let db = Arc::clone(&self.0.db);
                    tokio::task::spawn_blocking(move || {
                        db.swr_set(&topic_key, &tid, now_ms, SHIKI_TOPIC_ID_TTL_SECS, None)
                    })
                    .await??;
                }
                fetched
            }
        };

        let Some(topic_id) = topic_id else {
            let empty = ShikimoriCommentsPage {
                media_id,
                mal_id: Some(mal_id),
                topic_id: None,
                page,
                desc,
                has_more: false,
                comments: Box::new([]),
            };
            self.0
                .emit(CoreEvent::CommentsLoaded(Arc::new(empty.clone())));
            return Ok(empty);
        };

        let (comments, has_more) = clients
            .shikimori
            .fetch_topic_comments(topic_id, page, COMMENTS_PAGE_LIMIT, desc, &cancel)
            .await?;
        self.remember_shiki_mirror(&clients.shikimori).await;

        let result = ShikimoriCommentsPage {
            media_id,
            mal_id: Some(mal_id),
            topic_id: Some(topic_id),
            page,
            desc,
            has_more,
            comments,
        };

        if page <= 3 {
            let db = Arc::clone(&self.0.db);
            let key_owned = swr_key.to_owned();
            let to_store = result.clone();
            let store_ms = now_unix_ms();
            tokio::task::spawn_blocking(move || {
                db.swr_set(&key_owned, &to_store, store_ms, SHIKI_COMMENTS_TTL_SECS, None)
            })
            .await??;
        }

        self.0
            .emit(CoreEvent::CommentsLoaded(Arc::new(result.clone())));
        Ok(result)
    }
}

pub(super) fn comment_error_message(err: &CoreError) -> SmolStr {
    SmolStr::from(err.to_string())
}
