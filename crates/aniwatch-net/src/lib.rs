//! HTTP/2 networking, singleflight coalescing, priority scheduling, and external anime API clients.

pub mod aniliberty;
pub mod anilist;
pub mod client;
pub mod dataset;
pub mod error;
pub mod kodik;
pub mod scheduler;
pub mod shikimori;
pub mod singleflight;

pub use aniliberty::{
    decode_release_json, decode_search_response, resolve_aniliberty_stream, AnilibertyClient,
    AnilibertyRelease, ANILIBERTY_API_BASE, ANILIBERTY_TRANSLATION_ID,
};
pub use anilist::{
    decode_airing_schedule, decode_home_shelves, decode_media_detail, decode_search_results,
    parse_rate_limit_headers, rate_limit_error_from_headers, AniListClient, RateLimitHeaders,
    ANILIST_GRAPHQL_ENDPOINT,
};
pub use client::{
    probe_url, select_card_image, select_smallest_variant, validate_stream_url, NetClient,
    NetConfig, ProxyMode, ProxySettings,
};
pub use dataset::{
    decode_map_json, decode_titles_json, gunzip_limited, verify_sha256, DatasetClient,
    DatasetFetchResult, DatasetFileRef, DatasetManifest, DatasetPayload,
    ANIMORI_DATA_RELEASE_BASE,
};
pub use error::NetError;
pub use kodik::{
    decode_ftor_link, decode_kodik_search, extract_origin, extract_page_fields, pick_ftor_stream,
    KodikClient, KodikPageFields, KodikTranslationData, KODIK_PLAYER_BASE, KODIK_SEARCH_BASE,
};
pub use scheduler::{PriorityScheduler, RequestLane};
pub use shikimori::{
    decode_shiki_calendar, decode_shiki_cards, decode_shiki_detail, strip_shikimori_bbcode,
    ShikimoriClient, SHIKIMORI_MIRRORS,
};
pub use singleflight::Singleflight;
