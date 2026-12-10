use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aniwatch_types::soa::{AiringTable, MediaCardTable};
use aniwatch_types::{
    CatalogSource, CharacterCard, EpisodeNumber, MalId, MediaCard, MediaDetail, MediaFormat,
    MediaId, MediaSeason, NetHealth, RelatedMedia, SafeImageUrl, Score100, SearchFilter,
    SearchResults, ShelfKind, ShelfSnapshot,
};
use bytes::BytesMut;
use reqwest::header::HeaderMap;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::client::NetClient;
use crate::error::NetError;
use crate::scheduler::RequestLane;
use crate::singleflight::Singleflight;

pub const ANILIST_GRAPHQL_ENDPOINT: &str = "https://graphql.anilist.co";

/// Compact card fragment: intentionally omits heavy `tags`, `relations`, `description`, and `studios`.
const CARD_FRAGMENT: &str = r#"
fragment CardFields on Media {
  id
  idMal
  title { romaji english native }
  coverImage { medium large extraLarge }
  genres
  episodes
  seasonYear
  averageScore
  format
}
"#;

const HOME_SHELVES_QUERY: &str = concat!(
    r#"
query HomeShelves($season: MediaSeason, $seasonYear: Int, $perPage: Int) {
  trending: Page(page: 1, perPage: $perPage) {
    pageInfo { hasNextPage }
    media(type: ANIME, sort: TRENDING_DESC, isAdult: false) {
      ...CardFields
    }
  }
  seasonal: Page(page: 1, perPage: $perPage) {
    pageInfo { hasNextPage }
    media(type: ANIME, season: $season, seasonYear: $seasonYear, sort: POPULARITY_DESC, isAdult: false) {
      ...CardFields
    }
  }
  popular: Page(page: 1, perPage: $perPage) {
    pageInfo { hasNextPage }
    media(type: ANIME, sort: SCORE_DESC, isAdult: false) {
      ...CardFields
    }
  }
}
"#,
    r#"
fragment CardFields on Media {
  id
  idMal
  title { romaji english native }
  coverImage { medium large extraLarge }
  genres
  episodes
  seasonYear
  averageScore
  format
}
"#
);

const SEARCH_QUERY: &str = r#"
query SearchAnime(
  $search: String,
  $format: MediaFormat,
  $season: MediaSeason,
  $seasonYear: Int,
  $genreIn: [String],
  $page: Int,
  $perPage: Int
) {
  Page(page: $page, perPage: $perPage) {
    pageInfo { hasNextPage }
    media(
      type: ANIME,
      search: $search,
      format: $format,
      season: $season,
      seasonYear: $seasonYear,
      genre_in: $genreIn,
      isAdult: false,
      sort: SEARCH_MATCH
    ) {
      ...CardFields
    }
  }
}
fragment CardFields on Media {
  id
  idMal
  title { romaji english native }
  coverImage { medium large extraLarge }
  genres
  episodes
  seasonYear
  averageScore
  format
}
"#;

const MEDIA_DETAIL_QUERY: &str = r#"
query MediaDetail($id: Int!) {
  Media(id: $id, type: ANIME) {
    ...CardFields
    bannerImage
    description(asHtml: false)
    studios(isMain: true) {
      nodes { name }
    }
    tags { name rank }
    duration
    season
    isAdult
    relations {
      edges {
        relationType(version: 2)
        node {
          id
          idMal
          type
          title { romaji english native }
          coverImage { medium }
        }
      }
    }
    characters(sort: ROLE, perPage: 12) {
      edges {
        role
        node {
          name { full native }
          image { medium }
        }
        voiceActors(language: JAPANESE, sort: RELEVANCE) {
          name { full }
        }
      }
    }
  }
}
fragment CardFields on Media {
  id
  idMal
  title { romaji english native }
  coverImage { medium large extraLarge }
  genres
  episodes
  seasonYear
  averageScore
  format
}
"#;

const AIRING_SCHEDULE_QUERY: &str = r#"
query AiringSchedule($from: Int, $to: Int, $page: Int, $perPage: Int) {
  Page(page: $page, perPage: $perPage) {
    pageInfo { hasNextPage }
    airingSchedules(airingAt_greater: $from, airingAt_lesser: $to, sort: TIME) {
      episode
      airingAt
      media {
        id
        isAdult
        title { romaji english native }
        coverImage { medium }
      }
    }
  }
}
"#;

/// Keep `CARD_FRAGMENT` referenced so dead_code lint never triggers if used in tests.
const _: &str = CARD_FRAGMENT;

/// AniList GraphQL client with singleflight coalescing, bounded concurrency, and 429 tracking.
pub struct AniListClient {
    net: Arc<NetClient>,
    endpoint: Box<str>,
    home_flight: Singleflight<(MediaSeason, u16, u8), Box<[ShelfSnapshot]>>,
    detail_flight: Singleflight<MediaId, MediaDetail>,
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
        cancel: &CancellationToken,
    ) -> Result<Box<[ShelfSnapshot]>, NetError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Vars {
            season: &'static str,
            season_year: u16,
            per_page: u8,
        }

        let per_page = per_page.clamp(1, 50);
        let key = (season, season_year, per_page);

        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(NetError::Cancelled),
            res = self.home_flight.execute(key, async {
                let vars = Vars {
                    season: season_to_gql(season),
                    season_year,
                    per_page,
                };
                let bytes = self
                    .post_graphql(HOME_SHELVES_QUERY, &vars, cancel)
                    .await?;
                decode_home_shelves(&bytes)
            }) => res,
        }
    }

    /// Searches anime using compact card projections.
    pub async fn search(
        &self,
        filter: &SearchFilter,
        per_page: u8,
        cancel: &CancellationToken,
    ) -> Result<SearchResults, NetError> {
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
            page: u16,
            per_page: u8,
        }

        let trimmed = filter.query.trim();
        let vars = Vars {
            search: (!trimmed.is_empty()).then_some(trimmed),
            format: filter.format.and_then(format_to_gql),
            season: filter.season.map(season_to_gql),
            season_year: filter.year,
            genre_in: (!filter.genres.is_empty()).then_some(filter.genres.as_slice()),
            page: filter.page.max(1),
            per_page: per_page.clamp(1, 50),
        };

        let bytes = self.post_graphql(SEARCH_QUERY, &vars, cancel).await?;
        decode_search_results(&bytes, filter.query.clone())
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

    /// Fetches airing schedule entries within `[from_sec, to_sec]`.
    pub async fn fetch_airing_schedule(
        &self,
        from_sec: i64,
        to_sec: i64,
        page: u16,
        per_page: u8,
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
        decode_airing_schedule(&bytes)
    }

    async fn post_graphql<V: Serialize>(
        &self,
        query: &'static str,
        variables: &V,
        cancel: &CancellationToken,
    ) -> Result<bytes::Bytes, NetError> {
        #[derive(Serialize)]
        struct GraphQlBody<'a, V: Serialize> {
            query: &'static str,
            variables: &'a V,
        }

        let body = serde_json::to_vec(&GraphQlBody { query, variables })?;
        let endpoint = self.endpoint.as_ref();
        let max_bytes = self.net.max_json_bytes();

        self.net
            .scheduler()
            .run(RequestLane::ApiCritical, cancel, || async {
                let mut resp = match self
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

                if let Some(len) = resp.content_length() {
                    if len as usize > max_bytes {
                        return Err(NetError::ResponseTooLarge { limit: max_bytes });
                    }
                }

                let cap = resp
                    .content_length()
                    .and_then(|l| usize::try_from(l).ok())
                    .map_or(8192, |l| l.min(max_bytes));
                let mut buf = BytesMut::with_capacity(cap);
                while let Some(chunk) = resp.chunk().await? {
                    if buf.len().saturating_add(chunk.len()) > max_bytes {
                        return Err(NetError::ResponseTooLarge { limit: max_bytes });
                    }
                    buf.extend_from_slice(&chunk);
                }
                Ok(buf.freeze())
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

/// Extracts `X-RateLimit-Remaining` and `Retry-After` from HTTP headers.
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

const fn season_to_gql(season: MediaSeason) -> &'static str {
    match season {
        MediaSeason::Winter => "WINTER",
        MediaSeason::Spring => "SPRING",
        MediaSeason::Summer => "SUMMER",
        MediaSeason::Fall => "FALL",
    }
}

const fn format_to_gql(format: MediaFormat) -> Option<&'static str> {
    match format {
        MediaFormat::Tv => Some("TV"),
        MediaFormat::TvShort => Some("TV_SHORT"),
        MediaFormat::Movie => Some("MOVIE"),
        MediaFormat::Special => Some("SPECIAL"),
        MediaFormat::Ova => Some("OVA"),
        MediaFormat::Ona => Some("ONA"),
        MediaFormat::Music => Some("MUSIC"),
        MediaFormat::Unknown => None,
    }
}

fn parse_format(raw: Option<&str>) -> MediaFormat {
    match raw {
        Some("TV") => MediaFormat::Tv,
        Some("TV_SHORT") => MediaFormat::TvShort,
        Some("MOVIE") => MediaFormat::Movie,
        Some("SPECIAL") => MediaFormat::Special,
        Some("OVA") => MediaFormat::Ova,
        Some("ONA") => MediaFormat::Ona,
        Some("MUSIC") => MediaFormat::Music,
        _ => MediaFormat::Unknown,
    }
}

fn parse_season(raw: Option<&str>) -> Option<MediaSeason> {
    match raw {
        Some("WINTER") => Some(MediaSeason::Winter),
        Some("SPRING") => Some(MediaSeason::Spring),
        Some("SUMMER") => Some(MediaSeason::Summer),
        Some("FALL") => Some(MediaSeason::Fall),
        _ => None,
    }
}

// --- Zero-copy / borrowing GraphQL JSON decoders ---

#[derive(Deserialize)]
struct GqlEnvelope<'a, T> {
    data: Option<T>,
    #[serde(default, borrow)]
    errors: Vec<GqlErrorItem<'a>>,
}

#[derive(Deserialize)]
struct GqlErrorItem<'a> {
    #[serde(borrow)]
    message: Cow<'a, str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPageInfo {
    #[serde(default)]
    has_next_page: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMediaPage<'a> {
    page_info: Option<RawPageInfo>,
    #[serde(default, borrow)]
    media: Vec<RawMedia<'a>>,
}

#[derive(Deserialize)]
struct RawTitle<'a> {
    #[serde(borrow)]
    romaji: Option<Cow<'a, str>>,
    #[serde(borrow)]
    english: Option<Cow<'a, str>>,
    #[serde(borrow)]
    native: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCoverImage<'a> {
    #[serde(borrow)]
    medium: Option<Cow<'a, str>>,
    #[serde(borrow)]
    large: Option<Cow<'a, str>>,
    #[serde(borrow)]
    extra_large: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMedia<'a> {
    id: u32,
    id_mal: Option<u32>,
    #[serde(borrow)]
    title: Option<RawTitle<'a>>,
    #[serde(borrow)]
    cover_image: Option<RawCoverImage<'a>>,
    #[serde(default, borrow)]
    genres: Vec<Cow<'a, str>>,
    episodes: Option<u16>,
    season_year: Option<u16>,
    average_score: Option<u16>,
    #[serde(borrow)]
    format: Option<Cow<'a, str>>,
    // Detail-only optional fields:
    #[serde(borrow)]
    banner_image: Option<Cow<'a, str>>,
    #[serde(borrow)]
    description: Option<Cow<'a, str>>,
    #[serde(borrow)]
    studios: Option<RawStudioConn<'a>>,
    #[serde(default, borrow)]
    tags: Vec<RawTag<'a>>,
    duration: Option<u16>,
    #[serde(borrow)]
    season: Option<Cow<'a, str>>,
    #[serde(default)]
    is_adult: bool,
    #[serde(default, borrow)]
    relations: Option<RawRelationsConn<'a>>,
    #[serde(default, borrow)]
    characters: Option<RawCharactersConn<'a>>,
}

#[derive(Deserialize)]
struct RawRelationsConn<'a> {
    #[serde(default, borrow)]
    edges: Vec<RawRelationEdge<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRelationEdge<'a> {
    #[serde(borrow)]
    relation_type: Option<Cow<'a, str>>,
    #[serde(borrow)]
    node: Option<RawRelationNode<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRelationNode<'a> {
    id: u32,
    id_mal: Option<u32>,
    #[serde(rename = "type", borrow)]
    media_type: Option<Cow<'a, str>>,
    #[serde(borrow)]
    title: Option<RawTitle<'a>>,
    #[serde(borrow)]
    cover_image: Option<RawCoverImage<'a>>,
}

#[derive(Deserialize)]
struct RawCharactersConn<'a> {
    #[serde(default, borrow)]
    edges: Vec<RawCharacterEdge<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCharacterEdge<'a> {
    #[serde(borrow)]
    role: Option<Cow<'a, str>>,
    #[serde(borrow)]
    node: Option<RawCharacterNode<'a>>,
    #[serde(default, borrow)]
    voice_actors: Vec<RawVoiceActor<'a>>,
}

#[derive(Deserialize)]
struct RawCharacterNode<'a> {
    #[serde(borrow)]
    name: Option<RawPersonName<'a>>,
    #[serde(borrow)]
    image: Option<RawCharImage<'a>>,
}

#[derive(Deserialize)]
struct RawPersonName<'a> {
    #[serde(borrow)]
    full: Option<Cow<'a, str>>,
    #[serde(borrow)]
    native: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawCharImage<'a> {
    #[serde(borrow)]
    medium: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawVoiceActor<'a> {
    #[serde(borrow)]
    name: Option<RawPersonName<'a>>,
}

#[derive(Deserialize)]
struct RawStudioConn<'a> {
    #[serde(default, borrow)]
    nodes: Vec<RawStudio<'a>>,
}

#[derive(Deserialize)]
struct RawStudio<'a> {
    #[serde(borrow)]
    name: Cow<'a, str>,
}

#[derive(Deserialize)]
struct RawTag<'a> {
    #[serde(borrow)]
    name: Cow<'a, str>,
}

fn check_gql_data<'a, T>(env: GqlEnvelope<'a, T>) -> Result<T, NetError> {
    if let Some(first_err) = env.errors.first() {
        return Err(NetError::GraphQl(SmolStr::from(first_err.message.as_ref())));
    }
    env.data
        .ok_or_else(|| NetError::GraphQl(SmolStr::new_static("missing GraphQL data field")))
}

fn convert_card(raw: &RawMedia<'_>) -> Option<MediaCard> {
    let id = MediaId::try_from(raw.id).ok()?;
    let mal_id = raw.id_mal.and_then(|v| MalId::try_from(v).ok());

    let title_str = raw
        .title
        .as_ref()
        .and_then(|t| {
            t.english
                .as_deref()
                .or(t.romaji.as_deref())
                .or(t.native.as_deref())
        })
        .unwrap_or("Untitled");

    let thumb_url = raw
        .cover_image
        .as_ref()
        .and_then(|c| c.medium.as_deref())
        .and_then(|u| SafeImageUrl::try_from(u).ok());
    let cover_url = raw
        .cover_image
        .as_ref()
        .and_then(|c| c.large.as_deref().or(c.extra_large.as_deref()))
        .and_then(|u| SafeImageUrl::try_from(u).ok());

    let genres: Arc<[SmolStr]> = raw
        .genres
        .iter()
        .map(|g| SmolStr::from(g.as_ref()))
        .collect::<Vec<_>>()
        .into();

    let score = raw
        .average_score
        .and_then(|v| Score100::try_from(v).ok());

    Some(MediaCard {
        id,
        mal_id,
        title: SmolStr::from(title_str),
        thumb_url,
        cover_url,
        genres,
        episodes: raw.episodes,
        year: raw.season_year,
        score,
        format: parse_format(raw.format.as_deref()),
        watch_status: None,
    })
}

fn convert_page_to_shelf(
    kind: ShelfKind,
    title: &'static str,
    page: RawMediaPage<'_>,
) -> ShelfSnapshot {
    let mut cards = MediaCardTable::with_capacity(page.media.len());
    for raw in &page.media {
        if let Some(card) = convert_card(raw) {
            cards.push(card, None);
        }
    }
    ShelfSnapshot {
        kind,
        title: SmolStr::new_static(title),
        cards,
        has_more: page.page_info.is_some_and(|p| p.has_next_page),
    }
}

/// Decodes the batched Home GraphQL JSON response into 3 [`ShelfSnapshot`]s.
pub fn decode_home_shelves(json_bytes: &[u8]) -> Result<Box<[ShelfSnapshot]>, NetError> {
    #[derive(Deserialize)]
    struct HomeData<'a> {
        #[serde(borrow)]
        trending: RawMediaPage<'a>,
        #[serde(borrow)]
        seasonal: RawMediaPage<'a>,
        #[serde(borrow)]
        popular: RawMediaPage<'a>,
    }

    let env: GqlEnvelope<'_, HomeData<'_>> = serde_json::from_slice(json_bytes)?;
    let data = check_gql_data(env)?;

    Ok(vec![
        convert_page_to_shelf(ShelfKind::Trending, "Trending Now", data.trending),
        convert_page_to_shelf(ShelfKind::Airing, "This Season", data.seasonal),
        convert_page_to_shelf(ShelfKind::Top, "Top Rated", data.popular),
    ]
    .into_boxed_slice())
}

/// Decodes a search GraphQL JSON response into [`SearchResults`].
pub fn decode_search_results(
    json_bytes: &[u8],
    query: SmolStr,
) -> Result<SearchResults, NetError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct SearchData<'a> {
        #[serde(borrow)]
        page: RawMediaPage<'a>,
    }

    let env: GqlEnvelope<'_, SearchData<'_>> = serde_json::from_slice(json_bytes)?;
    let data = check_gql_data(env)?;

    let mut cards = MediaCardTable::with_capacity(data.page.media.len());
    for raw in &data.page.media {
        if let Some(card) = convert_card(raw) {
            cards.push(card, None);
        }
    }

    Ok(SearchResults {
        query,
        cards,
        has_more: data.page.page_info.is_some_and(|p| p.has_next_page),
    })
}

/// Decodes a Media Detail GraphQL JSON response into [`MediaDetail`].
pub fn decode_media_detail(json_bytes: &[u8]) -> Result<MediaDetail, NetError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct DetailData<'a> {
        #[serde(borrow)]
        media: Option<RawMedia<'a>>,
    }

    let env: GqlEnvelope<'_, DetailData<'_>> = serde_json::from_slice(json_bytes)?;
    let data = check_gql_data(env)?;
    let raw = data
        .media
        .ok_or_else(|| NetError::GraphQl(SmolStr::new_static("media not found")))?;

    let card = convert_card(&raw)
        .ok_or_else(|| NetError::GraphQl(SmolStr::new_static("invalid media id")))?;
    let native_title = raw
        .title
        .as_ref()
        .and_then(|t| t.native.as_deref())
        .map(SmolStr::from);
    let banner_url = raw
        .banner_image
        .as_deref()
        .and_then(|u| SafeImageUrl::try_from(u).ok());
    let description: Box<str> = raw.description.as_deref().unwrap_or("").into();

    let mut studios: SmallVec<[SmolStr; 4]> = SmallVec::new();
    if let Some(conn) = raw.studios {
        for node in conn.nodes.into_iter().take(4) {
            studios.push(SmolStr::from(node.name.as_ref()));
        }
    }

    let tags: Box<[SmolStr]> = raw
        .tags
        .into_iter()
        .map(|t| SmolStr::from(t.name.as_ref()))
        .collect::<Vec<_>>()
        .into_boxed_slice();

    let season = parse_season(raw.season.as_deref());
    let is_adult = raw.is_adult;

    let related: Box<[RelatedMedia]> = raw
        .relations
        .map(|conn| {
            conn.edges
                .into_iter()
                .filter_map(|edge| {
                    let node = edge.node?;
                    if node.media_type.as_deref() != Some("ANIME") {
                        return None;
                    }
                    let id = MediaId::try_from(node.id).ok()?;
                    let mal_id = node.id_mal.and_then(|v| MalId::try_from(v).ok());
                    let title = node
                        .title
                        .as_ref()
                        .and_then(|t| {
                            t.english
                                .as_deref()
                                .or(t.romaji.as_deref())
                                .or(t.native.as_deref())
                        })
                        .unwrap_or("Untitled");
                    let thumb_url = node
                        .cover_image
                        .as_ref()
                        .and_then(|c| c.medium.as_deref())
                        .and_then(|u| SafeImageUrl::try_from(u).ok());
                    Some(RelatedMedia {
                        id,
                        mal_id,
                        title: SmolStr::from(title),
                        relation: SmolStr::from(edge.relation_type.as_deref().unwrap_or("RELATED")),
                        thumb_url,
                    })
                })
                .take(12)
                .collect::<Vec<_>>()
                .into_boxed_slice()
        })
        .unwrap_or_else(|| Box::new([]));

    let characters: Box<[CharacterCard]> = raw
        .characters
        .map(|conn| {
            conn.edges
                .into_iter()
                .filter_map(|edge| {
                    let node = edge.node?;
                    let name = node
                        .name
                        .as_ref()
                        .and_then(|n| n.full.as_deref().or(n.native.as_deref()))
                        .unwrap_or("Unknown");
                    let actor = edge
                        .voice_actors
                        .first()
                        .and_then(|va| va.name.as_ref())
                        .and_then(|n| n.full.as_deref())
                        .map(SmolStr::from);
                    let image_url = node
                        .image
                        .as_ref()
                        .and_then(|img| img.medium.as_deref())
                        .and_then(|u| SafeImageUrl::try_from(u).ok());
                    Some(CharacterCard {
                        name: SmolStr::from(name),
                        role: SmolStr::from(edge.role.as_deref().unwrap_or("SUPPORTING")),
                        actor,
                        image_url,
                    })
                })
                .take(12)
                .collect::<Vec<_>>()
                .into_boxed_slice()
        })
        .unwrap_or_else(|| Box::new([]));

    Ok(MediaDetail {
        card,
        native_title,
        russian_title: None,
        banner_url,
        description,
        studios,
        tags,
        duration_mins: raw.duration,
        season,
        is_adult,
        shiki_score: None,
        related,
        characters,
    })
}

/// Decodes an Airing Schedule GraphQL JSON response into an [`AiringTable`].
pub fn decode_airing_schedule(json_bytes: &[u8]) -> Result<AiringTable, NetError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct AiringData<'a> {
        #[serde(borrow)]
        page: RawAiringPage<'a>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawAiringPage<'a> {
        #[serde(default, borrow)]
        airing_schedules: Vec<RawAiringSchedule<'a>>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawAiringSchedule<'a> {
        episode: u16,
        airing_at: i64,
        #[serde(borrow)]
        media: Option<RawAiringMedia<'a>>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawAiringMedia<'a> {
        id: u32,
        #[serde(default)]
        is_adult: bool,
        #[serde(default, borrow)]
        title: Option<RawTitle<'a>>,
        #[serde(default, borrow)]
        cover_image: Option<RawCoverImage<'a>>,
    }

    let env: GqlEnvelope<'_, AiringData<'_>> = serde_json::from_slice(json_bytes)?;
    let data = check_gql_data(env)?;

    let mut table = AiringTable::with_capacity(data.page.airing_schedules.len());
    for item in data.page.airing_schedules {
        let Some(media) = item.media else {
            continue;
        };
        if media.is_adult {
            continue;
        }
        let Ok(media_id) = MediaId::try_from(media.id) else {
            continue;
        };
        let Ok(episode) = EpisodeNumber::try_from(item.episode) else {
            continue;
        };
        let title_str = media
            .title
            .as_ref()
            .and_then(|t| {
                t.english
                    .as_deref()
                    .or(t.romaji.as_deref())
                    .or(t.native.as_deref())
            })
            .unwrap_or("");
        let thumb_url = media
            .cover_image
            .as_ref()
            .and_then(|c| c.medium.as_deref())
            .and_then(|u| SafeImageUrl::try_from(u).ok());
        table.push(
            media_id,
            episode,
            item.airing_at,
            SmolStr::from(title_str),
            None,
            thumb_url,
        );
    }

    Ok(table)
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderValue;

    use super::*;

    const HOME_FIXTURE: &[u8] = br#"{
      "data": {
        "trending": {
          "pageInfo": { "hasNextPage": true },
          "media": [
            {
              "id": 154587,
              "idMal": 52991,
              "title": {
                "romaji": "Sousou no Frieren",
                "english": "Frieren: Beyond Journey's End",
                "native": "\u846c\u9001\u306e\u30d5\u30ea\u30fc\u30ec\u30f3"
              },
              "coverImage": {
                "medium": "https://s4.anilist.co/file/anilistcdn/media/anime/cover/small/bx154587.jpg",
                "large": "https://s4.anilist.co/file/anilistcdn/media/anime/cover/medium/bx154587.jpg",
                "extraLarge": "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx154587.jpg"
              },
              "genres": ["Adventure", "Drama", "Fantasy"],
              "episodes": 28,
              "seasonYear": 2023,
              "averageScore": 91,
              "format": "TV"
            }
          ]
        },
        "seasonal": {
          "pageInfo": { "hasNextPage": false },
          "media": []
        },
        "popular": {
          "pageInfo": { "hasNextPage": true },
          "media": [
            {
              "id": 5114,
              "idMal": 5114,
              "title": { "romaji": "Fullmetal Alchemist: Brotherhood", "english": null, "native": null },
              "coverImage": {
                "medium": "https://s4.anilist.co/file/anilistcdn/media/anime/cover/small/bx5114.jpg",
                "large": null,
                "extraLarge": null
              },
              "genres": ["Action"],
              "episodes": 64,
              "seasonYear": 2009,
              "averageScore": 90,
              "format": "TV"
            }
          ]
        }
      }
    }"#;

    const DETAIL_FIXTURE: &[u8] = r#"{
      "data": {
        "Media": {
          "id": 154587,
          "idMal": 52991,
          "title": {
            "romaji": "Sousou no Frieren",
            "english": "Frieren: Beyond Journey's End",
            "native": "葬送のフリーレン"
          },
          "coverImage": {
            "medium": "https://s4.anilist.co/small.jpg",
            "large": "https://s4.anilist.co/large.jpg",
            "extraLarge": "https://s4.anilist.co/xl.jpg"
          },
          "genres": ["Adventure", "Drama"],
          "episodes": 28,
          "seasonYear": 2023,
          "averageScore": 91,
          "format": "TV",
          "bannerImage": "https://s4.anilist.co/banner.jpg",
          "description": "After the party of heroes defeated the Demon King...",
          "studios": { "nodes": [{ "name": "Madhouse" }] },
          "tags": [{ "name": "Travel", "rank": 92 }],
          "duration": 24,
          "season": "FALL",
          "isAdult": false
        }
      }
    }"#
    .as_bytes();

    const AIRING_FIXTURE: &[u8] = br#"{
      "data": {
        "Page": {
          "pageInfo": { "hasNextPage": false },
          "airingSchedules": [
            {
              "episode": 12,
              "airingAt": 1733688000,
              "media": { "id": 154587, "isAdult": false }
            },
            {
              "episode": 1,
              "airingAt": 1733690000,
              "media": { "id": 999999, "isAdult": true }
            }
          ]
        }
      }
    }"#;

    #[test]
    fn home_query_omits_tags_and_relations_and_batches_three_shelves() {
        assert!(!HOME_SHELVES_QUERY.contains("tags"));
        assert!(!HOME_SHELVES_QUERY.contains("relations"));
        assert!(HOME_SHELVES_QUERY.contains("trending: Page("));
        assert!(HOME_SHELVES_QUERY.contains("seasonal: Page("));
        assert!(HOME_SHELVES_QUERY.contains("popular: Page("));
    }

    #[test]
    fn decodes_batched_home_shelves_fixture() {
        let shelves = decode_home_shelves(HOME_FIXTURE).expect("decode home");
        assert_eq!(shelves.len(), 3);

        assert_eq!(shelves[0].kind, ShelfKind::Trending);
        assert!(shelves[0].has_more);
        assert_eq!(shelves[0].cards.len(), 1);
        let frieren = shelves[0].cards.get(0).unwrap();
        assert_eq!(frieren.id.get(), 154587);
        assert_eq!(frieren.mal_id.unwrap().get(), 52991);
        assert_eq!(frieren.title, "Frieren: Beyond Journey's End");
        assert_eq!(frieren.score.unwrap().get(), 91);
        assert_eq!(frieren.format, MediaFormat::Tv);
        assert_eq!(frieren.episodes, Some(28));

        assert_eq!(shelves[1].kind, ShelfKind::Airing);
        assert!(!shelves[1].has_more);
        assert!(shelves[1].cards.is_empty());

        assert_eq!(shelves[2].kind, ShelfKind::Top);
        assert_eq!(
            shelves[2].cards.get(0).unwrap().title,
            "Fullmetal Alchemist: Brotherhood"
        );
    }

    #[test]
    fn decodes_media_detail_and_airing_fixtures() {
        let detail = decode_media_detail(DETAIL_FIXTURE).expect("decode detail");
        assert_eq!(detail.card.id.get(), 154587);
        assert_eq!(detail.studios.as_slice(), &[SmolStr::new_static("Madhouse")]);
        assert_eq!(detail.tags.as_ref(), &[SmolStr::new_static("Travel")]);
        assert_eq!(detail.duration_mins, Some(24));
        assert_eq!(detail.season, Some(MediaSeason::Fall));
        assert!(!detail.is_adult);

        let airing = decode_airing_schedule(AIRING_FIXTURE).expect("decode airing");
        assert_eq!(airing.len(), 1);
        let entry = airing.get(0).unwrap();
        assert_eq!(entry.media_id.get(), 154587);
        assert_eq!(entry.episode.get(), 12);
        assert_eq!(entry.airing_at_sec, 1_733_688_000);
    }

    #[test]
    fn parses_429_rate_limit_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
        headers.insert(reqwest::header::RETRY_AFTER, HeaderValue::from_static("42"));

        let (err, remaining) = rate_limit_error_from_headers(&headers);
        assert_eq!(remaining, Some(0));
        assert_eq!(
            err,
            NetError::RateLimited {
                retry_after_secs: 42
            }
        );

        let empty = HeaderMap::new();
        let (fallback_err, fallback_rem) = rate_limit_error_from_headers(&empty);
        assert_eq!(fallback_rem, None);
        assert_eq!(
            fallback_err,
            NetError::RateLimited {
                retry_after_secs: 60
            }
        );
    }
}
