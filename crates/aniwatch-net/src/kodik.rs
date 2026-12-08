use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use aniwatch_types::soa::EpisodeTable;
use aniwatch_types::video::{ResolvedStream, TranslationOption, VideoQuality, VideoSourceKind};
use aniwatch_types::MalId;
use bytes::BytesMut;
use reqwest::StatusCode;
use serde::Deserialize;
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::aniliberty::url_encode_component;
use crate::client::{validate_stream_url, NetClient};
use crate::error::NetError;
use crate::scheduler::RequestLane;

pub const KODIK_SEARCH_BASE: &str = "https://kodik-api.com";
pub const KODIK_PLAYER_BASE: &str = "https://kodikplayer.com";
const KODIK_PUBLIC_CLIENT_KEY: &str = "16f20d024a6fa20700b389c44d9ab159";
const KODIK_BROWSER_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36";

const MAX_KODIK_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KodikTranslationData {
    pub option: TranslationOption,
    pub episodes: EpisodeTable,
    pub episode_links: Vec<(u16, Box<str>)>,
}

/// Client for Kodik search and `/ftor` HLS stream resolution.
pub struct KodikClient {
    net: Arc<NetClient>,
    search_base: Box<str>,
    player_base: Box<str>,
}

impl KodikClient {
    #[must_use]
    pub fn new(net: Arc<NetClient>) -> Self {
        Self::with_bases(net, KODIK_SEARCH_BASE, KODIK_PLAYER_BASE)
    }

    #[must_use]
    pub fn with_bases(
        net: Arc<NetClient>,
        search_base: impl Into<Box<str>>,
        player_base: impl Into<Box<str>>,
    ) -> Self {
        Self {
            net,
            search_base: search_base.into(),
            player_base: player_base.into(),
        }
    }

    /// Searches Kodik translations & episodes by `mal_id` (Shikimori ID) or fallback `title`.
    pub async fn search_by_mal_or_title(
        &self,
        mal_id: Option<MalId>,
        title: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<KodikTranslationData>, NetError> {
        if let Some(id) = mal_id {
            let url = format!(
                "{}/search?token={}&shikimori_id={}&with_seasons=true&with_episodes=true&with_episodes_data=true&with_material_data=true",
                self.search_base.trim_end_matches('/'),
                KODIK_PUBLIC_CLIENT_KEY,
                id.get()
            );
            let bytes = self.get_bytes(&url, None, cancel).await?;
            let parsed = decode_kodik_search(&bytes)?;
            if !parsed.is_empty() {
                return Ok(parsed);
            }
        }

        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let url = format!(
            "{}/search?token={}&title={}&types=anime-serial,anime&with_seasons=true&with_episodes=true&with_episodes_data=true&with_material_data=true",
            self.search_base.trim_end_matches('/'),
            KODIK_PUBLIC_CLIENT_KEY,
            url_encode_component(trimmed)
        );
        let bytes = self.get_bytes(&url, None, cancel).await?;
        decode_kodik_search(&bytes)
    }

    /// Resolves a Kodik episode page URL into a validated HLS [`ResolvedStream`].
    pub async fn resolve_stream(
        &self,
        episode_page_url: &str,
        preferred_quality: VideoQuality,
        cancel: &CancellationToken,
    ) -> Result<ResolvedStream, NetError> {
        let normalized = normalize_kodik_url(episode_page_url, &self.player_base)?;
        let referer = format!("{}/", self.player_base.trim_end_matches('/'));

        let html_bytes = self.get_bytes(&normalized, Some(&referer), cancel).await?;
        let html = std::str::from_utf8(&html_bytes)
            .map_err(|_| NetError::Decode(SmolStr::new_static("kodik page not utf-8")))?;

        let fields = extract_page_fields(html, &normalized)?;
        let origin = extract_origin(&normalized)
            .unwrap_or_else(|| self.player_base.trim_end_matches('/'));
        let ftor_url = format!("{origin}/ftor");
        let stream_referer = format!("{origin}/");
        let form = fields.to_form_body();

        let ftor_bytes = self
            .net
            .scheduler()
            .run(RequestLane::ApiCritical, cancel, || async {
                let mut resp = self
                    .net
                    .http()
                    .post(&ftor_url)
                    .header(
                        reqwest::header::CONTENT_TYPE,
                        "application/x-www-form-urlencoded; charset=UTF-8",
                    )
                    .header("X-Requested-With", "XMLHttpRequest")
                    .header(reqwest::header::USER_AGENT, KODIK_BROWSER_UA)
                    .header(reqwest::header::REFERER, &normalized)
                    .header(reqwest::header::ORIGIN, origin)
                    .body(form)
                    .send()
                    .await?;
                let status = resp.status();
                if status == StatusCode::TOO_MANY_REQUESTS {
                    return Err(NetError::RateLimited {
                        retry_after_secs: 5,
                    });
                }
                if !status.is_success() {
                    return Err(NetError::HttpStatus {
                        status: status.as_u16(),
                        message: status.canonical_reason().unwrap_or("HTTP error").into(),
                    });
                }
                read_bounded(&mut resp, MAX_KODIK_BYTES).await
            })
            .await?;

        pick_ftor_stream(&ftor_bytes, preferred_quality, &stream_referer)
    }

    async fn get_bytes(
        &self,
        url: &str,
        referer: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<bytes::Bytes, NetError> {
        let ref_owned = referer.map(str::to_owned);
        self.net
            .scheduler()
            .run(RequestLane::ApiCritical, cancel, || async {
                let mut req = self
                    .net
                    .http()
                    .get(url)
                    .header(reqwest::header::USER_AGENT, KODIK_BROWSER_UA);
                if let Some(r) = ref_owned.as_deref() {
                    req = req.header(reqwest::header::REFERER, r);
                }
                let mut resp = req.send().await?;
                let status = resp.status();
                if status == StatusCode::TOO_MANY_REQUESTS {
                    return Err(NetError::RateLimited {
                        retry_after_secs: 5,
                    });
                }
                if !status.is_success() {
                    return Err(NetError::HttpStatus {
                        status: status.as_u16(),
                        message: status.canonical_reason().unwrap_or("HTTP error").into(),
                    });
                }
                read_bounded(&mut resp, MAX_KODIK_BYTES).await
            })
            .await
    }
}

async fn read_bounded(
    resp: &mut reqwest::Response,
    max_bytes: usize,
) -> Result<bytes::Bytes, NetError> {
    let mut buf = BytesMut::with_capacity(8192);
    while let Some(chunk) = resp.chunk().await? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(NetError::ResponseTooLarge { limit: max_bytes });
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf.freeze())
}

fn normalize_kodik_url(raw: &str, player_base: &str) -> Result<String, NetError> {
    let trimmed = raw.trim();
    let full = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else if trimmed.starts_with('/') {
        format!("{}{trimmed}", player_base.trim_end_matches('/'))
    } else {
        trimmed.to_owned()
    };
    let validated = validate_stream_url(&full)?;
    Ok(validated.as_str().to_owned())
}

// --- Search JSON decoding ---

#[derive(Deserialize)]
struct RawKodikSearch<'a> {
    #[serde(default, borrow)]
    results: Vec<RawKodikResult<'a>>,
}

#[derive(Deserialize)]
struct RawKodikResult<'a> {
    #[serde(borrow)]
    link: Option<Cow<'a, str>>,
    #[serde(borrow)]
    translation: Option<RawKodikTranslation<'a>>,
    episodes_count: Option<u16>,
    #[serde(default, borrow)]
    seasons: Option<BTreeMap<Cow<'a, str>, Option<RawKodikSeason<'a>>>>,
}

#[derive(Deserialize)]
struct RawKodikTranslation<'a> {
    id: Option<u32>,
    #[serde(borrow)]
    title: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawKodikSeason<'a> {
    #[serde(default, borrow)]
    episodes: Option<BTreeMap<Cow<'a, str>, RawKodikEpisodeValue<'a>>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawKodikEpisodeValue<'a> {
    Link(#[serde(borrow)] Cow<'a, str>),
    Obj {
        #[serde(borrow)]
        link: Option<Cow<'a, str>>,
        #[serde(borrow)]
        title: Option<Cow<'a, str>>,
    },
    Null,
}

/// Decodes a Kodik `/search` JSON response into [`KodikTranslationData`] entries.
pub fn decode_kodik_search(json_bytes: &[u8]) -> Result<Vec<KodikTranslationData>, NetError> {
    let parsed: RawKodikSearch<'_> = serde_json::from_slice(json_bytes)?;
    let mut out = Vec::with_capacity(parsed.results.len());

    for item in parsed.results {
        let Some(tr) = item.translation else {
            continue;
        };
        let Some(tr_id) = tr.id else {
            continue;
        };
        let tr_title = tr
            .title
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Kodik");

        let mut ep_rows: Vec<(u16, SmolStr, Box<str>)> = Vec::new();
        if let Some(seasons) = item.seasons {
            for (_season_num, maybe_season) in seasons {
                let Some(season) = maybe_season else {
                    continue;
                };
                let Some(eps) = season.episodes else {
                    continue;
                };
                for (ep_key, val) in eps {
                    let Ok(num) = ep_key.trim().parse::<u16>() else {
                        continue;
                    };
                    if num == 0 {
                        continue;
                    }
                    let (link, title) = match val {
                        RawKodikEpisodeValue::Link(l) => (l, None),
                        RawKodikEpisodeValue::Obj { link: Some(l), title } => (l, title),
                        _ => continue,
                    };
                    let ep_title = title
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .map(SmolStr::from)
                        .unwrap_or_else(|| SmolStr::from(format!("Серия {num}")));
                    ep_rows.push((num, ep_title, link.into_owned().into_boxed_str()));
                }
            }
        } else if let Some(movie_link) = item.link {
            ep_rows.push((
                1,
                SmolStr::new_static("Фильм"),
                movie_link.into_owned().into_boxed_str(),
            ));
        }

        ep_rows.sort_by_key(|r| r.0);
        ep_rows.dedup_by_key(|r| r.0);

        let mut episodes = EpisodeTable::with_capacity(ep_rows.len());
        let mut episode_links = Vec::with_capacity(ep_rows.len());
        for (num, title, link) in ep_rows {
            episodes.push(num, title, None, None, None, None, None, false, 0, 0);
            episode_links.push((num, link));
        }

        let episodes_count = item
            .episodes_count
            .unwrap_or_else(|| u16::try_from(episodes.len()).unwrap_or(u16::MAX));

        out.push(KodikTranslationData {
            option: TranslationOption {
                id: SmolStr::from(tr_id.to_string()),
                title: SmolStr::from(tr_title),
                kind: VideoSourceKind::Kodik,
                episodes_count,
            },
            episodes,
            episode_links,
        });
    }

    Ok(out)
}

// --- /ftor page extraction & link decoding ---

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KodikPageFields {
    pub d: Box<str>,
    pub d_sign: Box<str>,
    pub pd: Box<str>,
    pub pd_sign: Box<str>,
    pub r#ref: Box<str>,
    pub ref_sign: Box<str>,
    pub media_type: Box<str>,
    pub hash: Box<str>,
    pub id: Box<str>,
}

impl KodikPageFields {
    fn to_form_body(&self) -> String {
        format!(
            "d={}&d_sign={}&pd={}&pd_sign={}&ref={}&ref_sign={}&bad_user=false&cdn_is_working=true&type={}&hash={}&id={}",
            url_encode_component(&self.d),
            url_encode_component(&self.d_sign),
            url_encode_component(&self.pd),
            url_encode_component(&self.pd_sign),
            url_encode_component(&self.r#ref),
            url_encode_component(&self.ref_sign),
            url_encode_component(&self.media_type),
            url_encode_component(&self.hash),
            url_encode_component(&self.id),
        )
    }
}

/// Extracts `scheme://host[:port]` origin from a URL.
#[must_use]
pub fn extract_origin(url: &str) -> Option<&str> {
    let scheme_end = url.find("://")?;
    let after_scheme = &url[scheme_end + 3..];
    let host_len = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    if host_len == 0 {
        return None;
    }
    Some(&url[..scheme_end + 3 + host_len])
}

/// Extracts signed `/ftor` parameters from a Kodik episode HTML page and its URL.
pub fn extract_page_fields(html: &str, page_url: &str) -> Result<KodikPageFields, NetError> {
    let d = extract_js_var(html, "domain")
        .or_else(|| extract_js_var(html, "d"))
        .unwrap_or("");
    let d_sign = extract_non_empty_var(html, "d_sign")
        .ok_or_else(|| NetError::Decode(SmolStr::new_static("kodik page missing d_sign")))?;
    let pd = extract_js_var(html, "pd").unwrap_or("");
    let pd_sign = extract_non_empty_var(html, "pd_sign")
        .ok_or_else(|| NetError::Decode(SmolStr::new_static("kodik page missing pd_sign")))?;
    let r#ref = extract_js_var(html, "ref").unwrap_or("");
    let ref_sign = extract_non_empty_var(html, "ref_sign")
        .ok_or_else(|| NetError::Decode(SmolStr::new_static("kodik page missing ref_sign")))?;

    let url_fallback = parse_url_video_info(page_url);
    let media_type = extract_vinfo_field(html, "type")
        .or_else(|| url_fallback.map(|(t, _, _)| t))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| NetError::Decode(SmolStr::new_static("kodik page missing videoInfo.type")))?;
    let id = extract_vinfo_field(html, "id")
        .or_else(|| url_fallback.map(|(_, i, _)| i))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| NetError::Decode(SmolStr::new_static("kodik page missing videoInfo.id")))?;
    let hash = extract_vinfo_field(html, "hash")
        .or_else(|| url_fallback.map(|(_, _, h)| h))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| NetError::Decode(SmolStr::new_static("kodik page missing videoInfo.hash")))?;

    Ok(KodikPageFields {
        d: d.into(),
        d_sign: d_sign.into(),
        pd: pd.into(),
        pd_sign: pd_sign.into(),
        r#ref: r#ref.into(),
        ref_sign: ref_sign.into(),
        media_type: media_type.into(),
        hash: hash.into(),
        id: id.into(),
    })
}

fn extract_non_empty_var<'a>(html: &'a str, name: &str) -> Option<&'a str> {
    extract_js_var(html, name).filter(|s| !s.is_empty())
}

fn extract_js_var<'a>(html: &'a str, name: &str) -> Option<&'a str> {
    // Match `var <ws> <name> <ws> = <ws> ['"]([^'"]*)['"]`
    let mut offset = 0;
    while let Some(pos) = html[offset..].find("var") {
        let abs = offset + pos;
        let before_ok = abs == 0
            || !html.as_bytes()[abs - 1].is_ascii_alphanumeric()
                && html.as_bytes()[abs - 1] != b'_';
        let after_var = &html[abs + 3..];
        let trimmed = after_var.trim_start_matches(|c: char| c.is_ascii_whitespace());
        if before_ok && trimmed.len() < after_var.len() {
            if let Some(val) = match_lhs_quote(trimmed, name, true) {
                return Some(val);
            }
        }
        offset = abs + 3;
    }

    // Fallback: `<name> : ['"]...['"]` or `<name> = ['"]...['"]`
    extract_assigned_str(html, name)
}

fn extract_vinfo_field<'a>(html: &'a str, field: &str) -> Option<&'a str> {
    let vinfo = format!("vInfo.{field}");
    if let Some(v) = extract_assigned_str(html, &vinfo).filter(|s| !s.is_empty()) {
        return Some(v);
    }
    let video_info = format!("videoInfo.{field}");
    if let Some(v) = extract_assigned_str(html, &video_info).filter(|s| !s.is_empty()) {
        return Some(v);
    }
    extract_non_empty_var(html, field)
}

fn extract_assigned_str<'a>(html: &'a str, lhs: &str) -> Option<&'a str> {
    let mut offset = 0;
    while let Some(pos) = html[offset..].find(lhs) {
        let abs = offset + pos;
        let before_ok = abs == 0
            || !html.as_bytes()[abs - 1].is_ascii_alphanumeric()
                && html.as_bytes()[abs - 1] != b'_'
                && html.as_bytes()[abs - 1] != b'.';
        if before_ok {
            if let Some(val) = match_lhs_quote(&html[abs..], lhs, false) {
                return Some(val);
            }
        }
        offset = abs + lhs.len();
    }
    None
}

fn match_lhs_quote<'a>(s: &'a str, lhs: &str, eq_only: bool) -> Option<&'a str> {
    let rest = s.strip_prefix(lhs)?;
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let rest = if let Some(r) = rest.strip_prefix('=') {
        r
    } else if !eq_only {
        rest.strip_prefix(':')?
    } else {
        return None;
    };
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let quote = rest.chars().next().filter(|&c| c == '"' || c == '\'')?;
    let inner = &rest[quote.len_utf8()..];
    let end = inner.find(quote)?;
    Some(&inner[..end])
}

fn parse_url_video_info(page_url: &str) -> Option<(&str, &str, &str)> {
    let path_start = page_url
        .find("://")
        .and_then(|i| page_url[i + 3..].find('/').map(|j| i + 3 + j))
        .unwrap_or(0);
    let path = page_url[path_start..].split(['?', '#']).next()?;
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    for win in segments.windows(3) {
        let [kind, id, hash] = [win[0], win[1], win[2]];
        let is_kind = kind.eq_ignore_ascii_case("video")
            || kind.eq_ignore_ascii_case("seria")
            || kind.eq_ignore_ascii_case("serial");
        let is_id = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
        let is_hash = !hash.is_empty() && hash.bytes().all(|b| b.is_ascii_alphanumeric());
        if is_kind && is_id && is_hash {
            return Some((kind, id, hash));
        }
    }
    None
}

/// Decodes a Kodik `/ftor` link (either plaintext `//...` or Caesar-shifted base64 `.m3u8`).
#[must_use]
pub fn decode_ftor_link(src: &str) -> Option<String> {
    if src.contains("//") {
        return normalize_protocol(src);
    }

    for shift in 1..=25u8 {
        let shifted = shift_ascii_letters(src, shift);
        let Some(bytes) = decode_base64(&shifted) else {
            continue;
        };
        let Ok(plain) = std::str::from_utf8(&bytes) else {
            continue;
        };
        if plain.contains(".m3u8") && (plain.starts_with("//") || plain.starts_with("http")) {
            return normalize_protocol(plain);
        }
    }
    None
}

fn normalize_protocol(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.starts_with("//") {
        Some(format!("https:{trimmed}"))
    } else if trimmed.starts_with("https://") {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn shift_ascii_letters(input: &str, by: u8) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let next = match b {
            b'A'..=b'Z' => b'A' + (b - b'A' + by) % 26,
            b'a'..=b'z' => b'a' + (b - b'a' + by) % 26,
            _ => b,
        };
        out.push(next as char);
    }
    out
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity((input.len() * 3) / 4);
    let mut acc: u32 = 0;
    let mut bits: u8 = 0;

    for b in input.bytes() {
        if b == b'=' {
            break;
        }
        let val = TABLE.iter().position(|&c| c == b)? as u32;
        acc = (acc << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

#[derive(Deserialize)]
struct FtorResponse<'a> {
    #[serde(default, borrow)]
    links: BTreeMap<Cow<'a, str>, Vec<FtorLink<'a>>>,
}

#[derive(Deserialize)]
struct FtorLink<'a> {
    #[serde(borrow)]
    src: Option<Cow<'a, str>>,
}

/// Picks the best matching validated stream from a Kodik `/ftor` JSON response.
pub fn pick_ftor_stream(
    json_bytes: &[u8],
    preferred_quality: VideoQuality,
    referer: &str,
) -> Result<ResolvedStream, NetError> {
    let parsed: FtorResponse<'_> = serde_json::from_slice(json_bytes)?;
    let order: [(VideoQuality, &str); 3] = match preferred_quality {
        VideoQuality::Q1080 => [
            (VideoQuality::Q1080, "1080"),
            (VideoQuality::Q720, "720"),
            (VideoQuality::Q480, "480"),
        ],
        VideoQuality::Q720 => [
            (VideoQuality::Q720, "720"),
            (VideoQuality::Q1080, "1080"),
            (VideoQuality::Q480, "480"),
        ],
        VideoQuality::Q480 => [
            (VideoQuality::Q480, "480"),
            (VideoQuality::Q720, "720"),
            (VideoQuality::Q1080, "1080"),
        ],
    };

    for (quality, key) in order {
        let Some(entries) = parsed.links.get(key) else {
            continue;
        };
        for entry in entries {
            let Some(src) = entry.src.as_deref() else {
                continue;
            };
            let Some(decoded) = decode_ftor_link(src) else {
                continue;
            };
            if let Ok(url) = validate_stream_url(&decoded) {
                return Ok(ResolvedStream {
                    url,
                    quality,
                    source: VideoSourceKind::Kodik,
                    referer: Some(referer.into()),
                });
            }
        }
    }

    Err(NetError::Decode(SmolStr::from(
        "kodik /ftor returned no valid HTTPS HLS streams",
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KODIK_SEARCH_FIXTURE: &[u8] = r#"{
      "results": [
        {
          "link": "//kodik.info/seria/12345/abc/720p",
          "translation": { "id": 610, "title": "AniDUB" },
          "episodes_count": 2,
          "seasons": {
            "1": {
              "episodes": {
                "1": { "link": "//kodik.info/seria/1001/h1/720p", "title": "Серия 1" },
                "2": "//kodik.info/seria/1002/h2/720p"
              }
            }
          }
        }
      ]
    }"#
    .as_bytes();

    const KODIK_PAGE_HTML: &str = r#"
    <script>
      var domain = "kodikplayer.com";
      var d_sign = "sig_d";
      var pd = "kodikplayer.com";
      var pd_sign = "sig_pd";
      var ref = "https://kodikplayer.com/";
      var ref_sign = "sig_ref";
      videoInfo.type = "seria";
      videoInfo.hash = "deadbeef";
      videoInfo.id = "1001";
    </script>
    "#;

    #[test]
    fn decodes_kodik_search_and_page_fields() {
        let list = decode_kodik_search(KODIK_SEARCH_FIXTURE).expect("decode kodik");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].option.id, "610");
        assert_eq!(list[0].option.title, "AniDUB");
        assert_eq!(list[0].episodes.len(), 2);
        assert_eq!(list[0].episode_links[0].0, 1);

        let fields = extract_page_fields(KODIK_PAGE_HTML, "https://kodikplayer.com/seria/1001/deadbeef/720p").expect("extract fields");
        assert_eq!(fields.d_sign.as_ref(), "sig_d");
        assert_eq!(fields.media_type.as_ref(), "seria");
        assert_eq!(fields.id.as_ref(), "1001");
    }

    #[test]
    fn extracts_vinfo_with_varying_whitespace_and_url_fallback() {
        let vinfo_html = r#"
        <script>
          var   d='kodik.info';
          var d_sign = 'sig_d2';
          var pd="kodik.info";
          var pd_sign   =   "sig_pd2";
          var ref = '';
          var ref_sign='sig_ref2';
          vInfo.type='serial';
          vInfo.id = "5555";
          vInfo.hash   =  'abc123def';
        </script>
        "#;
        let fields = extract_page_fields(vinfo_html, "https://kodik.info/serial/1/0/720p")
            .expect("vInfo fields");
        assert_eq!(fields.d.as_ref(), "kodik.info");
        assert_eq!(fields.d_sign.as_ref(), "sig_d2");
        assert_eq!(fields.pd_sign.as_ref(), "sig_pd2");
        assert_eq!(fields.ref_sign.as_ref(), "sig_ref2");
        assert_eq!(fields.media_type.as_ref(), "serial");
        assert_eq!(fields.id.as_ref(), "5555");
        assert_eq!(fields.hash.as_ref(), "abc123def");

        // Fallback to URL path when vInfo/videoInfo are absent.
        let minimal_html = r#"
        <script>
          var d_sign = "s1";
          var pd_sign = "s2";
          var ref_sign = "s3";
        </script>
        "#;
        let fallback = extract_page_fields(
            minimal_html,
            "https://kodik.info/seria/12345/deadbeef01/720p",
        )
        .expect("url fallback");
        assert_eq!(fallback.media_type.as_ref(), "seria");
        assert_eq!(fallback.id.as_ref(), "12345");
        assert_eq!(fallback.hash.as_ref(), "deadbeef01");

        assert_eq!(
            extract_origin("https://kodik.info/seria/12345/deadbeef01/720p"),
            Some("https://kodik.info")
        );
        assert_eq!(extract_origin("https://kodikplayer.com"), Some("https://kodikplayer.com"));
        assert_eq!(extract_origin("invalid"), None);
    }

    #[test]
    fn decodes_ftor_caesar_base64_and_rejects_ssrf() {
        // Plain //cdn.example.com/hls/master.m3u8 -> base64 -> shifted by 26-7 = 19 (decoded by shift 7)
        let plain = "//cdn.example.com/hls/master.m3u8";
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let bytes = plain.as_bytes();
        let mut b64 = String::new();
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = *chunk.get(1).unwrap_or(&0) as u32;
            let b2 = *chunk.get(2).unwrap_or(&0) as u32;
            let n = (b0 << 16) | (b1 << 8) | b2;
            b64.push(TABLE[((n >> 18) & 63) as usize] as char);
            b64.push(TABLE[((n >> 12) & 63) as usize] as char);
            if chunk.len() > 1 {
                b64.push(TABLE[((n >> 6) & 63) as usize] as char);
            } else {
                b64.push('=');
            }
            if chunk.len() > 2 {
                b64.push(TABLE[(n & 63) as usize] as char);
            } else {
                b64.push('=');
            }
        }
        let encoded = shift_ascii_letters(&b64, 19);
        let ftor_json = format!(
            r#"{{"links":{{"720":[{{"src":"{encoded}"}}],"480":[{{"src":"//127.0.0.1/evil.m3u8"}}]}}}}"#
        );

        let stream = pick_ftor_stream(
            ftor_json.as_bytes(),
            VideoQuality::Q720,
            "https://kodikplayer.com/",
        )
        .expect("pick stream");
        assert_eq!(stream.quality, VideoQuality::Q720);
        assert_eq!(stream.url.as_str(), "https://cdn.example.com/hls/master.m3u8");

        // SSRF 127.0.0.1 must be rejected even if requested directly at Q480 if Q720 wasn't there.
        let ssrf_json = br#"{"links":{"480":[{"src":"//127.0.0.1/evil.m3u8"}]}}"#;
        assert!(pick_ftor_stream(ssrf_json, VideoQuality::Q480, "https://kodikplayer.com/").is_err());
    }
}
