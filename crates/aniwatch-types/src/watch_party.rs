use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::ids::{MalId, MediaId};
use crate::video::VideoSourceKind;

pub const MAX_PARTY_MEMBERS: usize = 16;
pub const MAX_PARTY_CHAT_MESSAGES: usize = 200;
pub const MAX_PARTY_NICKNAME_BYTES: usize = 32;
pub const MAX_PARTY_CHAT_BYTES: usize = 500;
pub const MAX_PARTY_DIRECT_ADDRS: usize = 4;

/// Role of the local participant inside a Watch Party lobby.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum PartyRole {
    Host = 0,
    #[default]
    Guest = 1,
}

/// Playback control permissions inside a Watch Party lobby.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum PartyControlMode {
    #[default]
    Everyone = 0,
    HostOnly = 1,
}

/// Connection lifecycle state of the Watch Party transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum PartyConnectionState {
    #[default]
    Idle = 0,
    Starting = 1,
    Connecting = 2,
    Connected = 3,
    Reconnecting = 4,
    Error = 5,
}

/// Active transport path reported by `iroh`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum PartyConnectionPath {
    #[default]
    Unknown = 0,
    Direct = 1,
    Relay = 2,
    Local = 3,
}

/// Shareable invite payload encoded inside a Watch Party magic link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchPartyInvite {
    pub host_id: [u8; 32],
    pub room_secret: [u8; 16],
    pub relay_url: Option<SmolStr>,
    pub direct_addrs: Box<[SmolStr]>,
    pub media_id: Option<MediaId>,
    pub mal_id: Option<MalId>,
    pub episode: Option<u16>,
}

/// Synchronized anime/episode identity (without IP-bound stream URLs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyMediaTarget {
    pub media_id: MediaId,
    pub mal_id: Option<MalId>,
    pub title: SmolStr,
    pub episode: u16,
    pub source: VideoSourceKind,
    pub translation_id: SmolStr,
    pub translation_name: SmolStr,
}

/// Host-authoritative anchor state for deterministic playback sync.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyPlaybackState {
    pub seq: u64,
    pub media: Option<PartyMediaTarget>,
    pub playing: bool,
    pub anchor_pos_ms: u64,
    pub anchor_room_ms: i64,
    pub speed_x100: u16,
    pub waiting_for_peer: Option<SmolStr>,
}

impl Default for PartyPlaybackState {
    fn default() -> Self {
        Self {
            seq: 0,
            media: None,
            playing: false,
            anchor_pos_ms: 0,
            anchor_room_ms: 0,
            speed_x100: 100,
            waiting_for_peer: None,
        }
    }
}

impl PartyPlaybackState {
    /// Computes the authoritative playback position at `now_room_ms`.
    #[must_use]
    pub fn expected_position_ms(&self, now_room_ms: i64) -> u64 {
        if !self.playing || self.waiting_for_peer.is_some() {
            return self.anchor_pos_ms;
        }
        let elapsed = now_room_ms.saturating_sub(self.anchor_room_ms).max(0) as u64;
        let speed = u64::from(self.speed_x100.clamp(25, 300));
        self.anchor_pos_ms
            .saturating_add(elapsed.saturating_mul(speed) / 100)
    }
}

/// Participant metadata shown in the lobby UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyMember {
    pub peer_id: SmolStr,
    pub nickname: SmolStr,
    pub role: PartyRole,
    pub buffering: bool,
    pub rtt_ms: Option<u32>,
    pub is_self: bool,
}

/// A single chat or system event message in the Watch Party lobby.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyChatMessage {
    pub id: u64,
    pub sender_id: SmolStr,
    pub sender_name: SmolStr,
    pub text: SmolStr,
    pub timestamp_ms: u64,
    pub system: bool,
}

/// Immutable UI snapshot of the current Watch Party lobby.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchPartySnapshot {
    pub active: bool,
    pub role: PartyRole,
    pub state: PartyConnectionState,
    pub path: PartyConnectionPath,
    pub control_mode: PartyControlMode,
    pub invite_url: Option<Box<str>>,
    pub self_nickname: SmolStr,
    pub clock_offset_ms: i64,
    pub playback: PartyPlaybackState,
    pub members: Box<[PartyMember]>,
    pub messages: Box<[PartyChatMessage]>,
    pub last_error: Option<SmolStr>,
}

impl Default for WatchPartySnapshot {
    fn default() -> Self {
        Self {
            active: false,
            role: PartyRole::Guest,
            state: PartyConnectionState::Idle,
            path: PartyConnectionPath::Unknown,
            control_mode: PartyControlMode::Everyone,
            invite_url: None,
            self_nickname: SmolStr::new_static("Зритель"),
            clock_offset_ms: 0,
            playback: PartyPlaybackState::default(),
            members: Box::new([]),
            messages: Box::new([]),
            last_error: None,
        }
    }
}

/// Request to create and host a new Watch Party lobby.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateWatchPartyRequest {
    pub nickname: SmolStr,
    pub control_mode: PartyControlMode,
    pub initial_media: Option<PartyMediaTarget>,
    pub initial_pos_ms: u64,
    pub initial_playing: bool,
    pub speed_x100: u16,
}

/// Request to join an existing Watch Party lobby from an invite payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinWatchPartyRequest {
    pub invite: WatchPartyInvite,
    pub nickname: SmolStr,
}

/// Playback action emitted by a local user and forwarded to the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartyPlaybackAction {
    Play {
        pos_ms: u64,
    },
    Pause {
        pos_ms: u64,
    },
    Seek {
        pos_ms: u64,
    },
    SetSpeed {
        speed_x100: u16,
        pos_ms: u64,
    },
    SwitchMedia {
        media: Box<PartyMediaTarget>,
        pos_ms: u64,
        playing: bool,
    },
}

/// Imperative playback sync instruction delivered from core to UI players.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartySyncDirective {
    pub seq: u64,
    pub media: Option<PartyMediaTarget>,
    pub should_play: bool,
    pub target_pos_ms: u64,
    pub speed_x100: u16,
    pub force_seek: bool,
    pub reason: SmolStr,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_position_respects_pause_buffering_and_speed() {
        let mut st = PartyPlaybackState {
            seq: 1,
            media: None,
            playing: false,
            anchor_pos_ms: 10_000,
            anchor_room_ms: 1_000,
            speed_x100: 150,
            waiting_for_peer: None,
        };
        assert_eq!(st.expected_position_ms(5_000), 10_000);

        st.playing = true;
        assert_eq!(st.expected_position_ms(3_000), 13_000);
        assert_eq!(st.expected_position_ms(500), 10_000);

        st.waiting_for_peer = Some(SmolStr::new_static("Гость"));
        assert_eq!(st.expected_position_ms(9_000), 10_000);
    }
}
