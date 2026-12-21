use std::path::PathBuf;
use std::sync::{Arc, Once};

use aniwatch_core::{CoreConfig, CoreEvent, CoreHandle, ImageTarget};
use aniwatch_net::{ProxyMode, ProxySettings};
use aniwatch_types::{
    now_unix_ms, CollectionEntry, ConnectAccountRequest, DownloadEpisodeRequest, EpisodeNumber,
    ImageVariant, MagicLink, MalId, MediaId, OAuthToken, SafeImageUrl, Score100,
    SharedCollectionEntry, ViewportRange,
};
use tokio::runtime::Runtime;
use tokio::sync::{broadcast, Mutex};
use tokio_util::sync::CancellationToken;

use crate::error::AniwatchFfiError;
use crate::types::{
    airing_from_soa, collection_from_soa, episodes_from_soa, probes_from_diagnostics,
    FfiAccountProfile, FfiAccountSyncSummary, FfiAiringEntry, FfiAnimeThemesList, FfiAppSettings,
    FfiAuthStatus, FfiBlobStats, FfiCollectionItem, FfiCommentsPage, FfiConnectAccountRequest,
    FfiDatasetStats, FfiDownloadEpisodeRequest, FfiDownloadedEpisode, FfiEpisodeFlags,
    FfiEpisodeSkipTimes, FfiEvent, FfiHomeFeedPage,
    FfiHomeSnapshot, FfiImageTarget, FfiImageVariant, FfiLibraryInsights, FfiLoadPriority,
    FfiMagicLink, FfiMediaDetail, FfiMediaTags, FfiNetHealth, FfiOAuthProvider, FfiProxyConfig,
    FfiProxyMode, FfiResolvedStream, FfiSearchFilter, FfiSearchResults, FfiSharedCollectionEntry,
    FfiSharedCollectionSnapshot, FfiTranslationPref, FfiVideoQuality, FfiVideoSourceKind,
    FfiWifiPairingSession, FfiWifiSyncConfig, FfiWifiSyncSnapshot, FfiWifiSyncSummary,
    FfiPortablePlayerPrefs, FfiPartyControlMode, FfiPartyMediaTarget, FfiPartyPlaybackAction,
    FfiWatchPartyInvite, FfiWatchPartySnapshot,
    FfiViewportRange, FfiWatchHistoryEntry, FfiWatchStatus, FfiAiringNotification,
};

static PANIC_HOOK_ONCE: Once = Once::new();

/// Installs a one-time process-wide panic hook that logs panic location safely without leaking secrets.
pub fn install_panic_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let loc = info
                .location()
                .map_or_else(|| "unknown".to_owned(), |l| format!("{}:{}", l.file(), l.line()));
            tracing::error!(location = %loc, "aniwatch-ffi caught Rust panic");
            eprintln!("aniwatch-ffi panic at {loc}");
        }));
    });
}

/// Async event stream wrapper for Kotlin `Flow` adaptation without `dyn Trait` callbacks.
#[derive(uniffi::Object)]
pub struct FfiEventStream {
    rx: Mutex<broadcast::Receiver<CoreEvent>>,
}

#[uniffi::export(async_runtime = "tokio")]
impl FfiEventStream {
    /// Awaits the next event from `aniwatch-core`, skipping lagged events if the consumer falls behind.
    pub async fn next_event(&self) -> Option<FfiEvent> {
        let mut rx = self.rx.lock().await;
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if let Some(mapped) = map_core_event(ev) {
                        return Some(mapped);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "aniwatch-ffi event stream lagged");
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

/// RAII wrapper for a local loopback HTTP/2 HLS accelerator session.
/// Dropping or calling `close()` cancels in-flight prefetches and frees buffered segments.
#[derive(uniffi::Object)]
pub struct FfiHlsProxySession {
    url: String,
    inner: std::sync::Mutex<Option<aniwatch_core::HlsProxySession>>,
}

#[uniffi::export]
impl FfiHlsProxySession {
    #[must_use]
    pub fn local_url(&self) -> String {
        self.url.clone()
    }

    pub fn shutdown(&self) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = guard.take();
    }
}

/// Primary UniFFI entry point owning the Tokio runtime and `CoreHandle`.
#[derive(uniffi::Object)]
pub struct AniwatchClient {
    runtime: Option<Runtime>,
    core: CoreHandle,
}

impl Drop for AniwatchClient {
    fn drop(&mut self) {
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }
}

impl AniwatchClient {
    fn rt(&self) -> Result<&Runtime, AniwatchFfiError> {
        self.runtime.as_ref().ok_or_else(|| AniwatchFfiError::Internal {
            msg: "runtime shut down".to_owned(),
        })
    }
}

#[uniffi::export]
impl AniwatchClient {
    #[uniffi::constructor]
    pub fn new(db_path: String, blob_dir: String) -> Result<Arc<Self>, AniwatchFfiError> {
        install_panic_hook();
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .enable_all()
            .thread_name("aniwatch-ffi")
            .build()
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })?;

        let cfg = CoreConfig::new(PathBuf::from(db_path), PathBuf::from(blob_dir));
        let core = {
            let _guard = runtime.enter();
            CoreHandle::new(&cfg)?
        };
        core.attach_runtime(runtime.handle().clone());

        Ok(Arc::new(Self {
            runtime: Some(runtime),
            core,
        }))
    }

    #[must_use]
    pub fn subscribe(&self) -> Arc<FfiEventStream> {
        Arc::new(FfiEventStream {
            rx: Mutex::new(self.core.subscribe()),
        })
    }

    pub fn get_settings(&self) -> Result<FfiAppSettings, AniwatchFfiError> {
        Ok(self.core.get_settings()?.into())
    }

    pub fn list_collection(&self) -> Result<Vec<FfiCollectionItem>, AniwatchFfiError> {
        let table = self.core.load_collection_table()?;
        Ok(collection_from_soa(&table))
    }

    pub fn auth_status(&self) -> Result<FfiAuthStatus, AniwatchFfiError> {
        let status = self.core.auth_status()?;
        Ok((&status).into())
    }

    pub fn blob_stats(&self) -> Result<FfiBlobStats, AniwatchFfiError> {
        Ok(self.core.blob_stats()?.into())
    }

    #[must_use]
    pub fn net_health(&self) -> FfiNetHealth {
        self.core.net_health().into()
    }

    #[must_use]
    pub fn blob_path_if_cached(&self, media_id: u32, variant: FfiImageVariant) -> Option<String> {
        let id = MediaId::try_from(media_id).ok()?;
        let path = self
            .core
            .inner()
            .blobs()
            .get_path(id, variant.into(), now_unix_ms())
            .ok()
            .flatten()?;
        Some(path.to_string_lossy().into_owned())
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn update_viewport(
        &self,
        range: FfiViewportRange,
        visible: Vec<FfiImageTarget>,
        preload: Vec<FfiImageTarget>,
    ) -> Result<(), AniwatchFfiError> {
        let vr = ViewportRange::try_from(range)?;
        let vis: Vec<ImageTarget> = visible.iter().filter_map(map_image_target).collect();
        let pre: Vec<ImageTarget> = preload.iter().filter_map(map_image_target).collect();
        let _guard = self.rt()?.enter();
        self.core.update_viewport(vr, &vis, &pre);
        Ok(())
    }

    pub fn update_settings(&self, settings: FfiAppSettings) -> Result<(), AniwatchFfiError> {
        self.core.update_settings(settings.into())?;
        Ok(())
    }

    pub fn clear_cache(&self) -> Result<FfiBlobStats, AniwatchFfiError> {
        Ok(self.core.clear_cache()?.into())
    }

    pub fn set_watch_status(
        &self,
        media_id: u32,
        status: FfiWatchStatus,
        progress: u16,
    ) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let _guard = self.rt()?.enter();
        self.core.set_watch_status(id, status.into(), progress)?;
        Ok(())
    }

    pub fn upsert_collection(
        &self,
        media_id: u32,
        mal_id: Option<u32>,
        status: FfiWatchStatus,
        progress: u16,
        score: Option<u8>,
        updated_at_ms: u64,
    ) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let mal = mal_id.map(MalId::try_from).transpose()?;
        let sc = score.map(Score100::try_from).transpose()?;
        let entry = CollectionEntry {
            media_id: id,
            mal_id: mal,
            status: status.into(),
            progress,
            score: sc,
            updated_at_ms,
        };
        let _guard = self.rt()?.enter();
        self.core.upsert_collection(&entry)?;
        Ok(())
    }

    pub fn delete_collection(&self, media_id: u32) -> Result<bool, AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        Ok(self.core.delete_collection(id)?)
    }

    pub fn set_media_score(
        &self,
        media_id: u32,
        score: Option<u8>,
    ) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let sc = score.map(Score100::try_from).transpose()?;
        let _guard = self.rt()?.enter();
        self.core.set_media_score(id, sc)?;
        Ok(())
    }

    pub fn mark_episode_watched(
        &self,
        media_id: u32,
        episode: u16,
        watched: bool,
        duration_sec: u32,
    ) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let ep = EpisodeNumber::try_from(episode)?;
        let _guard = self.rt()?.enter();
        self.core
            .mark_episode_watched(id, ep, watched, duration_sec)?;
        Ok(())
    }

    pub fn delete_watch_history_item(
        &self,
        media_id: u32,
        episode: u16,
    ) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let ep = EpisodeNumber::try_from(episode)?;
        let _guard = self.rt()?.enter();
        self.core.delete_watch_history_item(id, ep)?;
        Ok(())
    }

    pub fn clear_watch_history(&self) -> Result<(), AniwatchFfiError> {
        let _guard = self.rt()?.enter();
        self.core.clear_watch_history()?;
        Ok(())
    }

    pub fn batch_set_watch_status(
        &self,
        media_ids: Vec<u32>,
        status: FfiWatchStatus,
    ) -> Result<u32, AniwatchFfiError> {
        let ids: Vec<MediaId> = media_ids
            .into_iter()
            .filter_map(|raw| MediaId::try_from(raw).ok())
            .collect();
        let _guard = self.rt()?.enter();
        let changed = self.core.batch_set_watch_status(&ids, status.into())?;
        Ok(u32::try_from(changed).unwrap_or(u32::MAX))
    }

    pub fn batch_delete_collection(&self, media_ids: Vec<u32>) -> Result<u32, AniwatchFfiError> {
        let ids: Vec<MediaId> = media_ids
            .into_iter()
            .filter_map(|raw| MediaId::try_from(raw).ok())
            .collect();
        let _guard = self.rt()?.enter();
        let changed = self.core.batch_delete_collection(&ids)?;
        Ok(u32::try_from(changed).unwrap_or(u32::MAX))
    }

    pub fn get_collection_tags(&self) -> Result<Vec<FfiMediaTags>, AniwatchFfiError> {
        Ok(self
            .core
            .get_collection_tags()?
            .into_iter()
            .map(|(media_id, tags)| FfiMediaTags {
                media_id,
                tags: tags.into_iter().map(|t| t.to_string()).collect(),
            })
            .collect())
    }

    pub fn set_media_tags(
        &self,
        media_id: u32,
        tags: Vec<String>,
    ) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let smols = tags.into_iter().map(smol_str::SmolStr::from).collect();
        self.core.set_media_tags(id, smols)?;
        Ok(())
    }

    pub fn get_library_insights(&self) -> Result<FfiLibraryInsights, AniwatchFfiError> {
        Ok((&self.core.get_library_insights()?).into())
    }

    pub fn get_pending_sync_count(&self) -> Result<u32, AniwatchFfiError> {
        Ok(self.core.get_pending_sync_count()?)
    }

    pub async fn flush_pending_sync(&self) -> Result<u32, AniwatchFfiError> {
        let core = self.core.clone();
        Ok(self
            .rt()?
            .spawn(async move { core.flush_pending_sync().await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??)
    }

    pub async fn load_episode_flags(
        &self,
        media_id: u32,
        mal_id: Option<u32>,
    ) -> Result<Vec<FfiEpisodeFlags>, AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let mal = mal_id.map(MalId::try_from).transpose()?;
        let core = self.core.clone();
        let list = self
            .rt()?
            .spawn(async move { core.load_episode_flags(id, mal).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok(list
            .into_iter()
            .map(|f| FfiEpisodeFlags {
                episode: f.episode,
                filler: f.filler,
                recap: f.recap,
            })
            .collect())
    }

    pub async fn load_personal_recommendations(
        &self,
    ) -> Result<Vec<crate::types::FfiMediaCard>, AniwatchFfiError> {
        let core = self.core.clone();
        let table = self
            .rt()?
            .spawn(async move { core.load_personal_recommendations().await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok(crate::types::cards_from_soa(&table))
    }

    pub async fn check_airing_notifications(
        &self,
    ) -> Result<Vec<FfiAiringNotification>, AniwatchFfiError> {
        let core = self.core.clone();
        let now_secs = i64::try_from(now_unix_ms() / 1000).unwrap_or(0);
        let list = self
            .rt()?
            .spawn(async move {
                let airing = core.load_airing_schedule().await?;
                core.check_new_airing_notifications(&airing, now_secs)
            })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok(list
            .into_iter()
            .map(|n| FfiAiringNotification {
                media_id: n.media_id.get(),
                episode: n.episode.get(),
                title: n.title.to_string(),
            })
            .collect())
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn select_translation(
        &self,
        media_id: u32,
        source: FfiVideoSourceKind,
        translation_id: String,
    ) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        self.core
            .select_translation(id, source.into(), &translation_id)?;
        Ok(())
    }

    pub fn save_watch_position(
        &self,
        media_id: u32,
        episode: u16,
        position_sec: u32,
        duration_sec: u32,
    ) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let ep = EpisodeNumber::try_from(episode)?;
        let _guard = self.rt()?.enter();
        self.core
            .save_watch_position(id, ep, position_sec, duration_sec)?;
        Ok(())
    }

    pub fn disconnect_account(&self, provider: FfiOAuthProvider) -> Result<(), AniwatchFfiError> {
        self.core.disconnect_account(provider.into())?;
        Ok(())
    }

    pub fn dataset_stats(&self) -> Result<FfiDatasetStats, AniwatchFfiError> {
        Ok(self.core.dataset_stats()?.into())
    }

    pub fn get_proxy_config(&self) -> Result<FfiProxyConfig, AniwatchFfiError> {
        let cfg = self.core.get_proxy_config()?;
        Ok((&cfg).into())
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn update_proxy(&self, mode: FfiProxyMode, url: String) -> Result<(), AniwatchFfiError> {
        let trimmed = url.trim().to_owned();
        let net_mode = match mode {
            FfiProxyMode::None => ProxyMode::None,
            FfiProxyMode::System => ProxyMode::System,
            FfiProxyMode::Http => {
                if trimmed.is_empty() {
                    ProxyMode::None
                } else {
                    ProxyMode::Http(trimmed.into_boxed_str())
                }
            }
            FfiProxyMode::Socks5 => {
                if trimmed.is_empty() {
                    ProxyMode::None
                } else {
                    ProxyMode::Socks5(trimmed.into_boxed_str())
                }
            }
        };
        let _guard = self.rt()?.enter();
        self.core.update_proxy(ProxySettings {
            mode: net_mode,
            username: None,
            password: None,
        })?;
        Ok(())
    }

    pub fn reset_anilist_circuit_breaker(&self) {
        self.core.reset_anilist_circuit_breaker();
    }

    pub fn reset_network(&self) -> Result<(), AniwatchFfiError> {
        let _guard = self.rt()?.enter();
        self.core.reset_network()?;
        Ok(())
    }

    pub fn get_media_translation_pref(
        &self,
        media_id: u32,
    ) -> Result<Option<FfiTranslationPref>, AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let pref = self.core.get_media_translation_pref(id)?;
        Ok(pref.as_ref().map(Into::into))
    }

    pub fn list_downloads(&self) -> Result<Vec<FfiDownloadedEpisode>, AniwatchFfiError> {
        let list = self.core.list_downloads()?;
        Ok(list.iter().map(Into::into).collect())
    }

    pub fn get_completed_download(
        &self,
        media_id: u32,
        episode: u16,
    ) -> Result<Option<FfiDownloadedEpisode>, AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let ep = EpisodeNumber::try_from(episode)?;
        let found = self.core.get_completed_download(id, ep)?;
        Ok(found.as_ref().map(Into::into))
    }

    pub fn enqueue_download(&self, req: FfiDownloadEpisodeRequest) -> Result<(), AniwatchFfiError> {
        let mapped = DownloadEpisodeRequest::try_from(req)?;
        let _guard = self.rt()?.enter();
        self.core.enqueue_download(mapped)?;
        Ok(())
    }

    pub fn enqueue_season_downloads(
        &self,
        requests: Vec<FfiDownloadEpisodeRequest>,
    ) -> Result<(), AniwatchFfiError> {
        let mapped: Vec<DownloadEpisodeRequest> = requests
            .into_iter()
            .map(DownloadEpisodeRequest::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        let _guard = self.rt()?.enter();
        self.core.enqueue_season_downloads(&mapped)?;
        Ok(())
    }

    pub fn cancel_download(&self, media_id: u32, episode: u16) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let ep = EpisodeNumber::try_from(episode)?;
        let _guard = self.rt()?.enter();
        self.core.cancel_download(id, ep)?;
        Ok(())
    }

    pub fn delete_download(&self, media_id: u32, episode: u16) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let ep = EpisodeNumber::try_from(episode)?;
        let _guard = self.rt()?.enter();
        self.core.delete_download(id, ep)?;
        Ok(())
    }

    pub fn retry_download(&self, media_id: u32, episode: u16) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let ep = EpisodeNumber::try_from(episode)?;
        let _guard = self.rt()?.enter();
        self.core.retry_download(id, ep)?;
        Ok(())
    }

    /// Starts (or reuses a pre-warmed standby) local loopback HTTP/2 HLS accelerator session.
    /// Returns `None` for non-HLS URLs or invalid URLs.
    #[allow(clippy::needless_pass_by_value)]
    #[must_use]
    pub fn start_hls_proxy_session(
        &self,
        url: String,
        referer: Option<String>,
        resume_sec: u32,
    ) -> Option<Arc<FfiHlsProxySession>> {
        let safe_url = SafeImageUrl::try_from(url).ok()?;
        let _guard = self.rt().ok()?.enter();
        let session = self
            .core
            .start_hls_proxy_session(&safe_url, referer.as_deref(), resume_sec)?;
        let local_url = session.local_url().to_owned();
        Some(Arc::new(FfiHlsProxySession {
            url: local_url,
            inner: std::sync::Mutex::new(Some(session)),
        }))
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl AniwatchClient {
    pub async fn load_home(&self) -> Result<FfiHomeSnapshot, AniwatchFfiError> {
        let core = self.core.clone();
        let snap = self
            .rt()?
            .spawn(async move { core.load_home(false).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&snap).into())
    }

    pub async fn refresh_home(&self) -> Result<FfiHomeSnapshot, AniwatchFfiError> {
        let core = self.core.clone();
        let snap = self
            .rt()?
            .spawn(async move { core.load_home(true).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&snap).into())
    }

    pub async fn search(
        &self,
        filter: FfiSearchFilter,
    ) -> Result<FfiSearchResults, AniwatchFfiError> {
        let core = self.core.clone();
        let mapped = filter.into();
        let res = self
            .rt()?
            .spawn(async move { core.search(mapped).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&res).into())
    }

    pub async fn load_detail(&self, media_id: u32) -> Result<FfiMediaDetail, AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let core = self.core.clone();
        let detail = self
            .rt()?
            .spawn(async move { core.load_detail(id).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&detail).into())
    }

    pub async fn load_watch_history(&self) -> Result<Vec<FfiWatchHistoryEntry>, AniwatchFfiError> {
        let core = self.core.clone();
        let entries = self
            .rt()?
            .spawn(async move {
                tokio::task::spawn_blocking(move || core.inner().db().list_recent_watch_history(100))
                    .await
                    .map_err(|_| aniwatch_core::CoreError::Cancelled)?
                    .map_err(aniwatch_core::CoreError::from)
            })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok(entries.iter().map(Into::into).collect())
    }

    /// Resolves an image into the local `BlobStore` and returns its file path (never base64).
    pub async fn resolve_image_path(
        &self,
        media_id: u32,
        variant: FfiImageVariant,
        url: String,
        priority: FfiLoadPriority,
    ) -> Result<String, AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let safe_url = SafeImageUrl::try_from(url)?;
        let v: ImageVariant = variant.into();
        let prio = priority.into();
        let core = self.core.clone();
        let path = self
            .rt()?
            .spawn(async move {
                let cancel = CancellationToken::new();
                core.inner()
                    .images()
                    .ensure_image_path(id, v, &safe_url, prio, &cancel)
                    .await
            })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok(path.to_string_lossy().into_owned())
    }

    pub async fn load_video_sources(
        &self,
        media_id: u32,
        mal_id: Option<u32>,
        title: String,
    ) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let mal = mal_id.map(MalId::try_from).transpose()?;
        let core = self.core.clone();
        self.rt()?
            .spawn(async move { core.load_video_sources(id, mal, &title).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok(())
    }

    pub async fn resolve_stream(
        &self,
        media_id: u32,
        source: FfiVideoSourceKind,
        translation_id: String,
        episode: u16,
        quality: FfiVideoQuality,
    ) -> Result<FfiResolvedStream, AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let ep = EpisodeNumber::try_from(episode)?;
        let core = self.core.clone();
        let stream = self
            .rt()?
            .spawn(async move {
                core.resolve_stream(id, source.into(), &translation_id, ep, quality.into())
                    .await
            })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&stream).into())
    }

    pub async fn prefetch_stream(
        &self,
        media_id: u32,
        source: FfiVideoSourceKind,
        translation_id: String,
        episode: u16,
        quality: FfiVideoQuality,
        resume_sec: u32,
    ) -> Result<(), AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let ep = EpisodeNumber::try_from(episode)?;
        let core = self.core.clone();
        self.rt()?
            .spawn(async move {
                core.prefetch_stream(
                    id,
                    source.into(),
                    &translation_id,
                    ep,
                    quality.into(),
                    resume_sec,
                )
                .await
            })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok(())
    }

    pub async fn load_themes(
        &self,
        media_id: u32,
        mal_id: u32,
    ) -> Result<FfiAnimeThemesList, AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let mal = MalId::try_from(mal_id)?;
        let core = self.core.clone();
        let list = self
            .rt()?
            .spawn(async move { core.load_themes(id, mal).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&list).into())
    }

    pub async fn load_skip_times(
        &self,
        media_id: u32,
        mal_id: Option<u32>,
        episode: u16,
    ) -> Result<FfiEpisodeSkipTimes, AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let mal = mal_id.map(MalId::try_from).transpose()?;
        let ep = EpisodeNumber::try_from(episode)?;
        let core = self.core.clone();
        let skips = self
            .rt()?
            .spawn(async move { core.load_skip_times(id, mal, ep).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&skips).into())
    }

    pub async fn sync_dataset(&self) -> Result<(), AniwatchFfiError> {
        let core = self.core.clone();
        let _ = self
            .rt()?
            .spawn(async move { core.sync_dataset(true).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok(())
    }

    pub async fn connect_account(
        &self,
        req: FfiConnectAccountRequest,
    ) -> Result<FfiAccountProfile, AniwatchFfiError> {
        let mapped = match req {
            FfiConnectAccountRequest::AniListToken { token } => {
                ConnectAccountRequest::AniListToken {
                    token: OAuthToken::try_from(token)?,
                }
            }
            FfiConnectAccountRequest::ShikimoriToken {
                token,
                refresh_token,
                expires_at_ms,
            } => ConnectAccountRequest::ShikimoriToken {
                token: OAuthToken::try_from(token)?,
                refresh_token: refresh_token.map(OAuthToken::try_from).transpose()?,
                expires_at_ms,
            },
            FfiConnectAccountRequest::ShikimoriNickname { nickname } => {
                ConnectAccountRequest::ShikimoriNickname {
                    nickname: nickname.into(),
                }
            }
        };
        let core = self.core.clone();
        let prof = self
            .rt()?
            .spawn(async move { core.connect_account(mapped).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&prof).into())
    }

    pub async fn sync_account(
        &self,
        provider: FfiOAuthProvider,
    ) -> Result<FfiAccountSyncSummary, AniwatchFfiError> {
        let core = self.core.clone();
        let sum = self
            .rt()?
            .spawn(async move { core.sync_account(provider.into()).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok(sum.into())
    }

    pub fn build_anime_magic_link(
        &self,
        media_id: u32,
        mal_id: Option<u32>,
    ) -> Result<String, AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let mal = mal_id.map(MalId::try_from).transpose()?;
        Ok(self.core.build_anime_magic_link(id, mal)?)
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn build_collection_magic_link(
        &self,
        title: String,
        status_filter: Option<FfiWatchStatus>,
    ) -> Result<String, AniwatchFfiError> {
        Ok(self
            .core
            .build_collection_magic_link(&title, status_filter.map(Into::into))?)
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn parse_magic_link(&self, url: String) -> Result<FfiMagicLink, AniwatchFfiError> {
        let parsed = aniwatch_core::parse_magic_link(&url)?;
        let mapped = match parsed {
            MagicLink::Anime { media_id, mal_id } => FfiMagicLink::Anime {
                media_id: self.core.resolve_magic_link_media_id(media_id, mal_id).get(),
                mal_id: mal_id.map(MalId::get),
            },
            other => other.into(),
        };
        Ok(mapped)
    }

    pub async fn resolve_shared_collection(
        &self,
        url: String,
    ) -> Result<FfiSharedCollectionSnapshot, AniwatchFfiError> {
        let parsed = aniwatch_core::parse_magic_link(&url)?;
        let MagicLink::Collection(payload) = parsed else {
            return Err(AniwatchFfiError::Validation {
                msg: "link is not a collection magic link".to_owned(),
            });
        };
        let core = self.core.clone();
        let snap = self
            .rt()?
            .spawn(async move { core.resolve_shared_collection(&url, payload).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&snap).into())
    }

    pub fn import_shared_collection(
        &self,
        entries: Vec<FfiSharedCollectionEntry>,
        overwrite_existing: bool,
    ) -> Result<u32, AniwatchFfiError> {
        let mapped: Vec<SharedCollectionEntry> = entries
            .into_iter()
            .map(SharedCollectionEntry::try_from)
            .collect::<Result<_, _>>()?;
        Ok(self
            .core
            .import_shared_collection(&mapped, overwrite_existing)?)
    }

    pub async fn load_home_feed_page(
        &self,
        page: u16,
    ) -> Result<FfiHomeFeedPage, AniwatchFfiError> {
        let core = self.core.clone();
        let feed = self
            .rt()?
            .spawn(async move { core.load_home_feed_page(page).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&feed).into())
    }

    pub async fn load_spotlight(&self, media_id: u32) -> Result<FfiMediaDetail, AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let core = self.core.clone();
        let detail = self
            .rt()?
            .spawn(async move { core.load_spotlight(id).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&detail).into())
    }

    pub async fn prefetch_spotlight(&self, media_ids: Vec<u32>) -> Result<(), AniwatchFfiError> {
        let ids: Vec<MediaId> = media_ids
            .into_iter()
            .filter_map(|id| MediaId::try_from(id).ok())
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        let core = self.core.clone();
        self.rt()?
            .spawn(async move { core.prefetch_spotlight(&ids).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })?;
        Ok(())
    }

    pub async fn load_airing_schedule(&self) -> Result<Vec<FfiAiringEntry>, AniwatchFfiError> {
        let core = self.core.clone();
        let table = self
            .rt()?
            .spawn(async move { core.load_airing_schedule().await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok(airing_from_soa(&table))
    }

    pub async fn load_comments(
        &self,
        media_id: u32,
        mal_id: Option<u32>,
        page: u16,
        desc: bool,
    ) -> Result<FfiCommentsPage, AniwatchFfiError> {
        let id = MediaId::try_from(media_id)?;
        let mal = mal_id.map(MalId::try_from).transpose()?;
        let core = self.core.clone();
        let res = self
            .rt()?
            .spawn(async move { core.load_comments(id, mal, page, desc).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&res).into())
    }

    pub async fn test_proxy(&self) -> Result<(), AniwatchFfiError> {
        let core = self.core.clone();
        self.rt()?
            .spawn(async move { core.test_proxy().await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })?;
        Ok(())
    }

    pub fn get_wifi_sync_snapshot(&self) -> FfiWifiSyncSnapshot {
        (&self.core.get_wifi_sync_snapshot()).into()
    }

    pub fn start_wifi_sync(&self) -> Result<(), AniwatchFfiError> {
        Ok(self.core.start_wifi_sync()?)
    }

    pub fn update_wifi_sync_config(
        &self,
        config: FfiWifiSyncConfig,
    ) -> Result<(), AniwatchFfiError> {
        Ok(self.core.update_wifi_sync_config(config.into())?)
    }

    pub fn start_wifi_pairing(&self) -> Result<FfiWifiPairingSession, AniwatchFfiError> {
        let session = self.core.start_wifi_pairing()?;
        Ok((&session).into())
    }

    pub fn stop_wifi_pairing(&self) {
        self.core.stop_wifi_pairing();
    }

    pub fn scan_wifi_peers(&self) {
        self.core.scan_wifi_peers();
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn unpair_wifi_peer(&self, device_id: String) -> Result<bool, AniwatchFfiError> {
        Ok(self.core.unpair_wifi_peer(&device_id)?)
    }

    pub async fn pair_wifi_peer(
        &self,
        addr: String,
        pin: String,
    ) -> Result<FfiWifiSyncSummary, AniwatchFfiError> {
        let core = self.core.clone();
        let summary = self
            .rt()?
            .spawn(async move { core.pair_wifi_peer(&addr, &pin).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&summary).into())
    }

    pub async fn sync_wifi_peer(
        &self,
        device_id: String,
        include_downloads: bool,
    ) -> Result<FfiWifiSyncSummary, AniwatchFfiError> {
        let core = self.core.clone();
        let summary = self
            .rt()?
            .spawn(async move { core.sync_wifi_peer(&device_id, include_downloads).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&summary).into())
    }

    pub async fn sync_all_wifi_peers(
        &self,
        include_downloads: bool,
    ) -> Result<u32, AniwatchFfiError> {
        let core = self.core.clone();
        let count = self
            .rt()?
            .spawn(async move { core.sync_all_wifi_peers(include_downloads).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })?;
        Ok(count)
    }

    pub fn get_portable_player_prefs(&self) -> Result<FfiPortablePlayerPrefs, AniwatchFfiError> {
        let prefs = self.core.get_portable_player_prefs()?;
        Ok((&prefs).into())
    }

    pub fn save_portable_player_prefs(
        &self,
        prefs: FfiPortablePlayerPrefs,
    ) -> Result<(), AniwatchFfiError> {
        Ok(self.core.save_portable_player_prefs(&prefs.into())?)
    }

    #[must_use]
    pub fn get_watch_party_snapshot(&self) -> FfiWatchPartySnapshot {
        (&self.core.get_watch_party_snapshot()).into()
    }

    pub async fn create_watch_party(
        &self,
        nickname: String,
        control_mode: FfiPartyControlMode,
        media: Option<FfiPartyMediaTarget>,
        pos_ms: u64,
        playing: bool,
        speed_x100: u16,
    ) -> Result<FfiWatchPartySnapshot, AniwatchFfiError> {
        let initial_media = media.map(aniwatch_types::PartyMediaTarget::try_from).transpose()?;
        let req = aniwatch_types::CreateWatchPartyRequest {
            nickname: smol_str::SmolStr::from(nickname),
            control_mode: control_mode.into(),
            initial_media,
            initial_pos_ms: pos_ms,
            initial_playing: playing,
            speed_x100,
        };
        let core = self.core.clone();
        let snap = self
            .rt()?
            .spawn(async move { core.create_watch_party(req).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&snap).into())
    }

    pub async fn join_watch_party(
        &self,
        invite: FfiWatchPartyInvite,
        nickname: String,
    ) -> Result<FfiWatchPartySnapshot, AniwatchFfiError> {
        let invite = aniwatch_types::WatchPartyInvite::try_from(invite)?;
        let req = aniwatch_types::JoinWatchPartyRequest {
            invite,
            nickname: smol_str::SmolStr::from(nickname),
        };
        let core = self.core.clone();
        let snap = self
            .rt()?
            .spawn(async move { core.join_watch_party(req).await })
            .await
            .map_err(|e| AniwatchFfiError::Internal { msg: e.to_string() })??;
        Ok((&snap).into())
    }

    pub fn leave_watch_party(&self) {
        self.core.leave_watch_party();
    }

    pub fn set_watch_party_control_mode(
        &self,
        mode: FfiPartyControlMode,
    ) -> Result<(), AniwatchFfiError> {
        Ok(self.core.set_watch_party_control_mode(mode.into())?)
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn send_watch_party_chat(&self, text: String) -> Result<(), AniwatchFfiError> {
        Ok(self.core.send_watch_party_chat(&text)?)
    }

    pub fn watch_party_action(
        &self,
        action: FfiPartyPlaybackAction,
    ) -> Result<(), AniwatchFfiError> {
        let mapped = aniwatch_types::PartyPlaybackAction::try_from(action)?;
        Ok(self.core.watch_party_action(mapped)?)
    }

    pub fn watch_party_buffering(&self, buffering: bool) {
        self.core.watch_party_buffering(buffering);
    }
}

fn map_image_target(t: &FfiImageTarget) -> Option<ImageTarget> {
    let media_id = MediaId::try_from(t.media_id).ok()?;
    Some(ImageTarget {
        media_id,
        thumb_url: t
            .thumb_url
            .as_deref()
            .and_then(|u| SafeImageUrl::try_from(u).ok()),
        cover_url: t
            .cover_url
            .as_deref()
            .and_then(|u| SafeImageUrl::try_from(u).ok()),
        banner_url: t
            .banner_url
            .as_deref()
            .and_then(|u| SafeImageUrl::try_from(u).ok()),
    })
}

fn map_core_event(ev: CoreEvent) -> Option<FfiEvent> {
    let mapped = match ev {
        CoreEvent::HomeUpdated(snap) => FfiEvent::HomeUpdated {
            snapshot: snap.as_ref().into(),
        },
        CoreEvent::MediaLoaded(detail) => FfiEvent::MediaLoaded {
            detail: detail.as_ref().into(),
        },
        CoreEvent::SearchLoaded(res) => FfiEvent::SearchLoaded {
            results: res.as_ref().into(),
        },
        CoreEvent::CollectionUpdated(table) => FfiEvent::CollectionUpdated {
            items: collection_from_soa(&table),
        },
        CoreEvent::AiringLoaded(table) => FfiEvent::AiringLoaded {
            entries: crate::types::airing_from_soa(&table),
        },
        CoreEvent::ImageReady { key, path } => FfiEvent::ImageReady {
            media_id: key.id.get(),
            variant: key.variant.into(),
            path: path.into_string(),
        },
        CoreEvent::CacheCleared(stats) => FfiEvent::CacheCleared {
            stats: stats.into(),
        },
        CoreEvent::SettingsUpdated(settings) => FfiEvent::SettingsUpdated {
            settings: (*settings).into(),
        },
        CoreEvent::NetHealthChanged(health) => FfiEvent::NetHealthChanged {
            health: health.into(),
        },
        CoreEvent::VideoSourcesLoaded {
            media_id,
            translations,
            episodes,
        } => FfiEvent::VideoSourcesLoaded {
            media_id: media_id.get(),
            translations: translations.iter().map(Into::into).collect(),
            episodes: episodes_from_soa(&episodes),
        },
        CoreEvent::StreamResolved {
            media_id,
            episode,
            stream,
        } => FfiEvent::StreamResolved {
            media_id: media_id.get(),
            episode: episode.get(),
            stream: stream.as_ref().into(),
        },
        CoreEvent::ThemesLoaded { media_id, themes } => FfiEvent::ThemesLoaded {
            media_id: media_id.get(),
            themes: themes.as_ref().into(),
        },
        CoreEvent::HomeFeedPageLoaded(page) => FfiEvent::HomeFeedPageLoaded {
            page: page.as_ref().into(),
        },
        CoreEvent::SpotlightLoaded(detail) => FfiEvent::SpotlightLoaded {
            detail: detail.as_ref().into(),
        },
        CoreEvent::DownloadsUpdated(items) => FfiEvent::DownloadsUpdated {
            items: items.iter().map(Into::into).collect(),
        },
        CoreEvent::CommentsLoaded(page) => FfiEvent::CommentsLoaded {
            media_id: page.media_id.get(),
            page: page.as_ref().into(),
        },
        CoreEvent::CommentsFailed { media_id, message } => FfiEvent::CommentsFailed {
            media_id: media_id.get(),
            message: message.to_string(),
        },
        CoreEvent::ProxyDiagnostics(diag) => FfiEvent::ProxyDiagnostics {
            probes: probes_from_diagnostics(&diag),
        },
        CoreEvent::AuthStatusChanged(status) => FfiEvent::AuthStatusChanged {
            status: status.as_ref().into(),
        },
        CoreEvent::AccountSynced(summary) => FfiEvent::AccountSynced {
            summary: (*summary).into(),
        },
        CoreEvent::DatasetSynced {
            titles_count,
            pairs_count,
        } => FfiEvent::DatasetSynced {
            titles_count,
            pairs_count,
        },
        CoreEvent::WatchHistoryLoaded(entries) => FfiEvent::WatchHistoryLoaded {
            entries: entries.iter().map(Into::into).collect(),
        },
        CoreEvent::SharedCollectionLoaded(snapshot) => FfiEvent::SharedCollectionLoaded {
            snapshot: snapshot.as_ref().into(),
        },
        CoreEvent::SkipTimesLoaded {
            media_id,
            episode,
            skips,
        } => FfiEvent::SkipTimesLoaded {
            media_id: media_id.get(),
            episode: episode.get(),
            skips: skips.as_ref().into(),
        },
        CoreEvent::EpisodeFlagsLoaded { media_id, flags } => FfiEvent::EpisodeFlagsLoaded {
            media_id: media_id.get(),
            flags: flags
                .iter()
                .map(|f| FfiEpisodeFlags {
                    episode: f.episode,
                    filler: f.filler,
                    recap: f.recap,
                })
                .collect(),
        },
        CoreEvent::RecommendationsLoaded(table) => FfiEvent::RecommendationsLoaded {
            cards: crate::types::cards_from_soa(&table),
        },
        CoreEvent::LibraryInsightsLoaded(insights) => FfiEvent::LibraryInsightsLoaded {
            insights: insights.as_ref().into(),
        },
        CoreEvent::PendingSyncCountChanged(count) => FfiEvent::PendingSyncCountChanged { count },
        CoreEvent::WifiSyncStatusChanged(snap) => FfiEvent::WifiSyncStatusChanged {
            snapshot: snap.as_ref().into(),
        },
        CoreEvent::WifiSyncCompleted(summary) => FfiEvent::WifiSyncCompleted {
            summary: summary.as_ref().into(),
        },
        CoreEvent::WatchPartyUpdated(snap) => FfiEvent::WatchPartyUpdated {
            snapshot: snap.as_ref().into(),
        },
        CoreEvent::WatchPartyPlaybackSync(dir) => FfiEvent::WatchPartyPlaybackSync {
            directive: dir.as_ref().into(),
        },
        CoreEvent::Error(msg) => FfiEvent::Error {
            message: msg.to_string(),
        },
    };
    Some(mapped)
}
