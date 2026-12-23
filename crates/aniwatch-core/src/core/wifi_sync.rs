use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aniwatch_net::wifi_sync::{
    aead_decrypt, aead_encrypt, ct_eq, decode_beacon, decode_state_bundle,
    decode_state_bundle_with_port, derive_pairing_key,
    detect_local_lan_ipv4, encode_beacon, encode_state_bundle,
    encode_state_bundle_with_port, format_device_id,
    generate_six_digit_pin, hmac_sha256, parse_peer_addr, random_bytes, recv_raw_msg,
    send_raw_msg, zeroize_bytes, AuthChallengeMsg, AuthConfirmMsg, DiscoveryBeacon,
    EncryptedChannel, EpisodeFetchRequest, EpisodeStreamHeader, PairChallengeMsg, PairProveMsg,
    PairResultMsg, SyncDownloadManifestItem, SyncPortableAppSettings, SyncSessionMode,
    SyncStateBundle, SyncTranslationItem, WireHello, CHUNK_TAG_DATA, CHUNK_TAG_END,
    CHUNK_TAG_ERROR, EPISODE_CHUNK_BYTES, WIFI_SYNC_DEFAULT_TCP_PORT,
    WIFI_SYNC_DISCOVERY_UDP_PORT, WIFI_SYNC_PROTOCOL_VERSION,
};
use aniwatch_net::NetError;
use aniwatch_store::{
    StoredMediaTranslation, StoredPlayerAdvancedPrefs, StoredPlayerExtraPrefs,
};
use aniwatch_types::{
    DownloadStatus, DownloadedEpisode, EpisodeNumber, MediaId, PortablePlayerPrefs, SafeImageUrl,
    WifiDevicePlatform, WifiDiscoveredPeer, WifiPairedPeer, WifiPairingSession, WifiPin,
    WifiSyncConfig, WifiSyncSnapshot, WifiSyncSummary, WifiTransferProgress,
};
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use smol_str::SmolStr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::CoreEvent;

use super::{now_unix_ms, AppCore, CoreHandle};

const PAIRING_WINDOW_MS: u64 = 5 * 60 * 1000;
const MAX_PAIR_ATTEMPTS: u8 = 5;
const PEER_TTL_MS: u64 = 20_000;
const AUTO_SYNC_DEBOUNCE: Duration = Duration::from_secs(3);
const BEACON_INTERVAL: Duration = Duration::from_secs(5);
const PERIODIC_SYNC_INTERVAL: Duration = Duration::from_secs(60);
const MIN_AUTO_SYNC_GAP_MS: u64 = 10_000;
const TOMBSTONE_RETENTION_MS: u64 = 90 * 24 * 60 * 60 * 1000;
const TRANSFER_EMIT_INTERVAL_MS: u64 = 250;
const TCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_INCOMING_CONNS: usize = 8;
const MAX_PARALLEL_PEER_SYNCS: usize = 3;

const fn backoff_delay_ms(failures: u8) -> u64 {
    match failures {
        0 => 0,
        1 => 60_000,
        2 => 120_000,
        3 => 300_000,
        _ => 600_000,
    }
}

#[derive(Clone)]
struct ActivePairing {
    // Allocation identity distinguishes successive windows even if a PIN repeats.
    pin: Arc<str>,
    expires_at_ms: u64,
    attempts: u8,
}

#[derive(Clone)]
struct DiscoveredEntry {
    device_id: SmolStr,
    device_name: SmolStr,
    addr: SmolStr,
    port: u16,
    platform: WifiDevicePlatform,
    pairing_open: bool,
    downloads_count: u32,
    last_seen_ms: u64,
}

impl DiscoveredEntry {
    fn same_visible_state(&self, other: &DiscoveryBeacon, addr: &str) -> bool {
        self.device_name == other.device_name
            && self.addr.as_str() == addr
            && self.port == other.tcp_port
            && self.platform == other.platform
            && self.pairing_open == other.pairing_open
            && self.downloads_count == other.downloads_count
    }
}

#[derive(Default)]
struct PeerBackoff {
    failures: u8,
    retry_after_ms: u64,
}

struct RuntimeState {
    device_id: [u8; 16],
    device_id_hex: SmolStr,
    config: WifiSyncConfig,
    tcp_port: u16,
    local_ip: Option<SmolStr>,
    pairing: Option<ActivePairing>,
    discovered: HashMap<SmolStr, DiscoveredEntry>,
    in_flight_peers: HashSet<SmolStr>,
    last_auto_sync_ms: HashMap<SmolStr, u64>,
    peer_backoff: HashMap<SmolStr, PeerBackoff>,
    transfer: Option<WifiTransferProgress>,
    last_summary: Option<WifiSyncSummary>,
    last_error: Option<SmolStr>,
}

impl RuntimeState {
    fn confirm_pairing(&mut self, pin: &Arc<str>, valid: bool) -> Result<(), &'static str> {
        let active = self.pairing.as_mut()
            .filter(|p| Arc::ptr_eq(&p.pin, pin) && now_unix_ms() < p.expires_at_ms)
            .ok_or("Сопряжение завершено")?;
        if valid {
            self.pairing = None;
            return Ok(());
        }
        active.attempts = active.attempts.saturating_add(1);
        if active.attempts >= MAX_PAIR_ATTEMPTS {
            self.pairing = None;
            return Err("Превышено число попыток — PIN сброшен");
        }
        Err("Неверный PIN-код")
    }
}

pub(crate) struct WifiSyncRuntime {
    shutdown: CancellationToken,
    scan_notify: Arc<Notify>,
    state: Arc<Mutex<RuntimeState>>,
}

impl Drop for WifiSyncRuntime {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

impl AppCore {
    pub(super) fn notify_wifi_local_change(&self) {
        self.wifi_local_change.notify_one();
    }
}

impl CoreHandle {
    /// Returns an immutable UI snapshot of the Wi-Fi sync engine.
    pub fn get_wifi_sync_snapshot(&self) -> WifiSyncSnapshot {
        let paired_rows = self.0.db.list_wifi_paired_devices().unwrap_or_default();
        let now_ms = now_unix_ms();

        let runtime_guard = self.0.wifi_sync.lock();
        let Some(rt) = runtime_guard.as_ref() else {
            let config = self.0.db.get_wifi_sync_config().unwrap_or_default();
            let device_id = self
                .0
                .db
                .get_or_create_wifi_device_id()
                .map(|id| format_device_id(&id))
                .unwrap_or_default();
            let paired_peers = paired_rows
                .into_iter()
                .map(|p| WifiPairedPeer {
                    device_id: p.device_id,
                    device_name: p.device_name,
                    last_addr: p.last_addr,
                    last_synced_at_ms: p.last_synced_at_ms,
                    paired_at_ms: p.paired_at_ms,
                    online: false,
                    remote_downloads_count: 0,
                })
                .collect::<Vec<_>>()
                .into_boxed_slice();
            return WifiSyncSnapshot {
                config,
                running: false,
                device_id,
                // Avoid creating UDP probe sockets when Wi-Fi sync is disabled.
                local_ip: None,
                listen_port: WIFI_SYNC_DEFAULT_TCP_PORT,
                pairing: None,
                discovered_peers: Box::new([]),
                paired_peers,
                syncing: false,
                transfer: None,
                last_summary: None,
                last_error: None,
            };
        };

        let mut st = rt.state.lock();
        if st
            .pairing
            .as_ref()
            .is_some_and(|p| now_ms >= p.expires_at_ms)
        {
            st.pairing = None;
        }
        st.discovered
            .retain(|_, e| now_ms.saturating_sub(e.last_seen_ms) <= PEER_TTL_MS);

        let paired_ids: HashSet<&str> = paired_rows.iter().map(|p| p.device_id.as_str()).collect();
        let mut discovered_peers: Vec<WifiDiscoveredPeer> = st
            .discovered
            .values()
            .map(|e| WifiDiscoveredPeer {
                device_id: e.device_id.clone(),
                device_name: e.device_name.clone(),
                addr: e.addr.clone(),
                port: e.port,
                platform: e.platform,
                pairing_open: e.pairing_open,
                paired: paired_ids.contains(e.device_id.as_str()),
                last_seen_ms: e.last_seen_ms,
            })
            .collect();
        discovered_peers.sort_by(|a, b| a.device_name.cmp(&b.device_name));

        let paired_peers: Vec<WifiPairedPeer> = paired_rows
            .into_iter()
            .map(|p| {
                let disc = st.discovered.get(&p.device_id);
                WifiPairedPeer {
                    device_id: p.device_id,
                    device_name: p.device_name,
                    last_addr: disc
                        .map(|d| SmolStr::from(format!("{}:{}", d.addr, d.port)))
                        .or(p.last_addr),
                    last_synced_at_ms: p.last_synced_at_ms,
                    paired_at_ms: p.paired_at_ms,
                    online: disc.is_some(),
                    remote_downloads_count: disc.map_or(0, |d| d.downloads_count),
                }
            })
            .collect();

        let pairing = st.pairing.as_ref().map(|p| WifiPairingSession {
            pin: SmolStr::from(p.pin.as_ref()),
            expires_at_ms: p.expires_at_ms,
            local_addr: st
                .local_ip
                .clone()
                .unwrap_or_else(|| SmolStr::new_static("127.0.0.1")),
            port: st.tcp_port,
        });

        WifiSyncSnapshot {
            config: st.config.clone(),
            running: true,
            device_id: st.device_id_hex.clone(),
            local_ip: st.local_ip.clone(),
            listen_port: st.tcp_port,
            pairing,
            discovered_peers: discovered_peers.into_boxed_slice(),
            paired_peers: paired_peers.into_boxed_slice(),
            syncing: !st.in_flight_peers.is_empty(),
            transfer: st.transfer.clone(),
            last_summary: st.last_summary.clone(),
            last_error: st.last_error.clone(),
        }
    }

    pub(super) fn emit_wifi_snapshot(&self) {
        let snap = self.get_wifi_sync_snapshot();
        self.0
            .emit(CoreEvent::WifiSyncStatusChanged(Arc::new(snap)));
    }

    /// Reads portable player preferences (merged view of `extra_prefs` and `adv_prefs`).
    pub fn get_portable_player_prefs(&self) -> Result<PortablePlayerPrefs, CoreError> {
        let extra = self.0.db.get_player_extra_prefs()?;
        let adv = self.0.db.get_player_advanced_prefs()?;
        Ok(PortablePlayerPrefs {
            auto_skip_ending: extra.auto_skip_ending,
            auto_next_on_ending: extra.auto_next_on_ending,
            hud_auto_hide_ms: extra.hud_auto_hide_ms,
            preferred_audio_lang: extra.preferred_audio_lang,
            preferred_sub_lang: extra.preferred_sub_lang,
            sub_scale_pct: adv.sub_scale_pct,
            sub_pos: adv.sub_pos,
            sub_delay_ms: adv.sub_delay_ms,
            audio_normalize: adv.audio_normalize,
            remember_volume: adv.remember_volume,
            remember_speed: adv.remember_speed,
            source_priority: adv.source_priority,
            auto_fallback_source: adv.auto_fallback_source,
            airing_notifications: adv.airing_notifications,
            hide_fillers_default: adv.hide_fillers_default,
        })
    }

    /// Persists portable player preferences into `player_extra_prefs` and `player_advanced_prefs`.
    pub fn save_portable_player_prefs(
        &self,
        prefs: &PortablePlayerPrefs,
    ) -> Result<(), CoreError> {
        let now_ms = now_unix_ms();
        self.apply_portable_player_prefs_internal(prefs, now_ms)?;
        self.0.notify_wifi_local_change();
        Ok(())
    }

    fn apply_portable_player_prefs_internal(
        &self,
        prefs: &PortablePlayerPrefs,
        ts_ms: u64,
    ) -> Result<(), CoreError> {
        let existing_adv = self.0.db.get_player_advanced_prefs()?;
        let extra = StoredPlayerExtraPrefs {
            auto_skip_ending: prefs.auto_skip_ending,
            hud_auto_hide_ms: prefs.hud_auto_hide_ms,
            preferred_audio_lang: prefs.preferred_audio_lang.clone(),
            preferred_sub_lang: prefs.preferred_sub_lang.clone(),
            auto_next_on_ending: prefs.auto_next_on_ending,
        };
        let adv = StoredPlayerAdvancedPrefs {
            sub_scale_pct: prefs.sub_scale_pct,
            sub_pos: prefs.sub_pos,
            sub_delay_ms: prefs.sub_delay_ms,
            audio_normalize: prefs.audio_normalize,
            remember_volume: prefs.remember_volume,
            remember_speed: prefs.remember_speed,
            source_priority: prefs.source_priority.min(1),
            auto_fallback_source: prefs.auto_fallback_source,
            discord_rpc_enabled: existing_adv.discord_rpc_enabled,
            discord_rpc_hide_adult: existing_adv.discord_rpc_hide_adult,
            airing_notifications: prefs.airing_notifications,
            hide_fillers_default: prefs.hide_fillers_default,
        };
        self.0.db.set_player_extra_prefs(&extra, ts_ms)?;
        self.0.db.set_player_advanced_prefs(&adv, ts_ms)?;
        Ok(())
    }

    /// Starts the Wi-Fi sync TCP/UDP listeners if enabled in config.
    pub fn start_wifi_sync(&self) -> Result<(), CoreError> {
        let cfg = self.0.db.get_wifi_sync_config()?;
        if !cfg.enabled {
            self.stop_wifi_sync();
            self.emit_wifi_snapshot();
            return Ok(());
        }
        self.start_wifi_sync_with_ports(
            WIFI_SYNC_DEFAULT_TCP_PORT,
            WIFI_SYNC_DISCOVERY_UDP_PORT,
            true,
        )
    }

    /// Starts Wi-Fi sync on explicit ports (used by integration tests with ephemeral ports `0`).
    #[doc(hidden)]
    pub fn start_wifi_sync_with_ports(
        &self,
        tcp_port: u16,
        udp_port: u16,
        enable_discovery: bool,
    ) -> Result<(), CoreError> {
        if self.0.wifi_sync.lock().is_some() {
            self.emit_wifi_snapshot();
            return Ok(());
        }
        let Some(rt_handle) = self.0.runtime_handle() else {
            return Ok(());
        };

        let config = self.0.db.get_wifi_sync_config()?;
        let device_id = self.0.db.get_or_create_wifi_device_id()?;
        let device_id_hex = format_device_id(&device_id);

        let _guard = rt_handle.enter();
        let bind_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, tcp_port));
        let std_listener = std::net::TcpListener::bind(bind_addr).or_else(|_| {
            std::net::TcpListener::bind(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)))
        })?;
        std_listener.set_nonblocking(true)?;
        let actual_tcp_port = std_listener.local_addr()?.port();
        let listener = TcpListener::from_std(std_listener)?;

        let local_ip = detect_local_lan_ipv4().map(|ip| SmolStr::from(ip.to_string()));
        let shutdown = CancellationToken::new();
        let scan_notify = Arc::new(Notify::new());
        let state = Arc::new(Mutex::new(RuntimeState {
            device_id,
            device_id_hex,
            config,
            tcp_port: actual_tcp_port,
            local_ip,
            pairing: None,
            discovered: HashMap::new(),
            in_flight_peers: HashSet::new(),
            last_auto_sync_ms: HashMap::new(),
            peer_backoff: HashMap::new(),
            transfer: None,
            last_summary: None,
            last_error: None,
        }));

        {
            let mut slot = self.0.wifi_sync.lock();
            *slot = Some(WifiSyncRuntime {
                shutdown: shutdown.clone(),
                scan_notify: Arc::clone(&scan_notify),
                state: Arc::clone(&state),
            });
        }

        // Prune old tombstones once on startup in background.
        let db_prune = Arc::clone(&self.0.db);
        rt_handle.spawn_blocking(move || {
            let cutoff = now_unix_ms().saturating_sub(TOMBSTONE_RETENTION_MS);
            let _ = db_prune.prune_old_tombstones(cutoff);
        });

        // 1. Spawn TCP accept loop with bounded incoming connection semaphore.
        let accept_core = self.clone();
        let accept_shutdown = shutdown.clone();
        let conn_sem = Arc::new(Semaphore::new(MAX_INCOMING_CONNS));
        rt_handle.spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    () = accept_shutdown.cancelled() => break,
                    res = listener.accept() => {
                        let Ok((stream, peer_addr)) = res else {
                            continue;
                        };
                        let Ok(permit) = Arc::clone(&conn_sem).try_acquire_owned() else {
                            tracing::debug!(%peer_addr, "dropping incoming wifi sync connection: limit reached");
                            continue;
                        };
                        let _ = stream.set_nodelay(true);
                        let conn_core = accept_core.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            if let Err(err) = conn_core.handle_incoming_conn(stream, peer_addr).await {
                                tracing::debug!(%peer_addr, %err, "incoming wifi sync connection closed");
                            }
                        });
                    }
                }
            }
        });

        // 2. Spawn UDP discovery loop (optional for isolated tests).
        if enable_discovery {
            let disc_core = self.clone();
            let disc_shutdown = shutdown.clone();
            let disc_scan = Arc::clone(&scan_notify);
            rt_handle.spawn(async move {
                disc_core
                    .run_udp_discovery_loop(udp_port, disc_shutdown, disc_scan)
                    .await;
            });
        }

        // 3. Spawn background auto-sync loop.
        let auto_core = self.clone();
        let auto_shutdown = shutdown;
        rt_handle.spawn(async move {
            auto_core.run_auto_sync_loop(auto_shutdown).await;
        });

        self.emit_wifi_snapshot();
        Ok(())
    }

    pub fn stop_wifi_sync(&self) {
        let prev = self.0.wifi_sync.lock().take();
        drop(prev); // Drops runtime and cancels CancellationToken.
    }

    /// Updates persisted Wi-Fi sync configuration and starts/stops the runtime accordingly.
    pub fn update_wifi_sync_config(&self, mut config: WifiSyncConfig) -> Result<(), CoreError> {
        let trimmed = config.device_name.trim();
        if trimmed.is_empty() {
            config.device_name = WifiSyncConfig::default().device_name;
        } else {
            config.device_name = SmolStr::from(trimmed.chars().take(48).collect::<String>());
        }
        self.0.db.set_wifi_sync_config(&config, now_unix_ms())?;
        if config.enabled {
            if let Some(rt) = self.0.wifi_sync.lock().as_ref() {
                rt.state.lock().config = config.clone();
            }
            self.start_wifi_sync()?;
            self.scan_wifi_peers();
        } else {
            self.stop_wifi_sync();
            self.emit_wifi_snapshot();
        }
        Ok(())
    }

    /// Opens a 5-minute pairing window with a fresh CSPRNG 6-digit PIN.
    pub fn start_wifi_pairing(&self) -> Result<WifiPairingSession, CoreError> {
        let mut cfg = self.0.db.get_wifi_sync_config()?;
        if !cfg.enabled {
            cfg.enabled = true;
            self.0.db.set_wifi_sync_config(&cfg, now_unix_ms())?;
            self.start_wifi_sync()?;
        } else if self.0.wifi_sync.lock().is_none() {
            self.start_wifi_sync()?;
        }

        let pin = generate_six_digit_pin()?;
        let expires_at_ms = now_unix_ms().saturating_add(PAIRING_WINDOW_MS);
        let session = {
            let guard = self.0.wifi_sync.lock();
            let Some(rt) = guard.as_ref() else {
                return Err(CoreError::Net(NetError::Transport(SmolStr::new_static(
                    "Wi-Fi sync runtime not started",
                ))));
            };
            let mut st = rt.state.lock();
            st.config = cfg;
            st.local_ip = detect_local_lan_ipv4().map(|ip| SmolStr::from(ip.to_string()));
            st.last_error = None;
            st.pairing = Some(ActivePairing {
                pin: Arc::from(pin.as_str()),
                expires_at_ms,
                attempts: 0,
            });
            rt.scan_notify.notify_one();
            WifiPairingSession {
                pin,
                expires_at_ms,
                local_addr: st
                    .local_ip
                    .clone()
                    .unwrap_or_else(|| SmolStr::new_static("127.0.0.1")),
                port: st.tcp_port,
            }
        };
        self.emit_wifi_snapshot();
        Ok(session)
    }

    pub fn stop_wifi_pairing(&self) {
        if let Some(rt) = self.0.wifi_sync.lock().as_ref() {
            rt.state.lock().pairing = None;
        }
        self.emit_wifi_snapshot();
    }

    pub fn scan_wifi_peers(&self) {
        if let Some(rt) = self.0.wifi_sync.lock().as_ref() {
            rt.state.lock().peer_backoff.clear();
            rt.scan_notify.notify_one();
        }
    }

    pub fn unpair_wifi_peer(&self, device_id: &str) -> Result<bool, CoreError> {
        let deleted = self.0.db.delete_wifi_paired_device(device_id)?;
        if let Some(rt) = self.0.wifi_sync.lock().as_ref() {
            let mut st = rt.state.lock();
            st.last_auto_sync_ms.remove(device_id);
            st.peer_backoff.remove(device_id);
        }
        self.emit_wifi_snapshot();
        Ok(deleted)
    }

    fn cached_identity(&self) -> Option<([u8; 16], WifiSyncConfig)> {
        let guard = self.0.wifi_sync.lock();
        let rt = guard.as_ref()?;
        let st = rt.state.lock();
        Some((st.device_id, st.config.clone()))
    }

    /// Connects to a peer at `addr`, verifies the 6-digit PIN, stores the shared secret,
    /// and immediately runs an initial state sync.
    pub async fn pair_wifi_peer(
        &self,
        addr: &str,
        pin_raw: &str,
    ) -> Result<WifiSyncSummary, CoreError> {
        let pin = WifiPin::try_from(pin_raw)?;
        let sock_addr = parse_peer_addr(addr)?;

        let (my_id, cfg) = match self.cached_identity() {
            Some(pair) => pair,
            None => {
                let db = Arc::clone(&self.0.db);
                tokio::task::spawn_blocking(move || {
                    Ok::<_, aniwatch_store::StoreError>((
                        db.get_or_create_wifi_device_id()?,
                        db.get_wifi_sync_config()?,
                    ))
                })
                .await??
            }
        };
        let client_nonce = random_bytes::<16>()?;

        let mut stream = tokio::time::timeout(TCP_CONNECT_TIMEOUT, TcpStream::connect(sock_addr))
            .await
            .map_err(|_| NetError::Transport(SmolStr::new_static("connection timed out")))?
            .map_err(|e| NetError::Transport(SmolStr::from(format!("connect failed: {e}"))))?;
        let _ = stream.set_nodelay(true);

        send_raw_msg(
            &mut stream,
            &WireHello::PairInit {
                version: WIFI_SYNC_PROTOCOL_VERSION,
                client_device_id: my_id,
                client_name: cfg.device_name.clone(),
                client_nonce,
            },
        )
        .await?;

        let challenge: PairChallengeMsg = recv_raw_msg(&mut stream).await?;
        // Run 20k-round SHA-256 KDF on blocking thread pool.
        let pin_str = pin.as_str().to_owned();
        let server_nonce = challenge.server_nonce;
        let mut pair_key = tokio::task::spawn_blocking(move || {
            derive_pairing_key(&pin_str, &client_nonce, &server_nonce)
        })
        .await?;
        let client_proof = hmac_sha256(&pair_key, b"client-pair-proof");

        if let Err(err) = send_raw_msg(&mut stream, &PairProveMsg { client_proof }).await {
            zeroize_bytes(&mut pair_key);
            return Err(err.into());
        }
        let result: PairResultMsg = match recv_raw_msg(&mut stream).await {
            Ok(r) => r,
            Err(err) => {
                zeroize_bytes(&mut pair_key);
                return Err(err.into());
            }
        };

        let (peer_device_id, peer_name) = match result {
            PairResultMsg::Complete {
                server_proof,
                encrypted_secret,
            } => {
                let expected_server = hmac_sha256(&pair_key, b"server-pair-proof");
                if !ct_eq(&server_proof, &expected_server) {
                    zeroize_bytes(&mut pair_key);
                    return Err(CoreError::Net(NetError::Decode(SmolStr::new_static(
                        "server pairing verification failed",
                    ))));
                }
                let secret_res = aead_decrypt(&pair_key, &encrypted_secret);
                zeroize_bytes(&mut pair_key);
                let mut secret_vec = secret_res?;
                if secret_vec.len() != 32 {
                    zeroize_bytes(&mut secret_vec);
                    return Err(CoreError::Net(NetError::Decode(SmolStr::new_static(
                        "invalid shared secret length",
                    ))));
                }
                let mut secret = [0u8; 32];
                secret.copy_from_slice(&secret_vec);
                zeroize_bytes(&mut secret_vec);

                let peer_id = format_device_id(&challenge.server_device_id);
                let peer_addr_str = sock_addr.to_string();
                let db = Arc::clone(&self.0.db);
                let peer_id_clone = peer_id.clone();
                let peer_name_clone = challenge.server_name.clone();
                let now_ms = now_unix_ms();
                tokio::task::spawn_blocking(move || {
                    let res = db.upsert_wifi_paired_device(
                        peer_id_clone.as_str(),
                        peer_name_clone.as_str(),
                        &secret,
                        Some(peer_addr_str.as_str()),
                        now_ms,
                    );
                    zeroize_bytes(&mut secret);
                    res
                })
                .await??;
                (peer_id, challenge.server_name)
            }
            PairResultMsg::Rejected(reason) => {
                zeroize_bytes(&mut pair_key);
                self.set_wifi_error(Some(reason.clone()));
                return Err(CoreError::Net(NetError::Decode(reason)));
            }
        };

        self.set_wifi_error(None);
        self.emit_wifi_snapshot();

        let include_downloads = cfg.sync_downloads;
        self.sync_wifi_peer_at(
            peer_device_id.as_str(),
            peer_name.as_str(),
            sock_addr,
            include_downloads,
        )
        .await
    }

    /// Syncs state (and optionally missing downloaded episodes) with one paired peer.
    pub async fn sync_wifi_peer(
        &self,
        device_id: &str,
        include_downloads: bool,
    ) -> Result<WifiSyncSummary, CoreError> {
        let db = Arc::clone(&self.0.db);
        let id_owned = device_id.to_owned();
        let peer_opt = tokio::task::spawn_blocking(move || db.get_wifi_paired_device(&id_owned))
            .await??;
        let Some(peer) = peer_opt else {
            return Err(CoreError::Net(NetError::Decode(SmolStr::new_static(
                "paired device not found",
            ))));
        };

        let disc_addr = self.0.wifi_sync.lock().as_ref().and_then(|rt| {
            rt.state
                .lock()
                .discovered
                .get(device_id)
                .map(|d| format!("{}:{}", d.addr, d.port))
        });
        let addr_str = disc_addr
            .or_else(|| peer.last_addr.map(|a| a.to_string()))
            .ok_or_else(|| {
                CoreError::Net(NetError::Transport(SmolStr::new_static(
                    "peer address unknown",
                )))
            })?;
        let sock_addr = parse_peer_addr(&addr_str)?;
        self.sync_wifi_peer_at(
            device_id,
            peer.device_name.as_str(),
            sock_addr,
            include_downloads,
        )
        .await
    }

    /// Syncs with all currently paired peers in parallel (bounded to 3 concurrent peers).
    pub async fn sync_all_wifi_peers(&self, include_downloads: bool) -> u32 {
        let db = Arc::clone(&self.0.db);
        let peers = tokio::task::spawn_blocking(move || db.list_wifi_paired_devices())
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        if peers.is_empty() {
            return 0;
        }

        let now_ms = now_unix_ms();
        let eligible: Vec<SmolStr> = {
            let guard = self.0.wifi_sync.lock();
            if let Some(rt) = guard.as_ref() {
                let st = rt.state.lock();
                peers
                    .into_iter()
                    .filter(|p| {
                        let backoff_ok = st
                            .peer_backoff
                            .get(&p.device_id)
                            .is_none_or(|b| now_ms >= b.retry_after_ms);
                        backoff_ok && !st.in_flight_peers.contains(&p.device_id)
                    })
                    .map(|p| p.device_id)
                    .collect()
            } else {
                peers.into_iter().map(|p| p.device_id).collect()
            }
        };
        if eligible.is_empty() {
            return 0;
        }

        let sem = Arc::new(Semaphore::new(MAX_PARALLEL_PEER_SYNCS));
        let mut set = JoinSet::new();
        for peer_id in eligible {
            let core = self.clone();
            let permit_sem = Arc::clone(&sem);
            set.spawn(async move {
                let Ok(_permit) = permit_sem.acquire_owned().await else {
                    return false;
                };
                core.sync_wifi_peer(peer_id.as_str(), include_downloads)
                    .await
                    .is_ok()
            });
        }
        let mut ok_count = 0u32;
        while let Some(res) = set.join_next().await {
            if matches!(res, Ok(true)) {
                ok_count = ok_count.saturating_add(1);
            }
        }
        ok_count
    }

    async fn sync_wifi_peer_at(
        &self,
        peer_device_id: &str,
        fallback_name: &str,
        sock_addr: SocketAddr,
        include_downloads: bool,
    ) -> Result<WifiSyncSummary, CoreError> {
        // Deduplicate concurrent sync attempts for the same peer.
        {
            if let Some(rt) = self.0.wifi_sync.lock().as_ref() {
                let mut st = rt.state.lock();
                if !st.in_flight_peers.insert(SmolStr::from(peer_device_id)) {
                    return Err(CoreError::Net(NetError::Transport(SmolStr::new_static(
                        "sync already in progress",
                    ))));
                }
                st.last_error = None;
            }
        }
        self.emit_wifi_snapshot();

        let res = self
            .sync_wifi_peer_inner(peer_device_id, fallback_name, sock_addr, include_downloads)
            .await;

        {
            if let Some(rt) = self.0.wifi_sync.lock().as_ref() {
                let mut st = rt.state.lock();
                st.in_flight_peers.remove(peer_device_id);
                st.transfer = None;
                match &res {
                    Ok(summary) => {
                        st.last_summary = Some(summary.clone());
                        st.last_error = None;
                        st.last_auto_sync_ms
                            .insert(SmolStr::from(peer_device_id), summary.synced_at_ms);
                        st.peer_backoff.remove(peer_device_id);
                    }
                    Err(err) => {
                        let entry = st
                            .peer_backoff
                            .entry(SmolStr::from(peer_device_id))
                            .or_default();
                        entry.failures = entry.failures.saturating_add(1);
                        entry.retry_after_ms =
                            now_unix_ms().saturating_add(backoff_delay_ms(entry.failures));
                        st.last_error = Some(SmolStr::from(err.to_string()));
                    }
                }
            }
        }
        self.emit_wifi_snapshot();
        if let Ok(ref summary) = res {
            self.0
                .emit(CoreEvent::WifiSyncCompleted(Box::new(summary.clone())));
        }
        res
    }

    async fn sync_wifi_peer_inner(
        &self,
        peer_device_id: &str,
        fallback_name: &str,
        sock_addr: SocketAddr,
        include_downloads: bool,
    ) -> Result<WifiSyncSummary, CoreError> {
        let db = Arc::clone(&self.0.db);
        let id_owned = peer_device_id.to_owned();
        let (peer_meta, secret_opt, my_id) = tokio::task::spawn_blocking(move || {
            Ok::<_, aniwatch_store::StoreError>((
                db.get_wifi_paired_device(&id_owned)?,
                db.load_wifi_paired_secret(&id_owned)?,
                db.get_or_create_wifi_device_id()?,
            ))
        })
        .await??;

        let Some((_stored_name, mut shared_secret)) = secret_opt else {
            return Err(CoreError::Net(NetError::Decode(SmolStr::new_static(
                "missing shared secret for peer",
            ))));
        };
        let peer_last_synced_at_ms = peer_meta
            .and_then(|p| p.last_synced_at_ms)
            .unwrap_or(0);

        let channel_res = open_authenticated_channel(
            sock_addr,
            my_id,
            &shared_secret,
            SyncSessionMode::StateExchange,
        )
        .await;
        let (mut ch, remote_name) = match channel_res {
            Ok(pair) => pair,
            Err(err) => {
                zeroize_bytes(&mut shared_secret);
                return Err(err);
            }
        };
        let peer_name = if remote_name.is_empty() {
            SmolStr::from(fallback_name)
        } else {
            remote_name
        };

        let (encoded_local, pushed_count) = {
            let this = self.clone();
            tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, u32), CoreError> {
                let local_bundle = this.build_sync_state_bundle()?;
                let pushed = u32::try_from(local_bundle.collection.len()).unwrap_or(u32::MAX);
                let port = this.0.wifi_sync.lock().as_ref()
                    .and_then(|rt| NonZeroU16::new(rt.state.lock().tcp_port));
                let encoded = encode_state_bundle_with_port(&local_bundle, port)?;
                Ok((encoded, pushed))
            })
            .await??
        };
        if let Err(err) = ch.send_frame(&encoded_local).await {
            zeroize_bytes(&mut shared_secret);
            return Err(err.into());
        }
        drop(encoded_local);

        let remote_bundle = {
            let remote_bytes = match ch.recv_frame_borrowed().await {
                Ok(b) => b.to_vec(),
                Err(err) => {
                    zeroize_bytes(&mut shared_secret);
                    return Err(err.into());
                }
            };
            tokio::task::spawn_blocking(move || decode_state_bundle(&remote_bytes)).await??
        };
        drop(ch);

        let remote_manifest = if include_downloads {
            remote_bundle.downloads_manifest.clone()
        } else {
            Vec::new()
        };

        let (
            collection_imported,
            history_imported,
            tags_merged,
            translations_merged,
            settings_updated,
        ) = {
            let this = self.clone();
            tokio::task::spawn_blocking(move || {
                this.apply_sync_state_bundle(&remote_bundle, peer_last_synced_at_ms)
            })
            .await??
        };

        let mut downloads_transferred = 0u32;
        if include_downloads && !remote_manifest.is_empty() {
            let res = self
                .pull_missing_downloads_from_peer(
                    sock_addr,
                    my_id,
                    &shared_secret,
                    peer_name.as_str(),
                    &remote_manifest,
                )
                .await;
            zeroize_bytes(&mut shared_secret);
            downloads_transferred = res?;
        } else {
            zeroize_bytes(&mut shared_secret);
        }

        let synced_at_ms = now_unix_ms();
        let addr_str = sock_addr.to_string();
        let db = Arc::clone(&self.0.db);
        let peer_id_s = peer_device_id.to_owned();
        let peer_name_s = peer_name.to_string();
        tokio::task::spawn_blocking(move || {
            db.update_wifi_peer_sync_meta(
                &peer_id_s,
                Some(&peer_name_s),
                Some(&addr_str),
                synced_at_ms,
            )
        })
        .await??;

        Ok(WifiSyncSummary {
            peer_device_id: SmolStr::from(peer_device_id),
            peer_name,
            collection_imported,
            collection_pushed: pushed_count,
            history_imported,
            tags_merged,
            translations_merged,
            settings_updated,
            downloads_transferred,
            synced_at_ms,
        })
    }

    async fn pull_missing_downloads_from_peer(
        &self,
        sock_addr: SocketAddr,
        my_id: [u8; 16],
        shared_secret: &[u8; 32],
        peer_name: &str,
        remote_manifest: &[SyncDownloadManifestItem],
    ) -> Result<u32, CoreError> {
        let db = Arc::clone(&self.0.db);
        let local_present: HashSet<(MediaId, EpisodeNumber)> =
            tokio::task::spawn_blocking(move || {
                let list = db.list_downloads()?;
                let set = list
                    .into_iter()
                    .filter(|l| {
                        l.status == DownloadStatus::Completed
                            && Path::new(l.file_path.as_ref()).is_file()
                    })
                    .map(|l| (l.media_id, l.episode))
                    .collect();
                Ok::<_, aniwatch_store::StoreError>(set)
            })
            .await??;

        let missing: Vec<&SyncDownloadManifestItem> = remote_manifest
            .iter()
            .filter(|r| !local_present.contains(&(r.media_id, r.episode)))
            .collect();
        if missing.is_empty() {
            return Ok(0);
        }

        // Open a SINGLE authenticated channel for all missing episodes.
        let (mut ch, _) = open_authenticated_channel(
            sock_addr,
            my_id,
            shared_secret,
            SyncSessionMode::FetchEpisodes,
        )
        .await?;

        let total_files = u32::try_from(missing.len()).unwrap_or(u32::MAX);
        let total_bytes: u64 = missing.iter().map(|m| m.file_size_bytes).sum();
        let mut bytes_done = 0u64;
        let mut transferred = 0u32;

        for (idx, item) in missing.iter().enumerate() {
            ch.send_msg(&EpisodeFetchRequest::Episode {
                media_id: item.media_id.get(),
                episode: item.episode.get(),
            })
            .await?;

            let header: EpisodeStreamHeader = ch.recv_msg().await?;
            let (file_size, ext) = match header {
                EpisodeStreamHeader::Found {
                    file_size_bytes,
                    file_ext,
                } => (file_size_bytes, file_ext),
                EpisodeStreamHeader::NotFound => continue,
            };

            let safe_ext =
                if ext.is_empty() || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    "mp4"
                } else {
                    ext.as_str()
                };
            let target_dir = self.0.downloads_dir.join(item.media_id.get().to_string());
            tokio::fs::create_dir_all(&target_dir).await?;
            let target_path = target_dir.join(format!(
                "ep_{:04}_{}p.{safe_ext}",
                item.episode.get(),
                item.quality.height_px()
            ));
            let part_path = target_path.with_extension(format!("{safe_ext}.part"));

            let mut file = tokio::fs::File::create(&part_path).await?;
            let mut hasher = Sha256::new();
            let mut received_for_file = 0u64;
            let mut last_emit_ms = 0u64;

            let expected_hash = loop {
                let frame = ch.recv_frame_borrowed().await?;
                let Some((&tag, payload)) = frame.split_first() else {
                    let _ = tokio::fs::remove_file(&part_path).await;
                    return Err(CoreError::Net(NetError::Decode(SmolStr::new_static(
                        "empty episode chunk frame",
                    ))));
                };
                match tag {
                    CHUNK_TAG_DATA => {
                        file.write_all(payload).await?;
                        hasher.update(payload);
                        received_for_file = received_for_file.saturating_add(payload.len() as u64);
                        let now_ms = now_unix_ms();
                        if now_ms.saturating_sub(last_emit_ms) >= TRANSFER_EMIT_INTERVAL_MS {
                            last_emit_ms = now_ms;
                            self.set_wifi_transfer(Some(WifiTransferProgress {
                                peer_name: SmolStr::from(peer_name),
                                media_title: item
                                    .russian_title
                                    .clone()
                                    .unwrap_or_else(|| item.media_title.clone()),
                                episode: item.episode.get(),
                                completed_files: u32::try_from(idx).unwrap_or(0),
                                total_files,
                                bytes_transferred: bytes_done.saturating_add(received_for_file),
                                total_bytes,
                            }));
                        }
                    }
                    CHUNK_TAG_END => {
                        if payload.len() != 32 {
                            let _ = tokio::fs::remove_file(&part_path).await;
                            return Err(CoreError::Net(NetError::Decode(SmolStr::new_static(
                                "invalid SHA-256 trailer length",
                            ))));
                        }
                        let mut hash = [0u8; 32];
                        hash.copy_from_slice(payload);
                        break hash;
                    }
                    CHUNK_TAG_ERROR => {
                        let msg = std::str::from_utf8(payload).unwrap_or("transfer error");
                        let _ = tokio::fs::remove_file(&part_path).await;
                        return Err(CoreError::Net(NetError::Transport(SmolStr::from(msg))));
                    }
                    _ => {
                        let _ = tokio::fs::remove_file(&part_path).await;
                        return Err(CoreError::Net(NetError::Decode(SmolStr::new_static(
                            "unknown episode chunk tag",
                        ))));
                    }
                }
            };
            file.flush().await?;
            drop(file);

            let actual_hash = hasher.finalize();
            if received_for_file != file_size || !ct_eq(&actual_hash, &expected_hash) {
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(CoreError::Net(NetError::Decode(SmolStr::new_static(
                    "episode integrity check failed (SHA-256 mismatch)",
                ))));
            }
            tokio::fs::rename(&part_path, &target_path).await?;
            bytes_done = bytes_done.saturating_add(received_for_file);

            let now_ms = now_unix_ms();
            let dl_entry = DownloadedEpisode {
                media_id: item.media_id,
                episode: item.episode,
                source: item.source,
                translation_id: item.translation_id.clone(),
                translation_title: item.translation_title.clone(),
                quality: item.quality,
                media_title: item.media_title.clone(),
                russian_title: item.russian_title.clone(),
                episode_title: item.episode_title.clone(),
                thumb_url: item
                    .thumb_url
                    .as_deref()
                    .and_then(|u| SafeImageUrl::try_from(u).ok()),
                file_path: target_path.to_string_lossy().into_owned().into_boxed_str(),
                status: DownloadStatus::Completed,
                progress_pct: 100,
                downloaded_bytes: received_for_file,
                total_bytes: Some(received_for_file),
                duration_sec: item.duration_sec,
                opening_start_sec: item.opening_start_sec,
                opening_end_sec: item.opening_end_sec,
                error_msg: None,
                created_at_ms: now_ms,
                updated_at_ms: item.updated_at_ms.max(now_ms),
            };
            let db = Arc::clone(&self.0.db);
            tokio::task::spawn_blocking(move || db.upsert_download(&dl_entry)).await??;
            self.emit_downloads_snapshot();
            transferred = transferred.saturating_add(1);
        }

        let _ = ch.send_msg(&EpisodeFetchRequest::Done).await;
        let _ = ch.flush().await;
        self.set_wifi_transfer(None);
        Ok(transferred)
    }

    async fn handle_incoming_conn(
        &self,
        mut stream: TcpStream,
        peer_addr: SocketAddr,
    ) -> Result<(), CoreError> {
        let hello: WireHello = recv_raw_msg(&mut stream).await?;
        match hello {
            WireHello::PairInit {
                version,
                client_device_id,
                client_name,
                client_nonce,
            } => {
                if version != WIFI_SYNC_PROTOCOL_VERSION {
                    return Ok(());
                }
                self.handle_incoming_pair(
                    stream,
                    client_device_id,
                    client_name,
                    client_nonce,
                )
                .await
            }
            WireHello::AuthHello {
                version,
                client_device_id,
                client_nonce,
                mode,
            } => {
                if version != WIFI_SYNC_PROTOCOL_VERSION {
                    return Ok(());
                }
                self.handle_incoming_authenticated(
                    stream,
                    peer_addr,
                    client_device_id,
                    client_nonce,
                    mode,
                )
                .await
            }
        }
    }

    async fn handle_incoming_pair(
        &self,
        mut stream: TcpStream,
        client_device_id: [u8; 16],
        client_name: SmolStr,
        client_nonce: [u8; 16],
    ) -> Result<(), CoreError> {
        let (active_pin, server_device_id, server_name) = {
            let guard = self.0.wifi_sync.lock();
            let Some(rt) = guard.as_ref() else {
                return Ok(());
            };
            let mut st = rt.state.lock();
            let now_ms = now_unix_ms();
            if st
                .pairing
                .as_ref()
                .is_some_and(|p| now_ms >= p.expires_at_ms)
            {
                st.pairing = None;
            }
            let Some(pin) = st.pairing.as_ref().map(|p| p.pin.clone()) else {
                return Ok(());
            };
            (pin, st.device_id, st.config.device_name.clone())
        };

        let server_nonce = random_bytes::<16>()?;
        send_raw_msg(
            &mut stream,
            &PairChallengeMsg {
                server_device_id,
                server_name,
                server_nonce,
            },
        )
        .await?;

        let prove: PairProveMsg = recv_raw_msg(&mut stream).await?;
        let pin_owned = Arc::clone(&active_pin);
        let mut pair_key = tokio::task::spawn_blocking(move || {
            derive_pairing_key(&pin_owned, &client_nonce, &server_nonce)
        })
        .await?;
        let expected_client = hmac_sha256(&pair_key, b"client-pair-proof");

        // A PIN may have expired, been cancelled, or been used by another
        // connection while we waited. Consume a successful window atomically.
        let valid = ct_eq(&prove.client_proof, &expected_client);
        let result = self.0.wifi_sync.lock().as_ref()
            .ok_or("Сопряжение завершено")
            .and_then(|rt| rt.state.lock().confirm_pairing(&active_pin, valid));
        if let Err(msg) = result {
            zeroize_bytes(&mut pair_key);
            let _ = send_raw_msg(
                &mut stream,
                &PairResultMsg::Rejected(SmolStr::new_static(msg)),
            )
            .await;
            self.emit_wifi_snapshot();
            return Ok(());
        }

        // Valid PIN: generate shared secret and persist peer.
        let mut shared_secret = random_bytes::<32>()?;
        let enc_res = aead_encrypt(&pair_key, &shared_secret);
        let server_proof = hmac_sha256(&pair_key, b"server-pair-proof");
        zeroize_bytes(&mut pair_key);
        let encrypted_secret = match enc_res {
            Ok(b) => b,
            Err(err) => {
                zeroize_bytes(&mut shared_secret);
                return Err(err.into());
            }
        };

        let peer_id = format_device_id(&client_device_id);
        // Learn the listener port from the authenticated state exchange.
        let db = Arc::clone(&self.0.db);
        let peer_id_c = peer_id.clone();
        let peer_name_c = client_name.clone();
        tokio::task::spawn_blocking(move || {
            let res = db.upsert_wifi_paired_device(
                peer_id_c.as_str(),
                peer_name_c.as_str(),
                &shared_secret,
                None,
                now_unix_ms(),
            );
            zeroize_bytes(&mut shared_secret);
            res
        })
        .await??;

        send_raw_msg(
            &mut stream,
            &PairResultMsg::Complete {
                server_proof,
                encrypted_secret,
            },
        )
        .await?;
        self.emit_wifi_snapshot();
        Ok(())
    }

    async fn handle_incoming_authenticated(
        &self,
        mut stream: TcpStream,
        peer_addr: SocketAddr,
        client_device_id: [u8; 16],
        client_nonce: [u8; 16],
        mode: SyncSessionMode,
    ) -> Result<(), CoreError> {
        let peer_id = format_device_id(&client_device_id);
        let db = Arc::clone(&self.0.db);
        let peer_id_q = peer_id.clone();
        let (peer_meta, secret_opt) = tokio::task::spawn_blocking(move || {
            Ok::<_, aniwatch_store::StoreError>((
                db.get_wifi_paired_device(peer_id_q.as_str())?,
                db.load_wifi_paired_secret(peer_id_q.as_str())?,
            ))
        })
        .await??;

        let Some((stored_name, mut shared_secret)) = secret_opt else {
            let _ = send_raw_msg(
                &mut stream,
                &AuthChallengeMsg::Rejected(SmolStr::new_static("Устройство не сопряжено")),
            )
            .await;
            return Ok(());
        };
        let peer_last_synced_at_ms = peer_meta
            .and_then(|p| p.last_synced_at_ms)
            .unwrap_or(0);

        let (server_device_id, server_name) = match self.cached_identity() {
            Some((id, cfg)) => (id, cfg.device_name),
            None => (
                self.0.db.get_or_create_wifi_device_id()?,
                self.0.db.get_wifi_sync_config()?.device_name,
            ),
        };
        let server_nonce = random_bytes::<16>()?;

        let mut proof_input = [0u8; 40];
        proof_input[..8].copy_from_slice(b"srv-auth");
        proof_input[8..24].copy_from_slice(&client_nonce);
        proof_input[24..40].copy_from_slice(&server_nonce);
        let server_proof = hmac_sha256(&shared_secret, &proof_input);

        if let Err(err) = send_raw_msg(
            &mut stream,
            &AuthChallengeMsg::Challenge {
                server_device_id,
                server_name,
                server_nonce,
                server_proof,
            },
        )
        .await
        {
            zeroize_bytes(&mut shared_secret);
            return Err(err.into());
        }

        let confirm: AuthConfirmMsg = match recv_raw_msg(&mut stream).await {
            Ok(c) => c,
            Err(err) => {
                zeroize_bytes(&mut shared_secret);
                return Err(err.into());
            }
        };
        proof_input[..8].copy_from_slice(b"cli-auth");
        let expected_client = hmac_sha256(&shared_secret, &proof_input);
        if !ct_eq(&confirm.client_proof, &expected_client) {
            zeroize_bytes(&mut shared_secret);
            return Ok(());
        }

        let mut ch = EncryptedChannel::from_session(
            stream,
            &shared_secret,
            &client_nonce,
            &server_nonce,
            true,
        );
        zeroize_bytes(&mut shared_secret);

        match mode {
            SyncSessionMode::StateExchange => {
                let remote_bytes = ch.recv_frame_borrowed().await?.to_vec();
                let (remote_bundle, listen_port) =
                    tokio::task::spawn_blocking(move || decode_state_bundle_with_port(&remote_bytes))
                        .await??;
                let remote_name = if remote_bundle.sender_name.is_empty() {
                    stored_name
                } else {
                    remote_bundle.sender_name.clone()
                };

                let (encoded_local, pushed_count) = {
                    let this = self.clone();
                    tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, u32), CoreError> {
                        let local_bundle = this.build_sync_state_bundle()?;
                        let pushed =
                            u32::try_from(local_bundle.collection.len()).unwrap_or(u32::MAX);
                        let encoded = encode_state_bundle(&local_bundle)?;
                        Ok((encoded, pushed))
                    })
                    .await??
                };
                ch.send_frame(&encoded_local).await?;
                drop(encoded_local);

                let (
                    collection_imported,
                    history_imported,
                    tags_merged,
                    translations_merged,
                    settings_updated,
                ) = {
                    let this = self.clone();
                    tokio::task::spawn_blocking(move || {
                        this.apply_sync_state_bundle(&remote_bundle, peer_last_synced_at_ms)
                    })
                    .await??
                };

                let synced_at_ms = now_unix_ms();
                let addr_str = listen_port
                    .map(|port| SocketAddr::new(peer_addr.ip(), port.get()).to_string());
                let db = Arc::clone(&self.0.db);
                let peer_id_s = peer_id.to_string();
                let peer_name_s = remote_name.to_string();
                tokio::task::spawn_blocking(move || {
                    db.update_wifi_peer_sync_meta(
                        &peer_id_s,
                        Some(&peer_name_s),
                        addr_str.as_deref(),
                        synced_at_ms,
                    )
                })
                .await??;

                let summary = WifiSyncSummary {
                    peer_device_id: peer_id,
                    peer_name: remote_name,
                    collection_imported,
                    collection_pushed: pushed_count,
                    history_imported,
                    tags_merged,
                    translations_merged,
                    settings_updated,
                    downloads_transferred: 0,
                    synced_at_ms,
                };
                if let Some(rt) = self.0.wifi_sync.lock().as_ref() {
                    rt.state.lock().last_summary = Some(summary.clone());
                }
                self.0
                    .emit(CoreEvent::WifiSyncCompleted(Box::new(summary)));
                self.emit_wifi_snapshot();
            }
            SyncSessionMode::FetchEpisodes => {
                self.serve_episodes_session(&mut ch).await?;
            }
        }
        Ok(())
    }

    async fn serve_episodes_session(&self, ch: &mut EncryptedChannel) -> Result<(), CoreError> {
        let base_dir = tokio::fs::canonicalize(&self.0.downloads_dir).await.ok();
        let mut buf = vec![0u8; EPISODE_CHUNK_BYTES];

        loop {
            let req: EpisodeFetchRequest = ch.recv_msg().await?;
            let (media_id_raw, episode_raw) = match req {
                EpisodeFetchRequest::Episode { media_id, episode } => (media_id, episode),
                EpisodeFetchRequest::Done => break,
            };

            let Some(ref base) = base_dir else {
                ch.send_msg(&EpisodeStreamHeader::NotFound).await?;
                continue;
            };
            let (Ok(media_id), Ok(episode)) = (
                MediaId::try_from(media_id_raw),
                EpisodeNumber::try_from(episode_raw),
            ) else {
                ch.send_msg(&EpisodeStreamHeader::NotFound).await?;
                continue;
            };

            let db = Arc::clone(&self.0.db);
            let item_opt =
                tokio::task::spawn_blocking(move || db.get_download(media_id, episode)).await??;
            let Some(item) = item_opt.filter(|i| i.status == DownloadStatus::Completed) else {
                ch.send_msg(&EpisodeStreamHeader::NotFound).await?;
                continue;
            };

            let file_path = match tokio::fs::canonicalize(PathBuf::from(item.file_path.as_ref()))
                .await
            {
                Ok(p) if p.starts_with(base) && p.is_file() => p,
                _ => {
                    ch.send_msg(&EpisodeStreamHeader::NotFound).await?;
                    continue;
                }
            };

            let meta = tokio::fs::metadata(&file_path).await?;
            let ext = file_path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("mp4");
            ch.send_msg(&EpisodeStreamHeader::Found {
                file_size_bytes: meta.len(),
                file_ext: SmolStr::from(ext),
            })
            .await?;

            let mut file = tokio::fs::File::open(&file_path).await?;
            let mut hasher = Sha256::new();
            loop {
                match file.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => {
                        hasher.update(&buf[..n]);
                        ch.send_tagged_frame(CHUNK_TAG_DATA, &buf[..n]).await?;
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        let _ = ch.send_tagged_frame(CHUNK_TAG_ERROR, msg.as_bytes()).await;
                        return Err(err.into());
                    }
                }
            }
            let digest = hasher.finalize();
            ch.send_tagged_frame(CHUNK_TAG_END, &digest).await?;
        }
        Ok(())
    }

    fn build_sync_state_bundle(&self) -> Result<SyncStateBundle, CoreError> {
        let (sender_device_id, sender_name) = match self.cached_identity() {
            Some((id, cfg)) => (id, cfg.device_name),
            None => (
                self.0.db.get_or_create_wifi_device_id()?,
                self.0.db.get_wifi_sync_config()?.device_name,
            ),
        };
        let collection = self.0.db.list_collection()?;
        let collection_tombstones = self.0.db.list_collection_tombstones()?;
        let watch_positions = self.0.db.list_all_watch_positions()?;
        let watch_tombstones = self.0.db.list_watch_tombstones()?;
        let tags = self.0.db.get_collection_tags()?;
        let tags_updated_at_ms = self.0.db.get_setting_updated_at("collection_tags")?;

        let translations = self
            .0
            .db
            .list_all_media_translations()?
            .into_iter()
            .map(|(media_id, pref, updated_at_ms)| SyncTranslationItem {
                media_id,
                source: pref.source,
                translation_id: pref.translation_id,
                updated_at_ms,
            })
            .collect();

        let app_ts = self.0.db.get_setting_updated_at("app_settings")?;
        let app_settings = (app_ts > 0).then(|| {
            (
                SyncPortableAppSettings::from_app(&self.0.settings.read()),
                app_ts,
            )
        });

        let extra_ts = self.0.db.get_setting_updated_at("player_extra_prefs")?;
        let adv_ts = self.0.db.get_setting_updated_at("player_advanced_prefs")?;
        let player_ts = extra_ts.max(adv_ts);
        let player_prefs = if player_ts > 0 {
            Some((self.get_portable_player_prefs()?, player_ts))
        } else {
            None
        };

        let mut seen_ids: HashSet<MediaId> =
            HashSet::with_capacity(collection.len().saturating_add(watch_positions.len()).min(500));
        let mut card_ids = Vec::with_capacity(seen_ids.capacity());
        for entry in &collection {
            if card_ids.len() >= 500 {
                break;
            }
            if seen_ids.insert(entry.media_id) {
                card_ids.push(entry.media_id);
            }
        }
        for wp in &watch_positions {
            if card_ids.len() >= 500 {
                break;
            }
            if seen_ids.insert(wp.media_id) {
                card_ids.push(wp.media_id);
            }
        }
        let media_cards = self.0.db.load_media_cards_by_ids(&card_ids)?;

        let downloads_manifest = self
            .0
            .db
            .list_downloads()?
            .into_iter()
            .filter_map(|d| {
                if d.status != DownloadStatus::Completed {
                    return None;
                }
                let path = Path::new(d.file_path.as_ref());
                let meta = std::fs::metadata(path).ok()?;
                if !meta.is_file() {
                    return None;
                }
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("mp4");
                Some(SyncDownloadManifestItem {
                    media_id: d.media_id,
                    episode: d.episode,
                    source: d.source,
                    translation_id: d.translation_id,
                    translation_title: d.translation_title,
                    quality: d.quality,
                    media_title: d.media_title,
                    russian_title: d.russian_title,
                    episode_title: d.episode_title,
                    thumb_url: d.thumb_url.map(|u| SmolStr::from(u.as_str())),
                    duration_sec: d.duration_sec,
                    opening_start_sec: d.opening_start_sec,
                    opening_end_sec: d.opening_end_sec,
                    file_size_bytes: meta.len(),
                    file_ext: SmolStr::from(ext),
                    updated_at_ms: d.updated_at_ms,
                })
            })
            .collect();

        Ok(SyncStateBundle {
            sender_device_id,
            sender_name,
            collection,
            collection_tombstones,
            watch_positions,
            watch_tombstones,
            tags,
            tags_updated_at_ms,
            translations,
            app_settings,
            player_prefs,
            media_cards,
            downloads_manifest,
        })
    }

    fn apply_sync_state_bundle(
        &self,
        bundle: &SyncStateBundle,
        peer_last_synced_at_ms: u64,
    ) -> Result<(u32, u32, u32, u32, bool), CoreError> {
        // Insert cached media cards first so collection/history joins immediately show titles.
        let _ = self
            .0
            .db
            .upsert_media_cards_if_missing(&bundle.media_cards, now_unix_ms())?;

        let collection_changed = self
            .0
            .db
            .merge_collection_with_tombstones(&bundle.collection, &bundle.collection_tombstones)?;
        if collection_changed > 0 {
            let table = self.0.db.load_collection_table()?;
            self.0.emit(CoreEvent::CollectionUpdated(Arc::new(table)));
        }

        let history_changed = self
            .0
            .db
            .merge_watch_positions_with_tombstones(&bundle.watch_positions, &bundle.watch_tombstones)?;
        if history_changed > 0 {
            let history = self.0.db.list_recent_watch_history(50)?;
            self.0
                .emit(CoreEvent::WatchHistoryLoaded(history.into_boxed_slice()));
        }

        // Tags sync: if only the remote side changed tags since last sync with this peer,
        // accept the remote snapshot verbatim so tag deletions propagate cleanly.
        // If both sides edited tags concurrently, union-merge so neither side loses tags.
        let mut tags_merged = 0u32;
        // An unchanged remote snapshot must never restore locally deleted tags.
        // On first sync both non-empty collections are independent edits.
        if bundle.tags_updated_at_ms > peer_last_synced_at_ms
            || (peer_last_synced_at_ms == 0 && !bundle.tags.is_empty())
        {
            let local_ts = self.0.db.get_setting_updated_at("collection_tags")?;
            let local_tags = self.0.db.get_collection_tags()?;
            if local_ts <= peer_last_synced_at_ms {
                let mut next_tags: Vec<(u32, Vec<SmolStr>)> = bundle
                    .tags
                    .iter()
                    .filter_map(|(raw_id, remote_tags)| {
                        let mut cleaned: Vec<SmolStr> = remote_tags
                            .iter()
                            .map(|t| SmolStr::from(t.trim()))
                            .filter(|t| !t.is_empty())
                            .collect();
                        if cleaned.is_empty() {
                            return None;
                        }
                        cleaned.sort();
                        cleaned.dedup();
                        Some((*raw_id, cleaned))
                    })
                    .collect();
                next_tags.sort_by_key(|(id, _)| *id);
                if next_tags != local_tags {
                    tags_merged = u32::try_from(next_tags.len().max(local_tags.len())).unwrap_or(1);
                    self.0
                        .db
                        .set_collection_tags(&next_tags, bundle.tags_updated_at_ms)?;
                }
            } else if !bundle.tags.is_empty() {
                let mut merged = local_tags;
                for (raw_id, remote_tags) in &bundle.tags {
                    let mut cleaned: Vec<SmolStr> = remote_tags
                        .iter()
                        .map(|t| SmolStr::from(t.trim()))
                        .filter(|t| !t.is_empty())
                        .collect();
                    if cleaned.is_empty() {
                        continue;
                    }
                    if let Some((_, existing)) = merged.iter_mut().find(|(id, _)| id == raw_id) {
                        let before = existing.len();
                        existing.append(&mut cleaned);
                        existing.sort();
                        existing.dedup();
                        if existing.len() > before {
                            tags_merged = tags_merged.saturating_add(1);
                        }
                    } else {
                        cleaned.sort();
                        cleaned.dedup();
                        merged.push((*raw_id, cleaned));
                        tags_merged = tags_merged.saturating_add(1);
                    }
                }
                if tags_merged > 0 {
                    let ts = local_ts.max(bundle.tags_updated_at_ms).max(now_unix_ms());
                    self.0.db.set_collection_tags(&merged, ts)?;
                }
            }
        }

        let incoming_tr: Vec<(MediaId, StoredMediaTranslation, u64)> = bundle
            .translations
            .iter()
            .map(|t| {
                (
                    t.media_id,
                    StoredMediaTranslation {
                        source: t.source,
                        translation_id: t.translation_id.clone(),
                    },
                    t.updated_at_ms,
                )
            })
            .collect();
        let translations_merged = self.0.db.merge_media_translations(&incoming_tr)?;

        let mut settings_updated = false;
        if let Some((portable, remote_ts)) = bundle.app_settings {
            let local_ts = self.0.db.get_setting_updated_at("app_settings")?;
            if remote_ts > local_ts {
                let mut next = *self.0.settings.read();
                portable.apply_into(&mut next);
                self.0.db.set_app_settings(&next, remote_ts)?;
                *self.0.settings.write() = next;
                self.0.emit(CoreEvent::SettingsUpdated(Box::new(next)));
                settings_updated = true;
            }
        }

        if let Some((ref prefs, remote_ts)) = bundle.player_prefs {
            let local_ts = self
                .0
                .db
                .get_setting_updated_at("player_extra_prefs")?
                .max(self.0.db.get_setting_updated_at("player_advanced_prefs")?);
            if remote_ts > local_ts {
                self.apply_portable_player_prefs_internal(prefs, remote_ts)?;
                settings_updated = true;
            }
        }

        Ok((
            collection_changed,
            history_changed,
            tags_merged,
            translations_merged,
            settings_updated,
        ))
    }

    async fn run_udp_discovery_loop(
        &self,
        udp_port: u16,
        shutdown: CancellationToken,
        scan_notify: Arc<Notify>,
    ) {
        let bind_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, udp_port));
        let sock = match UdpSocket::bind(bind_addr).await {
            Ok(s) => s,
            Err(err) => {
                tracing::debug!(%err, "failed to bind wifi discovery UDP port, falling back to ephemeral");
                match UdpSocket::bind(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)))
                    .await
                {
                    Ok(s) => s,
                    Err(_) => return,
                }
            }
        };
        let _ = sock.set_broadcast(true);
        let broadcast_target = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::BROADCAST, udp_port));
        let mut recv_buf = [0u8; 1024];
        let mut ticker = tokio::time::interval(BEACON_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let my_id = self
            .cached_identity()
            .map(|(id, _)| id)
            .unwrap_or([0u8; 16]);

        loop {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                () = scan_notify.notified() => {
                    self.send_udp_beacon(&sock, broadcast_target, my_id).await;
                }
                _ = ticker.tick() => {
                    self.send_udp_beacon(&sock, broadcast_target, my_id).await;
                    if self.prune_expired_peers() {
                        self.emit_wifi_snapshot();
                    }
                }
                res = sock.recv_from(&mut recv_buf) => {
                    let Ok((len, src)) = res else {
                        continue;
                    };
                    let Some(beacon) = decode_beacon(&recv_buf[..len]) else {
                        continue;
                    };
                    if beacon.device_id == my_id {
                        continue;
                    }
                    self.record_discovered_beacon(beacon, src);
                }
            }
        }
    }

    async fn send_udp_beacon(&self, sock: &UdpSocket, target: SocketAddr, my_id: [u8; 16]) {
        let (device_name, tcp_port, pairing_open) = {
            let guard = self.0.wifi_sync.lock();
            let Some(rt) = guard.as_ref() else {
                return;
            };
            let st = rt.state.lock();
            let now_ms = now_unix_ms();
            let open = st
                .pairing
                .as_ref()
                .is_some_and(|p| now_ms < p.expires_at_ms);
            (st.config.device_name.clone(), st.tcp_port, open)
        };
        let db = Arc::clone(&self.0.db);
        let downloads_count = tokio::task::spawn_blocking(move || {
            db.count_completed_downloads().unwrap_or(0)
        })
        .await
        .unwrap_or(0);
        let beacon = DiscoveryBeacon {
            device_id: my_id,
            device_name,
            tcp_port,
            platform: WifiDevicePlatform::current(),
            pairing_open,
            downloads_count,
        };
        if let Ok(bytes) = encode_beacon(&beacon) {
            if let Err(err) = sock.send_to(&bytes, target).await {
                tracing::debug!(%err, "udp beacon broadcast skipped");
            }
        }
    }

    fn prune_expired_peers(&self) -> bool {
        let now_ms = now_unix_ms();
        let guard = self.0.wifi_sync.lock();
        let Some(rt) = guard.as_ref() else {
            return false;
        };
        let mut st = rt.state.lock();
        let before = st.discovered.len();
        st.discovered
            .retain(|_, e| now_ms.saturating_sub(e.last_seen_ms) <= PEER_TTL_MS);
        st.discovered.len() != before
    }

    fn record_discovered_beacon(&self, beacon: DiscoveryBeacon, src: SocketAddr) {
        let peer_id = format_device_id(&beacon.device_id);
        let src_ip = src.ip().to_string();
        let now_ms = now_unix_ms();

        let (changed, should_check_auto_sync, my_id_hex, include_downloads) = {
            let guard = self.0.wifi_sync.lock();
            let Some(rt) = guard.as_ref() else {
                return;
            };
            let mut st = rt.state.lock();
            let (changed, is_new) = match st.discovered.get_mut(&peer_id) {
                Some(existing) => {
                    existing.last_seen_ms = now_ms;
                    if existing.same_visible_state(&beacon, &src_ip) {
                        (false, false)
                    } else {
                        existing.device_name = beacon.device_name;
                        existing.addr = SmolStr::from(src_ip);
                        existing.port = beacon.tcp_port;
                        existing.platform = beacon.platform;
                        existing.pairing_open = beacon.pairing_open;
                        existing.downloads_count = beacon.downloads_count;
                        (true, false)
                    }
                }
                None => {
                    st.discovered.insert(
                        peer_id.clone(),
                        DiscoveredEntry {
                            device_id: peer_id.clone(),
                            device_name: beacon.device_name,
                            addr: SmolStr::from(src_ip),
                            port: beacon.tcp_port,
                            platform: beacon.platform,
                            pairing_open: beacon.pairing_open,
                            downloads_count: beacon.downloads_count,
                            last_seen_ms: now_ms,
                        },
                    );
                    st.peer_backoff.remove(&peer_id);
                    (true, true)
                }
            };

            let backoff_ok = st.peer_backoff.get(&peer_id)
                .is_none_or(|b| now_ms >= b.retry_after_ms);
            let due_auto = if st.config.auto_sync && backoff_ok && !st.in_flight_peers.contains(&peer_id) {
                let last_sync = st.last_auto_sync_ms.get(&peer_id).copied().unwrap_or(0);
                (is_new
                    || now_ms.saturating_sub(last_sync) >= PERIODIC_SYNC_INTERVAL.as_millis() as u64)
                    && now_ms.saturating_sub(last_sync) >= MIN_AUTO_SYNC_GAP_MS
            } else {
                false
            };
            (
                changed,
                due_auto,
                st.device_id_hex.clone(),
                st.config.sync_downloads,
            )
        };

        if changed {
            self.emit_wifi_snapshot();
        }

        // Only query SQLite and auto-sync when due; tie-break by device_id so both peers
        // don't open duplicate simultaneous connections when they discover each other.
        if should_check_auto_sync && my_id_hex.as_str() < peer_id.as_str() {
            if let Some(rt) = self.0.runtime_handle() {
                let core = self.clone();
                let pid = peer_id;
                rt.spawn(async move {
                    let db = Arc::clone(&core.0.db);
                    let pid_q = pid.clone();
                    let is_paired = tokio::task::spawn_blocking(move || {
                        db.is_wifi_peer_paired(pid_q.as_str()).unwrap_or(false)
                    })
                    .await
                    .unwrap_or(false);
                    if is_paired {
                        let _ = core.sync_wifi_peer(pid.as_str(), include_downloads).await;
                    }
                });
            }
        }
    }

    async fn run_auto_sync_loop(&self, shutdown: CancellationToken) {
        let mut periodic = tokio::time::interval(PERIODIC_SYNC_INTERVAL);
        periodic.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Consume the immediate first tick so startup doesn't double-fire.
        periodic.tick().await;

        loop {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                () = self.0.wifi_local_change.notified() => {
                    tokio::select! {
                        biased;
                        () = shutdown.cancelled() => break,
                        () = tokio::time::sleep(AUTO_SYNC_DEBOUNCE) => {}
                    }
                    if let Some((_, cfg)) = self.cached_identity() {
                        if cfg.enabled && cfg.auto_sync {
                            let _ = self.sync_all_wifi_peers(cfg.sync_downloads).await;
                        }
                    }
                }
                _ = periodic.tick() => {
                    if let Some((_, cfg)) = self.cached_identity() {
                        if cfg.enabled && cfg.auto_sync {
                            let _ = self.sync_all_wifi_peers(cfg.sync_downloads).await;
                        }
                    }
                }
            }
        }
    }

    fn set_wifi_error(&self, err: Option<SmolStr>) {
        if let Some(rt) = self.0.wifi_sync.lock().as_ref() {
            rt.state.lock().last_error = err;
        }
    }

    fn set_wifi_transfer(&self, progress: Option<WifiTransferProgress>) {
        if let Some(rt) = self.0.wifi_sync.lock().as_ref() {
            rt.state.lock().transfer = progress;
        }
        self.emit_wifi_snapshot();
    }
}

async fn open_authenticated_channel(
    sock_addr: SocketAddr,
    my_id: [u8; 16],
    shared_secret: &[u8; 32],
    mode: SyncSessionMode,
) -> Result<(EncryptedChannel, SmolStr), CoreError> {
    let client_nonce = random_bytes::<16>()?;
    let mut stream = tokio::time::timeout(TCP_CONNECT_TIMEOUT, TcpStream::connect(sock_addr))
        .await
        .map_err(|_| NetError::Transport(SmolStr::new_static("peer connection timed out")))?
        .map_err(|e| NetError::Transport(SmolStr::from(format!("peer connect: {e}"))))?;
    let _ = stream.set_nodelay(true);

    send_raw_msg(
        &mut stream,
        &WireHello::AuthHello {
            version: WIFI_SYNC_PROTOCOL_VERSION,
            client_device_id: my_id,
            client_nonce,
            mode,
        },
    )
    .await?;

    let challenge: AuthChallengeMsg = recv_raw_msg(&mut stream).await?;
    let (server_name, server_nonce, server_proof) = match challenge {
        AuthChallengeMsg::Challenge {
            server_name,
            server_nonce,
            server_proof,
            ..
        } => (server_name, server_nonce, server_proof),
        AuthChallengeMsg::Rejected(msg) => {
            return Err(CoreError::Net(NetError::Decode(msg)));
        }
    };

    let mut proof_input = [0u8; 40];
    proof_input[..8].copy_from_slice(b"srv-auth");
    proof_input[8..24].copy_from_slice(&client_nonce);
    proof_input[24..40].copy_from_slice(&server_nonce);
    let expected_server = hmac_sha256(shared_secret, &proof_input);
    if !ct_eq(&server_proof, &expected_server) {
        return Err(CoreError::Net(NetError::Decode(SmolStr::new_static(
            "peer authentication failed",
        ))));
    }

    proof_input[..8].copy_from_slice(b"cli-auth");
    let client_proof = hmac_sha256(shared_secret, &proof_input);
    send_raw_msg(&mut stream, &AuthConfirmMsg { client_proof }).await?;

    let ch = EncryptedChannel::from_session(stream, shared_secret, &client_nonce, &server_nonce, false);
    Ok((ch, server_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::CoreConfig;
    use aniwatch_types::{
        CollectionEntry, MediaCard, MediaFormat, PlayerUpscaleMode, Score100, ThemeSkin,
        VideoQuality, VideoSourceKind, WatchPosition, WatchStatus,
    };

    fn make_test_core(dir: &Path) -> CoreHandle {
        let mut cfg = CoreConfig::in_memory(dir.join("blobs"));
        cfg.downloads_dir = dir.join("downloads");
        let handle = CoreHandle::new(&cfg).expect("core");
        handle.attach_runtime(tokio::runtime::Handle::current());
        handle
    }

    #[tokio::test]
    async fn replacing_pairing_window_invalidates_pending_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let core = make_test_core(dir.path());
        core.start_wifi_sync_with_ports(0, 0, false).unwrap();
        let old = core.start_wifi_pairing().unwrap();
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, old.port)).await.unwrap();
        let client_nonce = [1; 16];
        send_raw_msg(&mut stream, &WireHello::PairInit {
            version: WIFI_SYNC_PROTOCOL_VERSION,
            client_device_id: [2; 16],
            client_name: SmolStr::new_static("Test"),
            client_nonce,
        }).await.unwrap();
        let challenge: PairChallengeMsg = recv_raw_msg(&mut stream).await.unwrap();
        let current = core.start_wifi_pairing().unwrap();
        let key = derive_pairing_key(&old.pin, &client_nonce, &challenge.server_nonce);
        let client_proof = hmac_sha256(&key, b"client-pair-proof");
        send_raw_msg(&mut stream, &PairProveMsg { client_proof }).await.unwrap();
        let reply: PairResultMsg = recv_raw_msg(&mut stream).await.unwrap();
        assert!(matches!(reply, PairResultMsg::Rejected(_)));
        let snapshot = core.get_wifi_sync_snapshot();
        assert!(snapshot.paired_peers.is_empty());
        assert_eq!(snapshot.pairing.unwrap().pin, current.pin);
        core.stop_wifi_sync();
    }

    #[tokio::test]
    async fn tag_sync_preserves_local_deletions_and_combines_independent_edits() {
        let dir = tempfile::tempdir().unwrap();
        let core = make_test_core(dir.path());
        let db = core.inner().db();
        let mut remote = SyncStateBundle {
            tags: vec![(1, vec![SmolStr::new_static("remote")])],
            tags_updated_at_ms: 100,
            ..Default::default()
        };
        db.set_collection_tags(&[], 300).unwrap();
        core.apply_sync_state_bundle(&remote, 200).unwrap();
        assert!(db.get_collection_tags().unwrap().is_empty());

        for last_sync in [0, 200] {
            db.set_collection_tags(&[(1, vec![SmolStr::new_static("local")])], 300).unwrap();
            remote.tags_updated_at_ms = 400;
            core.apply_sync_state_bundle(&remote, last_sync).unwrap();
            assert_eq!(db.get_collection_tags().unwrap()[0].1, ["local", "remote"]);
        }
    }

    #[tokio::test]
    async fn pairing_rejects_wrong_pin_locks_out_and_syncs_all_data() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let core_a = make_test_core(dir_a.path());
        let core_b = make_test_core(dir_b.path());

        let m1 = MediaId::try_from(101u32).unwrap();
        let m2 = MediaId::try_from(102u32).unwrap();
        let ep1 = EpisodeNumber::try_from(1u16).unwrap();
        let ep2 = EpisodeNumber::try_from(2u16).unwrap();

        // Populate A with collection, media card, history, tags, translation, settings, and 2 downloads.
        core_a
            .inner()
            .db()
            .upsert_media_card(
                &MediaCard {
                    id: m1,
                    mal_id: None,
                    title: SmolStr::new_static("Frieren"),
                    thumb_url: None,
                    cover_url: None,
                    genres: Arc::from([SmolStr::new_static("Fantasy")]),
                    episodes: Some(28),
                    year: Some(2023),
                    score: Some(Score100::try_from(93u8).unwrap()),
                    format: MediaFormat::Tv,
                    watch_status: Some(WatchStatus::Watching),
                },
                1000,
            )
            .unwrap();
        core_a
            .inner()
            .db()
            .upsert_collection(&CollectionEntry {
                media_id: m1,
                mal_id: None,
                status: WatchStatus::Watching,
                progress: 12,
                score: Some(Score100::try_from(95u8).unwrap()),
                updated_at_ms: 5000,
            })
            .unwrap();
        core_a
            .inner()
            .db()
            .upsert_watch_position(&WatchPosition {
                media_id: m1,
                episode: ep1,
                position_sec: 420,
                duration_sec: 1440,
                updated_at_ms: 5000,
            })
            .unwrap();
        core_a
            .set_media_tags(m1, vec![SmolStr::new_static("fav")])
            .unwrap();
        core_a
            .save_media_translation_pref(
                m1,
                &StoredMediaTranslation {
                    source: VideoSourceKind::Kodik,
                    translation_id: SmolStr::new_static("610"),
                },
            )
            .unwrap();

        let mut settings_a = core_a.get_settings().unwrap();
        settings_a.theme_skin = ThemeSkin::Light;
        settings_a.cover_cache_budget_mib = 1024; // non-portable
        settings_a.player_upscale = PlayerUpscaleMode::Anime4kQuality; // non-portable
        core_a.update_settings(settings_a).unwrap();

        let mut settings_b = core_b.get_settings().unwrap();
        settings_b.theme_skin = ThemeSkin::Amoled;
        settings_b.cover_cache_budget_mib = 128;
        settings_b.player_upscale = PlayerUpscaleMode::Off;
        core_b.inner().db().set_app_settings(&settings_b, 1).unwrap();
        *core_b.inner().settings.write() = settings_b;

        // Two fake downloaded episodes on A to test single-session FetchEpisodes transfer.
        let ep_dir = dir_a.path().join("downloads").join("101");
        std::fs::create_dir_all(&ep_dir).unwrap();
        let ep1_file = ep_dir.join("ep_0001_1080p.mp4");
        let ep2_file = ep_dir.join("ep_0002_1080p.mp4");
        let fake_video_1 = b"aniwatch-fake-mp4-ep1-payload-1234567890";
        let fake_video_2 = b"aniwatch-fake-mp4-ep2-payload-abcdefghij";
        std::fs::write(&ep1_file, fake_video_1).unwrap();
        std::fs::write(&ep2_file, fake_video_2).unwrap();
        for (ep, path, data) in [
            (ep1, &ep1_file, fake_video_1.as_slice()),
            (ep2, &ep2_file, fake_video_2.as_slice()),
        ] {
            core_a
                .inner()
                .db()
                .upsert_download(&DownloadedEpisode {
                    media_id: m1,
                    episode: ep,
                    source: VideoSourceKind::Aniliberty,
                    translation_id: SmolStr::new_static("al"),
                    translation_title: SmolStr::new_static("AniLiberty"),
                    quality: VideoQuality::Q1080,
                    media_title: SmolStr::new_static("Frieren"),
                    russian_title: Some(SmolStr::new_static("Фрирен")),
                    episode_title: SmolStr::from(format!("Episode {}", ep.get())),
                    thumb_url: None,
                    file_path: path.to_string_lossy().into_owned().into_boxed_str(),
                    status: DownloadStatus::Completed,
                    progress_pct: 100,
                    downloaded_bytes: data.len() as u64,
                    total_bytes: Some(data.len() as u64),
                    duration_sec: 1440,
                    opening_start_sec: None,
                    opening_end_sec: None,
                    error_msg: None,
                    created_at_ms: 5000,
                    updated_at_ms: 5000,
                })
                .unwrap();
        }

        // Populate B with a distinct title to verify bidirectional merge.
        core_b
            .inner()
            .db()
            .upsert_collection(&CollectionEntry {
                media_id: m2,
                mal_id: None,
                status: WatchStatus::Planning,
                progress: 0,
                score: None,
                updated_at_ms: 6000,
            })
            .unwrap();

        core_a.start_wifi_sync_with_ports(0, 0, false).unwrap();
        core_b.start_wifi_sync_with_ports(0, 0, false).unwrap();
        let port_a = core_a.get_wifi_sync_snapshot().listen_port;
        let addr_a = format!("127.0.0.1:{port_a}");

        // Wrong PIN should fail and eventually lock out after 5 attempts.
        let session = core_a.start_wifi_pairing().unwrap();
        let wrong_pin = if session.pin == "000000" {
            "111111"
        } else {
            "000000"
        };
        for _ in 0..MAX_PAIR_ATTEMPTS {
            assert!(core_b.pair_wifi_peer(&addr_a, wrong_pin).await.is_err());
        }
        assert!(core_a.get_wifi_sync_snapshot().pairing.is_none());

        // Start a fresh pairing window and succeed.
        let session = core_a.start_wifi_pairing().unwrap();
        let mut events_a = core_a.subscribe();
        let summary = core_b
            .pair_wifi_peer(&addr_a, session.pin.as_str())
            .await
            .expect("pair with correct PIN");
        assert!(summary.collection_imported >= 1);
        assert!(summary.settings_updated);

        tokio::time::timeout(Duration::from_secs(5), async {
            while !matches!(events_a.recv().await.unwrap(), CoreEvent::WifiSyncCompleted(_)) {}
        }).await.expect("server finished syncing");

        // Verify bidirectional merge.
        assert_eq!(
            core_b.inner().db().get_collection_entry(m1).unwrap().unwrap().progress,
            12
        );
        assert_eq!(
            core_a.inner().db().get_collection_entry(m2).unwrap().unwrap().status,
            WatchStatus::Planning
        );
        assert!(core_b.inner().db().get_media_card(m1).unwrap().is_some());
        assert_eq!(core_b.inner().db().list_watch_positions(m1).unwrap().len(), 1);
        assert_eq!(core_b.get_collection_tags().unwrap()[0].0, 101);
        assert_eq!(
            core_b.get_media_translation_pref(m1).unwrap().unwrap().translation_id.as_str(),
            "610"
        );

        // Portable setting synced; device-local settings preserved.
        let b_after = core_b.get_settings().unwrap();
        assert_eq!(b_after.theme_skin, ThemeSkin::Light);
        assert_eq!(b_after.cover_cache_budget_mib, 128);
        assert_eq!(b_after.player_upscale, PlayerUpscaleMode::Off);

        // Without discovery the server must still be able to initiate the next sync.
        let peer_b = core_b.get_wifi_sync_snapshot();
        let expected = format!("127.0.0.1:{}", peer_b.listen_port);
        assert_eq!(
            core_a.get_wifi_sync_snapshot().paired_peers[0].last_addr.as_deref(),
            Some(expected.as_str())
        );
        core_a.sync_wifi_peer(peer_b.device_id.as_str(), false).await.unwrap();

        // Sync both downloaded episodes in a SINGLE FetchEpisodes session.
        let peer_a_id = summary.peer_device_id.clone();
        let dl_summary = core_b
            .sync_wifi_peer(peer_a_id.as_str(), true)
            .await
            .expect("sync with downloads");
        assert_eq!(dl_summary.downloads_transferred, 2);
        let recv1 = core_b.get_completed_download(m1, ep1).unwrap().expect("ep1");
        let recv2 = core_b.get_completed_download(m1, ep2).unwrap().expect("ep2");
        assert_eq!(std::fs::read(recv1.file_path.as_ref()).unwrap(), fake_video_1);
        assert_eq!(std::fs::read(recv2.file_path.as_ref()).unwrap(), fake_video_2);

        // Verify tag deletion propagates cleanly when only A edits tags after last sync.
        tokio::time::sleep(Duration::from_millis(5)).await;
        core_a.set_media_tags(m1, vec![]).unwrap();
        core_b
            .sync_wifi_peer(peer_a_id.as_str(), false)
            .await
            .expect("sync tag deletion");
        assert!(core_b.get_collection_tags().unwrap().is_empty());

        // Verify tombstone propagation.
        core_a.delete_collection(m1).unwrap();
        core_b
            .sync_wifi_peer(peer_a_id.as_str(), false)
            .await
            .expect("sync tombstone");
        assert!(core_b.inner().db().get_collection_entry(m1).unwrap().is_none());

        assert!(core_b.get_collection_tags().unwrap().is_empty());
        assert!(core_a.get_collection_tags().unwrap().is_empty());

        core_a.stop_wifi_sync();
        core_b.stop_wifi_sync();
    }

    #[tokio::test]
    async fn duplicate_identical_beacon_does_not_emit_snapshot_event() {
        let dir = tempfile::tempdir().unwrap();
        let core = make_test_core(dir.path());
        core.start_wifi_sync_with_ports(0, 0, false).unwrap();

        let mut rx = core.subscribe();
        // Drain initial status event.
        let _ = rx.try_recv();

        let beacon = DiscoveryBeacon {
            device_id: [0x99u8; 16],
            device_name: SmolStr::new_static("Laptop"),
            tcp_port: 47832,
            platform: WifiDevicePlatform::Desktop,
            pairing_open: false,
            downloads_count: 2,
        };
        let src: SocketAddr = "192.168.1.42:47833".parse().unwrap();

        core.record_discovered_beacon(beacon.clone(), src);
        let first = rx.try_recv();
        assert!(matches!(first, Ok(CoreEvent::WifiSyncStatusChanged(_))));

        // Identical heartbeat beacon should silently refresh last_seen_ms without emitting UI event.
        core.record_discovered_beacon(beacon, src);
        assert!(rx.try_recv().is_err());

        core.stop_wifi_sync();
    }
}
