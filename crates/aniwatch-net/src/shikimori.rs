use std::borrow::Cow;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use aniwatch_types::soa::{AiringTable, MediaCardTable};
use aniwatch_types::{
    EpisodeNumber, MalId, MediaCard, MediaDetail, MediaFormat, MediaId, SafeImageUrl, Score100,
    SearchFilter, SearchResults, ShelfKind, ShelfSnapshot,
};
use bytes::{Bytes, BytesMut};
use reqwest::StatusCode;
use serde::Deserialize;
use smallvec::SmallVec;
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::aniliberty::url_encode_component;
use crate::client::NetClient;
use crate::error::NetError;
use crate::scheduler::RequestLane;

pub const SHIKIMORI_MIRRORS: [&str; 3] = ["shikimori.one", "shikimori.io", "shikimori.rip"];
const SHIKI_PER_MIRROR_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_SHIKI_JSON_BYTES: usize = 4 * 1024 * 1024;
const SHIKI_UA: &str = "Aniwatch-rs/0.1";

/// Shikimori REST API client with automatic mirror rotation and 5s per-mirror timeout.
pub struct ShikimoriClient {
    net: Arc<NetClient>,
    mirrors: Vec<Box<str>>,
    active_idx: AtomicUsize,
    scheme: &'static str,
}

impl ShikimoriClient {
    #[must_use]
    pub fn new(net: Arc<NetClient>, preferred_mirror: Option<&str>) -> Self {
        let mut mirrors: Vec<Box<str>> = SHIKIMORI_MIRRORS
            .iter()
            .map(|&m| Box::from(m))
            .collect();
        if let Some(pref) = preferred_mirror {
            let trimmed = pref.trim();
            if let Some(pos) = mirrors.iter().position(|m| m.as_ref() == trimmed) {
                mirrors.rotate_left(pos);
            }
        }
        Self {
            net,
            mirrors,
            active_idx: AtomicUsize::new(0),
            scheme: "https",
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
        Self {
            net,
            mirrors: vec![Box::from(host)],
            active_idx: AtomicUsize::new(0),
            scheme,
        }
    }

    #[must_use]
    pub fn active_mirror(&self) -> &str {
        let idx = self.active_idx.load(Ordering::Relaxed) % self.mirrors.len();
        &self.mirrors[idx]
    }

    fn active_origin(&self, idx: usize) -> String {
        let host = &self.mirrors[idx % self.mirrors.len()];
        format!("{}://{host}", self.scheme)
    }

    async fn get_json(
        &self,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<(String, Bytes), NetError> {
        let count = self.mirrors.len();
        let start = self.active_idx.load(Ordering::Relaxed) % count;
        let mut last_err = NetError::Transport(SmolStr::new_static("no shikimori mirrors"));

        for offset in 0..count {
            if cancel.is_cancelled() {
                return Err(NetError::Cancelled);
            }
            let idx = (start + offset) % count;
            let origin = self.active_origin(idx);
            let url = format!("{origin}{path}");

            let attempt = self
                .net
                .scheduler()
                .run(RequestLane::ApiCritical, cancel, || async {
                    let mut resp = self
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
                        let retry_after_secs = resp
                            .headers()
                            .get(reqwest::header::RETRY_AFTER)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.trim().parse::<u64>().ok())
                            .unwrap_or(5)
                            .max(1);
                        return Err(NetError::RateLimited { retry_after_secs });
                    }
                    if status.as_u16() == 403
                        || status.as_u16() == 451
                        || status.is_server_error()
                    {
                        return Err(NetError::HttpStatus {
                            status: status.as_u16(),
                            message: status.canonical_reason().unwrap_or("HTTP error").into(),
                        });
                    }
                    if !status.is_success() {
                        return Err(NetError::HttpStatus {
                            status: status.as_u16(),
                            message: status.canonical_reason().unwrap_or("HTTP error").into(),
                        });
                    }

                    let mut buf = BytesMut::with_capacity(8192);
                    while let Some(chunk) = resp.chunk().await? {
                        if buf.len().saturating_add(chunk.len()) > MAX_SHIKI_JSON_BYTES {
                            return Err(NetError::ResponseTooLarge {
                                limit: MAX_SHIKI_JSON_BYTES,
                            });
                        }
                        buf.extend_from_slice(&chunk);
                    }
                    Ok(buf.freeze())
                })
                .await;

            match attempt {
                Ok(bytes) => {
                    self.active_idx.store(idx, Ordering::Relaxed);
                    return Ok((origin, bytes));
                }
                Err(NetError::Cancelled) => return Err(NetError::Cancelled),
                Err(err) => {
                    let should_rotate = err.is_blocking_or_transport()
                        || matches!(err, NetError::RateLimited { .. })
                        || matches!(err, NetError::HttpStatus { status, .. } if status >= 500);
                    last_err = err;
                    if !should_rotate {
                        return Err(last_err);
                    }
                }
            }
        }

        Err(last_err)
    }

    /// Fetches 3 home shelves (`Сейчас выходит`, `Популярное`, `Топ по оценке`) concurrently.
    pub async fn fetch_home_shelves(
        &self,
        per_page: u8,
        cancel: &CancellationToken,
    ) -> Result<Box<[ShelfSnapshot]>, NetError> {
        let limit = per_page.clamp(1, 50);
        let p_ongoing = format!("/api/animes?order=popularity&status=ongoing&limit={limit}&censored=true");
        let p_popular = format!("/api/animes?order=popularity&limit={limit}&censored=true");
        let p_ranked = format!("/api/animes?order=ranked&limit={limit}&censored=true");

        let ((origin_a, bytes_a), (origin_b, bytes_b), (origin_c, bytes_c)) = tokio::try_join!(
            self.get_json(&p_ongoing, cancel),
            self.get_json(&p_popular, cancel),
            self.get_json(&p_ranked, cancel),
        )?;

        let ongoing = decode_shiki_cards(&bytes_a, &origin_a)?;
        let popular = decode_shiki_cards(&bytes_b, &origin_b)?;
        let ranked = decode_shiki_cards(&bytes_c, &origin_c)?;

        Ok(vec![
            ShelfSnapshot {
                kind: ShelfKind::Airing,
                title: SmolStr::new_static("Сейчас выходит"),
                has_more: ongoing.len() >= usize::from(limit),
                cards: ongoing,
            },
            ShelfSnapshot {
                kind: ShelfKind::Trending,
                title: SmolStr::new_static("Популярное"),
                has_more: popular.len() >= usize::from(limit),
                cards: popular,
            },
            ShelfSnapshot {
                kind: ShelfKind::Top,
                title: SmolStr::new_static("Топ по оценке"),
                has_more: ranked.len() >= usize::from(limit),
                cards: ranked,
            },
        ]
        .into_boxed_slice())
    }

    /// Searches Shikimori anime catalog by query and optional format/page.
    pub async fn search(
        &self,
        filter: &SearchFilter,
        per_page: u8,
        cancel: &CancellationToken,
    ) -> Result<SearchResults, NetError> {
        let limit = per_page.clamp(1, 50);
        let page = filter.page.max(1);
        let mut path = format!("/api/animes?limit={limit}&page={page}&censored=true");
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
        }
        if !filter.genres.is_empty() {
            path.push_str("&order=popularity");
        }

        let (origin, bytes) = self.get_json(&path, cancel).await?;
        let cards = decode_shiki_cards(&bytes, &origin)?;
        let has_more = cards.len() >= usize::from(limit);

        Ok(SearchResults {
            query: filter.query.clone(),
            cards,
            has_more,
        })
    }

    /// Fetches full media details by Shikimori/MAL ID.
    pub async fn fetch_media_detail(
        &self,
        mal_id: MalId,
        cancel: &CancellationToken,
    ) -> Result<MediaDetail, NetError> {
        let path = format!("/api/animes/{}", mal_id.get());
        let (origin, bytes) = self.get_json(&path, cancel).await?;
        decode_shiki_detail(&bytes, &origin)
    }

    /// Fetches airing calendar from `/api/calendar` into an [`AiringTable`].
    pub async fn fetch_airing_schedule(
        &self,
        cancel: &CancellationToken,
    ) -> Result<AiringTable, NetError> {
        let (origin, bytes) = self.get_json("/api/calendar", cancel).await?;
        decode_shiki_calendar(&bytes, &origin)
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
    #[serde(borrow)]
    name: Cow<'a, str>,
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
    duration: Option<u16>,
    #[serde(borrow)]
    aired_on: Option<Cow<'a, str>>,
    #[serde(borrow)]
    description: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    genres: Vec<RawShikiGenre<'a>>,
    #[serde(default, borrow)]
    studios: Vec<RawShikiStudio<'a>>,
}

#[derive(Deserialize)]
struct RawShikiCalendarItem<'a> {
    next_episode: Option<u16>,
    #[serde(borrow)]
    next_episode_at: Option<Cow<'a, str>>,
    #[serde(borrow)]
    anime: Option<RawShikiAnime<'a>>,
}

fn resolve_shiki_image(origin: &str, path: Option<&str>) -> Option<SafeImageUrl> {
    let raw = path?.trim();
    if raw.is_empty() {
        return None;
    }
    let full = if raw.starts_with("https://") {
        raw.to_owned()
    } else if raw.starts_with('/') {
        format!("{}{raw}", origin.trim_end_matches('/'))
    } else {
        return None;
    };
    SafeImageUrl::try_from(full).ok()
}

fn parse_shiki_score(raw: Option<&str>) -> Option<Score100> {
    let s = raw?.trim();
    let val: f64 = s.parse().ok()?;
    if val <= 0.0 {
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
    let rows: Vec<RawShikiAnime<'_>> = serde_json::from_slice(json_bytes)?;
    let mut table = MediaCardTable::with_capacity(rows.len());

    for row in rows {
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

        let card = MediaCard {
            id,
            mal_id,
            title: SmolStr::from(title),
            thumb_url,
            cover_url,
            genres: Arc::from([]),
            episodes: row.episodes.filter(|&e| e > 0),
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
    let raw: RawShikiDetail<'_> = serde_json::from_slice(json_bytes)?;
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
            g.russian
                .as_deref()
                .or(g.name.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(SmolStr::from)
        })
        .collect::<Vec<_>>()
        .into();

    let mut studios: SmallVec<[SmolStr; 4]> = SmallVec::new();
    for s in raw.studios.into_iter().take(4) {
        let name = s.name.trim();
        if !name.is_empty() {
            studios.push(SmolStr::from(name));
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
        episodes: raw.episodes.filter(|&e| e > 0),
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

    Ok(MediaDetail {
        card,
        native_title: None,
        russian_title,
        banner_url: None,
        description,
        studios,
        tags: Box::new([]),
        duration_mins: raw.duration.filter(|&d| d > 0),
        season: None,
        is_adult: false,
        shiki_score,
        related: Box::new([]),
        characters: Box::new([]),
    })
}

/// Decodes a Shikimori `/api/calendar` JSON array into an [`AiringTable`].
pub fn decode_shiki_calendar(json_bytes: &[u8], origin: &str) -> Result<AiringTable, NetError> {
    let rows: Vec<RawShikiCalendarItem<'_>> = serde_json::from_slice(json_bytes)?;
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

/// Strips Shikimori BBCode tags such as `[character=123]Name[/character]` while keeping inner text.
#[must_use]
pub fn strip_shikimori_bbcode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.char_indices().peekable();
    while let Some((_, ch)) = chars.next() {
        if ch == '[' {
            let mut found_close = false;
            for (_, inner) in chars.by_ref() {
                if inner == ']' {
                    found_close = true;
                    break;
                }
            }
            if !found_close {
                break;
            }
        } else {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

/// Parses an ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SS...`) into approximate UTC Unix seconds.
fn parse_iso8601_unix_secs(iso: &str) -> Option<i64> {
    let s = iso.trim();
    if s.len() < 19 {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: i64 = s.get(5..7)?.parse().ok()?;
    let day: i64 = s.get(8..10)?.parse().ok()?;
    let hour: i64 = s.get(11..13)?.parse().ok()?;
    let min: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19)?.parse().ok()?;

    // Howard Hinnant's civil-from-days inverse (days since 1970-01-01).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;

    let mut total = days * 86_400 + hour * 3600 + min * 60 + sec;
    // Handle trailing +HH:MM or -HH:MM offset if present.
    if let Some(tz) = s.get(19..) {
        if let Some(rest) = tz.strip_prefix('+') {
            if let (Some(oh), Some(om)) = (
                rest.get(0..2).and_then(|v| v.parse::<i64>().ok()),
                rest.get(3..5).and_then(|v| v.parse::<i64>().ok()),
            ) {
                total -= oh * 3600 + om * 60;
            }
        } else if let Some(rest) = tz.strip_prefix('-') {
            if let (Some(oh), Some(om)) = (
                rest.get(0..2).and_then(|v| v.parse::<i64>().ok()),
                rest.get(3..5).and_then(|v| v.parse::<i64>().ok()),
            ) {
                total += oh * 3600 + om * 60;
            }
        }
    }
    Some(total)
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
      "studios": [{"id": 11, "name": "Madhouse"}]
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

        let cal = decode_shiki_calendar(SHIKI_CALENDAR_FIXTURE, "https://shikimori.one")
            .expect("decode calendar");
        assert_eq!(cal.len(), 1);
        let a = cal.get(0).unwrap();
        assert_eq!(a.media_id.get(), 52991);
        assert_eq!(a.episode.get(), 12);
        assert_eq!(a.russian_title, Some("Фрирен"));
    }
}
