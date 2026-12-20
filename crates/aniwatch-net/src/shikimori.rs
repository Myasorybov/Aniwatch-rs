use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aniwatch_types::soa::{AiringTable, MediaCardTable};
use aniwatch_types::{
    CatalogSort, EpisodeNumber, MalId, MediaCard, MediaDetail, MediaFormat, MediaId, MediaSeason,
    RelatedMedia, SafeImageUrl, Score100, SearchFilter, SearchResults, ShelfKind, ShelfSnapshot,
    ShikimoriComment,
};
use bytes::Bytes;
use reqwest::StatusCode;
use serde::Deserialize;
use smallvec::SmallVec;
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::client::NetClient;
use crate::error::NetError;
use crate::scheduler::RequestLane;
use crate::util::{
    parse_iso8601_unix_secs, parse_retry_after_secs, studio_compact_key, studio_core_key,
    url_encode_component,
};

pub const SHIKIMORI_MIRRORS: [&str; 5] = [
    "shikimori.io",
    "shikimori.rip",
    "shikimori.one",
    "shikimori.net",
    "node-db559b.shikimori.app",
];
const SHIKI_PER_MIRROR_TIMEOUT: Duration = Duration::from_secs(8);
const SHIKI_PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const SHIKI_ORIGIN_COOLDOWN: Duration = Duration::from_secs(30);
const SHIKI_MAX_COOLED_ORIGINS: usize = 16;
const SHIKI_PROBE_PATH: &str = "/api/animes/1";
const MAX_SHIKI_JSON_BYTES: usize = 4 * 1024 * 1024;
const SHIKI_UA: &str = "Aniwatch-rs/0.1";

struct MirrorState {
    working_origin: Option<SmolStr>,
    failed_origins: SmallVec<[(SmolStr, Instant); 8]>,
}

impl MirrorState {
    fn new(working_origin: Option<SmolStr>) -> Self {
        Self {
            working_origin,
            failed_origins: SmallVec::new(),
        }
    }

    fn prune_expired(&mut self, now: Instant) {
        self.failed_origins.retain(|(_, until)| *until > now);
    }

    fn is_cooled(&self, origin: &str, now: Instant) -> bool {
        self.failed_origins
            .iter()
            .any(|(failed, until)| failed.as_str() == origin && *until > now)
    }

    fn cool_origin(&mut self, origin: &str, cooldown: Duration, now: Instant) {
        self.prune_expired(now);
        let until = now + cooldown;
        if let Some((_, existing_until)) = self
            .failed_origins
            .iter_mut()
            .find(|(failed, _)| failed.as_str() == origin)
        {
            if until > *existing_until {
                *existing_until = until;
            }
            return;
        }
        if self.failed_origins.len() >= SHIKI_MAX_COOLED_ORIGINS {
            if let Some((evict_idx, _)) = self
                .failed_origins
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, exp))| *exp)
            {
                self.failed_origins.swap_remove(evict_idx);
            }
        }
        self.failed_origins.push((SmolStr::from(origin), until));
    }

    fn mark_healthy(&mut self, origin: &str, update_working: bool) {
        self.failed_origins
            .retain(|(failed, _)| failed.as_str() != origin);
        if update_working && self.working_origin.as_deref() != Some(origin) {
            self.working_origin = Some(SmolStr::from(origin));
        }
    }
}

#[derive(Default)]
struct StudioCache {
    loaded: bool,
    compact: HashMap<Box<str>, NonZeroU32>,
    core: HashMap<Box<str>, NonZeroU32>,
}

impl StudioCache {
    fn insert(&mut self, name: &str, id: NonZeroU32) {
        let compact = studio_compact_key(name);
        if !compact.is_empty() {
            self.compact.entry(compact.into_boxed_str()).or_insert(id);
        }
        let core = studio_core_key(name);
        if !core.is_empty() {
            self.core.entry(core.into_boxed_str()).or_insert(id);
        }
    }

    fn find(&self, name: &str) -> Option<NonZeroU32> {
        let compact = studio_compact_key(name);
        if !compact.is_empty() {
            if let Some(&id) = self.compact.get(compact.as_str()) {
                return Some(id);
            }
        }
        let core = studio_core_key(name);
        if !core.is_empty() {
            if let Some(&id) = self.core.get(core.as_str()) {
                return Some(id);
            }
        }
        None
    }
}

/// Shikimori REST API client with parallel mirror race resolution and automatic failover.
pub struct ShikimoriClient {
    net: Arc<NetClient>,
    mirrors: Vec<Box<str>>,
    scheme: &'static str,
    mirror_state: parking_lot::RwLock<MirrorState>,
    resolve_mu: tokio::sync::Mutex<()>,
    studio_cache: parking_lot::RwLock<StudioCache>,
    studios_mu: tokio::sync::Mutex<()>,
}

impl ShikimoriClient {
    #[must_use]
    pub fn new(net: Arc<NetClient>, preferred_mirror: Option<&str>) -> Self {
        let mut mirrors: Vec<Box<str>> = SHIKIMORI_MIRRORS
            .iter()
            .map(|&m| Box::from(m))
            .collect();
        let mut seeded_origin = None;
        if let Some(pref) = preferred_mirror.and_then(normalize_mirror_host) {
            if let Some(pos) = mirrors.iter().position(|m| m.as_ref() == pref) {
                mirrors.rotate_left(pos);
            } else {
                mirrors.insert(0, Box::from(pref));
            }
            seeded_origin = Some(SmolStr::from(format!("https://{pref}")));
        }
        Self {
            net,
            mirrors,
            scheme: "https",
            mirror_state: parking_lot::RwLock::new(MirrorState::new(seeded_origin)),
            resolve_mu: tokio::sync::Mutex::new(()),
            studio_cache: parking_lot::RwLock::new(StudioCache::default()),
            studios_mu: tokio::sync::Mutex::new(()),
        }
    }

    #[must_use]
    pub fn with_base_url(net: Arc<NetClient>, base_url: &str) -> Self {
        let (scheme, host) = if let Some(rest) = base_url.strip_prefix("http://") {
            ("http", rest.trim_end_matches('/'))
        } else if let Some(rest) = base_url.strip_prefix("https://") {
            ("https", rest.trim_end_matches('/'))
        } else {
            ("https", base_url.trim_end_matches('/'))
        };
        let origin = SmolStr::from(format!("{scheme}://{host}"));
        Self {
            net,
            mirrors: vec![Box::from(host)],
            scheme,
            mirror_state: parking_lot::RwLock::new(MirrorState::new(Some(origin))),
            resolve_mu: tokio::sync::Mutex::new(()),
            studio_cache: parking_lot::RwLock::new(StudioCache::default()),
            studios_mu: tokio::sync::Mutex::new(()),
        }
    }

    #[must_use]
    pub fn with_mirrors(net: Arc<NetClient>, scheme: &'static str, mirrors: Vec<Box<str>>) -> Self {
        let mirrors = if mirrors.is_empty() {
            SHIKIMORI_MIRRORS.iter().map(|&m| Box::from(m)).collect()
        } else {
            mirrors
        };
        Self {
            net,
            mirrors,
            scheme,
            mirror_state: parking_lot::RwLock::new(MirrorState::new(None)),
            resolve_mu: tokio::sync::Mutex::new(()),
            studio_cache: parking_lot::RwLock::new(StudioCache::default()),
            studios_mu: tokio::sync::Mutex::new(()),
        }
    }

    #[must_use]
    pub fn active_mirror(&self) -> SmolStr {
        let guard = self.mirror_state.read();
        if let Some(origin) = guard.working_origin.as_deref() {
            let host = origin
                .strip_prefix("https://")
                .or_else(|| origin.strip_prefix("http://"))
                .unwrap_or(origin);
            return SmolStr::from(host);
        }
        SmolStr::from(self.mirrors[0].as_ref())
    }

    fn mirror_origin(&self, host: &str) -> SmolStr {
        SmolStr::from(format!("{}://{host}", self.scheme))
    }

    fn is_origin_cooled(&self, origin: &str, now: Instant) -> bool {
        self.mirror_state.read().is_cooled(origin, now)
    }

    fn invalidate_and_cool(&self, failed_origin: &str, cooldown: Duration) -> bool {
        if self.mirrors.len() <= 1 {
            return false;
        }
        let mut guard = self.mirror_state.write();
        guard.cool_origin(failed_origin, cooldown, Instant::now());
        if guard.working_origin.as_deref() == Some(failed_origin) {
            guard.working_origin = None;
            return true;
        }
        false
    }

    fn mark_origin_healthy(&self, origin: &str, update_working: bool) {
        self.mirror_state
            .write()
            .mark_healthy(origin, update_working);
    }

    fn set_working_origin(&self, origin: SmolStr) {
        self.mirror_state.write().working_origin = Some(origin);
    }

    async fn resolve_origin(
        &self,
        exclude_origin: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<SmolStr, NetError> {
        if exclude_origin.is_none() {
            if let Some(origin) = self.mirror_state.read().working_origin.clone() {
                return Ok(origin);
            }
        }
        if self.mirrors.len() <= 1 {
            return Ok(self.mirror_origin(&self.mirrors[0]));
        }

        let _resolve_guard = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(NetError::Cancelled),
            g = self.resolve_mu.lock() => g,
        };

        if let Some(origin) = self.mirror_state.read().working_origin.clone() {
            if exclude_origin != Some(origin.as_str()) {
                return Ok(origin);
            }
        }

        let mut candidates: Vec<SmolStr> = self
            .mirrors
            .iter()
            .map(|h| self.mirror_origin(h))
            .filter(|origin| exclude_origin != Some(origin.as_str()))
            .collect();
        if candidates.is_empty() {
            candidates = self
                .mirrors
                .iter()
                .map(|h| self.mirror_origin(h))
                .collect();
        }

        let race_cancel = CancellationToken::new();
        let mut join_set = tokio::task::JoinSet::new();
        let scheme = self.scheme;
        for origin in candidates {
            let net = Arc::clone(&self.net);
            let probe_cancel = race_cancel.clone();
            join_set.spawn(async move {
                let probe_url = format!("{origin}{SHIKI_PROBE_PATH}");
                let resp = tokio::select! {
                    biased;
                    () = probe_cancel.cancelled() => return Err(NetError::Cancelled),
                    r = net.http()
                        .get(&probe_url)
                        .timeout(SHIKI_PROBE_TIMEOUT)
                        .header(reqwest::header::USER_AGENT, SHIKI_UA)
                        .header(reqwest::header::ACCEPT, "application/json")
                        .send() => r.map_err(NetError::from)?,
                };

                let status = resp.status();
                if !status.is_success() {
                    return Err(NetError::HttpStatus {
                        status: status.as_u16(),
                        message: status.canonical_reason().unwrap_or("HTTP error").into(),
                    });
                }
                if scheme == "https" && resp.url().scheme() != "https" {
                    return Err(NetError::InvalidUrl("shikimori mirror downgraded from https"));
                }
                let is_json = resp
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|ct| ct.to_ascii_lowercase().contains("json"));
                if !is_json {
                    return Err(NetError::Decode(SmolStr::new_static(
                        "non-JSON response during mirror probe",
                    )));
                }
                let final_origin = origin_from_url(resp.url()).unwrap_or(origin);
                Ok(final_origin)
            });
        }

        let mut fallback_cooled: Option<SmolStr> = None;
        let mut fallback_excluded: Option<SmolStr> = None;
        let mut last_err: Option<NetError> = None;

        loop {
            let next = tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    race_cancel.cancel();
                    join_set.abort_all();
                    return Err(NetError::Cancelled);
                }
                res = join_set.join_next() => res,
            };

            let Some(joined) = next else {
                break;
            };
            match joined {
                Ok(Ok(resolved)) => {
                    if exclude_origin == Some(resolved.as_str()) {
                        if fallback_excluded.is_none() {
                            fallback_excluded = Some(resolved);
                        }
                        continue;
                    }
                    if self.is_origin_cooled(&resolved, Instant::now()) {
                        if fallback_cooled.is_none() {
                            fallback_cooled = Some(resolved);
                        }
                        continue;
                    }
                    race_cancel.cancel();
                    join_set.abort_all();
                    self.set_working_origin(resolved.clone());
                    tracing::info!(mirror = %resolved, "resolved fastest shikimori mirror");
                    return Ok(resolved);
                }
                Ok(Err(err)) => {
                    if !matches!(err, NetError::Cancelled) {
                        last_err = Some(err);
                    }
                }
                Err(_) => {}
            }
        }

        if let Some(fallback) = fallback_cooled {
            self.set_working_origin(fallback.clone());
            tracing::info!(
                mirror = %fallback,
                "all healthy shikimori mirrors failed, falling back to cooled mirror"
            );
            return Ok(fallback);
        }

        if let Some(fallback) = fallback_excluded {
            self.set_working_origin(fallback.clone());
            tracing::info!(
                mirror = %fallback,
                "all alternate shikimori mirrors failed, falling back to previous mirror"
            );
            return Ok(fallback);
        }

        Err(last_err.unwrap_or_else(|| {
            NetError::Transport(SmolStr::new_static("all shikimori mirrors unreachable"))
        }))
    }

    async fn fetch_from_origin(
        &self,
        origin: &str,
        path: &str,
        lane: RequestLane,
        cancel: &CancellationToken,
    ) -> Result<(SmolStr, Bytes), NetError> {
        let url = format!("{origin}{path}");
        let mut retried_stale = false;

        loop {
            let base = Instant::now();
            let send_offset_ms = AtomicU64::new(u64::MAX);
            let attempt = self
                .net
                .scheduler()
                .run(lane, cancel, || async {
                    let offset = u64::try_from(base.elapsed().as_millis()).unwrap_or(u64::MAX);
                    send_offset_ms.store(offset, Ordering::Relaxed);
                    let resp = self
                        .net
                        .http()
                        .get(&url)
                        .timeout(SHIKI_PER_MIRROR_TIMEOUT)
                        .header(reqwest::header::USER_AGENT, SHIKI_UA)
                        .header(reqwest::header::ACCEPT, "application/json")
                        .send()
                        .await?;

                    let status = resp.status();
                    if status == StatusCode::TOO_MANY_REQUESTS {
                        let retry_after_secs = parse_retry_after_secs(resp.headers(), 5);
                        return Err(NetError::RateLimited { retry_after_secs });
                    }
                    if !status.is_success() {
                        return Err(NetError::HttpStatus {
                            status: status.as_u16(),
                            message: status.canonical_reason().unwrap_or("HTTP error").into(),
                        });
                    }
                    if self.scheme == "https" && resp.url().scheme() != "https" {
                        return Err(NetError::InvalidUrl("shikimori mirror downgraded from https"));
                    }
                    let is_json = resp
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|ct| ct.to_ascii_lowercase().contains("json"));
                    if !is_json {
                        return Err(NetError::Transport(SmolStr::new_static(
                            "non-JSON response from shikimori mirror",
                        )));
                    }

                    let final_origin =
                        origin_from_url(resp.url()).unwrap_or_else(|| SmolStr::from(origin));
                    let bytes = NetClient::read_response_limited(resp, MAX_SHIKI_JSON_BYTES).await?;
                    Ok((final_origin, bytes))
                })
                .await;

            match attempt {
                Ok(res) => return Ok(res),
                Err(NetError::Cancelled) => return Err(NetError::Cancelled),
                Err(err) => {
                    let offset = send_offset_ms.load(Ordering::Relaxed);
                    let request_elapsed = if offset == u64::MAX {
                        Duration::MAX
                    } else {
                        base.elapsed().saturating_sub(Duration::from_millis(offset))
                    };
                    if !retried_stale
                        && !cancel.is_cancelled()
                        && should_retry_same_origin(&err, request_elapsed)
                    {
                        tracing::debug!(
                            mirror = origin,
                            path,
                            elapsed_ms = u64::try_from(request_elapsed.as_millis()).unwrap_or(u64::MAX),
                            %err,
                            "retrying shikimori request once on transient transport error"
                        );
                        retried_stale = true;
                        continue;
                    }
                    return Err(err);
                }
            }
        }
    }

    async fn get_json(
        &self,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<(SmolStr, Bytes), NetError> {
        self.get_json_with_lane(path, RequestLane::ApiCritical, cancel)
            .await
    }

    async fn get_json_with_lane(
        &self,
        path: &str,
        lane: RequestLane,
        cancel: &CancellationToken,
    ) -> Result<(SmolStr, Bytes), NetError> {
        let origin = self.resolve_origin(None, cancel).await?;
        match self.fetch_from_origin(&origin, path, lane, cancel).await {
            Ok((final_origin, bytes)) => {
                self.mark_origin_healthy(
                    &final_origin,
                    final_origin != origin && self.mirrors.len() > 1,
                );
                Ok((final_origin, bytes))
            }
            Err(NetError::Cancelled) => Err(NetError::Cancelled),
            Err(err) => {
                if !is_rotatable_error(&err) || self.mirrors.len() <= 1 {
                    return Err(err);
                }
                let invalidated = self.invalidate_and_cool(&origin, origin_cooldown(&err));
                if invalidated {
                    tracing::warn!(
                        mirror = %origin,
                        path,
                        %err,
                        "shikimori mirror failed, invalidating and racing mirrors"
                    );
                } else {
                    tracing::debug!(
                        mirror = %origin,
                        path,
                        %err,
                        "shikimori mirror failed (already invalidated), retrying on resolved mirror"
                    );
                }

                let next_origin = match self.resolve_origin(Some(&origin), cancel).await {
                    Ok(next) => next,
                    Err(NetError::Cancelled) => return Err(NetError::Cancelled),
                    Err(_) => return Err(err),
                };

                match self
                    .fetch_from_origin(&next_origin, path, lane, cancel)
                    .await
                {
                    Ok((final_origin, bytes)) => {
                        self.mark_origin_healthy(&final_origin, final_origin != next_origin);
                        Ok((final_origin, bytes))
                    }
                    Err(err2) => {
                        if is_rotatable_error(&err2) {
                            self.invalidate_and_cool(&next_origin, origin_cooldown(&err2));
                        }
                        Err(err2)
                    }
                }
            }
        }
    }

    /// Fetches 3 home shelves (`Сейчас выходит`, `Популярное`, `Топ по оценке`) concurrently.
    pub async fn fetch_home_shelves(
        &self,
        per_page: u8,
        censored: bool,
        cancel: &CancellationToken,
    ) -> Result<Box<[ShelfSnapshot]>, NetError> {
        let limit = per_page.clamp(1, 50);
        let fetch_limit = limit.saturating_add(16).min(50);
        let censored_flag = if censored { "true" } else { "false" };
        let p_ongoing = format!(
            "/api/animes?order=popularity&status=ongoing&kind=tv,movie,ova,ona,special&limit={fetch_limit}&censored={censored_flag}"
        );
        let p_popular = format!(
            "/api/animes?order=popularity&kind=tv,movie,ova,ona,special&score=1&limit={fetch_limit}&censored={censored_flag}"
        );
        let p_ranked = format!(
            "/api/animes?order=ranked&kind=tv,movie,ova,ona,special&score=1&limit={fetch_limit}&censored={censored_flag}"
        );

        let ((origin_a, bytes_a), (origin_b, bytes_b), (origin_c, bytes_c)) = tokio::try_join!(
            self.get_json(&p_ongoing, cancel),
            self.get_json(&p_popular, cancel),
            self.get_json(&p_ranked, cancel),
        )?;

        let max_items = usize::from(limit);
        let ongoing = decode_shiki_cards_filtered(&bytes_a, &origin_a, true, max_items)?;
        let popular = decode_shiki_cards_filtered(&bytes_b, &origin_b, true, max_items)?;
        let ranked = decode_shiki_cards_filtered(&bytes_c, &origin_c, true, max_items)?;

        Ok(vec![
            ShelfSnapshot {
                kind: ShelfKind::Airing,
                title: SmolStr::new_static("Сейчас выходит"),
                has_more: ongoing.len() >= max_items,
                cards: ongoing,
            },
            ShelfSnapshot {
                kind: ShelfKind::Trending,
                title: SmolStr::new_static("Популярное"),
                has_more: popular.len() >= max_items,
                cards: popular,
            },
            ShelfSnapshot {
                kind: ShelfKind::Top,
                title: SmolStr::new_static("Топ по оценке"),
                has_more: ranked.len() >= max_items,
                cards: ranked,
            },
        ]
        .into_boxed_slice())
    }

    async fn resolve_studio_id(
        &self,
        studio_name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<NonZeroU32>, NetError> {
        {
            let cache = self.studio_cache.read();
            if let Some(id) = cache.find(studio_name) {
                return Ok(Some(id));
            }
            if cache.loaded {
                return Ok(None);
            }
        }

        let _guard = self.studios_mu.lock().await;
        {
            let cache = self.studio_cache.read();
            if let Some(id) = cache.find(studio_name) {
                return Ok(Some(id));
            }
            if cache.loaded {
                return Ok(None);
            }
        }

        let (_, bytes) = self.get_json("/api/studios", cancel).await?;
        let entries = decode_shiki_studios(&bytes)?;
        let mut cache = self.studio_cache.write();
        for (name, filtered_name, id) in entries {
            cache.insert(&name, id);
            if let Some(filtered) = filtered_name {
                cache.insert(&filtered, id);
            }
        }
        cache.loaded = true;
        Ok(cache.find(studio_name))
    }

    /// Searches Shikimori anime catalog by query, format, studio, and genre IDs.
    pub async fn search(
        &self,
        filter: &SearchFilter,
        per_page: u8,
        censored: bool,
        cancel: &CancellationToken,
    ) -> Result<SearchResults, NetError> {
        self.search_with_lane(filter, per_page, censored, RequestLane::ApiCritical, cancel)
            .await
    }

    /// Searches Shikimori anime catalog on the background API lane (for recommendations).
    pub async fn search_background(
        &self,
        filter: &SearchFilter,
        per_page: u8,
        censored: bool,
        cancel: &CancellationToken,
    ) -> Result<SearchResults, NetError> {
        self.search_with_lane(
            filter,
            per_page,
            censored,
            RequestLane::ApiBackground,
            cancel,
        )
        .await
    }

    async fn search_with_lane(
        &self,
        filter: &SearchFilter,
        per_page: u8,
        censored: bool,
        lane: RequestLane,
        cancel: &CancellationToken,
    ) -> Result<SearchResults, NetError> {
        let limit = per_page.clamp(1, 50);
        let page = filter.page.max(1);
        let censored_flag = if censored { "true" } else { "false" };
        let mut path = format!("/api/animes?limit={limit}&page={page}&censored={censored_flag}");
        let studio_name = filter
            .studio
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let mut has_studio = false;
        if let Some(name) = studio_name {
            let Some(studio_id) = self.resolve_studio_id(name, cancel).await? else {
                return Ok(SearchResults {
                    query: filter.query.clone(),
                    cards: MediaCardTable::new(),
                    has_more: false,
                    page,
                });
            };
            path.push_str(&format!("&studio={}", studio_id.get()));
            has_studio = true;
        }
        let trimmed = filter.query.trim();
        if !trimmed.is_empty() {
            path.push_str("&search=");
            path.push_str(&url_encode_component(trimmed));
        }
        if let Some(fmt) = filter.format {
            if let Some(kind) = format_to_shiki_kind(fmt) {
                path.push_str("&kind=");
                path.push_str(kind);
            }
        } else {
            path.push_str("&kind=tv,movie,ova,ona,special");
        }
        if let Some(year) = filter.year {
            if let Some(season) = filter.season {
                let s_str = match season {
                    MediaSeason::Winter => "winter",
                    MediaSeason::Spring => "spring",
                    MediaSeason::Summer => "summer",
                    MediaSeason::Fall => "fall",
                };
                path.push_str(&format!("&season={s_str}_{year}"));
            } else {
                path.push_str(&format!("&season={year}"));
            }
        }
        let genre_ids: Vec<&'static str> = filter
            .genres
            .iter()
            .filter_map(|g| shiki_genre_id(g.as_str()))
            .collect();
        if !genre_ids.is_empty() {
            path.push_str("&genre=");
            path.push_str(&genre_ids.join(","));
        }
        let order = match filter.sort {
            CatalogSort::Popularity | CatalogSort::Trending => "popularity",
            CatalogSort::Score => "ranked",
            CatalogSort::Newest => "aired_on",
        };
        if trimmed.is_empty()
            || !genre_ids.is_empty()
            || has_studio
            || filter.sort != CatalogSort::Popularity
        {
            path.push_str("&order=");
            path.push_str(order);
        }

        let (origin, bytes) = self.get_json_with_lane(&path, lane, cancel).await?;
        let cards = decode_shiki_cards_filtered(&bytes, &origin, false, usize::from(limit))?;
        let has_more = cards.len() >= usize::from(limit);

        Ok(SearchResults {
            query: filter.query.clone(),
            cards,
            has_more,
            page,
        })
    }

    /// Fetches full media details (and best-effort related anime) by Shikimori/MAL ID.
    pub async fn fetch_media_detail(
        &self,
        mal_id: MalId,
        cancel: &CancellationToken,
    ) -> Result<MediaDetail, NetError> {
        self.fetch_media_detail_with_lane(mal_id, RequestLane::ApiCritical, cancel)
            .await
    }

    /// Fetches media details on the background API lane so enrichment never stalls video loading.
    pub async fn fetch_media_detail_background(
        &self,
        mal_id: MalId,
        cancel: &CancellationToken,
    ) -> Result<MediaDetail, NetError> {
        self.fetch_media_detail_with_lane(mal_id, RequestLane::ApiBackground, cancel)
            .await
    }

    async fn fetch_media_detail_with_lane(
        &self,
        mal_id: MalId,
        lane: RequestLane,
        cancel: &CancellationToken,
    ) -> Result<MediaDetail, NetError> {
        let path = format!("/api/animes/{}", mal_id.get());
        let (detail_res, related_res) = tokio::join!(
            self.get_json_with_lane(&path, lane, cancel),
            self.fetch_related_anime_with_lane(mal_id, lane, cancel),
        );
        let (origin, bytes) = detail_res?;
        let (mut detail, studio_ids) = decode_shiki_detail_with_studio_ids(&bytes, &origin)?;
        if !studio_ids.is_empty() {
            let mut cache = self.studio_cache.write();
            for (name, id) in studio_ids {
                cache.insert(&name, id);
            }
        }
        if let Ok(related) = related_res {
            detail.related = related;
        }
        Ok(detail)
    }

    /// Fetches direct related anime entries from `/api/animes/:id/related`.
    pub async fn fetch_related_anime(
        &self,
        mal_id: MalId,
        cancel: &CancellationToken,
    ) -> Result<Box<[RelatedMedia]>, NetError> {
        self.fetch_related_anime_with_lane(mal_id, RequestLane::ApiCritical, cancel)
            .await
    }

    async fn fetch_related_anime_with_lane(
        &self,
        mal_id: MalId,
        lane: RequestLane,
        cancel: &CancellationToken,
    ) -> Result<Box<[RelatedMedia]>, NetError> {
        let path = format!("/api/animes/{}/related", mal_id.get());
        let (origin, bytes) = self.get_json_with_lane(&path, lane, cancel).await?;
        decode_shiki_related(&bytes, &origin, mal_id)
    }

    /// Fetches franchise graph nodes from `/api/animes/:id/franchise`, ordered by BFS distance and date.
    pub async fn fetch_franchise_nodes(
        &self,
        mal_id: MalId,
        max_items: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<ShikimoriFranchiseNode>, NetError> {
        let path = format!("/api/animes/{}/franchise", mal_id.get());
        let (_, bytes) = self
            .get_json_with_lane(&path, RequestLane::ApiBackground, cancel)
            .await?;
        decode_shiki_franchise(&bytes, mal_id, max_items)
    }

    /// Fetches Shikimori anime cards for a batch of MAL IDs via `/api/animes?ids=...`.
    pub async fn fetch_cards_by_ids(
        &self,
        mal_ids: &[MalId],
        censored: bool,
        cancel: &CancellationToken,
    ) -> Result<MediaCardTable, NetError> {
        if mal_ids.is_empty() {
            return Ok(MediaCardTable::new());
        }
        let limit = mal_ids.len().clamp(1, 50);
        let ids_csv: String = mal_ids
            .iter()
            .take(limit)
            .map(|id| id.get().to_string())
            .collect::<Vec<_>>()
            .join(",");
        let censored_flag = if censored { "true" } else { "false" };
        let path = format!("/api/animes?ids={ids_csv}&limit={limit}&censored={censored_flag}");
        let (origin, bytes) = self.get_json(&path, cancel).await?;
        decode_shiki_cards_filtered(&bytes, &origin, false, limit)
    }

    /// Fetches airing calendar from `/api/calendar` into an [`AiringTable`].
    pub async fn fetch_airing_schedule(
        &self,
        censored: bool,
        cancel: &CancellationToken,
    ) -> Result<AiringTable, NetError> {
        let path = if censored {
            "/api/calendar?censored=true"
        } else {
            "/api/calendar?censored=false"
        };
        let (origin, bytes) = self.get_json(path, cancel).await?;
        decode_shiki_calendar(&bytes, &origin)
    }

    /// Fetches the discussion `topic_id` for a Shikimori anime by MAL/Shikimori ID.
    pub async fn fetch_anime_topic_id(
        &self,
        mal_id: MalId,
        cancel: &CancellationToken,
    ) -> Result<Option<u32>, NetError> {
        let path = format!("/api/animes/{}", mal_id.get());
        let bytes = match self
            .get_json_with_lane(&path, RequestLane::ApiBackground, cancel)
            .await
        {
            Ok((_, b)) => b,
            Err(NetError::HttpStatus { status: 404, .. }) => return Ok(None),
            Err(err) => return Err(err),
        };
        let raw: RawShikiTopicOnly = sonic_rs::from_slice(&bytes)?;
        Ok(raw.topic_id.filter(|&id| id > 0))
    }

    /// Fetches a page of user comments for a Shikimori discussion `topic_id`.
    pub async fn fetch_topic_comments(
        &self,
        topic_id: u32,
        page: u16,
        limit: u8,
        desc: bool,
        cancel: &CancellationToken,
    ) -> Result<(Box<[ShikimoriComment]>, bool), NetError> {
        let limit = limit.clamp(1, 30);
        let page = page.max(1);
        let desc_flag = u8::from(desc);
        let path = format!(
            "/api/comments?commentable_id={topic_id}&commentable_type=Topic&limit={limit}&page={page}&desc={desc_flag}"
        );
        let (origin, bytes) = self
            .get_json_with_lane(&path, RequestLane::ApiBackground, cancel)
            .await?;
        decode_shiki_comments(&bytes, &origin, usize::from(limit))
    }
}

// --- Zero-copy / borrowing JSON decoders ---

#[derive(Deserialize)]
struct RawShikiImage<'a> {
    #[serde(borrow)]
    original: Option<Cow<'a, str>>,
    #[serde(borrow)]
    preview: Option<Cow<'a, str>>,
    #[serde(borrow)]
    x96: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawShikiAnime<'a> {
    id: u32,
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
    #[serde(borrow)]
    russian: Option<Cow<'a, str>>,
    #[serde(borrow)]
    image: Option<RawShikiImage<'a>>,
    #[serde(borrow)]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow)]
    score: Option<Cow<'a, str>>,
    episodes: Option<u16>,
    episodes_aired: Option<u16>,
    #[serde(borrow)]
    aired_on: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawShikiGenre<'a> {
    #[serde(borrow)]
    russian: Option<Cow<'a, str>>,
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawShikiStudio<'a> {
    #[serde(default)]
    id: Option<u32>,
    #[serde(borrow)]
    name: Cow<'a, str>,
    #[serde(default, borrow)]
    filtered_name: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawShikiScreenshot<'a> {
    #[serde(borrow)]
    original: Option<Cow<'a, str>>,
    #[serde(borrow)]
    preview: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawShikiDetail<'a> {
    id: u32,
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
    #[serde(borrow)]
    russian: Option<Cow<'a, str>>,
    #[serde(borrow)]
    image: Option<RawShikiImage<'a>>,
    #[serde(borrow)]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow)]
    score: Option<Cow<'a, str>>,
    episodes: Option<u16>,
    episodes_aired: Option<u16>,
    duration: Option<u16>,
    #[serde(borrow)]
    aired_on: Option<Cow<'a, str>>,
    #[serde(borrow)]
    description: Option<Cow<'a, str>>,
    #[serde(borrow)]
    rating: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    genres: Vec<RawShikiGenre<'a>>,
    #[serde(default, borrow)]
    studios: Vec<RawShikiStudio<'a>>,
    #[serde(default, borrow)]
    screenshots: Vec<RawShikiScreenshot<'a>>,
}

#[derive(Deserialize)]
struct RawShikiRelatedItem<'a> {
    #[serde(default, borrow)]
    relation: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    anime: Option<RawShikiAnime<'a>>,
}

#[derive(Deserialize)]
struct RawShikiFranchise<'a> {
    #[serde(default, borrow)]
    nodes: Vec<RawShikiFranchiseNode<'a>>,
    #[serde(default, borrow)]
    links: Vec<RawShikiFranchiseLink<'a>>,
}

#[derive(Deserialize)]
struct RawShikiFranchiseNode<'a> {
    id: u32,
    #[serde(default, borrow)]
    name: Option<Cow<'a, str>>,
    year: Option<u16>,
    date: Option<i64>,
}

#[derive(Deserialize)]
struct RawShikiFranchiseLink<'a> {
    source_id: u32,
    target_id: u32,
    #[serde(default, borrow)]
    relation: Option<Cow<'a, str>>,
}

/// Normalized node from Shikimori `/api/animes/:id/franchise`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShikimoriFranchiseNode {
    pub mal_id: MalId,
    pub russian_title: Option<SmolStr>,
    pub relation: SmolStr,
    pub year: Option<u16>,
}

fn normalize_shiki_relation(raw: Option<&str>) -> &'static str {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return "FRANCHISE";
    };
    let lower = s.to_ascii_lowercase();
    match lower.as_str() {
        "prequel" => "PREQUEL",
        "sequel" => "SEQUEL",
        "parent story" | "parent_story" | "full story" | "full_story" => "PARENT",
        "side story" | "side_story" => "SIDE_STORY",
        "alternative version"
        | "alternative_version"
        | "alternative setting"
        | "alternative_setting"
        | "alternative" => "ALTERNATIVE",
        "spin-off" | "spin_off" | "spinoff" => "SPIN_OFF",
        "summary" => "SUMMARY",
        "character" => "CHARACTER",
        "other" => "OTHER",
        _ => "FRANCHISE",
    }
}

const fn invert_shiki_relation(rel: &'static str) -> &'static str {
    match rel.as_bytes() {
        b"SEQUEL" => "PREQUEL",
        b"PREQUEL" => "SEQUEL",
        _ => rel,
    }
}

#[derive(Deserialize)]
struct RawShikiCalendarItem<'a> {
    next_episode: Option<u16>,
    #[serde(borrow)]
    next_episode_at: Option<Cow<'a, str>>,
    #[serde(borrow)]
    anime: Option<RawShikiAnime<'a>>,
}

#[derive(Deserialize)]
struct RawShikiTopicOnly {
    topic_id: Option<u32>,
}

#[derive(Deserialize)]
struct RawShikiUserImage<'a> {
    #[serde(borrow)]
    x80: Option<Cow<'a, str>>,
    #[serde(borrow)]
    x64: Option<Cow<'a, str>>,
    #[serde(borrow)]
    x48: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawShikiUser<'a> {
    #[serde(borrow)]
    nickname: Option<Cow<'a, str>>,
    #[serde(borrow)]
    avatar: Option<Cow<'a, str>>,
    #[serde(borrow)]
    image: Option<RawShikiUserImage<'a>>,
}

#[derive(Deserialize)]
struct RawShikiComment<'a> {
    id: u64,
    #[serde(borrow)]
    body: Option<Cow<'a, str>>,
    #[serde(borrow)]
    html_body: Option<Cow<'a, str>>,
    #[serde(borrow)]
    created_at: Option<Cow<'a, str>>,
    #[serde(default)]
    is_offtopic: bool,
    #[serde(default)]
    is_summary: bool,
    #[serde(borrow)]
    user: Option<RawShikiUser<'a>>,
}

fn resolve_shiki_image(origin: &str, path: Option<&str>) -> Option<SafeImageUrl> {
    let raw = path?.trim();
    if raw.is_empty() || raw.contains("missing_") || raw.contains("/assets/globals/") {
        return None;
    }
    let full = if raw.starts_with("https://") {
        raw.to_owned()
    } else if raw.starts_with("//") {
        format!("https:{raw}")
    } else if raw.starts_with('/') {
        format!("{}{raw}", origin.trim_end_matches('/'))
    } else {
        return None;
    };
    SafeImageUrl::try_from(full).ok()
}

/// Maps canonical AniList English genre names to Shikimori/MAL numeric genre IDs.
#[must_use]
pub const fn shiki_genre_id(name: &str) -> Option<&'static str> {
    const HENTAI_RU: &[u8] = "Хентай".as_bytes();
    let b = name.as_bytes();
    match b {
        b"Action" => Some("1"),
        b"Adventure" => Some("2"),
        b"Comedy" => Some("4"),
        b"Mystery" => Some("7"),
        b"Drama" => Some("8"),
        b"Ecchi" => Some("9"),
        b"Fantasy" => Some("10"),
        b"Hentai" | HENTAI_RU => Some("12"),
        b"Horror" => Some("14"),
        b"Mecha" => Some("18"),
        b"Music" => Some("19"),
        b"Romance" => Some("22"),
        b"Sci-Fi" => Some("24"),
        b"Sports" => Some("30"),
        b"Slice of Life" => Some("36"),
        b"Supernatural" => Some("37"),
        b"Psychological" => Some("40"),
        b"Thriller" => Some("41"),
        b"Mahou Shoujo" => Some("66"),
        _ => None,
    }
}

fn parse_shiki_score(raw: Option<&str>) -> Option<Score100> {
    let s = raw?.trim();
    let val: f64 = s.parse().ok()?;
    if !val.is_finite() || val <= 0.0 {
        return None;
    }
    let scaled = (val * 10.0).round().clamp(0.0, 100.0) as u8;
    Score100::try_from(scaled).ok()
}

fn parse_shiki_year(aired_on: Option<&str>) -> Option<u16> {
    aired_on?
        .trim()
        .get(0..4)
        .and_then(|y| y.parse::<u16>().ok())
}

fn parse_shiki_kind(kind: Option<&str>) -> MediaFormat {
    match kind {
        Some("tv") => MediaFormat::Tv,
        Some("tv_13" | "tv_24" | "tv_48") => MediaFormat::Tv,
        Some("movie") => MediaFormat::Movie,
        Some("ova") => MediaFormat::Ova,
        Some("ona") => MediaFormat::Ona,
        Some("special") => MediaFormat::Special,
        Some("music") => MediaFormat::Music,
        _ => MediaFormat::Unknown,
    }
}

const fn format_to_shiki_kind(format: MediaFormat) -> Option<&'static str> {
    match format {
        MediaFormat::Tv => Some("tv"),
        MediaFormat::TvShort => Some("tv_13"),
        MediaFormat::Movie => Some("movie"),
        MediaFormat::Special => Some("special"),
        MediaFormat::Ova => Some("ova"),
        MediaFormat::Ona => Some("ona"),
        MediaFormat::Music => Some("music"),
        MediaFormat::Unknown => None,
    }
}

/// Decodes a Shikimori `/api/animes` JSON array into a [`MediaCardTable`].
pub fn decode_shiki_cards(json_bytes: &[u8], origin: &str) -> Result<MediaCardTable, NetError> {
    decode_shiki_cards_filtered(json_bytes, origin, false, usize::MAX)
}

/// Decodes Shikimori `/api/animes` cards, optionally skipping items without real posters.
pub fn decode_shiki_cards_filtered(
    json_bytes: &[u8],
    origin: &str,
    require_poster: bool,
    max_items: usize,
) -> Result<MediaCardTable, NetError> {
    let rows: Vec<RawShikiAnime<'_>> = sonic_rs::from_slice(json_bytes)?;
    let mut table = MediaCardTable::with_capacity(rows.len().min(max_items));

    for row in rows {
        if table.len() >= max_items {
            break;
        }
        let Ok(id) = MediaId::try_from(row.id) else {
            continue;
        };
        let mal_id = MalId::try_from(row.id).ok();
        let title = row
            .name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Untitled");
        let ru_title = row
            .russian
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(SmolStr::from);
        let thumb_url = resolve_shiki_image(
            origin,
            row.image
                .as_ref()
                .and_then(|img| img.preview.as_deref().or(img.x96.as_deref())),
        );
        let cover_url = resolve_shiki_image(
            origin,
            row.image
                .as_ref()
                .and_then(|img| img.original.as_deref().or(img.preview.as_deref())),
        );

        if require_poster && thumb_url.is_none() && cover_url.is_none() {
            continue;
        }

        let episodes = row
            .episodes
            .filter(|&e| e > 0)
            .or_else(|| row.episodes_aired.filter(|&e| e > 0));

        let card = MediaCard {
            id,
            mal_id,
            title: SmolStr::from(title),
            thumb_url,
            cover_url,
            genres: Arc::from([]),
            episodes,
            year: parse_shiki_year(row.aired_on.as_deref()),
            score: parse_shiki_score(row.score.as_deref()),
            format: parse_shiki_kind(row.kind.as_deref()),
            watch_status: None,
        };
        table.push(card, ru_title);
    }

    Ok(table)
}

/// Decodes a Shikimori `/api/animes/:id` JSON response into a [`MediaDetail`].
pub fn decode_shiki_detail(json_bytes: &[u8], origin: &str) -> Result<MediaDetail, NetError> {
    decode_shiki_detail_with_studio_ids(json_bytes, origin).map(|(detail, _)| detail)
}

fn decode_shiki_studios(
    json_bytes: &[u8],
) -> Result<Vec<(SmolStr, Option<SmolStr>, NonZeroU32)>, NetError> {
    let raw: Vec<RawShikiStudio<'_>> = sonic_rs::from_slice(json_bytes)?;
    let mut out = Vec::with_capacity(raw.len());
    for entry in raw {
        let Some(id) = entry.id.and_then(NonZeroU32::new) else {
            continue;
        };
        let name = entry.name.trim();
        if name.is_empty() {
            continue;
        }
        let filtered = entry
            .filtered_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(SmolStr::from);
        out.push((SmolStr::from(name), filtered, id));
    }
    Ok(out)
}

type ShikiStudioIds = SmallVec<[(SmolStr, NonZeroU32); 4]>;

fn decode_shiki_detail_with_studio_ids(
    json_bytes: &[u8],
    origin: &str,
) -> Result<(MediaDetail, ShikiStudioIds), NetError> {
    let raw: RawShikiDetail<'_> = sonic_rs::from_slice(json_bytes)?;
    let id = MediaId::try_from(raw.id)
        .map_err(|_| NetError::Decode(SmolStr::new_static("invalid shikimori anime id")))?;
    let mal_id = MalId::try_from(raw.id).ok();
    let title = raw
        .name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Untitled");
    let russian_title = raw
        .russian
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(SmolStr::from);
    let thumb_url = resolve_shiki_image(
        origin,
        raw.image
            .as_ref()
            .and_then(|img| img.preview.as_deref().or(img.x96.as_deref())),
    );
    let cover_url = resolve_shiki_image(
        origin,
        raw.image
            .as_ref()
            .and_then(|img| img.original.as_deref().or(img.preview.as_deref())),
    );
    let genres: Arc<[SmolStr]> = raw
        .genres
        .iter()
        .filter_map(|g| {
            g.name
                .as_deref()
                .or(g.russian.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(SmolStr::from)
        })
        .collect::<Vec<_>>()
        .into();

    let mut studios: SmallVec<[SmolStr; 4]> = SmallVec::new();
    let mut studio_ids: SmallVec<[(SmolStr, NonZeroU32); 4]> = SmallVec::new();
    for s in raw.studios.into_iter().take(4) {
        let name = s.name.trim();
        if !name.is_empty() {
            let smol = SmolStr::from(name);
            if let Some(id) = s.id.and_then(NonZeroU32::new) {
                studio_ids.push((smol.clone(), id));
            }
            studios.push(smol);
        }
    }

    let shiki_score = parse_shiki_score(raw.score.as_deref());
    let card = MediaCard {
        id,
        mal_id,
        title: SmolStr::from(title),
        thumb_url,
        cover_url,
        genres,
        episodes: raw
            .episodes
            .filter(|&e| e > 0)
            .or_else(|| raw.episodes_aired.filter(|&e| e > 0)),
        year: parse_shiki_year(raw.aired_on.as_deref()),
        score: shiki_score,
        format: parse_shiki_kind(raw.kind.as_deref()),
        watch_status: None,
    };

    let description = raw
        .description
        .as_deref()
        .map(strip_shikimori_bbcode)
        .unwrap_or_default()
        .into_boxed_str();

    let banner_url = raw.screenshots.iter().find_map(|s| {
        resolve_shiki_image(origin, s.original.as_deref().or(s.preview.as_deref()))
    });

    Ok((
        MediaDetail {
            card,
            native_title: None,
            russian_title,
            banner_url,
            description,
            studios,
            tags: Box::new([]),
            duration_mins: raw.duration.filter(|&d| d > 0),
            season: None,
            is_adult: raw.rating.as_deref() == Some("rx"),
            shiki_score,
            related: Box::new([]),
            characters: Box::new([]),
        },
        studio_ids,
    ))
}

/// Decodes a Shikimori `/api/animes/:id/related` JSON array into sorted [`RelatedMedia`] entries.
pub fn decode_shiki_related(
    json_bytes: &[u8],
    origin: &str,
    self_mal_id: MalId,
) -> Result<Box<[RelatedMedia]>, NetError> {
    let rows: Vec<RawShikiRelatedItem<'_>> = sonic_rs::from_slice(json_bytes)?;
    let mut seen = HashSet::with_capacity(rows.len() + 1);
    if let Ok(self_id) = MediaId::try_from(self_mal_id.get()) {
        seen.insert(self_id);
    }
    let mut items = Vec::with_capacity(rows.len());

    for row in rows {
        let Some(anime) = row.anime else {
            continue;
        };
        if anime.id == self_mal_id.get() {
            continue;
        }
        let Ok(id) = MediaId::try_from(anime.id) else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        let mal_id = MalId::try_from(anime.id).ok();
        let title = anime
            .name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Untitled");
        let russian_title = anime
            .russian
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(SmolStr::from);
        let thumb_url = resolve_shiki_image(
            origin,
            anime
                .image
                .as_ref()
                .and_then(|img| img.preview.as_deref().or(img.x96.as_deref())),
        );
        let cover_url = resolve_shiki_image(
            origin,
            anime
                .image
                .as_ref()
                .and_then(|img| img.original.as_deref().or(img.preview.as_deref())),
        );
        let relation = SmolStr::new_static(normalize_shiki_relation(row.relation.as_deref()));

        items.push(RelatedMedia {
            id,
            mal_id,
            title: SmolStr::from(title),
            russian_title,
            relation,
            thumb_url,
            cover_url,
        });
    }

    items.sort_by_key(|r| crate::anilist::relation_sort_rank(r.relation.as_str()));
    Ok(items.into_boxed_slice())
}

/// Decodes a Shikimori `/api/animes/:id/franchise` graph into BFS-ordered [`ShikimoriFranchiseNode`]s.
pub fn decode_shiki_franchise(
    json_bytes: &[u8],
    self_mal_id: MalId,
    max_items: usize,
) -> Result<Vec<ShikimoriFranchiseNode>, NetError> {
    let raw: RawShikiFranchise<'_> = sonic_rs::from_slice(json_bytes)?;
    if raw.nodes.is_empty() || max_items == 0 {
        return Ok(Vec::new());
    }

    let root = self_mal_id.get();
    let mut node_map: HashMap<u32, &RawShikiFranchiseNode<'_>> =
        HashMap::with_capacity(raw.nodes.len());
    for node in &raw.nodes {
        node_map.entry(node.id).or_insert(node);
    }

    let mut adj: HashMap<u32, Vec<(u32, &'static str)>> = HashMap::new();
    for link in &raw.links {
        let rel = normalize_shiki_relation(link.relation.as_deref());
        adj.entry(link.source_id)
            .or_default()
            .push((link.target_id, rel));
        adj.entry(link.target_id)
            .or_default()
            .push((link.source_id, invert_shiki_relation(rel)));
    }

    let mut visited: HashMap<u32, (u8, &'static str)> = HashMap::with_capacity(raw.nodes.len());
    let mut queue = VecDeque::new();
    visited.insert(root, (0, "FRANCHISE"));
    queue.push_back((root, 0u8));

    while let Some((cur, depth)) = queue.pop_front() {
        let Some(neighbors) = adj.get(&cur) else {
            continue;
        };
        let next_depth = depth.saturating_add(1);
        for &(nb, rel) in neighbors {
            if !visited.contains_key(&nb) && node_map.contains_key(&nb) {
                let assigned_rel = if next_depth == 1 { rel } else { "FRANCHISE" };
                visited.insert(nb, (next_depth, assigned_rel));
                queue.push_back((nb, next_depth));
            }
        }
    }

    let mut ranked: Vec<(u8, u16, i64, u32, &'static str)> =
        Vec::with_capacity(node_map.len().saturating_sub(1));
    for (&id, node) in &node_map {
        if id == root {
            continue;
        }
        let (depth, rel) = visited.get(&id).copied().unwrap_or((u8::MAX, "FRANCHISE"));
        ranked.push((
            depth,
            node.year.unwrap_or(u16::MAX),
            node.date.unwrap_or(i64::MAX),
            id,
            rel,
        ));
    }

    ranked.sort_unstable_by_key(|&(depth, year, date, id, _)| (depth, year, date, id));
    ranked.truncate(max_items);

    let mut out = Vec::with_capacity(ranked.len());
    for (_, _, _, id, rel) in ranked {
        let Ok(mal_id) = MalId::try_from(id) else {
            continue;
        };
        let node = node_map[&id];
        let russian_title = node
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(SmolStr::from);
        out.push(ShikimoriFranchiseNode {
            mal_id,
            russian_title,
            relation: SmolStr::new_static(rel),
            year: node.year,
        });
    }
    Ok(out)
}

/// Decodes a Shikimori `/api/calendar` JSON array into an [`AiringTable`].
pub fn decode_shiki_calendar(json_bytes: &[u8], origin: &str) -> Result<AiringTable, NetError> {
    let rows: Vec<RawShikiCalendarItem<'_>> = sonic_rs::from_slice(json_bytes)?;
    let mut table = AiringTable::with_capacity(rows.len());

    for row in rows {
        let Some(anime) = row.anime else {
            continue;
        };
        let Ok(media_id) = MediaId::try_from(anime.id) else {
            continue;
        };
        let Some(ep_num) = row.next_episode.and_then(|e| EpisodeNumber::try_from(e).ok()) else {
            continue;
        };
        let Some(airing_at_sec) = row
            .next_episode_at
            .as_deref()
            .and_then(parse_iso8601_unix_secs)
        else {
            continue;
        };
        let title = anime
            .name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Untitled");
        let ru_title = anime
            .russian
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(SmolStr::from);
        let thumb_url = resolve_shiki_image(
            origin,
            anime
                .image
                .as_ref()
                .and_then(|img| img.preview.as_deref().or(img.x96.as_deref())),
        );
        table.push(
            media_id,
            ep_num,
            airing_at_sec,
            SmolStr::from(title),
            ru_title,
            thumb_url,
        );
    }

    table.sort_by_airing_at();
    Ok(table)
}

/// Decodes a Shikimori `/api/comments` JSON array into `(comments, has_more)`.
///
/// Shikimori returns up to `limit + 1` rows when additional pages exist.
pub fn decode_shiki_comments(
    json_bytes: &[u8],
    origin: &str,
    limit: usize,
) -> Result<(Box<[ShikimoriComment]>, bool), NetError> {
    let rows: Vec<RawShikiComment<'_>> = sonic_rs::from_slice(json_bytes)?;
    let has_more = rows.len() > limit;
    let mut out = Vec::with_capacity(rows.len().min(limit));

    for row in rows.into_iter().take(limit) {
        let html_ref = row.html_body.as_deref();
        let body_ref = row.body.as_deref();
        let cleaned = clean_shikimori_comment_text(html_ref, body_ref);
        if cleaned.is_empty() {
            continue;
        }
        let author = row
            .user
            .as_ref()
            .and_then(|u| u.nickname.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(|| SmolStr::new_static("Аноним"), SmolStr::from);
        let avatar_url = row.user.as_ref().and_then(|u| {
            let img_path = u
                .image
                .as_ref()
                .and_then(|img| {
                    img.x80
                        .as_deref()
                        .or(img.x64.as_deref())
                        .or(img.x48.as_deref())
                })
                .or(u.avatar.as_deref());
            resolve_shiki_image(origin, img_path)
        });
        let has_spoiler = detect_comment_spoiler(html_ref, body_ref);
        let created_at_sec = row
            .created_at
            .as_deref()
            .and_then(parse_iso8601_unix_secs)
            .unwrap_or(0);

        out.push(ShikimoriComment {
            id: row.id,
            author,
            avatar_url,
            body: cleaned.into_boxed_str(),
            created_at_sec,
            is_offtopic: row.is_offtopic,
            is_summary: row.is_summary,
            has_spoiler,
        });
    }

    Ok((out.into_boxed_slice(), has_more))
}

fn detect_comment_spoiler(html_body: Option<&str>, body: Option<&str>) -> bool {
    if html_body.is_some_and(|h| h.contains("b-spoiler")) {
        return true;
    }
    body.is_some_and(|b| {
        b.contains("[spoiler")
            || b.match_indices("||").take(2).count() >= 2
    })
}

fn clean_shikimori_comment_text(html_body: Option<&str>, body: Option<&str>) -> String {
    if let Some(html) = html_body.map(str::trim).filter(|s| !s.is_empty()) {
        let without_replies = strip_shiki_replies_blocks(html);
        let plain = html_to_plain_text(&without_replies);
        let normalized = normalize_comment_whitespace(&plain);
        if !normalized.is_empty() {
            return normalized;
        }
    }
    if let Some(raw) = body {
        let stripped = strip_shikimori_bbcode(raw);
        return normalize_comment_whitespace(&stripped);
    }
    String::new()
}

fn strip_shiki_replies_blocks(html: &str) -> Cow<'_, str> {
    if !html.contains("b-replies") {
        return Cow::Borrowed(html);
    }
    let mut out = String::with_capacity(html.len());
    let mut i = 0;
    while i < html.len() {
        let rest = &html[i..];
        if let Some(rel_start) = rest.find("<div") {
            out.push_str(&rest[..rel_start]);
            let tag_slice = &rest[rel_start..];
            let Some(tag_end) = tag_slice.find('>') else {
                out.push_str(tag_slice);
                break;
            };
            let open_tag = &tag_slice[..=tag_end];
            if open_tag.contains("b-replies") {
                let mut depth = 1usize;
                let mut cursor = rel_start + tag_end + 1;
                while cursor < rest.len() && depth > 0 {
                    let tail = &rest[cursor..];
                    let next_open = tail.find("<div");
                    let next_close = tail.find("</div>");
                    match (next_open, next_close) {
                        (Some(o), Some(c)) if o < c => {
                            depth += 1;
                            cursor += o + 4;
                        }
                        (_, Some(c)) => {
                            depth -= 1;
                            cursor += c + 6;
                        }
                        (Some(_), None) | (None, None) => {
                            cursor = rest.len();
                            break;
                        }
                    }
                }
                i += cursor;
            } else {
                out.push_str(open_tag);
                i += rel_start + tag_end + 1;
            }
        } else {
            out.push_str(rest);
            break;
        }
    }
    Cow::Owned(out)
}

fn html_to_plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut i = 0;
    while i < html.len() {
        let rest = &html[i..];
        if rest.starts_with('<') {
            let is_tag_start = rest
                .as_bytes()
                .get(1)
                .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'/' || b == b'!' || b == b'?');
            if is_tag_start {
                if let Some(end) = rest.find('>') {
                    let inner = &rest[1..end];
                    if !inner.contains('<') {
                        let tag = inner.trim();
                        let is_break = tag.eq_ignore_ascii_case("br")
                            || tag.eq_ignore_ascii_case("br/")
                            || tag.eq_ignore_ascii_case("br /")
                            || tag.eq_ignore_ascii_case("/p")
                            || tag.eq_ignore_ascii_case("/div")
                            || tag.eq_ignore_ascii_case("/blockquote");
                        if is_break {
                            out.push('\n');
                        }
                        i += end + 1;
                        continue;
                    }
                }
            }
            out.push('<');
            i += 1;
            continue;
        }
        if rest.starts_with('&') {
            let bytes = rest.as_bytes();
            let scan_len = bytes.len().min(12);
            if let Some(semi) = bytes[..scan_len].iter().position(|&b| b == b';') {
                let entity = &rest[1..semi];
                if let Some(decoded) = decode_html_entity(entity) {
                    out.push(decoded);
                    i += semi + 1;
                    continue;
                }
            }
        }
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn decode_html_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "quot" => Some('"'),
        "apos" | "#39" | "#x27" => Some('\''),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "nbsp" => Some(' '),
        "laquo" => Some('«'),
        "raquo" => Some('»'),
        "mdash" => Some('—'),
        "ndash" => Some('–'),
        "hellip" => Some('…'),
        _ => {
            if let Some(hex) = entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
            {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            } else if let Some(dec) = entity.strip_prefix('#') {
                dec.parse::<u32>().ok().and_then(char::from_u32)
            } else {
                None
            }
        }
    }
}

fn normalize_comment_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut blank_run = 0usize;
    for raw_line in input.lines() {
        let trimmed = raw_line.trim_end();
        if trimmed.is_empty() {
            if !out.is_empty() && blank_run == 0 {
                out.push('\n');
                blank_run = 1;
            }
        } else {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(trimmed);
            blank_run = 0;
        }
    }
    let trimmed_end = out.trim_end().len();
    out.truncate(trimmed_end);
    let leading_ws = out.len() - out.trim_start().len();
    if leading_ws > 0 {
        out.drain(..leading_ws);
    }
    out
}

/// Strips Shikimori BBCode tags such as `[character=123]Name[/character]` while keeping inner text.
#[must_use]
pub fn strip_shikimori_bbcode(input: &str) -> String {
    if !input.contains('[') {
        return input.trim().to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let bytes = input.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(rel_close) = input[i + 1..].find(']') {
                i += rel_close + 2;
                continue;
            }
            out.push('[');
            i += 1;
        } else if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    let trimmed_end = out.trim_end().len();
    out.truncate(trimmed_end);
    let leading_ws = out.len() - out.trim_start().len();
    if leading_ws > 0 {
        out.drain(..leading_ws);
    }
    out
}

#[cfg(test)]
fn parse_iso8601_unix_secs_test_only(iso: &str) -> Option<i64> {
    parse_iso8601_unix_secs(iso)
}

fn normalize_mirror_host(raw: &str) -> Option<&str> {
    let trimmed = raw
        .trim()
        .strip_prefix("https://")
        .or_else(|| raw.trim().strip_prefix("http://"))
        .unwrap_or(raw.trim())
        .trim_end_matches('/');
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains(char::is_whitespace)
    {
        return None;
    }
    Some(trimmed)
}

fn origin_from_url(url: &reqwest::Url) -> Option<SmolStr> {
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => SmolStr::from(format!("{}://{host}:{port}", url.scheme())),
        None => SmolStr::from(format!("{}://{host}", url.scheme())),
    })
}

fn is_rotatable_error(err: &NetError) -> bool {
    err.is_blocking_or_transport()
        || matches!(err, NetError::RateLimited { .. })
        || matches!(err, NetError::HttpStatus { status, .. } if *status >= 500)
}

fn origin_cooldown(err: &NetError) -> Duration {
    match err {
        NetError::RateLimited { retry_after_secs } => {
            SHIKI_ORIGIN_COOLDOWN.max(Duration::from_secs((*retry_after_secs).min(120)))
        }
        _ => SHIKI_ORIGIN_COOLDOWN,
    }
}

fn contains_ascii_icase(haystack: &str, needle: &str) -> bool {
    let nb = needle.as_bytes();
    if nb.is_empty() {
        return true;
    }
    haystack
        .as_bytes()
        .windows(nb.len())
        .any(|w| w.eq_ignore_ascii_case(nb))
}

fn should_retry_same_origin(err: &NetError, request_elapsed: Duration) -> bool {
    let NetError::Transport(msg) = err else {
        return false;
    };
    if contains_ascii_icase(msg, "timed out") || contains_ascii_icase(msg, "timeout") {
        return false;
    }
    if request_elapsed < Duration::from_secs(1) {
        return true;
    }
    contains_ascii_icase(msg, "connection reset")
        || contains_ascii_icase(msg, "broken pipe")
        || contains_ascii_icase(msg, "connection closed before message completed")
        || contains_ascii_icase(msg, "unexpected eof")
        || contains_ascii_icase(msg, "incomplete message")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIKI_CARDS_FIXTURE: &[u8] = r#"[
      {
        "id": 52991,
        "name": "Sousou no Frieren",
        "russian": "Провожающая в последний путь Фрирен",
        "image": {
          "original": "/system/animes/original/52991.jpg",
          "preview": "/system/animes/preview/52991.jpg",
          "x96": "/system/animes/x96/52991.jpg"
        },
        "kind": "tv",
        "score": "9.32",
        "episodes": 28,
        "aired_on": "2023-09-29"
      }
    ]"#
    .as_bytes();

    const SHIKI_DETAIL_FIXTURE: &[u8] = r#"{
      "id": 52991,
      "name": "Sousou no Frieren",
      "russian": "Провожающая в последний путь Фрирен",
      "image": {
        "original": "/system/animes/original/52991.jpg",
        "preview": "/system/animes/preview/52991.jpg"
      },
      "kind": "tv",
      "score": "9.32",
      "episodes": 28,
      "duration": 24,
      "aired_on": "2023-09-29",
      "description": "История [character=188176]Фрирен[/character] после победы над [b]Королём демонов[/b].",
      "genres": [{"id": 2, "name": "Adventure", "russian": "Приключения"}],
      "studios": [{"id": 11, "name": "Madhouse"}],
      "screenshots": [
        {
          "original": "/uploads/screenshot/animes/52991/original-hero.jpg",
          "preview": "/uploads/screenshot/animes/52991/x332-hero.jpg"
        }
      ]
    }"#
    .as_bytes();

    const SHIKI_CALENDAR_FIXTURE: &[u8] = r#"[
      {
        "next_episode": 12,
        "next_episode_at": "2026-12-10T15:00:00.000+03:00",
        "anime": {
          "id": 52991,
          "name": "Sousou no Frieren",
          "russian": "Фрирен",
          "image": { "preview": "/system/animes/preview/52991.jpg" }
        }
      }
    ]"#
    .as_bytes();

    #[test]
    fn decodes_shikimori_cards_detail_and_calendar() {
        let cards = decode_shiki_cards(SHIKI_CARDS_FIXTURE, "https://shikimori.one")
            .expect("decode cards");
        assert_eq!(cards.len(), 1);
        let c = cards.get(0).unwrap();
        assert_eq!(c.id.get(), 52991);
        assert_eq!(c.mal_id.unwrap().get(), 52991);
        assert_eq!(c.russian_title, Some("Провожающая в последний путь Фрирен"));
        assert_eq!(c.score.unwrap().get(), 93);
        assert_eq!(c.year, Some(2023));
        assert_eq!(
            c.thumb_url.unwrap().as_str(),
            "https://shikimori.one/system/animes/preview/52991.jpg"
        );

        let detail = decode_shiki_detail(SHIKI_DETAIL_FIXTURE, "https://shikimori.one")
            .expect("decode detail");
        assert_eq!(detail.shiki_score.unwrap().get(), 93);
        assert_eq!(
            detail.description.as_ref(),
            "История Фрирен после победы над Королём демонов."
        );
        assert_eq!(detail.studios.as_slice(), &[SmolStr::new_static("Madhouse")]);
        assert_eq!(
            detail.card.genres.as_ref(),
            &[SmolStr::new_static("Adventure")]
        );
        assert_eq!(
            detail.banner_url.as_ref().map(|u| u.as_str()),
            Some("https://shikimori.one/uploads/screenshot/animes/52991/original-hero.jpg")
        );

        let cal = decode_shiki_calendar(SHIKI_CALENDAR_FIXTURE, "https://shikimori.one")
            .expect("decode calendar");
        assert_eq!(cal.len(), 1);
        let a = cal.get(0).unwrap();
        assert_eq!(a.media_id.get(), 52991);
        assert_eq!(a.episode.get(), 12);
        assert_eq!(a.russian_title, Some("Фрирен"));
    }

    #[test]
    fn filters_missing_covers_and_uses_episodes_aired() {
        let json = r#"[
          {
            "id": 100,
            "name": "Stub Without Cover",
            "image": {
              "original": "/assets/globals/missing_original.jpg",
              "preview": "/assets/globals/missing_preview.jpg"
            },
            "kind": "tv",
            "episodes": 0,
            "episodes_aired": 0
          },
          {
            "id": 101,
            "name": "Ongoing With Aired Count",
            "image": {
              "original": "/system/animes/original/101.jpg",
              "preview": "/system/animes/preview/101.jpg"
            },
            "kind": "tv",
            "episodes": 0,
            "episodes_aired": 7
          }
        ]"#
        .as_bytes();

        let filtered = decode_shiki_cards_filtered(json, "https://shikimori.io", true, 20)
            .expect("decode filtered");
        assert_eq!(filtered.len(), 1);
        let row = filtered.get(0).unwrap();
        assert_eq!(row.id.get(), 101);
        assert_eq!(row.episodes, Some(7));

        let unfiltered = decode_shiki_cards(json, "https://shikimori.io").expect("decode all");
        assert_eq!(unfiltered.len(), 2);
        assert!(unfiltered.get(0).unwrap().thumb_url.is_none());
        assert!(unfiltered.get(0).unwrap().cover_url.is_none());

        assert_eq!(shiki_genre_id("Action"), Some("1"));
        assert_eq!(shiki_genre_id("Slice of Life"), Some("36"));
        assert_eq!(shiki_genre_id("Hentai"), Some("12"));
        assert_eq!(shiki_genre_id("Хентай"), Some("12"));
        assert_eq!(shiki_genre_id("NonExistent"), None);

        let rx_json = br#"{"id": 999, "name": "Adult OVA", "rating": "rx"}"#;
        let rx_detail = decode_shiki_detail(rx_json, "https://shikimori.io").expect("decode rx");
        assert!(rx_detail.is_adult);
    }

    #[test]
    fn decodes_shikimori_comments_with_mentions_spoilers_and_pagination() {
        let json = r#"[
          {
            "id": 14294202,
            "body": "[comment=14152082;1818773], &quot;мы?&quot;",
            "html_body": "<a href=\"/comments/14152082\" class=\"b-mention bubbled\"><s>@</s><span>Mizuhara</span></a>, &laquo;мы&raquo;?<br>Вторая строка <span class='b-spoiler_inline'>секрет</span><div class=\"b-replies\">Ответы: 1</div>",
            "created_at": "2026-12-12T09:21:36.411+03:00",
            "is_offtopic": false,
            "is_summary": true,
            "user": {
              "nickname": "Интересный ник",
              "avatar": "/system/users/x48/1317693.png",
              "image": { "x80": "https://shikimori.io/system/users/x80/1317693.png" }
            }
          },
          {
            "id": 14294200,
            "body": "Просто оффтоп",
            "html_body": "",
            "created_at": "2026-12-12T06:21:36Z",
            "is_offtopic": true,
            "is_summary": false,
            "user": null
          },
          {
            "id": 14294199,
            "body": "Третий для пагинации",
            "html_body": "Третий для пагинации",
            "created_at": "2026-12-12T05:00:00Z",
            "is_offtopic": false,
            "is_summary": false,
            "user": { "nickname": "User3" }
          }
        ]"#
        .as_bytes();

        let (comments, has_more) =
            decode_shiki_comments(json, "https://shikimori.io", 2).expect("decode comments");
        assert!(has_more);
        assert_eq!(comments.len(), 2);

        let first = &comments[0];
        assert_eq!(first.id, 14_294_202);
        assert_eq!(first.author.as_str(), "Интересный ник");
        assert_eq!(
            first.avatar_url.as_ref().map(|u| u.as_str()),
            Some("https://shikimori.io/system/users/x80/1317693.png")
        );
        assert_eq!(first.body.as_ref(), "@Mizuhara, «мы»?\nВторая строка секрет");
        assert!(first.has_spoiler);
        assert!(first.is_summary);
        assert!(!first.is_offtopic);

        let second = &comments[1];
        assert_eq!(second.author.as_str(), "Аноним");
        assert!(second.is_offtopic);
        assert_eq!(second.body.as_ref(), "Просто оффтоп");
        // 2026-12-12T09:21:36.411+03:00 == 2026-12-12T06:21:36Z
        assert_eq!(first.created_at_sec, second.created_at_sec);
    }

    #[tokio::test]
    async fn retries_mirror_once_when_first_connection_drops_immediately() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let n = hits_srv.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // Drop the first connection immediately without writing a response.
                    drop(socket);
                    continue;
                }
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf).await;
                let body = r#"{"id":61987,"topic_id":12345}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let cfg = crate::client::NetConfig {
            https_only: false,
            ..Default::default()
        };
        let net = Arc::new(NetClient::new(&cfg).unwrap());
        let client = ShikimoriClient::with_base_url(net, &format!("http://{addr}"));
        let cancel = CancellationToken::new();
        let mal_id = MalId::new(std::num::NonZeroU32::new(61987).unwrap());
        let topic_id = client
            .fetch_anime_topic_id(mal_id, &cancel)
            .await
            .expect("expected retry to succeed");
        assert_eq!(topic_id, Some(12345));
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    async fn spawn_test_server(
        status_line: &'static str,
        content_type: &'static str,
        body: &'static str,
        extra_headers: &'static str,
        delay: Duration,
    ) -> (std::net::SocketAddr, Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let hits_req = Arc::clone(&hits_srv);
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = socket.read(&mut buf).await;
                    hits_req.fetch_add(1, Ordering::SeqCst);
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    let resp = format!(
                        "HTTP/1.1 {status_line}\r\nContent-Type: {content_type}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        (addr, hits)
    }

    #[tokio::test]
    async fn parallel_race_picks_fastest_working_mirror() {
        use std::sync::atomic::Ordering;

        let (blocked_addr, blocked_hits) =
            spawn_test_server("403 Forbidden", "text/html", "blocked", "", Duration::ZERO).await;
        let (slow_addr, slow_hits) = spawn_test_server(
            "200 OK",
            "application/json",
            r#"{"id":1,"topic_id":101}"#,
            "",
            Duration::from_millis(400),
        )
        .await;
        let (fast_addr, fast_hits) = spawn_test_server(
            "200 OK",
            "application/json",
            r#"{"id":1,"topic_id":202}"#,
            "",
            Duration::ZERO,
        )
        .await;

        let cfg = crate::client::NetConfig {
            https_only: false,
            ..Default::default()
        };
        let net = Arc::new(NetClient::new(&cfg).unwrap());
        let client = ShikimoriClient::with_mirrors(
            net,
            "http",
            vec![
                Box::from(blocked_addr.to_string()),
                Box::from(slow_addr.to_string()),
                Box::from(fast_addr.to_string()),
            ],
        );
        let cancel = CancellationToken::new();

        let started = std::time::Instant::now();
        let topic_id = client
            .fetch_anime_topic_id(MalId::new(std::num::NonZeroU32::new(1).unwrap()), &cancel)
            .await
            .expect("fast mirror should win");
        assert!(
            started.elapsed() < Duration::from_millis(350),
            "expected race to finish before slow mirror (elapsed: {:?})",
            started.elapsed()
        );
        assert_eq!(topic_id, Some(202));
        assert_eq!(client.active_mirror().as_str(), fast_addr.to_string());

        let hits_before = (
            blocked_hits.load(Ordering::SeqCst),
            slow_hits.load(Ordering::SeqCst),
            fast_hits.load(Ordering::SeqCst),
        );
        let topic_id2 = client
            .fetch_anime_topic_id(MalId::new(std::num::NonZeroU32::new(1).unwrap()), &cancel)
            .await
            .expect("cached mirror should serve second request");
        assert_eq!(topic_id2, Some(202));
        assert_eq!(blocked_hits.load(Ordering::SeqCst), hits_before.0);
        assert_eq!(slow_hits.load(Ordering::SeqCst), hits_before.1);
        assert_eq!(fast_hits.load(Ordering::SeqCst), hits_before.2 + 1);
    }

    #[tokio::test]
    async fn parallel_race_follows_redirect_and_caches_final_origin() {
        let (target_addr, _) = spawn_test_server(
            "200 OK",
            "application/json",
            r#"{"id":1,"topic_id":777}"#,
            "",
            Duration::ZERO,
        )
        .await;
        let loc_header: &'static str =
            Box::leak(format!("Location: http://{target_addr}/api/animes/1\r\n").into_boxed_str());
        let (redir_addr, _) =
            spawn_test_server("302 Found", "text/html", "", loc_header, Duration::ZERO).await;

        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead_listener.local_addr().unwrap();
        drop(dead_listener);

        let cfg = crate::client::NetConfig {
            https_only: false,
            ..Default::default()
        };
        let net = Arc::new(NetClient::new(&cfg).unwrap());
        let client = ShikimoriClient::with_mirrors(
            net,
            "http",
            vec![
                Box::from(dead_addr.to_string()),
                Box::from(redir_addr.to_string()),
            ],
        );
        let cancel = CancellationToken::new();

        let topic_id = client
            .fetch_anime_topic_id(MalId::new(std::num::NonZeroU32::new(1).unwrap()), &cancel)
            .await
            .expect("redirected mirror should succeed");
        assert_eq!(topic_id, Some(777));
        assert_eq!(client.active_mirror().as_str(), target_addr.to_string());
    }

    #[tokio::test]
    async fn parallel_race_rejects_html_200_captive_page() {
        let (html_addr, _) = spawn_test_server(
            "200 OK",
            "text/html; charset=utf-8",
            "<html>captive</html>",
            "",
            Duration::ZERO,
        )
        .await;
        let (json_addr, _) = spawn_test_server(
            "200 OK",
            "application/json",
            r#"{"id":1,"topic_id":303}"#,
            "",
            Duration::from_millis(25),
        )
        .await;

        let cfg = crate::client::NetConfig {
            https_only: false,
            ..Default::default()
        };
        let net = Arc::new(NetClient::new(&cfg).unwrap());
        let client = ShikimoriClient::with_mirrors(
            net,
            "http",
            vec![
                Box::from(html_addr.to_string()),
                Box::from(json_addr.to_string()),
            ],
        );
        let cancel = CancellationToken::new();

        let topic_id = client
            .fetch_anime_topic_id(MalId::new(std::num::NonZeroU32::new(1).unwrap()), &cancel)
            .await
            .expect("JSON mirror should win over HTML 200");
        assert_eq!(topic_id, Some(303));
        assert_eq!(client.active_mirror().as_str(), json_addr.to_string());
    }

    #[tokio::test]
    async fn invalidates_failed_mirror_and_fails_over_via_race() {
        let (bad_addr, _) = spawn_test_server(
            "503 Service Unavailable",
            "text/plain",
            "down",
            "",
            Duration::ZERO,
        )
        .await;
        let (good_addr, _) = spawn_test_server(
            "200 OK",
            "application/json",
            r#"{"id":1,"topic_id":505}"#,
            "",
            Duration::ZERO,
        )
        .await;

        let cfg = crate::client::NetConfig {
            https_only: false,
            ..Default::default()
        };
        let net = Arc::new(NetClient::new(&cfg).unwrap());
        let client = ShikimoriClient {
            net,
            mirrors: vec![
                Box::from(bad_addr.to_string()),
                Box::from(good_addr.to_string()),
            ],
            scheme: "http",
            mirror_state: parking_lot::RwLock::new(MirrorState::new(Some(SmolStr::from(format!(
                "http://{bad_addr}"
            ))))),
            resolve_mu: tokio::sync::Mutex::new(()),
            studio_cache: parking_lot::RwLock::new(StudioCache::default()),
            studios_mu: tokio::sync::Mutex::new(()),
        };
        let cancel = CancellationToken::new();

        let topic_id = client
            .fetch_anime_topic_id(MalId::new(std::num::NonZeroU32::new(1).unwrap()), &cancel)
            .await
            .expect("failover race should recover");
        assert_eq!(topic_id, Some(505));
        assert_eq!(client.active_mirror().as_str(), good_addr.to_string());
    }

    #[test]
    fn html_entities_and_unclosed_brackets_with_russian_text_are_preserved() {
        let html = "<p>&laquo;Привет&raquo; &mdash; 2 < 3 &amp; &quot;конец&quot;</p>";
        let cleaned = clean_shikimori_comment_text(Some(html), None);
        assert_eq!(cleaned, "«Привет» — 2 < 3 & \"конец\"");

        assert_eq!(
            strip_shikimori_bbcode("[b]Жирный[/b] текст [незакрытый"),
            "Жирный текст [незакрытый"
        );
        assert!(parse_shiki_score(Some("NaN")).is_none());
        assert!(parse_shiki_score(Some("inf")).is_none());
        assert!(parse_iso8601_unix_secs_test_only("2026-02-28T12:00:00+03:00").is_some());
    }

    #[test]
    fn decodes_shiki_related_and_franchise_graph() {
        let self_mal = MalId::try_from(10u32).unwrap();
        let related_json = r#"[
          {"relation":"Sequel","anime":{"id":20,"name":"Show S2","russian":"Шоу 2","image":{"original":"/system/animes/original/20.jpg","preview":"/system/animes/preview/20.jpg"}}},
          {"relation":"Adaptation","anime":null},
          {"relation":"Other","anime":{"id":10,"name":"Self","russian":"Я","image":{"original":"/system/animes/original/10.jpg"}}},
          {"relation":"Prequel","anime":{"id":5,"name":"Show S0","russian":"Шоу 0","image":{"original":"/system/animes/original/5.jpg","preview":"/system/animes/preview/5.jpg"}}}
        ]"#
        .as_bytes();
        let rel = decode_shiki_related(related_json, "https://shikimori.io", self_mal).unwrap();
        assert_eq!(rel.len(), 2);
        assert_eq!(rel[0].relation.as_str(), "PREQUEL");
        assert_eq!(rel[0].russian_title.as_deref(), Some("Шоу 0"));
        assert_eq!(
            rel[0].cover_url.as_ref().map(SafeImageUrl::as_str),
            Some("https://shikimori.io/system/animes/original/5.jpg")
        );
        assert_eq!(rel[1].relation.as_str(), "SEQUEL");

        let franchise_json = r#"{
          "nodes": [
            {"id": 10, "name": "Сезон 1", "year": 2020, "date": 1},
            {"id": 20, "name": "Сезон 2", "year": 2021, "date": 2},
            {"id": 30, "name": "Сезон 3", "year": 2022, "date": 3},
            {"id": 5, "name": "Приквел", "year": 2019, "date": 0}
          ],
          "links": [
            {"source_id": 5, "target_id": 10, "relation": "sequel"},
            {"source_id": 10, "target_id": 20, "relation": "sequel"},
            {"source_id": 20, "target_id": 30, "relation": "sequel"}
          ]
        }"#
        .as_bytes();
        let nodes = decode_shiki_franchise(franchise_json, self_mal, 10).unwrap();
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[0].mal_id.get(), 5);
        assert_eq!(nodes[0].relation.as_str(), "PREQUEL");
        assert_eq!(nodes[1].mal_id.get(), 20);
        assert_eq!(nodes[1].relation.as_str(), "SEQUEL");
        assert_eq!(nodes[2].mal_id.get(), 30);
        assert_eq!(nodes[2].relation.as_str(), "FRANCHISE");
    }

    async fn spawn_path_router_server(
        responses: Vec<(&'static str, &'static str, &'static str, &'static str, Duration)>,
    ) -> std::net::SocketAddr {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let responses = Arc::new(responses);

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let responses = Arc::clone(&responses);
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let req_path = req
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (_, status_line, content_type, body, delay) = responses
                        .iter()
                        .find(|(p, ..)| *p == req_path)
                        .copied()
                        .unwrap_or(("/", "404 Not Found", "text/plain", "not found", Duration::ZERO));
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    let resp = format!(
                        "HTTP/1.1 {status_line}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        addr
    }

    #[tokio::test]
    async fn failover_cools_failed_origin_and_avoids_ping_pong() {
        let addr_a = spawn_path_router_server(vec![
            ("/api/animes/1", "200 OK", "application/json", r#"{"id":1,"topic_id":11}"#, Duration::ZERO),
            ("/api/animes/2", "503 Service Unavailable", "text/plain", "down", Duration::ZERO),
        ])
        .await;
        let addr_b = spawn_path_router_server(vec![
            ("/api/animes/1", "200 OK", "application/json", r#"{"id":1,"topic_id":22}"#, Duration::ZERO),
            ("/api/animes/2", "200 OK", "application/json", r#"{"id":2,"topic_id":202}"#, Duration::ZERO),
            ("/api/animes/3", "503 Service Unavailable", "text/plain", "down", Duration::ZERO),
        ])
        .await;
        let addr_c = spawn_path_router_server(vec![
            ("/api/animes/1", "200 OK", "application/json", r#"{"id":1,"topic_id":33}"#, Duration::from_millis(80)),
            ("/api/animes/3", "200 OK", "application/json", r#"{"id":3,"topic_id":303}"#, Duration::ZERO),
        ])
        .await;

        let cfg = crate::client::NetConfig {
            https_only: false,
            ..Default::default()
        };
        let net = Arc::new(NetClient::new(&cfg).unwrap());
        let client = ShikimoriClient {
            net,
            mirrors: vec![
                Box::from(addr_a.to_string()),
                Box::from(addr_b.to_string()),
                Box::from(addr_c.to_string()),
            ],
            scheme: "http",
            mirror_state: parking_lot::RwLock::new(MirrorState::new(Some(SmolStr::from(format!(
                "http://{addr_a}"
            ))))),
            resolve_mu: tokio::sync::Mutex::new(()),
            studio_cache: parking_lot::RwLock::new(StudioCache::default()),
            studios_mu: tokio::sync::Mutex::new(()),
        };
        let cancel = CancellationToken::new();

        // Fail on A -> A is cooled -> fast B wins over slower C.
        let t2 = client
            .fetch_anime_topic_id(MalId::new(std::num::NonZeroU32::new(2).unwrap()), &cancel)
            .await
            .expect("B should win after A fails");
        assert_eq!(t2, Some(202));
        assert_eq!(client.active_mirror().as_str(), addr_b.to_string());

        // Fail on B -> both A and B are cooled -> slower healthy C must win instead of ping-ponging to A.
        let t3 = client
            .fetch_anime_topic_id(MalId::new(std::num::NonZeroU32::new(3).unwrap()), &cancel)
            .await
            .expect("C should win instead of ping-ponging back to cooled A");
        assert_eq!(t3, Some(303));
        assert_eq!(client.active_mirror().as_str(), addr_c.to_string());
    }

    #[tokio::test]
    async fn resolve_origin_demotes_redirect_to_cooled_origin_and_falls_back_when_needed() {
        let (cooled_addr, _) = spawn_test_server(
            "200 OK",
            "application/json",
            r#"{"id":1,"topic_id":111}"#,
            "",
            Duration::ZERO,
        )
        .await;
        let loc_header: &'static str =
            Box::leak(format!("Location: http://{cooled_addr}/api/animes/1\r\n").into_boxed_str());
        let (redir_addr, _) =
            spawn_test_server("302 Found", "text/html", "", loc_header, Duration::ZERO).await;
        let (healthy_addr, _) = spawn_test_server(
            "200 OK",
            "application/json",
            r#"{"id":1,"topic_id":222}"#,
            "",
            Duration::from_millis(60),
        )
        .await;

        let cfg = crate::client::NetConfig {
            https_only: false,
            ..Default::default()
        };
        let net = Arc::new(NetClient::new(&cfg).unwrap());
        let client = ShikimoriClient::with_mirrors(
            net.clone(),
            "http",
            vec![
                Box::from(redir_addr.to_string()),
                Box::from(healthy_addr.to_string()),
            ],
        );
        let cooled_origin = format!("http://{cooled_addr}");
        client.invalidate_and_cool(&cooled_origin, Duration::from_secs(30));

        let cancel = CancellationToken::new();
        let resolved = client.resolve_origin(None, &cancel).await.unwrap();
        assert_eq!(resolved.as_str(), format!("http://{healthy_addr}"));

        // If the cooled redirect target is the only reachable mirror, fall back instead of failing.
        let fallback_client = ShikimoriClient::with_mirrors(
            net,
            "http",
            vec![
                Box::from(redir_addr.to_string()),
                Box::from(cooled_addr.to_string()),
            ],
        );
        fallback_client.invalidate_and_cool(&cooled_origin, Duration::from_secs(30));
        let fallback = fallback_client
            .resolve_origin(Some("http://127.0.0.1:1"), &cancel)
            .await
            .unwrap();
        assert_eq!(fallback.as_str(), cooled_origin);
    }

    #[test]
    fn transient_retry_policy_retries_resets_but_never_timeouts() {
        let reset = NetError::Transport(SmolStr::new_static(
            "error sending request: client error (SendRequest): connection error: connection reset",
        ));
        assert!(should_retry_same_origin(&reset, Duration::from_secs(3)));

        let eof = NetError::Transport(SmolStr::new_static(
            "error sending request: unexpected EOF during handshake",
        ));
        assert!(should_retry_same_origin(&eof, Duration::from_secs(2)));

        let fast_drop = NetError::Transport(SmolStr::new_static("connection refused"));
        assert!(should_retry_same_origin(&fast_drop, Duration::from_millis(50)));
        assert!(!should_retry_same_origin(&fast_drop, Duration::from_secs(2)));

        let timeout = NetError::Transport(SmolStr::new_static(
            "error sending request: operation timed out",
        ));
        assert!(!should_retry_same_origin(&timeout, Duration::from_millis(100)));
        assert!(!should_retry_same_origin(&timeout, Duration::from_secs(8)));

        let status_503 = NetError::HttpStatus {
            status: 503,
            message: SmolStr::new_static("Service Unavailable"),
        };
        assert!(!should_retry_same_origin(&status_503, Duration::from_millis(10)));
    }

    #[tokio::test]
    async fn search_with_studio_resolves_caches_and_filters_on_shikimori() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let paths_srv = Arc::clone(&paths);

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let line = String::from_utf8_lossy(&buf[..n])
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_owned();
                let req_path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                paths_srv.lock().unwrap().push(req_path.clone());

                let body = if req_path == "/api/studios" {
                    r#"[{"id":11,"name":"Madhouse","filtered_name":"Madhouse"},{"id":1,"name":"Studio Pierrot","filtered_name":"Pierrot"}]"#
                } else if req_path.starts_with("/api/animes/52991/related") {
                    r#"[]"#
                } else if req_path.starts_with("/api/animes/52991") {
                    r#"{"id":52991,"name":"Sousou no Frieren","russian":"Фрирен","kind":"tv","score":"9.2","episodes":28,"aired_on":"2023-09-29","studios":[{"id":42,"name":"Seeded Studio"}],"genres":[],"screenshots":[]}"#
                } else {
                    r#"[{"id":52991,"name":"Sousou no Frieren","russian":"Фрирен","kind":"tv","score":"9.2","episodes":28,"aired_on":"2023-09-29"}]"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let cfg = crate::client::NetConfig {
            https_only: false,
            ..Default::default()
        };
        let net = Arc::new(crate::client::NetClient::new(&cfg).unwrap());
        let client = ShikimoriClient::with_base_url(net, &format!("http://{addr}"));
        let cancel = CancellationToken::new();

        // Detail response seeds studio ID 42 directly before /api/studios is loaded.
        let mal_id = MalId::try_from(52991u32).unwrap();
        let detail = client.fetch_media_detail(mal_id, &cancel).await.unwrap();
        assert_eq!(detail.studios.as_slice(), &[SmolStr::new_static("Seeded Studio")]);

        let mut filter = SearchFilter {
            query: SmolStr::default(),
            format: None,
            season: None,
            year: None,
            genres: SmallVec::new(),
            studio: Some(SmolStr::new_static("Seeded Studio")),
            page: 1,
            sort: CatalogSort::Score,
        };
        let seeded = client.search(&filter, 24, true, &cancel).await.unwrap();
        assert_eq!(seeded.cards.len(), 1);

        // "Pierrot" triggers a single /api/studios fetch and matches "Studio Pierrot" (id=1).
        filter.studio = Some(SmolStr::new_static("Pierrot"));
        let pierrot = client.search(&filter, 24, true, &cancel).await.unwrap();
        assert_eq!(pierrot.cards.len(), 1);

        // Cached studio ID avoids re-fetching /api/studios.
        filter.studio = Some(SmolStr::new_static("Madhouse"));
        let madhouse = client.search(&filter, 24, true, &cancel).await.unwrap();
        assert_eq!(madhouse.cards.len(), 1);

        // Unknown studio returns empty without calling /api/animes.
        filter.studio = Some(SmolStr::new_static("NoSuchStudio"));
        let missing = client.search(&filter, 24, true, &cancel).await.unwrap();
        assert!(missing.cards.is_empty());
        assert!(!missing.has_more);

        let recorded = paths.lock().unwrap();
        assert_eq!(recorded.iter().filter(|p| p.as_str() == "/api/studios").count(), 1);
        assert!(recorded.iter().any(|p| p.contains("&studio=42") && p.contains("&order=ranked")));
        assert!(recorded.iter().any(|p| p.contains("&studio=1") && p.contains("&order=ranked")));
        assert!(recorded.iter().any(|p| p.contains("&studio=11") && p.contains("&order=ranked")));
        assert_eq!(recorded.iter().filter(|p| p.starts_with("/api/animes?")).count(), 3);
    }
}
