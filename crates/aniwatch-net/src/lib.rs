//! HTTP/2 networking, singleflight coalescing, priority scheduling, and external anime API clients.

pub mod aniliberty;
pub mod anilist;
pub mod aniskip;
pub mod animethemes;
pub mod client;
pub mod dataset;
pub mod download;
pub mod error;
pub mod hls_proxy;
pub mod jikan;
pub mod kodik;
pub mod oauth;
pub mod scheduler;
pub mod shikimori;
pub mod singleflight;
pub(crate) mod util;
#[cfg(feature = "watch-party")]
pub mod watch_party;
pub mod wifi_sync;

pub use aniliberty::{
    decode_release_json, decode_search_response, resolve_aniliberty_stream, AnilibertyClient,
    AnilibertyRelease, ANILIBERTY_API_BASE, ANILIBERTY_TRANSLATION_ID,
};
pub use anilist::{
    decode_airing_schedule, decode_home_shelves, decode_media_detail, decode_search_results,
    encode_graphql_body_into, parse_rate_limit_headers, rate_limit_error_from_headers,
    relation_sort_rank, AniListClient, RateLimitHeaders, ANILIST_GRAPHQL_ENDPOINT,
};
pub use aniskip::{decode_aniskip_response, AniSkipClient, ANISKIP_API_BASE};
pub use animethemes::{
    decode_animethemes_response, AnimeThemesClient, ANIMETHEMES_GRAPHQL_ENDPOINT,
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
pub use download::{
    download_stream_http, parse_media_segments, pick_best_master_variant, resolve_relative_url,
};
pub use error::NetError;
pub use hls_proxy::{is_hls_playlist_url, resume_segment_index, HlsProxy, HlsProxySession};
pub use jikan::{decode_jikan_episodes_flags, JikanClient, JIKAN_API_BASE};
pub use kodik::{
    decode_ftor_link, decode_kodik_search, extract_origin, extract_page_fields, pick_ftor_stream,
    KodikClient, KodikPageFields, KodikTranslationData, KODIK_PLAYER_BASE, KODIK_SEARCH_BASE,
};
pub use oauth::{
    anilist_authorize_url, shikimori_authorize_url, OAuthClient, ANILIST_OAUTH_AUTHORIZE,
    ANILIST_OAUTH_BASE, SHIKIMORI_OAUTH_BASE,
};
pub use scheduler::{PriorityScheduler, RequestLane};
pub use shikimori::{
    decode_shiki_calendar, decode_shiki_cards, decode_shiki_comments, decode_shiki_detail,
    decode_shiki_franchise, decode_shiki_related, strip_shikimori_bbcode, ShikimoriClient,
    ShikimoriFranchiseNode, SHIKIMORI_MIRRORS,
};
pub use singleflight::Singleflight;
