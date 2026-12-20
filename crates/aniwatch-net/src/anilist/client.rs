use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aniwatch_types::soa::{AiringTable, MediaCardTable};
use aniwatch_types::{
    CatalogSort, CatalogSource, MalId, MediaDetail, MediaId, MediaSeason, NetHealth, SearchFilter,
    SearchResults, ShelfSnapshot,
};
use reqwest::header::HeaderMap;
use reqwest::StatusCode;
use serde::Serialize;
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::client::NetClient;
use crate::error::NetError;
use crate::scheduler::RequestLane;
use crate::singleflight::Singleflight;

use super::decode::{
    decode_airing_schedule, decode_best_studio_id, decode_home_shelves, decode_media_detail,
    decode_media_details_batch, decode_search_results, decode_studio_media_page,
};
use super::queries::{
    format_to_gql, season_to_gql, AIRING_SCHEDULE_QUERY, FIND_STUDIO_QUERY, HOME_SHELVES_QUERY,
    MEDIA_DETAILS_BATCH_QUERY, MEDIA_DETAIL_QUERY, SEARCH_BY_IDS_QUERY, SEARCH_QUERY,
    STUDIO_MEDIA_QUERY,
};
use super::ANILIST_GRAPHQL_ENDPOINT;
use crate::util::studio_compact_key;

const MAX_CACHED_STUDIOS: usize = 256;

/// AniList GraphQL client with singleflight coalescing, bounded concurrency, and 429 tracking.
pub struct AniListClient {
    net: Arc<NetClient>,
    endpoint: Box<str>,
    home_flight: Singleflight<(MediaSeason, u16, u8, bool), Box<[ShelfSnapshot]>>,
    detail_flight: Singleflight<MediaId, MediaDetail>,
    studio_ids: parking_lot::RwLock<HashMap<SmolStr, NonZeroU32>>,
    rate_limit_remaining: AtomicU32,
    rate_limited_until_secs: AtomicU64,
    online: AtomicBool,
}

impl AniListClient {
    #[must_use]
    pub fn new(net: Arc<NetClient>) -> Self {
        Self::with_endpoint(net, ANILIST_GRAPHQL_ENDPOINT)
    }

    #[must_use]
    pub fn with_endpoint(net: Arc<NetClient>, endpoint: impl Into<Box<str>>) -> Self {
        Self {
            net,
            endpoint: endpoint.into(),
            home_flight: Singleflight::new(),
            detail_flight: Singleflight::new(),
            studio_ids: parking_lot::RwLock::new(HashMap::new()),
            rate_limit_remaining: AtomicU32::new(u32::MAX),
            rate_limited_until_secs: AtomicU64::new(0),
            online: AtomicBool::new(true),
        }
    }

    #[must_use]
    pub fn last_rate_limit_remaining(&self) -> Option<u32> {
        let v = self.rate_limit_remaining.load(Ordering::Relaxed);
        (v != u32::MAX).then_some(v)
    }

    #[must_use]
    pub fn health(&self) -> NetHealth {
        let now = now_unix_secs();
        let until = self.rate_limited_until_secs.load(Ordering::Relaxed);
        let retry_after_secs = until.saturating_sub(now).min(u64::from(u16::MAX)) as u16;
        NetHealth {
            online: self.online.load(Ordering::Relaxed),
            anilist_rate_limited: retry_after_secs > 0,
            anilist_blocked: false,
            active_source: CatalogSource::AniList,
            retry_after_secs,
            in_flight: self.net.in_flight(),
        }
    }

    /// Fetches Trending, Seasonal, and Popular shelves in a single batched GraphQL HTTP request.
    pub async fn fetch_home_shelves(
        &self,
        season: MediaSeason,
        season_year: u16,
        per_page: u8,
        censored: bool,
        cancel: &CancellationToken,
    ) -> Result<Box<[ShelfSnapshot]>, NetError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Vars {
            season: &'static str,
            season_year: u16,
            per_page: u8,
            #[serde(skip_serializing_if = "Option::is_none")]
            is_adult: Option<bool>,
        }

        let per_page = per_page.clamp(1, 50);
        let key = (season, season_year, per_page, censored);

        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(NetError::Cancelled),
            res = self.home_flight.execute(key, async {
                let vars = Vars {
                    season: season_to_gql(season),
                    season_year,
                    per_page,
                    is_adult: censored.then_some(false),
                };
                let bytes = self
                    .post_graphql(HOME_SHELVES_QUERY, &vars, cancel)
                    .await?;
                decode_home_shelves(&bytes)
            }) => res,
        }
    }

    /// Searches anime using compact card projections on the critical API lane.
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

    /// Searches anime using compact card projections on the background API lane.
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
        let trimmed_studio = filter
            .studio
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(studio) = trimmed_studio {
            return self
                .search_by_studio(studio, filter, per_page, censored, cancel)
                .await;
        }

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Vars<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            search: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            format: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            season: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            season_year: Option<u16>,
            #[serde(skip_serializing_if = "Option::is_none")]
            genre_in: Option<&'a [SmolStr]>,
            #[serde(skip_serializing_if = "Option::is_none")]
            is_adult: Option<bool>,
            sort: &'static [&'static str],
            page: u16,
            per_page: u8,
        }

        let trimmed = filter.query.trim();
        let sort: &'static [&'static str] = if !trimmed.is_empty() && filter.sort == CatalogSort::Popularity {
            &["SEARCH_MATCH"]
        } else {
            match filter.sort {
                CatalogSort::Popularity => &["POPULARITY_DESC"],
                CatalogSort::Score => &["SCORE_DESC"],
                CatalogSort::Trending => &["TRENDING_DESC"],
                CatalogSort::Newest => &["START_DATE_DESC"],
            }
        };
        let page = filter.page.max(1);
        let vars = Vars {
            search: (!trimmed.is_empty()).then_some(trimmed),
            format: filter.format.and_then(format_to_gql),
            season: filter.season.map(season_to_gql),
            season_year: filter.year,
            genre_in: (!filter.genres.is_empty()).then_some(filter.genres.as_slice()),
            is_adult: censored.then_some(false),
            sort,
            page,
            per_page: per_page.clamp(1, 50),
        };

        let bytes = self
            .post_graphql_with_lane(SEARCH_QUERY, &vars, lane, cancel)
            .await?;
        let mut results = decode_search_results(&bytes, filter.query.clone())?;
        results.page = page;
        Ok(results)
    }

    async fn resolve_studio_id(
        &self,
        studio_name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<NonZeroU32>, NetError> {
        let key = SmolStr::from(studio_compact_key(studio_name));
        if !key.is_empty() {
            if let Some(&id) = self.studio_ids.read().get(&key) {
                return Ok(Some(id));
            }
        }

        #[derive(Serialize)]
        struct Vars<'a> {
            search: &'a str,
        }

        let bytes = self
            .post_graphql(FIND_STUDIO_QUERY, &Vars { search: studio_name }, cancel)
            .await?;
        let resolved = decode_best_studio_id(&bytes, studio_name)?;
        if let Some(id) = resolved {
            if !key.is_empty() {
                let mut cache = self.studio_ids.write();
                if cache.len() >= MAX_CACHED_STUDIOS {
                    cache.clear();
                }
                cache.insert(key, id);
            }
        }
        Ok(resolved)
    }

    async fn search_by_studio(
        &self,
        studio_name: &str,
        filter: &SearchFilter,
        per_page: u8,
        censored: bool,
        cancel: &CancellationToken,
    ) -> Result<SearchResults, NetError> {
        let page = filter.page.max(1);
        let Some(studio_id) = self.resolve_studio_id(studio_name, cancel).await? else {
            return Ok(SearchResults {
                query: filter.query.clone(),
                cards: MediaCardTable::new(),
                has_more: false,
                page,
            });
        };

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Vars {
            id: u32,
            sort: &'static [&'static str],
            page: u16,
            per_page: u8,
        }

        let has_extra_filters = !filter.query.trim().is_empty()
            || filter.format.is_some()
            || filter.season.is_some()
            || filter.year.is_some()
            || !filter.genres.is_empty();
        let req_per_page = if has_extra_filters {
            50
        } else {
            per_page.clamp(1, 50)
        };
        let sort: &'static [&'static str] = match filter.sort {
            CatalogSort::Popularity => &["POPULARITY_DESC"],
            CatalogSort::Score => &["SCORE_DESC"],
            CatalogSort::Trending => &["TRENDING_DESC"],
            CatalogSort::Newest => &["START_DATE_DESC"],
        };
        let vars = Vars {
            id: studio_id.get(),
            sort,
            page,
            per_page: req_per_page,
        };
        let bytes = self.post_graphql(STUDIO_MEDIA_QUERY, &vars, cancel).await?;
        decode_studio_media_page(&bytes, filter, censored)
    }

    /// Searches AniList anime restricted to an explicit set of AniList `MediaId`s.
    ///
    /// Never passes `SEARCH_MATCH` in `sort`, since AniList requires `search` for that sort mode.
    pub async fn search_by_ids(
        &self,
        filter: &SearchFilter,
        ids: &[MediaId],
        per_page: u8,
        censored: bool,
        cancel: &CancellationToken,
    ) -> Result<SearchResults, NetError> {
        let page = filter.page.max(1);
        if ids.is_empty() {
            return Ok(SearchResults {
                query: filter.query.clone(),
                cards: MediaCardTable::new(),
                has_more: false,
                page,
            });
        }

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Vars<'a> {
            id_in: &'a [u32],
            #[serde(skip_serializing_if = "Option::is_none")]
            format: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            season: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            season_year: Option<u16>,
            #[serde(skip_serializing_if = "Option::is_none")]
            genre_in: Option<&'a [SmolStr]>,
            #[serde(skip_serializing_if = "Option::is_none")]
            is_adult: Option<bool>,
            sort: &'static [&'static str],
            page: u16,
            per_page: u8,
        }

        let raw_ids: Vec<u32> = ids.iter().map(|id| id.get()).collect();
        let sort: &'static [&'static str] = match filter.sort {
            CatalogSort::Popularity => &["POPULARITY_DESC"],
            CatalogSort::Score => &["SCORE_DESC"],
            CatalogSort::Trending => &["TRENDING_DESC"],
            CatalogSort::Newest => &["START_DATE_DESC"],
        };
        let vars = Vars {
            id_in: &raw_ids,
            format: filter.format.and_then(format_to_gql),
            season: filter.season.map(season_to_gql),
            season_year: filter.year,
            genre_in: (!filter.genres.is_empty()).then_some(filter.genres.as_slice()),
            is_adult: censored.then_some(false),
            sort,
            page,
            per_page: per_page.clamp(1, 50),
        };

        let bytes = self
            .post_graphql(SEARCH_BY_IDS_QUERY, &vars, cancel)
            .await?;
        let mut results = decode_search_results(&bytes, filter.query.clone())?;
        results.page = page;
        Ok(results)
    }

    /// Resolves a batch of MAL IDs into AniList cards (always requesting `page: 1`).
    pub async fn fetch_cards_by_mal_ids(
        &self,
        mal_ids: &[MalId],
        season: Option<MediaSeason>,
        censored: bool,
        cancel: &CancellationToken,
    ) -> Result<MediaCardTable, NetError> {
        self.fetch_cards_by_mal_ids_with_lane(
            mal_ids,
            season,
            censored,
            RequestLane::ApiCritical,
            cancel,
        )
        .await
    }

    /// Resolves a batch of MAL IDs on the background API lane (for franchise enrichment).
    pub async fn fetch_cards_by_mal_ids_background(
        &self,
        mal_ids: &[MalId],
        season: Option<MediaSeason>,
        censored: bool,
        cancel: &CancellationToken,
    ) -> Result<MediaCardTable, NetError> {
        self.fetch_cards_by_mal_ids_with_lane(
            mal_ids,
            season,
            censored,
            RequestLane::ApiBackground,
            cancel,
        )
        .await
    }

    async fn fetch_cards_by_mal_ids_with_lane(
        &self,
        mal_ids: &[MalId],
        season: Option<MediaSeason>,
        censored: bool,
        lane: RequestLane,
        cancel: &CancellationToken,
    ) -> Result<MediaCardTable, NetError> {
        if mal_ids.is_empty() {
            return Ok(MediaCardTable::new());
        }

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Vars<'a> {
            id_mal_in: &'a [u32],
            #[serde(skip_serializing_if = "Option::is_none")]
            season: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            is_adult: Option<bool>,
            sort: &'static [&'static str],
            page: u16,
            per_page: u8,
        }

        let raw_mal_ids: Vec<u32> = mal_ids.iter().map(|id| id.get()).collect();
        let per_page = u8::try_from(raw_mal_ids.len()).unwrap_or(50).clamp(1, 50);
        let vars = Vars {
            id_mal_in: &raw_mal_ids,
            season: season.map(season_to_gql),
            is_adult: censored.then_some(false),
            sort: &["POPULARITY_DESC"],
            page: 1,
            per_page,
        };

        let bytes = self
            .post_graphql_with_lane(SEARCH_BY_IDS_QUERY, &vars, lane, cancel)
            .await?;
        let results = decode_search_results(&bytes, SmolStr::default())?;
        Ok(results.cards)
    }

    /// Fetches full details for a single anime by [`MediaId`].
    pub async fn fetch_media_detail(
        &self,
        id: MediaId,
        cancel: &CancellationToken,
    ) -> Result<MediaDetail, NetError> {
        #[derive(Serialize)]
        struct Vars {
            id: u32,
        }

        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(NetError::Cancelled),
            res = self.detail_flight.execute(id, async {
                let vars = Vars { id: id.get() };
                let bytes = self
                    .post_graphql(MEDIA_DETAIL_QUERY, &vars, cancel)
                    .await?;
                decode_media_detail(&bytes)
            }) => res,
        }
    }

    /// Fetches full details for multiple anime in a single GraphQL request on the background lane.
    pub async fn fetch_media_details_batch(
        &self,
        ids: &[MediaId],
        cancel: &CancellationToken,
    ) -> Result<Vec<MediaDetail>, NetError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Vars<'a> {
            id_in: &'a [u32],
            per_page: u8,
        }

        let mut raw_ids: Vec<u32> = Vec::with_capacity(ids.len().min(50));
        for id in ids {
            let v = id.get();
            if !raw_ids.contains(&v) {
                raw_ids.push(v);
                if raw_ids.len() == 50 {
                    break;
                }
            }
        }
        let per_page = u8::try_from(raw_ids.len()).unwrap_or(50).clamp(1, 50);
        let vars = Vars {
            id_in: &raw_ids,
            per_page,
        };
        let bytes = self
            .post_graphql_with_lane(
                MEDIA_DETAILS_BATCH_QUERY,
                &vars,
                RequestLane::ApiBackground,
                cancel,
            )
            .await?;
        decode_media_details_batch(&bytes)
    }

    /// Fetches airing schedule entries within `[from_sec, to_sec]`.
    pub async fn fetch_airing_schedule(
        &self,
        from_sec: i64,
        to_sec: i64,
        page: u16,
        per_page: u8,
        censored: bool,
        cancel: &CancellationToken,
    ) -> Result<AiringTable, NetError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Vars {
            from: i64,
            to: i64,
            page: u16,
            per_page: u8,
        }

        let vars = Vars {
            from: from_sec,
            to: to_sec,
            page: page.max(1),
            per_page: per_page.clamp(1, 50),
        };
        let bytes = self
            .post_graphql(AIRING_SCHEDULE_QUERY, &vars, cancel)
            .await?;
        decode_airing_schedule(&bytes, censored)
    }

    async fn post_graphql<V: Serialize>(
        &self,
        query: &'static str,
        variables: &V,
        cancel: &CancellationToken,
    ) -> Result<bytes::Bytes, NetError> {
        self.post_graphql_with_lane(query, variables, RequestLane::ApiCritical, cancel)
            .await
    }

    async fn post_graphql_with_lane<V: Serialize>(
        &self,
        query: &'static str,
        variables: &V,
        lane: RequestLane,
        cancel: &CancellationToken,
    ) -> Result<bytes::Bytes, NetError> {
        let now = now_unix_secs();
        let until = self.rate_limited_until_secs.load(Ordering::Relaxed);
        if until > now {
            return Err(NetError::RateLimited {
                retry_after_secs: until.saturating_sub(now).max(1),
            });
        }

        let mut body = Vec::with_capacity(query.len() + 256);
        encode_graphql_body_into(query, variables, &mut body)?;
        let endpoint = self.endpoint.as_ref();
        let max_bytes = self.net.max_json_bytes();

        self.net
            .scheduler()
            .run(lane, cancel, || async {
                let resp = match self
                    .net
                    .http()
                    .post(endpoint)
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .header(reqwest::header::ACCEPT, "application/json")
                    .body(body)
                    .send()
                    .await
                {
                    Ok(r) => {
                        self.online.store(true, Ordering::Relaxed);
                        r
                    }
                    Err(err) => {
                        if err.is_connect() || err.is_timeout() {
                            self.online.store(false, Ordering::Relaxed);
                        }
                        return Err(NetError::from(err));
                    }
                };

                let rl = parse_rate_limit_headers(resp.headers());
                if let Some(rem) = rl.remaining {
                    self.rate_limit_remaining.store(rem, Ordering::Relaxed);
                }

                let status = resp.status();
                if status == StatusCode::TOO_MANY_REQUESTS {
                    let retry_after_secs = rl.retry_after_secs.unwrap_or(60).max(1);
                    let until = now_unix_secs().saturating_add(retry_after_secs);
                    self.rate_limited_until_secs.store(until, Ordering::Relaxed);
                    return Err(NetError::RateLimited { retry_after_secs });
                }

                if !status.is_success() {
                    return Err(NetError::HttpStatus {
                        status: status.as_u16(),
                        message: status.canonical_reason().unwrap_or("HTTP error").into(),
                    });
                }

                self.rate_limited_until_secs.store(0, Ordering::Relaxed);
                NetClient::read_response_limited(resp, max_bytes).await
            })
            .await
    }
}

/// Parsed rate-limit metadata from HTTP response headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RateLimitHeaders {
    pub remaining: Option<u32>,
    pub retry_after_secs: Option<u64>,
}

/// Encodes a GraphQL `{ "query": ..., "variables": ... }` JSON payload into `buf`,
/// clearing `buf` first while preserving its capacity.
pub fn encode_graphql_body_into<V: Serialize>(
    query: &str,
    variables: &V,
    buf: &mut Vec<u8>,
) -> Result<(), NetError> {
    #[derive(Serialize)]
    struct GraphQlBody<'a, V: Serialize> {
        query: &'a str,
        variables: &'a V,
    }

    buf.clear();
    serde_json::to_writer(&mut *buf, &GraphQlBody { query, variables })?;
    Ok(())
}

#[must_use]
pub fn parse_rate_limit_headers(headers: &HeaderMap) -> RateLimitHeaders {
    let remaining = headers
        .get("x-ratelimit-remaining")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u32>().ok());

    let retry_after_secs = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());

    RateLimitHeaders {
        remaining,
        retry_after_secs,
    }
}

/// Builds [`NetError::RateLimited`] from HTTP 429 headers (defaulting `retry_after_secs` to 60 if absent).
#[must_use]
pub fn rate_limit_error_from_headers(headers: &HeaderMap) -> (NetError, Option<u32>) {
    let parsed = parse_rate_limit_headers(headers);
    let retry_after_secs = parsed.retry_after_secs.unwrap_or(60).max(1);
    (NetError::RateLimited { retry_after_secs }, parsed.remaining)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
