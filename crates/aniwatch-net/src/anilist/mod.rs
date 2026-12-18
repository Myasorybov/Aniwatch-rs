mod client;
mod decode;
mod queries;
mod raw;

#[cfg(test)]
mod tests;

pub const ANILIST_GRAPHQL_ENDPOINT: &str = "https://graphql.anilist.co";

pub use client::{
    encode_graphql_body_into, parse_rate_limit_headers, rate_limit_error_from_headers,
    AniListClient, RateLimitHeaders,
};
pub use decode::{
    decode_airing_schedule, decode_home_shelves, decode_media_detail, decode_search_results,
    relation_sort_rank,
};
