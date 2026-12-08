//! HTTP/2 networking, singleflight coalescing, priority scheduling, and external anime API clients.

pub mod anilist;
pub mod client;
pub mod error;
pub mod scheduler;
pub mod singleflight;

pub use anilist::{
    decode_airing_schedule, decode_home_shelves, decode_media_detail, decode_search_results,
    parse_rate_limit_headers, rate_limit_error_from_headers, AniListClient, RateLimitHeaders,
    ANILIST_GRAPHQL_ENDPOINT,
};
pub use client::{
    select_card_image, select_smallest_variant, NetClient, NetConfig, ProxyMode, ProxySettings,
};
pub use error::NetError;
pub use scheduler::{PriorityScheduler, RequestLane};
pub use singleflight::Singleflight;
