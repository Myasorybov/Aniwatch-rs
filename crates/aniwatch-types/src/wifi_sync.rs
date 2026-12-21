use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::ids::ValidationError;

/// Validated 6-digit ASCII numeric pairing PIN for Wi-Fi sync.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct WifiPin(SmolStr);

impl WifiPin {
    pub const LEN: usize = 6;

    #[inline]
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl TryFrom<&str> for WifiPin {
    type Error = ValidationError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        let trimmed = value.trim();
        if trimmed.len() != Self::LEN {
            return Err(ValidationError::InvalidFormat("wifi_pin"));
        }
        if !trimmed.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ValidationError::InvalidFormat("wifi_pin"));
        }
        Ok(Self(SmolStr::new(trimmed)))
    }
}

impl TryFrom<String> for WifiPin {
    type Error = ValidationError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
}

impl From<WifiPin> for String {
    fn from(pin: WifiPin) -> Self {
        pin.0.to_string()
    }
}

impl std::fmt::Display for WifiPin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.as_str())
    }
}

/// Platform advertised by a peer on the local Wi-Fi network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum WifiDevicePlatform {
    Desktop = 0,
    Android = 1,
    #[default]
    Unknown = 2,
}

impl WifiDevicePlatform {
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "android") {
            Self::Android
        } else {
            Self::Desktop
        }
    }

    #[must_use]
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            0 => Self::Desktop,
            1 => Self::Android,
            _ => Self::Unknown,
        }
    }
}

/// Persisted Wi-Fi sync configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiSyncConfig {
    pub enabled: bool,
    pub device_name: SmolStr,
    pub auto_sync: bool,
    pub sync_downloads: bool,
}

impl Default for WifiSyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            device_name: default_device_name(),
            auto_sync: true,
            sync_downloads: false,
        }
    }
}

fn default_device_name() -> SmolStr {
    if cfg!(target_os = "android") {
        SmolStr::new_static("Android")
    } else if cfg!(target_os = "windows") {
        SmolStr::new_static("Windows PC")
    } else if cfg!(target_os = "macos") {
        SmolStr::new_static("Mac")
    } else {
        SmolStr::new_static("Linux PC")
    }
}

/// Active server-side pairing window shown to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiPairingSession {
    pub pin: SmolStr,
    pub expires_at_ms: u64,
    pub local_addr: SmolStr,
    pub port: u16,
}

/// Peer discovered on the local Wi-Fi network via UDP beacons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiDiscoveredPeer {
    pub device_id: SmolStr,
    pub device_name: SmolStr,
    pub addr: SmolStr,
    pub port: u16,
    pub platform: WifiDevicePlatform,
    pub pairing_open: bool,
    pub paired: bool,
    pub last_seen_ms: u64,
}

/// Persistently paired peer stored in SQLite (secret stays inside `aniwatch-store`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiPairedPeer {
    pub device_id: SmolStr,
    pub device_name: SmolStr,
    pub last_addr: Option<SmolStr>,
    pub last_synced_at_ms: Option<u64>,
    pub paired_at_ms: u64,
    pub online: bool,
    pub remote_downloads_count: u32,
}

/// Live progress snapshot while transferring downloaded episode files over Wi-Fi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiTransferProgress {
    pub peer_name: SmolStr,
    pub media_title: SmolStr,
    pub episode: u16,
    pub completed_files: u32,
    pub total_files: u32,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
}

/// Summary emitted after a completed Wi-Fi sync session with a peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiSyncSummary {
    pub peer_device_id: SmolStr,
    pub peer_name: SmolStr,
    pub collection_imported: u32,
    pub collection_pushed: u32,
    pub history_imported: u32,
    pub tags_merged: u32,
    pub translations_merged: u32,
    pub settings_updated: bool,
    pub downloads_transferred: u32,
    pub synced_at_ms: u64,
}

/// Full immutable UI snapshot of the Wi-Fi sync engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiSyncSnapshot {
    pub config: WifiSyncConfig,
    pub running: bool,
    pub device_id: SmolStr,
    pub local_ip: Option<SmolStr>,
    pub listen_port: u16,
    pub pairing: Option<WifiPairingSession>,
    pub discovered_peers: Box<[WifiDiscoveredPeer]>,
    pub paired_peers: Box<[WifiPairedPeer]>,
    pub syncing: bool,
    pub transfer: Option<WifiTransferProgress>,
    pub last_summary: Option<WifiSyncSummary>,
    pub last_error: Option<SmolStr>,
}

impl Default for WifiSyncSnapshot {
    fn default() -> Self {
        Self {
            config: WifiSyncConfig::default(),
            running: false,
            device_id: SmolStr::default(),
            local_ip: None,
            listen_port: 0,
            pairing: None,
            discovered_peers: Box::new([]),
            paired_peers: Box::new([]),
            syncing: false,
            transfer: None,
            last_summary: None,
            last_error: None,
        }
    }
}

/// Cross-device portable player preferences synced between Desktop and Android.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortablePlayerPrefs {
    pub auto_skip_ending: bool,
    pub auto_next_on_ending: bool,
    pub hud_auto_hide_ms: u32,
    pub preferred_audio_lang: Option<SmolStr>,
    pub preferred_sub_lang: Option<SmolStr>,
    pub sub_scale_pct: u16,
    pub sub_pos: u8,
    pub sub_delay_ms: i32,
    pub audio_normalize: bool,
    pub remember_volume: bool,
    pub remember_speed: bool,
    pub source_priority: u8,
    pub auto_fallback_source: bool,
    pub airing_notifications: bool,
    pub hide_fillers_default: bool,
}

impl Default for PortablePlayerPrefs {
    fn default() -> Self {
        Self {
            auto_skip_ending: false,
            auto_next_on_ending: false,
            hud_auto_hide_ms: 2500,
            preferred_audio_lang: None,
            preferred_sub_lang: None,
            sub_scale_pct: 100,
            sub_pos: 100,
            sub_delay_ms: 0,
            audio_normalize: false,
            remember_volume: true,
            remember_speed: true,
            source_priority: 0,
            auto_fallback_source: true,
            airing_notifications: true,
            hide_fillers_default: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_pin_accepts_six_ascii_digits_and_trims() {
        let pin = WifiPin::try_from(" 012345 ").expect("valid pin");
        assert_eq!(pin.as_str(), "012345");
        assert_eq!(String::from(pin), "012345");
    }

    #[test]
    fn wifi_pin_rejects_invalid_inputs() {
        assert!(WifiPin::try_from("").is_err());
        assert!(WifiPin::try_from("12345").is_err());
        assert!(WifiPin::try_from("1234567").is_err());
        assert!(WifiPin::try_from("12345a").is_err());
        assert!(WifiPin::try_from("12 456").is_err());
    }

    #[test]
    fn wifi_device_platform_roundtrip() {
        assert_eq!(WifiDevicePlatform::from_u8(0), WifiDevicePlatform::Desktop);
        assert_eq!(WifiDevicePlatform::from_u8(1), WifiDevicePlatform::Android);
        assert_eq!(WifiDevicePlatform::from_u8(2), WifiDevicePlatform::Unknown);
        assert_eq!(WifiDevicePlatform::from_u8(99), WifiDevicePlatform::Unknown);
    }
}
