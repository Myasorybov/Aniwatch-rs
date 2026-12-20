use std::borrow::Cow;
use std::sync::Arc;

use aniwatch_types::{EpisodeNumber, EpisodeSkipTimes, MalId, SkipSegment};
use reqwest::StatusCode;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use crate::client::NetClient;
use crate::error::NetError;
use crate::scheduler::RequestLane;
use crate::util::parse_retry_after_secs;

pub const ANISKIP_API_BASE: &str = "https://api.aniskip.com/v2";
const MAX_ANISKIP_JSON_BYTES: usize = 256 * 1024;

/// Client for AniSkip v2 (`api.aniskip.com/v2/skip-times`) opening/ending timecodes.
pub struct AniSkipClient {
    net: Arc<NetClient>,
    base_url: Box<str>,
}

impl AniSkipClient {
    #[must_use]
    pub fn new(net: Arc<NetClient>) -> Self {
        Self::with_base_url(net, ANISKIP_API_BASE)
    }

    #[must_use]
    pub fn with_base_url(net: Arc<NetClient>, base_url: impl Into<Box<str>>) -> Self {
        Self {
            net,
            base_url: base_url.into(),
        }
    }

    /// Fetches OP/ED skip segments for `(mal_id, episode)`. Returns empty skip times on HTTP 404.
    pub async fn fetch_skip_times(
        &self,
        mal_id: MalId,
        episode: EpisodeNumber,
        cancel: &CancellationToken,
    ) -> Result<EpisodeSkipTimes, NetError> {
        let url = format!(
            "{}/skip-times/{}/{}?types=op&types=ed&types=mixed-op&types=mixed-ed&episodeLength=0",
            self.base_url.trim_end_matches('/'),
            mal_id.get(),
            episode.get()
        );
        self.net
            .scheduler()
            .run(RequestLane::ApiBackground, cancel, || async {
                let resp = self.net.http().get(&url).send().await?;
                let status = resp.status();
                if status == StatusCode::NOT_FOUND {
                    return Ok(EpisodeSkipTimes::default());
                }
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
                let bytes = NetClient::read_response_limited(resp, MAX_ANISKIP_JSON_BYTES).await?;
                decode_aniskip_response(&bytes)
            })
            .await
    }
}

#[derive(Deserialize)]
struct RawSkipInterval {
    #[serde(rename = "startTime")]
    start_time: Option<f64>,
    #[serde(rename = "endTime")]
    end_time: Option<f64>,
}

#[derive(Deserialize)]
struct RawSkipResult<'a> {
    interval: Option<RawSkipInterval>,
    #[serde(rename = "skipType", borrow)]
    skip_type: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawSkipResponse<'a> {
    #[serde(default)]
    found: bool,
    #[serde(default, borrow)]
    results: Vec<RawSkipResult<'a>>,
}

fn parse_segment(interval: &RawSkipInterval) -> Option<SkipSegment> {
    let start = interval.start_time?;
    let end = interval.end_time?;
    if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start {
        return None;
    }
    let s = start.round().min(f64::from(u32::MAX)) as u32;
    let e = end.round().min(f64::from(u32::MAX)) as u32;
    SkipSegment::new(s, e)
}

/// Decodes an AniSkip v2 `/skip-times` JSON payload into [`EpisodeSkipTimes`].
pub fn decode_aniskip_response(json_bytes: &[u8]) -> Result<EpisodeSkipTimes, NetError> {
    let parsed: RawSkipResponse<'_> = sonic_rs::from_slice(json_bytes)?;
    if !parsed.found {
        return Ok(EpisodeSkipTimes::default());
    }

    let mut op: Option<SkipSegment> = None;
    let mut mixed_op: Option<SkipSegment> = None;
    let mut ed: Option<SkipSegment> = None;
    let mut mixed_ed: Option<SkipSegment> = None;

    for item in parsed.results {
        let Some(ref interval) = item.interval else {
            continue;
        };
        let Some(seg) = parse_segment(interval) else {
            continue;
        };
        match item.skip_type.as_deref() {
            Some("op") if op.is_none() => op = Some(seg),
            Some("mixed-op") if mixed_op.is_none() => mixed_op = Some(seg),
            Some("ed") if ed.is_none() => ed = Some(seg),
            Some("mixed-ed") if mixed_ed.is_none() => mixed_ed = Some(seg),
            _ => {}
        }
    }

    Ok(EpisodeSkipTimes {
        opening: op.or(mixed_op),
        ending: ed.or(mixed_ed),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_aniskip_op_and_ed_and_prefers_exact_over_mixed() {
        let body = br#"{
          "found": true,
          "results": [
            { "skipType": "mixed-op", "interval": { "startTime": 10.2, "endTime": 100.8 } },
            { "skipType": "op", "interval": { "startTime": 85.4, "endTime": 175.6 } },
            { "skipType": "ed", "interval": { "startTime": 1331.2, "endTime": 1421.7 } },
            { "skipType": "recap", "interval": { "startTime": 0.0, "endTime": 50.0 } }
          ]
        }"#;
        let parsed = decode_aniskip_response(body).expect("decode");
        assert_eq!(parsed.opening, SkipSegment::new(85, 176));
        assert_eq!(parsed.ending, SkipSegment::new(1331, 1422));
    }

    #[test]
    fn handles_not_found_and_invalid_intervals() {
        let empty = br#"{"found":false,"results":[]}"#;
        assert_eq!(decode_aniskip_response(empty).unwrap(), EpisodeSkipTimes::default());

        let bad = br#"{
          "found": true,
          "results": [
            { "skipType": "op", "interval": { "startTime": 100.0, "endTime": 90.0 } },
            { "skipType": "mixed-ed", "interval": { "startTime": 1300.0, "endTime": 1390.0 } }
          ]
        }"#;
        let parsed = decode_aniskip_response(bad).unwrap();
        assert_eq!(parsed.opening, None);
        assert_eq!(parsed.ending, SkipSegment::new(1300, 1390));
    }
}
