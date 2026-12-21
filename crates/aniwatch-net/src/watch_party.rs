use std::net::SocketAddr;
use std::time::Duration;

use aniwatch_types::{
    PartyChatMessage, PartyConnectionPath, PartyControlMode, PartyMediaTarget, PartyMember,
    PartyPlaybackAction, PartyPlaybackState, WatchPartyInvite, MAX_PARTY_DIRECT_ADDRS,
};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::{Endpoint, EndpointAddr, PublicKey, RelayUrl};
pub use iroh::endpoint::{Connection as PartyConnection, ConnectionError as PartyConnectionError};
pub use iroh::Endpoint as PartyEndpoint;
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::error::NetError;

pub const WATCH_PARTY_ALPN: &[u8] = b"aniwatch/party/1";
pub const WATCH_PARTY_PROTOCOL_VERSION: u8 = 1;
pub const MAX_PARTY_FRAME_BYTES: usize = 32 * 1024;

/// Configuration for binding an `iroh` Watch Party endpoint.
#[derive(Debug, Clone, Copy)]
pub struct PartyEndpointConfig {
    /// When `true`, disables public relays (used in deterministic localhost integration tests).
    pub local_only: bool,
    /// Maximum time to wait for relay registration before returning an invite.
    pub online_timeout: Duration,
}

impl Default for PartyEndpointConfig {
    fn default() -> Self {
        Self {
            local_only: false,
            online_timeout: Duration::from_secs(8),
        }
    }
}

/// Wire message exchanged over the bidirectional QUIC stream inside a Watch Party lobby.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PartyWireMsg {
    Hello {
        version: u8,
        room_secret: [u8; 16],
        nickname: SmolStr,
    },
    Welcome {
        peer_id: SmolStr,
        control_mode: PartyControlMode,
        playback: PartyPlaybackState,
        members: Vec<PartyMember>,
        recent_messages: Vec<PartyChatMessage>,
        host_now_ms: i64,
    },
    Rejected {
        reason: SmolStr,
    },
    StateSync {
        control_mode: PartyControlMode,
        playback: PartyPlaybackState,
        members: Vec<PartyMember>,
        host_now_ms: i64,
        force_seek: bool,
        reason: SmolStr,
    },
    PlaybackAction(PartyPlaybackAction),
    Buffering {
        buffering: bool,
    },
    ChatSend {
        text: SmolStr,
    },
    ChatBroadcast(PartyChatMessage),
    Ping {
        client_send_ms: i64,
    },
    Pong {
        client_send_ms: i64,
        host_now_ms: i64,
    },
    Leave,
}

/// Generates a cryptographically secure 16-byte room secret.
pub fn random_room_secret() -> Result<[u8; 16], NetError> {
    let mut secret = [0u8; 16];
    getrandom::getrandom(&mut secret)
        .map_err(|_| NetError::Transport(SmolStr::new_static("rng failed")))?;
    Ok(secret)
}

/// Constant-time comparison for 16-byte room secrets.
#[must_use]
pub fn constant_time_eq_16(a: &[u8; 16], b: &[u8; 16]) -> bool {
    let mut diff = 0u8;
    for i in 0..16 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Binds an `iroh` QUIC endpoint configured for Watch Party ALPN negotiation.
pub async fn bind_party_endpoint(cfg: &PartyEndpointConfig) -> Result<Endpoint, NetError> {
    if cfg.local_only {
        Endpoint::builder(iroh::endpoint::presets::Minimal)
            .alpns(vec![WATCH_PARTY_ALPN.to_vec()])
            .bind()
            .await
            .map_err(|e| NetError::Transport(SmolStr::from(format!("iroh bind failed: {e}"))))
    } else {
        let ep = Endpoint::builder(iroh::endpoint::presets::N0)
            .alpns(vec![WATCH_PARTY_ALPN.to_vec()])
            .bind()
            .await
            .map_err(|e| NetError::Transport(SmolStr::from(format!("iroh bind failed: {e}"))))?;
        let _ = tokio::time::timeout(cfg.online_timeout, ep.online()).await;
        Ok(ep)
    }
}

/// Builds a shareable [`WatchPartyInvite`] from a bound local endpoint.
#[must_use]
pub fn invite_from_endpoint(
    ep: &Endpoint,
    room_secret: [u8; 16],
    media: Option<&PartyMediaTarget>,
    local_only: bool,
) -> WatchPartyInvite {
    let addr = ep.addr();
    let host_id = *addr.id.as_bytes();
    let relay_url = addr
        .relay_urls()
        .next()
        .map(|u| SmolStr::from(u.to_string()));

    let mut non_loopback = Vec::new();
    let mut loopback = Vec::new();
    for ip in addr.ip_addrs() {
        if ip.ip().is_unspecified() {
            continue;
        }
        if ip.ip().is_loopback() {
            loopback.push(*ip);
        } else {
            non_loopback.push(*ip);
        }
    }

    let mut direct_addrs = Vec::with_capacity(MAX_PARTY_DIRECT_ADDRS);
    if local_only {
        for ip in loopback.into_iter().chain(non_loopback) {
            if direct_addrs.len() >= MAX_PARTY_DIRECT_ADDRS {
                break;
            }
            direct_addrs.push(SmolStr::from(ip.to_string()));
        }
    } else {
        for ip in non_loopback {
            if direct_addrs.len() >= MAX_PARTY_DIRECT_ADDRS {
                break;
            }
            direct_addrs.push(SmolStr::from(ip.to_string()));
        }
        if direct_addrs.is_empty() && relay_url.is_none() {
            for ip in loopback {
                if direct_addrs.len() >= MAX_PARTY_DIRECT_ADDRS {
                    break;
                }
                direct_addrs.push(SmolStr::from(ip.to_string()));
            }
        }
    }

    WatchPartyInvite {
        host_id,
        room_secret,
        relay_url,
        direct_addrs: direct_addrs.into_boxed_slice(),
        media_id: media.map(|m| m.media_id),
        mal_id: media.and_then(|m| m.mal_id),
        episode: media.map(|m| m.episode),
    }
}

/// Reconstructs an [`EndpointAddr`] from a decoded [`WatchPartyInvite`].
pub fn endpoint_addr_from_invite(invite: &WatchPartyInvite) -> Result<EndpointAddr, NetError> {
    let key = PublicKey::from_bytes(&invite.host_id)
        .map_err(|e| NetError::Transport(SmolStr::from(format!("invalid host key: {e}"))))?;
    let mut addr = EndpointAddr::new(key);
    if let Some(ref raw_relay) = invite.relay_url {
        let relay: RelayUrl = raw_relay
            .as_str()
            .parse()
            .map_err(|_| NetError::InvalidUrl("invalid watch party relay URL"))?;
        addr = addr.with_relay_url(relay);
    }
    for raw_ip in invite.direct_addrs.iter() {
        if let Ok(sock) = raw_ip.as_str().parse::<SocketAddr>() {
            addr = addr.with_ip_addr(sock);
        }
    }
    Ok(addr)
}

/// Classifies the currently active `iroh` transport path for UI display.
#[must_use]
pub fn detect_connection_path(conn: &Connection) -> PartyConnectionPath {
    let paths = conn.paths();
    for p in paths.iter() {
        if !p.is_selected() {
            continue;
        }
        if p.is_relay() {
            return PartyConnectionPath::Relay;
        }
        if p.is_ip() {
            return if matches!(p.remote_addr(), iroh::TransportAddr::Ip(ip) if ip.ip().is_loopback())
            {
                PartyConnectionPath::Local
            } else {
                PartyConnectionPath::Direct
            };
        }
    }
    PartyConnectionPath::Unknown
}

/// Sends a length-prefixed `postcard` frame over a QUIC send stream.
pub async fn send_party_msg(stream: &mut SendStream, msg: &PartyWireMsg) -> Result<(), NetError> {
    let payload = postcard::to_allocvec(msg)
        .map_err(|e| NetError::Decode(SmolStr::from(format!("party encode failed: {e}"))))?;
    if payload.len() > MAX_PARTY_FRAME_BYTES {
        return Err(NetError::ResponseTooLarge {
            limit: MAX_PARTY_FRAME_BYTES,
        });
    }
    let len = u32::try_from(payload.len()).map_err(|_| NetError::ResponseTooLarge {
        limit: MAX_PARTY_FRAME_BYTES,
    })?;
    stream
        .write_all(&len.to_be_bytes())
        .await
        .map_err(|e| NetError::Transport(SmolStr::from(format!("party write len failed: {e}"))))?;
    stream
        .write_all(&payload)
        .await
        .map_err(|e| NetError::Transport(SmolStr::from(format!("party write body failed: {e}"))))?;
    Ok(())
}

/// Reads a length-prefixed `postcard` frame from a QUIC receive stream.
/// Returns `Ok(None)` on clean EOF before the frame header.
pub async fn recv_party_msg(stream: &mut RecvStream) -> Result<Option<PartyWireMsg>, NetError> {
    let mut header = [0u8; 4];
    match stream.read_exact(&mut header).await {
        Ok(()) => {}
        Err(iroh::endpoint::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(e) => {
            return Err(NetError::Transport(SmolStr::from(format!(
                "party read len failed: {e}"
            ))))
        }
    }
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 || len > MAX_PARTY_FRAME_BYTES {
        return Err(NetError::ResponseTooLarge {
            limit: MAX_PARTY_FRAME_BYTES,
        });
    }
    let mut buf = vec![0u8; len];
    stream
        .read_exact(&mut buf)
        .await
        .map_err(|e| NetError::Transport(SmolStr::from(format!("party read body failed: {e}"))))?;
    let msg = postcard::from_bytes(&buf)
        .map_err(|e| NetError::Decode(SmolStr::from(format!("party decode failed: {e}"))))?;
    Ok(Some(msg))
}

/// Formats the leading bytes of an `iroh` [`PublicKey`] as a compact 12-char hex peer id.
#[must_use]
pub fn short_peer_id(key: &PublicKey) -> SmolStr {
    let bytes = key.as_bytes();
    let mut out = String::with_capacity(12);
    for b in &bytes[..6] {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    SmolStr::from(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_secret_compare() {
        let a = [0x42u8; 16];
        let b = [0x42u8; 16];
        let mut c = a;
        c[15] ^= 1;
        assert!(constant_time_eq_16(&a, &b));
        assert!(!constant_time_eq_16(&a, &c));
    }

    #[tokio::test]
    async fn local_iroh_host_guest_framed_roundtrip() {
        let cfg = PartyEndpointConfig {
            local_only: true,
            online_timeout: Duration::from_secs(2),
        };
        let host = bind_party_endpoint(&cfg).await.expect("bind host");
        let secret = [0xabu8; 16];
        let invite = invite_from_endpoint(&host, secret, None, true);
        let addr = endpoint_addr_from_invite(&invite).expect("reconstruct addr");

        let host_ep = host.clone();
        let server = tokio::spawn(async move {
            let incoming = host_ep.accept().await.expect("incoming");
            let conn = incoming.await.expect("accept conn");
            let (mut send, mut recv) = conn.accept_bi().await.expect("accept bi");
            let hello = recv_party_msg(&mut recv).await.expect("recv").expect("msg");
            match hello {
                PartyWireMsg::Hello {
                    version,
                    room_secret,
                    nickname,
                } => {
                    assert_eq!(version, WATCH_PARTY_PROTOCOL_VERSION);
                    assert!(constant_time_eq_16(&room_secret, &secret));
                    assert_eq!(nickname.as_str(), "Тест");
                }
                other => panic!("unexpected msg: {other:?}"),
            }
            send_party_msg(
                &mut send,
                &PartyWireMsg::Pong {
                    client_send_ms: 100,
                    host_now_ms: 150,
                },
            )
            .await
            .expect("send pong");
            send.finish().expect("finish");
            let _ = conn.closed().await;
        });

        let guest = bind_party_endpoint(&cfg).await.expect("bind guest");
        let conn = guest
            .connect(addr, WATCH_PARTY_ALPN)
            .await
            .expect("connect");
        let (mut send, mut recv) = conn.open_bi().await.expect("open bi");
        send_party_msg(
            &mut send,
            &PartyWireMsg::Hello {
                version: WATCH_PARTY_PROTOCOL_VERSION,
                room_secret: secret,
                nickname: SmolStr::new_static("Тест"),
            },
        )
        .await
        .expect("send hello");
        let reply = recv_party_msg(&mut recv)
            .await
            .expect("recv reply")
            .expect("pong");
        match reply {
            PartyWireMsg::Pong {
                client_send_ms,
                host_now_ms,
            } => {
                assert_eq!(client_send_ms, 100);
                assert_eq!(host_now_ms, 150);
            }
            other => panic!("unexpected reply: {other:?}"),
        }
        conn.close(0u32.into(), b"done");
        server.await.expect("server join");
        guest.close().await;
        host.close().await;
    }
}
