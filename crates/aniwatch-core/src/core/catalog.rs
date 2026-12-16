use std::collections::HashMap;
use std::sync::Arc;

use aniwatch_net::{DatasetFetchResult, NetError};
use aniwatch_store::CacheLookup;
use aniwatch_types::soa::{AiringTable, CollectionTable};
use aniwatch_types::{
    CatalogSort, CatalogSource, HomeFeedPage, HomeSnapshot, ImageVariant, LoadPriority, MalId,
    MediaDetail, MediaId, SearchFilter, SearchResults, ShelfSnapshot, WatchStatus,
};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::CoreEvent;

use super::{
    airing_swr_key, current_season_and_year, home_swr_key, now_unix_ms, CoreHandle,
    DATASET_SYNC_INTERVAL_MS, DEFAULT_AIRING_TTL_SECS,
};

const HOME_SHELF_PAGE_SIZE: u8 = 34;

impl CoreHandle {
    /// Local-first Home loader:
    /// - Immediately emits cached SQLite shelves & collection if present.
    /// - Triggers background SWR refresh when stale; fetches synchronously only on cache miss or `force_refresh`.
    pub async fn load_home(&self, force_refresh: bool) -> Result<HomeSnapshot, CoreError> {
        let now_ms = now_unix_ms();
        let censored = self
            .0
            .db
            .get_app_settings()
            .map(|s| s.censorship_enabled)
            .unwrap_or(true);
        let (active_source, _) = self.0.effective_catalog_source();
        let swr_key = home_swr_key(active_source, censored);
        let db = Arc::clone(&self.0.db);
        let (lookup, collection) = tokio::task::spawn_blocking(move || {
            let mut lookup = db.swr_get::<Vec<ShelfSnapshot>>(swr_key, now_ms)?;
            match &mut lookup {
                CacheLookup::Fresh(shelves) | CacheLookup::Stale(shelves) => {
                    for shelf in shelves.iter_mut() {
                        db.enrich_cards_with_russian_titles(&mut shelf.cards)?;
                    }
                }
                CacheLookup::Miss => {}
            }
            let collection = db.load_collection_table()?;
            Ok::<_, aniwatch_store::StoreError>((lookup, collection))
        })
        .await??;

        let status_map = build_status_map(&collection);
        self.0
            .emit(CoreEvent::CollectionUpdated(Arc::new(collection)));

        // Non-blocking throttled background dataset sync.
        let bg_ds = self.clone();
        tokio::spawn(async move {
            if let Err(err) = bg_ds.sync_dataset(false).await {
                tracing::warn!(%err, "background dataset sync failed");
            }
        });

        if !force_refresh {
            match lookup {
                CacheLookup::Fresh(mut shelves) => {
                    apply_watch_statuses(&mut shelves, &status_map);
                    let snap = HomeSnapshot {
                        shelves: shelves.into_boxed_slice(),
                        airing: AiringTable::new(),
                        net_health: self.net_health(),
                        from_cache: true,
                        generated_at_ms: now_ms,
                    };
                    self.0.emit(CoreEvent::HomeUpdated(Arc::new(snap.clone())));
                    return Ok(snap);
                }
                CacheLookup::Stale(mut shelves) => {
                    apply_watch_statuses(&mut shelves, &status_map);
                    let snap = HomeSnapshot {
                        shelves: shelves.into_boxed_slice(),
                        airing: AiringTable::new(),
                        net_health: self.net_health(),
                        from_cache: true,
                        generated_at_ms: now_ms,
                    };
                    self.0.emit(CoreEvent::HomeUpdated(Arc::new(snap.clone())));

                    // Background SWR refresh.
                    let bg = self.clone();
                    tokio::spawn(async move {
                        if let Err(err) = bg.refresh_home_network().await {
                            if !err.is_cancelled() {
                                bg.0.emit(CoreEvent::Error(SmolStr::from(err.to_string())));
                            }
                        }
                    });
                    return Ok(snap);
                }
                CacheLookup::Miss => {}
            }
        }

        self.refresh_home_network().await
    }

    async fn refresh_home_network(&self) -> Result<HomeSnapshot, CoreError> {
        let clients = self.0.clients();
        let (season, year) = current_season_and_year();
        let cancel = CancellationToken::new();
        let app_settings = *self.0.settings.read();
        let configured = app_settings.catalog_source;
        let censored = app_settings.censorship_enabled;
        let (active_source, _) = self.0.effective_catalog_source();

        let (mut shelves, resolved_source) = match active_source {
            CatalogSource::Shikimori => {
                let s = clients
                    .shikimori
                    .fetch_home_shelves(HOME_SHELF_PAGE_SIZE, censored, &cancel)
                    .await?;
                self.remember_shiki_mirror(&clients.shikimori).await;
                (s.into_vec(), CatalogSource::Shikimori)
            }
            CatalogSource::AniList | CatalogSource::Auto => {
                match clients
                    .anilist
                    .fetch_home_shelves(season, year, HOME_SHELF_PAGE_SIZE, censored, &cancel)
                    .await
                {
                    Ok(s) => (s.into_vec(), CatalogSource::AniList),
                    Err(err)
                        if configured == CatalogSource::Auto
                            && err.is_blocking_or_transport() =>
                    {
                        tracing::warn!(%err, "AniList home failed, tripping circuit breaker to Shikimori");
                        self.0.trip_anilist_breaker();
                        let s = clients
                            .shikimori
                            .fetch_home_shelves(HOME_SHELF_PAGE_SIZE, censored, &cancel)
                            .await?;
                        self.remember_shiki_mirror(&clients.shikimori).await;
                        (s.into_vec(), CatalogSource::Shikimori)
                    }
                    Err(err) => return Err(CoreError::from(err)),
                }
            }
        };

        let now_ms = now_unix_ms();
        let swr_key = home_swr_key(resolved_source, censored);
        let db = Arc::clone(&self.0.db);
        let ttl = self.0.home_ttl_secs;
        let (shelves_enriched, collection) = tokio::task::spawn_blocking(move || {
            for shelf in &mut shelves {
                db.upsert_media_card_table(&shelf.cards, now_ms)?;
                db.enrich_cards_with_russian_titles(&mut shelf.cards)?;
            }
            db.swr_set(swr_key, &shelves, now_ms, ttl, None)?;
            let collection = db.load_collection_table()?;
            Ok::<_, aniwatch_store::StoreError>((shelves, collection))
        })
        .await??;

        let mut shelves = shelves_enriched;
        let status_map = build_status_map(&collection);
        apply_watch_statuses(&mut shelves, &status_map);

        let snap = HomeSnapshot {
            shelves: shelves.into_boxed_slice(),
            airing: AiringTable::new(),
            net_health: self.net_health(),
            from_cache: false,
            generated_at_ms: now_ms,
        };
        self.0.emit(CoreEvent::HomeUpdated(Arc::new(snap.clone())));
        self.0.emit(CoreEvent::NetHealthChanged(snap.net_health));
        Ok(snap)
    }

    /// Searches anime, cancelling any previous in-flight search request.
    pub async fn search(&self, filter: SearchFilter) -> Result<SearchResults, CoreError> {
        let cancel = self.0.begin_search_cancel();
        self.search_with_cancel(filter, cancel).await
    }

    pub(super) async fn search_with_cancel(
        &self,
        filter: SearchFilter,
        cancel: CancellationToken,
    ) -> Result<SearchResults, CoreError> {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        self.0.cancel_idle_prefetch();

        let clients = self.0.clients();
        let app_settings = *self.0.settings.read();
        let configured = app_settings.catalog_source;
        let censored = app_settings.censorship_enabled;
        let (active_source, _) = self.0.effective_catalog_source();

        let mut results = match active_source {
            CatalogSource::Shikimori => {
                let r = clients
                    .shikimori
                    .search(&filter, 24, censored, &cancel)
                    .await?;
                self.remember_shiki_mirror(&clients.shikimori).await;
                r
            }
            CatalogSource::AniList | CatalogSource::Auto => {
                match clients
                    .anilist
                    .search(&filter, 24, censored, &cancel)
                    .await
                {
                    Ok(r) => r,
                    Err(err)
                        if configured == CatalogSource::Auto
                            && err.is_blocking_or_transport() =>
                    {
                        tracing::warn!(%err, "AniList search failed, tripping circuit breaker to Shikimori");
                        self.0.trip_anilist_breaker();
                        let r = clients
                            .shikimori
                            .search(&filter, 24, censored, &cancel)
                            .await?;
                        self.remember_shiki_mirror(&clients.shikimori).await;
                        r
                    }
                    Err(err) => return Err(CoreError::from(err)),
                }
            }
        };
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let db = Arc::clone(&self.0.db);
        let (mut results, collection) = tokio::task::spawn_blocking(move || {
            db.enrich_cards_with_russian_titles(&mut results.cards)?;
            let collection = db.load_collection_table()?;
            Ok::<_, aniwatch_store::StoreError>((results, collection))
        })
        .await??;
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let status_map = build_status_map(&collection);
        apply_table_watch_statuses(&mut results.cards, &status_map);

        self.0
            .emit(CoreEvent::SearchLoaded(Arc::new(results.clone())));
        Ok(results)
    }

    /// Loads full media details with SQLite SWR caching and dataset Russian title enrichment.
    /// Reads a previously cached [`MediaDetail`] (enriched with MAL ID and Russian title) from SQLite.
    pub fn get_cached_detail(&self, id: MediaId) -> Result<Option<MediaDetail>, CoreError> {
        let Some(mut detail) = self.0.db.get_media_detail(id)? else {
            return Ok(None);
        };
        if detail.card.mal_id.is_none() {
            detail.card.mal_id = self.0.db.lookup_mal_id(id)?;
        }
        if detail.russian_title.is_none() {
            detail.russian_title = self.0.db.lookup_russian_title_by_anilist(id)?;
        }
        Ok(Some(detail))
    }

    /// Best-effort synchronous MAL ID lookup from local SQLite for hover prefetch targets.
    #[must_use]
    pub fn lookup_mal_id(&self, id: MediaId) -> Option<MalId> {
        self.0.db.lookup_mal_id(id).ok().flatten()
    }

    pub async fn load_detail(&self, id: MediaId) -> Result<MediaDetail, CoreError> {
        self.0.cancel_idle_prefetch();
        let this = self.clone();
        let cached = tokio::task::spawn_blocking(move || this.get_cached_detail(id)).await??;

        if let Some(detail) = cached {
            if let Some(mal_id) = detail.card.mal_id {
                let bg_themes = self.clone();
                tokio::spawn(async move {
                    let _ = bg_themes.load_themes(id, mal_id).await;
                });
            }
            self.0
                .emit(CoreEvent::MediaLoaded(Arc::new(detail.clone())));
            let bg = self.clone();
            tokio::spawn(async move {
                let _ = bg.fetch_and_store_detail(id).await;
            });
            return Ok(detail);
        }

        self.fetch_and_store_detail(id).await
    }

    pub(super) async fn fetch_and_store_detail_inner(
        &self,
        id: MediaId,
        emit_events: bool,
        cancel: &CancellationToken,
    ) -> Result<MediaDetail, CoreError> {
        let flight_res = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(CoreError::Cancelled),
            res = self.0.detail_flight.execute(id, async {
                let flight_cancel = CancellationToken::new();
                let clients = self.0.clients();
                let configured = self.0.settings.read().catalog_source;
                let (active_source, _) = self.0.effective_catalog_source();

                let mut detail = match active_source {
                    CatalogSource::Shikimori => {
                        let db = Arc::clone(&self.0.db);
                        let mal = tokio::task::spawn_blocking(move || db.lookup_mal_id(id))
                            .await
                            .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?
                            .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?
                            .unwrap_or_else(|| MalId::new(id.as_nonzero()));
                        let d = clients.shikimori.fetch_media_detail(mal, &flight_cancel).await?;
                        self.remember_shiki_mirror(&clients.shikimori).await;
                        d
                    }
                    CatalogSource::AniList | CatalogSource::Auto => {
                        match clients.anilist.fetch_media_detail(id, &flight_cancel).await {
                            Ok(d) => d,
                            Err(err)
                                if configured == CatalogSource::Auto
                                    && err.is_blocking_or_transport() =>
                            {
                                tracing::warn!(%err, "AniList detail failed, tripping circuit breaker to Shikimori");
                                self.0.trip_anilist_breaker();
                                let db = Arc::clone(&self.0.db);
                                let mal = tokio::task::spawn_blocking(move || db.lookup_mal_id(id))
                                    .await
                                    .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?
                                    .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?
                                    .unwrap_or_else(|| MalId::new(id.as_nonzero()));
                                let d = clients.shikimori.fetch_media_detail(mal, &flight_cancel).await?;
                                self.remember_shiki_mirror(&clients.shikimori).await;
                                d
                            }
                            Err(err) => return Err(err),
                        }
                    }
                };
                let now_ms = now_unix_ms();
                let db = Arc::clone(&self.0.db);
                tokio::task::spawn_blocking(move || {
                    if detail.card.mal_id.is_none() {
                        detail.card.mal_id = db.lookup_mal_id(id)?;
                    }
                    if detail.russian_title.is_none() {
                        detail.russian_title = db.lookup_russian_title_by_anilist(id)?;
                    }
                    db.upsert_media_detail(&detail, now_ms)?;
                    Ok::<_, aniwatch_store::StoreError>(detail)
                })
                .await
                .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?
                .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))
            }) => res,
        };
        let detail = flight_res.map_err(CoreError::from)?;

        if emit_events {
            if let Some(mal_id) = detail.card.mal_id {
                let bg_themes = self.clone();
                tokio::spawn(async move {
                    let _ = bg_themes.load_themes(id, mal_id).await;
                });
            }
            self.0
                .emit(CoreEvent::MediaLoaded(Arc::new(detail.clone())));
        }
        Ok(detail)
    }

    async fn fetch_and_store_detail(&self, id: MediaId) -> Result<MediaDetail, CoreError> {
        let cancel = CancellationToken::new();
        self.fetch_and_store_detail_inner(id, true, &cancel).await
    }

    /// Synchronizes `animori-data` Russian titles & MAL-AniList mappings into SQLite,
    /// throttled via `dataset_meta` (`checked_at_ms` + `etag`).
    pub async fn sync_dataset(&self, force: bool) -> Result<Option<(u32, u32)>, CoreError> {
        let now_ms = now_unix_ms();
        let db = Arc::clone(&self.0.db);
        let (last_checked, cached_etag, stats) = tokio::task::spawn_blocking(move || {
            let checked = db
                .get_setting::<u64>("dataset_checked_at_ms")?
                .unwrap_or(0);
            let etag = db.get_dataset_meta("etag")?;
            let stats = db.dataset_stats()?;
            Ok::<_, aniwatch_store::StoreError>((checked, etag, stats))
        })
        .await??;

        if !force
            && stats.titles_count > 0
            && now_ms.saturating_sub(last_checked) < DATASET_SYNC_INTERVAL_MS
        {
            return Ok(None);
        }

        let clients = self.0.clients();
        let cancel = CancellationToken::new();
        let effective_etag = if stats.titles_count == 0 {
            None
        } else {
            cached_etag.as_deref()
        };
        let fetch_res = clients
            .dataset
            .fetch_if_updated(effective_etag, &cancel)
            .await?;

        match fetch_res {
            DatasetFetchResult::Unchanged => {
                let db = Arc::clone(&self.0.db);
                tokio::task::spawn_blocking(move || {
                    db.set_setting("dataset_checked_at_ms", &now_ms, now_ms)
                })
                .await??;
                if force {
                    self.0.emit(CoreEvent::DatasetSynced {
                        titles_count: stats.titles_count,
                        pairs_count: stats.pairs_count,
                    });
                    Ok(Some((stats.titles_count, stats.pairs_count)))
                } else {
                    Ok(None)
                }
            }
            DatasetFetchResult::Updated { etag, payload } => {
                let db = Arc::clone(&self.0.db);
                let (new_stats, collection) = tokio::task::spawn_blocking(move || {
                    let borrowed: Vec<(u32, &str)> = payload
                        .titles
                        .iter()
                        .map(|(id, t)| (*id, t.as_str()))
                        .collect();
                    db.bulk_replace_dataset(
                        &borrowed,
                        &payload.mal_map,
                        &payload.built_at,
                        etag.as_deref(),
                    )?;
                    db.set_setting("dataset_checked_at_ms", &now_ms, now_ms)?;
                    let new_stats = db.dataset_stats()?;
                    let collection = db.load_collection_table()?;
                    Ok::<_, aniwatch_store::StoreError>((new_stats, collection))
                })
                .await??;

                self.0.emit(CoreEvent::DatasetSynced {
                    titles_count: new_stats.titles_count,
                    pairs_count: new_stats.pairs_count,
                });
                self.0
                    .emit(CoreEvent::CollectionUpdated(Arc::new(collection)));
                Ok(Some((new_stats.titles_count, new_stats.pairs_count)))
            }
        }
    }

    /// Loads the airing schedule with instant SWR caching (`Fresh` and `Stale` emit immediately).
    pub async fn load_airing_schedule(&self) -> Result<AiringTable, CoreError> {
        self.load_airing_schedule_force(false).await
    }

    /// Loads the airing schedule, optionally bypassing fresh/stale SQLite SWR cache.
    pub async fn load_airing_schedule_force(
        &self,
        force_refresh: bool,
    ) -> Result<AiringTable, CoreError> {
        let now_ms = now_unix_ms();
        let app_settings = *self.0.settings.read();
        let censored = app_settings.censorship_enabled;
        let (active_source, _) = self.0.effective_catalog_source();
        let swr_key = airing_swr_key(active_source, censored);

        if !force_refresh {
            let db = Arc::clone(&self.0.db);
            let lookup = tokio::task::spawn_blocking(move || {
                let mut lookup = db.swr_get::<AiringTable>(swr_key, now_ms)?;
                match &mut lookup {
                    CacheLookup::Fresh(table) | CacheLookup::Stale(table) => {
                        db.enrich_airing_with_russian_titles(table)?;
                        table.sort_by_airing_at();
                    }
                    CacheLookup::Miss => {}
                }
                Ok::<_, aniwatch_store::StoreError>(lookup)
            })
            .await??;

            match lookup {
                CacheLookup::Fresh(entries) => {
                    self.0.emit(CoreEvent::AiringLoaded(Arc::new(entries.clone())));
                    return Ok(entries);
                }
                CacheLookup::Stale(entries) => {
                    self.0.emit(CoreEvent::AiringLoaded(Arc::new(entries.clone())));
                    let bg = self.clone();
                    tokio::spawn(async move {
                        if let Err(err) = bg.refresh_airing_network().await {
                            if !err.is_cancelled() {
                                tracing::warn!(%err, "background airing schedule refresh failed");
                            }
                        }
                    });
                    return Ok(entries);
                }
                CacheLookup::Miss => {}
            }
        }

        self.refresh_airing_network().await
    }

    async fn refresh_airing_network(&self) -> Result<AiringTable, CoreError> {
        let app_settings = *self.0.settings.read();
        let configured = app_settings.catalog_source;
        let censored = app_settings.censorship_enabled;
        let (active_source, _) = self.0.effective_catalog_source();

        let flight_res = self
            .0
            .airing_flight
            .execute((active_source, censored), async {
                let now_ms = now_unix_ms();
                let clients = self.0.clients();
                let now_sec = i64::try_from(now_ms / 1000).unwrap_or(0);
                let week_sec = 7 * 24 * 3600;
                let cancel = CancellationToken::new();

                let (mut entries, resolved_source) = match active_source {
                    CatalogSource::Shikimori => {
                        let e = clients
                            .shikimori
                            .fetch_airing_schedule(censored, &cancel)
                            .await?;
                        self.remember_shiki_mirror(&clients.shikimori).await;
                        (e, CatalogSource::Shikimori)
                    }
                    CatalogSource::AniList | CatalogSource::Auto => {
                        match clients
                            .anilist
                            .fetch_airing_schedule(
                                now_sec,
                                now_sec + week_sec,
                                1,
                                50,
                                censored,
                                &cancel,
                            )
                            .await
                        {
                            Ok(e) => (e, CatalogSource::AniList),
                            Err(err)
                                if configured == CatalogSource::Auto
                                    && err.is_blocking_or_transport() =>
                            {
                                tracing::warn!(%err, "AniList airing failed, tripping circuit breaker to Shikimori");
                                self.0.trip_anilist_breaker();
                                let e = clients
                                    .shikimori
                                    .fetch_airing_schedule(censored, &cancel)
                                    .await?;
                                self.remember_shiki_mirror(&clients.shikimori).await;
                                (e, CatalogSource::Shikimori)
                            }
                            Err(err) => return Err(err),
                        }
                    }
                };

                let resolved_swr_key = airing_swr_key(resolved_source, censored);
                let db = Arc::clone(&self.0.db);
                let entries = tokio::task::spawn_blocking(move || {
                    db.enrich_airing_with_russian_titles(&mut entries)?;
                    entries.sort_by_airing_at();
                    db.swr_set(
                        resolved_swr_key,
                        &entries,
                        now_ms,
                        DEFAULT_AIRING_TTL_SECS,
                        None,
                    )?;
                    Ok::<_, aniwatch_store::StoreError>(entries)
                })
                .await
                .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?
                .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?;

                self.0
                    .emit(CoreEvent::AiringLoaded(Arc::new(entries.clone())));
                Ok(entries)
            })
            .await;

        flight_res.map_err(CoreError::from)
    }

    /// Loads a paginated discovery feed page for infinite scrolling on the Home screen.
    pub async fn load_home_feed_page(&self, page: u16) -> Result<HomeFeedPage, CoreError> {
        let page = page.max(1);
        let now_ms = now_unix_ms();
        let app_settings = *self.0.settings.read();
        let configured = app_settings.catalog_source;
        let censored = app_settings.censorship_enabled;
        let (active_source, _) = self.0.effective_catalog_source();
        let swr_key = format!(
            "home:feed:v1:s{}:c{}:p{page}",
            active_source as u8,
            u8::from(censored)
        );

        if page <= 3 {
            let db = Arc::clone(&self.0.db);
            let key_clone = swr_key.clone();
            let (lookup, collection) = tokio::task::spawn_blocking(move || {
                let mut lookup = db.swr_get::<HomeFeedPage>(&key_clone, now_ms)?;
                if let CacheLookup::Fresh(ref mut feed) | CacheLookup::Stale(ref mut feed) = lookup {
                    db.enrich_cards_with_russian_titles(&mut feed.cards)?;
                }
                let collection = db.load_collection_table()?;
                Ok::<_, aniwatch_store::StoreError>((lookup, collection))
            })
            .await??;

            if let CacheLookup::Fresh(mut feed) | CacheLookup::Stale(mut feed) = lookup {
                let status_map = build_status_map(&collection);
                apply_table_watch_statuses(&mut feed.cards, &status_map);
                self.0
                    .emit(CoreEvent::HomeFeedPageLoaded(Arc::new(feed.clone())));
                return Ok(feed);
            }
        }

        let filter = SearchFilter {
            query: SmolStr::new_static(""),
            format: None,
            season: None,
            year: None,
            genres: smallvec::SmallVec::new(),
            page,
            sort: CatalogSort::Popularity,
        };
        let cancel = CancellationToken::new();
        let clients = self.0.clients();

        let (mut results, resolved_source) = match active_source {
            CatalogSource::Shikimori => {
                let r = clients
                    .shikimori
                    .search(&filter, 24, censored, &cancel)
                    .await?;
                self.remember_shiki_mirror(&clients.shikimori).await;
                (r, CatalogSource::Shikimori)
            }
            CatalogSource::AniList | CatalogSource::Auto => {
                match clients
                    .anilist
                    .search(&filter, 24, censored, &cancel)
                    .await
                {
                    Ok(r) => (r, CatalogSource::AniList),
                    Err(err)
                        if configured == CatalogSource::Auto
                            && err.is_blocking_or_transport() =>
                    {
                        self.0.trip_anilist_breaker();
                        let r = clients
                            .shikimori
                            .search(&filter, 24, censored, &cancel)
                            .await?;
                        self.remember_shiki_mirror(&clients.shikimori).await;
                        (r, CatalogSource::Shikimori)
                    }
                    Err(err) => return Err(CoreError::from(err)),
                }
            }
        };

        let resolved_swr_key = format!(
            "home:feed:v1:s{}:c{}:p{page}",
            resolved_source as u8,
            u8::from(censored)
        );
        let db = Arc::clone(&self.0.db);
        let ttl = self.0.home_ttl_secs;
        let (feed, collection) = tokio::task::spawn_blocking(move || {
            db.upsert_media_card_table(&results.cards, now_ms)?;
            db.enrich_cards_with_russian_titles(&mut results.cards)?;
            let feed = HomeFeedPage {
                page,
                cards: results.cards,
                has_more: results.has_more,
            };
            if page <= 3 {
                db.swr_set(&resolved_swr_key, &feed, now_ms, ttl, None)?;
            }
            let collection = db.load_collection_table()?;
            Ok::<_, aniwatch_store::StoreError>((feed, collection))
        })
        .await??;

        let mut feed = feed;
        let status_map = build_status_map(&collection);
        apply_table_watch_statuses(&mut feed.cards, &status_map);
        self.0
            .emit(CoreEvent::HomeFeedPageLoaded(Arc::new(feed.clone())));
        Ok(feed)
    }

    /// Warms `banner_url` (and cover) into the L2 disk `BlobStore` silently.
    pub(super) async fn warm_banner_blob(
        &self,
        detail: &MediaDetail,
        priority: LoadPriority,
        cancel: &CancellationToken,
    ) {
        if cancel.is_cancelled() {
            return;
        }
        if let Some(ref banner_url) = detail.banner_url {
            let synth_id = crate::images::synthetic_image_media_id(banner_url.as_str());
            let images = self.0.images();
            let _ = images
                .request_image(synth_id, ImageVariant::Banner, banner_url, priority, cancel)
                .await;
        }
    }

    pub(super) async fn warm_spotlight_blobs(
        &self,
        detail: &MediaDetail,
        priority: LoadPriority,
        cancel: &CancellationToken,
    ) {
        if cancel.is_cancelled() {
            return;
        }
        let images = self.0.images();
        let mut jobs = tokio::task::JoinSet::new();
        if let Some(ref banner_url) = detail.banner_url {
            let synth_id = crate::images::synthetic_image_media_id(banner_url.as_str());
            let url = banner_url.clone();
            let imgs = Arc::clone(&images);
            let tok = cancel.clone();
            jobs.spawn(async move {
                let _ = imgs
                    .request_image(synth_id, ImageVariant::Banner, &url, priority, &tok)
                    .await;
            });
        }
        if let Some(ref cover_url) = detail.card.cover_url {
            let id = detail.card.id;
            let url = cover_url.clone();
            let imgs = Arc::clone(&images);
            let tok = cancel.clone();
            jobs.spawn(async move {
                let _ = imgs
                    .request_image(id, ImageVariant::Cover, &url, priority, &tok)
                    .await;
            });
        }
        while jobs.join_next().await.is_some() {}
    }

    /// Loads full media detail for the Home Spotlight banner without triggering Detail navigation.
    pub async fn load_spotlight(&self, id: MediaId) -> Result<MediaDetail, CoreError> {
        let this = self.clone();
        let cached = tokio::task::spawn_blocking(move || this.get_cached_detail(id)).await??;

        if let Some(detail) = cached {
            let missing_banner = detail.banner_url.is_none();
            self.0
                .emit(CoreEvent::SpotlightLoaded(Arc::new(detail.clone())));
            let bg_img = self.clone();
            let detail_for_img = detail.clone();
            tokio::spawn(async move {
                let img_cancel = CancellationToken::new();
                bg_img
                    .warm_spotlight_blobs(&detail_for_img, LoadPriority::Visible, &img_cancel)
                    .await;
            });
            if missing_banner {
                let bg = self.clone();
                tokio::spawn(async move {
                    let cancel = CancellationToken::new();
                    if let Ok(refreshed) = bg.fetch_and_store_detail_inner(id, false, &cancel).await
                    {
                        if refreshed.banner_url.is_some() {
                            bg.warm_spotlight_blobs(&refreshed, LoadPriority::Visible, &cancel)
                                .await;
                            bg.0.emit(CoreEvent::SpotlightLoaded(Arc::new(refreshed)));
                        }
                    }
                });
            }
            return Ok(detail);
        }

        let cancel = CancellationToken::new();
        let detail = self.fetch_and_store_detail_inner(id, false, &cancel).await?;
        let bg_img = self.clone();
        let detail_for_img = detail.clone();
        tokio::spawn(async move {
            let img_cancel = CancellationToken::new();
            bg_img
                .warm_spotlight_blobs(&detail_for_img, LoadPriority::Visible, &img_cancel)
                .await;
        });
        self.0
            .emit(CoreEvent::SpotlightLoaded(Arc::new(detail.clone())));
        Ok(detail)
    }

    /// Predictively pre-warms Spotlight `MediaDetail` entries and their banner/cover blobs with bounded concurrency.
    pub async fn prefetch_spotlight(&self, ids: &[MediaId]) {
        let mut unique = Vec::with_capacity(ids.len());
        for &id in ids {
            if !unique.contains(&id) {
                unique.push(id);
            }
        }
        if unique.is_empty() {
            return;
        }

        let this = self.clone();
        let ids_for_db = unique.clone();
        let cached_map = tokio::task::spawn_blocking(move || {
            let mut map = HashMap::with_capacity(ids_for_db.len());
            for id in ids_for_db {
                if let Ok(Some(detail)) = this.get_cached_detail(id) {
                    map.insert(id, detail);
                }
            }
            map
        })
        .await
        .unwrap_or_default();

        let health = self.net_health();
        let can_fetch_net = health.online && !health.anilist_rate_limited;
        let sem = Arc::new(tokio::sync::Semaphore::new(2));
        let mut jobs = tokio::task::JoinSet::new();

        for id in unique {
            if let Some(cached) = cached_map.get(&id).cloned() {
                self.0
                    .emit(CoreEvent::SpotlightLoaded(Arc::new(cached.clone())));
                let handle = self.clone();
                jobs.spawn(async move {
                    let cancel = CancellationToken::new();
                    handle
                        .warm_spotlight_blobs(&cached, LoadPriority::Preload, &cancel)
                        .await;
                });
            } else if can_fetch_net {
                let handle = self.clone();
                let sem = Arc::clone(&sem);
                jobs.spawn(async move {
                    let Ok(_permit) = sem.acquire().await else {
                        return;
                    };
                    let cancel = CancellationToken::new();
                    if let Ok(detail) = handle.fetch_and_store_detail_inner(id, false, &cancel).await
                    {
                        handle
                            .warm_spotlight_blobs(&detail, LoadPriority::Preload, &cancel)
                            .await;
                        handle
                            .0
                            .emit(CoreEvent::SpotlightLoaded(Arc::new(detail)));
                    }
                });
            }
        }

        while jobs.join_next().await.is_some() {}
    }
}

fn build_status_map(collection: &CollectionTable) -> HashMap<MediaId, WatchStatus> {
    let mut map = HashMap::with_capacity(collection.len());
    for i in 0..collection.len() {
        map.insert(collection.media_ids[i], collection.statuses[i]);
    }
    map
}

fn apply_table_watch_statuses(
    cards: &mut aniwatch_types::MediaCardTable,
    statuses: &HashMap<MediaId, WatchStatus>,
) {
    if statuses.is_empty() {
        return;
    }
    for (idx, id) in cards.ids.iter().enumerate() {
        cards.watch_statuses[idx] = statuses.get(id).copied();
    }
}

fn apply_watch_statuses(shelves: &mut [ShelfSnapshot], statuses: &HashMap<MediaId, WatchStatus>) {
    if statuses.is_empty() {
        return;
    }
    for shelf in shelves {
        apply_table_watch_statuses(&mut shelf.cards, statuses);
    }
}
