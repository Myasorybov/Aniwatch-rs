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

/// Proxy configuration for outbound HTTP/SOCKS5 traffic.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ProxyMode {
    #[default]
    None,
    System,
    Http(Box<str>),
    Socks5(Box<str>),
}

/// Proxy settings with optional authentication.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProxySettings {
    pub mode: ProxyMode,
    pub username: Option<Box<str>>,
    pub password: Option<Box<str>>,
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

        if let (Some(user), Some(pass)) = (&self.username, &self.password) {
            proxy = proxy.basic_auth(user.as_ref(), pass.as_ref());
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
            pool_max_idle_per_host: 8,
            pool_idle_timeout: Duration::from_secs(60),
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
    scheduler: PriorityScheduler,
    image_flight: Singleflight<Box<str>, Bytes>,
    max_image_bytes: usize,
    max_json_bytes: usize,
}

impl NetClient {
    pub const USER_AGENT: &'static str = "Aniwatch-rs/0.1";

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
            .connect_timeout(config.connect_timeout)
            .timeout(config.request_timeout)
            .https_only(config.https_only);

        let builder = config.proxy.apply(builder)?;
        let http = builder.build()?;

        let visible_limit = config.max_concurrent_images.max(1);
        let prefetch_limit = (visible_limit / 2).max(1);

        Ok(Self {
            http,
            scheduler: PriorityScheduler::with_limits(
                PriorityScheduler::API_CRITICAL_LIMIT,
                visible_limit,
                prefetch_limit,
            ),
            image_flight: Singleflight::new(),
            max_image_bytes: config.max_image_bytes,
            max_json_bytes: config.max_json_bytes,
        })
    }

    pub fn with_settings(settings: &AppSettings, proxy: ProxySettings) -> Result<Self, NetError> {
        let config = NetConfig::from_settings(settings, proxy);
        Self::new(&config)
    }

    #[must_use]
    pub fn http(&self) -> &Client {
        &self.http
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
                    .run(lane, cancel, || self.download_bytes_limited(url.as_str(), self.max_image_bytes))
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

    async fn download_bytes_limited(&self, url: &str, max_bytes: usize) -> Result<Bytes, NetError> {
        let mut resp = self.http.get(url).send().await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(NetError::HttpStatus {
                status: status.as_u16(),
                message: status.canonical_reason().unwrap_or("HTTP error").into(),
            });
        }

        if let Some(len) = resp.content_length() {
            if len as usize > max_bytes {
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

/// Validates an external video stream URL (`https://` only, no loopback/private IP SSRF targets).
pub fn validate_stream_url(raw: &str) -> Result<SafeImageUrl, NetError> {
    let url = SafeImageUrl::try_from(raw)?;
    let rest = url
        .as_str()
        .strip_prefix("https://")
        .ok_or(NetError::InvalidUrl("stream URL must use https://"))?;
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || host == "::1"
        || host == "0.0.0.0"
        || is_private_ipv4(host)
    {
        return Err(NetError::InvalidUrl("stream host is private or loopback"));
    }
    Ok(url)
}

fn is_private_ipv4(host: &str) -> bool {
    let Ok(ip) = host.parse::<std::net::Ipv4Addr>() else {
        return false;
    };
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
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
}
