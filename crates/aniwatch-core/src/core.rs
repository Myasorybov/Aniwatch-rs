use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aniwatch_net::{
    probe_url, resolve_aniliberty_stream, AniListClient, AnilibertyClient, AnilibertyRelease,
    DatasetClient, DatasetFetchResult, KodikClient, KodikTranslationData, NetClient, NetConfig,
    NetError, ProxyMode, ProxySettings, ShikimoriClient, Singleflight, ANILIBERTY_API_BASE,
    ANILIBERTY_TRANSLATION_ID, ANILIST_GRAPHQL_ENDPOINT, KODIK_PLAYER_BASE, KODIK_SEARCH_BASE,
};
use aniwatch_store::{
    BlobStats, BlobStore, CacheLookup, SqliteStore, StoredProxyConfig, StoredProxyMode,
    DEFAULT_BLOB_BUDGET_BYTES,
};
use aniwatch_types::soa::{AiringTable, CollectionTable, EpisodeTable};
use aniwatch_types::video::{
    ResolvedStream, TranslationOption, VideoQuality, VideoSourceKind, WatchPosition,
};
use aniwatch_types::{
    AppSettings, CatalogSource, CollectionEntry, EpisodeNumber, HomeSnapshot, ImageVariant,
    LoadPriority, MalId, MediaDetail, MediaId, MediaSeason, NetHealth, ProxyDiagnostics,
    SafeImageUrl, SearchFilter, SearchResults, ShelfSnapshot, UiCommand, ViewportRange,
    WatchStatus,
};
use bytes::Bytes;
use parking_lot::{Mutex, RwLock};
use smallvec::SmallVec;
use smol_str::SmolStr;
use tokio::sync::{broadcast, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::{CoreCommand, CoreEvent, ImageTarget, PrefetchTarget};
use crate::images::ImagePipeline;

const HOME_SWR_KEY: &str = "anilist:home:shelves:v2";
const AIRING_SWR_KEY: &str = "anilist:airing:v2";
const DEFAULT_HOME_TTL_SECS: u64 = 900;
const DEFAULT_DETAIL_TTL_SECS: u64 = 3600;
const DEFAULT_AIRING_TTL_SECS: u64 = 600;
const DATASET_SYNC_INTERVAL_MS: u64 = 6 * 3600 * 1000;
const VIDEO_SOURCES_TTL_MS: u64 = 10 * 60 * 1000;
const STREAM_TTL_MS: u64 = 5 * 60 * 1000;
const ANILIST_CIRCUIT_COOLDOWN_MS: u64 = 5 * 60 * 1000;
const MAX_CACHED_STREAMS: usize = 128;
const EVENT_CHANNEL_CAPACITY: usize = 256;

type StreamCacheKey = (
    MediaId,
    VideoSourceKind,
    SmolStr,
    EpisodeNumber,
    VideoQuality,
);

#[derive(Clone, Default)]
struct VideoSourcesState {
    aniliberty: Option<AnilibertyRelease>,
    kodik: Vec<KodikTranslationData>,
    fetched_at_ms: u64,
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
    pub shikimori_base: Option<Box<str>>,
    pub aniliberty_base: Option<Box<str>>,
    pub kodik_search_base: Option<Box<str>>,
    pub kodik_player_base: Option<Box<str>>,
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
            shikimori_base: None,
            aniliberty_base: None,
            kodik_search_base: None,
            kodik_player_base: None,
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
            shikimori_base: None,
            aniliberty_base: None,
            kodik_search_base: None,
            kodik_player_base: None,
            proxy: ProxySettings::default(),
            home_ttl_secs: DEFAULT_HOME_TTL_SECS,
            detail_ttl_secs: DEFAULT_DETAIL_TTL_SECS,
            https_only: true,
        }
    }
}

struct NetClients {
    anilist: Arc<AniListClient>,
    shikimori: Arc<ShikimoriClient>,
    dataset: Arc<DatasetClient>,
    aniliberty: Arc<AnilibertyClient>,
    kodik: Arc<KodikClient>,
    images: Arc<ImagePipeline>,
    net: Arc<NetClient>,
}

/// Core application engine owning local storage, HTTP/2 networking, SWR cache, and image pipeline.
pub struct AppCore {
    db: Arc<SqliteStore>,
    blobs: Arc<BlobStore>,
    clients: RwLock<Arc<NetClients>>,
    events_tx: broadcast::Sender<CoreEvent>,
    blob_dir: PathBuf,
    anilist_endpoint: Option<Box<str>>,
    shikimori_base: Option<Box<str>>,
    aniliberty_base: Option<Box<str>>,
    kodik_search_base: Option<Box<str>>,
    kodik_player_base: Option<Box<str>>,
    https_only: bool,
    home_ttl_secs: u64,
    detail_ttl_secs: u64,
    anilist_blocked_until_ms: AtomicU64,
    search_cancel: Mutex<Option<CancellationToken>>,
    video_sources: Mutex<HashMap<MediaId, VideoSourcesState>>,
    video_sources_flight: Singleflight<MediaId, ()>,
    resolved_streams: Mutex<HashMap<StreamCacheKey, (ResolvedStream, u64)>>,
    speculative_sem: Arc<Semaphore>,
    hover_cancel: Mutex<Option<CancellationToken>>,
    idle_cancel: Mutex<Option<CancellationToken>>,
}

fn build_net_clients(
    settings: &AppSettings,
    proxy: ProxySettings,
    shiki_mirror: Option<&str>,
    blobs: &Arc<BlobStore>,
    config: &CoreConfig,
) -> Result<Arc<NetClients>, CoreError> {
    let mut net_cfg = NetConfig::from_settings(settings, proxy);
    net_cfg.https_only = config.https_only;
    let net = Arc::new(NetClient::new(&net_cfg)?);

    let endpoint = config
        .anilist_endpoint
        .as_deref()
        .unwrap_or(ANILIST_GRAPHQL_ENDPOINT);
    let anilist = Arc::new(AniListClient::with_endpoint(Arc::clone(&net), endpoint));
    let shikimori = match config.shikimori_base.as_deref() {
        Some(base) => Arc::new(ShikimoriClient::with_base_url(Arc::clone(&net), base)),
        None => Arc::new(ShikimoriClient::new(Arc::clone(&net), shiki_mirror)),
    };
    let dataset = Arc::new(DatasetClient::new(Arc::clone(&net)));
    let aniliberty = Arc::new(AnilibertyClient::with_base_url(
        Arc::clone(&net),
        config
            .aniliberty_base
            .as_deref()
            .unwrap_or(ANILIBERTY_API_BASE),
    ));
    let kodik = Arc::new(KodikClient::with_bases(
        Arc::clone(&net),
        config
            .kodik_search_base
            .as_deref()
            .unwrap_or(KODIK_SEARCH_BASE),
        config
            .kodik_player_base
            .as_deref()
            .unwrap_or(KODIK_PLAYER_BASE),
    ));
    let images = Arc::new(ImagePipeline::new(Arc::clone(blobs), Arc::clone(&net)));

    Ok(Arc::new(NetClients {
        anilist,
        shikimori,
        dataset,
        aniliberty,
        kodik,
        images,
        net,
    }))
}

fn proxy_from_stored(stored: &StoredProxyConfig) -> ProxySettings {
    let mode = match stored.mode {
        StoredProxyMode::None => ProxyMode::None,
        StoredProxyMode::System => ProxyMode::System,
        StoredProxyMode::Http if !stored.url.is_empty() => {
            ProxyMode::Http(stored.url.as_str().into())
        }
        StoredProxyMode::Socks5 if !stored.url.is_empty() => {
            ProxyMode::Socks5(stored.url.as_str().into())
        }
        _ => ProxyMode::None,
    };
    ProxySettings {
        mode,
        username: stored.username.as_ref().map(|u| u.as_str().into()),
        password: stored.password.as_ref().map(|p| p.as_str().into()),
    }
}

fn proxy_to_stored(proxy: &ProxySettings) -> StoredProxyConfig {
    let (mode, url) = match &proxy.mode {
        ProxyMode::None => (StoredProxyMode::None, SmolStr::default()),
        ProxyMode::System => (StoredProxyMode::System, SmolStr::default()),
        ProxyMode::Http(u) => (StoredProxyMode::Http, SmolStr::from(u.as_ref())),
        ProxyMode::Socks5(u) => (StoredProxyMode::Socks5, SmolStr::from(u.as_ref())),
    };
    StoredProxyConfig {
        mode,
        url,
        username: proxy.username.as_deref().map(SmolStr::from),
        password: proxy.password.as_deref().map(SmolStr::from),
    }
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
        let stored_proxy = db.get_proxy_config()?;
        let effective_proxy = if matches!(config.proxy.mode, ProxyMode::None) {
            proxy_from_stored(&stored_proxy)
        } else {
            config.proxy.clone()
        };
        let shiki_mirror = db.get_shiki_mirror()?;

        let budget_bytes = u64::from(settings.cover_cache_budget_mib.max(16)) * 1024 * 1024;
        let blobs = Arc::new(BlobStore::new(
            &config.blob_dir,
            budget_bytes.max(DEFAULT_BLOB_BUDGET_BYTES.min(budget_bytes)),
            Arc::clone(&db),
        )?);

        let clients = build_net_clients(
            &settings,
            effective_proxy,
            shiki_mirror.as_deref(),
            &blobs,
            config,
        )?;
        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);

        Ok(Self {
            db,
            blobs,
            clients: RwLock::new(clients),
            events_tx,
            blob_dir: config.blob_dir.clone(),
            anilist_endpoint: config.anilist_endpoint.clone(),
            shikimori_base: config.shikimori_base.clone(),
            aniliberty_base: config.aniliberty_base.clone(),
            kodik_search_base: config.kodik_search_base.clone(),
            kodik_player_base: config.kodik_player_base.clone(),
            https_only: config.https_only,
            home_ttl_secs: config.home_ttl_secs,
            detail_ttl_secs: config.detail_ttl_secs,
            anilist_blocked_until_ms: AtomicU64::new(0),
            search_cancel: Mutex::new(None),
            video_sources: Mutex::new(HashMap::new()),
            video_sources_flight: Singleflight::new(),
            resolved_streams: Mutex::new(HashMap::new()),
            speculative_sem: Arc::new(Semaphore::new(1)),
            hover_cancel: Mutex::new(None),
            idle_cancel: Mutex::new(None),
        })
    }

    #[inline]
    fn clients(&self) -> Arc<NetClients> {
        Arc::clone(&self.clients.read())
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
    pub fn images(&self) -> Arc<ImagePipeline> {
        Arc::clone(&self.clients().images)
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.events_tx.subscribe()
    }

    fn effective_catalog_source(&self) -> (CatalogSource, bool) {
        let configured = self
            .db
            .get_app_settings()
            .map(|s| s.catalog_source)
            .unwrap_or_default();
        let blocked_until = self.anilist_blocked_until_ms.load(Ordering::Relaxed);
        let blocked = now_unix_ms() < blocked_until;
        let active = match configured {
            CatalogSource::AniList => CatalogSource::AniList,
            CatalogSource::Shikimori => CatalogSource::Shikimori,
            CatalogSource::Auto => {
                if blocked {
                    CatalogSource::Shikimori
                } else {
                    CatalogSource::AniList
                }
            }
        };
        (active, blocked)
    }

    fn trip_anilist_breaker(&self) {
        let until = now_unix_ms().saturating_add(ANILIST_CIRCUIT_COOLDOWN_MS);
        self.anilist_blocked_until_ms.store(until, Ordering::Relaxed);
        self.emit(CoreEvent::NetHealthChanged(self.net_health()));
    }

    #[must_use]
    pub fn net_health(&self) -> NetHealth {
        let mut h = self.clients().anilist.health();
        let (active_source, blocked) = self.effective_catalog_source();
        h.anilist_blocked = blocked;
        h.active_source = active_source;
        h
    }

    fn emit(&self, event: CoreEvent) {
        let _ = self.events_tx.send(event);
    }

    fn cancel_idle_prefetch(&self) {
        if let Some(tok) = self.idle_cancel.lock().take() {
            tok.cancel();
        }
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
            CoreCommand::UpdateProxy(proxy) => {
                self.update_proxy(*proxy)?;
            }
            CoreCommand::TestProxy => {
                self.test_proxy().await;
            }
            CoreCommand::ResetAniListCircuitBreaker => {
                self.reset_anilist_circuit_breaker();
            }
            CoreCommand::LoadWatchHistory => {
                self.load_watch_history().await?;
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
            CoreCommand::PrefetchStream {
                media_id,
                source,
                translation_id,
                episode,
                quality,
            } => {
                let _ = self
                    .resolve_stream_inner(
                        media_id,
                        source,
                        &translation_id,
                        episode,
                        quality,
                        false,
                        &CancellationToken::new(),
                    )
                    .await;
            }
            CoreCommand::PrefetchMedia(target) => {
                self.prefetch_media(*target).await;
            }
            CoreCommand::IdlePrefetch(targets) => {
                self.idle_prefetch(&targets).await;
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
        let clients = self.0.clients();
        let (season, year) = current_season_and_year();
        let cancel = CancellationToken::new();
        let configured = self
            .0
            .db
            .get_app_settings()
            .map(|s| s.catalog_source)
            .unwrap_or_default();
        let (active_source, _) = self.0.effective_catalog_source();

        let mut shelves = match active_source {
            CatalogSource::Shikimori => {
                let s = clients.shikimori.fetch_home_shelves(20, &cancel).await?;
                self.remember_shiki_mirror(&clients.shikimori);
                s.into_vec()
            }
            CatalogSource::AniList | CatalogSource::Auto => {
                match clients
                    .anilist
                    .fetch_home_shelves(season, year, 20, &cancel)
                    .await
                {
                    Ok(s) => s.into_vec(),
                    Err(err) if configured == CatalogSource::Auto && err.is_blocking_or_transport() => {
                        tracing::warn!(%err, "AniList home failed, tripping circuit breaker to Shikimori");
                        self.0.trip_anilist_breaker();
                        let s = clients.shikimori.fetch_home_shelves(20, &cancel).await?;
                        self.remember_shiki_mirror(&clients.shikimori);
                        s.into_vec()
                    }
                    Err(err) => return Err(CoreError::Net(err)),
                }
            }
        };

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
        self.0.cancel_idle_prefetch();
        let cancel = CancellationToken::new();
        {
            let mut guard = self.0.search_cancel.lock();
            if let Some(prev) = guard.replace(cancel.clone()) {
                prev.cancel();
            }
        }

        let clients = self.0.clients();
        let configured = self
            .0
            .db
            .get_app_settings()
            .map(|s| s.catalog_source)
            .unwrap_or_default();
        let (active_source, _) = self.0.effective_catalog_source();

        let mut results = match active_source {
            CatalogSource::Shikimori => {
                let r = clients.shikimori.search(&filter, 24, &cancel).await?;
                self.remember_shiki_mirror(&clients.shikimori);
                r
            }
            CatalogSource::AniList | CatalogSource::Auto => {
                match clients.anilist.search(&filter, 24, &cancel).await {
                    Ok(r) => r,
                    Err(err) if configured == CatalogSource::Auto && err.is_blocking_or_transport() => {
                        tracing::warn!(%err, "AniList search failed, tripping circuit breaker to Shikimori");
                        self.0.trip_anilist_breaker();
                        let r = clients.shikimori.search(&filter, 24, &cancel).await?;
                        self.remember_shiki_mirror(&clients.shikimori);
                        r
                    }
                    Err(err) => return Err(CoreError::Net(err)),
                }
            }
        };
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
        self.0.cancel_idle_prefetch();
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

    async fn fetch_and_store_detail_inner(
        &self,
        id: MediaId,
        emit_events: bool,
        cancel: &CancellationToken,
    ) -> Result<MediaDetail, CoreError> {
        let clients = self.0.clients();
        let configured = self
            .0
            .db
            .get_app_settings()
            .map(|s| s.catalog_source)
            .unwrap_or_default();
        let (active_source, _) = self.0.effective_catalog_source();

        let mut detail = match active_source {
            CatalogSource::Shikimori => {
                let mal = self.0.db.lookup_mal_id(id)?.unwrap_or_else(|| MalId::new(id.as_nonzero()));
                let d = clients.shikimori.fetch_media_detail(mal, cancel).await?;
                self.remember_shiki_mirror(&clients.shikimori);
                d
            }
            CatalogSource::AniList | CatalogSource::Auto => {
                match clients.anilist.fetch_media_detail(id, cancel).await {
                    Ok(d) => d,
                    Err(err) if configured == CatalogSource::Auto && err.is_blocking_or_transport() => {
                        tracing::warn!(%err, "AniList detail failed, tripping circuit breaker to Shikimori");
                        self.0.trip_anilist_breaker();
                        let mal = self.0.db.lookup_mal_id(id)?.unwrap_or_else(|| MalId::new(id.as_nonzero()));
                        let d = clients.shikimori.fetch_media_detail(mal, cancel).await?;
                        self.remember_shiki_mirror(&clients.shikimori);
                        d
                    }
                    Err(err) => return Err(CoreError::Net(err)),
                }
            }
        };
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

        if emit_events {
            self.0
                .emit(CoreEvent::MediaLoaded(Box::new(detail.clone())));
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

        let clients = self.0.clients();
        let cancel = CancellationToken::new();
        let fetch_res = clients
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

    /// Loads available translations and episodes from Aniliberty and Kodik concurrently
    /// with TTL caching, singleflight deduplication, progressive emission, and empty-source filtering.
    pub async fn load_video_sources(
        &self,
        media_id: MediaId,
        mal_id: Option<MalId>,
        title: &str,
    ) -> Result<(), CoreError> {
        self.0.cancel_idle_prefetch();
        let cancel = CancellationToken::new();
        self.load_video_sources_inner(media_id, mal_id, title, true, &cancel)
            .await
    }

    async fn load_video_sources_inner(
        &self,
        media_id: MediaId,
        mal_id: Option<MalId>,
        title: &str,
        emit_events: bool,
        cancel: &CancellationToken,
    ) -> Result<(), CoreError> {
        let now_ms = now_unix_ms();
        let cached_state = {
            let cache = self.0.video_sources.lock();
            cache
                .get(&media_id)
                .filter(|s| now_ms.saturating_sub(s.fetched_at_ms) < VIDEO_SOURCES_TTL_MS)
                .cloned()
        };

        if let Some(state) = cached_state {
            if emit_events {
                let db = Arc::clone(&self.0.db);
                let positions =
                    tokio::task::spawn_blocking(move || db.list_watch_positions(media_id)).await??;
                let (translations, mut episodes) = build_sources_snapshot(&state, None);
                merge_watch_positions(&mut episodes, &positions);
                self.0.emit(CoreEvent::VideoSourcesLoaded {
                    media_id,
                    translations,
                    episodes: Box::new(episodes),
                });
            }
            return Ok(());
        }

        let db = Arc::clone(&self.0.db);
        let title_owned = title.to_owned();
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

        let flight_res = self
            .0
            .video_sources_flight
            .execute(media_id, async {
                let clients = self.0.clients();
                let search_title = ru_title.as_deref().unwrap_or(&title_owned);
                let alib_fut = clients.aniliberty.search_releases(search_title, cancel);
                let kodik_fut = clients
                    .kodik
                    .search_by_mal_or_title(resolved_mal, &title_owned, cancel);

                tokio::pin!(alib_fut);
                tokio::pin!(kodik_fut);

                let aniliberty: Option<AnilibertyRelease>;
                let kodik: Vec<KodikTranslationData>;
                let mut emitted_first = false;

                tokio::select! {
                    alib_res = &mut alib_fut => {
                        aniliberty = first_non_empty_aniliberty(alib_res);
                        if emit_events && aniliberty.is_some() {
                            let partial = VideoSourcesState {
                                aniliberty: aniliberty.clone(),
                                kodik: Vec::new(),
                                fetched_at_ms: now_unix_ms(),
                            };
                            let (translations, mut episodes) = build_sources_snapshot(&partial, None);
                            merge_watch_positions(&mut episodes, &positions);
                            self.0.emit(CoreEvent::VideoSourcesLoaded {
                                media_id,
                                translations,
                                episodes: Box::new(episodes),
                            });
                            emitted_first = true;
                        }
                        let kodik_res = kodik_fut.await;
                        kodik = filter_non_empty_kodik(kodik_res);
                    }
                    kodik_res = &mut kodik_fut => {
                        kodik = filter_non_empty_kodik(kodik_res);
                        if emit_events && !kodik.is_empty() {
                            let partial = VideoSourcesState {
                                aniliberty: None,
                                kodik: kodik.clone(),
                                fetched_at_ms: now_unix_ms(),
                            };
                            let (translations, mut episodes) = build_sources_snapshot(&partial, None);
                            merge_watch_positions(&mut episodes, &positions);
                            self.0.emit(CoreEvent::VideoSourcesLoaded {
                                media_id,
                                translations,
                                episodes: Box::new(episodes),
                            });
                            emitted_first = true;
                        }
                        let alib_res = alib_fut.await;
                        aniliberty = first_non_empty_aniliberty(alib_res);
                    }
                }

                let final_state = VideoSourcesState {
                    aniliberty,
                    kodik,
                    fetched_at_ms: now_unix_ms(),
                };
                {
                    let mut cache = self.0.video_sources.lock();
                    cache.insert(media_id, final_state.clone());
                }

                if emit_events && (!emitted_first || !final_state.kodik.is_empty() || final_state.aniliberty.is_some()) {
                    let (translations, mut episodes) = build_sources_snapshot(&final_state, None);
                    merge_watch_positions(&mut episodes, &positions);
                    self.0.emit(CoreEvent::VideoSourcesLoaded {
                        media_id,
                        translations,
                        episodes: Box::new(episodes),
                    });
                }

                Ok(())
            })
            .await;

        flight_res.map_err(CoreError::Net)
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
            build_sources_snapshot(state, Some((source, translation_id)))
        };

        let positions = self.0.db.list_watch_positions(media_id)?;
        merge_watch_positions(&mut episodes, &positions);

        self.0.emit(CoreEvent::VideoSourcesLoaded {
            media_id,
            translations,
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
        let cancel = CancellationToken::new();
        self.resolve_stream_inner(
            media_id,
            source,
            translation_id,
            episode,
            quality,
            true,
            &cancel,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_stream_inner(
        &self,
        media_id: MediaId,
        source: VideoSourceKind,
        translation_id: &str,
        episode: EpisodeNumber,
        quality: VideoQuality,
        emit_events: bool,
        cancel: &CancellationToken,
    ) -> Result<ResolvedStream, CoreError> {
        let cache_key: StreamCacheKey = (
            media_id,
            source,
            SmolStr::from(translation_id),
            episode,
            quality,
        );
        let now_ms = now_unix_ms();

        {
            let cache = self.0.resolved_streams.lock();
            if let Some((stream, fetched_at_ms)) = cache.get(&cache_key) {
                if now_ms.saturating_sub(*fetched_at_ms) < STREAM_TTL_MS {
                    let cached = stream.clone();
                    if emit_events {
                        self.0.emit(CoreEvent::StreamResolved {
                            media_id,
                            episode,
                            stream: Box::new(cached.clone()),
                        });
                    }
                    return Ok(cached);
                }
            }
        }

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
                        .and_then(|rel| {
                            resolve_aniliberty_stream(&rel.episodes, episode.get(), quality)
                        });
                    Lookup::Aniliberty(stream)
                }
                VideoSourceKind::Kodik => {
                    let link = state
                        .and_then(|s| {
                            s.kodik
                                .iter()
                                .find(|k| k.option.id.as_str() == translation_id)
                        })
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
                return Err(CoreError::Net(NetError::Decode(SmolStr::new_static(
                    "aniliberty stream not found for episode",
                ))));
            }
            Lookup::KodikUrl(Some(page_url)) => {
                let clients = self.0.clients();
                clients
                    .kodik
                    .resolve_stream(&page_url, quality, cancel)
                    .await?
            }
            Lookup::KodikUrl(None) => {
                return Err(CoreError::Net(NetError::Decode(SmolStr::new_static(
                    "kodik episode link not found",
                ))));
            }
        };

        {
            let mut cache = self.0.resolved_streams.lock();
            if cache.len() >= MAX_CACHED_STREAMS {
                if let Some(oldest_key) = cache
                    .iter()
                    .min_by_key(|(_, (_, ts))| *ts)
                    .map(|(k, _)| k.clone())
                {
                    cache.remove(&oldest_key);
                }
            }
            cache.insert(cache_key, (stream.clone(), now_unix_ms()));
        }

        if emit_events {
            self.0.emit(CoreEvent::StreamResolved {
                media_id,
                episode,
                stream: Box::new(stream.clone()),
            });
        }
        Ok(stream)
    }

    async fn prefetch_media(&self, target: PrefetchTarget) {
        let health = self.net_health();
        if !health.online || health.anilist_rate_limited {
            return;
        }

        self.0.cancel_idle_prefetch();
        let cancel = CancellationToken::new();
        {
            let mut guard = self.0.hover_cancel.lock();
            if let Some(prev) = guard.replace(cancel.clone()) {
                prev.cancel();
            }
        }

        let Ok(_permit) = tokio::select! (
            biased;
            () = cancel.cancelled() => return,
            p = self.0.speculative_sem.acquire() => p,
        ) else {
            return;
        };

        self.warm_target(&target, &cancel).await;
    }

    async fn idle_prefetch(&self, targets: &[PrefetchTarget]) {
        let health = self.net_health();
        if !health.online || health.anilist_rate_limited || targets.is_empty() {
            return;
        }

        let cancel = CancellationToken::new();
        {
            let mut guard = self.0.idle_cancel.lock();
            if let Some(prev) = guard.replace(cancel.clone()) {
                prev.cancel();
            }
        }

        let Ok(_permit) = tokio::select! (
            biased;
            () = cancel.cancelled() => return,
            p = self.0.speculative_sem.acquire() => p,
        ) else {
            return;
        };

        for target in targets.iter().take(3) {
            if cancel.is_cancelled() {
                break;
            }
            self.warm_target(target, &cancel).await;
        }
    }

    async fn warm_target(&self, target: &PrefetchTarget, cancel: &CancellationToken) {
        if cancel.is_cancelled() {
            return;
        }

        let db = Arc::clone(&self.0.db);
        let id = target.media_id;
        let has_detail = tokio::task::spawn_blocking(move || db.get_media_detail(id))
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
            .is_some();

        if !has_detail && !cancel.is_cancelled() {
            let _ = self.fetch_and_store_detail_inner(id, false, cancel).await;
        }

        if !cancel.is_cancelled() {
            let _ = self
                .load_video_sources_inner(id, target.mal_id, &target.title, false, cancel)
                .await;
        }

        if let Some(ref cover_url) = target.cover_url {
            if !cancel.is_cancelled() {
                let images = self.0.images();
                let _ = images
                    .request_image(
                        id,
                        ImageVariant::Cover,
                        cover_url,
                        LoadPriority::Background,
                        cancel,
                    )
                    .await;
            }
        }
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

        let clients = self.0.clients();
        let now_sec = i64::try_from(now_ms / 1000).unwrap_or(0);
        let week_sec = 7 * 24 * 3600;
        let cancel = CancellationToken::new();
        let configured = self
            .0
            .db
            .get_app_settings()
            .map(|s| s.catalog_source)
            .unwrap_or_default();
        let (active_source, _) = self.0.effective_catalog_source();

        let mut entries = match active_source {
            CatalogSource::Shikimori => {
                let e = clients.shikimori.fetch_airing_schedule(&cancel).await?;
                self.remember_shiki_mirror(&clients.shikimori);
                e
            }
            CatalogSource::AniList | CatalogSource::Auto => {
                match clients
                    .anilist
                    .fetch_airing_schedule(now_sec, now_sec + week_sec, 1, 50, &cancel)
                    .await
                {
                    Ok(e) => e,
                    Err(err) if configured == CatalogSource::Auto && err.is_blocking_or_transport() => {
                        tracing::warn!(%err, "AniList airing failed, tripping circuit breaker to Shikimori");
                        self.0.trip_anilist_breaker();
                        let e = clients.shikimori.fetch_airing_schedule(&cancel).await?;
                        self.remember_shiki_mirror(&clients.shikimori);
                        e
                    }
                    Err(err) => return Err(CoreError::Net(err)),
                }
            }
        };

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
            .images()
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
            .images()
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
        self.0.emit(CoreEvent::NetHealthChanged(self.net_health()));
        Ok(())
    }

    /// Persists proxy settings, hot-reloads all network clients without restart,
    /// and resets the AniList circuit breaker.
    pub fn update_proxy(&self, proxy: ProxySettings) -> Result<(), CoreError> {
        let now_ms = now_unix_ms();
        let stored = proxy_to_stored(&proxy);
        self.0.db.set_proxy_config(&stored, now_ms)?;

        let settings = self.0.db.get_app_settings()?;
        let shiki_mirror = self.0.db.get_shiki_mirror()?;
        let temp_cfg = CoreConfig {
            db_path: None,
            blob_dir: self.0.blob_dir.clone(),
            anilist_endpoint: self.0.anilist_endpoint.clone(),
            shikimori_base: self.0.shikimori_base.clone(),
            aniliberty_base: self.0.aniliberty_base.clone(),
            kodik_search_base: self.0.kodik_search_base.clone(),
            kodik_player_base: self.0.kodik_player_base.clone(),
            proxy: proxy.clone(),
            home_ttl_secs: self.0.home_ttl_secs,
            detail_ttl_secs: self.0.detail_ttl_secs,
            https_only: self.0.https_only,
        };
        let new_clients = build_net_clients(
            &settings,
            proxy,
            shiki_mirror.as_deref(),
            &self.0.blobs,
            &temp_cfg,
        )?;
        *self.0.clients.write() = new_clients;
        self.0.anilist_blocked_until_ms.store(0, Ordering::Relaxed);
        self.0.emit(CoreEvent::NetHealthChanged(self.net_health()));
        Ok(())
    }

    pub fn get_proxy_config(&self) -> Result<StoredProxyConfig, CoreError> {
        Ok(self.0.db.get_proxy_config()?)
    }

    pub fn reset_anilist_circuit_breaker(&self) {
        self.0.anilist_blocked_until_ms.store(0, Ordering::Relaxed);
        self.0.emit(CoreEvent::NetHealthChanged(self.net_health()));
    }

    pub async fn test_proxy(&self) {
        let clients = self.0.clients();
        let cancel = CancellationToken::new();
        let anilist_url = self
            .0
            .anilist_endpoint
            .as_deref()
            .unwrap_or(ANILIST_GRAPHQL_ENDPOINT);
        let shiki_url = format!("https://{}/api/animes/1", clients.shikimori.active_mirror());
        let alib_url = format!(
            "{}/anime/releases/latest?limit=1",
            self.0
                .aniliberty_base
                .as_deref()
                .unwrap_or(ANILIBERTY_API_BASE)
        );
        let kodik_url = self
            .0
            .kodik_search_base
            .as_deref()
            .unwrap_or(KODIK_SEARCH_BASE);

        let (p_ani, p_shiki, p_alib, p_kodik) = tokio::join!(
            probe_url(&clients.net, "AniList", anilist_url, &cancel),
            probe_url(&clients.net, "Shikimori", &shiki_url, &cancel),
            probe_url(&clients.net, "AniLiberty", &alib_url, &cancel),
            probe_url(&clients.net, "Kodik", kodik_url, &cancel),
        );

        let mut probes = SmallVec::new();
        probes.push(p_ani);
        probes.push(p_shiki);
        probes.push(p_alib);
        probes.push(p_kodik);
        self.0
            .emit(CoreEvent::ProxyDiagnostics(Box::new(ProxyDiagnostics {
                probes,
            })));
    }

    pub async fn load_watch_history(&self) -> Result<(), CoreError> {
        let db = Arc::clone(&self.0.db);
        let history =
            tokio::task::spawn_blocking(move || db.list_recent_watch_history(50)).await??;
        self.0
            .emit(CoreEvent::WatchHistoryLoaded(history.into_boxed_slice()));
        Ok(())
    }

    fn remember_shiki_mirror(&self, shiki: &ShikimoriClient) {
        let mirror = shiki.active_mirror();
        let _ = self.0.db.set_shiki_mirror(Some(mirror), now_unix_ms());
    }

    #[must_use]
    pub fn net_health(&self) -> NetHealth {
        self.0.net_health()
    }
}

fn first_non_empty_aniliberty(
    res: Result<Vec<AnilibertyRelease>, NetError>,
) -> Option<AnilibertyRelease> {
    res.ok()?
        .into_iter()
        .find(|rel| !rel.episodes.is_empty())
}

fn filter_non_empty_kodik(
    res: Result<Vec<KodikTranslationData>, NetError>,
) -> Vec<KodikTranslationData> {
    res.unwrap_or_default()
        .into_iter()
        .filter(|k| !k.episodes.is_empty() && k.option.episodes_count > 0)
        .collect()
}

fn build_sources_snapshot(
    state: &VideoSourcesState,
    selected: Option<(VideoSourceKind, &str)>,
) -> (Box<[TranslationOption]>, EpisodeTable) {
    let mut translations = Vec::new();
    let mut active_episodes = EpisodeTable::new();

    if let Some(ref rel) = state.aniliberty {
        if !rel.episodes.is_empty() {
            translations.push(rel.to_translation_option());
            let is_selected = selected.is_some_and(|(src, id)| {
                src == VideoSourceKind::Aniliberty && id == ANILIBERTY_TRANSLATION_ID
            });
            if is_selected || (selected.is_none() && active_episodes.is_empty()) {
                active_episodes = rel.episodes.clone();
            }
        }
    }

    for k in &state.kodik {
        if k.episodes.is_empty() || k.option.episodes_count == 0 {
            continue;
        }
        translations.push(k.option.clone());
        let is_selected = selected
            .is_some_and(|(src, id)| src == VideoSourceKind::Kodik && k.option.id.as_str() == id);
        if is_selected || (selected.is_none() && active_episodes.is_empty()) {
            active_episodes = k.episodes.clone();
        }
    }

    (translations.into_boxed_slice(), active_episodes)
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
            title: SmolStr::new_static("Frieren"),
            thumb_url: Some(SafeImageUrl::try_from("https://s4.anilist.co/thumb.jpg").unwrap()),
            cover_url: None,
            genres: Arc::from([SmolStr::new_static("Fantasy")]),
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
            title: SmolStr::new_static("Trending Now"),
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

    async fn spawn_http_json_mock(body: &'static str, hits: Arc<AtomicUsize>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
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
    async fn empty_video_sources_are_filtered_and_cache_hits_on_repeat() {
        let dir = tempdir().unwrap();
        let alib_hits = Arc::new(AtomicUsize::new(0));
        let kodik_hits = Arc::new(AtomicUsize::new(0));

        // Aniliberty returns empty episodes; Kodik returns 1 empty + 1 non-empty translation.
        let alib_body = r#"[{"id":1,"alias":"empty","name":{"main":"Empty"},"episodes":[]}]"#;
        let kodik_body = r#"{"results":[
            {"translation":{"id":10,"title":"EmptyDub"},"episodes_count":0,"seasons":{}},
            {"translation":{"id":20,"title":"AniDUB"},"episodes_count":1,"seasons":{"1":{"episodes":{"1":"https://kodik.info/s/1"}}}}
        ]}"#;

        let alib_base = spawn_http_json_mock(alib_body, Arc::clone(&alib_hits)).await;
        let kodik_base = spawn_http_json_mock(kodik_body, Arc::clone(&kodik_hits)).await;

        let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
        cfg.aniliberty_base = Some(alib_base.into_boxed_str());
        cfg.kodik_search_base = Some(kodik_base.into_boxed_str());
        cfg.https_only = false;
        let handle = CoreHandle::new(&cfg).unwrap();

        let id = MediaId::try_from(154587u32).unwrap();
        let mut rx = handle.subscribe();
        handle.load_video_sources(id, None, "Frieren").await.unwrap();

        let mut last_translations = None;
        while let Some(ev) = recv_event_timeout(&mut rx, Duration::from_millis(100)).await {
            if let CoreEvent::VideoSourcesLoaded { translations, .. } = ev {
                last_translations = Some(translations);
            }
        }
        let translations = last_translations.expect("expected VideoSourcesLoaded");
        assert_eq!(translations.len(), 1);
        assert_eq!(translations[0].id, "20");
        assert_eq!(translations[0].title, "AniDUB");
        assert_eq!(alib_hits.load(Ordering::SeqCst), 1);
        assert_eq!(kodik_hits.load(Ordering::SeqCst), 1);

        // Repeat call must serve from TTL cache without hitting HTTP servers again.
        handle.load_video_sources(id, None, "Frieren").await.unwrap();
        assert_eq!(alib_hits.load(Ordering::SeqCst), 1);
        assert_eq!(kodik_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn prefetch_stream_warms_cache_silently_for_resolve_stream() {
        let dir = tempdir().unwrap();
        let alib_hits = Arc::new(AtomicUsize::new(0));
        let alib_body = r#"[{"id":1,"alias":"frieren","name":{"main":"Frieren"},"episodes":[{"ordinal":1,"name":"Ep 1","duration":1440,"hls_720":"https://cache.libria.fun/1/720.m3u8"}]}]"#;
        let kodik_body = r#"{"results":[]}"#;

        let alib_base = spawn_http_json_mock(alib_body, Arc::clone(&alib_hits)).await;
        let kodik_base = spawn_http_json_mock(kodik_body, Arc::new(AtomicUsize::new(0))).await;

        let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
        cfg.aniliberty_base = Some(alib_base.into_boxed_str());
        cfg.kodik_search_base = Some(kodik_base.into_boxed_str());
        cfg.https_only = false;
        let handle = CoreHandle::new(&cfg).unwrap();

        let id = MediaId::try_from(154587u32).unwrap();
        let ep1 = EpisodeNumber::try_from(1u16).unwrap();
        handle.load_video_sources(id, None, "Frieren").await.unwrap();

        let mut rx = handle.subscribe();
        // Drain VideoSourcesLoaded
        while recv_event_timeout(&mut rx, Duration::from_millis(50))
            .await
            .is_some()
        {}

        // PrefetchStream must NOT emit StreamResolved.
        handle
            .execute(CoreCommand::PrefetchStream {
                media_id: id,
                source: VideoSourceKind::Aniliberty,
                translation_id: SmolStr::new_static(ANILIBERTY_TRANSLATION_ID),
                episode: ep1,
                quality: VideoQuality::Q720,
            })
            .await
            .unwrap();
        assert!(recv_event_timeout(&mut rx, Duration::from_millis(50))
            .await
            .is_none());

        // Subsequent resolve_stream hits cache and emits StreamResolved.
        let stream = handle
            .resolve_stream(
                id,
                VideoSourceKind::Aniliberty,
                ANILIBERTY_TRANSLATION_ID,
                ep1,
                VideoQuality::Q720,
            )
            .await
            .unwrap();
        assert_eq!(stream.url.as_str(), "https://cache.libria.fun/1/720.m3u8");
        assert!(matches!(
            recv_event_timeout(&mut rx, Duration::from_millis(50)).await,
            Some(CoreEvent::StreamResolved { .. })
        ));
    }

    #[tokio::test]
    async fn prefetch_media_warms_silently_and_cancels_idle_prefetch() {
        let dir = tempdir().unwrap();
        let detail_body = r#"{"data":{"Media":{"id":154587,"idMal":52991,"title":{"romaji":"Sousou no Frieren","english":"Frieren","native":null},"coverImage":{"medium":"https://s4.anilist.co/s.jpg","large":null,"extraLarge":null},"genres":["Fantasy"],"episodes":28,"seasonYear":2023,"averageScore":91,"format":"TV","bannerImage":null,"description":"Desc","studios":{"nodes":[{"name":"Madhouse"}]},"tags":[],"duration":24,"season":"FALL","isAdult":false}}}"#;
        let anilist_hits = Arc::new(AtomicUsize::new(0));
        let anilist_url = spawn_http_json_mock(detail_body, Arc::clone(&anilist_hits)).await;
        let alib_base = spawn_http_json_mock(r#"[]"#, Arc::new(AtomicUsize::new(0))).await;
        let kodik_base =
            spawn_http_json_mock(r#"{"results":[]}"#, Arc::new(AtomicUsize::new(0))).await;

        let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
        cfg.anilist_endpoint = Some(anilist_url.into_boxed_str());
        cfg.aniliberty_base = Some(alib_base.into_boxed_str());
        cfg.kodik_search_base = Some(kodik_base.into_boxed_str());
        cfg.https_only = false;
        let handle = CoreHandle::new(&cfg).unwrap();

        let id = MediaId::try_from(154587u32).unwrap();
        let mut rx = handle.subscribe();

        // Start IdlePrefetch, then immediately trigger PrefetchMedia which cancels idle_cancel.
        let idle_target = PrefetchTarget {
            media_id: MediaId::try_from(999u32).unwrap(),
            mal_id: None,
            title: SmolStr::new_static("Other"),
            cover_url: None,
        };
        handle.dispatch(CoreCommand::IdlePrefetch(Box::new([idle_target])));
        handle
            .execute(CoreCommand::PrefetchMedia(Box::new(PrefetchTarget {
                media_id: id,
                mal_id: None,
                title: SmolStr::new_static("Frieren"),
                cover_url: None,
            })))
            .await
            .unwrap();

        // Detail must be warmed in SQLite, and NO MediaLoaded / VideoSourcesLoaded events emitted.
        assert!(handle.inner().db().get_media_detail(id).unwrap().is_some());
        assert!(recv_event_timeout(&mut rx, Duration::from_millis(50))
            .await
            .is_none());
    }

    #[tokio::test]
    async fn anilist_circuit_breaker_fails_over_to_shikimori() {
        let dir = tempdir().unwrap();
        let shiki_hits = Arc::new(AtomicUsize::new(0));
        let shiki_body = r#"[{"id":52991,"name":"Sousou no Frieren","russian":"Фрирен","image":{"preview":"/system/animes/preview/52991.jpg"},"kind":"tv","score":"9.3","episodes":28,"aired_on":"2023-09-29"}]"#;
        let shiki_base = spawn_http_json_mock(shiki_body, Arc::clone(&shiki_hits)).await;

        // Bind and immediately drop a listener to get a guaranteed refused port for AniList.
        let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = closed_listener.local_addr().unwrap();
        drop(closed_listener);

        let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
        cfg.anilist_endpoint = Some(format!("http://{dead_addr}/graphql").into_boxed_str());
        cfg.shikimori_base = Some(shiki_base.into_boxed_str());
        cfg.https_only = false;
        let handle = CoreHandle::new(&cfg).unwrap();

        let snap = handle.load_home(true).await.unwrap();
        assert_eq!(snap.shelves.len(), 3);
        assert_eq!(snap.shelves[0].title, "Сейчас выходит");
        assert_eq!(
            snap.shelves[0].cards.get(0).unwrap().russian_title,
            Some("Фрирен")
        );
        assert_eq!(shiki_hits.load(Ordering::SeqCst), 3);

        let health = handle.net_health();
        assert!(health.anilist_blocked);
        assert_eq!(health.active_source, CatalogSource::Shikimori);
    }

    #[tokio::test]
    async fn update_proxy_persists_hot_reloads_and_resets_breaker() {
        let dir = tempdir().unwrap();
        let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();

        handle.0.trip_anilist_breaker();
        assert!(handle.net_health().anilist_blocked);

        handle
            .update_proxy(ProxySettings::socks5("socks5h://127.0.0.1:1080"))
            .unwrap();

        let stored = handle.get_proxy_config().unwrap();
        assert_eq!(stored.mode, StoredProxyMode::Socks5);
        assert_eq!(stored.url, "socks5h://127.0.0.1:1080");
        assert!(!handle.net_health().anilist_blocked);
        assert_eq!(handle.net_health().active_source, CatalogSource::AniList);
    }
}
