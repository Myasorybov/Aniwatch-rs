use std::collections::HashMap;
use std::sync::Arc;

use aniwatch_net::NetError;
use aniwatch_types::soa::{CollectionTable, MediaCardTable};
use aniwatch_types::video::WatchPosition;
use aniwatch_types::{
    CatalogSort, CatalogSource, CollectionEntry, EpisodeNumber, MalId, MediaCard, MediaId,
    OAuthProvider, SearchFilter, SharedCollectionEntry, SharedCollectionItem,
    SharedCollectionPayload, SharedCollectionSnapshot, WatchStatus,
};
use smol_str::SmolStr;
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
        self.0.notify_wifi_local_change();

        if super::video::episode_watched(position_sec, duration_sec) {
            let existing = self.0.db.get_collection_entry(media_id)?;
            let ep_num = episode.get();
            let should_advance = existing.as_ref().is_none_or(|e| ep_num > e.progress);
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
        self.0.emit(CoreEvent::CollectionUpdated(Arc::new(table)));
        self.0.notify_wifi_local_change();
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

            let mut failed = false;
            if let Some(al_tok) = al_tok_opt {
                if let Err(err) = clients
                    .oauth
                    .push_anilist_entry(&al_tok, &entry, &cancel)
                    .await
                {
                    failed = true;
                    tracing::warn!(%err, "background AniList entry push failed; queuing retry");
                }
            }
            if let Some((user_id, sh_tok)) = sh_tok_opt {
                if let Some(mal_id) = resolved_mal {
                    if let Err(err) = clients
                        .oauth
                        .push_shikimori_rate(user_id, mal_id, &sh_tok, &entry, &cancel)
                        .await
                    {
                        failed = true;
                        tracing::warn!(%err, "background Shikimori rate push failed; queuing retry");
                    }
                } else {
                    tracing::warn!(
                        media_id = entry.media_id.get(),
                        "skipping Shikimori rate push: unknown MAL ID"
                    );
                }
            }
            if failed {
                let db = Arc::clone(&core.0.db);
                if let Ok(Ok(count)) = tokio::task::spawn_blocking(move || {
                    let mut ids = db.get_pending_sync_ids()?;
                    if !ids.contains(&media_id) {
                        ids.push(media_id);
                        db.set_pending_sync_ids(&ids, now_unix_ms())?;
                    }
                    Ok::<_, aniwatch_store::StoreError>(u32::try_from(ids.len()).unwrap_or(u32::MAX))
                })
                .await
                {
                    core.0.emit(CoreEvent::PendingSyncCountChanged(count));
                }
            }
        });
    }

    /// Retries any collection updates that failed to push to AniList/Shikimori while offline.
    pub async fn flush_pending_sync(&self) -> Result<u32, CoreError> {
        let db = Arc::clone(&self.0.db);
        let (pending, al_tok_opt, sh_tok_opt, entries) = tokio::task::spawn_blocking(
            move || -> Result<_, aniwatch_store::StoreError> {
                let pending = db.get_pending_sync_ids()?;
                if pending.is_empty() {
                    return Ok((pending, None, None, Vec::new()));
                }
                let al = db
                    .load_oauth_token(OAuthProvider::AniList)?
                    .and_then(|(_, tok, _, _)| tok);
                let sh = db
                    .load_oauth_token(OAuthProvider::Shikimori)?
                    .and_then(|(prof, tok, _, _)| tok.map(|t| (prof.user_id, t)));
                let mut rows = Vec::with_capacity(pending.len());
                for &id in &pending {
                    if let Some(entry) = db.get_collection_entry(id)? {
                        let mal = match entry.mal_id {
                            Some(m) => Some(m),
                            None if sh.is_some() => db.lookup_mal_id(id)?,
                            None => None,
                        };
                        rows.push((entry, mal));
                    }
                }
                Ok((pending, al, sh, rows))
            },
        )
        .await??;

        if pending.is_empty() || (al_tok_opt.is_none() && sh_tok_opt.is_none()) {
            return Ok(u32::try_from(pending.len()).unwrap_or(u32::MAX));
        }

        let cancel = CancellationToken::new();
        let clients = self.0.clients();
        let mut remaining = Vec::new();
        for (entry, resolved_mal) in entries {
            let mut ok = true;
            if let Some(ref al_tok) = al_tok_opt {
                if clients
                    .oauth
                    .push_anilist_entry(al_tok, &entry, &cancel)
                    .await
                    .is_err()
                {
                    ok = false;
                }
            }
            if let Some((user_id, ref sh_tok)) = sh_tok_opt {
                if let Some(mal_id) = resolved_mal {
                    if clients
                        .oauth
                        .push_shikimori_rate(user_id, mal_id, sh_tok, &entry, &cancel)
                        .await
                        .is_err()
                    {
                        ok = false;
                    }
                }
            }
            if !ok {
                remaining.push(entry.media_id);
            }
        }

        let db = Arc::clone(&self.0.db);
        let rem_len = u32::try_from(remaining.len()).unwrap_or(u32::MAX);
        tokio::task::spawn_blocking(move || db.set_pending_sync_ids(&remaining, now_unix_ms()))
            .await??;
        self.0.emit(CoreEvent::PendingSyncCountChanged(rem_len));
        Ok(rem_len)
    }

    pub fn batch_set_watch_status(
        &self,
        media_ids: &[MediaId],
        status: WatchStatus,
    ) -> Result<usize, CoreError> {
        let changed = self
            .0
            .db
            .batch_set_watch_status(media_ids, status, now_unix_ms())?;
        if changed > 0 {
            let table = self.0.db.load_collection_table()?;
            self.0.emit(CoreEvent::CollectionUpdated(Arc::new(table)));
            self.0.notify_wifi_local_change();
            for &id in media_ids {
                if let Ok(Some(entry)) = self.0.db.get_collection_entry(id) {
                    self.spawn_background_push(entry);
                }
            }
        }
        Ok(changed)
    }

    pub fn batch_delete_collection(&self, media_ids: &[MediaId]) -> Result<usize, CoreError> {
        let changed = self.0.db.batch_delete_collection(media_ids)?;
        if changed > 0 {
            let table = self.0.db.load_collection_table()?;
            self.0.emit(CoreEvent::CollectionUpdated(Arc::new(table)));
            self.0.notify_wifi_local_change();
        }
        Ok(changed)
    }

    pub fn get_library_insights(&self) -> Result<aniwatch_types::LibraryInsights, CoreError> {
        Ok(self.0.db.compute_library_insights()?)
    }

    /// Loads personalized recommendations based on top weighted genres from the user's collection.
    /// Uses SQLite SWR caching (6h TTL), singleflight deduplication, circuit-breaker routing,
    /// and the background API lane.
    pub async fn load_personal_recommendations(&self) -> Result<MediaCardTable, CoreError> {
        const RECOMMENDATIONS_TTL_SECS: u64 = 6 * 60 * 60;

        let db = Arc::clone(&self.0.db);
        let (insights, existing_ids) = tokio::task::spawn_blocking(move || {
            let insights = db.compute_library_insights()?;
            let existing: std::collections::HashSet<MediaId> = db
                .list_collection()?
                .into_iter()
                .map(|e| e.media_id)
                .collect();
            Ok::<_, aniwatch_store::StoreError>((insights, existing))
        })
        .await??;

        let genres: smallvec::SmallVec<[SmolStr; 4]> =
            insights.recommended_genres.into_iter().take(2).collect();
        if genres.is_empty() {
            let empty = MediaCardTable::default();
            self.0
                .emit(CoreEvent::RecommendationsLoaded(Arc::new(empty.clone())));
            return Ok(empty);
        }

        let route = self.0.catalog_route();
        let genre_key = genres
            .iter()
            .map(SmolStr::as_str)
            .collect::<Vec<_>>()
            .join(",");
        let cache_key = SmolStr::from(format!(
            "recommendations:v1:s{}:c{}:{genre_key}",
            route.active as u8,
            u8::from(route.censored),
        ));
        let now_ms = now_unix_ms();

        let filter_existing = |raw: &MediaCardTable| -> MediaCardTable {
            let mut filtered = MediaCardTable::with_capacity(raw.len().min(14));
            for i in 0..raw.len() {
                let id = raw.ids[i];
                if existing_ids.contains(&id) {
                    continue;
                }
                if let Some(card) = raw.to_card(i) {
                    filtered.push(card, raw.russian_titles[i].clone());
                }
                if filtered.len() >= 14 {
                    break;
                }
            }
            filtered
        };

        let db_read = Arc::clone(&self.0.db);
        let key_read = cache_key.clone();
        let cached = tokio::task::spawn_blocking(move || {
            let mut hit = db_read
                .swr_get::<MediaCardTable>(key_read.as_str(), now_ms)?
                .into_hit();
            if let Some((table, _)) = &mut hit {
                let _ = db_read.enrich_cards_with_russian_titles(table);
            }
            Ok::<_, aniwatch_store::StoreError>(hit)
        })
        .await??;

        if let Some((table, stale)) = cached {
            let filtered = filter_existing(&table);
            self.0
                .emit(CoreEvent::RecommendationsLoaded(Arc::new(filtered.clone())));
            if !stale {
                return Ok(filtered);
            }
        }

        let filter = SearchFilter {
            query: SmolStr::default(),
            format: None,
            season: None,
            year: None,
            genres,
            studio: None,
            page: 1,
            sort: CatalogSort::Score,
        };
        let cache_key_flight = cache_key.clone();
        let fetched_res = self
            .0
            .recommendations_flight
            .execute(cache_key_flight, async {
                let cancel = CancellationToken::new();
                let clients = self.0.clients();
                let (mut cards, _) = self
                    .fetch_catalog(
                        route,
                        &clients,
                        async {
                            clients
                                .anilist
                                .search_background(&filter, 24, route.censored, &cancel)
                                .await
                                .map(|r| r.cards)
                        },
                        async {
                            clients
                                .shikimori
                                .search_background(&filter, 24, route.censored, &cancel)
                                .await
                                .map(|r| r.cards)
                        },
                    )
                    .await?;
                let db_write = Arc::clone(&self.0.db);
                let key_write = cache_key.clone();
                let ts = now_unix_ms();
                if let Ok(Ok(enriched)) = tokio::task::spawn_blocking(move || {
                    let _ = db_write.enrich_cards_with_russian_titles(&mut cards);
                    let _ = db_write.swr_set(
                        key_write.as_str(),
                        &cards,
                        ts,
                        RECOMMENDATIONS_TTL_SECS,
                        None,
                    );
                    Ok::<_, aniwatch_store::StoreError>(cards)
                })
                .await
                {
                    Ok(enriched)
                } else {
                    Err(NetError::Transport(SmolStr::new_static(
                        "failed to persist recommendations",
                    )))
                }
            })
            .await;

        let fetched = fetched_res.unwrap_or_default();
        let filtered = filter_existing(&fetched);
        self.0
            .emit(CoreEvent::RecommendationsLoaded(Arc::new(filtered.clone())));
        Ok(filtered)
    }

    pub fn delete_collection(&self, media_id: MediaId) -> Result<bool, CoreError> {
        let deleted = self.0.db.delete_collection(media_id)?;
        let table = self.0.db.load_collection_table()?;
        self.0.emit(CoreEvent::CollectionUpdated(Arc::new(table)));
        if deleted {
            self.0.notify_wifi_local_change();
        }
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

    pub fn set_media_score(
        &self,
        media_id: MediaId,
        score: Option<aniwatch_types::Score100>,
    ) -> Result<(), CoreError> {
        let existing = self.0.db.get_collection_entry(media_id)?;
        let entry = CollectionEntry {
            media_id,
            mal_id: existing.as_ref().and_then(|e| e.mal_id),
            status: existing
                .as_ref()
                .map_or(WatchStatus::Planning, |e| e.status),
            progress: existing.as_ref().map_or(0, |e| e.progress),
            score,
            updated_at_ms: now_unix_ms(),
        };
        self.upsert_collection(&entry)
    }

    pub fn mark_episode_watched(
        &self,
        media_id: MediaId,
        episode: EpisodeNumber,
        watched: bool,
        duration_sec: u32,
    ) -> Result<(), CoreError> {
        let now_ms = now_unix_ms();
        let dur = duration_sec.max(61);
        if watched {
            self.0.db.upsert_watch_position(&WatchPosition {
                media_id,
                episode,
                position_sec: dur,
                duration_sec: dur,
                updated_at_ms: now_ms,
            })?;
            let existing = self.0.db.get_collection_entry(media_id)?;
            let ep_num = episode.get();
            if existing.as_ref().is_none_or(|e| ep_num > e.progress) {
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
        } else {
            self.0.db.delete_watch_position(media_id, episode)?;
        }
        let history = self.0.db.list_recent_watch_history(50)?;
        self.0
            .emit(CoreEvent::WatchHistoryLoaded(history.into_boxed_slice()));
        Ok(())
    }

    pub fn delete_watch_history_item(
        &self,
        media_id: MediaId,
        episode: EpisodeNumber,
    ) -> Result<(), CoreError> {
        let removed = self.0.db.delete_watch_position(media_id, episode)?;
        let history = self.0.db.list_recent_watch_history(50)?;
        self.0
            .emit(CoreEvent::WatchHistoryLoaded(history.into_boxed_slice()));
        if removed {
            self.0.notify_wifi_local_change();
        }
        Ok(())
    }

    pub fn clear_watch_history(&self) -> Result<(), CoreError> {
        let removed = self.0.db.clear_watch_history()?;
        self.0
            .emit(CoreEvent::WatchHistoryLoaded(Box::new([])));
        if removed > 0 {
            self.0.notify_wifi_local_change();
        }
        Ok(())
    }

    /// Batch-upserts imported collection entries and emits a single `CollectionUpdated` event.
    pub fn import_collection_entries(&self, entries: &[CollectionEntry]) -> Result<usize, CoreError> {
        let mut count = 0usize;
        for entry in entries {
            self.0.db.upsert_collection(entry)?;
            count += 1;
        }
        let table = self.0.db.load_collection_table()?;
        self.0.emit(CoreEvent::CollectionUpdated(Arc::new(table)));
        Ok(count)
    }

    pub async fn load_watch_history(&self) -> Result<(), CoreError> {
        let db = Arc::clone(&self.0.db);
        let history =
            tokio::task::spawn_blocking(move || db.list_recent_watch_history(50)).await??;
        self.0
            .emit(CoreEvent::WatchHistoryLoaded(history.into_boxed_slice()));
        Ok(())
    }

    /// Builds a shareable HTTPS magic link for an anime, resolving `mal_id` and canonical AniList ID when known.
    pub fn build_anime_magic_link(
        &self,
        media_id: MediaId,
        mal_id: Option<MalId>,
    ) -> Result<String, CoreError> {
        let active = self.0.catalog_route().active;
        let effective_mal = match mal_id {
            Some(m) => Some(m),
            None => self.0.db.lookup_mal_id(media_id)?,
        };
        let canonical_id = if active == CatalogSource::Shikimori {
            match effective_mal {
                Some(m) => self
                    .0
                    .db
                    .lookup_anilist_by_mal(m)?
                    .unwrap_or(media_id),
                None => media_id,
            }
        } else {
            media_id
        };
        Ok(crate::links::encode_anime_magic_link(
            canonical_id,
            effective_mal,
        ))
    }

    /// Builds a serverless HTTPS magic link containing the user's collection (optionally filtered by status).
    pub fn build_collection_magic_link(
        &self,
        title: &str,
        status_filter: Option<WatchStatus>,
    ) -> Result<String, CoreError> {
        let mut items = self.0.db.list_collection()?;
        if let Some(status) = status_filter {
            items.retain(|e| e.status == status);
        }
        items.sort_unstable_by_key(|b| std::cmp::Reverse(b.updated_at_ms));
        if items.is_empty() {
            return Err(CoreError::InvalidMagicLink("collection is empty"));
        }

        let active = self.0.catalog_route().active;
        let mut entries = Vec::with_capacity(items.len());
        for entry in items {
            let effective_mal = match entry.mal_id {
                Some(m) => Some(m),
                None => self.0.db.lookup_mal_id(entry.media_id)?,
            };
            let canonical_id = if active == CatalogSource::Shikimori {
                match effective_mal {
                    Some(m) => self
                        .0
                        .db
                        .lookup_anilist_by_mal(m)?
                        .unwrap_or(entry.media_id),
                    None => entry.media_id,
                }
            } else {
                entry.media_id
            };
            entries.push(SharedCollectionEntry {
                media_id: canonical_id,
                mal_id: effective_mal,
                status: entry.status,
                progress: entry.progress,
                score: entry.score,
            });
        }
        let payload = SharedCollectionPayload {
            title: SmolStr::from(title),
            entries: entries.into_boxed_slice(),
        };
        crate::links::encode_collection_magic_link(&payload)
    }

    /// Maps a magic-link `(media_id, mal_id)` pair to the active catalog provider's `MediaId`.
    #[must_use]
    pub fn resolve_magic_link_media_id(&self, media_id: MediaId, mal_id: Option<MalId>) -> MediaId {
        if self.0.catalog_route().active == CatalogSource::Shikimori {
            return mal_id
                .map(|m| MediaId::new(m.as_nonzero()))
                .unwrap_or(media_id);
        }
        if let Some(m) = mal_id {
            if media_id.get() == m.get() {
                if let Ok(Some(ani)) = self.0.db.lookup_anilist_by_mal(m) {
                    return ani;
                }
            }
        }
        media_id
    }

    /// Resolves metadata for a shared collection magic link in batches and emits [`CoreEvent::SharedCollectionLoaded`].
    pub async fn resolve_shared_collection(
        &self,
        source_url: &str,
        payload: SharedCollectionPayload,
    ) -> Result<SharedCollectionSnapshot, CoreError> {
        let route = self.0.catalog_route();
        let clients = self.0.clients();
        let cancel = CancellationToken::new();

        let mut card_by_ani: HashMap<MediaId, (MediaCard, Option<SmolStr>)> = HashMap::new();
        let mut card_by_mal: HashMap<MalId, (MediaCard, Option<SmolStr>)> = HashMap::new();

        let empty_filter = SearchFilter {
            query: SmolStr::new_static(""),
            format: None,
            season: None,
            year: None,
            genres: smallvec::SmallVec::new(),
            studio: None,
            page: 1,
            sort: CatalogSort::Popularity,
        };

        let mut use_shiki = route.active == CatalogSource::Shikimori;
        if !use_shiki {
            let ids: Vec<MediaId> = payload.entries.iter().map(|e| e.media_id).collect();
            for chunk in ids.chunks(50) {
                match clients
                    .anilist
                    .search_by_ids(&empty_filter, chunk, 50, route.censored, &cancel)
                    .await
                {
                    Ok(res) => {
                        record_cards(&res.cards, &mut card_by_ani, &mut card_by_mal);
                    }
                    Err(err) if route.auto && err.is_blocking_or_transport() => {
                        tracing::warn!(%err, "AniList shared collection fetch failed, switching to Shikimori");
                        self.0.trip_anilist_breaker();
                        use_shiki = true;
                        break;
                    }
                    Err(err) => return Err(err.into()),
                }
            }

            if !use_shiki {
                let missing_mals: Vec<MalId> = payload
                    .entries
                    .iter()
                    .filter(|e| !card_by_ani.contains_key(&e.media_id))
                    .filter_map(|e| e.mal_id)
                    .filter(|m| !card_by_mal.contains_key(m))
                    .collect();
                for chunk in missing_mals.chunks(50) {
                    if let Ok(table) = clients
                        .anilist
                        .fetch_cards_by_mal_ids(chunk, None, route.censored, &cancel)
                        .await
                    {
                        record_cards(&table, &mut card_by_ani, &mut card_by_mal);
                    }
                }
            }
        }

        if use_shiki {
            let mut mal_ids = Vec::with_capacity(payload.entries.len());
            for entry in payload.entries.iter() {
                let m = match entry.mal_id {
                    Some(m) => m,
                    None => self
                        .0
                        .db
                        .lookup_mal_id(entry.media_id)
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| MalId::new(entry.media_id.as_nonzero())),
                };
                mal_ids.push(m);
            }
            for chunk in mal_ids.chunks(50) {
                match clients
                    .shikimori
                    .fetch_cards_by_ids(chunk, route.censored, &cancel)
                    .await
                {
                    Ok(table) => {
                        self.remember_shiki_mirror(&clients.shikimori).await;
                        record_cards(&table, &mut card_by_ani, &mut card_by_mal);
                    }
                    Err(NetError::Cancelled) => return Err(CoreError::Cancelled),
                    Err(err) => {
                        tracing::warn!(%err, "Shikimori shared collection fetch failed");
                        return Err(err.into());
                    }
                }
            }
        }

        let mut merged = MediaCardTable::with_capacity(payload.entries.len());
        let mut entry_card_idx: Vec<Option<usize>> = Vec::with_capacity(payload.entries.len());
        for entry in payload.entries.iter() {
            let found = card_by_ani
                .get(&entry.media_id)
                .or_else(|| entry.mal_id.and_then(|m| card_by_mal.get(&m)));
            if let Some((card, ru)) = found {
                let idx = merged.len();
                merged.push(card.clone(), ru.clone());
                entry_card_idx.push(Some(idx));
            } else {
                entry_card_idx.push(None);
            }
        }

        let db = Arc::clone(&self.0.db);
        let merged = tokio::task::spawn_blocking(move || {
            db.enrich_cards_with_russian_titles(&mut merged)?;
            db.apply_watch_statuses(&mut merged)?;
            Ok::<_, aniwatch_store::StoreError>(merged)
        })
        .await??;

        let mut items = Vec::with_capacity(payload.entries.len());
        for (i, entry) in payload.entries.iter().enumerate() {
            let (card, russian_title) = match entry_card_idx[i] {
                Some(idx) => (merged.to_card(idx), merged.russian_titles[idx].clone()),
                None => (None, None),
            };
            items.push(SharedCollectionItem {
                entry: entry.clone(),
                card,
                russian_title,
            });
        }

        let snapshot = SharedCollectionSnapshot {
            title: payload.title,
            source_url: source_url.into(),
            items: items.into_boxed_slice(),
        };
        self.0
            .emit(CoreEvent::SharedCollectionLoaded(Arc::new(snapshot.clone())));
        Ok(snapshot)
    }

    /// Imports entries from a shared collection into local SQLite, skipping existing entries unless `overwrite_existing` is true.
    pub fn import_shared_collection(
        &self,
        entries: &[SharedCollectionEntry],
        overwrite_existing: bool,
    ) -> Result<u32, CoreError> {
        let now_ms = now_unix_ms();
        let mut imported = 0u32;
        for entry in entries {
            let target_id = self.resolve_magic_link_media_id(entry.media_id, entry.mal_id);
            if !overwrite_existing && self.0.db.get_collection_entry(target_id)?.is_some() {
                continue;
            }
            let local = CollectionEntry {
                media_id: target_id,
                mal_id: entry.mal_id,
                status: entry.status,
                progress: entry.progress,
                score: entry.score,
                updated_at_ms: now_ms,
            };
            self.0.db.upsert_collection(&local)?;
            imported = imported.saturating_add(1);
        }
        if imported > 0 {
            let table = self.0.db.load_collection_table()?;
            self.0.emit(CoreEvent::CollectionUpdated(Arc::new(table)));
        }
        Ok(imported)
    }
}

fn record_cards(
    table: &MediaCardTable,
    by_ani: &mut HashMap<MediaId, (MediaCard, Option<SmolStr>)>,
    by_mal: &mut HashMap<MalId, (MediaCard, Option<SmolStr>)>,
) {
    for i in 0..table.len() {
        let Some(card) = table.to_card(i) else {
            continue;
        };
        let ru = table.russian_titles[i].clone();
        if let Some(mal) = card.mal_id {
            by_mal.entry(mal).or_insert_with(|| (card.clone(), ru.clone()));
        }
        by_ani.entry(card.id).or_insert((card, ru));
    }
}
