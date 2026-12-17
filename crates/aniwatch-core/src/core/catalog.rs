use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;

use aniwatch_net::{DatasetFetchResult, NetError};
use aniwatch_store::{SqliteStore, StoreError};
use aniwatch_types::soa::AiringTable;
use aniwatch_types::{
    CatalogSort, CatalogSource, HomeFeedPage, HomeSnapshot, ImageVariant, LoadPriority, MalId,
    MediaDetail, MediaId, SearchFilter, SearchResults, ShelfSnapshot,
};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::CoreEvent;

use super::{
    airing_swr_key, current_season_and_year, home_swr_key, now_unix_ms, CatalogRoute, CoreHandle,
    NetClients, DATASET_SYNC_INTERVAL_MS, DEFAULT_AIRING_TTL_SECS,
};

const HOME_SHELF_PAGE_SIZE: u8 = 34;

fn feed_swr_key(source: CatalogSource, censored: bool, page: u16) -> String {
    format!(
        "home:feed:v1:s{}:c{}:p{page}",
        source as u8,
        u8::from(censored)
    )
}

fn has_cyrillic(text: &str) -> bool {
    text.chars().any(|c| matches!(c, '\u{0400}'..='\u{04FF}'))
}

fn enrich_detail(
    db: &SqliteStore,
    id: MediaId,
    detail: &mut MediaDetail,
) -> Result<(), StoreError> {
    if detail.card.mal_id.is_none() {
        detail.card.mal_id = db.lookup_mal_id(id)?;
    }
    if detail.russian_title.is_none() {
        detail.russian_title = db.lookup_russian_title_by_anilist(id)?;
    }
    Ok(())
}

impl CoreHandle {
    /// Only poll the selected provider. Cache the result under the provider that answered.
    async fn fetch_catalog<T>(
        &self,
        route: CatalogRoute,
        clients: &NetClients,
        anilist: impl Future<Output = Result<T, NetError>>,
        shikimori: impl Future<Output = Result<T, NetError>>,
    ) -> Result<(T, CatalogSource), NetError> {
        if route.active == CatalogSource::AniList {
            match anilist.await {
                Ok(value) => return Ok((value, CatalogSource::AniList)),
                Err(err) if route.auto && err.is_blocking_or_transport() => {
                    tracing::warn!(%err, "AniList request failed, switching to Shikimori");
                    self.0.trip_anilist_breaker();
                }
                Err(err) => return Err(err),
            }
        }
        let value = shikimori.await?;
        self.remember_shiki_mirror(&clients.shikimori).await;
        Ok((value, CatalogSource::Shikimori))
    }

    async fn fetch_search_page(
        &self,
        route: CatalogRoute,
        filter: &SearchFilter,
        cancel: &CancellationToken,
    ) -> Result<(SearchResults, CatalogSource), NetError> {
        let clients = self.0.clients();
        self.fetch_catalog(
            route,
            &clients,
            clients.anilist.search(filter, 24, route.censored, cancel),
            clients.shikimori.search(filter, 24, route.censored, cancel),
        )
        .await
    }

    /// Local-first Home loader:
    /// - Immediately emits cached SQLite shelves & collection if present.
    /// - Triggers background SWR refresh when stale; fetches synchronously only on cache miss or `force_refresh`.
    pub async fn load_home(&self, force_refresh: bool) -> Result<HomeSnapshot, CoreError> {
        let now_ms = now_unix_ms();
        let route = self.0.catalog_route();
        let swr_key = home_swr_key(route.active, route.censored);
        let db = Arc::clone(&self.0.db);
        let (hit, collection) = tokio::task::spawn_blocking(move || {
            let mut hit = if force_refresh {
                None
            } else {
                db.swr_get::<Vec<ShelfSnapshot>>(swr_key, now_ms)?
                    .into_hit()
            };
            if let Some((shelves, _)) = &mut hit {
                for shelf in shelves {
                    db.enrich_cards_with_russian_titles(&mut shelf.cards)?;
                    db.apply_watch_statuses(&mut shelf.cards)?;
                }
            }
            Ok::<_, StoreError>((hit, db.load_collection_table()?))
        })
        .await??;

        self.0
            .emit(CoreEvent::CollectionUpdated(Arc::new(collection)));

        // Non-blocking throttled background dataset sync.
        let bg_ds = self.clone();
        tokio::spawn(async move {
            if let Err(err) = bg_ds.sync_dataset(false).await {
                tracing::warn!(%err, "background dataset sync failed");
            }
        });

        if let Some((shelves, stale)) = hit {
            let snap = self.publish_home(shelves.into_boxed_slice(), now_ms, true);
            if stale {
                let bg = self.clone();
                tokio::spawn(async move {
                    if let Err(err) = bg.refresh_home_network().await {
                        if !err.is_cancelled() {
                            bg.0.emit(CoreEvent::Error(SmolStr::from(err.to_string())));
                        }
                    }
                });
            }
            return Ok(snap);
        }

        self.refresh_home_network().await
    }

    async fn refresh_home_network(&self) -> Result<HomeSnapshot, CoreError> {
        let clients = self.0.clients();
        let (season, year) = current_season_and_year();
        let cancel = CancellationToken::new();
        let route = self.0.catalog_route();
        let (mut shelves, resolved_source) = self
            .fetch_catalog(
                route,
                &clients,
                clients.anilist.fetch_home_shelves(
                    season,
                    year,
                    HOME_SHELF_PAGE_SIZE,
                    route.censored,
                    &cancel,
                ),
                clients
                    .shikimori
                    .fetch_home_shelves(HOME_SHELF_PAGE_SIZE, route.censored, &cancel),
            )
            .await?;

        let now_ms = now_unix_ms();
        let swr_key = home_swr_key(resolved_source, route.censored);
        let db = Arc::clone(&self.0.db);
        let ttl = self.0.home_ttl_secs;
        let shelves = tokio::task::spawn_blocking(move || {
            for shelf in &mut shelves {
                db.upsert_media_card_table(&shelf.cards, now_ms)?;
                db.enrich_cards_with_russian_titles(&mut shelf.cards)?;
            }
            db.swr_set(swr_key, &shelves, now_ms, ttl, None)?;
            // Keep mutable user state out of the shared SWR payload.
            for shelf in &mut shelves {
                db.apply_watch_statuses(&mut shelf.cards)?;
            }
            Ok::<_, StoreError>(shelves)
        })
        .await??;

        let snap = self.publish_home(shelves, now_ms, false);
        self.0.emit(CoreEvent::NetHealthChanged(snap.net_health));
        Ok(snap)
    }

    fn publish_home(
        &self,
        shelves: Box<[ShelfSnapshot]>,
        generated_at_ms: u64,
        from_cache: bool,
    ) -> HomeSnapshot {
        let snap = HomeSnapshot {
            shelves,
            airing: AiringTable::new(),
            net_health: self.net_health(),
            from_cache,
            generated_at_ms,
        };
        self.0.emit(CoreEvent::HomeUpdated(Arc::new(snap.clone())));
        snap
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
        let (mut results, _) = self
            .fetch_search_page(self.0.catalog_route(), &filter, &cancel)
            .await?;
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let db = Arc::clone(&self.0.db);
        let results = tokio::task::spawn_blocking(move || {
            db.enrich_cards_with_russian_titles(&mut results.cards)?;
            db.apply_watch_statuses(&mut results.cards)?;
            Ok::<_, StoreError>(results)
        })
        .await??;
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        self.0
            .emit(CoreEvent::SearchLoaded(Arc::new(results.clone())));
        Ok(results)
    }

    /// Reads a previously cached [`MediaDetail`] (enriched with MAL ID and Russian title) from SQLite.
    pub fn get_cached_detail(&self, id: MediaId) -> Result<Option<MediaDetail>, CoreError> {
        let Some(mut detail) = self.0.db.get_media_detail(id)? else {
            return Ok(None);
        };
        enrich_detail(&self.0.db, id, &mut detail)?;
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
            self.publish_detail(id, &detail);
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
                let (mut detail, _) = self.fetch_catalog(
                    self.0.catalog_route(),
                    &clients,
                    clients.anilist.fetch_media_detail(id, &flight_cancel),
                    async {
                        let db = Arc::clone(&self.0.db);
                        let mal = tokio::task::spawn_blocking(move || db.lookup_mal_id(id))
                            .await
                            .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?
                            .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?
                            .unwrap_or_else(|| MalId::new(id.as_nonzero()));
                        clients.shikimori.fetch_media_detail(mal, &flight_cancel).await
                    },
                ).await?;
                let now_ms = now_unix_ms();
                let prefer_russian = self.0.settings.read().prefer_russian_titles;
                let db = Arc::clone(&self.0.db);
                tokio::task::spawn_blocking(move || {
                    enrich_detail(&db, id, &mut detail)?;
                    if prefer_russian && !has_cyrillic(&detail.description) {
                        if let Some(prev) = db.get_media_detail(id)? {
                            if has_cyrillic(&prev.description) {
                                detail.description = prev.description;
                            }
                            if detail.shiki_score.is_none() && prev.shiki_score.is_some() {
                                detail.shiki_score = prev.shiki_score;
                            }
                            if detail.russian_title.is_none() && prev.russian_title.is_some() {
                                detail.russian_title = prev.russian_title;
                            }
                        }
                    }
                    db.upsert_media_detail(&detail, now_ms)?;
                    Ok::<_, StoreError>(detail)
                })
                .await
                .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?
                .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))
            }) => res,
        };
        let detail = flight_res.map_err(CoreError::from)?;

        if emit_events {
            self.publish_detail(id, &detail);
        }
        Ok(detail)
    }

    fn publish_detail(&self, id: MediaId, detail: &MediaDetail) {
        if let Some(mal_id) = detail.card.mal_id {
            let bg = self.clone();
            tokio::spawn(async move {
                let _ = bg.load_themes(id, mal_id).await;
            });
            let prefer_russian = self.0.settings.read().prefer_russian_titles;
            if prefer_russian && !has_cyrillic(&detail.description) {
                let bg = self.clone();
                let detail_owned = detail.clone();
                tokio::spawn(async move {
                    bg.enrich_detail_from_shikimori(id, mal_id, detail_owned)
                        .await;
                });
            }
        }
        self.0
            .emit(CoreEvent::MediaLoaded(Arc::new(detail.clone())));
    }

    async fn enrich_detail_from_shikimori(
        &self,
        id: MediaId,
        mal_id: MalId,
        mut detail: MediaDetail,
    ) {
        // Keep hermetic mock tests that only override AniList isolated from live Shikimori calls.
        if self.0.anilist_endpoint.is_some() && self.0.shikimori_base.is_none() {
            return;
        }
        let _ = self
            .0
            .shiki_enrich_flight
            .execute(id, async {
                let cancel = CancellationToken::new();
                let clients = self.0.clients();
                let Ok(Ok(shiki)) = tokio::time::timeout(
                    std::time::Duration::from_secs(8),
                    clients.shikimori.fetch_media_detail(mal_id, &cancel),
                )
                .await
                else {
                    return Ok(());
                };
                self.remember_shiki_mirror(&clients.shikimori).await;

                let mut changed = false;
                if !shiki.description.trim().is_empty()
                    && has_cyrillic(&shiki.description)
                    && !has_cyrillic(&detail.description)
                {
                    detail.description = shiki.description;
                    changed = true;
                }
                if detail.russian_title.is_none() && shiki.russian_title.is_some() {
                    detail.russian_title = shiki.russian_title;
                    changed = true;
                }
                if detail.shiki_score.is_none() && shiki.shiki_score.is_some() {
                    detail.shiki_score = shiki.shiki_score;
                    changed = true;
                }

                if changed {
                    let db = Arc::clone(&self.0.db);
                    let updated = detail.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        db.upsert_media_detail(&updated, now_unix_ms())
                    })
                    .await;
                    self.0.emit(CoreEvent::MediaLoaded(Arc::new(detail)));
                }
                Ok::<(), NetError>(())
            })
            .await;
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
            let checked = db.get_setting::<u64>("dataset_checked_at_ms")?.unwrap_or(0);
            let etag = db.get_dataset_meta("etag")?;
            let stats = db.dataset_stats()?;
            Ok::<_, StoreError>((checked, etag, stats))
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
                    Ok::<_, StoreError>((new_stats, collection))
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
        if !force_refresh {
            let route = self.0.catalog_route();
            let swr_key = airing_swr_key(route.active, route.censored);
            let db = Arc::clone(&self.0.db);
            let hit = tokio::task::spawn_blocking(move || {
                let mut hit = db.swr_get::<AiringTable>(swr_key, now_ms)?.into_hit();
                if let Some((table, _)) = &mut hit {
                    db.enrich_airing_with_russian_titles(table)?;
                    table.sort_by_airing_at();
                }
                Ok::<_, StoreError>(hit)
            })
            .await??;

            if let Some((entries, stale)) = hit {
                self.0
                    .emit(CoreEvent::AiringLoaded(Arc::new(entries.clone())));
                if stale {
                    let bg = self.clone();
                    tokio::spawn(async move {
                        if let Err(err) = bg.refresh_airing_network().await {
                            if !err.is_cancelled() {
                                tracing::warn!(%err, "background airing schedule refresh failed");
                            }
                        }
                    });
                }
                return Ok(entries);
            }
        }

        self.refresh_airing_network().await
    }

    async fn refresh_airing_network(&self) -> Result<AiringTable, CoreError> {
        let route = self.0.catalog_route();
        let censored = route.censored;
        let flight_res = self
            .0
            .airing_flight
            .execute((route.active, censored), async {
                let now_ms = now_unix_ms();
                let clients = self.0.clients();
                let now_sec = i64::try_from(now_ms / 1000).unwrap_or(0);
                let week_sec = 7 * 24 * 3600;
                let cancel = CancellationToken::new();

                let (mut entries, resolved_source) = self
                    .fetch_catalog(
                        route,
                        &clients,
                        clients.anilist.fetch_airing_schedule(
                            now_sec,
                            now_sec + week_sec,
                            1,
                            50,
                            censored,
                            &cancel,
                        ),
                        clients.shikimori.fetch_airing_schedule(censored, &cancel),
                    )
                    .await?;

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
                    Ok::<_, StoreError>(entries)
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
        let route = self.0.catalog_route();
        if page <= 3 {
            let db = Arc::clone(&self.0.db);
            let cached = tokio::task::spawn_blocking(move || {
                let key = feed_swr_key(route.active, route.censored, page);
                let Some((mut feed, _)) = db.swr_get::<HomeFeedPage>(&key, now_ms)?.into_hit()
                else {
                    return Ok::<_, StoreError>(None);
                };
                db.enrich_cards_with_russian_titles(&mut feed.cards)?;
                db.apply_watch_statuses(&mut feed.cards)?;
                Ok(Some(feed))
            })
            .await??;
            if let Some(feed) = cached {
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
        let (mut results, resolved_source) =
            self.fetch_search_page(route, &filter, &cancel).await?;
        let db = Arc::clone(&self.0.db);
        let ttl = self.0.home_ttl_secs;
        let feed = tokio::task::spawn_blocking(move || {
            db.upsert_media_card_table(&results.cards, now_ms)?;
            db.enrich_cards_with_russian_titles(&mut results.cards)?;
            let mut feed = HomeFeedPage {
                page,
                cards: results.cards,
                has_more: results.has_more,
            };
            if page <= 3 {
                let key = feed_swr_key(resolved_source, route.censored, page);
                db.swr_set(&key, &feed, now_ms, ttl, None)?;
            }
            db.apply_watch_statuses(&mut feed.cards)?;
            Ok::<_, StoreError>(feed)
        })
        .await??;

        self.0
            .emit(CoreEvent::HomeFeedPageLoaded(Arc::new(feed.clone())));
        Ok(feed)
    }

    /// Warms `banner_url` into the L2 disk `BlobStore` silently.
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

    async fn warm_spotlight_blobs(
        &self,
        detail: &MediaDetail,
        priority: LoadPriority,
        cancel: &CancellationToken,
    ) {
        let cover = async {
            if let Some(url) = &detail.card.cover_url {
                let _ = self
                    .0
                    .images()
                    .request_image(detail.card.id, ImageVariant::Cover, url, priority, cancel)
                    .await;
            }
        };
        tokio::join!(self.warm_banner_blob(detail, priority, cancel), cover);
    }

    /// Loads the Spotlight banner without triggering Detail navigation.
    pub async fn load_spotlight(&self, id: MediaId) -> Result<MediaDetail, CoreError> {
        let this = self.clone();
        let cached = tokio::task::spawn_blocking(move || this.get_cached_detail(id)).await??;
        let refresh_banner = cached.as_ref().is_some_and(|d| d.banner_url.is_none());
        let detail = match cached {
            Some(detail) => detail,
            None => {
                self.fetch_and_store_detail_inner(id, false, &CancellationToken::new())
                    .await?
            }
        };

        let shared = Arc::new(detail.clone());
        self.0.emit(CoreEvent::SpotlightLoaded(Arc::clone(&shared)));
        let bg_img = self.clone();
        tokio::spawn(async move {
            bg_img
                .warm_spotlight_blobs(&shared, LoadPriority::Visible, &CancellationToken::new())
                .await;
        });

        if refresh_banner {
            let bg = self.clone();
            tokio::spawn(async move {
                let cancel = CancellationToken::new();
                if let Ok(refreshed) = bg.fetch_and_store_detail_inner(id, false, &cancel).await {
                    if refreshed.banner_url.is_some() {
                        bg.warm_spotlight_blobs(&refreshed, LoadPriority::Visible, &cancel)
                            .await;
                        bg.0.emit(CoreEvent::SpotlightLoaded(Arc::new(refreshed)));
                    }
                }
            });
        }
        Ok(detail)
    }

    /// Predictively pre-warms Spotlight `MediaDetail` entries and their banner/cover blobs with bounded concurrency.
    pub async fn prefetch_spotlight(&self, ids: &[MediaId]) {
        if ids.is_empty() {
            return;
        }
        let this = self.clone();
        let ids = ids.to_vec();
        let entries = tokio::task::spawn_blocking(move || {
            let mut seen = HashSet::with_capacity(ids.len());
            let mut entries = Vec::with_capacity(ids.len());
            for id in ids {
                if seen.insert(id) {
                    entries.push((id, this.get_cached_detail(id).ok().flatten().map(Arc::new)));
                }
            }
            entries
        })
        .await
        .unwrap_or_default();

        let health = self.net_health();
        let can_fetch_net = health.online && !health.anilist_rate_limited;
        let sem = Arc::new(tokio::sync::Semaphore::new(2));
        let mut jobs = tokio::task::JoinSet::new();

        for (id, cached) in entries {
            if let Some(cached) = cached {
                self.0.emit(CoreEvent::SpotlightLoaded(Arc::clone(&cached)));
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
                    if let Ok(detail) = handle
                        .fetch_and_store_detail_inner(id, false, &cancel)
                        .await
                    {
                        handle
                            .warm_spotlight_blobs(&detail, LoadPriority::Preload, &cancel)
                            .await;
                        handle.0.emit(CoreEvent::SpotlightLoaded(Arc::new(detail)));
                    }
                });
            }
        }

        while jobs.join_next().await.is_some() {}
    }
}
