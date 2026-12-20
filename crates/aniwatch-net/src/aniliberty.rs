use std::borrow::Cow;
use std::sync::Arc;

use aniwatch_types::soa::EpisodeTable;
use aniwatch_types::video::{ResolvedStream, TranslationOption, VideoQuality, VideoSourceKind};
use aniwatch_types::{SafeImageUrl, SkipSegment};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::client::{validate_stream_url, NetClient};
use crate::error::NetError;
use crate::scheduler::RequestLane;
use crate::util::{parse_retry_after_secs, url_encode_component};

pub const ANILIBERTY_API_BASE: &str = "https://anilibria.top/api/v1";
pub const ANILIBERTY_TRANSLATION_ID: &str = "aniliberty";

const MAX_ANILIBERTY_JSON_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnilibertyRelease {
    pub id: u64,
    pub alias: SmolStr,
    pub title: SmolStr,
    pub episodes: EpisodeTable,
    pub ending_skips: Vec<(u16, SkipSegment)>,
}

impl AnilibertyRelease {
    #[must_use]
    pub fn ending_for_episode(&self, episode: u16) -> Option<SkipSegment> {
        self.ending_skips
            .iter()
            .find(|(num, _)| *num == episode)
            .map(|(_, seg)| *seg)
    }
    #[must_use]
    pub fn to_translation_option(&self) -> TranslationOption {
        TranslationOption {
            id: SmolStr::new_static(ANILIBERTY_TRANSLATION_ID),
            title: SmolStr::new_static("AniLiberty"),
            kind: VideoSourceKind::Aniliberty,
            episodes_count: u16::try_from(self.episodes.len()).unwrap_or(u16::MAX),
        }
    }
}

/// Client for Aniliberty (`anilibria.top/api/v1`) release search and HLS episode fetching.
pub struct AnilibertyClient {
    net: Arc<NetClient>,
    base_url: Box<str>,
}

impl AnilibertyClient {
    #[must_use]
    pub fn new(net: Arc<NetClient>) -> Self {
        Self::with_base_url(net, ANILIBERTY_API_BASE)
    }

    #[must_use]
    pub fn with_base_url(net: Arc<NetClient>, base_url: impl Into<Box<str>>) -> Self {
        Self {
            net,
            base_url: base_url.into(),
        }
    }

    /// Searches Aniliberty releases by title query.
    pub async fn search_releases(
        &self,
        query: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<AnilibertyRelease>, NetError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!(
            "{}/app/search/releases?query={}",
            self.base_url.trim_end_matches('/'),
            url_encode_component(trimmed)
        );
        let bytes = self.get_json(&url, cancel).await?;
        decode_search_response(&bytes)
    }

    /// Fetches a single release with full episode list by numeric ID or alias.
    pub async fn fetch_release(
        &self,
        alias_or_id: &str,
        cancel: &CancellationToken,
    ) -> Result<AnilibertyRelease, NetError> {
        let url = format!(
            "{}/anime/releases/{}",
            self.base_url.trim_end_matches('/'),
            url_encode_component(alias_or_id.trim())
        );
        let bytes = self.get_json(&url, cancel).await?;
        decode_release_json(&bytes)
    }

    async fn get_json(
        &self,
        url: &str,
        cancel: &CancellationToken,
    ) -> Result<bytes::Bytes, NetError> {
        self.net
            .scheduler()
            .run(RequestLane::ApiCritical, cancel, || async {
                let resp = self.net.http().get(url).send().await?;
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

                NetClient::read_response_limited(resp, MAX_ANILIBERTY_JSON_BYTES).await
            })
            .await
    }
}

/// Resolves the best available HLS stream for `episode` from an Aniliberty [`EpisodeTable`].
#[must_use]
pub fn resolve_aniliberty_stream(
    episodes: &EpisodeTable,
    episode: u16,
    preferred: VideoQuality,
) -> Option<ResolvedStream> {
    let idx = episodes.find_by_number(episode)?;
    let ep = episodes.get(idx)?;

    let candidates: [(VideoQuality, Option<&SafeImageUrl>); 3] = match preferred {
        VideoQuality::Q1080 => [
            (VideoQuality::Q1080, ep.hls_1080),
            (VideoQuality::Q720, ep.hls_720),
            (VideoQuality::Q480, ep.hls_480),
        ],
        VideoQuality::Q720 => [
            (VideoQuality::Q720, ep.hls_720),
            (VideoQuality::Q1080, ep.hls_1080),
            (VideoQuality::Q480, ep.hls_480),
        ],
        VideoQuality::Q480 => [
            (VideoQuality::Q480, ep.hls_480),
            (VideoQuality::Q720, ep.hls_720),
            (VideoQuality::Q1080, ep.hls_1080),
        ],
    };

    for (quality, maybe_url) in candidates {
        if let Some(url) = maybe_url {
            return Some(ResolvedStream {
                url: url.clone(),
                quality,
                source: VideoSourceKind::Aniliberty,
                referer: None,
            });
        }
    }
    None
}

// --- Zero-copy / borrowing JSON decoders ---

#[derive(Deserialize)]
struct RawAniName<'a> {
    #[serde(borrow)]
    main: Option<Cow<'a, str>>,
    #[serde(borrow)]
    english: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawAniSkip {
    start: Option<f64>,
    stop: Option<f64>,
}

#[derive(Deserialize)]
struct RawAniEpisode<'a> {
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
    ordinal: Option<f64>,
    duration: Option<f64>,
    opening: Option<RawAniSkip>,
    ending: Option<RawAniSkip>,
    #[serde(borrow)]
    hls_480: Option<Cow<'a, str>>,
    #[serde(borrow)]
    hls_720: Option<Cow<'a, str>>,
    #[serde(borrow)]
    hls_1080: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawAniRelease<'a> {
    #[serde(default)]
    id: u64,
    #[serde(borrow)]
    alias: Option<Cow<'a, str>>,
    #[serde(borrow)]
    name: Option<RawAniName<'a>>,
    #[serde(default, borrow)]
    episodes: Option<Vec<Option<RawAniEpisode<'a>>>>,
}

fn convert_release(raw: RawAniRelease<'_>) -> AnilibertyRelease {
    let title_str = raw
        .name
        .as_ref()
        .and_then(|n| n.main.as_deref().or(n.english.as_deref()))
        .unwrap_or("Untitled");
    let alias_str = raw.alias.as_deref().unwrap_or("");

    let raw_eps = raw.episodes.unwrap_or_default();
    let mut episodes = EpisodeTable::with_capacity(raw_eps.len());
    let mut ending_skips = Vec::new();

    for (idx, maybe_ep) in raw_eps.into_iter().enumerate() {
        let Some(ep) = maybe_ep else { continue };
        let number = match ep.ordinal {
            Some(o) if o.is_finite() && o > 0.0 => {
                let rounded = o.round();
                if (o - rounded).abs() > 1e-4 {
                    continue;
                }
                rounded.min(f64::from(u16::MAX)) as u16
            }
            Some(_) => continue,
            None => u16::try_from(idx + 1).unwrap_or(u16::MAX),
        };
        if number == 0 {
            continue;
        }
        let ep_title = ep
            .name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(SmolStr::from)
            .unwrap_or_else(|| SmolStr::from(format!("Серия {number}")));

        let hls_1080 = ep
            .hls_1080
            .as_deref()
            .and_then(|u| validate_stream_url(u).ok());
        let hls_720 = ep
            .hls_720
            .as_deref()
            .and_then(|u| validate_stream_url(u).ok());
        let hls_480 = ep
            .hls_480
            .as_deref()
            .and_then(|u| validate_stream_url(u).ok());

        let op_start = ep
            .opening
            .as_ref()
            .and_then(|s| s.start)
            .and_then(|v| (v.is_finite() && v >= 0.0).then_some(v.min(f64::from(u32::MAX)) as u32));
        let op_end = ep
            .opening
            .as_ref()
            .and_then(|s| s.stop)
            .and_then(|v| (v.is_finite() && v >= 0.0).then_some(v.min(f64::from(u32::MAX)) as u32));
        if let (Some(es), Some(ee)) = (
            ep.ending
                .as_ref()
                .and_then(|s| s.start)
                .and_then(|v| (v.is_finite() && v >= 0.0).then_some(v.min(f64::from(u32::MAX)) as u32)),
            ep.ending
                .as_ref()
                .and_then(|s| s.stop)
                .and_then(|v| (v.is_finite() && v >= 0.0).then_some(v.min(f64::from(u32::MAX)) as u32)),
        ) {
            if let Some(seg) = SkipSegment::new(es, ee) {
                ending_skips.push((number, seg));
            }
        }
        let duration_sec = ep
            .duration
            .and_then(|d| (d.is_finite() && d > 0.0).then_some(d.min(f64::from(u32::MAX)) as u32))
            .unwrap_or(0);

        episodes.push(
            number,
            ep_title,
            hls_1080,
            hls_720,
            hls_480,
            op_start,
            op_end,
            false,
            0,
            duration_sec,
        );
    }

    AnilibertyRelease {
        id: raw.id,
        alias: SmolStr::from(alias_str),
        title: SmolStr::from(title_str),
        episodes,
        ending_skips,
    }
}

/// Decodes an Aniliberty search response (supports both `[...]` and `{ data: [...] }`)
/// using zero-copy `sonic-rs` borrowing without `#[serde(untagged)]`.
pub fn decode_search_response(json_bytes: &[u8]) -> Result<Vec<AnilibertyRelease>, NetError> {
    #[derive(Deserialize)]
    struct Wrapped<'a> {
        #[serde(default, borrow)]
        data: Option<Vec<RawAniRelease<'a>>>,
    }

    let first_non_ws = json_bytes
        .iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace());
    let list = if first_non_ws == Some(b'[') {
        sonic_rs::from_slice::<Vec<RawAniRelease<'_>>>(json_bytes)?
    } else {
        let wrapped: Wrapped<'_> = sonic_rs::from_slice(json_bytes)?;
        wrapped.data.unwrap_or_default()
    };
    Ok(list.into_iter().map(convert_release).collect())
}

/// Decodes a single Aniliberty release JSON response.
pub fn decode_release_json(json_bytes: &[u8]) -> Result<AnilibertyRelease, NetError> {
    let raw: RawAniRelease<'_> = sonic_rs::from_slice(json_bytes)?;
    Ok(convert_release(raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH_FIXTURE: &[u8] = r#"{
      "data": [
        {
          "id": 9612,
          "alias": "sousou-no-frieren",
          "name": {
            "main": "Провожающая в последний путь Фрирен",
            "english": "Frieren: Beyond Journey's End"
          },
          "episodes": [
            {
              "ordinal": 1,
              "name": "Конец приключения",
              "duration": 1440,
              "opening": { "start": 85, "stop": 175 },
              "ending": { "start": 1330, "stop": 1420 },
              "hls_480": "https://cache.libria.fun/videos/1/480.m3u8",
              "hls_720": "https://cache.libria.fun/videos/1/720.m3u8",
              "hls_1080": "https://cache.libria.fun/videos/1/1080.m3u8"
            },
            {
              "ordinal": 2,
              "name": "",
              "duration": 1420,
              "hls_480": "http://insecure.example.com/480.m3u8",
              "hls_720": "https://127.0.0.1/ssrf.m3u8",
              "hls_1080": "https://cache.libria.fun/videos/2/1080.m3u8"
            }
          ]
        }
      ]
    }"#
    .as_bytes();

    #[test]
    fn decodes_aniliberty_release_and_filters_unsafe_urls() {
        let releases = decode_search_response(SEARCH_FIXTURE).expect("decode search");
        assert_eq!(releases.len(), 1);
        let rel = &releases[0];
        assert_eq!(rel.id, 9612);
        assert_eq!(rel.episodes.len(), 2);

        let ep1 = rel.episodes.get(0).unwrap();
        assert_eq!(ep1.number, 1);
        assert_eq!(ep1.opening_start_sec, Some(85));
        assert_eq!(ep1.opening_end_sec, Some(175));
        assert_eq!(rel.ending_for_episode(1), SkipSegment::new(1330, 1420));
        assert_eq!(rel.ending_for_episode(2), None);
        assert!(ep1.hls_1080.is_some());

        // Unsafe http:// and loopback 127.0.0.1 must be rejected by validate_stream_url.
        let ep2 = rel.episodes.get(1).unwrap();
        assert!(ep2.hls_480.is_none());
        assert!(ep2.hls_720.is_none());
        assert!(ep2.hls_1080.is_some());

        let stream = resolve_aniliberty_stream(&rel.episodes, 1, VideoQuality::Q720).unwrap();
        assert_eq!(stream.quality, VideoQuality::Q720);
        assert_eq!(stream.source, VideoSourceKind::Aniliberty);
    }
}
