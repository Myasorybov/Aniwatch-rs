use std::collections::HashSet;
use std::io::{Read, Write};

use aniwatch_types::{
    MagicLink, MalId, MediaId, Score100, SharedCollectionEntry, SharedCollectionPayload,
    WatchPartyInvite, WatchStatus, MAX_PARTY_DIRECT_ADDRS,
};
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::error::CoreError;

pub const MAGIC_LINK_WEB_BASE: &str = "https://myasorybov.github.io/Aniwatch-rs/open/";
pub const MAGIC_LINK_SCHEME: &str = "aniwatch";
pub const MAX_SHARED_COLLECTION_ITEMS: usize = 500;
pub const MAX_LINK_PAYLOAD_CHARS: usize = 8192;
pub const MAX_LINK_DECOMPRESSED_BYTES: usize = 32 * 1024;
pub const MAX_PARTY_LINK_DECOMPRESSED_BYTES: usize = 4096;
pub const MAX_PARTY_RELAY_URL_BYTES: usize = 256;
pub const MAX_COLLECTION_TITLE_BYTES: usize = 80;

const MAGIC_LINK_HOST: &str = "myasorybov.github.io";
const MAGIC_LINK_PATH_PREFIX: &str = "/Aniwatch-rs/open";
const WIRE_VERSION: u8 = 1;
const DEFAULT_COLLECTION_TITLE: &str = "Коллекция";

#[derive(Debug, Serialize, Deserialize)]
struct WireSharedItem {
    id: u32,
    mal: Option<u32>,
    st: u8,
    p: u16,
    sc: Option<u8>,
}

#[derive(Debug, Serialize, Deserialize)]
struct WireSharedCollection {
    v: u8,
    name: SmolStr,
    items: Vec<WireSharedItem>,
}

#[derive(Debug, Serialize, Deserialize)]
struct WireWatchPartyInvite {
    v: u8,
    id: [u8; 32],
    sec: [u8; 16],
    r: Option<SmolStr>,
    ip: Vec<SmolStr>,
    a: Option<u32>,
    m: Option<u32>,
    ep: Option<u16>,
}

const fn watch_status_to_u8(status: WatchStatus) -> u8 {
    status as u8
}

const fn watch_status_from_u8(raw: u8) -> Option<WatchStatus> {
    match raw {
        0 => Some(WatchStatus::Watching),
        1 => Some(WatchStatus::Completed),
        2 => Some(WatchStatus::Paused),
        3 => Some(WatchStatus::Dropped),
        4 => Some(WatchStatus::Planning),
        5 => Some(WatchStatus::Repeating),
        _ => None,
    }
}

fn sanitize_collection_title(raw: &str) -> SmolStr {
    let mut cleaned = String::with_capacity(raw.len().min(MAX_COLLECTION_TITLE_BYTES));
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        if cleaned.len() + ch.len_utf8() > MAX_COLLECTION_TITLE_BYTES {
            break;
        }
        cleaned.push(ch);
    }
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        SmolStr::new_static(DEFAULT_COLLECTION_TITLE)
    } else {
        SmolStr::from(trimmed)
    }
}

/// Encodes an anime share link (`https://myasorybov.github.io/Aniwatch-rs/open/?a=<id>[&m=<mal>]`).
#[must_use]
pub fn encode_anime_magic_link(media_id: MediaId, mal_id: Option<MalId>) -> String {
    match mal_id {
        Some(mal) => format!("{MAGIC_LINK_WEB_BASE}?a={}&m={}", media_id.get(), mal.get()),
        None => format!("{MAGIC_LINK_WEB_BASE}?a={}", media_id.get()),
    }
}

/// Encodes a collection payload into a serverless HTTPS magic link
/// (`postcard` -> raw `deflate` -> unpadded `base64url`).
pub fn encode_collection_magic_link(payload: &SharedCollectionPayload) -> Result<String, CoreError> {
    let mut seen = HashSet::with_capacity(payload.entries.len().min(MAX_SHARED_COLLECTION_ITEMS));
    let mut items = Vec::with_capacity(payload.entries.len().min(MAX_SHARED_COLLECTION_ITEMS));
    for entry in payload.entries.iter() {
        if items.len() >= MAX_SHARED_COLLECTION_ITEMS {
            break;
        }
        if !seen.insert(entry.media_id) {
            continue;
        }
        items.push(WireSharedItem {
            id: entry.media_id.get(),
            mal: entry.mal_id.map(MalId::get),
            st: watch_status_to_u8(entry.status),
            p: entry.progress,
            sc: entry.score.map(Score100::get),
        });
    }
    if items.is_empty() {
        return Err(CoreError::InvalidMagicLink("collection is empty"));
    }

    let wire = WireSharedCollection {
        v: WIRE_VERSION,
        name: sanitize_collection_title(payload.title.as_str()),
        items,
    };
    let raw_bytes = postcard::to_allocvec(&wire)
        .map_err(|_| CoreError::InvalidMagicLink("failed to serialize collection"))?;
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(&raw_bytes)
        .map_err(|_| CoreError::InvalidMagicLink("failed to compress collection"))?;
    let compressed = encoder
        .finish()
        .map_err(|_| CoreError::InvalidMagicLink("failed to finalize compression"))?;
    let encoded = base64url_encode_no_pad(&compressed);
    if encoded.len() > MAX_LINK_PAYLOAD_CHARS {
        return Err(CoreError::InvalidMagicLink(
            "collection payload exceeds maximum link size",
        ));
    }

    Ok(format!("{MAGIC_LINK_WEB_BASE}?c={encoded}"))
}

/// Encodes a Watch Party invite into a serverless HTTPS magic link
/// (`postcard` -> raw `deflate` -> unpadded `base64url`).
pub fn encode_watch_party_magic_link(invite: &WatchPartyInvite) -> Result<String, CoreError> {
    if invite.direct_addrs.len() > MAX_PARTY_DIRECT_ADDRS {
        return Err(CoreError::InvalidMagicLink(
            "too many direct addresses in watch party invite",
        ));
    }
    if let Some(ref relay) = invite.relay_url {
        validate_party_relay_url(relay.as_str())?;
    }
    if invite.episode == Some(0) {
        return Err(CoreError::InvalidMagicLink(
            "watch party episode must be > 0",
        ));
    }

    let wire = WireWatchPartyInvite {
        v: WIRE_VERSION,
        id: invite.host_id,
        sec: invite.room_secret,
        r: invite.relay_url.clone(),
        ip: invite.direct_addrs.to_vec(),
        a: invite.media_id.map(MediaId::get),
        m: invite.mal_id.map(MalId::get),
        ep: invite.episode,
    };
    let raw_bytes = postcard::to_allocvec(&wire)
        .map_err(|_| CoreError::InvalidMagicLink("failed to serialize watch party invite"))?;
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(&raw_bytes)
        .map_err(|_| CoreError::InvalidMagicLink("failed to compress watch party invite"))?;
    let compressed = encoder
        .finish()
        .map_err(|_| CoreError::InvalidMagicLink("failed to finalize compression"))?;
    let encoded = base64url_encode_no_pad(&compressed);
    if encoded.len() > MAX_LINK_PAYLOAD_CHARS {
        return Err(CoreError::InvalidMagicLink(
            "watch party payload exceeds maximum link size",
        ));
    }
    Ok(format!("{MAGIC_LINK_WEB_BASE}?p={encoded}"))
}

/// Parses an Aniwatch magic link (`https://...`, `http://...`, or `aniwatch://...`).
pub fn parse_magic_link(raw: &str) -> Result<MagicLink, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidMagicLink("empty link"));
    }
    let without_frag = trimmed.split('#').next().unwrap_or(trimmed);
    let (scheme, rest) = without_frag
        .split_once("://")
        .ok_or(CoreError::InvalidMagicLink("missing URL scheme"))?;

    if scheme.eq_ignore_ascii_case(MAGIC_LINK_SCHEME) {
        return parse_native_uri(rest);
    }
    if scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http") {
        return parse_web_url(rest);
    }
    Err(CoreError::InvalidMagicLink("unsupported URL scheme"))
}

fn parse_native_uri(rest: &str) -> Result<MagicLink, CoreError> {
    let (path_part, query) = rest
        .split_once('?')
        .map_or((rest, ""), |(p, q)| (p, q));
    let mut parts = path_part.split('/').filter(|s| !s.is_empty());
    let host = parts
        .next()
        .ok_or(CoreError::InvalidMagicLink("missing aniwatch URI action"))?;
    let first_seg = parts.next();

    if host.eq_ignore_ascii_case("anime") {
        if let Some(id_str) = first_seg {
            let media_id = parse_media_id(id_str)?;
            let mal_id = query_param(query, "m")
                .map(parse_mal_id)
                .transpose()?;
            return Ok(MagicLink::Anime { media_id, mal_id });
        }
        return parse_query_target(query);
    }

    if host.eq_ignore_ascii_case("collection") {
        if let Some(c_val) = first_seg {
            return decode_collection_param(c_val).map(MagicLink::Collection);
        }
        if let Some(c_val) = query_param(query, "c") {
            return decode_collection_param(c_val).map(MagicLink::Collection);
        }
        return Err(CoreError::InvalidMagicLink(
            "missing collection payload parameter",
        ));
    }

    if host.eq_ignore_ascii_case("party") {
        if let Some(p_val) = first_seg {
            return decode_watch_party_param(p_val).map(MagicLink::WatchParty);
        }
        if let Some(p_val) = query_param(query, "p") {
            return decode_watch_party_param(p_val).map(MagicLink::WatchParty);
        }
        return Err(CoreError::InvalidMagicLink(
            "missing watch party payload parameter",
        ));
    }

    if host.eq_ignore_ascii_case("open") {
        return parse_query_target(query);
    }

    Err(CoreError::InvalidMagicLink("unknown aniwatch URI action"))
}

fn parse_web_url(rest: &str) -> Result<MagicLink, CoreError> {
    let (authority_and_path, query) = rest
        .split_once('?')
        .map_or((rest, ""), |(p, q)| (p, q));
    let (authority, path) = authority_and_path
        .find('/')
        .map_or((authority_and_path, "/"), |idx| authority_and_path.split_at(idx));

    let host = authority.split(':').next().unwrap_or(authority);
    if !host.eq_ignore_ascii_case(MAGIC_LINK_HOST) {
        return Err(CoreError::InvalidMagicLink("unrecognized link host"));
    }

    let trimmed_path = path.trim_end_matches('/');
    if !trimmed_path.eq_ignore_ascii_case(MAGIC_LINK_PATH_PREFIX) {
        return Err(CoreError::InvalidMagicLink("unrecognized link path"));
    }

    parse_query_target(query)
}

fn parse_query_target(query: &str) -> Result<MagicLink, CoreError> {
    if let Some(p_val) = query_param(query, "p") {
        return decode_watch_party_param(p_val).map(MagicLink::WatchParty);
    }
    if let Some(c_val) = query_param(query, "c") {
        return decode_collection_param(c_val).map(MagicLink::Collection);
    }
    if let Some(a_val) = query_param(query, "a") {
        let media_id = parse_media_id(a_val)?;
        let mal_id = query_param(query, "m")
            .map(parse_mal_id)
            .transpose()?;
        return Ok(MagicLink::Anime { media_id, mal_id });
    }
    Err(CoreError::InvalidMagicLink(
        "link is missing anime or collection parameter",
    ))
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == key && !v.is_empty() {
            return Some(v);
        }
    }
    None
}

fn parse_media_id(raw: &str) -> Result<MediaId, CoreError> {
    let val: u32 = raw
        .parse()
        .map_err(|_| CoreError::InvalidMagicLink("invalid anime id"))?;
    MediaId::try_from(val).map_err(|_| CoreError::InvalidMagicLink("anime id must be > 0"))
}

fn parse_mal_id(raw: &str) -> Result<MalId, CoreError> {
    let val: u32 = raw
        .parse()
        .map_err(|_| CoreError::InvalidMagicLink("invalid MAL id"))?;
    MalId::try_from(val).map_err(|_| CoreError::InvalidMagicLink("MAL id must be > 0"))
}

fn decode_collection_param(encoded: &str) -> Result<SharedCollectionPayload, CoreError> {
    if encoded.is_empty() || encoded.len() > MAX_LINK_PAYLOAD_CHARS {
        return Err(CoreError::InvalidMagicLink(
            "collection payload length out of range",
        ));
    }
    let compressed = base64url_decode_no_pad(encoded)?;
    let decoder = DeflateDecoder::new(compressed.as_slice());
    let mut decompressed = Vec::with_capacity(compressed.len().saturating_mul(3).min(MAX_LINK_DECOMPRESSED_BYTES));
    let mut limited = decoder.take(MAX_LINK_DECOMPRESSED_BYTES as u64 + 1);
    limited
        .read_to_end(&mut decompressed)
        .map_err(|_| CoreError::InvalidMagicLink("corrupt compressed collection payload"))?;
    if decompressed.len() > MAX_LINK_DECOMPRESSED_BYTES {
        return Err(CoreError::InvalidMagicLink(
            "decompressed collection payload exceeds size limit",
        ));
    }

    let wire: WireSharedCollection = postcard::from_bytes(&decompressed)
        .map_err(|_| CoreError::InvalidMagicLink("corrupt collection payload"))?;
    if wire.v != WIRE_VERSION {
        return Err(CoreError::InvalidMagicLink("unsupported link version"));
    }
    if wire.items.is_empty() || wire.items.len() > MAX_SHARED_COLLECTION_ITEMS {
        return Err(CoreError::InvalidMagicLink(
            "collection item count out of range",
        ));
    }

    let mut seen = HashSet::with_capacity(wire.items.len());
    let mut entries = Vec::with_capacity(wire.items.len());
    for item in wire.items {
        let media_id = MediaId::try_from(item.id)
            .map_err(|_| CoreError::InvalidMagicLink("invalid media_id in collection"))?;
        if !seen.insert(media_id) {
            continue;
        }
        let mal_id = item
            .mal
            .map(MalId::try_from)
            .transpose()
            .map_err(|_| CoreError::InvalidMagicLink("invalid mal_id in collection"))?;
        let status = watch_status_from_u8(item.st)
            .ok_or(CoreError::InvalidMagicLink("invalid watch status in collection"))?;
        let score = item
            .sc
            .map(Score100::try_from)
            .transpose()
            .map_err(|_| CoreError::InvalidMagicLink("invalid score in collection"))?;
        entries.push(SharedCollectionEntry {
            media_id,
            mal_id,
            status,
            progress: item.p,
            score,
        });
    }

    Ok(SharedCollectionPayload {
        title: sanitize_collection_title(wire.name.as_str()),
        entries: entries.into_boxed_slice(),
    })
}

fn validate_party_relay_url(relay: &str) -> Result<(), CoreError> {
    if relay.is_empty() || relay.len() > MAX_PARTY_RELAY_URL_BYTES {
        return Err(CoreError::InvalidMagicLink(
            "watch party relay URL length out of range",
        ));
    }
    if !(relay.starts_with("https://") || relay.starts_with("http://")) {
        return Err(CoreError::InvalidMagicLink(
            "watch party relay URL must use http or https",
        ));
    }
    Ok(())
}

fn decode_watch_party_param(encoded: &str) -> Result<WatchPartyInvite, CoreError> {
    if encoded.is_empty() || encoded.len() > MAX_LINK_PAYLOAD_CHARS {
        return Err(CoreError::InvalidMagicLink(
            "watch party payload length out of range",
        ));
    }
    let compressed = base64url_decode_no_pad(encoded)?;
    let decoder = DeflateDecoder::new(compressed.as_slice());
    let mut decompressed = Vec::with_capacity(
        compressed
            .len()
            .saturating_mul(3)
            .min(MAX_PARTY_LINK_DECOMPRESSED_BYTES),
    );
    let mut limited = decoder.take(MAX_PARTY_LINK_DECOMPRESSED_BYTES as u64 + 1);
    limited
        .read_to_end(&mut decompressed)
        .map_err(|_| CoreError::InvalidMagicLink("corrupt compressed watch party payload"))?;
    if decompressed.len() > MAX_PARTY_LINK_DECOMPRESSED_BYTES {
        return Err(CoreError::InvalidMagicLink(
            "decompressed watch party payload exceeds size limit",
        ));
    }

    let wire: WireWatchPartyInvite = postcard::from_bytes(&decompressed)
        .map_err(|_| CoreError::InvalidMagicLink("corrupt watch party payload"))?;
    if wire.v != WIRE_VERSION {
        return Err(CoreError::InvalidMagicLink("unsupported link version"));
    }
    if wire.ip.len() > MAX_PARTY_DIRECT_ADDRS {
        return Err(CoreError::InvalidMagicLink(
            "too many direct addresses in watch party payload",
        ));
    }
    if let Some(ref relay) = wire.r {
        validate_party_relay_url(relay.as_str())?;
    }
    let media_id = wire
        .a
        .map(MediaId::try_from)
        .transpose()
        .map_err(|_| CoreError::InvalidMagicLink("invalid media_id in watch party invite"))?;
    let mal_id = wire
        .m
        .map(MalId::try_from)
        .transpose()
        .map_err(|_| CoreError::InvalidMagicLink("invalid mal_id in watch party invite"))?;
    if wire.ep == Some(0) {
        return Err(CoreError::InvalidMagicLink(
            "watch party episode must be > 0",
        ));
    }

    Ok(WatchPartyInvite {
        host_id: wire.id,
        room_secret: wire.sec,
        relay_url: wire.r,
        direct_addrs: wire.ip.into_boxed_slice(),
        media_id,
        mal_id,
        episode: wire.ep,
    })
}

const B64URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64url_encode_no_pad(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut chunks = input.chunks_exact(3);
    for chunk in &mut chunks {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(B64URL_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        out.push(B64URL_ALPHABET[(n & 0x3f) as usize] as char);
    }
    let rem = chunks.remainder();
    match rem.len() {
        1 => {
            let n = u32::from(rem[0]) << 16;
            out.push(B64URL_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
            out.push(B64URL_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        }
        2 => {
            let n = (u32::from(rem[0]) << 16) | (u32::from(rem[1]) << 8);
            out.push(B64URL_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
            out.push(B64URL_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
            out.push(B64URL_ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        }
        _ => {}
    }
    out
}

const fn b64url_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

fn base64url_decode_no_pad(input: &str) -> Result<Vec<u8>, CoreError> {
    let bytes = input.as_bytes();
    if bytes.len() % 4 == 1 {
        return Err(CoreError::InvalidMagicLink("invalid base64url length"));
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let mut chunks = bytes.chunks_exact(4);
    for chunk in &mut chunks {
        let a = b64url_val(chunk[0]).ok_or(CoreError::InvalidMagicLink("invalid base64url char"))?;
        let b = b64url_val(chunk[1]).ok_or(CoreError::InvalidMagicLink("invalid base64url char"))?;
        let c = b64url_val(chunk[2]).ok_or(CoreError::InvalidMagicLink("invalid base64url char"))?;
        let d = b64url_val(chunk[3]).ok_or(CoreError::InvalidMagicLink("invalid base64url char"))?;
        let n = (u32::from(a) << 18) | (u32::from(b) << 12) | (u32::from(c) << 6) | u32::from(d);
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
    }
    let rem = chunks.remainder();
    match rem.len() {
        2 => {
            let a = b64url_val(rem[0]).ok_or(CoreError::InvalidMagicLink("invalid base64url char"))?;
            let b = b64url_val(rem[1]).ok_or(CoreError::InvalidMagicLink("invalid base64url char"))?;
            let n = (u32::from(a) << 18) | (u32::from(b) << 12);
            out.push(((n >> 16) & 0xff) as u8);
        }
        3 => {
            let a = b64url_val(rem[0]).ok_or(CoreError::InvalidMagicLink("invalid base64url char"))?;
            let b = b64url_val(rem[1]).ok_or(CoreError::InvalidMagicLink("invalid base64url char"))?;
            let c = b64url_val(rem[2]).ok_or(CoreError::InvalidMagicLink("invalid base64url char"))?;
            let n = (u32::from(a) << 18) | (u32::from(b) << 12) | (u32::from(c) << 6);
            out.push(((n >> 16) & 0xff) as u8);
            out.push(((n >> 8) & 0xff) as u8);
        }
        _ => {}
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anime_link_roundtrip_all_variants() {
        let id = MediaId::try_from(154587u32).unwrap();
        let mal = MalId::try_from(52991u32).unwrap();

        let web = encode_anime_magic_link(id, Some(mal));
        assert_eq!(
            web,
            "https://myasorybov.github.io/Aniwatch-rs/open/?a=154587&m=52991"
        );
        assert_eq!(
            parse_magic_link(&web).unwrap(),
            MagicLink::Anime {
                media_id: id,
                mal_id: Some(mal),
            }
        );

        let web_no_mal = encode_anime_magic_link(id, None);
        assert_eq!(
            parse_magic_link(&web_no_mal).unwrap(),
            MagicLink::Anime {
                media_id: id,
                mal_id: None,
            }
        );

        assert_eq!(
            parse_magic_link("aniwatch://anime/154587?m=52991").unwrap(),
            MagicLink::Anime {
                media_id: id,
                mal_id: Some(mal),
            }
        );
        assert_eq!(
            parse_magic_link("aniwatch://open?a=154587#frag").unwrap(),
            MagicLink::Anime {
                media_id: id,
                mal_id: None,
            }
        );
    }

    #[test]
    fn collection_link_roundtrip_utf8_and_100_items() {
        let entries: Vec<SharedCollectionEntry> = (1..=100u32)
            .map(|i| SharedCollectionEntry {
                media_id: MediaId::try_from(1000 + i).unwrap(),
                mal_id: Some(MalId::try_from(2000 + i).unwrap()),
                status: if i % 2 == 0 {
                    WatchStatus::Watching
                } else {
                    WatchStatus::Completed
                },
                progress: (i % 24) as u16,
                score: Score100::try_from((50 + (i % 50)) as u8).ok(),
            })
            .collect();
        let payload = SharedCollectionPayload {
            title: SmolStr::new("Любимое аниме 2026"),
            entries: entries.clone().into_boxed_slice(),
        };

        let link = encode_collection_magic_link(&payload).unwrap();
        assert!(link.starts_with(MAGIC_LINK_WEB_BASE));
        let c_param = link.split_once("?c=").unwrap().1;
        assert!(!c_param.contains('='));
        assert!(!c_param.contains('+'));
        assert!(!c_param.contains('/'));

        let parsed = parse_magic_link(&link).unwrap();
        let MagicLink::Collection(decoded) = parsed else {
            panic!("expected collection link");
        };
        assert_eq!(decoded.title.as_str(), "Любимое аниме 2026");
        assert_eq!(decoded.entries.len(), 100);
        assert_eq!(decoded.entries[0], entries[0]);
        assert_eq!(decoded.entries[99], entries[99]);

        let native = format!("aniwatch://collection?c={c_param}");
        assert_eq!(parse_magic_link(&native).unwrap(), MagicLink::Collection(decoded));
    }

    #[test]
    fn rejects_invalid_and_oversized_payloads() {
        assert!(parse_magic_link("").is_err());
        assert!(parse_magic_link("https://evil.example/Aniwatch-rs/open/?a=1").is_err());
        assert!(parse_magic_link("aniwatch://anime/0").is_err());
        assert!(parse_magic_link("aniwatch://collection?c=!!!").is_err());

        // Oversized base64url param
        let huge = format!("aniwatch://collection?c={}", "A".repeat(MAX_LINK_PAYLOAD_CHARS + 1));
        assert!(parse_magic_link(&huge).is_err());

        // Invalid watch status inside valid deflate payload
        let bad_wire = WireSharedCollection {
            v: WIRE_VERSION,
            name: SmolStr::new_static("bad"),
            items: vec![WireSharedItem {
                id: 1,
                mal: None,
                st: 99,
                p: 0,
                sc: None,
            }],
        };
        let bytes = postcard::to_allocvec(&bad_wire).unwrap();
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&bytes).unwrap();
        let b64 = base64url_encode_no_pad(&enc.finish().unwrap());
        assert!(parse_magic_link(&format!("aniwatch://collection?c={b64}")).is_err());

        // Zip bomb (>32 KiB decompressed)
        let bomb = vec![0u8; MAX_LINK_DECOMPRESSED_BYTES + 1024];
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&bomb).unwrap();
        let b64_bomb = base64url_encode_no_pad(&enc.finish().unwrap());
        assert!(parse_magic_link(&format!("aniwatch://collection?c={b64_bomb}")).is_err());
    }

    #[test]
    fn watch_party_link_roundtrip_and_validation() {
        let invite = WatchPartyInvite {
            host_id: [0x11; 32],
            room_secret: [0x22; 16],
            relay_url: Some(SmolStr::new_static("https://euc1-1.relay.n0.iroh-canary.iroh.link/")),
            direct_addrs: Box::new([SmolStr::new_static("127.0.0.1:4433")]),
            media_id: Some(MediaId::try_from(154587u32).unwrap()),
            mal_id: Some(MalId::try_from(52991u32).unwrap()),
            episode: Some(3),
        };
        let web = encode_watch_party_magic_link(&invite).unwrap();
        assert!(web.starts_with(MAGIC_LINK_WEB_BASE));
        let p_param = web.split_once("?p=").unwrap().1;
        assert_eq!(parse_magic_link(&web).unwrap(), MagicLink::WatchParty(invite.clone()));
        assert_eq!(
            parse_magic_link(&format!("aniwatch://party?p={p_param}")).unwrap(),
            MagicLink::WatchParty(invite.clone())
        );
        assert_eq!(
            parse_magic_link(&format!("aniwatch://party/{p_param}")).unwrap(),
            MagicLink::WatchParty(invite)
        );

        let bad_relay = WatchPartyInvite {
            host_id: [0x11; 32],
            room_secret: [0x22; 16],
            relay_url: Some(SmolStr::new_static("javascript:alert(1)")),
            direct_addrs: Box::new([]),
            media_id: None,
            mal_id: None,
            episode: None,
        };
        assert!(encode_watch_party_magic_link(&bad_relay).is_err());
        assert!(parse_magic_link("aniwatch://party?p=!!!").is_err());
    }
}
