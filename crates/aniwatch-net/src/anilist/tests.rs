use aniwatch_types::{MediaFormat, MediaSeason, SafeImageUrl, ShelfKind};
use reqwest::header::{HeaderMap, HeaderValue};
use smol_str::SmolStr;

use crate::error::NetError;

use super::queries::{HOME_SHELVES_QUERY, MEDIA_DETAIL_QUERY, SEARCH_BY_IDS_QUERY, SEARCH_QUERY};
use super::{
    decode_airing_schedule, decode_home_shelves, decode_media_detail,
    rate_limit_error_from_headers,
};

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
    assert!(HOME_SHELVES_QUERY.contains("$isAdult: Boolean"));
    assert!(!HOME_SHELVES_QUERY.contains("isAdult: false"));
    assert!(SEARCH_QUERY.contains("$isAdult: Boolean"));
    assert!(!SEARCH_QUERY.contains("isAdult: false"));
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
    assert_eq!(
        frieren.cover_url.map(SafeImageUrl::as_str),
        Some("https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx154587.jpg")
    );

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
    assert_eq!(
        detail.card.cover_url.as_ref().map(SafeImageUrl::as_str),
        Some("https://s4.anilist.co/xl.jpg")
    );
    assert_eq!(detail.duration_mins, Some(24));
    assert_eq!(detail.season, Some(MediaSeason::Fall));
    assert!(!detail.is_adult);

    let airing = decode_airing_schedule(AIRING_FIXTURE, true).expect("decode airing");
    assert_eq!(airing.len(), 1);
    let entry = airing.get(0).unwrap();
    assert_eq!(entry.media_id.get(), 154587);
    assert_eq!(entry.episode.get(), 12);
    assert_eq!(entry.airing_at_sec, 1_733_688_000);

    let uncensored_airing =
        decode_airing_schedule(AIRING_FIXTURE, false).expect("decode uncensored airing");
    assert_eq!(uncensored_airing.len(), 2);
    assert_eq!(uncensored_airing.get(1).unwrap().media_id.get(), 999_999);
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

#[test]
fn search_by_ids_query_supports_id_in_and_id_mal_in() {
    assert!(SEARCH_BY_IDS_QUERY.contains("$idIn: [Int]"));
    assert!(SEARCH_BY_IDS_QUERY.contains("$idMalIn: [Int]"));
    assert!(SEARCH_BY_IDS_QUERY.contains("$isAdult: Boolean"));
    assert!(SEARCH_BY_IDS_QUERY.contains("id_in: $idIn"));
    assert!(SEARCH_BY_IDS_QUERY.contains("idMal_in: $idMalIn"));
}

#[tokio::test]
async fn search_by_ids_empty_slice_returns_empty_without_http() {
    use std::sync::Arc;
    use aniwatch_types::{CatalogSort, SearchFilter};
    use tokio_util::sync::CancellationToken;

    let cfg = crate::client::NetConfig {
        https_only: false,
        ..Default::default()
    };
    let net = Arc::new(crate::client::NetClient::new(&cfg).unwrap());
    let client = super::AniListClient::with_endpoint(net, "http://127.0.0.1:1");
    let filter = SearchFilter {
        query: SmolStr::new_static("фрирен"),
        format: None,
        season: None,
        year: None,
        genres: smallvec::SmallVec::new(),
        page: 2,
        sort: CatalogSort::Popularity,
    };
    let res = client
        .search_by_ids(&filter, &[], 24, true, &CancellationToken::new())
        .await
        .expect("empty ids should short-circuit without HTTP");
    assert!(res.cards.is_empty());
    assert!(!res.has_more);
    assert_eq!(res.page, 2);
    assert_eq!(res.query.as_str(), "фрирен");
}

#[test]
fn media_detail_query_and_decoder_keep_all_unique_anime_relations_with_high_res_covers() {
    assert!(MEDIA_DETAIL_QUERY.contains("coverImage { medium large extraLarge }"));

    let mut edges = Vec::new();
    // Self-link (should be skipped)
    edges.push(r#"{"relationType":"OTHER","node":{"id":100,"idMal":100,"type":"ANIME","title":{"romaji":"Self","english":null,"native":null},"coverImage":{"medium":"https://s4.anilist.co/self_m.jpg","large":"https://s4.anilist.co/self_l.jpg","extraLarge":"https://s4.anilist.co/self_xl.jpg"}}}"#.to_owned());
    // Manga (should be skipped)
    edges.push(r#"{"relationType":"ADAPTATION","node":{"id":200,"idMal":200,"type":"MANGA","title":{"romaji":"Manga","english":null,"native":null},"coverImage":{"medium":"https://s4.anilist.co/m.jpg","large":null,"extraLarge":null}}}"#.to_owned());
    // 15 unique anime relations (>12 cap) + 1 duplicate
    for i in 1..=15u32 {
        let rel = match i {
            1 => "CHARACTER",
            14 => "SEQUEL",
            15 => "PREQUEL",
            _ => "SIDE_STORY",
        };
        let id = 1000 + i;
        edges.push(format!(
            r#"{{"relationType":"{rel}","node":{{"id":{id},"idMal":{id},"type":"ANIME","title":{{"romaji":"Rel {i}","english":"Rel {i}","native":null}},"coverImage":{{"medium":"https://s4.anilist.co/m{i}.jpg","large":"https://s4.anilist.co/l{i}.jpg","extraLarge":"https://s4.anilist.co/xl{i}.jpg"}}}}}}"#
        ));
    }
    edges.push(r#"{"relationType":"OTHER","node":{"id":1002,"idMal":1002,"type":"ANIME","title":{"romaji":"Dup","english":null,"native":null},"coverImage":{"medium":"https://s4.anilist.co/dup.jpg","large":null,"extraLarge":null}}}"#.to_owned());

    let json = format!(
        r#"{{"data":{{"Media":{{"id":100,"idMal":100,"title":{{"romaji":"Root","english":"Root","native":null}},"coverImage":{{"medium":null,"large":null,"extraLarge":null}},"genres":[],"episodes":12,"seasonYear":2024,"averageScore":80,"format":"TV","bannerImage":null,"description":"","studios":{{"nodes":[]}},"tags":[],"duration":24,"season":"FALL","isAdult":false,"relations":{{"edges":[{}]}}}}}}}}"#,
        edges.join(",")
    );

    let detail = decode_media_detail(json.as_bytes()).expect("decode detail relations");
    assert_eq!(detail.related.len(), 15);
    assert_eq!(detail.related[0].relation.as_str(), "PREQUEL");
    assert_eq!(detail.related[1].relation.as_str(), "SEQUEL");
    assert_eq!(
        detail.related.last().unwrap().relation.as_str(),
        "CHARACTER"
    );
    assert_eq!(
        detail.related[0].cover_url.as_ref().map(SafeImageUrl::as_str),
        Some("https://s4.anilist.co/xl15.jpg")
    );
    assert_eq!(
        detail.related[0].thumb_url.as_ref().map(SafeImageUrl::as_str),
        Some("https://s4.anilist.co/m15.jpg")
    );
}
