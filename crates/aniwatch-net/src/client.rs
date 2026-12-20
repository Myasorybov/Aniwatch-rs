use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

use aniwatch_types::{AppSettings, ImageVariant, LoadPriority, MediaCard, SafeImageUrl, ServiceProbe};
use bytes::{Bytes, BytesMut};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;
use tokio_util::sync::CancellationToken;

use crate::error::NetError;
use crate::scheduler::{PriorityScheduler, RequestLane};
use crate::singleflight::Singleflight;

const IMAGE_REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const IMAGE_RETRY_FALLBACK_MS: u64 = 350;
const IMAGE_MAX_RETRY_DELAY_MS: u64 = 2_000;

/// Proxy configuration for outbound HTTP/SOCKS5 traffic.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ProxyMode {
    #[default]
    None,
    System,
    Http(Box<str>),
    Socks5(Box<str>),
}

/// Proxy settings with optional authentication. Redacts `password` in `Debug`.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProxySettings {
    pub mode: ProxyMode,
    pub username: Option<Box<str>>,
    pub password: Option<Box<str>>,
}

impl fmt::Debug for ProxySettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxySettings")
            .field("mode", &self.mode)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

impl ProxySettings {
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn http(url: impl Into<Box<str>>) -> Self {
        Self {
            mode: ProxyMode::Http(url.into()),
            username: None,
            password: None,
        }
    }

    #[must_use]
    pub fn socks5(url: impl Into<Box<str>>) -> Self {
        Self {
            mode: ProxyMode::Socks5(url.into()),
            username: None,
            password: None,
        }
    }

    fn apply(&self, mut builder: reqwest::ClientBuilder) -> Result<reqwest::ClientBuilder, NetError> {
        let mut proxy = match &self.mode {
            ProxyMode::None => return Ok(builder.no_proxy()),
            ProxyMode::System => return Ok(builder),
            ProxyMode::Http(url) => {
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    return Err(NetError::InvalidProxy("HTTP proxy must start with http:// or https://"));
                }
                reqwest::Proxy::all(url.as_ref())
                    .map_err(|_| NetError::InvalidProxy("invalid HTTP proxy URL"))?
            }
            ProxyMode::Socks5(url) => {
                if !(url.starts_with("socks5://") || url.starts_with("socks5h://")) {
                    return Err(NetError::InvalidProxy("SOCKS5 proxy must start with socks5:// or socks5h://"));
                }
                reqwest::Proxy::all(url.as_ref())
                    .map_err(|_| NetError::InvalidProxy("invalid SOCKS5 proxy URL"))?
            }
        };

        if let Some(user) = &self.username {
            let pass = self.password.as_deref().unwrap_or("");
            proxy = proxy.basic_auth(user.as_ref(), pass);
        }
        builder = builder.proxy(proxy);
        Ok(builder)
    }
}

/// Configuration for [`NetClient`].
#[derive(Debug, Clone)]
pub struct NetConfig {
    pub proxy: ProxySettings,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    pub pool_max_idle_per_host: usize,
    pub pool_idle_timeout: Duration,
    pub max_image_bytes: usize,
    pub max_json_bytes: usize,
    pub max_concurrent_images: usize,
    pub https_only: bool,
}

impl Default for NetConfig {
    fn default() -> Self {
        Self {
            proxy: ProxySettings::default(),
            connect_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(30),
            pool_max_idle_per_host: 12,
            pool_idle_timeout: Duration::from_secs(90),
            max_image_bytes: 16 * 1024 * 1024,
            max_json_bytes: 8 * 1024 * 1024,
            max_concurrent_images: PriorityScheduler::IMAGE_VISIBLE_LIMIT,
            https_only: true,
        }
    }
}

impl NetConfig {
    #[must_use]
    pub fn from_settings(settings: &AppSettings, proxy: ProxySettings) -> Self {
        Self {
            proxy,
            max_concurrent_images: usize::from(settings.max_concurrent_images.clamp(1, 16)),
            ..Self::default()
        }
    }
}

/// Shared HTTP/2 + rustls client with bounded pooling, priority scheduling, and image coalescing.
pub struct NetClient {
    http: Client,
    stream_http: Client,
    scheduler: PriorityScheduler,
    image_flight: Singleflight<Box<str>, Bytes>,
    max_image_bytes: usize,
    max_json_bytes: usize,
    https_only: bool,
}

impl NetClient {
    pub const USER_AGENT: &'static str = "Aniwatch-rs/0.1";
    pub const STREAM_USER_AGENT: &'static str =
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36";

    pub fn new(config: &NetConfig) -> Result<Self, NetError> {
        let builder = Client::builder()
            .use_rustls_tls()
            .user_agent(Self::USER_AGENT)
            .http2_adaptive_window(true)
            .gzip(true)
            .brotli(true)
            .zstd(true)
            .pool_max_idle_per_host(config.pool_max_idle_per_host.max(1))
            .pool_idle_timeout(config.pool_idle_timeout)
            .tcp_nodelay(true)
            .tcp_keepalive(Some(Duration::from_secs(15)))
            .http2_keep_alive_interval(Some(Duration::from_secs(20)))
            .http2_keep_alive_timeout(Duration::from_secs(10))
            .http2_keep_alive_while_idle(true)
            .connect_timeout(config.connect_timeout)
            .timeout(config.request_timeout)
            .https_only(config.https_only);

        let builder = config.proxy.apply(builder)?;
        let http = builder.build()?;

        let https_only = config.https_only;
        let redirect_policy = reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 8 {
                return attempt.error("too many redirects");
            }
            if https_only && validate_stream_url(attempt.url().as_str()).is_err() {
                return attempt.error("blocked unsafe stream redirect");
            }
            attempt.follow()
        });

        // Dedicated HTTP/2 streaming client for HLS playlists & media segments:
        // uses per-read timeout instead of total-request timeout, keeps CDN sockets
        // warm across segments, and disables auto-decompression so wire Content-Length matches.
        let stream_builder = Client::builder()
            .use_rustls_tls()
            .user_agent(Self::STREAM_USER_AGENT)
            .http2_adaptive_window(true)
            .http2_initial_stream_window_size(4 * 1024 * 1024)
            .http2_initial_connection_window_size(8 * 1024 * 1024)
            .gzip(false)
            .brotli(false)
            .zstd(false)
            .pool_max_idle_per_host(config.pool_max_idle_per_host.max(8))
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .tcp_keepalive(Some(Duration::from_secs(15)))
            .http2_keep_alive_interval(Some(Duration::from_secs(20)))
            .http2_keep_alive_timeout(Duration::from_secs(10))
            .http2_keep_alive_while_idle(true)
            .connect_timeout(config.connect_timeout.max(Duration::from_secs(8)))
            .read_timeout(Duration::from_secs(15))
            .redirect(redirect_policy)
            .https_only(config.https_only);

        let stream_builder = config.proxy.apply(stream_builder)?;
        let stream_http = stream_builder.build()?;

        let visible_limit = config.max_concurrent_images.max(1);
        let prefetch_limit = (visible_limit / 2).max(1);

        Ok(Self {
            http,
            stream_http,
            scheduler: PriorityScheduler::with_limits(
                PriorityScheduler::API_CRITICAL_LIMIT,
                visible_limit,
                prefetch_limit,
            ),
            image_flight: Singleflight::new(),
            max_image_bytes: config.max_image_bytes,
            max_json_bytes: config.max_json_bytes,
            https_only: config.https_only,
        })
    }

    pub fn with_settings(settings: &AppSettings, proxy: ProxySettings) -> Result<Self, NetError> {
        let config = NetConfig::from_settings(settings, proxy);
        Self::new(&config)
    }

    #[must_use]
    pub fn https_only(&self) -> bool {
        self.https_only
    }

    #[must_use]
    pub fn http(&self) -> &Client {
        &self.http
    }

    /// Dedicated HTTP/2 streaming client with warm connection pooling, SSRF redirect guard,
    /// and per-read timeout suitable for long-running HLS segment fetches.
    #[must_use]
    pub fn stream_http(&self) -> &Client {
        &self.stream_http
    }

    #[must_use]
    pub fn scheduler(&self) -> &PriorityScheduler {
        &self.scheduler
    }

    #[must_use]
    pub fn max_json_bytes(&self) -> usize {
        self.max_json_bytes
    }

    #[must_use]
    pub fn in_flight(&self) -> u16 {
        self.scheduler.in_flight()
    }

    /// Fetches raw image bytes with priority lane scheduling, singleflight coalescing,
    /// OOM size guard, and immediate cancellation support.
    pub async fn fetch_image_bytes(
        &self,
        url: &SafeImageUrl,
        priority: LoadPriority,
        cancel: &CancellationToken,
    ) -> Result<Bytes, NetError> {
        if cancel.is_cancelled() {
            return Err(NetError::Cancelled);
        }

        let lane = RequestLane::from(priority);
        let key: Box<str> = url.as_str().into();

        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(NetError::Cancelled),
            res = self.image_flight.execute(key, async {
                self.scheduler
                    .run(lane, cancel, || {
                        self.download_image_limited(url.as_str(), self.max_image_bytes, cancel)
                    })
                    .await
            }) => res,
        }
    }

    /// Picks the smallest available image variant (`Thumb` -> `Cover` -> `Banner`) and fetches it.
    pub async fn fetch_smallest_image_bytes(
        &self,
        thumb: Option<&SafeImageUrl>,
        cover: Option<&SafeImageUrl>,
        banner: Option<&SafeImageUrl>,
        priority: LoadPriority,
        cancel: &CancellationToken,
    ) -> Result<(ImageVariant, Bytes), NetError> {
        let (variant, url) =
            select_smallest_variant(thumb, cover, banner).ok_or(NetError::MissingImageUrl)?;
        let bytes = self.fetch_image_bytes(url, priority, cancel).await?;
        Ok((variant, bytes))
    }

    async fn download_image_limited(
        &self,
        url: &str,
        max_bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<Bytes, NetError> {
        for attempt in 0..2u8 {
            if cancel.is_cancelled() {
                return Err(NetError::Cancelled);
            }
            let resp = self
                .http
                .get(url)
                .timeout(IMAGE_REQUEST_TIMEOUT)
                .send()
                .await?;
            let status = resp.status();
            if status.is_success() {
                return Self::read_response_limited(resp, max_bytes).await;
            }
            let retryable = matches!(status.as_u16(), 429 | 503);
            if attempt == 0 && retryable {
                let delay_ms = resp
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .map_or(IMAGE_RETRY_FALLBACK_MS, |secs| {
                        secs.saturating_mul(1000).clamp(100, IMAGE_MAX_RETRY_DELAY_MS)
                    });
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(NetError::Cancelled),
                    () = tokio::time::sleep(Duration::from_millis(delay_ms)) => {}
                }
                continue;
            }
            return Err(NetError::HttpStatus {
                status: status.as_u16(),
                message: status.canonical_reason().unwrap_or("HTTP error").into(),
            });
        }
        Err(NetError::HttpStatus {
            status: 503,
            message: "Service Unavailable".into(),
        })
    }

    pub(crate) async fn read_response_limited(
        mut resp: reqwest::Response,
        max_bytes: usize,
    ) -> Result<Bytes, NetError> {
        if let Some(len) = resp.content_length() {
            if usize::try_from(len).map_or(true, |l| l > max_bytes) {
                return Err(NetError::ResponseTooLarge { limit: max_bytes });
            }
        }

        let initial_cap = resp
            .content_length()
            .and_then(|len| usize::try_from(len).ok())
            .map_or(8192, |len| len.min(max_bytes));
        let mut buf = BytesMut::with_capacity(initial_cap);

        while let Some(chunk) = resp.chunk().await? {
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                return Err(NetError::ResponseTooLarge { limit: max_bytes });
            }
            buf.extend_from_slice(&chunk);
        }

        Ok(buf.freeze())
    }
}

/// Selects the smallest available image variant (`Thumb` -> `Cover` -> `Banner`).
#[must_use]
pub fn select_smallest_variant<'a>(
    thumb: Option<&'a SafeImageUrl>,
    cover: Option<&'a SafeImageUrl>,
    banner: Option<&'a SafeImageUrl>,
) -> Option<(ImageVariant, &'a SafeImageUrl)> {
    if let Some(url) = thumb {
        return Some((ImageVariant::Thumb, url));
    }
    if let Some(url) = cover {
        return Some((ImageVariant::Cover, url));
    }
    banner.map(|url| (ImageVariant::Banner, url))
}

/// Selects the smallest available image variant for a [`MediaCard`].
#[must_use]
pub fn select_card_image(card: &MediaCard) -> Option<(ImageVariant, &SafeImageUrl)> {
    select_smallest_variant(card.thumb_url.as_ref(), card.cover_url.as_ref(), None)
}

/// Probes a URL with a 5s timeout and returns a [`ServiceProbe`] diagnostic result.
pub async fn probe_url(
    net: &NetClient,
    name: &'static str,
    url: &str,
    cancel: &CancellationToken,
) -> ServiceProbe {
    let started = Instant::now();
    if cancel.is_cancelled() {
        return ServiceProbe {
            name: SmolStr::new_static(name),
            ok: false,
            latency_ms: 0,
            detail: SmolStr::new_static("cancelled"),
        };
    }

    let res = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            return ServiceProbe {
                name: SmolStr::new_static(name),
                ok: false,
                latency_ms: u16::try_from(started.elapsed().as_millis()).unwrap_or(u16::MAX),
                detail: SmolStr::new_static("cancelled"),
            };
        }
        r = net.http().get(url).timeout(Duration::from_secs(5)).send() => r,
    };

    let latency_ms = u16::try_from(started.elapsed().as_millis()).unwrap_or(u16::MAX);
    match res {
        Ok(resp) => {
            let status = resp.status();
            let ok = status.is_success() || status.as_u16() == 400 || status.as_u16() == 405;
            ServiceProbe {
                name: SmolStr::new_static(name),
                ok,
                latency_ms,
                detail: SmolStr::from(format!("HTTP {}", status.as_u16())),
            }
        }
        Err(err) => {
            let detail = if err.is_timeout() {
                SmolStr::new_static("timeout")
            } else if err.is_connect() {
                SmolStr::new_static("connect error")
            } else {
                SmolStr::from(err.to_string())
            };
            ServiceProbe {
                name: SmolStr::new_static(name),
                ok: false,
                latency_ms,
                detail,
            }
        }
    }
}

/// Validates an external video stream URL (`https://` only, no userinfo/loopback/private/CGNAT/link-local SSRF targets).
pub fn validate_stream_url(raw: &str) -> Result<SafeImageUrl, NetError> {
    let trimmed = raw.trim();
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| NetError::InvalidUrl("invalid stream URL"))?;

    if parsed.scheme() != "https" {
        return Err(NetError::InvalidUrl("stream URL must use https://"));
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(NetError::InvalidUrl("stream URL must not contain credentials"));
    }

    let host_raw = parsed
        .host_str()
        .ok_or(NetError::InvalidUrl("stream URL missing host"))?;
    let host_unbracketed = host_raw
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host_raw);
    let lower = host_unbracketed.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
    {
        return Err(NetError::InvalidUrl("stream host is private or loopback"));
    }
    if let Ok(ip) = lower.parse::<IpAddr>() {
        let disallowed = match ip {
            IpAddr::V4(v4) => is_disallowed_ipv4(v4),
            IpAddr::V6(v6) => is_disallowed_ipv6(v6),
        };
        if disallowed {
            return Err(NetError::InvalidUrl("stream host is private or loopback"));
        }
    }

    SafeImageUrl::try_from(trimmed).map_err(NetError::from)
}

fn is_disallowed_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    let is_cgnat = o[0] == 100 && (o[1] & 0b1100_0000) == 64;
    let is_benchmark = o[0] == 198 && (o[1] == 18 || o[1] == 19);
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || is_cgnat
        || is_benchmark
}

fn is_disallowed_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_disallowed_ipv4(v4);
    }
    let segs = ip.segments();
    let is_ula = (segs[0] & 0xfe00) == 0xfc00;
    let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
    ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || is_ula || is_link_local
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_default_and_proxy_clients() {
        let default_client = NetClient::new(&NetConfig::default());
        assert!(default_client.is_ok());

        let http_proxy = NetClient::new(&NetConfig {
            proxy: ProxySettings::http("http://127.0.0.1:8080"),
            ..NetConfig::default()
        });
        assert!(http_proxy.is_ok());

        let socks_proxy = NetClient::new(&NetConfig {
            proxy: ProxySettings::socks5("socks5h://127.0.0.1:1080"),
            ..NetConfig::default()
        });
        assert!(socks_proxy.is_ok());

        let bad_proxy = NetClient::new(&NetConfig {
            proxy: ProxySettings::socks5("http://127.0.0.1:1080"),
            ..NetConfig::default()
        });
        assert!(matches!(bad_proxy, Err(NetError::InvalidProxy(_))));
    }

    #[test]
    fn selects_smallest_image_variant() {
        let thumb = SafeImageUrl::try_from("https://s4.anilist.co/thumb.jpg").unwrap();
        let cover = SafeImageUrl::try_from("https://s4.anilist.co/cover.jpg").unwrap();
        let banner = SafeImageUrl::try_from("https://s4.anilist.co/banner.jpg").unwrap();

        let (v, u) = select_smallest_variant(Some(&thumb), Some(&cover), Some(&banner)).unwrap();
        assert_eq!(v, ImageVariant::Thumb);
        assert_eq!(u.as_str(), thumb.as_str());

        let (v, u) = select_smallest_variant(None, Some(&cover), Some(&banner)).unwrap();
        assert_eq!(v, ImageVariant::Cover);
        assert_eq!(u.as_str(), cover.as_str());

        let (v, u) = select_smallest_variant(None, None, Some(&banner)).unwrap();
        assert_eq!(v, ImageVariant::Banner);
        assert_eq!(u.as_str(), banner.as_str());

        assert!(select_smallest_variant(None, None, None).is_none());
    }

    #[tokio::test]
    async fn fetch_image_bytes_honors_pre_cancellation() {
        let client = NetClient::new(&NetConfig::default()).unwrap();
        let url = SafeImageUrl::try_from("https://s4.anilist.co/thumb.jpg").unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();

        let res = client
            .fetch_image_bytes(&url, LoadPriority::Visible, &cancel)
            .await;
        assert_eq!(res, Err(NetError::Cancelled));
    }

    #[tokio::test]
    async fn fetch_image_bytes_retries_once_on_429() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let n = hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf).await;
                if n == 0 {
                    let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = socket.write_all(resp.as_bytes()).await;
                } else {
                    let body = b"ok-img";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                }
            }
        });

        let client = NetClient::new(&NetConfig {
            https_only: false,
            ..Default::default()
        })
        .unwrap();
        let url = format!("http://{addr}/cover.jpg");
        let bytes = client
            .download_image_limited(&url, client.max_image_bytes, &CancellationToken::new())
            .await
            .expect("retry after 429 should succeed");
        assert_eq!(bytes.as_ref(), b"ok-img");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn validate_stream_url_blocks_ssrf_bypasses() {
        assert!(validate_stream_url("https://cdn.example.com/video.m3u8").is_ok());
        assert!(validate_stream_url("https://public.com@127.0.0.1/x.m3u8").is_err());
        assert!(validate_stream_url("https://127.1/x.m3u8").is_err());
        assert!(validate_stream_url("https://0x7f000001/x.m3u8").is_err());
        assert!(validate_stream_url("https://[::ffff:127.0.0.1]/x.m3u8").is_err());
        assert!(validate_stream_url("https://[fe80::1]/x.m3u8").is_err());
        assert!(validate_stream_url("https://100.64.0.1/x.m3u8").is_err());
        assert!(validate_stream_url("https://app.localhost/x.m3u8").is_err());
        assert!(validate_stream_url("https://metadata.google.internal/x.m3u8").is_err());
    }
}
