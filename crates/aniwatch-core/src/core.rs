use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aniwatch_net::{
    resolve_aniliberty_stream, AniListClient, AnilibertyClient, AnilibertyRelease, DatasetClient,
    DatasetFetchResult, KodikClient, KodikTranslationData, NetClient, NetConfig, NetError,
    ProxySettings, ANILIST_GRAPHQL_ENDPOINT, ANILIBERTY_TRANSLATION_ID,
};
use aniwatch_store::{BlobStats, BlobStore, CacheLookup, SqliteStore, DEFAULT_BLOB_BUDGET_BYTES};
use aniwatch_types::soa::{AiringTable, CollectionTable, EpisodeTable};
use aniwatch_types::video::{
    ResolvedStream, VideoQuality, VideoSourceKind, WatchPosition,
};
use aniwatch_types::{
    AppSettings, CollectionEntry, EpisodeNumber, HomeSnapshot, ImageVariant, LoadPriority, MalId,
    MediaDetail, MediaId, MediaSeason, NetHealth, SafeImageUrl, SearchFilter, SearchResults,
    ShelfSnapshot, UiCommand, ViewportRange, WatchStatus,
};
use bytes::Bytes;
use parking_lot::Mutex;
use smol_str::SmolStr;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::{CoreCommand, CoreEvent, ImageTarget};
use crate::images::ImagePipeline;

const HOME_SWR_KEY: &str = "anilist:home:shelves:v2";
const AIRING_SWR_KEY: &str = "anilist:airing:v2";
const DEFAULT_HOME_TTL_SECS: u64 = 900;
const DEFAULT_DETAIL_TTL_SECS: u64 = 3600;
const DEFAULT_AIRING_TTL_SECS: u64 = 600;
const DATASET_SYNC_INTERVAL_MS: u64 = 6 * 3600 * 1000;
const EVENT_CHANNEL_CAPACITY: usize = 256;

#[derive(Default)]
struct VideoSourcesState {
    aniliberty: Option<AnilibertyRelease>,
    kodik: Vec<KodikTranslationData>,
}

/// Configuration for initializing [`AppCore`] / [`CoreHandle`].
#[derive(Debug, Clone)]
pub struct CoreConfig {
    /// Path to SQLite database file, or `None` for in-memory SQLite (useful in tests).
    pub db_path: Option<PathBuf>,
    /// Directory for the disk image [`BlobStore`].
    pub blob_dir: PathBuf,
    /// Optional override for the AniList GraphQL endpoint (defaults to `ANILIST_GRAPHQL_ENDPOINT`).
    pub anilist_endpoint: Option<Box<str>>,
    pub proxy: ProxySettings,
    pub home_ttl_secs: u64,
    pub detail_ttl_secs: u64,
    pub https_only: bool,
}

impl CoreConfig {
    #[must_use]
    pub fn new(db_path: PathBuf, blob_dir: PathBuf) -> Self {
        Self {
            db_path: Some(db_path),
            blob_dir,
            anilist_endpoint: None,
            proxy: ProxySettings::default(),
            home_ttl_secs: DEFAULT_HOME_TTL_SECS,
            detail_ttl_secs: DEFAULT_DETAIL_TTL_SECS,
            https_only: true,
        }
    }

    #[must_use]
    pub fn in_memory(blob_dir: PathBuf) -> Self {
        Self {
            db_path: None,
            blob_dir,
            anilist_endpoint: None,
            proxy: ProxySettings::default(),
            home_ttl_secs: DEFAULT_HOME_TTL_SECS,
            detail_ttl_secs: DEFAULT_DETAIL_TTL_SECS,
            https_only: true,
        }
    }
}

/// Core application engine owning local storage, HTTP/2 networking, SWR cache, and image pipeline.
pub struct AppCore {
    db: Arc<SqliteStore>,
    blobs: Arc<BlobStore>,
    anilist: Arc<AniListClient>,
    dataset: Arc<DatasetClient>,
    aniliberty: Arc<AnilibertyClient>,
    kodik: Arc<KodikClient>,
    images: Arc<ImagePipeline>,
    events_tx: broadcast::Sender<CoreEvent>,
    blob_dir: PathBuf,
    home_ttl_secs: u64,
    detail_ttl_secs: u64,
    search_cancel: Mutex<Option<CancellationToken>>,
    video_sources: Mutex<HashMap<MediaId, VideoSourcesState>>,
}

impl AppCore {
    pub fn new(config: &CoreConfig) -> Result<Self, CoreError> {
        let db = match &config.db_path {
            Some(path) => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent)?;
                    }
                }
                Arc::new(SqliteStore::open(path)?)
            }
            None => Arc::new(SqliteStore::open_in_memory()?),
        };

        let settings = db.get_app_settings()?;
        let budget_bytes = u64::from(settings.cover_cache_budget_mib.max(16)) * 1024 * 1024;
        let blobs = Arc::new(BlobStore::new(
            &config.blob_dir,
            budget_bytes.max(DEFAULT_BLOB_BUDGET_BYTES.min(budget_bytes)),
            Arc::clone(&db),
        )?);

        let mut net_cfg = NetConfig::from_settings(&settings, config.proxy.clone());
        net_cfg.https_only = config.https_only;
        let net = Arc::new(NetClient::new(&net_cfg)?);

        let endpoint = config
            .anilist_endpoint
            .as_deref()
            .unwrap_or(ANILIST_GRAPHQL_ENDPOINT);
        let anilist = Arc::new(AniListClient::with_endpoint(Arc::clone(&net), endpoint));
        let dataset = Arc::new(DatasetClient::new(Arc::clone(&net)));
        let aniliberty = Arc::new(AnilibertyClient::new(Arc::clone(&net)));
        let kodik = Arc::new(KodikClient::new(Arc::clone(&net)));
        let images = Arc::new(ImagePipeline::new(Arc::clone(&blobs), Arc::clone(&net)));
        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);

        Ok(Self {
            db,
            blobs,
            anilist,
            dataset,
            aniliberty,
            kodik,
            images,
            events_tx,
            blob_dir: config.blob_dir.clone(),
            home_ttl_secs: config.home_ttl_secs,
            detail_ttl_secs: config.detail_ttl_secs,
            search_cancel: Mutex::new(None),
            video_sources: Mutex::new(HashMap::new()),
        })
    }

    #[must_use]
    pub fn db(&self) -> &Arc<SqliteStore> {
        &self.db
    }

    #[must_use]
    pub fn blobs(&self) -> &Arc<BlobStore> {
        &self.blobs
    }

    #[must_use]
    pub fn images(&self) -> &Arc<ImagePipeline> {
        &self.images
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.events_tx.subscribe()
    }

    #[must_use]
    pub fn net_health(&self) -> NetHealth {
        self.anilist.health()
    }

    fn emit(&self, event: CoreEvent) {
        let _ = self.events_tx.send(event);
    }
}

/// UniFFI-ready thread-safe handle to [`AppCore`].
#[derive(Clone)]
pub struct CoreHandle(Arc<AppCore>);

impl CoreHandle {
    pub fn new(config: &CoreConfig) -> Result<Self, CoreError> {
        Ok(Self(Arc::new(AppCore::new(config)?)))
    }

    #[must_use]
    pub fn inner(&self) -> &Arc<AppCore> {
        &self.0
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.0.subscribe()
    }

    /// Dispatches a [`CoreCommand`] asynchronously onto the current Tokio runtime.
    pub fn dispatch(&self, cmd: CoreCommand) {
        let handle = self.clone();
        tokio::spawn(async move {
            if let Err(err) = handle.execute(cmd).await {
                if !matches!(err, CoreError::Cancelled) {
                    tracing::warn!(%err, "command execution failed");
                    handle.0.emit(CoreEvent::Error(SmolStr::from(err.to_string())));
                    handle.0.emit(CoreEvent::NetHealthChanged(handle.net_health()));
                }
            }
        });
    }

    /// Dispatches a [`UiCommand`] asynchronously onto the current Tokio runtime.
    pub fn dispatch_ui(&self, cmd: UiCommand) {
        self.dispatch(CoreCommand::from(cmd));
    }

    /// Executes a [`CoreCommand`] to completion (useful for deterministic awaiting/testing).
    pub async fn execute(&self, cmd: CoreCommand) -> Result<(), CoreError> {
        let res = self.execute_inner(cmd).await;
        if let Err(ref err) = res {
            if !matches!(err, CoreError::Cancelled) {
                self.0.emit(CoreEvent::NetHealthChanged(self.net_health()));
            }
        }
        res
    }

    async fn execute_inner(&self, cmd: CoreCommand) -> Result<(), CoreError> {
        match cmd {
            CoreCommand::LoadHome => {
                let _ = self.load_home(false).await?;
            }
            CoreCommand::RefreshHome => {
                let _ = self.load_home(true).await?;
            }
            CoreCommand::Search(filter) => {
                let _ = self.search(*filter).await?;
            }
            CoreCommand::LoadDetail(id) => {
                let _ = self.load_detail(id).await?;
            }
            CoreCommand::UpsertCollection(entry) => {
                self.upsert_collection(&entry)?;
            }
            CoreCommand::DeleteCollection(id) => {
                let _ = self.delete_collection(id)?;
            }
            CoreCommand::SetWatchStatus {
                media_id,
                status,
                progress,
            } => {
                self.set_watch_status(media_id, status, progress)?;
            }
            CoreCommand::UpdateViewport {
                range,
                visible,
                preload,
            } => {
                self.update_viewport(range, &visible, &preload);
            }
            CoreCommand::ClearCache => {
                let _ = self.clear_cache()?;
            }
            CoreCommand::UpdateSettings(settings) => {
                self.update_settings(*settings)?;
            }
            CoreCommand::UpdateProxy(_) => {
                // Proxy updates take effect on next client initialization.
                self.0.emit(CoreEvent::NetHealthChanged(self.net_health()));
            }
            CoreCommand::LoadAiringSchedule => {
                let _ = self.load_airing_schedule().await?;
            }
            CoreCommand::LoadVideoSources {
                media_id,
                mal_id,
                title,
            } => {
                self.load_video_sources(media_id, mal_id, &title).await?;
            }
            CoreCommand::SelectTranslation {
                media_id,
                source,
                translation_id,
            } => {
                self.select_translation(media_id, source, &translation_id)?;
            }
            CoreCommand::ResolveStream {
                media_id,
                source,
                translation_id,
                episode,
                quality,
            } => {
                let _ = self
                    .resolve_stream(media_id, source, &translation_id, episode, quality)
                    .await?;
            }
            CoreCommand::SaveWatchPosition {
                media_id,
                episode,
                position_sec,
                duration_sec,
            } => {
                self.save_watch_position(media_id, episode, position_sec, duration_sec)?;
            }
            CoreCommand::SyncDataset => {
                let _ = self.sync_dataset(true).await?;
            }
        }
        Ok(())
    }

    /// Local-first Home loader:
    /// - Immediately emits cached SQLite shelves & collection if present.
    /// - Triggers background SWR refresh when stale; fetches synchronously only on cache miss or `force_refresh`.
    pub async fn load_home(&self, force_refresh: bool) -> Result<HomeSnapshot, CoreError> {
        let now_ms = now_unix_ms();
        let db = Arc::clone(&self.0.db);
        let (lookup, collection) = tokio::task::spawn_blocking(move || {
            let mut lookup = db.swr_get::<Vec<ShelfSnapshot>>(HOME_SWR_KEY, now_ms)?;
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
            .emit(CoreEvent::CollectionUpdated(Box::new(collection)));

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
                    self.0.emit(CoreEvent::HomeUpdated(Box::new(snap.clone())));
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
                    self.0.emit(CoreEvent::HomeUpdated(Box::new(snap.clone())));

                    // Background SWR refresh.
                    let bg = self.clone();
                    tokio::spawn(async move {
                        if let Err(err) = bg.refresh_home_network().await {
                            bg.0.emit(CoreEvent::Error(SmolStr::from(err.to_string())));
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
        let (season, year) = current_season_and_year();
        let cancel = CancellationToken::new();
        let mut shelves = self
            .0
            .anilist
            .fetch_home_shelves(season, year, 20, &cancel)
            .await?
            .into_vec();

        let now_ms = now_unix_ms();
        let db = Arc::clone(&self.0.db);
        let ttl = self.0.home_ttl_secs;
        let (shelves_enriched, collection) = tokio::task::spawn_blocking(move || {
            for shelf in &mut shelves {
                db.upsert_media_card_table(&shelf.cards, now_ms)?;
                db.enrich_cards_with_russian_titles(&mut shelf.cards)?;
            }
            db.swr_set(HOME_SWR_KEY, &shelves, now_ms, ttl, None)?;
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
        self.0.emit(CoreEvent::HomeUpdated(Box::new(snap.clone())));
        self.0.emit(CoreEvent::NetHealthChanged(snap.net_health));
        Ok(snap)
    }

    /// Searches anime, cancelling any previous in-flight search request.
    pub async fn search(&self, filter: SearchFilter) -> Result<SearchResults, CoreError> {
        let cancel = CancellationToken::new();
        {
            let mut guard = self.0.search_cancel.lock();
            if let Some(prev) = guard.replace(cancel.clone()) {
                prev.cancel();
            }
        }

        let mut results = self.0.anilist.search(&filter, 24, &cancel).await?;
        let db = Arc::clone(&self.0.db);
        let (mut results, collection) = tokio::task::spawn_blocking(move || {
            db.enrich_cards_with_russian_titles(&mut results.cards)?;
            let collection = db.load_collection_table()?;
            Ok::<_, aniwatch_store::StoreError>((results, collection))
        })
        .await??;

        let status_map = build_status_map(&collection);
        for (idx, id) in results.cards.ids.iter().enumerate() {
            results.cards.watch_statuses[idx] = status_map.get(id).copied();
        }

        self.0
            .emit(CoreEvent::SearchLoaded(Box::new(results.clone())));
        Ok(results)
    }

    /// Loads full media details with SQLite SWR caching and dataset Russian title enrichment.
    pub async fn load_detail(&self, id: MediaId) -> Result<MediaDetail, CoreError> {
        let db = Arc::clone(&self.0.db);
        let cached = tokio::task::spawn_blocking(move || {
            let Some(mut detail) = db.get_media_detail(id)? else {
                return Ok::<_, aniwatch_store::StoreError>(None);
            };
            if detail.card.mal_id.is_none() {
                detail.card.mal_id = db.lookup_mal_id(id)?;
            }
            if detail.russian_title.is_none() {
                detail.russian_title = db.lookup_russian_title_by_anilist(id)?;
            }
            Ok(Some(detail))
        })
        .await??;

        if let Some(detail) = cached {
            self.0
                .emit(CoreEvent::MediaLoaded(Box::new(detail.clone())));
            let bg = self.clone();
            tokio::spawn(async move {
                let _ = bg.fetch_and_store_detail(id).await;
            });
            return Ok(detail);
        }

        self.fetch_and_store_detail(id).await
    }

    async fn fetch_and_store_detail(&self, id: MediaId) -> Result<MediaDetail, CoreError> {
        let cancel = CancellationToken::new();
        let mut detail = self.0.anilist.fetch_media_detail(id, &cancel).await?;
        let now_ms = now_unix_ms();
        let db = Arc::clone(&self.0.db);
        let ttl = self.0.detail_ttl_secs;
        let detail = tokio::task::spawn_blocking(move || {
            if detail.card.mal_id.is_none() {
                detail.card.mal_id = db.lookup_mal_id(id)?;
            }
            if detail.russian_title.is_none() {
                detail.russian_title = db.lookup_russian_title_by_anilist(id)?;
            }
            db.upsert_media_detail(&detail, now_ms)?;
            let key = format!("anilist:detail:v2:{}", id.get());
            db.swr_set(&key, &detail, now_ms, ttl, None)?;
            Ok::<_, aniwatch_store::StoreError>(detail)
        })
        .await??;

        self.0
            .emit(CoreEvent::MediaLoaded(Box::new(detail.clone())));
        Ok(detail)
    }

    /// Synchronizes `animori-data` Russian titles & MAL-AniList mappings into SQLite,
    /// throttled via `dataset_meta` (`checked_at_ms` + `etag`).
    pub async fn sync_dataset(&self, force: bool) -> Result<Option<(u32, u32)>, CoreError> {
        let now_ms = now_unix_ms();
        let db = Arc::clone(&self.0.db);
        let (last_checked, cached_etag) = tokio::task::spawn_blocking(move || {
            let checked = db
                .get_setting::<u64>("dataset_checked_at_ms")?
                .unwrap_or(0);
            let etag = db.get_dataset_meta("etag")?;
            Ok::<_, aniwatch_store::StoreError>((checked, etag))
        })
        .await??;

        if !force && now_ms.saturating_sub(last_checked) < DATASET_SYNC_INTERVAL_MS {
            return Ok(None);
        }

        let cancel = CancellationToken::new();
        let fetch_res = self
            .0
            .dataset
            .fetch_if_updated(cached_etag.as_deref(), &cancel)
            .await?;

        match fetch_res {
            DatasetFetchResult::Unchanged => {
                let db = Arc::clone(&self.0.db);
                tokio::task::spawn_blocking(move || {
                    db.set_setting("dataset_checked_at_ms", &now_ms, now_ms)
                })
                .await??;
                Ok(None)
            }
            DatasetFetchResult::Updated { etag, payload } => {
                let titles_count = u32::try_from(payload.titles.len()).unwrap_or(u32::MAX);
                let pairs_count = u32::try_from(payload.mal_map.len()).unwrap_or(u32::MAX);
                let db = Arc::clone(&self.0.db);
                tokio::task::spawn_blocking(move || {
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
                    db.set_setting("dataset_checked_at_ms", &now_ms, now_ms)
                })
                .await??;

                self.0.emit(CoreEvent::DatasetSynced {
                    titles_count,
                    pairs_count,
                });
                Ok(Some((titles_count, pairs_count)))
            }
        }
    }

    /// Loads available translations and episodes from Aniliberty and Kodik concurrently.
    pub async fn load_video_sources(
        &self,
        media_id: MediaId,
        mal_id: Option<MalId>,
        title: &str,
    ) -> Result<(), CoreError> {
        let db = Arc::clone(&self.0.db);
        let (resolved_mal, ru_title, positions) = tokio::task::spawn_blocking(move || {
            let resolved_mal = match mal_id {
                Some(m) => Some(m),
                None => db.lookup_mal_id(media_id)?,
            };
            let ru_title = db.lookup_russian_title_by_anilist(media_id)?;
            let positions = db.list_watch_positions(media_id)?;
            Ok::<_, aniwatch_store::StoreError>((resolved_mal, ru_title, positions))
        })
        .await??;

        let search_title = ru_title.as_deref().unwrap_or(title);
        let cancel = CancellationToken::new();

        let (alib_res, kodik_res) = tokio::join!(
            self.0.aniliberty.search_releases(search_title, &cancel),
            self.0
                .kodik
                .search_by_mal_or_title(resolved_mal, title, &cancel),
        );

        let aniliberty = alib_res.ok().and_then(|mut list| list.drain(..).next());
        let kodik = kodik_res.unwrap_or_default();

        let mut translations = Vec::new();
        let mut active_episodes = EpisodeTable::new();

        if let Some(ref rel) = aniliberty {
            translations.push(rel.to_translation_option());
            active_episodes = rel.episodes.clone();
        }
        for k in &kodik {
            translations.push(k.option.clone());
            if active_episodes.is_empty() {
                active_episodes = k.episodes.clone();
            }
        }

        merge_watch_positions(&mut active_episodes, &positions);

        {
            let mut cache = self.0.video_sources.lock();
            cache.insert(media_id, VideoSourcesState { aniliberty, kodik });
        }

        self.0.emit(CoreEvent::VideoSourcesLoaded {
            media_id,
            translations: translations.into_boxed_slice(),
            episodes: Box::new(active_episodes),
        });
        Ok(())
    }

    /// Switches active translation from the cached video sources and re-emits `VideoSourcesLoaded`.
    pub fn select_translation(
        &self,
        media_id: MediaId,
        source: VideoSourceKind,
        translation_id: &str,
    ) -> Result<(), CoreError> {
        let (translations, mut episodes) = {
            let cache = self.0.video_sources.lock();
            let Some(state) = cache.get(&media_id) else {
                return Ok(());
            };
            let mut translations = Vec::new();
            let mut selected = EpisodeTable::new();

            if let Some(ref rel) = state.aniliberty {
                translations.push(rel.to_translation_option());
                if source == VideoSourceKind::Aniliberty
                    && translation_id == ANILIBERTY_TRANSLATION_ID
                {
                    selected = rel.episodes.clone();
                }
            }
            for k in &state.kodik {
                translations.push(k.option.clone());
                if source == VideoSourceKind::Kodik && k.option.id.as_str() == translation_id {
                    selected = k.episodes.clone();
                }
            }
            (translations, selected)
        };

        let positions = self.0.db.list_watch_positions(media_id)?;
        merge_watch_positions(&mut episodes, &positions);

        self.0.emit(CoreEvent::VideoSourcesLoaded {
            media_id,
            translations: translations.into_boxed_slice(),
            episodes: Box::new(episodes),
        });
        Ok(())
    }

    /// Resolves a playable HLS stream URL for the requested source, translation, episode, and quality.
    pub async fn resolve_stream(
        &self,
        media_id: MediaId,
        source: VideoSourceKind,
        translation_id: &str,
        episode: EpisodeNumber,
        quality: VideoQuality,
    ) -> Result<ResolvedStream, CoreError> {
        enum Lookup {
            Aniliberty(Option<ResolvedStream>),
            KodikUrl(Option<Box<str>>),
        }

        let lookup = {
            let cache = self.0.video_sources.lock();
            let state = cache.get(&media_id);
            match source {
                VideoSourceKind::Aniliberty => {
                    let stream = state
                        .and_then(|s| s.aniliberty.as_ref())
                        .and_then(|rel| resolve_aniliberty_stream(&rel.episodes, episode.get(), quality));
                    Lookup::Aniliberty(stream)
                }
                VideoSourceKind::Kodik => {
                    let link = state
                        .and_then(|s| s.kodik.iter().find(|k| k.option.id.as_str() == translation_id))
                        .and_then(|k| {
                            k.episode_links
                                .iter()
                                .find(|(num, _)| *num == episode.get())
                                .map(|(_, l)| l.clone())
                        });
                    Lookup::KodikUrl(link)
                }
            }
        };

        let stream = match lookup {
            Lookup::Aniliberty(Some(stream)) => stream,
            Lookup::Aniliberty(None) => {
                return Err(CoreError::Net(NetError::Decode(SmolStr::new_inline(
                    "aniliberty stream not found for episode",
                ))));
            }
            Lookup::KodikUrl(Some(page_url)) => {
                let cancel = CancellationToken::new();
                self.0
                    .kodik
                    .resolve_stream(&page_url, quality, &cancel)
                    .await?
            }
            Lookup::KodikUrl(None) => {
                return Err(CoreError::Net(NetError::Decode(SmolStr::new_inline(
                    "kodik episode link not found",
                ))));
            }
        };

        self.0.emit(CoreEvent::StreamResolved {
            media_id,
            episode,
            stream: Box::new(stream.clone()),
        });
        Ok(stream)
    }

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
            let existing = self
                .0
                .db
                .list_collection()?
                .into_iter()
                .find(|e| e.media_id == media_id);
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

    /// Loads the airing schedule with SWR caching.
    pub async fn load_airing_schedule(&self) -> Result<AiringTable, CoreError> {
        let now_ms = now_unix_ms();
        let db = Arc::clone(&self.0.db);
        let lookup = tokio::task::spawn_blocking(move || {
            let mut lookup = db.swr_get::<AiringTable>(AIRING_SWR_KEY, now_ms)?;
            if let CacheLookup::Fresh(ref mut table) = lookup {
                db.enrich_airing_with_russian_titles(table)?;
                table.sort_by_airing_at();
            }
            Ok::<_, aniwatch_store::StoreError>(lookup)
        })
        .await??;

        if let CacheLookup::Fresh(entries) = lookup {
            self.0.emit(CoreEvent::AiringLoaded(Box::new(entries.clone())));
            return Ok(entries);
        }

        let now_sec = i64::try_from(now_ms / 1000).unwrap_or(0);
        let week_sec = 7 * 24 * 3600;
        let cancel = CancellationToken::new();
        let mut entries = self
            .0
            .anilist
            .fetch_airing_schedule(now_sec, now_sec + week_sec, 1, 50, &cancel)
            .await?;

        let db = Arc::clone(&self.0.db);
        let entries = tokio::task::spawn_blocking(move || {
            db.enrich_airing_with_russian_titles(&mut entries)?;
            entries.sort_by_airing_at();
            db.swr_set(AIRING_SWR_KEY, &entries, now_ms, DEFAULT_AIRING_TTL_SECS, None)?;
            Ok::<_, aniwatch_store::StoreError>(entries)
        })
        .await??;

        self.0
            .emit(CoreEvent::AiringLoaded(Box::new(entries.clone())));
        Ok(entries)
    }

    /// Requests an image via L2 `BlobStore` -> L3 `Singleflight` + `PriorityScheduler`.
    pub async fn request_image(
        &self,
        media_id: MediaId,
        variant: ImageVariant,
        url: SafeImageUrl,
        priority: LoadPriority,
        cancel: CancellationToken,
    ) -> Result<Bytes, CoreError> {
        self.0
            .images
            .request_image(media_id, variant, &url, priority, &cancel)
            .await
    }

    /// Updates active viewport, cancelling obsolete image fetches and scheduling visible/preload ones.
    pub fn update_viewport(
        &self,
        range: ViewportRange,
        visible: &[ImageTarget],
        preload: &[ImageTarget],
    ) {
        self.0
            .images
            .update_viewport(range, visible, preload, &self.0.events_tx);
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
            .emit(CoreEvent::CollectionUpdated(Box::new(table)));
        Ok(())
    }

    pub fn delete_collection(&self, media_id: MediaId) -> Result<bool, CoreError> {
        let deleted = self.0.db.delete_collection(media_id)?;
        let table = self.0.db.load_collection_table()?;
        self.0
            .emit(CoreEvent::CollectionUpdated(Box::new(table)));
        Ok(deleted)
    }

    pub fn set_watch_status(
        &self,
        media_id: MediaId,
        status: WatchStatus,
        progress: u16,
    ) -> Result<(), CoreError> {
        let existing = self
            .0
            .db
            .list_collection()?
            .into_iter()
            .find(|e| e.media_id == media_id);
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

    pub fn blob_stats(&self) -> Result<BlobStats, CoreError> {
        Ok(self.0.blobs.stats()?)
    }

    pub fn clear_cache(&self) -> Result<BlobStats, CoreError> {
        if self.0.blob_dir.exists() {
            for entry in std::fs::read_dir(&self.0.blob_dir)? {
                let entry = entry?;
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("bin") {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        let stats = BlobStats {
            count: 0,
            total_bytes: 0,
            max_bytes: self.0.blobs.stats()?.max_bytes,
        };
        self.0.emit(CoreEvent::CacheCleared(stats));
        Ok(stats)
    }

    pub fn get_settings(&self) -> Result<AppSettings, CoreError> {
        Ok(self.0.db.get_app_settings()?)
    }

    pub fn update_settings(&self, settings: AppSettings) -> Result<(), CoreError> {
        self.0.db.set_app_settings(&settings, now_unix_ms())?;
        self.0
            .emit(CoreEvent::SettingsUpdated(Box::new(settings)));
        Ok(())
    }

    #[must_use]
    pub fn net_health(&self) -> NetHealth {
        self.0.net_health()
    }
}

fn merge_watch_positions(episodes: &mut EpisodeTable, positions: &[WatchPosition]) {
    for pos in positions {
        if let Some(idx) = episodes.find_by_number(pos.episode.get()) {
            episodes.position_sec[idx] = pos.position_sec;
            episodes.duration_sec[idx] = pos.duration_sec;
            episodes.watched[idx] = pos.duration_sec > 60
                && u64::from(pos.position_sec) * 100 >= u64::from(pos.duration_sec) * 85;
        }
    }
}

fn build_status_map(collection: &CollectionTable) -> HashMap<MediaId, WatchStatus> {
    let mut map = HashMap::with_capacity(collection.len());
    for i in 0..collection.len() {
        map.insert(collection.media_ids[i], collection.statuses[i]);
    }
    map
}

fn apply_watch_statuses(shelves: &mut [ShelfSnapshot], statuses: &HashMap<MediaId, WatchStatus>) {
    if statuses.is_empty() {
        return;
    }
    for shelf in shelves {
        for (idx, id) in shelf.cards.ids.iter().enumerate() {
            shelf.cards.watch_statuses[idx] = statuses.get(id).copied();
        }
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn current_season_and_year() -> (MediaSeason, u16) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = secs / 86_400;
    let approx_year = 1970 + (days / 365) as u16;
    let day_of_year = days % 365;
    let season = match day_of_year {
        0..=89 => MediaSeason::Winter,
        90..=180 => MediaSeason::Spring,
        181..=272 => MediaSeason::Summer,
        _ => MediaSeason::Fall,
    };
    (season, approx_year)
}

/// Helper for tests and callers needing a tiny timeout on event waiting.
pub async fn recv_event_timeout(
    rx: &mut broadcast::Receiver<CoreEvent>,
    timeout: Duration,
) -> Option<CoreEvent> {
    tokio::time::timeout(timeout, rx.recv())
        .await
        .ok()
        .and_then(Result::ok)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use aniwatch_types::soa::MediaCardTable;
    use aniwatch_types::{MediaFormat, Score100, ShelfKind};
    use tempfile::tempdir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    fn sample_shelf() -> ShelfSnapshot {
        let id = MediaId::try_from(154587u32).unwrap();
        let card = aniwatch_types::MediaCard {
            id,
            mal_id: None,
            title: SmolStr::new_inline("Frieren"),
            thumb_url: Some(SafeImageUrl::try_from("https://s4.anilist.co/thumb.jpg").unwrap()),
            cover_url: None,
            genres: Arc::from([SmolStr::new_inline("Fantasy")]),
            episodes: Some(28),
            year: Some(2023),
            score: Some(Score100::try_from(91u8).unwrap()),
            format: MediaFormat::Tv,
            watch_status: None,
        };
        let mut cards = MediaCardTable::with_capacity(1);
        cards.push(card, None);
        ShelfSnapshot {
            kind: ShelfKind::Trending,
            title: SmolStr::new_inline("Trending Now"),
            cards,
            has_more: true,
        }
    }

    async fn spawn_mock_anilist_server(hits: Arc<AtomicUsize>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body = r#"{"data":{"trending":{"pageInfo":{"hasNextPage":false},"media":[{"id":154587,"idMal":52991,"title":{"romaji":"Sousou no Frieren","english":"Frieren","native":null},"coverImage":{"medium":"https://s4.anilist.co/t.jpg","large":null,"extraLarge":null},"genres":["Fantasy"],"episodes":28,"seasonYear":2023,"averageScore":91,"format":"TV"}]},"seasonal":{"pageInfo":{"hasNextPage":false},"media":[]},"popular":{"pageInfo":{"hasNextPage":false},"media":[]}}}"#;

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                hits.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        format!("http://{addr}")
    }

    #[tokio::test]
    async fn instant_sqlite_cache_hit_and_collection_status_overlay() {
        let dir = tempdir().unwrap();
        let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();

        let media_id = MediaId::try_from(154587u32).unwrap();
        handle
            .upsert_collection(&CollectionEntry {
                media_id,
                mal_id: None,
                status: WatchStatus::Watching,
                progress: 10,
                score: None,
                updated_at_ms: 1000,
            })
            .unwrap();

        let now = now_unix_ms();
        handle
            .inner()
            .db()
            .swr_set(HOME_SWR_KEY, &vec![sample_shelf()], now, 900, None)
            .unwrap();

        let mut rx = handle.subscribe();
        let snap = handle.load_home(false).await.unwrap();
        assert!(snap.from_cache);
        assert_eq!(snap.shelves.len(), 1);
        assert_eq!(
            snap.shelves[0].cards.watch_statuses[0],
            Some(WatchStatus::Watching)
        );

        let ev1 = rx.recv().await.unwrap();
        assert!(matches!(ev1, CoreEvent::CollectionUpdated(_)));
        let ev2 = rx.recv().await.unwrap();
        assert!(matches!(ev2, CoreEvent::HomeUpdated(s) if s.from_cache));
    }

    #[tokio::test]
    async fn stale_cache_emits_immediately_and_triggers_swr_background_refresh() {
        let dir = tempdir().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let endpoint = spawn_mock_anilist_server(Arc::clone(&hits)).await;

        let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
        cfg.anilist_endpoint = Some(endpoint.into_boxed_str());
        cfg.https_only = false;
        let handle = CoreHandle::new(&cfg).unwrap();

        // Seed expired SWR entry (fetched_at = 0, ttl = 1s -> definitely stale).
        handle
            .inner()
            .db()
            .swr_set(HOME_SWR_KEY, &vec![sample_shelf()], 0, 1, None)
            .unwrap();

        let mut rx = handle.subscribe();
        let snap = handle.load_home(false).await.unwrap();
        assert!(snap.from_cache);

        // Wait for background SWR HomeUpdated { from_cache: false }.
        let mut got_fresh = false;
        for _ in 0..10 {
            if let Some(CoreEvent::HomeUpdated(fresh)) =
                recv_event_timeout(&mut rx, Duration::from_secs(2)).await
            {
                if !fresh.from_cache {
                    got_fresh = true;
                    assert_eq!(fresh.shelves.len(), 3);
                    assert_eq!(fresh.shelves[0].cards.titles[0], "Frieren");
                    break;
                }
            }
        }
        assert!(got_fresh, "expected background SWR refresh event");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn viewport_update_cancels_scrolled_out_tokens() {
        let dir = tempdir().unwrap();
        let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();

        let old_id = MediaId::try_from(100u32).unwrap();
        let keep_id = MediaId::try_from(200u32).unwrap();
        let old_token = CancellationToken::new();
        let keep_token = CancellationToken::new();

        handle
            .inner()
            .images()
            .track_token_for_test(old_id, ImageVariant::Thumb, old_token.clone());
        handle
            .inner()
            .images()
            .track_token_for_test(keep_id, ImageVariant::Thumb, keep_token.clone());

        let range = ViewportRange::new(0, 1, 2, 2, 3).unwrap();
        let visible = vec![ImageTarget {
            media_id: keep_id,
            thumb_url: Some(SafeImageUrl::try_from("https://s4.anilist.co/keep.jpg").unwrap()),
            cover_url: None,
            banner_url: None,
        }];
        handle.update_viewport(range, &visible, &[]);

        assert!(old_token.is_cancelled());
        assert!(!keep_token.is_cancelled());
    }

    #[tokio::test]
    async fn offline_collection_crud_persists_and_emits_events() {
        let dir = tempdir().unwrap();
        let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();
        let mut rx = handle.subscribe();

        let id = MediaId::try_from(42u32).unwrap();
        handle
            .set_watch_status(id, WatchStatus::Planning, 0)
            .unwrap();
        assert_eq!(handle.list_collection().unwrap().len(), 1);
        assert!(matches!(
            rx.recv().await.unwrap(),
            CoreEvent::CollectionUpdated(table) if table.len() == 1 && table.statuses[0] == WatchStatus::Planning
        ));

        handle
            .set_watch_status(id, WatchStatus::Watching, 5)
            .unwrap();
        let list = handle.list_collection().unwrap();
        assert_eq!(list[0].progress, 5);
        assert_eq!(list[0].status, WatchStatus::Watching);

        assert!(handle.delete_collection(id).unwrap());
        assert!(handle.list_collection().unwrap().is_empty());
    }

    #[tokio::test]
    async fn image_pipeline_serves_l2_blob_cache_without_network() {
        let dir = tempdir().unwrap();
        let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();
        let id = MediaId::try_from(77u32).unwrap();
        let payload = b"fake-webp-bytes";
        handle
            .inner()
            .blobs()
            .put(id, ImageVariant::Thumb, payload, 1000)
            .unwrap();

        let url = SafeImageUrl::try_from("https://s4.anilist.co/unreachable.jpg").unwrap();
        let bytes = handle
            .request_image(
                id,
                ImageVariant::Thumb,
                url,
                LoadPriority::Visible,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(bytes.as_ref(), payload);
    }

    #[tokio::test]
    async fn save_watch_position_auto_advances_collection_at_85_percent() {
        let dir = tempdir().unwrap();
        let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();
        let id = MediaId::try_from(154587u32).unwrap();
        let ep1 = EpisodeNumber::try_from(1u16).unwrap();
        let ep2 = EpisodeNumber::try_from(2u16).unwrap();

        // Short duration (<= 60s) must NOT auto-advance.
        handle.save_watch_position(id, ep1, 55, 60).unwrap();
        assert!(handle.list_collection().unwrap().is_empty());

        // < 85% must NOT auto-advance.
        handle.save_watch_position(id, ep1, 800, 1000).unwrap();
        assert!(handle.list_collection().unwrap().is_empty());

        // >= 85% and > 60s MUST auto-advance collection progress.
        handle.save_watch_position(id, ep2, 850, 1000).unwrap();
        let col = handle.list_collection().unwrap();
        assert_eq!(col.len(), 1);
        assert_eq!(col[0].progress, 2);
        assert_eq!(col[0].status, WatchStatus::Watching);
    }
}
