use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aniwatch_types::soa::EpisodeTable;
use aniwatch_types::video::{ResolvedStream, TranslationOption, VideoQuality, VideoSourceKind};
use aniwatch_types::MalId;
use reqwest::StatusCode;
use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::client::{validate_stream_url, NetClient};
use crate::error::NetError;
use crate::scheduler::RequestLane;
use crate::singleflight::Singleflight;
use crate::util::{parse_retry_after_secs, push_url_encoded, url_encode_component};

pub const KODIK_SEARCH_BASE: &str = "https://kodik-api.com";
pub const KODIK_PLAYER_BASE: &str = "https://kodikplayer.com";
const KODIK_PUBLIC_CLIENT_KEY: &str = "16f20d024a6fa20700b389c44d9ab159";
const KODIK_BROWSER_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36";

const MAX_KODIK_BYTES: usize = 4 * 1024 * 1024;
const KODIK_FTOR_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const KODIK_FTOR_CACHE_MAX_ENTRIES: usize = 64;

type FtorStreams = Arc<[(VideoQuality, ResolvedStream)]>;

struct CachedFtorStreams {
    streams: FtorStreams,
    fetched_at: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KodikTranslationData {
    pub option: TranslationOption,
    pub episodes: EpisodeTable,
    pub episode_links: Vec<(u16, Box<str>)>,
}

/// Client for Kodik search and `/ftor` HLS stream resolution.
pub struct KodikClient {
    net: Arc<NetClient>,
    search_base: Box<str>,
    player_base: Box<str>,
    ftor_cache: parking_lot::Mutex<HashMap<Arc<str>, CachedFtorStreams>>,
    ftor_flight: Singleflight<Arc<str>, FtorStreams>,
}

impl KodikClient {
    #[must_use]
    pub fn new(net: Arc<NetClient>) -> Self {
        Self::with_bases(net, KODIK_SEARCH_BASE, KODIK_PLAYER_BASE)
    }

    #[must_use]
    pub fn with_bases(
        net: Arc<NetClient>,
        search_base: impl Into<Box<str>>,
        player_base: impl Into<Box<str>>,
    ) -> Self {
        Self {
            net,
            search_base: search_base.into(),
            player_base: player_base.into(),
            ftor_cache: parking_lot::Mutex::new(HashMap::new()),
            ftor_flight: Singleflight::new(),
        }
    }

    /// Searches Kodik translations & episodes by `mal_id` (Shikimori ID) or fallback `title`.
    pub async fn search_by_mal_or_title(
        &self,
        mal_id: Option<MalId>,
        title: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<KodikTranslationData>, NetError> {
        self.search_by_mal_or_titles(mal_id, &[title], cancel).await
    }

    /// Searches Kodik translations & episodes by `mal_id` (Shikimori ID), falling back through
    /// deduplicated `titles` until a playable translation (with episodes) is found.
    pub async fn search_by_mal_or_titles(
        &self,
        mal_id: Option<MalId>,
        titles: &[&str],
        cancel: &CancellationToken,
    ) -> Result<Vec<KodikTranslationData>, NetError> {
        let mut last_decoded = Vec::new();
        if let Some(id) = mal_id {
            let url = format!(
                "{}/search?token={}&shikimori_id={}&with_seasons=true&with_episodes=true&with_episodes_data=true",
                self.search_base.trim_end_matches('/'),
                KODIK_PUBLIC_CLIENT_KEY,
                id.get()
            );
            let bytes = self.get_bytes(&url, None, cancel).await?;
            let parsed = decode_kodik_search(&bytes)?;
            if has_playable_kodik(&parsed) {
                return Ok(parsed);
            }
            last_decoded = parsed;
        }

        let mut tried: Vec<String> = Vec::with_capacity(titles.len());
        for raw_title in titles {
            let trimmed = raw_title.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_lowercase();
            if tried.iter().any(|t| t == &lower) {
                continue;
            }
            tried.push(lower);

            let url = format!(
                "{}/search?token={}&title={}&types=anime-serial,anime&with_seasons=true&with_episodes=true&with_episodes_data=true",
                self.search_base.trim_end_matches('/'),
                KODIK_PUBLIC_CLIENT_KEY,
                url_encode_component(trimmed)
            );
            let bytes = self.get_bytes(&url, None, cancel).await?;
            let parsed = decode_kodik_search(&bytes)?;
            if has_playable_kodik(&parsed) {
                return Ok(parsed);
            }
            if !parsed.is_empty() {
                last_decoded = parsed;
            }
        }

        Ok(last_decoded)
    }

    /// Resolves a Kodik episode page URL into a validated HLS [`ResolvedStream`].
    pub async fn resolve_stream(
        &self,
        episode_page_url: &str,
        preferred_quality: VideoQuality,
        cancel: &CancellationToken,
    ) -> Result<ResolvedStream, NetError> {
        let normalized =
            normalize_kodik_url(episode_page_url, &self.player_base, self.net.https_only())?;

        // A single page + /ftor response contains every quality. Select the
        // requested variant separately for each caller after sharing that work.
        let page: Arc<str> = normalized.into();
        let streams = loop {
            if let Some(streams) = self.lookup_cached_ftor(&page) {
                break streams;
            }
            let result = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(NetError::Cancelled),
                result = self.ftor_flight.execute(
                    Arc::clone(&page), self.fetch_ftor_streams(&page),
                ) => result,
            };
            // If a speculative leader was cancelled, a live player can take over.
            match result {
                Err(NetError::SingleflightClosed) => continue,
                result => break result?,
            }
        };
        select_quality(&streams, preferred_quality).ok_or_else(|| {
            NetError::Decode(SmolStr::new_static(
                "kodik /ftor returned no valid HTTPS HLS streams",
            ))
        })
    }

    async fn fetch_ftor_streams(&self, page: &Arc<str>) -> Result<FtorStreams, NetError> {
        // Another flight may have finished between the cache lookup and registration.
        if let Some(streams) = self.lookup_cached_ftor(page) {
            return Ok(streams);
        }
        let cancel = CancellationToken::new();
        let normalized = page.as_ref();
        let referer = format!("{}/", self.player_base.trim_end_matches('/'));

        let html_bytes = self.get_bytes(normalized, Some(&referer), &cancel).await?;
        let html = std::str::from_utf8(&html_bytes)
            .map_err(|_| NetError::Decode(SmolStr::new_static("kodik page not utf-8")))?;

        let fields = extract_page_fields(html, normalized)?;
        let origin =
            extract_origin(normalized).unwrap_or_else(|| self.player_base.trim_end_matches('/'));
        let ftor_url = format!("{origin}/ftor");
        let stream_referer = format!("{origin}/");
        let form = fields.to_form_body();

        let ftor_bytes = self
            .net
            .scheduler()
            .run(RequestLane::ApiCritical, &cancel, || async {
                let resp = self
                    .net
                    .http()
                    .post(&ftor_url)
                    .header(
                        reqwest::header::CONTENT_TYPE,
                        "application/x-www-form-urlencoded; charset=UTF-8",
                    )
                    .header("X-Requested-With", "XMLHttpRequest")
                    .header(reqwest::header::USER_AGENT, KODIK_BROWSER_UA)
                    .header(reqwest::header::REFERER, normalized)
                    .header(reqwest::header::ORIGIN, origin)
                    .body(form)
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
                NetClient::read_response_limited(resp, MAX_KODIK_BYTES).await
            })
            .await?;

        let streams: FtorStreams = parse_all_ftor_streams(&ftor_bytes, &stream_referer)?.into();
        self.store_cached_ftor(Arc::clone(page), Arc::clone(&streams));
        Ok(streams)
    }

    fn lookup_cached_ftor(&self, normalized_url: &str) -> Option<FtorStreams> {
        let mut cache = self.ftor_cache.lock();
        let entry = cache.get(normalized_url)?;
        if entry.fetched_at.elapsed() >= KODIK_FTOR_CACHE_TTL {
            cache.remove(normalized_url);
            return None;
        }
        Some(Arc::clone(&entry.streams))
    }

    fn store_cached_ftor(&self, normalized_url: Arc<str>, streams: FtorStreams) {
        let mut cache = self.ftor_cache.lock();
        if cache.len() >= KODIK_FTOR_CACHE_MAX_ENTRIES {
            cache.retain(|_, v| v.fetched_at.elapsed() < KODIK_FTOR_CACHE_TTL);
            if cache.len() >= KODIK_FTOR_CACHE_MAX_ENTRIES && !cache.contains_key(&normalized_url) {
                if let Some(oldest) = cache
                    .iter()
                    .min_by_key(|(_, entry)| entry.fetched_at)
                    .map(|(key, _)| Arc::clone(key))
                {
                    cache.remove(&oldest);
                }
            }
        }
        cache.insert(
            normalized_url,
            CachedFtorStreams {
                streams,
                fetched_at: Instant::now(),
            },
        );
    }

    async fn get_bytes(
        &self,
        url: &str,
        referer: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<bytes::Bytes, NetError> {
        let ref_owned = referer.map(str::to_owned);
        self.net
            .scheduler()
            .run(RequestLane::ApiCritical, cancel, || async {
                let mut req = self
                    .net
                    .http()
                    .get(url)
                    .header(reqwest::header::USER_AGENT, KODIK_BROWSER_UA);
                if let Some(r) = ref_owned.as_deref() {
                    req = req.header(reqwest::header::REFERER, r);
                }
                let resp = req.send().await?;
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
                NetClient::read_response_limited(resp, MAX_KODIK_BYTES).await
            })
            .await
    }
}

fn normalize_kodik_url(
    raw: &str,
    player_base: &str,
    https_only: bool,
) -> Result<String, NetError> {
    let trimmed = raw.trim();
    let full = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else if trimmed.starts_with('/') {
        format!("{}{trimmed}", player_base.trim_end_matches('/'))
    } else {
        trimmed.to_owned()
    };
    if https_only {
        let validated = validate_stream_url(&full)?;
        Ok(validated.as_str().to_owned())
    } else {
        Ok(full)
    }
}

// --- Search JSON decoding ---

#[derive(Deserialize)]
struct RawKodikSearch<'a> {
    #[serde(default, borrow)]
    results: Vec<RawKodikResult<'a>>,
}

fn has_playable_kodik(list: &[KodikTranslationData]) -> bool {
    list.iter()
        .any(|k| !k.episodes.is_empty() && k.option.episodes_count > 0)
}

fn deserialize_opt_u32_lenient<'de, D>(deserializer: D) -> Result<Option<u32>, D::Error>
where
    D: Deserializer<'de>,
{
    struct OptU32Visitor;

    impl<'de> Visitor<'de> for OptU32Visitor {
        type Value = Option<u32>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a u32 integer, numeric string, or null")
        }

        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
            Ok(u32::try_from(v).ok())
        }

        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
            Ok((v >= 0).then(|| u32::try_from(v).ok()).flatten())
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
            Ok(v.trim().parse::<u32>().ok())
        }
    }

    deserializer.deserialize_any(OptU32Visitor)
}

fn deserialize_opt_u16_lenient<'de, D>(deserializer: D) -> Result<Option<u16>, D::Error>
where
    D: Deserializer<'de>,
{
    struct OptU16Visitor;

    impl<'de> Visitor<'de> for OptU16Visitor {
        type Value = Option<u16>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a u16 integer, numeric string, or null")
        }

        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
            Ok(Some(u16::try_from(v).unwrap_or(u16::MAX)))
        }

        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
            if v < 0 {
                Ok(None)
            } else {
                Ok(Some(u16::try_from(v).unwrap_or(u16::MAX)))
            }
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
            Ok(v.trim()
                .parse::<u64>()
                .ok()
                .map(|n| u16::try_from(n).unwrap_or(u16::MAX)))
        }
    }

    deserializer.deserialize_any(OptU16Visitor)
}

type SeasonsMap<'a> = BTreeMap<Cow<'a, str>, Option<RawKodikSeason<'a>>>;
type EpisodesMap<'a> = BTreeMap<Cow<'a, str>, RawKodikEpisodeValue<'a>>;

fn deserialize_opt_seasons_map<'de: 'a, 'a, D>(
    deserializer: D,
) -> Result<Option<SeasonsMap<'a>>, D::Error>
where
    D: Deserializer<'de>,
{
    struct SeasonsVisitor<'a>(std::marker::PhantomData<&'a ()>);

    impl<'de: 'a, 'a> Visitor<'de> for SeasonsVisitor<'a> {
        type Value = Option<SeasonsMap<'a>>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a Kodik seasons object, array, or null")
        }

        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<de::IgnoredAny>()?.is_some() {}
            Ok(None)
        }

        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut out = BTreeMap::new();
            while let Some((k, v)) =
                map.next_entry::<Cow<'de, str>, Option<RawKodikSeason<'a>>>()?
            {
                out.insert(k, v);
            }
            Ok(Some(out))
        }
    }

    deserializer.deserialize_any(SeasonsVisitor(std::marker::PhantomData))
}

fn deserialize_opt_episodes_map<'de: 'a, 'a, D>(
    deserializer: D,
) -> Result<Option<EpisodesMap<'a>>, D::Error>
where
    D: Deserializer<'de>,
{
    struct EpisodesVisitor<'a>(std::marker::PhantomData<&'a ()>);

    impl<'de: 'a, 'a> Visitor<'de> for EpisodesVisitor<'a> {
        type Value = Option<EpisodesMap<'a>>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a Kodik episodes object, array, or null")
        }

        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<de::IgnoredAny>()?.is_some() {}
            Ok(None)
        }

        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut out = BTreeMap::new();
            while let Some((k, v)) =
                map.next_entry::<Cow<'de, str>, RawKodikEpisodeValue<'a>>()?
            {
                out.insert(k, v);
            }
            Ok(Some(out))
        }
    }

    deserializer.deserialize_any(EpisodesVisitor(std::marker::PhantomData))
}

#[derive(Deserialize)]
struct RawKodikResult<'a> {
    #[serde(borrow)]
    link: Option<Cow<'a, str>>,
    #[serde(borrow)]
    translation: Option<RawKodikTranslation<'a>>,
    #[serde(default, deserialize_with = "deserialize_opt_u16_lenient")]
    episodes_count: Option<u16>,
    #[serde(default, borrow, deserialize_with = "deserialize_opt_seasons_map")]
    seasons: Option<SeasonsMap<'a>>,
}

#[derive(Deserialize)]
struct RawKodikTranslation<'a> {
    #[serde(default, deserialize_with = "deserialize_opt_u32_lenient")]
    id: Option<u32>,
    #[serde(borrow)]
    title: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawKodikSeason<'a> {
    #[serde(default, borrow, deserialize_with = "deserialize_opt_episodes_map")]
    episodes: Option<EpisodesMap<'a>>,
}

enum RawKodikEpisodeValue<'a> {
    Link(Cow<'a, str>),
    Obj {
        link: Option<Cow<'a, str>>,
        title: Option<Cow<'a, str>>,
    },
    Null,
}

impl<'de: 'a, 'a> Deserialize<'de> for RawKodikEpisodeValue<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EpValueVisitor<'a>(std::marker::PhantomData<&'a ()>);

        impl<'de: 'a, 'a> Visitor<'de> for EpValueVisitor<'a> {
            type Value = RawKodikEpisodeValue<'a>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a Kodik episode link string, object, or null")
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(RawKodikEpisodeValue::Null)
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(RawKodikEpisodeValue::Null)
            }

            fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
                Ok(RawKodikEpisodeValue::Link(Cow::Borrowed(v)))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(RawKodikEpisodeValue::Link(Cow::Owned(v.to_owned())))
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(RawKodikEpisodeValue::Link(Cow::Owned(v)))
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut link: Option<Cow<'a, str>> = None;
                let mut title: Option<Cow<'a, str>> = None;
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    match key.as_ref() {
                        "link" => link = map.next_value()?,
                        "title" => title = map.next_value()?,
                        _ => {
                            let _ = map.next_value::<de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(RawKodikEpisodeValue::Obj { link, title })
            }
        }

        deserializer.deserialize_any(EpValueVisitor(std::marker::PhantomData))
    }
}

/// Decodes a Kodik `/search` JSON response into [`KodikTranslationData`] entries.
pub fn decode_kodik_search(json_bytes: &[u8]) -> Result<Vec<KodikTranslationData>, NetError> {
    struct AccEntry {
        tr_id: u32,
        title: String,
        item_episodes_count: Option<u16>,
        ep_rows: Vec<(u16, SmolStr, Box<str>)>,
    }

    let parsed: RawKodikSearch<'_> = sonic_rs::from_slice(json_bytes)?;
    let mut index_by_tr: HashMap<u32, usize> = HashMap::with_capacity(parsed.results.len());
    let mut merged: Vec<AccEntry> = Vec::with_capacity(parsed.results.len());

    for item in parsed.results {
        let Some(tr) = item.translation else {
            continue;
        };
        let Some(tr_id) = tr.id else {
            continue;
        };
        let tr_title = tr
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Kodik");

        let mut ep_rows: Vec<(u16, SmolStr, Box<str>)> = Vec::new();
        if let Some(seasons) = item.seasons {
            for (_season_num, maybe_season) in seasons {
                let Some(season) = maybe_season else {
                    continue;
                };
                let Some(eps) = season.episodes else {
                    continue;
                };
                for (ep_key, val) in eps {
                    let Ok(num) = ep_key.trim().parse::<u16>() else {
                        continue;
                    };
                    if num == 0 {
                        continue;
                    }
                    let (link, title) = match val {
                        RawKodikEpisodeValue::Link(l) => (l, None),
                        RawKodikEpisodeValue::Obj { link: Some(l), title } => (l, title),
                        _ => continue,
                    };
                    let ep_title = title
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .map(SmolStr::from)
                        .unwrap_or_else(|| SmolStr::from(format!("Серия {num}")));
                    ep_rows.push((num, ep_title, link.into_owned().into_boxed_str()));
                }
            }
        }
        if ep_rows.is_empty() {
            if let Some(movie_link) = item.link.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                ep_rows.push((
                    1,
                    SmolStr::new_static("Фильм"),
                    movie_link.to_owned().into_boxed_str(),
                ));
            }
        }

        if let Some(&idx) = index_by_tr.get(&tr_id) {
            let existing = &mut merged[idx];
            if existing.title == "Kodik" && tr_title != "Kodik" {
                existing.title = tr_title.to_owned();
            }
            if existing.item_episodes_count.is_none() {
                existing.item_episodes_count = item.episodes_count;
            }
            if !ep_rows.is_empty() {
                if ep_rows.len() > existing.ep_rows.len() {
                    let prev = std::mem::replace(&mut existing.ep_rows, ep_rows);
                    existing.ep_rows.extend(prev);
                } else {
                    existing.ep_rows.extend(ep_rows);
                }
            }
        } else {
            let idx = merged.len();
            index_by_tr.insert(tr_id, idx);
            merged.push(AccEntry {
                tr_id,
                title: tr_title.to_owned(),
                item_episodes_count: item.episodes_count,
                ep_rows,
            });
        }
    }

    let mut out = Vec::with_capacity(merged.len());
    for entry in merged {
        let mut ep_rows = entry.ep_rows;
        ep_rows.sort_by_key(|r| r.0);
        ep_rows.dedup_by_key(|r| r.0);

        let mut episodes = EpisodeTable::with_capacity(ep_rows.len());
        let mut episode_links = Vec::with_capacity(ep_rows.len());
        for (num, title, link) in ep_rows {
            episodes.push(num, title, None, None, None, None, None, false, 0, 0);
            episode_links.push((num, link));
        }

        let episodes_count = if !episodes.is_empty() {
            u16::try_from(episodes.len()).unwrap_or(u16::MAX)
        } else {
            entry.item_episodes_count.unwrap_or(0)
        };

        out.push(KodikTranslationData {
            option: TranslationOption {
                id: SmolStr::from(entry.tr_id.to_string()),
                title: SmolStr::from(entry.title),
                kind: VideoSourceKind::Kodik,
                episodes_count,
            },
            episodes,
            episode_links,
        });
    }

    Ok(out)
}

// --- /ftor page extraction & link decoding ---

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KodikPageFields {
    pub d: Box<str>,
    pub d_sign: Box<str>,
    pub pd: Box<str>,
    pub pd_sign: Box<str>,
    pub r#ref: Box<str>,
    pub ref_sign: Box<str>,
    pub media_type: Box<str>,
    pub hash: Box<str>,
    pub id: Box<str>,
}

impl KodikPageFields {
    fn to_form_body(&self) -> String {
        let cap = self.d.len()
            + self.d_sign.len()
            + self.pd.len()
            + self.pd_sign.len()
            + self.r#ref.len()
            + self.ref_sign.len()
            + self.media_type.len()
            + self.hash.len()
            + self.id.len()
            + 128;
        let mut out = String::with_capacity(cap);
        out.push_str("d=");
        push_url_encoded(&mut out, &self.d);
        out.push_str("&d_sign=");
        push_url_encoded(&mut out, &self.d_sign);
        out.push_str("&pd=");
        push_url_encoded(&mut out, &self.pd);
        out.push_str("&pd_sign=");
        push_url_encoded(&mut out, &self.pd_sign);
        out.push_str("&ref=");
        push_url_encoded(&mut out, &self.r#ref);
        out.push_str("&ref_sign=");
        push_url_encoded(&mut out, &self.ref_sign);
        out.push_str("&bad_user=false&cdn_is_working=true&type=");
        push_url_encoded(&mut out, &self.media_type);
        out.push_str("&hash=");
        push_url_encoded(&mut out, &self.hash);
        out.push_str("&id=");
        push_url_encoded(&mut out, &self.id);
        out
    }
}

/// Extracts `scheme://host[:port]` origin from a URL.
#[must_use]
pub fn extract_origin(url: &str) -> Option<&str> {
    let scheme_end = url.find("://")?;
    let after_scheme = &url[scheme_end + 3..];
    let host_len = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    if host_len == 0 {
        return None;
    }
    Some(&url[..scheme_end + 3 + host_len])
}

/// Extracts signed `/ftor` parameters from a Kodik episode HTML page and its URL.
pub fn extract_page_fields(html: &str, page_url: &str) -> Result<KodikPageFields, NetError> {
    let d = extract_js_var(html, "domain")
        .or_else(|| extract_js_var(html, "d"))
        .unwrap_or("");
    let d_sign = extract_non_empty_var(html, "d_sign")
        .ok_or_else(|| NetError::Decode(SmolStr::new_static("kodik page missing d_sign")))?;
    let pd = extract_js_var(html, "pd").unwrap_or("");
    let pd_sign = extract_non_empty_var(html, "pd_sign")
        .ok_or_else(|| NetError::Decode(SmolStr::new_static("kodik page missing pd_sign")))?;
    let r#ref = extract_js_var(html, "ref").unwrap_or("");
    let ref_sign = extract_non_empty_var(html, "ref_sign")
        .ok_or_else(|| NetError::Decode(SmolStr::new_static("kodik page missing ref_sign")))?;

    let url_fallback = parse_url_video_info(page_url);
    let media_type = extract_vinfo_field(html, "type")
        .or_else(|| url_fallback.map(|(t, _, _)| t))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| NetError::Decode(SmolStr::new_static("kodik page missing videoInfo.type")))?;
    let id = extract_vinfo_field(html, "id")
        .or_else(|| url_fallback.map(|(_, i, _)| i))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| NetError::Decode(SmolStr::new_static("kodik page missing videoInfo.id")))?;
    let hash = extract_vinfo_field(html, "hash")
        .or_else(|| url_fallback.map(|(_, _, h)| h))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| NetError::Decode(SmolStr::new_static("kodik page missing videoInfo.hash")))?;

    Ok(KodikPageFields {
        d: d.into(),
        d_sign: d_sign.into(),
        pd: pd.into(),
        pd_sign: pd_sign.into(),
        r#ref: r#ref.into(),
        ref_sign: ref_sign.into(),
        media_type: media_type.into(),
        hash: hash.into(),
        id: id.into(),
    })
}

fn extract_non_empty_var<'a>(html: &'a str, name: &str) -> Option<&'a str> {
    extract_js_var(html, name).filter(|s| !s.is_empty())
}

fn extract_js_var<'a>(html: &'a str, name: &str) -> Option<&'a str> {
    // Match `var <ws> <name> <ws> = <ws> ['"]([^'"]*)['"]`
    let mut offset = 0;
    while let Some(pos) = html[offset..].find("var") {
        let abs = offset + pos;
        let before_ok = abs == 0
            || !html.as_bytes()[abs - 1].is_ascii_alphanumeric()
                && html.as_bytes()[abs - 1] != b'_';
        let after_var = &html[abs + 3..];
        let trimmed = after_var.trim_start_matches(|c: char| c.is_ascii_whitespace());
        if before_ok && trimmed.len() < after_var.len() {
            if let Some(val) = match_lhs_quote(trimmed, name, true) {
                return Some(val);
            }
        }
        offset = abs + 3;
    }

    // Fallback: `<name> : ['"]...['"]` or `<name> = ['"]...['"]`
    extract_assigned_str(html, name)
}

fn extract_vinfo_field<'a>(html: &'a str, field: &str) -> Option<&'a str> {
    let vinfo = format!("vInfo.{field}");
    if let Some(v) = extract_assigned_str(html, &vinfo).filter(|s| !s.is_empty()) {
        return Some(v);
    }
    let video_info = format!("videoInfo.{field}");
    if let Some(v) = extract_assigned_str(html, &video_info).filter(|s| !s.is_empty()) {
        return Some(v);
    }
    extract_non_empty_var(html, field)
}

fn extract_assigned_str<'a>(html: &'a str, lhs: &str) -> Option<&'a str> {
    let mut offset = 0;
    while let Some(pos) = html[offset..].find(lhs) {
        let abs = offset + pos;
        let before_ok = abs == 0
            || !html.as_bytes()[abs - 1].is_ascii_alphanumeric()
                && html.as_bytes()[abs - 1] != b'_'
                && html.as_bytes()[abs - 1] != b'.';
        if before_ok {
            if let Some(val) = match_lhs_quote(&html[abs..], lhs, false) {
                return Some(val);
            }
        }
        offset = abs + lhs.len();
    }
    None
}

fn match_lhs_quote<'a>(s: &'a str, lhs: &str, eq_only: bool) -> Option<&'a str> {
    let rest = s.strip_prefix(lhs)?;
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let rest = if let Some(r) = rest.strip_prefix('=') {
        r
    } else if !eq_only {
        rest.strip_prefix(':')?
    } else {
        return None;
    };
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let quote = rest.chars().next().filter(|&c| c == '"' || c == '\'')?;
    let inner = &rest[quote.len_utf8()..];
    let end = inner.find(quote)?;
    Some(&inner[..end])
}

fn parse_url_video_info(page_url: &str) -> Option<(&str, &str, &str)> {
    let path_start = page_url
        .find("://")
        .and_then(|i| page_url[i + 3..].find('/').map(|j| i + 3 + j))
        .unwrap_or(0);
    let path = page_url[path_start..].split(['?', '#']).next()?;
    let mut prev2 = "";
    let mut prev1 = "";
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        let is_kind = prev2.eq_ignore_ascii_case("video")
            || prev2.eq_ignore_ascii_case("seria")
            || prev2.eq_ignore_ascii_case("serial");
        let is_id = !prev1.is_empty() && prev1.bytes().all(|b| b.is_ascii_digit());
        let is_hash = !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_alphanumeric());
        if is_kind && is_id && is_hash {
            return Some((prev2, prev1, seg));
        }
        prev2 = prev1;
        prev1 = seg;
    }
    None
}

const B64_LUT: [u8; 256] = {
    let mut lut = [0xFFu8; 256];
    let mut i = 0u8;
    while i < 26 {
        lut[(b'A' + i) as usize] = i;
        lut[(b'a' + i) as usize] = 26 + i;
        i += 1;
    }
    let mut d = 0u8;
    while d < 10 {
        lut[(b'0' + d) as usize] = 52 + d;
        d += 1;
    }
    lut[b'+' as usize] = 62;
    lut[b'/' as usize] = 63;
    lut
};

/// Decodes a Kodik `/ftor` link (either plaintext `//...` or Caesar-shifted base64 `.m3u8`).
#[must_use]
pub fn decode_ftor_link(src: &str) -> Option<String> {
    if src.contains("//") {
        return normalize_protocol(src);
    }

    let mut buf = Vec::with_capacity((src.len() * 3) / 4);
    for shift in [0u8, 18, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 19, 20, 21, 22, 23, 24, 25] {
        buf.clear();
        if !decode_shifted_base64_into(src.as_bytes(), shift, &mut buf) {
            continue;
        }
        if let Ok(plain) = std::str::from_utf8(&buf) {
            if plain.contains(".m3u8") && (plain.starts_with("//") || plain.starts_with("http")) {
                return normalize_protocol(plain);
            }
        }
    }
    None
}

fn normalize_protocol(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.starts_with("//") {
        Some(format!("https:{trimmed}"))
    } else if trimmed.starts_with("https://") {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn decode_shifted_base64_into(input: &[u8], by: u8, out: &mut Vec<u8>) -> bool {
    let mut acc: u32 = 0;
    let mut bits: u8 = 0;

    for &raw_b in input {
        if raw_b == b'=' {
            break;
        }
        let shifted = match raw_b {
            b'A'..=b'Z' => b'A' + (raw_b - b'A' + by) % 26,
            b'a'..=b'z' => b'a' + (raw_b - b'a' + by) % 26,
            _ => raw_b,
        };
        let val = B64_LUT[shifted as usize];
        if val == 0xFF {
            return false;
        }
        acc = (acc << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
            if out.len() == 4 && !(out.starts_with(b"//") || out.starts_with(b"http")) {
                return false;
            }
        }
    }
    !out.is_empty()
}

#[cfg(test)]
fn shift_ascii_letters(input: &str, by: u8) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let next = match b {
            b'A'..=b'Z' => b'A' + (b - b'A' + by) % 26,
            b'a'..=b'z' => b'a' + (b - b'a' + by) % 26,
            _ => b,
        };
        out.push(next as char);
    }
    out
}

#[derive(Deserialize)]
struct FtorResponse<'a> {
    #[serde(default, borrow)]
    links: BTreeMap<Cow<'a, str>, Vec<FtorLink<'a>>>,
}

#[derive(Deserialize)]
struct FtorLink<'a> {
    #[serde(borrow)]
    src: Option<Cow<'a, str>>,
}

fn parse_all_ftor_streams(
    json_bytes: &[u8],
    referer: &str,
) -> Result<Vec<(VideoQuality, ResolvedStream)>, NetError> {
    let parsed: FtorResponse<'_> = sonic_rs::from_slice(json_bytes)?;
    let candidates = [
        (VideoQuality::Q1080, "1080"),
        (VideoQuality::Q720, "720"),
        (VideoQuality::Q480, "480"),
    ];
    let mut out = Vec::with_capacity(3);
    for (quality, key) in candidates {
        let Some(entries) = parsed.links.get(key) else {
            continue;
        };
        for entry in entries {
            let Some(src) = entry.src.as_deref() else {
                continue;
            };
            let Some(decoded) = decode_ftor_link(src) else {
                continue;
            };
            if let Ok(url) = validate_stream_url(&decoded) {
                out.push((
                    quality,
                    ResolvedStream {
                        url,
                        quality,
                        source: VideoSourceKind::Kodik,
                        referer: Some(referer.into()),
                    },
                ));
                break;
            }
        }
    }
    if out.is_empty() {
        return Err(NetError::Decode(SmolStr::from(
            "kodik /ftor returned no valid HTTPS HLS streams",
        )));
    }
    Ok(out)
}

fn select_quality(
    streams: &[(VideoQuality, ResolvedStream)],
    preferred_quality: VideoQuality,
) -> Option<ResolvedStream> {
    let order: [VideoQuality; 3] = match preferred_quality {
        VideoQuality::Q1080 => [VideoQuality::Q1080, VideoQuality::Q720, VideoQuality::Q480],
        VideoQuality::Q720 => [VideoQuality::Q720, VideoQuality::Q1080, VideoQuality::Q480],
        VideoQuality::Q480 => [VideoQuality::Q480, VideoQuality::Q720, VideoQuality::Q1080],
    };
    for wanted in order {
        if let Some((_, stream)) = streams.iter().find(|(q, _)| *q == wanted) {
            return Some(stream.clone());
        }
    }
    None
}

/// Picks the best matching validated stream from a Kodik `/ftor` JSON response.
pub fn pick_ftor_stream(
    json_bytes: &[u8],
    preferred_quality: VideoQuality,
    referer: &str,
) -> Result<ResolvedStream, NetError> {
    let streams = parse_all_ftor_streams(json_bytes, referer)?;
    select_quality(&streams, preferred_quality).ok_or_else(|| {
        NetError::Decode(SmolStr::from(
            "kodik /ftor returned no valid HTTPS HLS streams",
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KODIK_SEARCH_FIXTURE: &[u8] = r#"{
      "results": [
        {
          "link": "//kodik.info/seria/12345/abc/720p",
          "translation": { "id": 610, "title": "AniDUB" },
          "episodes_count": 2,
          "seasons": {
            "1": {
              "episodes": {
                "1": { "link": "//kodik.info/seria/1001/h1/720p", "title": "Серия 1" },
                "2": "//kodik.info/seria/1002/h2/720p"
              }
            }
          }
        }
      ]
    }"#
    .as_bytes();

    const KODIK_PAGE_HTML: &str = r#"
    <script>
      var domain = "kodikplayer.com";
      var d_sign = "sig_d";
      var pd = "kodikplayer.com";
      var pd_sign = "sig_pd";
      var ref = "https://kodikplayer.com/";
      var ref_sign = "sig_ref";
      videoInfo.type = "seria";
      videoInfo.hash = "deadbeef";
      videoInfo.id = "1001";
    </script>
    "#;

    #[test]
    fn decodes_kodik_search_and_page_fields() {
        let list = decode_kodik_search(KODIK_SEARCH_FIXTURE).expect("decode kodik");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].option.id, "610");
        assert_eq!(list[0].option.title, "AniDUB");
        assert_eq!(list[0].episodes.len(), 2);
        assert_eq!(list[0].episode_links[0].0, 1);

        let fields = extract_page_fields(KODIK_PAGE_HTML, "https://kodikplayer.com/seria/1001/deadbeef/720p").expect("extract fields");
        assert_eq!(fields.d_sign.as_ref(), "sig_d");
        assert_eq!(fields.media_type.as_ref(), "seria");
        assert_eq!(fields.id.as_ref(), "1001");
    }

    #[test]
    fn extracts_vinfo_with_varying_whitespace_and_url_fallback() {
        let vinfo_html = r#"
        <script>
          var   d='kodik.info';
          var d_sign = 'sig_d2';
          var pd="kodik.info";
          var pd_sign   =   "sig_pd2";
          var ref = '';
          var ref_sign='sig_ref2';
          vInfo.type='serial';
          vInfo.id = "5555";
          vInfo.hash   =  'abc123def';
        </script>
        "#;
        let fields = extract_page_fields(vinfo_html, "https://kodik.info/serial/1/0/720p")
            .expect("vInfo fields");
        assert_eq!(fields.d.as_ref(), "kodik.info");
        assert_eq!(fields.d_sign.as_ref(), "sig_d2");
        assert_eq!(fields.pd_sign.as_ref(), "sig_pd2");
        assert_eq!(fields.ref_sign.as_ref(), "sig_ref2");
        assert_eq!(fields.media_type.as_ref(), "serial");
        assert_eq!(fields.id.as_ref(), "5555");
        assert_eq!(fields.hash.as_ref(), "abc123def");

        // Fallback to URL path when vInfo/videoInfo are absent.
        let minimal_html = r#"
        <script>
          var d_sign = "s1";
          var pd_sign = "s2";
          var ref_sign = "s3";
        </script>
        "#;
        let fallback = extract_page_fields(
            minimal_html,
            "https://kodik.info/seria/12345/deadbeef01/720p",
        )
        .expect("url fallback");
        assert_eq!(fallback.media_type.as_ref(), "seria");
        assert_eq!(fallback.id.as_ref(), "12345");
        assert_eq!(fallback.hash.as_ref(), "deadbeef01");

        assert_eq!(
            extract_origin("https://kodik.info/seria/12345/deadbeef01/720p"),
            Some("https://kodik.info")
        );
        assert_eq!(extract_origin("https://kodikplayer.com"), Some("https://kodikplayer.com"));
        assert_eq!(extract_origin("invalid"), None);
    }

    #[test]
    fn decodes_ftor_caesar_base64_and_rejects_ssrf() {
        // Plain //cdn.example.com/hls/master.m3u8 -> base64 -> shifted by 26-7 = 19 (decoded by shift 7)
        let plain = "//cdn.example.com/hls/master.m3u8";
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let bytes = plain.as_bytes();
        let mut b64 = String::new();
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = *chunk.get(1).unwrap_or(&0) as u32;
            let b2 = *chunk.get(2).unwrap_or(&0) as u32;
            let n = (b0 << 16) | (b1 << 8) | b2;
            b64.push(TABLE[((n >> 18) & 63) as usize] as char);
            b64.push(TABLE[((n >> 12) & 63) as usize] as char);
            if chunk.len() > 1 {
                b64.push(TABLE[((n >> 6) & 63) as usize] as char);
            } else {
                b64.push('=');
            }
            if chunk.len() > 2 {
                b64.push(TABLE[(n & 63) as usize] as char);
            } else {
                b64.push('=');
            }
        }
        let encoded = shift_ascii_letters(&b64, 19);
        let ftor_json = format!(
            r#"{{"links":{{"720":[{{"src":"{encoded}"}}],"480":[{{"src":"//127.0.0.1/evil.m3u8"}}]}}}}"#
        );

        let stream = pick_ftor_stream(
            ftor_json.as_bytes(),
            VideoQuality::Q720,
            "https://kodikplayer.com/",
        )
        .expect("pick stream");
        assert_eq!(stream.quality, VideoQuality::Q720);
        assert_eq!(stream.url.as_str(), "https://cdn.example.com/hls/master.m3u8");

        // SSRF 127.0.0.1 must be rejected even if requested directly at Q480 if Q720 wasn't there.
        let ssrf_json = br#"{"links":{"480":[{"src":"//127.0.0.1/evil.m3u8"}]}}"#;
        assert!(pick_ftor_stream(ssrf_json, VideoQuality::Q480, "https://kodikplayer.com/").is_err());
    }

    #[test]
    fn merges_duplicate_translation_ids_and_preserves_all_episode_links() {
        let json = br#"{
          "results": [
            {
              "translation": { "id": 610, "title": "Kodik" },
              "episodes_count": 1,
              "seasons": {
                "1": {
                  "episodes": {
                    "1": "//kodik.info/seria/1001/old/720p"
                  }
                }
              }
            },
            {
              "translation": { "id": 610, "title": "AniDUB" },
              "episodes_count": 2,
              "seasons": {
                "1": {
                  "episodes": {
                    "1": "//kodik.info/seria/2001/new/720p",
                    "2": "//kodik.info/seria/2002/new/720p"
                  }
                }
              }
            }
          ]
        }"#;

        let list = decode_kodik_search(json).expect("decode merged kodik");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].option.id, "610");
        assert_eq!(list[0].option.title, "AniDUB");
        assert_eq!(list[0].option.episodes_count, 2);
        assert_eq!(list[0].episodes.numbers.as_slice(), &[1, 2]);
        assert_eq!(
            list[0].episode_links,
            vec![
                (1, Box::from("//kodik.info/seria/2001/new/720p")),
                (2, Box::from("//kodik.info/seria/2002/new/720p")),
            ]
        );
    }

    #[test]
    fn falls_back_to_movie_link_when_seasons_object_is_empty() {
        let json = br#"{
          "results": [
            {
              "link": " //kodik.info/video/999/hash/720p ",
              "translation": { "id": 777, "title": "Studio" },
              "episodes_count": 1,
              "seasons": {}
            }
          ]
        }"#;

        let list = decode_kodik_search(json).expect("decode movie fallback");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].episodes.numbers.as_slice(), &[1]);
        assert_eq!(list[0].episodes.titles[0], "Фильм");
        assert_eq!(
            list[0].episode_links,
            vec![(1, Box::from("//kodik.info/video/999/hash/720p"))]
        );
    }

    #[tokio::test]
    async fn resolve_stream_caches_all_qualities_from_ftor() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let page_html = r#"<html><script>
          var domain = "kodikplayer.com";
          var d_sign = "abc";
          var pd = "kodikplayer.com";
          var pd_sign = "def";
          var ref = "";
          var ref_sign = "ghi";
          var type = "seria";
          var hash = "1234";
          var id = "99";
          var urlParams = '{"d":"kodikplayer.com","d_sign":"abc","pd":"kodikplayer.com","pd_sign":"def","ref":"","ref_sign":"ghi","bad_user":false,"cdn_is_working":true}';
        </script></html>"#;
        let ftor_json = r#"{"links":{"720":[{"src":"https://stream.example/720.m3u8","type":"application/x-mpegURL"}],"480":[{"src":"https://stream.example/480.m3u8","type":"application/x-mpegURL"}]}}"#;

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let (ct, body) = if req.starts_with("POST ") {
                    ("application/json", ftor_json)
                } else {
                    ("text/html", page_html)
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let cfg = crate::client::NetConfig {
            https_only: false,
            ..Default::default()
        };
        let net = Arc::new(NetClient::new(&cfg).unwrap());
        let base = format!("http://{addr}");
        let client = KodikClient::with_bases(net, base.clone(), base.clone());
        let cancel = CancellationToken::new();
        let page_url = format!("{base}/seria/99/1234/720p");

        // A quality change can arrive while the initial resolution is still in flight.
        let (s720, concurrent_480) = tokio::join!(
            client.resolve_stream(&page_url, VideoQuality::Q720, &cancel),
            client.resolve_stream(&page_url, VideoQuality::Q480, &cancel),
        );
        let s720 = s720.unwrap();
        assert_eq!(concurrent_480.unwrap().quality, VideoQuality::Q480);
        assert_eq!(s720.quality, VideoQuality::Q720);
        assert_eq!(s720.url.as_str(), "https://stream.example/720.m3u8");
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        let s480 = client
            .resolve_stream(&page_url, VideoQuality::Q480, &cancel)
            .await
            .unwrap();
        assert_eq!(s480.quality, VideoQuality::Q480);
        assert_eq!(s480.url.as_str(), "https://stream.example/480.m3u8");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn full_ftor_cache_evicts_only_one_episode() {
        let client = KodikClient::new(Arc::new(NetClient::new(&Default::default()).unwrap()));
        let streams: FtorStreams = parse_all_ftor_streams(
            br#"{"links":{"720":[{"src":"https://stream.example/720.m3u8"}]}}"#,
            "https://kodikplayer.com/",
        )
        .unwrap()
        .into();
        for index in 0..=KODIK_FTOR_CACHE_MAX_ENTRIES {
            client.store_cached_ftor(Arc::from(index.to_string()), Arc::clone(&streams));
        }
        assert_eq!(client.ftor_cache.lock().len(), KODIK_FTOR_CACHE_MAX_ENTRIES);
        assert!(client
            .lookup_cached_ftor(&KODIK_FTOR_CACHE_MAX_ENTRIES.to_string())
            .is_some());
    }

    #[test]
    fn decodes_php_style_array_seasons_episodes_and_string_ids() {
        let json = br#"{
          "results": [
            {
              "link": "//kodik.info/video/42/hash/720p",
              "translation": { "id": "610", "title": "AniDUB" },
              "episodes_count": "1",
              "seasons": []
            },
            {
              "link": "//kodik.info/seria/43/hash/720p",
              "translation": { "id": "611", "title": "SHIZA" },
              "episodes_count": 0,
              "seasons": {
                "1": { "episodes": [] }
              }
            }
          ]
        }"#;

        let list = decode_kodik_search(json).expect("decode lenient kodik");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].option.id, "610");
        assert_eq!(list[0].option.episodes_count, 1);
        assert_eq!(list[0].episodes.titles[0], "Фильм");
        assert_eq!(
            list[0].episode_links,
            vec![(1, Box::from("//kodik.info/video/42/hash/720p"))]
        );
        assert_eq!(list[1].option.id, "611");
        assert_eq!(list[1].option.episodes_count, 1);
        assert_eq!(
            list[1].episode_links,
            vec![(1, Box::from("//kodik.info/seria/43/hash/720p"))]
        );
    }

    #[tokio::test]
    async fn search_by_mal_or_titles_falls_back_when_shiki_or_first_title_unplayable() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let reqs = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
        let reqs_srv = Arc::clone(&reqs);

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]);
                let first_line = raw.lines().next().unwrap_or("").to_owned();
                reqs_srv.lock().push(first_line.clone());

                let body = if first_line.contains("shikimori_id=999") {
                    r#"{"results":[{"translation":{"id":10,"title":"Empty"},"episodes_count":0,"seasons":{}}]}"#
                } else if first_line.contains("title=Missing") {
                    r#"{"results":[]}"#
                } else if first_line.contains("title=Found") {
                    r#"{"results":[{"translation":{"id":610,"title":"AniDUB"},"episodes_count":1,"seasons":{"1":{"episodes":{"1":"//kodik.info/seria/1/abc/720p"}}}}]}"#
                } else {
                    r#"{"results":[]}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let cfg = crate::client::NetConfig {
            https_only: false,
            ..Default::default()
        };
        let net = Arc::new(NetClient::new(&cfg).unwrap());
        let base = format!("http://{addr}");
        let client = KodikClient::with_bases(net, base.clone(), base);
        let cancel = CancellationToken::new();

        let res = client
            .search_by_mal_or_titles(
                Some(MalId::try_from(999u32).unwrap()),
                &["Missing", "missing", "Found"],
                &cancel,
            )
            .await
            .unwrap();
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].option.id, "610");
        assert_eq!(reqs.lock().len(), 3);
    }
}
