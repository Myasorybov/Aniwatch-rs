use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener as StdTcpListener};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aniwatch_types::SafeImageUrl;
use bytes::Bytes;
use parking_lot::Mutex;
use smallvec::SmallVec;
use smol_str::SmolStr;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::client::{validate_stream_url, NetClient};
use crate::download::resolve_relative_url;
use crate::error::NetError;

const MAX_PLAYLIST_BYTES: usize = 2 * 1024 * 1024;
const MAX_SEGMENT_BYTES: usize = 32 * 1024 * 1024;
const MAX_SESSION_CACHE_BYTES: usize = 24 * 1024 * 1024;
const MAX_SESSIONS: usize = 4;
const LOOKAHEAD_SEGMENTS: usize = 2;
const MAX_HTTP_HEADER_BYTES: usize = 8 * 1024;
const KEEPALIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const UPSTREAM_MAX_RETRIES: usize = 2;

/// Returns `true` when `url` points to an HLS `.m3u8` playlist (ignoring query/fragment).
#[must_use]
pub fn is_hls_playlist_url(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.as_bytes()
        .last_chunk::<5>()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(b".m3u8"))
}

/// Local loopback (`127.0.0.1`) HTTP/1.1 HLS accelerator backed by `reqwest` HTTP/2 pooling,
/// incremental zero-copy singleflight streaming, and staggered segment lookahead.
pub struct HlsProxy {
    port: u16,
    sessions: Arc<Mutex<HashMap<SmolStr, Arc<SessionState>>>>,
    shutdown: CancellationToken,
}

/// RAII handle for an active HLS proxy session. Dropping it cancels in-flight prefetches
/// and frees all cached segment buffers immediately.
pub struct HlsProxySession {
    proxy: Arc<HlsProxy>,
    token: SmolStr,
    local_url: Box<str>,
}

impl HlsProxySession {
    /// Local `http://127.0.0.1:<port>/s/<token>/p/0.m3u8` URL to hand to `libmpv` / `mpv`.
    #[must_use]
    pub fn local_url(&self) -> &str {
        &self.local_url
    }
}

impl Drop for HlsProxySession {
    fn drop(&mut self) {
        self.proxy.remove_session(&self.token);
    }
}

impl Drop for HlsProxy {
    fn drop(&mut self) {
        self.shutdown.cancel();
        let drained: Vec<Arc<SessionState>> = self.sessions.lock().drain().map(|(_, s)| s).collect();
        for s in drained {
            s.cancel.cancel();
        }
    }
}

impl HlsProxy {
    /// Binds a loopback-only (`127.0.0.1:0`) TCP listener and spawns its accept loop on `rt`.
    pub fn bind(rt: &tokio::runtime::Handle) -> Result<Arc<Self>, NetError> {
        let std_listener = StdTcpListener::bind(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::LOCALHOST,
            0,
        )))
        .map_err(|e| NetError::Transport(SmolStr::from(format!("hls proxy bind failed: {e}"))))?;
        std_listener
            .set_nonblocking(true)
            .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?;
        let port = std_listener
            .local_addr()
            .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?
            .port();

        let _guard = rt.enter();
        let listener = TcpListener::from_std(std_listener)
            .map_err(|e| NetError::Transport(SmolStr::from(e.to_string())))?;

        let proxy = Arc::new(Self {
            port,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            shutdown: CancellationToken::new(),
        });

        let accept_sessions = Arc::clone(&proxy.sessions);
        let accept_shutdown = proxy.shutdown.clone();
        rt.spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    () = accept_shutdown.cancelled() => break,
                    res = listener.accept() => {
                        let Ok((stream, _peer)) = res else {
                            continue;
                        };
                        let _ = stream.set_nodelay(true);
                        let sessions = Arc::clone(&accept_sessions);
                        let shutdown = accept_shutdown.clone();
                        tokio::spawn(async move {
                            handle_connection(stream, sessions, shutdown).await;
                        });
                    }
                }
            }
        });

        tracing::info!(port, "local HTTP/2 HLS accelerator proxy started");
        Ok(proxy)
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Registers a new HLS stream session and immediately starts warming up the playlist
    /// and initial segment(s) in the background over the pooled HTTP/2 client.
    pub fn start_session(
        self: &Arc<Self>,
        rt: &tokio::runtime::Handle,
        net: &NetClient,
        root_url: &SafeImageUrl,
        referer: Option<&str>,
        resume_sec: u32,
    ) -> Result<HlsProxySession, NetError> {
        self.start_session_raw(
            rt,
            net.stream_http().clone(),
            net.https_only(),
            root_url.as_str(),
            referer,
            resume_sec,
        )
    }

    pub(crate) fn start_session_raw(
        self: &Arc<Self>,
        rt: &tokio::runtime::Handle,
        client: reqwest::Client,
        https_only: bool,
        root_url: &str,
        referer: Option<&str>,
        resume_sec: u32,
    ) -> Result<HlsProxySession, NetError> {
        if https_only {
            let _ = validate_stream_url(root_url)?;
        }

        let token = generate_session_token();
        let cancel = self.shutdown.child_token();
        let session = Arc::new(SessionState {
            token: token.clone(),
            client,
            https_only,
            referer: referer.filter(|s| !s.is_empty()).map(Box::from),
            resume_sec,
            cancel,
            created_at: Instant::now(),
            rt: rt.clone(),
            inner: Mutex::new(SessionInner {
                playlists: vec![PlaylistEntry {
                    upstream_url: root_url.into(),
                    status: PlaylistStatus::Empty,
                }],
                resources: Vec::new(),
                segments: HashMap::new(),
                active_media: None,
            }),
        });

        {
            let mut map = self.sessions.lock();
            while map.len() >= MAX_SESSIONS {
                let oldest_key = map
                    .iter()
                    .min_by_key(|(_, s)| s.created_at)
                    .map(|(k, _)| k.clone());
                if let Some(k) = oldest_key {
                    if let Some(evicted) = map.remove(&k) {
                        evicted.cancel.cancel();
                    }
                } else {
                    break;
                }
            }
            map.insert(token.clone(), Arc::clone(&session));
        }

        let warm_session = Arc::clone(&session);
        rt.spawn(async move {
            warmup_session(warm_session).await;
        });

        let local_url: Box<str> =
            format!("http://127.0.0.1:{}/s/{token}/p/0.m3u8", self.port).into();

        Ok(HlsProxySession {
            proxy: Arc::clone(self),
            token,
            local_url,
        })
    }

    fn remove_session(&self, token: &str) {
        if let Some(session) = self.sessions.lock().remove(token) {
            session.cancel.cancel();
            let slots: Vec<Arc<SegmentSlot>> = {
                let mut inner = session.inner.lock();
                inner.segments.drain().map(|(_, s)| s).collect()
            };
            for slot in slots {
                slot.cancel.cancel();
            }
        }
    }
}

struct SessionState {
    token: SmolStr,
    client: reqwest::Client,
    https_only: bool,
    referer: Option<Box<str>>,
    resume_sec: u32,
    cancel: CancellationToken,
    created_at: Instant,
    rt: tokio::runtime::Handle,
    inner: Mutex<SessionInner>,
}

struct SessionInner {
    playlists: Vec<PlaylistEntry>,
    resources: Vec<ResourceEntry>,
    segments: HashMap<(usize, usize), Arc<SegmentSlot>>,
    active_media: Option<(usize, usize)>,
}

struct PlaylistEntry {
    upstream_url: Box<str>,
    status: PlaylistStatus,
}

enum PlaylistStatus {
    Empty,
    Loading(Arc<Notify>),
    Ready(Arc<CachedPlaylist>),
    Failed(SmolStr),
}

struct ResourceEntry {
    upstream_url: Box<str>,
    slot: Option<Arc<SegmentSlot>>,
}

struct CachedPlaylist {
    rewritten_body: Bytes,
    is_master: bool,
    has_endlist: bool,
    has_byterange: bool,
    best_variant_pid: Option<usize>,
    segment_urls: Box<[Box<str>]>,
    segment_durations: Box<[f64]>,
    init_resource_ids: SmallVec<[usize; 2]>,
}

struct SegmentSlot {
    inner: Mutex<SegmentInner>,
    notify: Notify,
    cancel: CancellationToken,
    is_prefetch: AtomicBool,
    lookahead_triggered: AtomicBool,
}

struct SegmentInner {
    status: SegmentStatus,
    content_type: SmolStr,
    content_length: Option<u64>,
    chunks: Vec<Bytes>,
    total_bytes: usize,
    last_touch: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SegmentStatus {
    Pending,
    Streaming,
    Complete,
    Failed(u16, SmolStr),
}

impl SegmentSlot {
    fn new(parent_cancel: &CancellationToken, is_prefetch: bool) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(SegmentInner {
                status: SegmentStatus::Pending,
                content_type: SmolStr::new_static("video/mp2t"),
                content_length: None,
                chunks: Vec::new(),
                total_bytes: 0,
                last_touch: Instant::now(),
            }),
            notify: Notify::new(),
            cancel: parent_cancel.child_token(),
            is_prefetch: AtomicBool::new(is_prefetch),
            lookahead_triggered: AtomicBool::new(false),
        })
    }
}

async fn warmup_session(session: Arc<SessionState>) {
    let Ok(root) = fetch_or_get_playlist(&session, 0).await else {
        return;
    };
    if session.cancel.is_cancelled() {
        return;
    }

    let (media_pid, media_pl) = if root.is_master {
        let Some(best_pid) = root.best_variant_pid else {
            return;
        };
        let Ok(variant) = fetch_or_get_playlist(&session, best_pid).await else {
            return;
        };
        (best_pid, variant)
    } else {
        (0, root)
    };

    if session.cancel.is_cancelled() || media_pl.has_byterange || media_pl.segment_urls.is_empty() {
        return;
    }

    // Warm up init/key resources (tiny, needed before seg 0 can decode).
    for &rid in &media_pl.init_resource_ids {
        ensure_resource_fetch(&session, rid);
    }

    // Always start seg[0] so FFmpeg's avformat_find_stream_info() gets bytes in <1ms.
    // When resume_sec > 0, start seg[resume_idx] immediately in parallel over the same HTTP/2
    // connection so the resume seek target is already warm the instant mpv finishes probing seg[0].
    let resume_idx = if session.resume_sec > 0 {
        let idx = resume_segment_index(&media_pl.segment_durations, session.resume_sec);
        (idx > 0).then_some(idx)
    } else {
        None
    };
    ensure_segment_fetch(&session, media_pid, 0, false);
    if let Some(target_idx) = resume_idx {
        ensure_segment_fetch(&session, media_pid, target_idx, false);
    }
}

async fn fetch_or_get_playlist(
    session: &Arc<SessionState>,
    pid: usize,
) -> Result<Arc<CachedPlaylist>, SmolStr> {
    loop {
        if session.cancel.is_cancelled() {
            return Err(SmolStr::new_static("session cancelled"));
        }

        enum Action {
            Return(Arc<CachedPlaylist>),
            Wait(Arc<Notify>),
            Fetch(Box<str>),
        }

        let action = {
            let mut inner = session.inner.lock();
            let Some(entry) = inner.playlists.get_mut(pid) else {
                return Err(SmolStr::new_static("playlist not found"));
            };
            match &entry.status {
                PlaylistStatus::Ready(pl) if pl.is_master || pl.has_endlist => {
                    Action::Return(Arc::clone(pl))
                }
                PlaylistStatus::Loading(notify) => Action::Wait(Arc::clone(notify)),
                PlaylistStatus::Empty | PlaylistStatus::Failed(_) | PlaylistStatus::Ready(_) => {
                    let notify = Arc::new(Notify::new());
                    entry.status = PlaylistStatus::Loading(Arc::clone(&notify));
                    Action::Fetch(entry.upstream_url.clone())
                }
            }
        };

        match action {
            Action::Return(pl) => return Ok(pl),
            Action::Wait(notify) => {
                let notified = notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let done = {
                    let inner = session.inner.lock();
                    match inner.playlists.get(pid).map(|e| &e.status) {
                        Some(PlaylistStatus::Ready(pl)) => Some(Ok(Arc::clone(pl))),
                        Some(PlaylistStatus::Failed(err)) => Some(Err(err.clone())),
                        Some(PlaylistStatus::Loading(_)) => None,
                        _ => Some(Err(SmolStr::new_static("playlist unavailable"))),
                    }
                };
                if let Some(res) = done {
                    return res;
                }
                tokio::select! {
                    biased;
                    () = session.cancel.cancelled() => return Err(SmolStr::new_static("cancelled")),
                    () = notified => {}
                }
            }
            Action::Fetch(upstream_url) => {
                let res = fetch_and_rewrite_playlist(session, pid, &upstream_url).await;
                let notify = {
                    let mut inner = session.inner.lock();
                    let Some(entry) = inner.playlists.get_mut(pid) else {
                        return Err(SmolStr::new_static("playlist not found"));
                    };
                    let old = match &res {
                        Ok(pl) => {
                            std::mem::replace(&mut entry.status, PlaylistStatus::Ready(Arc::clone(pl)))
                        }
                        Err(err) => {
                            std::mem::replace(&mut entry.status, PlaylistStatus::Failed(err.clone()))
                        }
                    };
                    match old {
                        PlaylistStatus::Loading(n) => Some(n),
                        _ => None,
                    }
                };
                if let Some(n) = notify {
                    n.notify_waiters();
                }
                return res;
            }
        }
    }
}

async fn fetch_and_rewrite_playlist(
    session: &Arc<SessionState>,
    pid: usize,
    upstream_url: &str,
) -> Result<Arc<CachedPlaylist>, SmolStr> {
    let (body, effective_url) = fetch_small_upstream(
        &session.client,
        upstream_url,
        session.referer.as_deref(),
        MAX_PLAYLIST_BYTES,
        &session.cancel,
    )
    .await?;

    let text = std::str::from_utf8(&body)
        .map_err(|_| SmolStr::new_static("playlist is not valid utf-8"))?;

    let mut inner = session.inner.lock();
    let rewritten = rewrite_hls_playlist(
        text,
        &effective_url,
        &session.token,
        pid,
        session.https_only,
        &mut inner,
    )?;
    Ok(Arc::new(rewritten))
}

async fn fetch_small_upstream(
    client: &reqwest::Client,
    url: &str,
    referer: Option<&str>,
    max_bytes: usize,
    cancel: &CancellationToken,
) -> Result<(Bytes, String), SmolStr> {
    let mut last_err = SmolStr::new_static("upstream request failed");
    for attempt in 0..=UPSTREAM_MAX_RETRIES {
        if cancel.is_cancelled() {
            return Err(SmolStr::new_static("cancelled"));
        }
        let mut req = client.get(url);
        if let Some(r) = referer {
            req = req.header(reqwest::header::REFERER, r);
        }
        let send_res = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(SmolStr::new_static("cancelled")),
            r = req.send() => r,
        };
        match send_res {
            Ok(resp) => {
                let status = resp.status();
                let final_url = resp.url().to_string();
                if status.is_success() {
                    let read_res = tokio::select! {
                        biased;
                        () = cancel.cancelled() => return Err(SmolStr::new_static("cancelled")),
                        b = NetClient::read_response_limited(resp, max_bytes) => b,
                    };
                    match read_res {
                        Ok(bytes) => return Ok((bytes, final_url)),
                        Err(e) => {
                            last_err = SmolStr::from(e.to_string());
                        }
                    }
                } else if matches!(status.as_u16(), 502..=504) && attempt < UPSTREAM_MAX_RETRIES
                {
                    last_err = SmolStr::from(format!("upstream HTTP {}", status.as_u16()));
                } else {
                    return Err(SmolStr::from(format!("upstream HTTP {}", status.as_u16())));
                }
            }
            Err(e) => {
                last_err = SmolStr::from(e.to_string());
            }
        }
        if attempt < UPSTREAM_MAX_RETRIES {
            let backoff = Duration::from_millis(150 * (1u64 << attempt));
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(SmolStr::new_static("cancelled")),
                () = tokio::time::sleep(backoff) => {}
            }
        }
    }
    Err(last_err)
}

fn ensure_resource_fetch(session: &Arc<SessionState>, rid: usize) -> Option<Arc<SegmentSlot>> {
    let (slot, upstream_url, should_spawn) = {
        let mut inner = session.inner.lock();
        let entry = inner.resources.get_mut(rid)?;
        if let Some(existing) = &entry.slot {
            let failed = matches!(existing.inner.lock().status, SegmentStatus::Failed(_, _));
            if !failed {
                return Some(Arc::clone(existing));
            }
        }
        let slot = SegmentSlot::new(&session.cancel, false);
        entry.slot = Some(Arc::clone(&slot));
        (slot, entry.upstream_url.clone(), true)
    };

    if should_spawn {
        let sess = Arc::clone(session);
        let slot_bg = Arc::clone(&slot);
        session.rt.spawn(async move {
            run_segment_producer(sess, slot_bg, upstream_url, None).await;
        });
    }
    Some(slot)
}

fn ensure_segment_fetch(
    session: &Arc<SessionState>,
    pid: usize,
    seg_idx: usize,
    is_prefetch: bool,
) -> Option<Arc<SegmentSlot>> {
    let (slot, upstream_url, should_spawn) = {
        let mut inner = session.inner.lock();
        let upstream_url = match inner.playlists.get(pid).map(|e| &e.status) {
            Some(PlaylistStatus::Ready(pl)) => pl.segment_urls.get(seg_idx)?.clone(),
            _ => return None,
        };

        if let Some(existing) = inner.segments.get(&(pid, seg_idx)) {
            let is_failed = matches!(existing.inner.lock().status, SegmentStatus::Failed(_, _));
            if !is_failed {
                if !is_prefetch {
                    existing.is_prefetch.store(false, Ordering::Release);
                    existing.inner.lock().last_touch = Instant::now();
                }
                return Some(Arc::clone(existing));
            }
        }

        let slot = SegmentSlot::new(&session.cancel, is_prefetch);
        inner.segments.insert((pid, seg_idx), Arc::clone(&slot));
        (slot, upstream_url, true)
    };

    if should_spawn {
        let sess = Arc::clone(session);
        let slot_bg = Arc::clone(&slot);
        session.rt.spawn(async move {
            run_segment_producer(sess, slot_bg, upstream_url, Some((pid, seg_idx))).await;
        });
    }
    Some(slot)
}

fn trigger_lookahead(session: &Arc<SessionState>, pid: usize, completed_or_near_idx: usize) {
    if session.cancel.is_cancelled() {
        return;
    }
    let next_idx = completed_or_near_idx.saturating_add(1);
    let should_fetch = {
        let inner = session.inner.lock();
        let active_idx = match inner.active_media {
            Some((ap, aidx)) if ap == pid => aidx,
            Some(_) => return,
            None => 0,
        };
        if next_idx > active_idx.saturating_add(LOOKAHEAD_SEGMENTS) {
            return;
        }
        let Some(PlaylistStatus::Ready(pl)) = inner.playlists.get(pid).map(|e| &e.status) else {
            return;
        };
        if pl.has_byterange || next_idx >= pl.segment_urls.len() {
            return;
        }
        !inner.segments.contains_key(&(pid, next_idx))
    };

    if should_fetch {
        let _ = ensure_segment_fetch(session, pid, next_idx, true);
    }
}

fn on_client_segment_access(session: &Arc<SessionState>, pid: usize, seg_idx: usize) {
    let to_cancel: Vec<Arc<SegmentSlot>> = {
        let mut inner = session.inner.lock();
        inner.active_media = Some((pid, seg_idx));

        let min_keep = seg_idx.saturating_sub(1);
        let max_keep = seg_idx.saturating_add(LOOKAHEAD_SEGMENTS);
        let mut stale_keys = Vec::new();
        let mut cancel_slots = Vec::new();
        for (&(p, idx), slot) in &inner.segments {
            let outside = p != pid || idx < min_keep || idx > max_keep;
            if outside && slot.is_prefetch.load(Ordering::Acquire) {
                let in_flight = matches!(
                    slot.inner.lock().status,
                    SegmentStatus::Pending | SegmentStatus::Streaming
                );
                if in_flight {
                    stale_keys.push((p, idx));
                    cancel_slots.push(Arc::clone(slot));
                }
            }
        }
        for key in stale_keys {
            inner.segments.remove(&key);
        }
        evict_over_budget_locked(&mut inner, pid, seg_idx);
        cancel_slots
    };

    for slot in to_cancel {
        slot.cancel.cancel();
    }
}

fn evict_over_budget_locked(inner: &mut SessionInner, active_pid: usize, active_idx: usize) {
    let mut total: usize = inner
        .segments
        .values()
        .map(|s| s.inner.lock().total_bytes)
        .sum();
    if total <= MAX_SESSION_CACHE_BYTES {
        return;
    }

    let mut candidates: Vec<((usize, usize), usize, usize, Instant)> = inner
        .segments
        .iter()
        .filter_map(|(&(p, idx), slot)| {
            let g = slot.inner.lock();
            if !matches!(g.status, SegmentStatus::Complete) {
                return None;
            }
            if p == active_pid && (idx == active_idx || idx == active_idx.saturating_add(1)) {
                return None;
            }
            let dist = if p == active_pid {
                idx.abs_diff(active_idx)
            } else {
                usize::MAX
            };
            Some(((p, idx), dist, g.total_bytes, g.last_touch))
        })
        .collect();

    // Evict segments furthest from current playhead (and oldest first on ties).
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.3.cmp(&b.3)));
    for (key, _, bytes, _) in candidates {
        if total <= MAX_SESSION_CACHE_BYTES {
            break;
        }
        if inner.segments.remove(&key).is_some() {
            total = total.saturating_sub(bytes);
        }
    }
}

async fn run_segment_producer(
    session: Arc<SessionState>,
    slot: Arc<SegmentSlot>,
    upstream_url: Box<str>,
    media_key: Option<(usize, usize)>,
) {
    let mut last_status = 502u16;
    let mut last_err = SmolStr::new_static("upstream segment failed");

    for attempt in 0..=UPSTREAM_MAX_RETRIES {
        if slot.cancel.is_cancelled() || session.cancel.is_cancelled() {
            {
                let mut g = slot.inner.lock();
                if !matches!(g.status, SegmentStatus::Complete) {
                    g.status = SegmentStatus::Failed(499, SmolStr::new_static("cancelled"));
                }
            }
            slot.notify.notify_waiters();
            return;
        }

        let mut req = session.client.get(upstream_url.as_ref());
        if let Some(ref r) = session.referer {
            req = req.header(reqwest::header::REFERER, r.as_ref());
        }

        let resp_res = tokio::select! {
            biased;
            () = slot.cancel.cancelled() => {
                {
                    let mut g = slot.inner.lock();
                    g.status = SegmentStatus::Failed(499, SmolStr::new_static("cancelled"));
                }
                slot.notify.notify_waiters();
                return;
            }
            r = req.send() => r,
        };

        let mut resp = match resp_res {
            Ok(r) => r,
            Err(e) => {
                last_status = 502;
                last_err = SmolStr::from(e.to_string());
                if attempt < UPSTREAM_MAX_RETRIES {
                    let backoff = Duration::from_millis(150 * (1u64 << attempt));
                    tokio::select! {
                        biased;
                        () = slot.cancel.cancelled() => return,
                        () = tokio::time::sleep(backoff) => continue,
                    }
                }
                break;
            }
        };

        let status_code = resp.status().as_u16();
        if !resp.status().is_success() {
            last_status = status_code;
            last_err = SmolStr::from(format!("HTTP {status_code}"));
            if matches!(status_code, 502..=504) && attempt < UPSTREAM_MAX_RETRIES {
                let backoff = Duration::from_millis(150 * (1u64 << attempt));
                tokio::select! {
                    biased;
                    () = slot.cancel.cancelled() => return,
                    () = tokio::time::sleep(backoff) => continue,
                }
            }
            break;
        }

        let content_length = resp.content_length();
        if content_length.is_some_and(|n| n > MAX_SEGMENT_BYTES as u64) {
            last_status = 502;
            last_err = SmolStr::new_static("segment exceeds max size");
            break;
        }
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(SmolStr::from)
            .unwrap_or_else(|| SmolStr::new_static("video/mp2t"));

        {
            let mut g = slot.inner.lock();
            g.status = SegmentStatus::Streaming;
            g.content_type = content_type;
            g.content_length = content_length;
            g.last_touch = Instant::now();
        }
        slot.notify.notify_waiters();

        let stream_failed: Option<SmolStr> = loop {
            let chunk_res = tokio::select! {
                biased;
                () = slot.cancel.cancelled() => {
                    {
                        let mut g = slot.inner.lock();
                        g.status = SegmentStatus::Failed(499, SmolStr::new_static("cancelled"));
                    }
                    slot.notify.notify_waiters();
                    return;
                }
                c = resp.chunk() => c,
            };

            match chunk_res {
                Ok(Some(chunk)) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    let (total_bytes, expected_len) = {
                        let mut g = slot.inner.lock();
                        if g.total_bytes.saturating_add(chunk.len()) > MAX_SEGMENT_BYTES {
                            break Some(SmolStr::new_static("segment exceeds max size"));
                        }
                        g.total_bytes = g.total_bytes.saturating_add(chunk.len());
                        g.chunks.push(chunk);
                        g.last_touch = Instant::now();
                        (g.total_bytes, g.content_length)
                    };
                    slot.notify.notify_waiters();

                    if let Some((pid, seg_idx)) = media_key {
                        // Staggered lookahead: once active segment reaches 75%, start fetching
                        // next segment so its TLS/TTFB overlaps with the tail of this segment
                        // without starving initial playback bandwidth.
                        if !slot.is_prefetch.load(Ordering::Acquire) {
                            if let Some(exp) = expected_len {
                                let threshold = (exp as usize).saturating_mul(3) / 4;
                                if threshold > 0
                                    && total_bytes >= threshold
                                    && !slot.lookahead_triggered.swap(true, Ordering::AcqRel)
                                {
                                    trigger_lookahead(&session, pid, seg_idx);
                                }
                            }
                        }
                    }
                }
                Ok(None) => {
                    {
                        let mut g = slot.inner.lock();
                        g.content_length = Some(g.total_bytes as u64);
                        g.status = SegmentStatus::Complete;
                        g.last_touch = Instant::now();
                    }
                    slot.notify.notify_waiters();

                    if let Some((pid, seg_idx)) = media_key {
                        {
                            let mut inner = session.inner.lock();
                            let (ap, aidx) = inner.active_media.unwrap_or((pid, seg_idx));
                            evict_over_budget_locked(&mut inner, ap, aidx);
                        }
                        if !slot.lookahead_triggered.swap(true, Ordering::AcqRel) {
                            trigger_lookahead(&session, pid, seg_idx);
                        }
                    }
                    return;
                }
                Err(e) => {
                    break Some(SmolStr::from(e.to_string()));
                }
            }
        };

        if let Some(err_msg) = stream_failed {
            let received_any = slot.inner.lock().total_bytes > 0;
            last_status = 502;
            last_err = err_msg;
            if !received_any && attempt < UPSTREAM_MAX_RETRIES {
                {
                    let mut g = slot.inner.lock();
                    g.status = SegmentStatus::Pending;
                    g.content_length = None;
                }
                let backoff = Duration::from_millis(150 * (1u64 << attempt));
                tokio::select! {
                    biased;
                    () = slot.cancel.cancelled() => return,
                    () = tokio::time::sleep(backoff) => continue,
                }
            }
            break;
        }
    }

    // Remove failed slot from session cache so subsequent retries from mpv get a fresh fetch.
    if let Some(key) = media_key {
        let mut inner = session.inner.lock();
        if inner
            .segments
            .get(&key)
            .is_some_and(|existing| Arc::ptr_eq(existing, &slot))
        {
            inner.segments.remove(&key);
        }
    }
    {
        let mut g = slot.inner.lock();
        g.status = SegmentStatus::Failed(last_status, last_err);
    }
    slot.notify.notify_waiters();
}

// --- Loopback HTTP/1.1 Server ---

struct ParsedHttpRequest {
    method: HttpMethod,
    path: String,
    range: Option<String>,
    close: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HttpMethod {
    Get,
    Head,
    Other,
}

async fn handle_connection(
    stream: TcpStream,
    sessions: Arc<Mutex<HashMap<SmolStr, Arc<SessionState>>>>,
    shutdown: CancellationToken,
) {
    let (read_half, mut writer) = stream.into_split();
    let mut reader = BufReader::with_capacity(4096, read_half);
    let mut line_buf = String::with_capacity(256);

    loop {
        let req = match read_http_request(&mut reader, &mut line_buf, &shutdown).await {
            Ok(Some(r)) => r,
            Ok(None) | Err(()) => break,
        };

        let keep_alive = !req.close;
        let ok = dispatch_http_request(&req, &sessions, &mut writer, keep_alive).await;
        if !ok || !keep_alive {
            break;
        }
    }
}

async fn read_http_request(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    line_buf: &mut String,
    shutdown: &CancellationToken,
) -> Result<Option<ParsedHttpRequest>, ()> {
    line_buf.clear();
    let n = tokio::select! {
        biased;
        () = shutdown.cancelled() => return Ok(None),
        r = tokio::time::timeout(KEEPALIVE_IDLE_TIMEOUT, reader.read_line(line_buf)) => {
            match r {
                Ok(Ok(n)) => n,
                _ => return Ok(None),
            }
        }
    };
    if n == 0 {
        return Ok(None);
    }

    let mut total_bytes = n;
    let first_line = line_buf.trim_end_matches(['\r', '\n']);
    let mut parts = first_line.split_whitespace();
    let method = match parts.next() {
        Some("GET") => HttpMethod::Get,
        Some("HEAD") => HttpMethod::Head,
        Some(_) => HttpMethod::Other,
        None => return Err(()),
    };
    let raw_target = parts.next().ok_or(())?;
    let path = raw_target.split('?').next().unwrap_or(raw_target).to_owned();
    let http_10 = parts.next().is_some_and(|v| v == "HTTP/1.0");

    let mut range: Option<String> = None;
    let mut close = http_10;

    loop {
        line_buf.clear();
        let m = tokio::select! {
            biased;
            () = shutdown.cancelled() => return Ok(None),
            r = tokio::time::timeout(Duration::from_secs(5), reader.read_line(line_buf)) => {
                match r {
                    Ok(Ok(m)) => m,
                    _ => return Err(()),
                }
            }
        };
        if m == 0 {
            return Err(());
        }
        total_bytes = total_bytes.saturating_add(m);
        if total_bytes > MAX_HTTP_HEADER_BYTES {
            return Err(());
        }
        let trimmed = line_buf.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            let val_t = val.trim();
            if name.eq_ignore_ascii_case("range") {
                range = Some(val_t.to_owned());
            } else if name.eq_ignore_ascii_case("connection") {
                if val_t.eq_ignore_ascii_case("close") {
                    close = true;
                } else if val_t.eq_ignore_ascii_case("keep-alive") {
                    close = false;
                }
            }
        }
    }

    Ok(Some(ParsedHttpRequest {
        method,
        path,
        range,
        close,
    }))
}

async fn dispatch_http_request(
    req: &ParsedHttpRequest,
    sessions: &Arc<Mutex<HashMap<SmolStr, Arc<SessionState>>>>,
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    keep_alive: bool,
) -> bool {
    if req.method == HttpMethod::Other {
        return write_simple_response(writer, 405, "Method Not Allowed", &[], keep_alive).await;
    }

    // Expected routes:
    //   /s/<token>/p/<pid>.m3u8
    //   /s/<token>/m/<pid>/<seg_idx>.<ext>
    //   /s/<token>/r/<rid>
    let mut segs = req.path.trim_start_matches('/').split('/');
    if segs.next() != Some("s") {
        return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
    }
    let Some(token) = segs.next() else {
        return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
    };
    let session = { sessions.lock().get(token).cloned() };
    let Some(session) = session else {
        return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
    };

    let head_only = req.method == HttpMethod::Head;
    match segs.next() {
        Some("p") => {
            let Some(file) = segs.next() else {
                return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
            };
            let pid_str = file.strip_suffix(".m3u8").unwrap_or(file);
            let Ok(pid) = pid_str.parse::<usize>() else {
                return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
            };
            serve_playlist(&session, pid, head_only, writer, keep_alive).await
        }
        Some("m") => {
            let (Some(pid_s), Some(seg_file)) = (segs.next(), segs.next()) else {
                return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
            };
            let Ok(pid) = pid_s.parse::<usize>() else {
                return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
            };
            let seg_num_s = seg_file.split('.').next().unwrap_or(seg_file);
            let Ok(seg_idx) = seg_num_s.parse::<usize>() else {
                return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
            };
            serve_segment(
                &session,
                pid,
                seg_idx,
                req.range.as_deref(),
                head_only,
                writer,
                keep_alive,
            )
            .await
        }
        Some("r") => {
            let Some(rid_s) = segs.next() else {
                return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
            };
            let rid_clean = rid_s.split('.').next().unwrap_or(rid_s);
            let Ok(rid) = rid_clean.parse::<usize>() else {
                return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
            };
            serve_resource(&session, rid, req.range.as_deref(), head_only, writer, keep_alive).await
        }
        _ => write_simple_response(writer, 404, "Not Found", &[], keep_alive).await,
    }
}

async fn serve_playlist(
    session: &Arc<SessionState>,
    pid: usize,
    head_only: bool,
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    keep_alive: bool,
) -> bool {
    match fetch_or_get_playlist(session, pid).await {
        Ok(pl) => {
            // If this is a media playlist, ensure initial segment warmup is active.
            if !pl.is_master && !pl.has_byterange && !pl.segment_urls.is_empty() {
                for &rid in &pl.init_resource_ids {
                    let _ = ensure_resource_fetch(session, rid);
                }
                let resume_idx = if session.resume_sec > 0 {
                    let idx = resume_segment_index(&pl.segment_durations, session.resume_sec);
                    (idx > 0).then_some(idx)
                } else {
                    None
                };
                let _ = ensure_segment_fetch(session, pid, 0, false);
                if let Some(target_idx) = resume_idx {
                    let _ = ensure_segment_fetch(session, pid, target_idx, false);
                }
            }
            let conn_hdr = if keep_alive { "keep-alive" } else { "close" };
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: {conn_hdr}\r\n\r\n",
                pl.rewritten_body.len()
            );
            if writer.write_all(header.as_bytes()).await.is_err() {
                return false;
            }
            if !head_only && writer.write_all(&pl.rewritten_body).await.is_err() {
                return false;
            }
            writer.flush().await.is_ok()
        }
        Err(_) => write_simple_response(writer, 502, "Bad Gateway", &[], keep_alive).await,
    }
}

async fn serve_segment(
    session: &Arc<SessionState>,
    pid: usize,
    seg_idx: usize,
    range: Option<&str>,
    head_only: bool,
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    keep_alive: bool,
) -> bool {
    on_client_segment_access(session, pid, seg_idx);

    if let Some(range_hdr) = range.filter(|r| !is_full_from_zero_range(r)) {
        // Fast path: if the complete segment is already cached in RAM, slice directly.
        let cached_opt = {
            let inner = session.inner.lock();
            inner.segments.get(&(pid, seg_idx)).and_then(|slot| {
                let g = slot.inner.lock();
                if matches!(g.status, SegmentStatus::Complete) {
                    Some((g.content_type.clone(), g.chunks.clone(), g.total_bytes))
                } else {
                    None
                }
            })
        };
        if let Some((ct, chunks, total)) = cached_opt {
            return write_cached_range(writer, &ct, &chunks, total, range_hdr, head_only, keep_alive)
                .await;
        }
        let upstream_url = {
            let inner = session.inner.lock();
            match inner.playlists.get(pid).map(|e| &e.status) {
                Some(PlaylistStatus::Ready(pl)) => pl.segment_urls.get(seg_idx).cloned(),
                _ => None,
            }
        };
        let Some(url) = upstream_url else {
            return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
        };
        return stream_upstream_range(session, &url, range_hdr, head_only, writer, keep_alive).await;
    }

    let Some(slot) = ensure_segment_fetch(session, pid, seg_idx, false) else {
        return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
    };

    // If this segment was already prefetched/completed, immediately start warming seg_idx + 1!
    let already_complete = matches!(slot.inner.lock().status, SegmentStatus::Complete);
    if already_complete {
        trigger_lookahead(session, pid, seg_idx);
    }

    stream_slot_to_client(session, &slot, head_only, writer, keep_alive).await
}

async fn serve_resource(
    session: &Arc<SessionState>,
    rid: usize,
    range: Option<&str>,
    head_only: bool,
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    keep_alive: bool,
) -> bool {
    if let Some(range_hdr) = range.filter(|r| !is_full_from_zero_range(r)) {
        let upstream_url = {
            let inner = session.inner.lock();
            inner.resources.get(rid).map(|r| r.upstream_url.clone())
        };
        let Some(url) = upstream_url else {
            return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
        };
        return stream_upstream_range(session, &url, range_hdr, head_only, writer, keep_alive).await;
    }

    let Some(slot) = ensure_resource_fetch(session, rid) else {
        return write_simple_response(writer, 404, "Not Found", &[], keep_alive).await;
    };
    stream_slot_to_client(session, &slot, head_only, writer, keep_alive).await
}

async fn stream_slot_to_client(
    session: &Arc<SessionState>,
    slot: &Arc<SegmentSlot>,
    head_only: bool,
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    keep_alive: bool,
) -> bool {
    // 1. Wait until upstream headers arrive (or fail).
    let (content_type, content_length) = loop {
        let notified = slot.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let state = {
            let g = slot.inner.lock();
            match &g.status {
                SegmentStatus::Pending => None,
                SegmentStatus::Streaming | SegmentStatus::Complete => {
                    Some(Ok((g.content_type.clone(), g.content_length)))
                }
                SegmentStatus::Failed(code, _) => Some(Err(*code)),
            }
        };

        if let Some(res) = state {
            match res {
                Ok(meta) => break meta,
                Err(code) => {
                    let http_code = if (400..=599).contains(&code) { code } else { 502 };
                    return write_simple_response(
                        writer,
                        http_code,
                        "Bad Gateway",
                        &[],
                        keep_alive,
                    )
                    .await;
                }
            }
        }

        tokio::select! {
            biased;
            () = session.cancel.cancelled() => return false,
            () = slot.cancel.cancelled() => return false,
            () = notified => {}
        }
    };

    let use_chunked = content_length.is_none() && !head_only;
    let conn_hdr = if keep_alive { "keep-alive" } else { "close" };
    let header = match content_length {
        Some(len) => format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nConnection: {conn_hdr}\r\n\r\n"
        ),
        None => format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nTransfer-Encoding: chunked\r\nAccept-Ranges: bytes\r\nConnection: {conn_hdr}\r\n\r\n"
        ),
    };
    if writer.write_all(header.as_bytes()).await.is_err() {
        return false;
    }
    if head_only {
        return writer.flush().await.is_ok();
    }

    // 2. Stream zero-copy Bytes chunks as they arrive.
    let mut cursor: usize = 0;
    loop {
        let notified = slot.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        enum Step {
            Chunk(Bytes),
            Done,
            Wait,
            Abort,
        }

        let step = {
            let g = slot.inner.lock();
            if let Some(chunk) = g.chunks.get(cursor) {
                Step::Chunk(chunk.clone())
            } else {
                match g.status {
                    SegmentStatus::Complete => Step::Done,
                    SegmentStatus::Pending | SegmentStatus::Streaming => Step::Wait,
                    SegmentStatus::Failed(_, _) => Step::Abort,
                }
            }
        };

        match step {
            Step::Chunk(bytes) => {
                cursor += 1;
                if use_chunked {
                    let prefix = format!("{:x}\r\n", bytes.len());
                    if writer.write_all(prefix.as_bytes()).await.is_err()
                        || writer.write_all(&bytes).await.is_err()
                        || writer.write_all(b"\r\n").await.is_err()
                    {
                        return false;
                    }
                } else if writer.write_all(&bytes).await.is_err() {
                    return false;
                }
            }
            Step::Done => {
                if use_chunked && writer.write_all(b"0\r\n\r\n").await.is_err() {
                    return false;
                }
                return writer.flush().await.is_ok();
            }
            Step::Wait => {
                tokio::select! {
                    biased;
                    () = session.cancel.cancelled() => return false,
                    () = slot.cancel.cancelled() => return false,
                    () = notified => {}
                }
            }
            Step::Abort => {
                // Close connection so client sees premature EOF and does not desync keep-alive.
                return false;
            }
        }
    }
}

async fn write_cached_range(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    content_type: &str,
    chunks: &[Bytes],
    total: usize,
    range_hdr: &str,
    head_only: bool,
    keep_alive: bool,
) -> bool {
    let Some((start, end)) = parse_byte_range(range_hdr, total) else {
        return write_simple_response(writer, 416, "Range Not Satisfiable", &[], keep_alive).await;
    };
    let slice_len = end - start + 1;
    let conn_hdr = if keep_alive { "keep-alive" } else { "close" };
    let header = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Type: {content_type}\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {slice_len}\r\nAccept-Ranges: bytes\r\nConnection: {conn_hdr}\r\n\r\n"
    );
    if writer.write_all(header.as_bytes()).await.is_err() {
        return false;
    }
    if head_only {
        return writer.flush().await.is_ok();
    }

    let mut pos: usize = 0;
    for chunk in chunks {
        let c_start = pos;
        let c_end = pos + chunk.len();
        pos = c_end;
        if c_end <= start {
            continue;
        }
        if c_start > end {
            break;
        }
        let lo = start.saturating_sub(c_start);
        let hi = (end + 1 - c_start).min(chunk.len());
        if writer.write_all(&chunk[lo..hi]).await.is_err() {
            return false;
        }
    }
    writer.flush().await.is_ok()
}

async fn stream_upstream_range(
    session: &Arc<SessionState>,
    url: &str,
    range_hdr: &str,
    head_only: bool,
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    keep_alive: bool,
) -> bool {
    let mut req = session
        .client
        .get(url)
        .header(reqwest::header::RANGE, range_hdr);
    if let Some(ref r) = session.referer {
        req = req.header(reqwest::header::REFERER, r.as_ref());
    }
    let resp = tokio::select! {
        biased;
        () = session.cancel.cancelled() => return false,
        r = req.send() => match r {
            Ok(resp) => resp,
            Err(_) => return write_simple_response(writer, 502, "Bad Gateway", &[], keep_alive).await,
        },
    };
    let status = resp.status();
    let code = status.as_u16();
    let reason = status.canonical_reason().unwrap_or("OK");
    let ct = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream");
    let content_range = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let content_length = resp.content_length();
    let use_chunked = content_length.is_none() && !head_only;
    let conn_hdr = if keep_alive { "keep-alive" } else { "close" };

    let mut hdr = format!("HTTP/1.1 {code} {reason}\r\nContent-Type: {ct}\r\nAccept-Ranges: bytes\r\n");
    if let Some(cr) = content_range {
        hdr.push_str("Content-Range: ");
        hdr.push_str(&cr);
        hdr.push_str("\r\n");
    }
    if let Some(len) = content_length {
        hdr.push_str(&format!("Content-Length: {len}\r\n"));
    } else if !head_only {
        hdr.push_str("Transfer-Encoding: chunked\r\n");
    }
    hdr.push_str(&format!("Connection: {conn_hdr}\r\n\r\n"));

    if writer.write_all(hdr.as_bytes()).await.is_err() {
        return false;
    }
    if head_only {
        return writer.flush().await.is_ok();
    }

    let mut resp = resp;
    loop {
        let chunk_res = tokio::select! {
            biased;
            () = session.cancel.cancelled() => return false,
            c = resp.chunk() => c,
        };
        match chunk_res {
            Ok(Some(chunk)) => {
                if chunk.is_empty() {
                    continue;
                }
                if use_chunked {
                    let prefix = format!("{:x}\r\n", chunk.len());
                    if writer.write_all(prefix.as_bytes()).await.is_err()
                        || writer.write_all(&chunk).await.is_err()
                        || writer.write_all(b"\r\n").await.is_err()
                    {
                        return false;
                    }
                } else if writer.write_all(&chunk).await.is_err() {
                    return false;
                }
            }
            Ok(None) => {
                if use_chunked && writer.write_all(b"0\r\n\r\n").await.is_err() {
                    return false;
                }
                return writer.flush().await.is_ok();
            }
            Err(_) => return false,
        }
    }
}

async fn write_simple_response(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    code: u16,
    reason: &str,
    body: &[u8],
    keep_alive: bool,
) -> bool {
    let conn_hdr = if keep_alive { "keep-alive" } else { "close" };
    let header = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Length: {}\r\nConnection: {conn_hdr}\r\n\r\n",
        body.len()
    );
    if writer.write_all(header.as_bytes()).await.is_err() {
        return false;
    }
    if !body.is_empty() && writer.write_all(body).await.is_err() {
        return false;
    }
    writer.flush().await.is_ok()
}

// --- HLS Playlist Parsing & Rewriting ---

fn rewrite_hls_playlist(
    raw: &str,
    base_url: &str,
    token: &str,
    pid: usize,
    https_only: bool,
    inner: &mut SessionInner,
) -> Result<CachedPlaylist, SmolStr> {
    let mut out = String::with_capacity(raw.len() + 512);
    let mut is_master = false;
    let mut has_endlist = false;
    let mut has_byterange = false;
    let mut pending_stream_bw: Option<u64> = None;
    let mut best_bw: u64 = 0;
    let mut best_variant_pid: Option<usize> = None;
    let mut pending_duration: f64 = 0.0;
    let mut segment_urls: Vec<Box<str>> = Vec::new();
    let mut segment_durations: Vec<f64> = Vec::new();
    let mut init_resource_ids: SmallVec<[usize; 2]> = SmallVec::new();

    for raw_line in raw.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
                is_master = true;
                pending_stream_bw = Some(parse_bandwidth_attr(rest).unwrap_or(0));
                out.push_str(line);
                out.push('\n');
                continue;
            }
            if line == "#EXT-X-ENDLIST" {
                has_endlist = true;
                out.push_str(line);
                out.push('\n');
                continue;
            }
            if line.starts_with("#EXT-X-BYTERANGE:") {
                has_byterange = true;
                out.push_str(line);
                out.push('\n');
                continue;
            }
            if let Some(rest) = line.strip_prefix("#EXTINF:") {
                let dur_part = rest.split(',').next().unwrap_or("0").trim();
                pending_duration = dur_part.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0);
                out.push_str(line);
                out.push('\n');
                continue;
            }
            if line.starts_with("#EXT-X-MAP:")
                || line.starts_with("#EXT-X-KEY:")
                || line.starts_with("#EXT-X-MEDIA:")
            {
                let is_media_tag = line.starts_with("#EXT-X-MEDIA:");
                let rewritten_tag = rewrite_quoted_uri_tag(
                    line,
                    base_url,
                    token,
                    https_only,
                    is_media_tag,
                    inner,
                    &mut init_resource_ids,
                )?;
                out.push_str(&rewritten_tag);
                out.push('\n');
                continue;
            }
            out.push_str(line);
            out.push('\n');
            continue;
        }

        // Non-comment URI line
        let resolved = resolve_relative_url(base_url, line);
        if https_only {
            validate_stream_url(&resolved).map_err(|e| SmolStr::from(e.to_string()))?;
        }

        if let Some(bw) = pending_stream_bw.take() {
            let child_pid = inner.playlists.len();
            inner.playlists.push(PlaylistEntry {
                upstream_url: resolved.into_boxed_str(),
                status: PlaylistStatus::Empty,
            });
            if best_variant_pid.is_none() || bw >= best_bw {
                best_bw = bw;
                best_variant_pid = Some(child_pid);
            }
            out.push_str(&format!("/s/{token}/p/{child_pid}.m3u8\n"));
        } else {
            let seg_idx = segment_urls.len();
            let ext = safe_segment_extension(&resolved);
            segment_urls.push(resolved.into_boxed_str());
            segment_durations.push(pending_duration);
            pending_duration = 0.0;
            out.push_str(&format!("/s/{token}/m/{pid}/{seg_idx}.{ext}\n"));
        }
    }

    Ok(CachedPlaylist {
        rewritten_body: Bytes::from(out.into_bytes()),
        is_master,
        has_endlist,
        has_byterange,
        best_variant_pid,
        segment_urls: segment_urls.into_boxed_slice(),
        segment_durations: segment_durations.into_boxed_slice(),
        init_resource_ids,
    })
}

fn rewrite_quoted_uri_tag(
    line: &str,
    base_url: &str,
    token: &str,
    https_only: bool,
    is_media_tag: bool,
    inner: &mut SessionInner,
    init_resource_ids: &mut SmallVec<[usize; 2]>,
) -> Result<String, SmolStr> {
    let Some(idx) = line.find("URI=\"") else {
        return Ok(line.to_owned());
    };
    let uri_start = idx + 5;
    let Some(rel_end) = line[uri_start..].find('"') else {
        return Ok(line.to_owned());
    };
    let uri_end = uri_start + rel_end;
    let raw_uri = &line[uri_start..uri_end];
    if raw_uri.is_empty() {
        return Ok(line.to_owned());
    }

    let resolved = resolve_relative_url(base_url, raw_uri);
    if https_only {
        validate_stream_url(&resolved).map_err(|e| SmolStr::from(e.to_string()))?;
    }

    let replacement = if is_media_tag && is_hls_playlist_url(&resolved) {
        let child_pid = inner.playlists.len();
        inner.playlists.push(PlaylistEntry {
            upstream_url: resolved.into_boxed_str(),
            status: PlaylistStatus::Empty,
        });
        format!("/s/{token}/p/{child_pid}.m3u8")
    } else {
        let rid = inner.resources.len();
        let ext = safe_segment_extension(&resolved);
        inner.resources.push(ResourceEntry {
            upstream_url: resolved.into_boxed_str(),
            slot: None,
        });
        if !is_media_tag && init_resource_ids.len() < 4 {
            init_resource_ids.push(rid);
        }
        format!("/s/{token}/r/{rid}.{ext}")
    };

    let mut out = String::with_capacity(line.len() + replacement.len());
    out.push_str(&line[..uri_start]);
    out.push_str(&replacement);
    out.push_str(&line[uri_end..]);
    Ok(out)
}

fn parse_bandwidth_attr(attrs: &str) -> Option<u64> {
    for part in attrs.split(',') {
        let trimmed = part.trim();
        if let Some(val) = trimmed.strip_prefix("BANDWIDTH=") {
            if let Ok(bw) = val.trim().parse::<u64>() {
                return Some(bw);
            }
        }
    }
    None
}

fn safe_segment_extension(url: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let lower = path.to_ascii_lowercase();
    for ext in ["m4s", "mp4", "m4a", "m4v", "aac", "vtt", "key", "ts"] {
        if lower.ends_with(&format!(".{ext}")) {
            return ext;
        }
    }
    "ts"
}

/// Computes the media segment index containing `resume_sec` from `#EXTINF` durations.
#[must_use]
pub fn resume_segment_index(durations: &[f64], resume_sec: u32) -> usize {
    if durations.is_empty() || resume_sec == 0 {
        return 0;
    }
    let target = f64::from(resume_sec);
    let mut acc = 0.0f64;
    for (idx, &dur) in durations.iter().enumerate() {
        let step = if dur > 0.0 { dur } else { 6.0 };
        if acc + step > target {
            return idx;
        }
        acc += step;
    }
    durations.len().saturating_sub(1)
}

fn is_full_from_zero_range(header: &str) -> bool {
    header.trim().eq_ignore_ascii_case("bytes=0-")
}

fn parse_byte_range(header: &str, total: usize) -> Option<(usize, usize)> {
    if total == 0 {
        return None;
    }
    let spec = header.trim().strip_prefix("bytes=")?.split(',').next()?.trim();
    let (start_s, end_s) = spec.split_once('-')?;
    if start_s.is_empty() {
        let suffix: usize = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: usize = start_s.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_s.is_empty() {
        total - 1
    } else {
        end_s.parse::<usize>().ok()?.min(total - 1)
    };
    (start <= end).then_some((start, end))
}

fn generate_session_token() -> SmolStr {
    let mut bytes = [0u8; 16];
    if getrandom::getrandom(&mut bytes).is_err() {
        let fallback = Instant::now().elapsed().as_nanos().to_le_bytes();
        bytes.copy_from_slice(&fallback);
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u8; 32];
    for (i, &b) in bytes.iter().enumerate() {
        out[i * 2] = HEX[(b >> 4) as usize];
        out[i * 2 + 1] = HEX[(b & 0x0f) as usize];
    }
    let text = std::str::from_utf8(&out).unwrap_or("00000000000000000000000000000000");
    SmolStr::from(text)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn detects_hls_playlist_urls_with_queries_and_colons() {
        assert!(is_hls_playlist_url(
            "https://p12.solodcdn.com/s/m/abc/720.mp4:hls:manifest.m3u8"
        ));
        assert!(is_hls_playlist_url(
            "https://cache.libria.fun/videos/1/1080.m3u8?countryIso=US"
        ));
        assert!(!is_hls_playlist_url("https://v.animethemes.moe/Frieren-OP1.webm"));
        assert!(!is_hls_playlist_url("https://cdn.example.com/video.mp4"));
        assert!(is_hls_playlist_url(
            "https://cdn.example.com/серия.M3U8#start"
        ));
        assert!(!is_hls_playlist_url(
            "https://cdn.example.com/video.mp4?next=a.m3u8"
        ));
        assert!(!is_hls_playlist_url("短"));
    }

    #[test]
    fn computes_resume_segment_index_accurately() {
        let durs = [6.0, 6.0, 6.0, 6.0, 6.0];
        assert_eq!(resume_segment_index(&durs, 0), 0);
        assert_eq!(resume_segment_index(&durs, 5), 0);
        assert_eq!(resume_segment_index(&durs, 6), 1);
        assert_eq!(resume_segment_index(&durs, 14), 2);
        assert_eq!(resume_segment_index(&durs, 999), 4);
    }

    #[test]
    fn rewrites_media_and_master_playlists_and_blocks_ssrf() {
        let mut inner = SessionInner {
            playlists: vec![PlaylistEntry {
                upstream_url: "https://cdn.example.com/ep1/manifest.m3u8".into(),
                status: PlaylistStatus::Empty,
            }],
            resources: Vec::new(),
            segments: HashMap::new(),
            active_media: None,
        };
        let media = "#EXTM3U\n\
            #EXT-X-VERSION:3\n\
            #EXT-X-MAP:URI=\"init.mp4\"\n\
            #EXTINF:6.0,\n\
            ./seg-1.ts\n\
            #EXTINF:6.0,\n\
            seg-2.ts\n\
            #EXT-X-ENDLIST\n";
        let pl = rewrite_hls_playlist(
            media,
            "https://cdn.example.com/ep1/manifest.m3u8",
            "tok123",
            0,
            true,
            &mut inner,
        )
        .expect("rewrite media");
        assert!(!pl.is_master);
        assert!(pl.has_endlist);
        assert_eq!(pl.segment_urls.len(), 2);
        assert_eq!(
            pl.segment_urls[0].as_ref(),
            "https://cdn.example.com/ep1/seg-1.ts"
        );
        assert_eq!(pl.init_resource_ids.len(), 1);
        let text = std::str::from_utf8(&pl.rewritten_body).unwrap();
        assert!(text.contains("#EXT-X-MAP:URI=\"/s/tok123/r/0.mp4\""));
        assert!(text.contains("/s/tok123/m/0/0.ts"));
        assert!(text.contains("/s/tok123/m/0/1.ts"));

        // SSRF check: loopback segment must be rejected when https_only=true.
        let evil = "#EXTM3U\n#EXTINF:6.0,\nhttps://127.0.0.1/secret.ts\n";
        assert!(rewrite_hls_playlist(
            evil,
            "https://cdn.example.com/ep1/manifest.m3u8",
            "tok123",
            0,
            true,
            &mut inner
        )
        .is_err());

        // Master playlist picks highest bandwidth variant.
        let master = "#EXTM3U\n\
            #EXT-X-STREAM-INF:BANDWIDTH=800000\n\
            480.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2500000\n\
            1080.m3u8\n";
        let mpl = rewrite_hls_playlist(
            master,
            "https://cdn.example.com/ep1/master.m3u8",
            "tok123",
            0,
            true,
            &mut inner,
        )
        .expect("rewrite master");
        assert!(mpl.is_master);
        let best = mpl.best_variant_pid.expect("best variant");
        assert_eq!(
            inner.playlists[best].upstream_url.as_ref(),
            "https://cdn.example.com/ep1/1080.m3u8"
        );
    }

    #[tokio::test]
    async fn proxy_warms_up_streams_segments_supports_range_and_cleans_up() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = upstream_listener.local_addr().unwrap().port();
        let m3u8_hits = Arc::new(AtomicUsize::new(0));
        let seg0_hits = Arc::new(AtomicUsize::new(0));
        let seg1_hits = Arc::new(AtomicUsize::new(0));

        let m_hits = Arc::clone(&m3u8_hits);
        let s0_hits = Arc::clone(&seg0_hits);
        let s1_hits = Arc::clone(&seg1_hits);
        let seg0_payload = vec![0xAAu8; 96 * 1024];
        let seg1_payload = vec![0xBBu8; 64 * 1024];
        let s0_clone = seg0_payload.clone();
        let s1_clone = seg1_payload.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = upstream_listener.accept().await else {
                    break;
                };
                let m_hits = Arc::clone(&m_hits);
                let s0_hits = Arc::clone(&s0_hits);
                let s1_hits = Arc::clone(&s1_hits);
                let s0 = s0_clone.clone();
                let s1 = s1_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = sock.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req.split_whitespace().nth(1).unwrap_or("/");
                    let (ct, body): (&str, Vec<u8>) = match path {
                        "/index.m3u8" => {
                            m_hits.fetch_add(1, Ordering::SeqCst);
                            (
                                "application/vnd.apple.mpegurl",
                                b"#EXTM3U\n#EXTINF:6.0,\nseg0.ts\n#EXTINF:6.0,\nseg1.ts\n#EXT-X-ENDLIST\n"
                                    .to_vec(),
                            )
                        }
                        "/seg0.ts" => {
                            s0_hits.fetch_add(1, Ordering::SeqCst);
                            ("video/mp2t", s0)
                        }
                        "/seg1.ts" => {
                            s1_hits.fetch_add(1, Ordering::SeqCst);
                            ("video/mp2t", s1)
                        }
                        _ => {
                            let _ = sock
                                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                                .await;
                            return;
                        }
                    };
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                });
            }
        });

        let rt = tokio::runtime::Handle::current();
        let proxy = HlsProxy::bind(&rt).expect("bind proxy");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let root_url = format!("http://127.0.0.1:{up_port}/index.m3u8");
        let session = proxy
            .start_session_raw(&rt, client.clone(), false, &root_url, Some("https://ref.test/"), 0)
            .expect("start session");

        // Give warmup a short moment to prefetch playlist + seg0 + lookahead seg1.
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(m3u8_hits.load(Ordering::SeqCst), 1);
        assert_eq!(seg0_hits.load(Ordering::SeqCst), 1);

        // Fetch rewritten playlist through local proxy (must hit cache -> still 1 upstream hit).
        let local_m3u8 = client
            .get(session.local_url())
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(m3u8_hits.load(Ordering::SeqCst), 1);
        let seg0_rel = local_m3u8
            .lines()
            .find(|l| l.starts_with("/s/"))
            .expect("rewritten seg0");
        let seg0_local = format!("http://127.0.0.1:{}{seg0_rel}", proxy.port());

        // `Range: bytes=0-` (sent by mpv stream_curl) must hit the streaming cache, not bypass it.
        let got_seg0 = client
            .get(&seg0_local)
            .header(reqwest::header::RANGE, "bytes=0-")
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(got_seg0.as_ref(), seg0_payload.as_slice());
        assert_eq!(seg0_hits.load(Ordering::SeqCst), 1);

        // Range request against cached segment returns 206 Partial Content with exact slice.
        let range_resp = client
            .get(&seg0_local)
            .header(reqwest::header::RANGE, "bytes=10-19")
            .send()
            .await
            .unwrap();
        assert_eq!(range_resp.status().as_u16(), 206);
        assert_eq!(range_resp.bytes().await.unwrap().len(), 10);

        // Lookahead should have prefetched seg1 automatically!
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(seg1_hits.load(Ordering::SeqCst), 1);

        let seg1_rel = local_m3u8
            .lines()
            .filter(|l| l.starts_with("/s/"))
            .nth(1)
            .expect("rewritten seg1");
        let seg1_local = format!("http://127.0.0.1:{}{seg1_rel}", proxy.port());
        let got_seg1 = client
            .get(&seg1_local)
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(got_seg1.as_ref(), seg1_payload.as_slice());

        // Invalid token returns 404.
        let bad_resp = client
            .get(format!("http://127.0.0.1:{}/s/wrongtoken/p/0.m3u8", proxy.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_resp.status().as_u16(), 404);

        // Dropping session invalidates its token immediately.
        let url_after_drop = session.local_url().to_owned();
        drop(session);
        let gone = client.get(&url_after_drop).send().await.unwrap();
        assert_eq!(gone.status().as_u16(), 404);
    }

    #[tokio::test]
    async fn proxy_resume_handoff_warms_probe_and_resume_segment_and_retries_503() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = upstream_listener.local_addr().unwrap().port();
        let seg0_hits = Arc::new(AtomicUsize::new(0));
        let seg2_hits = Arc::new(AtomicUsize::new(0));

        let s0_hits = Arc::clone(&seg0_hits);
        let s2_hits = Arc::clone(&seg2_hits);
        let seg0_payload = vec![0x11u8; 80 * 1024];
        let seg2_payload = vec![0x33u8; 40 * 1024];
        let s0_clone = seg0_payload.clone();
        let s2_clone = seg2_payload.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = upstream_listener.accept().await else {
                    break;
                };
                let s0_hits = Arc::clone(&s0_hits);
                let s2_hits = Arc::clone(&s2_hits);
                let s0 = s0_clone.clone();
                let s2 = s2_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = sock.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req.split_whitespace().nth(1).unwrap_or("/");
                    match path {
                        "/index.m3u8" => {
                            let body = b"#EXTM3U\n#EXTINF:6.0,\nseg0.ts\n#EXTINF:6.0,\nseg1.ts\n#EXTINF:6.0,\nseg2.ts\n#EXT-X-ENDLIST\n";
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = sock.write_all(hdr.as_bytes()).await;
                            let _ = sock.write_all(body).await;
                        }
                        "/seg0.ts" => {
                            s0_hits.fetch_add(1, Ordering::SeqCst);
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: video/mp2t\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                s0.len()
                            );
                            let _ = sock.write_all(hdr.as_bytes()).await;
                            let _ = sock.write_all(&s0).await;
                        }
                        "/seg2.ts" => {
                            // Fail first attempt with 503 to verify automatic upstream retry!
                            if s2_hits.fetch_add(1, Ordering::SeqCst) == 0 {
                                let _ = sock
                                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                    .await;
                                return;
                            }
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: video/mp2t\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                s2.len()
                            );
                            let _ = sock.write_all(hdr.as_bytes()).await;
                            let _ = sock.write_all(&s2).await;
                        }
                        _ => {
                            let _ = sock
                                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                .await;
                        }
                    }
                });
            }
        });

        let rt = tokio::runtime::Handle::current();
        let proxy = HlsProxy::bind(&rt).expect("bind proxy");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let root_url = format!("http://127.0.0.1:{up_port}/index.m3u8");
        // resume_sec = 14 -> seg_idx = 2 (each segment is 6s)
        let session = proxy
            .start_session_raw(&rt, client.clone(), false, &root_url, None, 14)
            .expect("start session");

        // Wait enough for seg0 (>=64 KiB) to trigger seg2 handoff + 150ms 503 retry.
        tokio::time::sleep(Duration::from_millis(350)).await;
        assert_eq!(seg0_hits.load(Ordering::SeqCst), 1);
        assert_eq!(seg2_hits.load(Ordering::SeqCst), 2);

        let m3u8 = client
            .get(session.local_url())
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let seg2_rel = m3u8
            .lines()
            .filter(|l| l.starts_with("/s/"))
            .nth(2)
            .expect("rewritten seg2");
        let got_seg2 = client
            .get(format!("http://127.0.0.1:{}{seg2_rel}", proxy.port()))
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(got_seg2.as_ref(), seg2_payload.as_slice());
        // Must be served from RAM cache (still only the 2 initial hits from 503+retry).
        assert_eq!(seg2_hits.load(Ordering::SeqCst), 2);
    }
}
