use std::sync::Arc;

use aniwatch_net::{
    is_hls_playlist_url, resolve_aniliberty_stream, AnilibertyRelease, HlsProxy, HlsProxySession,
    KodikTranslationData, NetError, ANILIBERTY_TRANSLATION_ID,
};
use aniwatch_store::StoredMediaTranslation;
use aniwatch_types::soa::EpisodeTable;
use aniwatch_types::video::{
    ResolvedStream, TranslationOption, VideoQuality, VideoSourceKind, WatchPosition,
};
use aniwatch_types::{EpisodeNumber, EpisodeSkipTimes, MalId, MediaId, SafeImageUrl, SkipSegment};
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::CoreEvent;

use super::{
    now_unix_ms, CoreHandle, StandbyHlsEntry, StreamCacheKey, VideoSourcesState,
    MAX_CACHED_STREAMS, STREAM_TTL_MS, VIDEO_SOURCES_TTL_MS,
};

const VIDEO_SOURCES_SWR_TTL_SECS: u64 = 1800;
const MAX_STANDBY_HLS: usize = 2;
const STANDBY_HLS_TTL_MS: u64 = 180_000;

#[derive(Clone, Serialize, Deserialize)]
struct PersistedVideoSources {
    aniliberty: Option<AnilibertyRelease>,
    kodik: Vec<KodikTranslationData>,
}

fn video_sources_swr_key(media_id: MediaId) -> String {
    format!("video_sources:v1:{}", media_id.get())
}

impl CoreHandle {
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

    pub(super) async fn load_video_sources_inner(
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
                .filter(|s| s.complete && now_ms.saturating_sub(s.fetched_at_ms) < VIDEO_SOURCES_TTL_MS)
                .cloned()
        };

        if let Some(state) = cached_state {
            if emit_events {
                let db = Arc::clone(&self.0.db);
                let (positions, saved_pref) = tokio::task::spawn_blocking(move || {
                    let positions = db.list_watch_positions(media_id)?;
                    let saved_pref = db.get_media_translation(media_id)?;
                    Ok::<_, aniwatch_store::StoreError>((positions, saved_pref))
                })
                .await??;
                let pref_ref = saved_pref
                    .as_ref()
                    .map(|p| (p.source, p.translation_id.as_str()));
                let (translations, mut episodes) = build_sources_snapshot(&state, pref_ref);
                merge_watch_positions(&mut episodes, &positions);
                self.0.emit(CoreEvent::VideoSourcesLoaded {
                    media_id,
                    translations,
                    episodes: Arc::new(episodes),
                });
            }
            return Ok(());
        }

        let db = Arc::clone(&self.0.db);
        let title_owned = title.to_owned();
        let swr_key = video_sources_swr_key(media_id);
        let (resolved_mal, ru_title, positions, saved_pref, swr_hit) =
            tokio::task::spawn_blocking(move || {
                let resolved_mal = match mal_id {
                    Some(m) => Some(m),
                    None => db.lookup_mal_id(media_id)?,
                };
                let ru_title = db.lookup_russian_title_by_anilist(media_id)?;
                let positions = db.list_watch_positions(media_id)?;
                let saved_pref = db.get_media_translation(media_id)?;
                let swr_hit = db
                    .swr_get::<PersistedVideoSources>(&swr_key, now_ms)?
                    .into_hit();
                Ok::<_, aniwatch_store::StoreError>((
                    resolved_mal,
                    ru_title,
                    positions,
                    saved_pref,
                    swr_hit,
                ))
            })
            .await??;

        if let Some((persisted, stale)) = swr_hit {
            if persisted.aniliberty.is_some() || !persisted.kodik.is_empty() {
                let state = VideoSourcesState {
                    aniliberty: persisted.aniliberty,
                    kodik: persisted.kodik,
                    fetched_at_ms: now_ms,
                    complete: true,
                };
                insert_video_source_bounded(&self.0.video_sources, media_id, state.clone());
                if emit_events {
                    let pref_ref = saved_pref
                        .as_ref()
                        .map(|p| (p.source, p.translation_id.as_str()));
                    let (translations, mut episodes) = build_sources_snapshot(&state, pref_ref);
                    merge_watch_positions(&mut episodes, &positions);
                    self.0.emit(CoreEvent::VideoSourcesLoaded {
                        media_id,
                        translations,
                        episodes: Arc::new(episodes),
                    });
                }
                if stale {
                    let bg = self.clone();
                    let bg_title = title_owned.clone();
                    tokio::spawn(async move {
                        let cancel = CancellationToken::new();
                        let _ = bg
                            .fetch_video_sources_network(
                                media_id,
                                resolved_mal,
                                ru_title,
                                bg_title,
                                positions,
                                saved_pref,
                                emit_events,
                                &cancel,
                            )
                            .await;
                    });
                }
                return Ok(());
            }
        }

        self.fetch_video_sources_network(
            media_id,
            resolved_mal,
            ru_title,
            title_owned,
            positions,
            saved_pref,
            emit_events,
            cancel,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_video_sources_network(
        &self,
        media_id: MediaId,
        resolved_mal: Option<MalId>,
        ru_title: Option<SmolStr>,
        title_owned: String,
        positions: Vec<WatchPosition>,
        saved_pref: Option<StoredMediaTranslation>,
        emit_events: bool,
        cancel: &CancellationToken,
    ) -> Result<(), CoreError> {
        let flight_res = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(CoreError::Cancelled),
            res = self.0.video_sources_flight.execute(media_id, async {
                let flight_cancel = CancellationToken::new();
                let clients = self.0.clients();
                let search_title = ru_title.as_deref().unwrap_or(&title_owned);
                let alib_fut = clients.aniliberty.search_releases(search_title, &flight_cancel);
                let kodik_fut = clients
                    .kodik
                    .search_by_mal_or_title(resolved_mal, &title_owned, &flight_cancel);

                tokio::pin!(alib_fut);
                tokio::pin!(kodik_fut);

                let aniliberty: Option<AnilibertyRelease>;
                let kodik: Vec<KodikTranslationData>;
                let mut emitted_first = false;

                tokio::select! {
                    alib_res = &mut alib_fut => {
                        aniliberty = first_non_empty_aniliberty(alib_res);
                        if aniliberty.is_some() {
                            let partial = VideoSourcesState {
                                aniliberty: aniliberty.clone(),
                                kodik: Vec::new(),
                                fetched_at_ms: now_unix_ms(),
                                complete: false,
                            };
                            insert_video_source_bounded(&self.0.video_sources, media_id, partial.clone());
                            if emit_events {
                                let pref_ref = saved_pref
                                    .as_ref()
                                    .map(|p| (p.source, p.translation_id.as_str()));
                                let (translations, mut episodes) =
                                    build_sources_snapshot(&partial, pref_ref);
                                merge_watch_positions(&mut episodes, &positions);
                                self.0.emit(CoreEvent::VideoSourcesLoaded {
                                    media_id,
                                    translations,
                                    episodes: Arc::new(episodes),
                                });
                                emitted_first = true;
                            }
                        }
                        let kodik_res = kodik_fut.await;
                        kodik = filter_non_empty_kodik(kodik_res);
                    }
                    kodik_res = &mut kodik_fut => {
                        kodik = filter_non_empty_kodik(kodik_res);
                        if !kodik.is_empty() {
                            let partial = VideoSourcesState {
                                aniliberty: None,
                                kodik: kodik.clone(),
                                fetched_at_ms: now_unix_ms(),
                                complete: false,
                            };
                            insert_video_source_bounded(&self.0.video_sources, media_id, partial.clone());
                            if emit_events {
                                let pref_ref = saved_pref
                                    .as_ref()
                                    .map(|p| (p.source, p.translation_id.as_str()));
                                let (translations, mut episodes) =
                                    build_sources_snapshot(&partial, pref_ref);
                                merge_watch_positions(&mut episodes, &positions);
                                self.0.emit(CoreEvent::VideoSourcesLoaded {
                                    media_id,
                                    translations,
                                    episodes: Arc::new(episodes),
                                });
                                emitted_first = true;
                            }
                        }
                        let alib_res = alib_fut.await;
                        aniliberty = first_non_empty_aniliberty(alib_res);
                    }
                }

                let fetched_ms = now_unix_ms();
                let final_state = VideoSourcesState {
                    aniliberty,
                    kodik,
                    fetched_at_ms: fetched_ms,
                    complete: true,
                };
                if final_state.aniliberty.is_some() || !final_state.kodik.is_empty() {
                    insert_video_source_bounded(&self.0.video_sources, media_id, final_state.clone());
                    let db = Arc::clone(&self.0.db);
                    let swr_key = video_sources_swr_key(media_id);
                    let to_store = PersistedVideoSources {
                        aniliberty: final_state.aniliberty.clone(),
                        kodik: final_state.kodik.clone(),
                    };
                    let _ = tokio::task::spawn_blocking(move || {
                        db.swr_set(&swr_key, &to_store, fetched_ms, VIDEO_SOURCES_SWR_TTL_SECS, None)
                    })
                    .await;
                } else {
                    self.0.video_sources.lock().remove(&media_id);
                }

                if emit_events
                    && (!emitted_first
                        || !final_state.kodik.is_empty()
                        || final_state.aniliberty.is_some())
                {
                    let db = Arc::clone(&self.0.db);
                    let latest_pref = tokio::task::spawn_blocking(move || {
                        db.get_media_translation(media_id)
                    })
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten()
                    .or(saved_pref);
                    let pref_ref = latest_pref
                        .as_ref()
                        .map(|p| (p.source, p.translation_id.as_str()));
                    let (translations, mut episodes) =
                        build_sources_snapshot(&final_state, pref_ref);
                    merge_watch_positions(&mut episodes, &positions);
                    self.0.emit(CoreEvent::VideoSourcesLoaded {
                        media_id,
                        translations,
                        episodes: Arc::new(episodes),
                    });
                }

                Ok(())
            }) => res,
        };

        flight_res.map_err(CoreError::from)
    }

    /// Switches active translation from the cached video sources and re-emits `VideoSourcesLoaded`.
    pub fn select_translation(
        &self,
        media_id: MediaId,
        source: VideoSourceKind,
        translation_id: &str,
    ) -> Result<(), CoreError> {
        let pref = StoredMediaTranslation {
            source,
            translation_id: SmolStr::from(translation_id),
        };
        self.0
            .db
            .set_media_translation(media_id, &pref, now_unix_ms())?;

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
            episodes: Arc::new(episodes),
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
    pub(super) async fn resolve_stream_inner(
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

        let (mut lookup, is_complete) =
            self.lookup_cached_stream(media_id, source, translation_id, episode, quality);
        let missing = matches!(lookup, StreamLookup::Aniliberty(None) | StreamLookup::KodikUrl(None));
        if missing && !is_complete {
            let db = Arc::clone(&self.0.db);
            let (mal_id, title) = tokio::task::spawn_blocking(move || {
                if let Some(detail) = db.get_media_detail(media_id)? {
                    let mal = match detail.card.mal_id {
                        Some(m) => Some(m),
                        None => db.lookup_mal_id(media_id)?,
                    };
                    return Ok::<_, aniwatch_store::StoreError>((mal, detail.card.title.to_string()));
                }
                let mal = db.lookup_mal_id(media_id)?;
                Ok((mal, String::new()))
            })
            .await??;

            if mal_id.is_some() || !title.is_empty() {
                let _ = self
                    .load_video_sources_inner(media_id, mal_id, &title, false, cancel)
                    .await;
                (lookup, _) =
                    self.lookup_cached_stream(media_id, source, translation_id, episode, quality);
            }
        }

        let stream = match lookup {
            StreamLookup::Aniliberty(Some(stream)) => stream,
            StreamLookup::Aniliberty(None) => {
                self.log_missing_stream_link(media_id, source, translation_id, episode);
                return Err(CoreError::Net(NetError::Decode(SmolStr::new_static(
                    "aniliberty stream not found for episode",
                ))));
            }
            StreamLookup::KodikUrl(Some(page_url)) => {
                let flight_res = tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(CoreError::Cancelled),
                    res = self.0.stream_resolve_flight.execute(cache_key.clone(), async {
                        let flight_cancel = CancellationToken::new();
                        let clients = self.0.clients();
                        clients
                            .kodik
                            .resolve_stream(&page_url, quality, &flight_cancel)
                            .await
                    }) => res,
                };
                flight_res.map_err(CoreError::from)?
            }
            StreamLookup::KodikUrl(None) => {
                self.log_missing_stream_link(media_id, source, translation_id, episode);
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

    fn lookup_cached_stream(
        &self,
        media_id: MediaId,
        source: VideoSourceKind,
        translation_id: &str,
        episode: EpisodeNumber,
        quality: VideoQuality,
    ) -> (StreamLookup, bool) {
        let cache = self.0.video_sources.lock();
        let state = cache.get(&media_id);
        let is_complete = state.is_some_and(|s| s.complete);
        let lookup = match source {
            VideoSourceKind::Aniliberty => {
                let stream = state
                    .and_then(|s| s.aniliberty.as_ref())
                    .and_then(|rel| resolve_aniliberty_stream(&rel.episodes, episode.get(), quality));
                StreamLookup::Aniliberty(stream)
            }
            VideoSourceKind::Kodik => {
                let link = state.and_then(|s| {
                    s.kodik
                        .iter()
                        .filter(|k| k.option.id.as_str() == translation_id)
                        .find_map(|k| {
                            k.episode_links
                                .iter()
                                .find(|(num, _)| *num == episode.get())
                                .map(|(_, l)| l.clone())
                        })
                });
                StreamLookup::KodikUrl(link)
            }
        };
        (lookup, is_complete)
    }

    fn log_missing_stream_link(
        &self,
        media_id: MediaId,
        source: VideoSourceKind,
        translation_id: &str,
        episode: EpisodeNumber,
    ) {
        let cached_ids: Vec<SmolStr> = {
            let cache = self.0.video_sources.lock();
            cache
                .get(&media_id)
                .map(|s| {
                    let mut ids = Vec::new();
                    if s.aniliberty.is_some() {
                        ids.push(SmolStr::new_static(ANILIBERTY_TRANSLATION_ID));
                    }
                    ids.extend(s.kodik.iter().map(|k| k.option.id.clone()));
                    ids
                })
                .unwrap_or_default()
        };
        tracing::warn!(
            media_id = media_id.get(),
            ?source,
            translation_id,
            episode = episode.get(),
            ?cached_ids,
            "video stream link not found in cached sources"
        );
    }

    /// Resolves a playable stream URL silently and pre-warms a standby local `HlsProxySession`
    /// so playback starts immediately when the user clicks Play or advances to the next episode.
    pub async fn prefetch_stream(
        &self,
        media_id: MediaId,
        source: VideoSourceKind,
        translation_id: &str,
        episode: EpisodeNumber,
        quality: VideoQuality,
        resume_sec: u32,
    ) -> Result<(), CoreError> {
        let cancel = CancellationToken::new();
        let stream = self
            .resolve_stream_inner(
                media_id,
                source,
                translation_id,
                episode,
                quality,
                false,
                &cancel,
            )
            .await?;
        if is_hls_playlist_url(stream.url.as_str()) {
            let now_ms = now_unix_ms();
            let already_warm = {
                let mut standby = self.0.standby_hls.lock();
                standby.retain(|e| now_ms.saturating_sub(e.created_at_ms) < STANDBY_HLS_TTL_MS);
                standby.iter().any(|e| {
                    e.url.as_ref() == stream.url.as_str()
                        && e.referer.as_deref() == stream.referer.as_deref()
                        && e.resume_sec == resume_sec
                })
            };
            if !already_warm {
                if let Some(session) = self.create_hls_proxy_session(
                    &stream.url,
                    stream.referer.as_deref(),
                    resume_sec,
                ) {
                    let mut standby = self.0.standby_hls.lock();
                    standby.retain(|e| now_ms.saturating_sub(e.created_at_ms) < STANDBY_HLS_TTL_MS);
                    while standby.len() >= MAX_STANDBY_HLS {
                        standby.remove(0);
                    }
                    standby.push(StandbyHlsEntry {
                        url: stream.url.as_str().into(),
                        referer: stream.referer.clone(),
                        resume_sec,
                        created_at_ms: now_ms,
                        session,
                    });
                }
            }
        }
        Ok(())
    }

    /// Starts a local loopback HTTP/2 HLS accelerator session for `.m3u8` streams and
    /// immediately begins warming the playlist and initial/resume segment in the background.
    /// Reuses a matching pre-warmed standby session when available.
    #[must_use]
    pub fn start_hls_proxy_session(
        &self,
        url: &SafeImageUrl,
        referer: Option<&str>,
        resume_sec: u32,
    ) -> Option<HlsProxySession> {
        if !is_hls_playlist_url(url.as_str()) {
            return None;
        }
        let now_ms = now_unix_ms();
        {
            let mut standby = self.0.standby_hls.lock();
            standby.retain(|e| now_ms.saturating_sub(e.created_at_ms) < STANDBY_HLS_TTL_MS);
            if let Some(idx) = standby.iter().position(|e| {
                e.url.as_ref() == url.as_str()
                    && e.referer.as_deref() == referer
                    && e.resume_sec == resume_sec
            }) {
                return Some(standby.remove(idx).session);
            }
        }
        self.create_hls_proxy_session(url, referer, resume_sec)
    }

    fn create_hls_proxy_session(
        &self,
        url: &SafeImageUrl,
        referer: Option<&str>,
        resume_sec: u32,
    ) -> Option<HlsProxySession> {
        let rt = self.0.runtime_handle()?;
        let proxy = {
            let mut guard = self.0.hls_proxy.lock();
            if let Some(existing) = guard.as_ref() {
                Arc::clone(existing)
            } else {
                match HlsProxy::bind(&rt) {
                    Ok(bound) => {
                        *guard = Some(Arc::clone(&bound));
                        bound
                    }
                    Err(err) => {
                        tracing::warn!(%err, "failed to bind local HLS proxy, falling back to direct URL");
                        return None;
                    }
                }
            }
        };
        let net = Arc::clone(&self.0.clients().net);
        match proxy.start_session(&rt, &net, url, referer, resume_sec) {
            Ok(session) => Some(session),
            Err(err) => {
                tracing::warn!(%err, "failed to start HLS proxy session, falling back to direct URL");
                None
            }
        }
    }
}

enum StreamLookup {
    Aniliberty(Option<ResolvedStream>),
    KodikUrl(Option<Box<str>>),
}

const MAX_CACHED_VIDEO_SOURCES: usize = 64;

fn insert_video_source_bounded(
    cache_mu: &parking_lot::Mutex<std::collections::HashMap<MediaId, VideoSourcesState>>,
    media_id: MediaId,
    state: VideoSourcesState,
) {
    let mut cache = cache_mu.lock();
    if cache.len() >= MAX_CACHED_VIDEO_SOURCES && !cache.contains_key(&media_id) {
        if let Some(oldest_key) = cache
            .iter()
            .min_by_key(|(_, v)| v.fetched_at_ms)
            .map(|(k, _)| *k)
        {
            cache.remove(&oldest_key);
        }
    }
    cache.insert(media_id, state);
}

fn first_non_empty_aniliberty(
    res: Result<Vec<AnilibertyRelease>, NetError>,
) -> Option<AnilibertyRelease> {
    match res {
        Ok(list) => list.into_iter().find(|rel| !rel.episodes.is_empty()),
        Err(err) => {
            tracing::debug!(%err, "aniliberty search returned error");
            None
        }
    }
}

fn filter_non_empty_kodik(
    res: Result<Vec<KodikTranslationData>, NetError>,
) -> Vec<KodikTranslationData> {
    match res {
        Ok(list) => list
            .into_iter()
            .filter(|k| !k.episodes.is_empty() && k.option.episodes_count > 0)
            .collect(),
        Err(err) => {
            tracing::debug!(%err, "kodik search returned error");
            Vec::new()
        }
    }
}

fn build_sources_snapshot(
    state: &VideoSourcesState,
    selected: Option<(VideoSourceKind, &str)>,
) -> (Box<[TranslationOption]>, EpisodeTable) {
    let mut translations = Vec::new();
    let mut selected_ep: Option<&EpisodeTable> = None;
    let mut fallback_ep: Option<&EpisodeTable> = None;

    if let Some(ref rel) = state.aniliberty {
        if !rel.episodes.is_empty() {
            translations.push(rel.to_translation_option());
            if fallback_ep.is_none() {
                fallback_ep = Some(&rel.episodes);
            }
            let is_selected = selected.is_some_and(|(src, id)| {
                src == VideoSourceKind::Aniliberty && id == ANILIBERTY_TRANSLATION_ID
            });
            if is_selected && selected_ep.is_none() {
                selected_ep = Some(&rel.episodes);
            }
        }
    }

    for k in &state.kodik {
        if k.episodes.is_empty() || k.option.episodes_count == 0 {
            continue;
        }
        translations.push(k.option.clone());
        if fallback_ep.is_none() {
            fallback_ep = Some(&k.episodes);
        }
        let is_selected = selected
            .is_some_and(|(src, id)| src == VideoSourceKind::Kodik && k.option.id.as_str() == id);
        if is_selected && selected_ep.is_none() {
            selected_ep = Some(&k.episodes);
        }
    }

    let active_episodes = selected_ep.or(fallback_ep).cloned().unwrap_or_default();
    (translations.into_boxed_slice(), active_episodes)
}

/// Target episode and CTA label mode for the primary watch button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContinueEpisodeTarget {
    pub episode: u16,
    pub is_continue: bool,
}

/// Resolves which episode should launch when pressing the primary watch button and whether
/// that button should show `"Продолжить просмотр"` (`is_continue == true`) instead of `"Смотреть"`.
#[must_use]
pub fn resolve_continue_episode(
    episodes: &EpisodeTable,
    collection_progress: u16,
) -> Option<ContinueEpisodeTarget> {
    if episodes.is_empty() {
        return None;
    }

    let max_watched_ep = episodes
        .numbers
        .iter()
        .enumerate()
        .filter(|(i, _)| episodes.watched.get(*i).copied().unwrap_or(false))
        .map(|(_, &num)| num)
        .max()
        .unwrap_or(0)
        .max(collection_progress);

    let mut first_in_progress: Option<u16> = None;
    let mut next_in_progress: Option<u16> = None;
    let mut next_unwatched: Option<u16> = None;

    for (i, &num) in episodes.numbers.iter().enumerate() {
        let pos = episodes.position_sec.get(i).copied().unwrap_or(0);
        let watched = episodes.watched.get(i).copied().unwrap_or(false);
        if pos > 0 && !watched {
            if first_in_progress.is_none() {
                first_in_progress = Some(num);
            }
            if num > max_watched_ep && next_in_progress.is_none() {
                next_in_progress = Some(num);
            }
        }
        if max_watched_ep > 0 && !watched && num > max_watched_ep && next_unwatched.is_none() {
            next_unwatched = Some(num);
        }
    }

    if let Some(episode) = next_in_progress.or(first_in_progress).or(next_unwatched) {
        return Some(ContinueEpisodeTarget {
            episode,
            is_continue: true,
        });
    }

    episodes
        .numbers
        .first()
        .copied()
        .map(|episode| ContinueEpisodeTarget {
            episode,
            is_continue: false,
        })
}

pub(super) fn episode_watched(position_sec: u32, duration_sec: u32) -> bool {
    duration_sec > 60 && u64::from(position_sec) * 100 >= u64::from(duration_sec) * 85
}

#[doc(hidden)]
pub fn merge_watch_positions(episodes: &mut EpisodeTable, positions: &[WatchPosition]) {
    if episodes.is_empty() || positions.is_empty() {
        return;
    }
    let pos_map: std::collections::HashMap<u16, (u32, u32)> = positions
        .iter()
        .map(|p| (p.episode.get(), (p.position_sec, p.duration_sec)))
        .collect();
    for (idx, &ep_num) in episodes.numbers.iter().enumerate() {
        if let Some(&(position_sec, duration_sec)) = pos_map.get(&ep_num) {
            episodes.position_sec[idx] = position_sec;
            episodes.duration_sec[idx] = duration_sec;
            episodes.watched[idx] = episode_watched(position_sec, duration_sec);
        }
    }
}

const ANIMETHEMES_TTL_SECS: u64 = 7 * 86_400;
const ANISKIP_TTL_SECS: u64 = 7 * 86_400;
const ANISKIP_EMPTY_TTL_SECS: u64 = 86_400;

impl CoreHandle {
    /// Loads OP/ED skip timecodes for `(media_id, episode)`, preferring cached AniLiberty
    /// timecodes and enriching missing opening/ending markers from AniSkip v2 (cached in SQLite).
    pub async fn load_skip_times(
        &self,
        media_id: MediaId,
        mal_id: Option<MalId>,
        episode: EpisodeNumber,
    ) -> Result<EpisodeSkipTimes, CoreError> {
        let alib_skips = {
            let cache = self.0.video_sources.lock();
            cache
                .get(&media_id)
                .and_then(|s| s.aniliberty.as_ref())
                .map(|rel| {
                    let opening = rel
                        .episodes
                        .find_by_number(episode.get())
                        .and_then(|idx| rel.episodes.get(idx))
                        .and_then(|ep| {
                            SkipSegment::new(ep.opening_start_sec?, ep.opening_end_sec?)
                        });
                    let ending = rel.ending_for_episode(episode.get());
                    EpisodeSkipTimes { opening, ending }
                })
                .unwrap_or_default()
        };

        if alib_skips.opening.is_some() && alib_skips.ending.is_some() {
            self.0.emit(CoreEvent::SkipTimesLoaded {
                media_id,
                episode,
                skips: Box::new(alib_skips),
            });
            return Ok(alib_skips);
        }

        let db = Arc::clone(&self.0.db);
        let resolved_mal = match mal_id {
            Some(m) => Some(m),
            None => tokio::task::spawn_blocking(move || db.lookup_mal_id(media_id)).await??,
        };
        let Some(mal) = resolved_mal else {
            if alib_skips.opening.is_some() || alib_skips.ending.is_some() {
                self.0.emit(CoreEvent::SkipTimesLoaded {
                    media_id,
                    episode,
                    skips: Box::new(alib_skips),
                });
            }
            return Ok(alib_skips);
        };

        let key = format!("aniskip:mal:{}:ep:{}:v1", mal.get(), episode.get());
        let now_ms = now_unix_ms();
        let db = Arc::clone(&self.0.db);
        let key_clone = key.clone();
        let lookup = tokio::task::spawn_blocking(move || {
            db.swr_get::<EpisodeSkipTimes>(&key_clone, now_ms)
        })
        .await??;

        let merge = |fallback: EpisodeSkipTimes| EpisodeSkipTimes {
            opening: alib_skips.opening.or(fallback.opening),
            ending: alib_skips.ending.or(fallback.ending),
        };

        if let Some((cached, stale)) = lookup.into_hit() {
            let merged = merge(cached);
            self.0.emit(CoreEvent::SkipTimesLoaded {
                media_id,
                episode,
                skips: Box::new(merged),
            });
            if stale {
                let bg = self.clone();
                tokio::spawn(async move {
                    let cancel = CancellationToken::new();
                    if let Ok(fresh) = bg.0.clients().aniskip.fetch_skip_times(mal, episode, &cancel).await {
                        let ttl = if fresh.opening.is_some() || fresh.ending.is_some() {
                            ANISKIP_TTL_SECS
                        } else {
                            ANISKIP_EMPTY_TTL_SECS
                        };
                        let db = Arc::clone(&bg.0.db);
                        let _ = tokio::task::spawn_blocking(move || {
                            db.swr_set(&key, &fresh, now_unix_ms(), ttl, None)
                        })
                        .await;
                        let merged_fresh = EpisodeSkipTimes {
                            opening: alib_skips.opening.or(fresh.opening),
                            ending: alib_skips.ending.or(fresh.ending),
                        };
                        bg.0.emit(CoreEvent::SkipTimesLoaded {
                            media_id,
                            episode,
                            skips: Box::new(merged_fresh),
                        });
                    }
                });
            }
            return Ok(merged);
        }

        let cancel = CancellationToken::new();
        let fetched = match self
            .0
            .clients()
            .aniskip
            .fetch_skip_times(mal, episode, &cancel)
            .await
        {
            Ok(s) => s,
            Err(err) => {
                tracing::debug!(mal_id = mal.get(), episode = episode.get(), %err, "aniskip fetch failed");
                if alib_skips.opening.is_some() || alib_skips.ending.is_some() {
                    self.0.emit(CoreEvent::SkipTimesLoaded {
                        media_id,
                        episode,
                        skips: Box::new(alib_skips),
                    });
                }
                return Ok(alib_skips);
            }
        };

        let ttl = if fetched.opening.is_some() || fetched.ending.is_some() {
            ANISKIP_TTL_SECS
        } else {
            ANISKIP_EMPTY_TTL_SECS
        };
        let db = Arc::clone(&self.0.db);
        tokio::task::spawn_blocking(move || db.swr_set(&key, &fetched, now_unix_ms(), ttl, None))
            .await??;

        let merged = merge(fetched);
        self.0.emit(CoreEvent::SkipTimesLoaded {
            media_id,
            episode,
            skips: Box::new(merged),
        });
        Ok(merged)
    }

    /// Loads OP/ED themes from AnimeThemes.moe with 7-day SQLite SWR caching.
    pub async fn load_themes(
        &self,
        media_id: MediaId,
        mal_id: MalId,
    ) -> Result<aniwatch_types::AnimeThemesList, CoreError> {
        let key = format!("animethemes:mal:{}:v1", mal_id.get());
        let now_ms = now_unix_ms();
        let db = Arc::clone(&self.0.db);
        let key_clone = key.clone();
        let lookup = tokio::task::spawn_blocking(move || {
            db.swr_get::<aniwatch_types::AnimeThemesList>(&key_clone, now_ms)
        })
        .await??;

        if let Some((themes, stale)) = lookup.into_hit() {
            self.0.emit(CoreEvent::ThemesLoaded {
                media_id,
                themes: Box::new(themes.clone()),
            });
            if stale {
                let bg = self.clone();
                tokio::spawn(async move {
                    let cancel = CancellationToken::new();
                    if let Ok(fresh) = bg.0.clients().animethemes.fetch_themes(mal_id, &cancel).await {
                        let db = Arc::clone(&bg.0.db);
                        let to_store = fresh.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            db.swr_set(&key, &to_store, now_unix_ms(), ANIMETHEMES_TTL_SECS, None)
                        })
                        .await;
                        bg.0.emit(CoreEvent::ThemesLoaded {
                            media_id,
                            themes: Box::new(fresh),
                        });
                    }
                });
            }
            return Ok(themes);
        }

        let themes = self
            .0
            .themes_flight
            .execute(media_id, async {
                let cancel = CancellationToken::new();
                let fetched = self
                    .0
                    .clients()
                    .animethemes
                    .fetch_themes(mal_id, &cancel)
                    .await?;
                let db = Arc::clone(&self.0.db);
                let to_store = fetched.clone();
                let store_key = key.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    db.swr_set(&store_key, &to_store, now_unix_ms(), ANIMETHEMES_TTL_SECS, None)
                })
                .await;
                Ok(fetched)
            })
            .await?;
        self.0.emit(CoreEvent::ThemesLoaded {
            media_id,
            themes: Box::new(themes.clone()),
        });
        Ok(themes)
    }

    /// Loads episode filler/recap flags from Jikan v4 with SQLite SWR caching (7d non-empty / 24h empty).
    pub async fn load_episode_flags(
        &self,
        media_id: MediaId,
        mal_id: Option<MalId>,
    ) -> Result<Vec<aniwatch_types::EpisodeFlags>, CoreError> {
        let mal = match mal_id {
            Some(m) => m,
            None => {
                let db = Arc::clone(&self.0.db);
                match tokio::task::spawn_blocking(move || db.lookup_mal_id(media_id)).await?? {
                    Some(m) => m,
                    None => {
                        self.0.emit(CoreEvent::EpisodeFlagsLoaded {
                            media_id,
                            flags: Box::new([]),
                        });
                        return Ok(Vec::new());
                    }
                }
            }
        };

        let key = format!("jikan:flags:mal:{}:v1", mal.get());
        let db = Arc::clone(&self.0.db);
        let key_c = key.clone();
        let cached: aniwatch_store::CacheLookup<Vec<aniwatch_types::EpisodeFlags>> =
            tokio::task::spawn_blocking(move || db.swr_get(&key_c, now_unix_ms())).await??;

        if let Some((flags, stale)) = cached.into_hit() {
            self.0.emit(CoreEvent::EpisodeFlagsLoaded {
                media_id,
                flags: flags.clone().into_boxed_slice(),
            });
            if stale {
                let bg = self.clone();
                tokio::spawn(async move {
                    let cancel = CancellationToken::new();
                    if let Ok(fresh) = bg.0.clients().jikan.fetch_episode_flags(mal, &cancel).await {
                        let ttl = if fresh.is_empty() {
                            ANISKIP_EMPTY_TTL_SECS
                        } else {
                            ANISKIP_TTL_SECS
                        };
                        let db = Arc::clone(&bg.0.db);
                        let store_copy = fresh.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            db.swr_set(&key, &store_copy, now_unix_ms(), ttl, None)
                        })
                        .await;
                        bg.0.emit(CoreEvent::EpisodeFlagsLoaded {
                            media_id,
                            flags: fresh.into_boxed_slice(),
                        });
                    }
                });
            }
            return Ok(flags);
        }

        let cancel = CancellationToken::new();
        let fetched = match self
            .0
            .clients()
            .jikan
            .fetch_episode_flags(mal, &cancel)
            .await
        {
            Ok(v) => v,
            Err(err) => {
                tracing::debug!(mal_id = mal.get(), %err, "jikan episode flags fetch failed");
                return Ok(Vec::new());
            }
        };
        let ttl = if fetched.is_empty() {
            ANISKIP_EMPTY_TTL_SECS
        } else {
            ANISKIP_TTL_SECS
        };
        let db = Arc::clone(&self.0.db);
        let to_store = fetched.clone();
        tokio::task::spawn_blocking(move || db.swr_set(&key, &to_store, now_unix_ms(), ttl, None))
            .await??;
        self.0.emit(CoreEvent::EpisodeFlagsLoaded {
            media_id,
            flags: fetched.clone().into_boxed_slice(),
        });
        Ok(fetched)
    }
}
