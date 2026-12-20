use std::collections::HashSet;
use std::num::NonZeroU32;
use std::sync::Arc;

use aniwatch_types::soa::{AiringTable, MediaCardTable};
use aniwatch_types::{
    CharacterCard, EpisodeNumber, MalId, MediaCard, MediaDetail, MediaFormat, MediaId,
    MediaSeason, RelatedMedia, SafeImageUrl, Score100, SearchFilter, SearchResults, ShelfKind,
    ShelfSnapshot,
};
use serde::Deserialize;
use smallvec::SmallVec;
use smol_str::SmolStr;

use crate::error::NetError;
use crate::util::{studio_compact_key, studio_core_key};

use super::raw::{GqlEnvelope, RawCoverImage, RawMedia, RawMediaPage, RawPageInfo, RawTitle};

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

/// Canonical sort rank for related/franchise entries so prequels and sequels appear first.
#[must_use]
pub fn relation_sort_rank(relation: &str) -> u8 {
    match relation {
        "PREQUEL" => 0,
        "SEQUEL" => 1,
        "PARENT" => 2,
        "SIDE_STORY" => 3,
        "ALTERNATIVE" => 4,
        "SPIN_OFF" => 5,
        "SUMMARY" | "COMPILATION" | "CONTAINS" => 6,
        "FRANCHISE" => 7,
        _ => 8,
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

fn check_gql_data<T>(env: GqlEnvelope<'_, T>) -> Result<T, NetError> {
    if let Some(first_err) = env.errors.first() {
        return Err(NetError::GraphQl(SmolStr::from(first_err.message.as_ref())));
    }
    env.data
        .ok_or_else(|| NetError::GraphQl(SmolStr::new_static("missing GraphQL data field")))
}

fn pick_title<'a>(title: Option<&'a RawTitle<'a>>) -> Option<&'a str> {
    title.and_then(|t| {
        t.english
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| t.romaji.as_deref().map(str::trim).filter(|s| !s.is_empty()))
            .or_else(|| t.native.as_deref().map(str::trim).filter(|s| !s.is_empty()))
    })
}

fn convert_card(raw: &RawMedia<'_>) -> Option<MediaCard> {
    let id = MediaId::try_from(raw.id).ok()?;
    let mal_id = raw.id_mal.and_then(|v| MalId::try_from(v).ok());

    let title_str = pick_title(raw.title.as_ref()).unwrap_or("Untitled");

    let thumb_url = raw
        .cover_image
        .as_ref()
        .and_then(|c| c.medium.as_deref())
        .and_then(|u| SafeImageUrl::try_from(u).ok());
    let cover_url = raw
        .cover_image
        .as_ref()
        .and_then(|c| c.extra_large.as_deref().or(c.large.as_deref()))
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

    let env: GqlEnvelope<'_, HomeData<'_>> = sonic_rs::from_slice(json_bytes)?;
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

    let env: GqlEnvelope<'_, SearchData<'_>> = sonic_rs::from_slice(json_bytes)?;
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
        page: 1,
    })
}

/// Resolves the best AniList studio ID matching `studio_name` from a `FindStudio` response.
pub fn decode_best_studio_id(
    json_bytes: &[u8],
    studio_name: &str,
) -> Result<Option<NonZeroU32>, NetError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct FindStudioData<'a> {
        #[serde(borrow)]
        page: StudioPage<'a>,
    }

    #[derive(Deserialize)]
    struct StudioPage<'a> {
        #[serde(default, borrow)]
        studios: Vec<RawStudioCandidate<'a>>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawStudioCandidate<'a> {
        id: u32,
        #[serde(borrow)]
        name: std::borrow::Cow<'a, str>,
        #[serde(default)]
        is_animation_studio: bool,
    }

    let env: GqlEnvelope<'_, FindStudioData<'_>> = sonic_rs::from_slice(json_bytes)?;
    let data = check_gql_data(env)?;

    let valid: Vec<(NonZeroU32, &str, bool)> = data
        .page
        .studios
        .iter()
        .filter_map(|s| {
            let id = NonZeroU32::new(s.id)?;
            Some((id, s.name.as_ref(), s.is_animation_studio))
        })
        .collect();
    if valid.is_empty() {
        return Ok(None);
    }

    let target_compact = studio_compact_key(studio_name);
    let target_core = studio_core_key(studio_name);

    let pick_matching = |key_fn: fn(&str) -> String, target: &str| -> Option<NonZeroU32> {
        if target.is_empty() {
            return None;
        }
        let mut first_match = None;
        for &(id, name, is_anim) in &valid {
            if key_fn(name) == target {
                if is_anim {
                    return Some(id);
                }
                if first_match.is_none() {
                    first_match = Some(id);
                }
            }
        }
        first_match
    };

    let chosen = pick_matching(studio_compact_key, &target_compact)
        .or_else(|| pick_matching(studio_core_key, &target_core))
        .or_else(|| valid.iter().find(|&&(_, _, anim)| anim).map(|&(id, _, _)| id))
        .or_else(|| valid.first().map(|&(id, _, _)| id));

    Ok(chosen)
}

fn title_matches_query(title: Option<&RawTitle<'_>>, query_lower: &str) -> bool {
    let Some(t) = title else {
        return false;
    };
    let contains = |field: Option<&std::borrow::Cow<'_, str>>| {
        field.is_some_and(|s| s.to_lowercase().contains(query_lower))
    };
    contains(t.romaji.as_ref()) || contains(t.english.as_ref()) || contains(t.native.as_ref())
}

/// Decodes a `Studio(id) { media(...) }` GraphQL response, applying censorship and local filters.
pub fn decode_studio_media_page(
    json_bytes: &[u8],
    filter: &SearchFilter,
    censored: bool,
) -> Result<SearchResults, NetError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct StudioData<'a> {
        #[serde(borrow)]
        studio: Option<RawStudioWithMedia<'a>>,
    }

    #[derive(Deserialize)]
    struct RawStudioWithMedia<'a> {
        #[serde(borrow)]
        media: Option<RawStudioMediaConn<'a>>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawStudioMediaConn<'a> {
        page_info: Option<RawPageInfo>,
        #[serde(default, borrow)]
        nodes: Vec<RawMedia<'a>>,
    }

    let env: GqlEnvelope<'_, StudioData<'_>> = sonic_rs::from_slice(json_bytes)?;
    let data = check_gql_data(env)?;
    let page = filter.page.max(1);
    let Some(conn) = data.studio.and_then(|s| s.media) else {
        return Ok(SearchResults {
            query: filter.query.clone(),
            cards: MediaCardTable::new(),
            has_more: false,
            page,
        });
    };

    let query_lower = filter.query.trim().to_lowercase();
    let mut cards = MediaCardTable::with_capacity(conn.nodes.len());
    for raw in &conn.nodes {
        if raw.media_type.as_deref().is_some_and(|t| t != "ANIME") {
            continue;
        }
        if censored && raw.is_adult {
            continue;
        }
        if let Some(season) = filter.season {
            if parse_season(raw.season.as_deref()) != Some(season) {
                continue;
            }
        }
        if !query_lower.is_empty() && !title_matches_query(raw.title.as_ref(), &query_lower) {
            continue;
        }
        let Some(card) = convert_card(raw) else {
            continue;
        };
        if let Some(fmt) = filter.format {
            if card.format != fmt {
                continue;
            }
        }
        if let Some(year) = filter.year {
            if card.year != Some(year) {
                continue;
            }
        }
        if !filter.genres.is_empty()
            && !filter.genres.iter().all(|wanted| {
                card.genres
                    .iter()
                    .any(|g| g.eq_ignore_ascii_case(wanted.as_str()))
            })
        {
            continue;
        }
        cards.push(card, None);
    }

    Ok(SearchResults {
        query: filter.query.clone(),
        cards,
        has_more: conn.page_info.is_some_and(|p| p.has_next_page),
        page,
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

    let env: GqlEnvelope<'_, DetailData<'_>> = sonic_rs::from_slice(json_bytes)?;
    let data = check_gql_data(env)?;
    let raw = data
        .media
        .ok_or_else(|| NetError::GraphQl(SmolStr::new_static("media not found")))?;

    convert_media_detail(raw)
}

/// Decodes a batched `MediaDetailsBatch` GraphQL JSON response into [`MediaDetail`] entries.
pub fn decode_media_details_batch(json_bytes: &[u8]) -> Result<Vec<MediaDetail>, NetError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct BatchDetailData<'a> {
        #[serde(borrow)]
        page: RawMediaPage<'a>,
    }

    let env: GqlEnvelope<'_, BatchDetailData<'_>> = sonic_rs::from_slice(json_bytes)?;
    let data = check_gql_data(env)?;
    let mut details = Vec::with_capacity(data.page.media.len());
    for raw in data.page.media {
        if let Ok(detail) = convert_media_detail(raw) {
            details.push(detail);
        }
    }
    Ok(details)
}

fn convert_media_detail(raw: RawMedia<'_>) -> Result<MediaDetail, NetError> {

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
            let mut seen = HashSet::with_capacity(conn.edges.len() + 1);
            seen.insert(card.id);
            let mut items: Vec<RelatedMedia> = conn
                .edges
                .into_iter()
                .filter_map(|edge| {
                    let node = edge.node?;
                    if node.media_type.as_deref() != Some("ANIME") {
                        return None;
                    }
                    let id = MediaId::try_from(node.id).ok()?;
                    if !seen.insert(id) {
                        return None;
                    }
                    let mal_id = node.id_mal.and_then(|v| MalId::try_from(v).ok());
                    let title = pick_title(node.title.as_ref()).unwrap_or("Untitled");
                    let thumb_url = node
                        .cover_image
                        .as_ref()
                        .and_then(|c| c.medium.as_deref())
                        .and_then(|u| SafeImageUrl::try_from(u).ok());
                    let cover_url = node
                        .cover_image
                        .as_ref()
                        .and_then(|c| c.extra_large.as_deref().or(c.large.as_deref()))
                        .and_then(|u| SafeImageUrl::try_from(u).ok());
                    Some(RelatedMedia {
                        id,
                        mal_id,
                        title: SmolStr::from(title),
                        russian_title: None,
                        relation: SmolStr::from(edge.relation_type.as_deref().unwrap_or("RELATED")),
                        thumb_url,
                        cover_url,
                    })
                })
                .collect();
            items.sort_by_key(|r| relation_sort_rank(r.relation.as_str()));
            items.into_boxed_slice()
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
pub fn decode_airing_schedule(json_bytes: &[u8], censored: bool) -> Result<AiringTable, NetError> {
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

    let env: GqlEnvelope<'_, AiringData<'_>> = sonic_rs::from_slice(json_bytes)?;
    let data = check_gql_data(env)?;

    let mut table = AiringTable::with_capacity(data.page.airing_schedules.len());
    for item in data.page.airing_schedules {
        let Some(media) = item.media else {
            continue;
        };
        if censored && media.is_adult {
            continue;
        }
        let Ok(media_id) = MediaId::try_from(media.id) else {
            continue;
        };
        let Ok(episode) = EpisodeNumber::try_from(item.episode) else {
            continue;
        };
        let title_str = pick_title(media.title.as_ref()).unwrap_or("");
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
