use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::num::NonZeroU16;
use std::sync::atomic::{compiler_fence, Ordering};
use std::time::Duration;

use aniwatch_types::{
    CatalogSource, CollectionEntry, EpisodeNumber, MediaCard, MediaId, PortablePlayerPrefs,
    ThemeSkin, VideoQuality, VideoSourceKind, WatchPosition, WifiDevicePlatform,
};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use smol_str::SmolStr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::error::NetError;

pub const WIFI_SYNC_DEFAULT_TCP_PORT: u16 = 47832;
pub const WIFI_SYNC_DISCOVERY_UDP_PORT: u16 = 47833;
pub const WIFI_SYNC_PROTOCOL_VERSION: u8 = 1;
pub const MAX_SYNC_FRAME_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_HANDSHAKE_FRAME_BYTES: usize = 8 * 1024;
pub const EPISODE_CHUNK_BYTES: usize = 256 * 1024;
pub const PAIR_KDF_ROUNDS: u32 = 20_000;

pub const CHUNK_TAG_DATA: u8 = 1;
pub const CHUNK_TAG_END: u8 = 2;
pub const CHUNK_TAG_ERROR: u8 = 3;

const BEACON_MAGIC: &[u8; 5] = b"AWFD\x01";
const IO_TIMEOUT: Duration = Duration::from_secs(15);
const STREAM_IO_TIMEOUT: Duration = Duration::from_secs(30);
const AEAD_HEADER_LEN: usize = 16;
const MAC_LEN: usize = 32;
const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

/// UDP LAN discovery beacon payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryBeacon {
    pub device_id: [u8; 16],
    pub device_name: SmolStr,
    pub tcp_port: u16,
    pub platform: WifiDevicePlatform,
    pub pairing_open: bool,
    pub downloads_count: u32,
}

pub fn encode_beacon(beacon: &DiscoveryBeacon) -> Result<Vec<u8>, NetError> {
    let mut out = Vec::with_capacity(BEACON_MAGIC.len() + 64);
    out.extend_from_slice(BEACON_MAGIC);
    let out = postcard::to_extend(beacon, out)
        .map_err(|e| NetError::Decode(SmolStr::from(format!("beacon encode: {e}"))))?;
    if out.len() > 512 {
        return Err(NetError::Decode(SmolStr::new_static("beacon too large")));
    }
    Ok(out)
}

#[must_use]
pub fn decode_beacon(raw: &[u8]) -> Option<DiscoveryBeacon> {
    let payload = raw.strip_prefix(BEACON_MAGIC)?;
    postcard::from_bytes(payload).ok()
}

/// First unencrypted message sent on a newly opened TCP connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireHello {
    PairInit {
        version: u8,
        client_device_id: [u8; 16],
        client_name: SmolStr,
        client_nonce: [u8; 16],
    },
    AuthHello {
        version: u8,
        client_device_id: [u8; 16],
        client_nonce: [u8; 16],
        mode: SyncSessionMode,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncSessionMode {
    StateExchange,
    FetchEpisodes,
}

/// Request sent inside an authenticated [`SyncSessionMode::FetchEpisodes`] session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EpisodeFetchRequest {
    Episode { media_id: u32, episode: u16 },
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairChallengeMsg {
    pub server_device_id: [u8; 16],
    pub server_name: SmolStr,
    pub server_nonce: [u8; 16],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairProveMsg {
    pub client_proof: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairResultMsg {
    Complete {
        server_proof: [u8; 32],
        encrypted_secret: Vec<u8>,
    },
    Rejected(SmolStr),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthChallengeMsg {
    Challenge {
        server_device_id: [u8; 16],
        server_name: SmolStr,
        server_nonce: [u8; 16],
        server_proof: [u8; 32],
    },
    Rejected(SmolStr),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthConfirmMsg {
    pub client_proof: [u8; 32],
}

/// Portable subset of `AppSettings` that makes sense to sync across devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncPortableAppSettings {
    pub prefer_russian_titles: bool,
    pub auto_skip_opening: bool,
    pub auto_next_episode: bool,
    pub preferred_quality: u16,
    pub catalog_source: CatalogSource,
    pub theme_skin: ThemeSkin,
    pub censorship_enabled: bool,
}

impl SyncPortableAppSettings {
    #[must_use]
    pub fn from_app(s: &aniwatch_types::AppSettings) -> Self {
        Self {
            prefer_russian_titles: s.prefer_russian_titles,
            auto_skip_opening: s.auto_skip_opening,
            auto_next_episode: s.auto_next_episode,
            preferred_quality: s.preferred_quality,
            catalog_source: s.catalog_source,
            theme_skin: s.theme_skin,
            censorship_enabled: s.censorship_enabled,
        }
    }

    pub fn apply_into(&self, dst: &mut aniwatch_types::AppSettings) {
        dst.prefer_russian_titles = self.prefer_russian_titles;
        dst.auto_skip_opening = self.auto_skip_opening;
        dst.auto_next_episode = self.auto_next_episode;
        dst.preferred_quality = self.preferred_quality;
        dst.catalog_source = self.catalog_source;
        dst.theme_skin = self.theme_skin;
        dst.censorship_enabled = self.censorship_enabled;
    }
}

/// Synced per-media preferred translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncTranslationItem {
    pub media_id: MediaId,
    pub source: VideoSourceKind,
    pub translation_id: SmolStr,
    pub updated_at_ms: u64,
}

/// Metadata for a completed downloaded episode available for LAN transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncDownloadManifestItem {
    pub media_id: MediaId,
    pub episode: EpisodeNumber,
    pub source: VideoSourceKind,
    pub translation_id: SmolStr,
    pub translation_title: SmolStr,
    pub quality: VideoQuality,
    pub media_title: SmolStr,
    pub russian_title: Option<SmolStr>,
    pub episode_title: SmolStr,
    pub thumb_url: Option<SmolStr>,
    pub duration_sec: u32,
    pub opening_start_sec: Option<u32>,
    pub opening_end_sec: Option<u32>,
    pub file_size_bytes: u64,
    pub file_ext: SmolStr,
    pub updated_at_ms: u64,
}

/// Full bidirectional sync state bundle sent inside an encrypted frame (gzip-compressed).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStateBundle {
    pub sender_device_id: [u8; 16],
    pub sender_name: SmolStr,
    pub collection: Vec<CollectionEntry>,
    pub collection_tombstones: Vec<(MediaId, u64)>,
    pub watch_positions: Vec<WatchPosition>,
    pub watch_tombstones: Vec<(MediaId, EpisodeNumber, u64)>,
    pub tags: Vec<(u32, Vec<SmolStr>)>,
    pub tags_updated_at_ms: u64,
    pub translations: Vec<SyncTranslationItem>,
    pub app_settings: Option<(SyncPortableAppSettings, u64)>,
    pub player_prefs: Option<(PortablePlayerPrefs, u64)>,
    pub media_cards: Vec<MediaCard>,
    pub downloads_manifest: Vec<SyncDownloadManifestItem>,
}

pub fn encode_state_bundle(bundle: &SyncStateBundle) -> Result<Vec<u8>, NetError> {
    encode_state_bundle_with_port(bundle, None)
}

/// Append the listener port after the original v1 payload. Legacy readers use
/// postcard::from_bytes and ignore trailing data. A client may have no listener.
pub fn encode_state_bundle_with_port(
    bundle: &SyncStateBundle,
    port: Option<NonZeroU16>,
) -> Result<Vec<u8>, NetError> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    postcard::to_io(bundle, &mut enc)
        .map_err(|e| NetError::Decode(SmolStr::from(format!("bundle encode: {e}"))))?;
    if let Some(port) = port {
        postcard::to_io(&port, &mut enc)
            .map_err(|e| NetError::Decode(SmolStr::from(format!("port encode: {e}"))))?;
    }
    let compressed = enc
        .finish()
        .map_err(|e| NetError::Decode(SmolStr::from(format!("bundle gzip finish: {e}"))))?;
    if compressed.len() > MAX_SYNC_FRAME_BYTES {
        return Err(NetError::Decode(SmolStr::new_static(
            "sync state bundle exceeds frame limit",
        )));
    }
    Ok(compressed)
}

pub fn decode_state_bundle(compressed: &[u8]) -> Result<SyncStateBundle, NetError> {
    decode_state_bundle_with_port(compressed).map(|(bundle, _)| bundle)
}

pub fn decode_state_bundle_with_port(
    compressed: &[u8],
) -> Result<(SyncStateBundle, Option<NonZeroU16>), NetError> {
    let decoder = GzDecoder::new(compressed);
    let mut limited = decoder.take((MAX_SYNC_FRAME_BYTES as u64) + 1);
    let mut raw = Vec::new();
    limited
        .read_to_end(&mut raw)
        .map_err(|e| NetError::Decode(SmolStr::from(format!("bundle gunzip: {e}"))))?;
    if raw.len() > MAX_SYNC_FRAME_BYTES {
        return Err(NetError::Decode(SmolStr::new_static(
            "decompressed sync state bundle exceeds limit",
        )));
    }
    let (bundle, tail) = postcard::take_from_bytes(&raw)
        .map_err(|e| NetError::Decode(SmolStr::from(format!("bundle decode: {e}"))))?;
    let port = if tail.is_empty() {
        None
    } else {
        Some(postcard::from_bytes(tail)
            .map_err(|e| NetError::Decode(SmolStr::from(format!("port decode: {e}"))))?)
    };
    Ok((bundle, port))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EpisodeStreamHeader {
    Found {
        file_size_bytes: u64,
        file_ext: SmolStr,
    },
    NotFound,
}

// ---------------------------------------------------------------------------
// Crypto helpers (precomputed HMAC, in-place SHA-256-CTR, zeroization)
// ---------------------------------------------------------------------------

/// Zeroes sensitive key material in memory using volatile writes and a fence.
pub fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid, aligned, mutable reference to a `u8`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Precomputed HMAC-SHA256 key state avoiding `ipad`/`opad` recomputation per frame.
#[derive(Clone)]
struct HmacKey {
    inner: Sha256,
    outer: Sha256,
}

impl HmacKey {
    fn new(key: &[u8]) -> Self {
        let mut key_block = [0u8; 64];
        if key.len() > 64 {
            let hashed = Sha256::digest(key);
            key_block[..32].copy_from_slice(&hashed);
        } else {
            key_block[..key.len()].copy_from_slice(key);
        }

        let mut ipad = [0x36u8; 64];
        let mut opad = [0x5cu8; 64];
        for i in 0..64 {
            ipad[i] ^= key_block[i];
            opad[i] ^= key_block[i];
        }
        zeroize_bytes(&mut key_block);

        let mut inner = Sha256::new();
        inner.update(ipad);
        let mut outer = Sha256::new();
        outer.update(opad);
        zeroize_bytes(&mut ipad);
        zeroize_bytes(&mut opad);

        Self { inner, outer }
    }

    fn mac(&self, data: &[u8]) -> [u8; MAC_LEN] {
        let mut inner = self.inner.clone();
        inner.update(data);
        let inner_digest = inner.finalize();

        let mut outer = self.outer.clone();
        outer.update(inner_digest);
        let outer_digest = outer.finalize();
        let mut mac = [0u8; MAC_LEN];
        mac.copy_from_slice(&outer_digest);
        mac
    }
}

#[must_use]
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; MAC_LEN] {
    HmacKey::new(key).mac(data)
}

#[must_use]
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn random_bytes<const N: usize>() -> Result<[u8; N], NetError> {
    let mut buf = [0u8; N];
    getrandom::getrandom(&mut buf)
        .map_err(|_| NetError::Transport(SmolStr::new_static("OS CSPRNG unavailable")))?;
    Ok(buf)
}

pub fn generate_six_digit_pin() -> Result<SmolStr, NetError> {
    let raw = random_bytes::<4>()?;
    let val = u32::from_le_bytes(raw) % 1_000_000;
    let mut buf = [0u8; 6];
    let mut n = val;
    for slot in buf.iter_mut().rev() {
        *slot = b'0' + (n % 10) as u8;
        n /= 10;
    }
    // SAFETY: `buf` contains only ASCII digits.
    let s = unsafe { std::str::from_utf8_unchecked(&buf) };
    Ok(SmolStr::new(s))
}

/// Zero-allocation lowercase hex encoding into a stack `[u8; 32]` buffer.
#[must_use]
pub fn format_device_id(id: &[u8; 16]) -> SmolStr {
    let mut buf = [0u8; 32];
    for (i, &b) in id.iter().enumerate() {
        buf[i * 2] = HEX_LOWER[(b >> 4) as usize];
        buf[i * 2 + 1] = HEX_LOWER[(b & 0x0f) as usize];
    }
    // SAFETY: `HEX_LOWER` contains only ASCII hex bytes.
    let s = unsafe { std::str::from_utf8_unchecked(&buf) };
    SmolStr::new(s)
}

#[must_use]
pub fn parse_device_id(hex: &str) -> Option<[u8; 16]> {
    if hex.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Stretches a 6-digit PIN + nonces into a 32-byte pairing key.
#[must_use]
pub fn derive_pairing_key(
    pin: &str,
    client_nonce: &[u8; 16],
    server_nonce: &[u8; 16],
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"aniwatch-wifi-pair-v1");
    hasher.update(pin.as_bytes());
    hasher.update(client_nonce);
    hasher.update(server_nonce);
    let mut state = [0u8; 32];
    state.copy_from_slice(&hasher.finalize());

    for round in 0..PAIR_KDF_ROUNDS {
        let mut h = Sha256::new();
        h.update(state);
        h.update(round.to_le_bytes());
        h.update(pin.as_bytes());
        state.copy_from_slice(&h.finalize());
    }
    state
}

#[must_use]
pub fn derive_session_key(
    master: &[u8; 32],
    label: &[u8],
    client_nonce: &[u8; 16],
    server_nonce: &[u8; 16],
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(master);
    h.update(b"|");
    h.update(label);
    h.update(b"|");
    h.update(client_nonce);
    h.update(server_nonce);
    let mut out = [0u8; 32];
    out.copy_from_slice(&h.finalize());
    out
}

/// Precomputes `Sha256(enc_key || nonce)` once per frame and XORs `data` in place.
fn xor_keystream_in_place(enc_key: &[u8; 32], nonce: &[u8], data: &mut [u8]) {
    let mut base = Sha256::new();
    base.update(enc_key);
    base.update(nonce);

    let mut counter: u32 = 0;
    let mut chunks = data.chunks_exact_mut(32);
    for chunk in &mut chunks {
        let mut h = base.clone();
        h.update(counter.to_le_bytes());
        let block = h.finalize();
        for (dst, &k) in chunk.iter_mut().zip(block.iter()) {
            *dst ^= k;
        }
        counter = counter.wrapping_add(1);
    }
    let rem = chunks.into_remainder();
    if !rem.is_empty() {
        let mut h = base;
        h.update(counter.to_le_bytes());
        let block = h.finalize();
        for (dst, &k) in rem.iter_mut().zip(block.iter()) {
            *dst ^= k;
        }
    }
}

/// Encrypts `plaintext` as `nonce(16) || ciphertext || hmac_sha256(32)`.
pub fn aead_encrypt(key: &[u8; 32], plaintext: &[u8]) -> Result<Vec<u8>, NetError> {
    let nonce = random_bytes::<AEAD_HEADER_LEN>()?;
    let mut enc_key = derive_subkey(key, b"enc");
    let mut mac_key = derive_subkey(key, b"mac");

    let mut out = Vec::with_capacity(AEAD_HEADER_LEN + plaintext.len() + MAC_LEN);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(plaintext);
    xor_keystream_in_place(&enc_key, &nonce, &mut out[AEAD_HEADER_LEN..]);
    let tag = hmac_sha256(&mac_key, &out);
    out.extend_from_slice(&tag);

    zeroize_bytes(&mut enc_key);
    zeroize_bytes(&mut mac_key);
    Ok(out)
}

/// Verifies MAC in constant time and decrypts a blob produced by [`aead_encrypt`].
pub fn aead_decrypt(key: &[u8; 32], blob: &[u8]) -> Result<Vec<u8>, NetError> {
    if blob.len() < AEAD_HEADER_LEN + MAC_LEN {
        return Err(NetError::Decode(SmolStr::new_static(
            "encrypted blob too short",
        )));
    }
    let (body, tag) = blob.split_at(blob.len() - MAC_LEN);

    let mut mac_key = derive_subkey(key, b"mac");
    let expected = hmac_sha256(&mac_key, body);
    zeroize_bytes(&mut mac_key);
    if !ct_eq(&expected, tag) {
        return Err(NetError::Decode(SmolStr::new_static(
            "authentication failed",
        )));
    }

    let mut enc_key = derive_subkey(key, b"enc");
    let (nonce, ciphertext) = body.split_at(AEAD_HEADER_LEN);
    let mut plaintext = ciphertext.to_vec();
    xor_keystream_in_place(&enc_key, nonce, &mut plaintext);
    zeroize_bytes(&mut enc_key);
    Ok(plaintext)
}

fn derive_subkey(key: &[u8; 32], label: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(key);
    h.update(label);
    let mut out = [0u8; 32];
    out.copy_from_slice(&h.finalize());
    out
}

// ---------------------------------------------------------------------------
// Raw & encrypted length-prefixed framing over TCP
// ---------------------------------------------------------------------------

pub async fn send_raw_msg<T: Serialize>(
    stream: &mut TcpStream,
    msg: &T,
) -> Result<(), NetError> {
    let mut buf = Vec::with_capacity(128);
    buf.extend_from_slice(&[0u8; 4]);
    let mut buf = postcard::to_extend(msg, buf)
        .map_err(|e| NetError::Decode(SmolStr::from(format!("wire encode: {e}"))))?;
    let payload_len = buf.len() - 4;
    if payload_len > MAX_HANDSHAKE_FRAME_BYTES {
        return Err(NetError::Decode(SmolStr::new_static(
            "handshake frame too large",
        )));
    }
    let len_be = (payload_len as u32).to_be_bytes();
    buf[..4].copy_from_slice(&len_be);
    tokio::time::timeout(IO_TIMEOUT, async {
        stream.write_all(&buf).await?;
        stream.flush().await
    })
    .await
    .map_err(|_| NetError::Transport(SmolStr::new_static("wifi sync write timeout")))?
    .map_err(|e| NetError::Transport(SmolStr::from(format!("wifi sync write: {e}"))))
}

pub async fn recv_raw_msg<T: for<'de> Deserialize<'de>>(
    stream: &mut TcpStream,
) -> Result<T, NetError> {
    let mut len_buf = [0u8; 4];
    tokio::time::timeout(IO_TIMEOUT, stream.read_exact(&mut len_buf))
        .await
        .map_err(|_| NetError::Transport(SmolStr::new_static("wifi sync read timeout")))?
        .map_err(|e| NetError::Transport(SmolStr::from(format!("wifi sync read: {e}"))))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_HANDSHAKE_FRAME_BYTES {
        return Err(NetError::Decode(SmolStr::new_static(
            "invalid handshake frame length",
        )));
    }
    let mut buf = vec![0u8; len];
    tokio::time::timeout(IO_TIMEOUT, stream.read_exact(&mut buf))
        .await
        .map_err(|_| NetError::Transport(SmolStr::new_static("wifi sync read timeout")))?
        .map_err(|e| NetError::Transport(SmolStr::from(format!("wifi sync read: {e}"))))?;
    postcard::from_bytes(&buf)
        .map_err(|e| NetError::Decode(SmolStr::from(format!("wire decode: {e}"))))
}

/// Authenticated, replay-protected bidirectional encrypted TCP channel with reusable buffers
/// (zero per-frame heap allocations once warmed).
pub struct EncryptedChannel {
    stream: TcpStream,
    send_enc: [u8; 32],
    send_mac: HmacKey,
    recv_enc: [u8; 32],
    recv_mac: HmacKey,
    send_seq: u64,
    recv_seq: u64,
    send_buf: Vec<u8>,
    recv_buf: Vec<u8>,
    msg_buf: Vec<u8>,
}

impl Drop for EncryptedChannel {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.send_enc);
        zeroize_bytes(&mut self.recv_enc);
    }
}

impl EncryptedChannel {
    #[must_use]
    pub fn from_session(
        stream: TcpStream,
        shared_secret: &[u8; 32],
        client_nonce: &[u8; 16],
        server_nonce: &[u8; 16],
        is_server: bool,
    ) -> Self {
        let mut c2s_enc = derive_session_key(shared_secret, b"c2s-enc", client_nonce, server_nonce);
        let mut c2s_mac_raw =
            derive_session_key(shared_secret, b"c2s-mac", client_nonce, server_nonce);
        let mut s2c_enc = derive_session_key(shared_secret, b"s2c-enc", client_nonce, server_nonce);
        let mut s2c_mac_raw =
            derive_session_key(shared_secret, b"s2c-mac", client_nonce, server_nonce);

        let c2s_mac = HmacKey::new(&c2s_mac_raw);
        let s2c_mac = HmacKey::new(&s2c_mac_raw);
        zeroize_bytes(&mut c2s_mac_raw);
        zeroize_bytes(&mut s2c_mac_raw);

        let (send_enc, send_mac, recv_enc, recv_mac) = if is_server {
            let pair = (s2c_enc, s2c_mac, c2s_enc, c2s_mac);
            zeroize_bytes(&mut c2s_enc);
            zeroize_bytes(&mut s2c_enc);
            pair
        } else {
            let pair = (c2s_enc, c2s_mac, s2c_enc, s2c_mac);
            zeroize_bytes(&mut c2s_enc);
            zeroize_bytes(&mut s2c_enc);
            pair
        };

        Self {
            stream,
            send_enc,
            send_mac,
            recv_enc,
            recv_mac,
            send_seq: 0,
            recv_seq: 0,
            send_buf: Vec::new(),
            recv_buf: Vec::new(),
            msg_buf: Vec::new(),
        }
    }

    async fn flush_send_buf(&mut self, plaintext_len: usize) -> Result<(), NetError> {
        let wire_len = 8 + plaintext_len + MAC_LEN;
        let len_be = (wire_len as u32).to_be_bytes();
        self.send_buf[..4].copy_from_slice(&len_be);

        let seq = self.send_seq;
        self.send_seq = self.send_seq.wrapping_add(1);
        let seq_bytes = seq.to_be_bytes();
        self.send_buf[4..12].copy_from_slice(&seq_bytes);

        let ct_end = 12 + plaintext_len;
        xor_keystream_in_place(&self.send_enc, &seq_bytes, &mut self.send_buf[12..ct_end]);
        let tag = self.send_mac.mac(&self.send_buf[4..ct_end]);
        self.send_buf.extend_from_slice(&tag);

        tokio::time::timeout(STREAM_IO_TIMEOUT, self.stream.write_all(&self.send_buf))
            .await
            .map_err(|_| NetError::Transport(SmolStr::new_static("wifi sync frame write timeout")))?
            .map_err(|e| NetError::Transport(SmolStr::from(format!("wifi sync frame write: {e}"))))
    }

    /// Encrypts and writes `plaintext` as one TCP frame reusing `self.send_buf`.
    pub async fn send_frame(&mut self, plaintext: &[u8]) -> Result<(), NetError> {
        if plaintext.len() > MAX_SYNC_FRAME_BYTES {
            return Err(NetError::Decode(SmolStr::new_static(
                "outgoing sync frame too large",
            )));
        }
        self.send_buf.clear();
        self.send_buf.reserve(4 + 8 + plaintext.len() + MAC_LEN);
        self.send_buf.extend_from_slice(&[0u8; 12]);
        self.send_buf.extend_from_slice(plaintext);
        self.flush_send_buf(plaintext.len()).await
    }

    /// Encrypts and writes a binary tagged frame (`[tag][payload]`) with zero intermediate copies.
    pub async fn send_tagged_frame(&mut self, tag: u8, payload: &[u8]) -> Result<(), NetError> {
        let total = 1usize.saturating_add(payload.len());
        if total > MAX_SYNC_FRAME_BYTES {
            return Err(NetError::Decode(SmolStr::new_static(
                "outgoing tagged frame too large",
            )));
        }
        self.send_buf.clear();
        self.send_buf.reserve(4 + 8 + total + MAC_LEN);
        self.send_buf.extend_from_slice(&[0u8; 12]);
        self.send_buf.push(tag);
        self.send_buf.extend_from_slice(payload);
        self.flush_send_buf(total).await
    }

    /// Reads, authenticates, and decrypts the next frame in-place, returning a borrowed slice.
    pub async fn recv_frame_borrowed(&mut self) -> Result<&[u8], NetError> {
        let mut len_buf = [0u8; 4];
        tokio::time::timeout(STREAM_IO_TIMEOUT, self.stream.read_exact(&mut len_buf))
            .await
            .map_err(|_| {
                NetError::Transport(SmolStr::new_static("wifi sync frame read timeout"))
            })?
            .map_err(|e| {
                NetError::Transport(SmolStr::from(format!("wifi sync frame read: {e}")))
            })?;
        let len = u32::from_be_bytes(len_buf) as usize;
        let max_wire = MAX_SYNC_FRAME_BYTES + 8 + MAC_LEN;
        if len < 8 + MAC_LEN || len > max_wire {
            return Err(NetError::Decode(SmolStr::new_static(
                "invalid encrypted frame length",
            )));
        }

        self.recv_buf.resize(len, 0);
        tokio::time::timeout(STREAM_IO_TIMEOUT, self.stream.read_exact(&mut self.recv_buf))
            .await
            .map_err(|_| {
                NetError::Transport(SmolStr::new_static("wifi sync frame read timeout"))
            })?
            .map_err(|e| {
                NetError::Transport(SmolStr::from(format!("wifi sync frame read: {e}")))
            })?;

        let body_len = len - MAC_LEN;
        let expected_tag = self.recv_mac.mac(&self.recv_buf[..body_len]);
        if !ct_eq(&expected_tag, &self.recv_buf[body_len..]) {
            return Err(NetError::Decode(SmolStr::new_static(
                "wifi sync frame authentication failed",
            )));
        }

        let mut seq_arr = [0u8; 8];
        seq_arr.copy_from_slice(&self.recv_buf[..8]);
        let seq = u64::from_be_bytes(seq_arr);
        if seq != self.recv_seq {
            return Err(NetError::Decode(SmolStr::new_static(
                "wifi sync frame sequence mismatch",
            )));
        }
        self.recv_seq = self.recv_seq.wrapping_add(1);

        xor_keystream_in_place(&self.recv_enc, &seq_arr, &mut self.recv_buf[8..body_len]);
        Ok(&self.recv_buf[8..body_len])
    }

    /// Owned convenience wrapper around [`Self::recv_frame_borrowed`].
    pub async fn recv_frame(&mut self) -> Result<Vec<u8>, NetError> {
        Ok(self.recv_frame_borrowed().await?.to_vec())
    }

    pub async fn send_msg<T: Serialize>(&mut self, msg: &T) -> Result<(), NetError> {
        let mut msg_buf = std::mem::take(&mut self.msg_buf);
        msg_buf.clear();
        let res = postcard::to_extend(msg, msg_buf);
        let msg_buf = match res {
            Ok(b) => b,
            Err(e) => {
                return Err(NetError::Decode(SmolStr::from(format!("msg encode: {e}"))));
            }
        };
        let send_res = self.send_frame(&msg_buf).await;
        self.msg_buf = msg_buf;
        send_res
    }

    pub async fn recv_msg<T: for<'de> Deserialize<'de>>(&mut self) -> Result<T, NetError> {
        let frame = self.recv_frame_borrowed().await?;
        postcard::from_bytes(frame)
            .map_err(|e| NetError::Decode(SmolStr::from(format!("msg decode: {e}"))))
    }

    pub async fn flush(&mut self) -> Result<(), NetError> {
        tokio::time::timeout(STREAM_IO_TIMEOUT, self.stream.flush())
            .await
            .map_err(|_| NetError::Transport(SmolStr::new_static("wifi sync flush timeout")))?
            .map_err(|e| NetError::Transport(SmolStr::from(format!("wifi sync flush: {e}"))))
    }
}

// ---------------------------------------------------------------------------
// LAN address utilities
// ---------------------------------------------------------------------------

/// Best-effort local IPv4 address used for LAN pairing display (sends no packets).
#[must_use]
pub fn detect_local_lan_ipv4() -> Option<Ipv4Addr> {
    let targets = ["10.255.255.255:1", "192.168.1.1:80", "1.1.1.1:80"];
    for target in targets {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(target).is_ok() {
                if let Ok(SocketAddr::V4(addr)) = sock.local_addr() {
                    let ip = *addr.ip();
                    if !ip.is_unspecified() && !ip.is_loopback() {
                        return Some(ip);
                    }
                }
            }
        }
    }
    None
}

/// Parses `IP:port` or bare `IP` (defaulting to [`WIFI_SYNC_DEFAULT_TCP_PORT`]).
pub fn parse_peer_addr(input: &str) -> Result<SocketAddr, NetError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(NetError::Decode(SmolStr::new_static(
            "peer address is empty",
        )));
    }
    if let Ok(addr) = trimmed.parse::<SocketAddr>() {
        return Ok(addr);
    }
    if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
        return Ok(SocketAddr::new(ip, WIFI_SYNC_DEFAULT_TCP_PORT));
    }
    Err(NetError::Decode(SmolStr::new_static(
        "invalid peer address (expected IP or IP:port)",
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aniwatch_types::{CollectionEntry, WatchStatus};
    use tokio::net::TcpListener;

    #[test]
    fn beacon_codec_roundtrip() {
        let b = DiscoveryBeacon {
            device_id: [7u8; 16],
            device_name: SmolStr::new_static("Desktop"),
            tcp_port: WIFI_SYNC_DEFAULT_TCP_PORT,
            platform: WifiDevicePlatform::Desktop,
            pairing_open: true,
            downloads_count: 3,
        };
        let encoded = encode_beacon(&b).expect("encode");
        assert_eq!(decode_beacon(&encoded), Some(b));
        assert!(decode_beacon(b"NOPE").is_none());
    }

    #[test]
    fn format_and_parse_device_id_roundtrip() {
        let id = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80];
        let hex = format_device_id(&id);
        assert_eq!(hex.as_str(), "0123456789abcdef1020304050607080");
        assert_eq!(parse_device_id(hex.as_str()), Some(id));
    }

    #[test]
    fn kdf_and_aead_roundtrip_and_tamper_detection() {
        let cn = [1u8; 16];
        let sn = [2u8; 16];
        let key = derive_pairing_key("123456", &cn, &sn);
        let wrong_key = derive_pairing_key("654321", &cn, &sn);
        assert_ne!(key, wrong_key);

        let secret = [0xABu8; 32];
        let mut ct = aead_encrypt(&key, &secret).expect("encrypt");
        assert_eq!(aead_decrypt(&key, &ct).expect("decrypt"), secret);
        assert!(aead_decrypt(&wrong_key, &ct).is_err());

        ct[AEAD_HEADER_LEN] ^= 0x01;
        assert!(aead_decrypt(&key, &ct).is_err());
    }

    #[test]
    fn state_bundle_gzip_roundtrip() {
        let bundle = SyncStateBundle {
            sender_device_id: [9u8; 16],
            sender_name: SmolStr::new_static("Test"),
            collection: vec![CollectionEntry {
                media_id: MediaId::try_from(42u32).unwrap(),
                mal_id: None,
                status: WatchStatus::Watching,
                progress: 3,
                score: None,
                updated_at_ms: 12345,
            }],
            ..Default::default()
        };
        let enc = encode_state_bundle(&bundle).expect("encode");
        let dec = decode_state_bundle(&enc).expect("decode");
        assert_eq!(dec, bundle);
        assert_eq!(decode_state_bundle_with_port(&enc).unwrap().1, None);
        let port = NonZeroU16::new(47832);
        let extended = encode_state_bundle_with_port(&bundle, port).unwrap();
        assert_eq!(decode_state_bundle_with_port(&extended).unwrap().1, port);

        // A v1 reader decodes the original struct without consuming the extension.
        let mut raw = Vec::new();
        GzDecoder::new(&extended[..]).read_to_end(&mut raw).unwrap();
        assert_eq!(postcard::from_bytes::<SyncStateBundle>(&raw).unwrap(), bundle);
    }

    #[tokio::test]
    async fn encrypted_channel_reuses_buffers_and_tagged_frames() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let secret = [0x55u8; 32];
        let cn = [0x11u8; 16];
        let sn = [0x22u8; 16];

        let server = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.expect("accept");
            let mut ch = EncryptedChannel::from_session(sock, &secret, &cn, &sn, true);
            let f1 = ch.recv_frame_borrowed().await.expect("recv1");
            assert_eq!(f1, b"hello wifi sync");
            let f2 = ch.recv_frame_borrowed().await.expect("recv2");
            assert_eq!(f2[0], CHUNK_TAG_DATA);
            assert_eq!(f2[1..], [0xA5; 100]);
            ch.send_tagged_frame(CHUNK_TAG_END, &[0x77; 32])
                .await
                .expect("send end");
            ch.flush().await.expect("flush");
        });

        let sock = TcpStream::connect(addr).await.expect("connect");
        let mut ch = EncryptedChannel::from_session(sock, &secret, &cn, &sn, false);
        ch.send_frame(b"hello wifi sync").await.expect("send1");
        ch.send_tagged_frame(CHUNK_TAG_DATA, &[0xA5; 100])
            .await
            .expect("send2");
        ch.flush().await.expect("flush");
        let reply = ch.recv_frame_borrowed().await.expect("reply");
        assert_eq!(reply[0], CHUNK_TAG_END);
        assert_eq!(&reply[1..], &[0x77; 32]);
        server.await.expect("server");
    }

    #[tokio::test]
    async fn encrypted_channel_detects_tampered_mac() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let secret = [0x55u8; 32];
        let cn = [0x11u8; 16];
        let sn = [0x22u8; 16];

        let server = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.expect("accept");
            let mut ch = EncryptedChannel::from_session(sock, &secret, &cn, &sn, true);
            assert!(ch.recv_frame_borrowed().await.is_err());
        });

        let mut raw_sock = TcpStream::connect(addr).await.expect("connect");
        // Send a fake wire frame of length 8 + 4 + 32 = 44 with garbage MAC.
        let mut wire = [0u8; 4 + 44];
        wire[..4].copy_from_slice(&(44u32).to_be_bytes());
        raw_sock.write_all(&wire).await.expect("write");
        server.await.expect("server");
    }

    #[test]
    fn parse_peer_addr_supports_ip_and_ip_port() {
        assert_eq!(
            parse_peer_addr("192.168.1.10").unwrap(),
            "192.168.1.10:47832".parse().unwrap()
        );
        assert_eq!(
            parse_peer_addr("192.168.1.10:50000").unwrap(),
            "192.168.1.10:50000".parse().unwrap()
        );
        assert!(parse_peer_addr("not-an-ip").is_err());
    }
}
