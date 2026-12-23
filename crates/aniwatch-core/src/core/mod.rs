use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use aniwatch_net::{
    AniListClient, AniSkipClient, AnilibertyClient, AnilibertyRelease, AnimeThemesClient,
    DatasetClient, HlsProxy, HlsProxySession, JikanClient, KodikClient, KodikTranslationData,
    NetClient, NetConfig, OAuthClient, ProxyMode, ProxySettings, ShikimoriClient, Singleflight,
    ANILIBERTY_API_BASE, ANILIST_GRAPHQL_ENDPOINT, ANILIST_OAUTH_BASE,
    ANIMETHEMES_GRAPHQL_ENDPOINT, ANISKIP_API_BASE, KODIK_PLAYER_BASE, KODIK_SEARCH_BASE,
    SHIKIMORI_OAUTH_BASE,
};
use aniwatch_store::{BlobStore, SqliteStore, StoredProxyConfig, StoredProxyMode};
pub(crate) use aniwatch_types::now_unix_ms;
use aniwatch_types::soa::AiringTable;
use aniwatch_types::video::{ResolvedStream, VideoQuality, VideoSourceKind};
use aniwatch_types::{
    AnimeThemesList, AppSettings, CatalogSource, EpisodeNumber, MediaDetail, MediaId, MediaSeason,
    NetHealth, UiCommand,
};
use parking_lot::{Mutex, RwLock};
use smol_str::SmolStr;
use tokio::sync::{broadcast, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::{CoreCommand, CoreEvent};
use crate::images::ImagePipeline;

mod auth;
mod catalog;
mod collection;
mod comments;
mod downloads;
mod prefetch;
mod settings;
mod video;
mod watch_party;
mod wifi_sync;
use watch_party::WatchPartyRuntime;
use wifi_sync::WifiSyncRuntime;

#[doc(hidden)]
pub use video::merge_watch_positions;
pub use video::{resolve_continue_episode, ContinueEpisodeTarget};

#[cfg(test)]
mod tests;

pub(super) const HOME_SWR_KEY: &str = "anilist:home:shelves:v3";
pub(super) const HOME_SWR_KEY_UNCENSORED: &str = "anilist:home:shelves:v3:uncensored";
pub(super) const SHIKI_HOME_SWR_KEY: &str = "shikimori:home:shelves:v3";
pub(super) const SHIKI_HOME_SWR_KEY_UNCENSORED: &str = "shikimori:home:shelves:v3:uncensored";

pub(super) const fn home_swr_key(source: CatalogSource, censored: bool) -> &'static str {
    match (source, censored) {
        (CatalogSource::Shikimori, true) => SHIKI_HOME_SWR_KEY,
        (CatalogSource::Shikimori, false) => SHIKI_HOME_SWR_KEY_UNCENSORED,
        (CatalogSource::Auto | CatalogSource::AniList, true) => HOME_SWR_KEY,
        (CatalogSource::Auto | CatalogSource::AniList, false) => HOME_SWR_KEY_UNCENSORED,
    }
}

pub(super) const fn airing_swr_key(source: CatalogSource, censored: bool) -> &'static str {
    match (source, censored) {
        (CatalogSource::Shikimori, true) => "shikimori:airing:v2",
        (CatalogSource::Shikimori, false) => "shikimori:airing:v2:uncensored",
        (CatalogSource::Auto | CatalogSource::AniList, true) => "anilist:airing:v2",
        (CatalogSource::Auto | CatalogSource::AniList, false) => "anilist:airing:v2:uncensored",
    }
}
const DEFAULT_HOME_TTL_SECS: u64 = 900;
const DEFAULT_DETAIL_TTL_SECS: u64 = 3600;
const DEFAULT_AIRING_TTL_SECS: u64 = 600;
const DATASET_SYNC_INTERVAL_MS: u64 = 6 * 3600 * 1000;
const VIDEO_SOURCES_TTL_MS: u64 = 10 * 60 * 1000;
const STREAM_TTL_MS: u64 = 5 * 60 * 1000;
const ANILIST_CIRCUIT_COOLDOWN_MS: u64 = 5 * 60 * 1000;
const MAX_CACHED_STREAMS: usize = 128;
const EVENT_CHANNEL_CAPACITY: usize = 256;

pub(super) type StreamCacheKey = (
    MediaId,
    VideoSourceKind,
    SmolStr,
    EpisodeNumber,
    VideoQuality,
);

#[derive(Clone, Default)]
pub(super) struct VideoSourcesState {
    pub(super) aniliberty: Option<AnilibertyRelease>,
    pub(super) kodik: Vec<KodikTranslationData>,
    pub(super) fetched_at_ms: u64,
    pub(super) complete: bool,
}

pub(super) struct StandbyHlsEntry {
    pub(super) url: Box<str>,
    pub(super) referer: Option<Box<str>>,
    pub(super) resume_sec: u32,
    pub(super) created_at_ms: u64,
    pub(super) session: HlsProxySession,
}

/// Configuration for initializing [`AppCore`] / [`CoreHandle`].
#[derive(Debug, Clone)]
pub struct CoreConfig {
    /// Path to SQLite database file, or `None` for in-memory SQLite (useful in tests).
    pub db_path: Option<PathBuf>,
    /// Directory for the disk image [`BlobStore`].
    pub blob_dir: PathBuf,
    /// Directory for downloaded offline episodes.
    pub downloads_dir: PathBuf,
    /// Optional override for the AniList GraphQL endpoint (defaults to `ANILIST_GRAPHQL_ENDPOINT`).
    pub anilist_endpoint: Option<Box<str>>,
    pub anilist_oauth_base: Option<Box<str>>,
    pub shikimori_base: Option<Box<str>>,
    pub shikimori_oauth_base: Option<Box<str>>,
    pub aniliberty_base: Option<Box<str>>,
    pub kodik_search_base: Option<Box<str>>,
    pub kodik_player_base: Option<Box<str>>,
    pub animethemes_endpoint: Option<Box<str>>,
    pub aniskip_base: Option<Box<str>>,
    pub proxy: ProxySettings,
    pub home_ttl_secs: u64,
    pub detail_ttl_secs: u64,
    pub https_only: bool,
}

impl CoreConfig {
    #[must_use]
    pub fn new(db_path: PathBuf, blob_dir: PathBuf) -> Self {
        let downloads_dir = db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("downloads");
        Self {
            db_path: Some(db_path),
            blob_dir,
            downloads_dir,
            anilist_endpoint: None,
            anilist_oauth_base: None,
            shikimori_base: None,
            shikimori_oauth_base: None,
            aniliberty_base: None,
            kodik_search_base: None,
            kodik_player_base: None,
            animethemes_endpoint: None,
            aniskip_base: None,
            proxy: ProxySettings::default(),
            home_ttl_secs: DEFAULT_HOME_TTL_SECS,
            detail_ttl_secs: DEFAULT_DETAIL_TTL_SECS,
            https_only: true,
        }
    }

    #[must_use]
    pub fn in_memory(blob_dir: PathBuf) -> Self {
        let downloads_dir = blob_dir.join("downloads");
        Self {
            db_path: None,
            blob_dir,
            downloads_dir,
            anilist_endpoint: None,
            anilist_oauth_base: None,
            shikimori_base: None,
            shikimori_oauth_base: None,
            aniliberty_base: None,
            kodik_search_base: None,
            kodik_player_base: None,
            animethemes_endpoint: None,
            aniskip_base: None,
            proxy: ProxySettings::default(),
            home_ttl_secs: DEFAULT_HOME_TTL_SECS,
            detail_ttl_secs: DEFAULT_DETAIL_TTL_SECS,
            https_only: true,
        }
    }
}

pub(super) struct NetClients {
    pub(super) anilist: Arc<AniListClient>,
    pub(super) shikimori: Arc<ShikimoriClient>,
    pub(super) dataset: Arc<DatasetClient>,
    pub(super) aniliberty: Arc<AnilibertyClient>,
    pub(super) kodik: Arc<KodikClient>,
    pub(super) animethemes: Arc<AnimeThemesClient>,
    pub(super) aniskip: Arc<AniSkipClient>,
    pub(super) jikan: Arc<JikanClient>,
    pub(super) oauth: Arc<OAuthClient>,
    pub(super) images: Arc<ImagePipeline>,
    pub(super) net: Arc<NetClient>,
    pub(super) preconnected: AtomicBool,
}

/// Core application engine owning local storage, HTTP/2 networking, SWR cache, and image pipeline.
pub struct AppCore {
    pub(super) db: Arc<SqliteStore>,
    pub(super) blobs: Arc<BlobStore>,
    pub(super) settings: RwLock<AppSettings>,
    pub(super) clients: RwLock<Arc<NetClients>>,
    pub(super) events_tx: broadcast::Sender<CoreEvent>,
    pub(super) blob_dir: PathBuf,
    pub(super) downloads_dir: PathBuf,
    pub(super) anilist_endpoint: Option<Box<str>>,
    pub(super) anilist_oauth_base: Option<Box<str>>,
    pub(super) shikimori_base: Option<Box<str>>,
    pub(super) shikimori_oauth_base: Option<Box<str>>,
    pub(super) aniliberty_base: Option<Box<str>>,
    pub(super) kodik_search_base: Option<Box<str>>,
    pub(super) kodik_player_base: Option<Box<str>>,
    pub(super) animethemes_endpoint: Option<Box<str>>,
    pub(super) aniskip_base: Option<Box<str>>,
    pub(super) https_only: bool,
    pub(super) home_ttl_secs: u64,
    pub(super) detail_ttl_secs: u64,
    pub(super) anilist_blocked_until_ms: AtomicU64,
    pub(super) search_cancel: Mutex<Option<CancellationToken>>,
    pub(super) detail_flight: Singleflight<MediaId, MediaDetail>,
    pub(super) shiki_enrich_flight: Singleflight<MediaId, ()>,
    pub(super) themes_flight: Singleflight<MediaId, AnimeThemesList>,
    pub(super) recommendations_flight: Singleflight<SmolStr, aniwatch_types::soa::MediaCardTable>,
    pub(super) airing_flight: Singleflight<(CatalogSource, bool), AiringTable>,
    pub(super) video_sources: Mutex<HashMap<MediaId, Arc<VideoSourcesState>>>,
    pub(super) video_sources_flight: Singleflight<MediaId, Arc<VideoSourcesState>>,
    pub(super) video_sources_progress: tokio::sync::Notify,
    pub(super) resolved_streams: Mutex<HashMap<StreamCacheKey, (ResolvedStream, u64)>>,
    pub(super) hls_proxy: Mutex<Option<Arc<HlsProxy>>>,
    pub(super) standby_hls: Mutex<Vec<StandbyHlsEntry>>,
    pub(super) speculative_sem: Arc<Semaphore>,
    pub(super) hover_cancel: Mutex<Option<CancellationToken>>,
    pub(super) idle_cancel: Mutex<Option<CancellationToken>>,
    pub(super) download_sem: Arc<Semaphore>,
    pub(super) download_cancels: Mutex<HashMap<(MediaId, EpisodeNumber), CancellationToken>>,
    pub(super) wifi_sync: Mutex<Option<WifiSyncRuntime>>,
    pub(super) wifi_local_change: Arc<tokio::sync::Notify>,
    #[cfg_attr(not(feature = "watch-party"), allow(dead_code))]
    pub(super) watch_party: Mutex<Option<WatchPartyRuntime>>,
    pub(super) runtime_handle: Mutex<Option<tokio::runtime::Handle>>,
}

pub(super) fn build_net_clients(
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
    let animethemes = Arc::new(AnimeThemesClient::with_endpoint(
        Arc::clone(&net),
        config
            .animethemes_endpoint
            .as_deref()
            .unwrap_or(ANIMETHEMES_GRAPHQL_ENDPOINT),
    ));
    let aniskip = Arc::new(AniSkipClient::with_base_url(
        Arc::clone(&net),
        config
            .aniskip_base
            .as_deref()
            .unwrap_or(ANISKIP_API_BASE),
    ));
    let jikan = Arc::new(JikanClient::new(Arc::clone(&net)));
    let oauth = Arc::new(OAuthClient::with_endpoints(
        Arc::clone(&net),
        endpoint,
        config
            .anilist_oauth_base
            .as_deref()
            .unwrap_or(ANILIST_OAUTH_BASE),
        config
            .shikimori_base
            .as_deref()
            .unwrap_or(SHIKIMORI_OAUTH_BASE),
        config
            .shikimori_oauth_base
            .as_deref()
            .unwrap_or(SHIKIMORI_OAUTH_BASE),
    ));
    let images = Arc::new(ImagePipeline::new(Arc::clone(blobs), Arc::clone(&net)));

    Ok(Arc::new(NetClients {
        anilist,
        shikimori,
        dataset,
        aniliberty,
        kodik,
        animethemes,
        aniskip,
        jikan,
        oauth,
        images,
        net,
        preconnected: AtomicBool::new(false),
    }))
}

pub(super) fn proxy_from_stored(stored: &StoredProxyConfig) -> ProxySettings {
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

pub(super) fn proxy_to_stored(proxy: &ProxySettings) -> StoredProxyConfig {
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

/// One settings snapshot for cache keys, requests and fallback decisions.
#[derive(Clone, Copy)]
struct CatalogRoute {
    active: CatalogSource,
    blocked: bool,
    auto: bool,
    censored: bool,
}

impl AppCore {
    pub fn new(config: &CoreConfig) -> Result<Self, CoreError> {
        let db = match &config.db_path {
            Some(path) => Arc::new(SqliteStore::open(path)?),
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
            budget_bytes,
            Arc::clone(&db),
        )?);

        let clients = build_net_clients(
            &settings,
            effective_proxy,
            shiki_mirror.as_deref(),
            &blobs,
            config,
        )?;
        let _ = db.mark_interrupted_downloads_failed(now_unix_ms());
        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);

        Ok(Self {
            db,
            blobs,
            settings: RwLock::new(settings),
            clients: RwLock::new(clients),
            events_tx,
            blob_dir: config.blob_dir.clone(),
            downloads_dir: config.downloads_dir.clone(),
            anilist_endpoint: config.anilist_endpoint.clone(),
            anilist_oauth_base: config.anilist_oauth_base.clone(),
            shikimori_base: config.shikimori_base.clone(),
            shikimori_oauth_base: config.shikimori_oauth_base.clone(),
            aniliberty_base: config.aniliberty_base.clone(),
            kodik_search_base: config.kodik_search_base.clone(),
            kodik_player_base: config.kodik_player_base.clone(),
            animethemes_endpoint: config.animethemes_endpoint.clone(),
            aniskip_base: config.aniskip_base.clone(),
            https_only: config.https_only,
            home_ttl_secs: config.home_ttl_secs,
            detail_ttl_secs: config.detail_ttl_secs,
            anilist_blocked_until_ms: AtomicU64::new(0),
            search_cancel: Mutex::new(None),
            detail_flight: Singleflight::new(),
            shiki_enrich_flight: Singleflight::new(),
            themes_flight: Singleflight::new(),
            recommendations_flight: Singleflight::new(),
            airing_flight: Singleflight::new(),
            video_sources: Mutex::new(HashMap::new()),
            video_sources_flight: Singleflight::new(),
            video_sources_progress: tokio::sync::Notify::new(),
            resolved_streams: Mutex::new(HashMap::new()),
            hls_proxy: Mutex::new(None),
            standby_hls: Mutex::new(Vec::new()),
            speculative_sem: Arc::new(Semaphore::new(1)),
            hover_cancel: Mutex::new(None),
            idle_cancel: Mutex::new(None),
            download_sem: Arc::new(Semaphore::new(2)),
            download_cancels: Mutex::new(HashMap::new()),
            wifi_sync: Mutex::new(None),
            wifi_local_change: Arc::new(tokio::sync::Notify::new()),
            watch_party: Mutex::new(None),
            runtime_handle: Mutex::new(tokio::runtime::Handle::try_current().ok()),
        })
    }

    #[inline]
    pub(super) fn clients(&self) -> Arc<NetClients> {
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

    fn catalog_route(&self) -> CatalogRoute {
        let settings = *self.settings.read();
        let blocked = now_unix_ms() < self.anilist_blocked_until_ms.load(Ordering::Relaxed);
        let active = match settings.catalog_source {
            CatalogSource::Auto if blocked => CatalogSource::Shikimori,
            CatalogSource::Auto => CatalogSource::AniList,
            source => source,
        };
        CatalogRoute {
            active,
            blocked,
            auto: settings.catalog_source == CatalogSource::Auto,
            censored: settings.censorship_enabled,
        }
    }

    #[doc(hidden)]
    pub fn trip_anilist_breaker(&self) {
        let until = now_unix_ms().saturating_add(ANILIST_CIRCUIT_COOLDOWN_MS);
        self.anilist_blocked_until_ms.store(until, Ordering::Relaxed);
        self.emit(CoreEvent::NetHealthChanged(self.net_health()));
    }

    #[must_use]
    pub fn net_health(&self) -> NetHealth {
        let mut h = self.clients().anilist.health();
        let route = self.catalog_route();
        h.anilist_blocked = route.blocked;
        h.active_source = route.active;
        h
    }

    pub(super) fn emit(&self, event: CoreEvent) {
        let _ = self.events_tx.send(event);
    }

    pub(super) fn cancel_idle_prefetch(&self) {
        if let Some(tok) = self.idle_cancel.lock().take() {
            tok.cancel();
        }
    }

    pub(super) fn begin_search_cancel(&self) -> CancellationToken {
        let cancel = CancellationToken::new();
        let mut guard = self.search_cancel.lock();
        if let Some(prev) = guard.replace(cancel.clone()) {
            prev.cancel();
        }
        cancel
    }

    pub(super) fn runtime_handle(&self) -> Option<tokio::runtime::Handle> {
        tokio::runtime::Handle::try_current()
            .ok()
            .or_else(|| self.runtime_handle.lock().clone())
    }
}

/// UniFFI-ready thread-safe handle to [`AppCore`].
#[derive(Clone)]
pub struct CoreHandle(pub(super) Arc<AppCore>);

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

    /// Attaches a Tokio runtime handle so `dispatch` and `update_viewport` can be called from any OS thread.
    pub fn attach_runtime(&self, handle: tokio::runtime::Handle) {
        *self.0.runtime_handle.lock() = Some(handle);
    }

    /// Dispatches a [`CoreCommand`] asynchronously onto the attached or current Tokio runtime.
    pub fn dispatch(&self, cmd: CoreCommand) {
        let Some(rt) = self.0.runtime_handle() else {
            tracing::error!("CoreHandle::dispatch called without an active or attached Tokio runtime");
            return;
        };
        let search_cancel = matches!(cmd, CoreCommand::Search(_))
            .then(|| self.0.begin_search_cancel());
        let handle = self.clone();
        rt.spawn(async move {
            let res = match (cmd, search_cancel) {
                (CoreCommand::Search(filter), Some(cancel)) => {
                    handle.search_with_cancel(*filter, cancel).await.map(|_| ())
                }
                (cmd, _) => handle.execute(cmd).await,
            };
            if let Err(err) = res {
                if !err.is_cancelled() {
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
        self.execute_inner(cmd).await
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
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.upsert_collection(&entry)).await??;
            }
            CoreCommand::DeleteCollection(id) => {
                let this = self.clone();
                let _ = tokio::task::spawn_blocking(move || this.delete_collection(id)).await??;
            }
            CoreCommand::SetWatchStatus {
                media_id,
                status,
                progress,
            } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || {
                    this.set_watch_status(media_id, status, progress)
                })
                .await??;
            }
            CoreCommand::UpdateViewport {
                range,
                visible,
                preload,
            } => {
                self.update_viewport(range, &visible, &preload);
            }
            CoreCommand::ClearCache => {
                let this = self.clone();
                let _ = tokio::task::spawn_blocking(move || this.clear_cache()).await??;
            }
            CoreCommand::UpdateSettings(settings) => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.update_settings(*settings)).await??;
            }
            CoreCommand::UpdateProxy(proxy) => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.update_proxy(*proxy)).await??;
            }
            CoreCommand::TestProxy => {
                self.test_proxy().await;
            }
            CoreCommand::ResetAniListCircuitBreaker => {
                self.reset_anilist_circuit_breaker();
            }
            CoreCommand::ResetNetwork => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.reset_network()).await??;
            }
            CoreCommand::LoadWatchHistory => {
                self.load_watch_history().await?;
            }
            CoreCommand::LoadAiringSchedule => {
                let _ = self.load_airing_schedule().await?;
            }
            CoreCommand::RefreshAiringSchedule => {
                let _ = self.load_airing_schedule_force(true).await?;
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
                let this = self.clone();
                tokio::task::spawn_blocking(move || {
                    this.select_translation(media_id, source, &translation_id)
                })
                .await??;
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
                resume_sec,
            } => {
                let _ = self
                    .prefetch_stream(
                        media_id,
                        source,
                        &translation_id,
                        episode,
                        quality,
                        resume_sec,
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
                let this = self.clone();
                tokio::task::spawn_blocking(move || {
                    this.save_watch_position(media_id, episode, position_sec, duration_sec)
                })
                .await??;
            }
            CoreCommand::SyncDataset => {
                let _ = self.sync_dataset(true).await?;
            }
            CoreCommand::ConnectAccount(req) => {
                let _ = self.connect_account(*req).await?;
            }
            CoreCommand::DisconnectAccount(provider) => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.disconnect_account(provider)).await??;
            }
            CoreCommand::SyncAccount(provider) => {
                let _ = self.sync_account(provider).await?;
            }
            CoreCommand::LoadThemes { media_id, mal_id } => {
                let _ = self.load_themes(media_id, mal_id).await?;
            }
            CoreCommand::LoadHomeFeedPage { page } => {
                let _ = self.load_home_feed_page(page).await?;
            }
            CoreCommand::LoadSpotlight(id) => {
                let _ = self.load_spotlight(id).await?;
            }
            CoreCommand::PrefetchSpotlight(ids) => {
                self.prefetch_spotlight(&ids).await;
            }
            CoreCommand::LoadDownloads => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.emit_downloads_snapshot()).await?;
            }
            CoreCommand::DownloadEpisode(req) => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.enqueue_download(*req)).await??;
            }
            CoreCommand::DownloadSeason(reqs) => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.enqueue_season_downloads(&reqs))
                    .await??;
            }
            CoreCommand::CancelDownload { media_id, episode } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.cancel_download(media_id, episode))
                    .await??;
            }
            CoreCommand::DeleteDownload { media_id, episode } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.delete_download(media_id, episode))
                    .await??;
            }
            CoreCommand::RetryDownload { media_id, episode } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.retry_download(media_id, episode))
                    .await??;
            }
            CoreCommand::LoadComments {
                media_id,
                mal_id,
                page,
                desc,
            } => {
                if let Err(err) = self.load_comments(media_id, mal_id, page, desc).await {
                    if !err.is_cancelled() {
                        tracing::warn!(media_id = media_id.get(), %err, "load_comments failed");
                        self.0.emit(CoreEvent::CommentsFailed {
                            media_id,
                            message: SmolStr::from(err.to_string()),
                        });
                    }
                }
            }
            CoreCommand::ResolveSharedCollection {
                source_url,
                payload,
            } => {
                let _ = self
                    .resolve_shared_collection(&source_url, *payload)
                    .await?;
            }
            CoreCommand::LoadSkipTimes {
                media_id,
                mal_id,
                episode,
            } => {
                let _ = self.load_skip_times(media_id, mal_id, episode).await?;
            }
            CoreCommand::DeleteWatchHistoryItem { media_id, episode } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || {
                    this.delete_watch_history_item(media_id, episode)
                })
                .await??;
            }
            CoreCommand::ClearWatchHistory => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.clear_watch_history()).await??;
            }
            CoreCommand::SetMediaScore { media_id, score } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.set_media_score(media_id, score))
                    .await??;
            }
            CoreCommand::MarkEpisodeWatched {
                media_id,
                episode,
                watched,
                duration_sec,
            } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || {
                    this.mark_episode_watched(media_id, episode, watched, duration_sec)
                })
                .await??;
            }
            CoreCommand::BatchSetWatchStatus { media_ids, status } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || {
                    this.batch_set_watch_status(&media_ids, status)
                })
                .await??;
            }
            CoreCommand::BatchDeleteCollection(media_ids) => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.batch_delete_collection(&media_ids))
                    .await??;
            }
            CoreCommand::LoadEpisodeFlags { media_id, mal_id } => {
                let _ = self.load_episode_flags(media_id, mal_id).await?;
            }
            CoreCommand::LoadPersonalRecommendations => {
                let _ = self.load_personal_recommendations().await?;
            }
            CoreCommand::LoadLibraryInsights => {
                let this = self.clone();
                let insights =
                    tokio::task::spawn_blocking(move || this.get_library_insights()).await??;
                self.0
                    .emit(CoreEvent::LibraryInsightsLoaded(Box::new(insights)));
            }
            CoreCommand::FlushPendingSync => {
                let _ = self.flush_pending_sync().await?;
            }
            CoreCommand::StartWifiSync => {
                self.start_wifi_sync()?;
            }
            CoreCommand::UpdateWifiSyncConfig(cfg) => {
                self.update_wifi_sync_config(*cfg)?;
            }
            CoreCommand::StartWifiPairing => {
                let _ = self.start_wifi_pairing()?;
            }
            CoreCommand::StopWifiPairing => {
                self.stop_wifi_pairing();
            }
            CoreCommand::PairWifiPeer { addr, pin } => {
                let _ = self.pair_wifi_peer(&addr, pin.as_str()).await?;
            }
            CoreCommand::UnpairWifiPeer(device_id) => {
                let _ = self.unpair_wifi_peer(device_id.as_str())?;
            }
            CoreCommand::SyncWifiPeer {
                device_id,
                include_downloads,
            } => {
                let _ = self
                    .sync_wifi_peer(device_id.as_str(), include_downloads)
                    .await?;
            }
            CoreCommand::SyncAllWifiPeers { include_downloads } => {
                let _ = self.sync_all_wifi_peers(include_downloads).await;
            }
            CoreCommand::ScanWifiPeers => {
                self.scan_wifi_peers();
            }
            CoreCommand::CreateWatchParty(req) => {
                let _ = self.create_watch_party(*req).await?;
            }
            CoreCommand::JoinWatchParty(req) => {
                let _ = self.join_watch_party(*req).await?;
            }
            CoreCommand::LeaveWatchParty => {
                self.leave_watch_party();
            }
            CoreCommand::SetWatchPartyControlMode(mode) => {
                self.set_watch_party_control_mode(mode)?;
            }
            CoreCommand::SendWatchPartyChat(text) => {
                self.send_watch_party_chat(&text)?;
            }
            CoreCommand::WatchPartyAction(action) => {
                self.watch_party_action(*action)?;
            }
            CoreCommand::WatchPartyBuffering(buffering) => {
                self.watch_party_buffering(buffering);
            }
        }
        Ok(())
    }

    pub(super) async fn remember_shiki_mirror(&self, shiki: &ShikimoriClient) {
        let mirror = shiki.active_mirror();
        let db = Arc::clone(&self.0.db);
        let _ = tokio::task::spawn_blocking(move || {
            db.set_shiki_mirror(Some(mirror.as_str()), now_unix_ms())
        })
        .await;
    }

    #[must_use]
    pub fn net_health(&self) -> NetHealth {
        self.0.net_health()
    }
}

pub(super) fn current_season_and_year() -> (MediaSeason, u16) {
    aniwatch_types::season_and_year_from_unix_secs(now_unix_ms() / 1000)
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
