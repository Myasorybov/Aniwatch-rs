use std::sync::Arc;

use aniwatch_types::{EpisodeFlags, MalId};
use reqwest::StatusCode;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use crate::client::NetClient;
use crate::error::NetError;
use crate::scheduler::RequestLane;
use crate::util::parse_retry_after_secs;

pub const JIKAN_API_BASE: &str = "https://api.jikan.moe/v4";
const MAX_JIKAN_JSON_BYTES: usize = 512 * 1024;
const MAX_PAGES: u16 = 5;

/// Lightweight Jikan v4 client for fetching episode filler/recap flags.
pub struct JikanClient {
    net: Arc<NetClient>,
    base_url: Box<str>,
}

impl JikanClient {
    #[must_use]
    pub fn new(net: Arc<NetClient>) -> Self {
        Self::with_base_url(net, JIKAN_API_BASE)
    }

    #[must_use]
    pub fn with_base_url(net: Arc<NetClient>, base_url: impl Into<Box<str>>) -> Self {
        Self {
            net,
            base_url: base_url.into(),
        }
    }

    /// Fetches filler/recap flags for a MAL ID (up to 500 episodes, 5 pages max).
    pub async fn fetch_episode_flags(
        &self,
        mal_id: MalId,
        cancel: &CancellationToken,
    ) -> Result<Vec<EpisodeFlags>, NetError> {
        let mut all = Vec::new();
        for page in 1..=MAX_PAGES {
            let url = format!(
                "{}/anime/{}/episodes?page={page}",
                self.base_url.trim_end_matches('/'),
                mal_id.get()
            );
            let (mut flags, has_next) = self
                .net
                .scheduler()
                .run(RequestLane::ApiBackground, cancel, || async {
                    let resp = self.net.http().get(&url).send().await?;
                    let status = resp.status();
                    if status == StatusCode::NOT_FOUND {
                        return Ok((Vec::new(), false));
                    }
                    if status == StatusCode::TOO_MANY_REQUESTS {
                        let retry_after_secs = parse_retry_after_secs(resp.headers(), 3);
                        return Err(NetError::RateLimited { retry_after_secs });
                    }
                    if !status.is_success() {
                        return Err(NetError::HttpStatus {
                            status: status.as_u16(),
                            message: status.canonical_reason().unwrap_or("HTTP error").into(),
                        });
                    }
                    let bytes =
                        NetClient::read_response_limited(resp, MAX_JIKAN_JSON_BYTES).await?;
                    decode_jikan_episodes_flags(&bytes)
                })
                .await?;
            all.append(&mut flags);
            if !has_next {
                break;
            }
        }
        all.sort_unstable_by_key(|f| f.episode);
        all.dedup_by_key(|f| f.episode);
        Ok(all)
    }
}

#[derive(Deserialize)]
struct RawJikanPagination {
    #[serde(default)]
    has_next_page: bool,
}

#[derive(Deserialize)]
struct RawJikanEpisode {
    mal_id: u32,
    #[serde(default)]
    filler: bool,
    #[serde(default)]
    recap: bool,
}

#[derive(Deserialize)]
struct RawJikanEpisodesResponse {
    #[serde(default)]
    data: Vec<RawJikanEpisode>,
    pagination: Option<RawJikanPagination>,
}

/// Decodes a Jikan v4 `/anime/{id}/episodes` payload, keeping only filler/recap entries.
pub fn decode_jikan_episodes_flags(json_bytes: &[u8]) -> Result<(Vec<EpisodeFlags>, bool), NetError> {
    let parsed: RawJikanEpisodesResponse = sonic_rs::from_slice(json_bytes)?;
    let flags = parsed
        .data
        .into_iter()
        .filter(|ep| ep.filler || ep.recap)
        .filter_map(|ep| {
            let episode = u16::try_from(ep.mal_id).ok().filter(|&n| n > 0)?;
            Some(EpisodeFlags {
                episode,
                filler: ep.filler,
                recap: ep.recap,
            })
        })
        .collect();
    let has_next = parsed.pagination.is_some_and(|p| p.has_next_page);
    Ok((flags, has_next))
}

#[cfg(test)]
mod tests {
    use super::decode_jikan_episodes_flags;

    #[test]
    fn decodes_only_filler_and_recap_episodes() {
        let json = br#"{
            "pagination": {"has_next_page": true},
            "data": [
                {"mal_id": 1, "filler": false, "recap": false},
                {"mal_id": 2, "filler": true, "recap": false},
                {"mal_id": 3, "filler": false, "recap": true},
                {"mal_id": 4, "filler": true, "recap": true}
            ]
        }"#;
        let (flags, has_next) = decode_jikan_episodes_flags(json).unwrap();
        assert!(has_next);
        assert_eq!(flags.len(), 3);
        assert_eq!(flags[0].episode, 2);
        assert!(flags[0].filler && !flags[0].recap);
        assert_eq!(flags[1].episode, 3);
        assert!(!flags[1].filler && flags[1].recap);
        assert_eq!(flags[2].episode, 4);
        assert!(flags[2].filler && flags[2].recap);
    }
}
