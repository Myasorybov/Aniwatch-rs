use aniwatch_types::video::VideoSourceKind;
use aniwatch_types::{AppSettings, MediaId};
use rusqlite::{params, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::error::StoreError;

use super::{SqliteStore, StoredProxyConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPlayerState {
    pub volume: u8,
    pub muted: bool,
    pub speed_x100: u16,
}

impl Default for StoredPlayerState {
    fn default() -> Self {
        Self {
            volume: 100,
            muted: false,
            speed_x100: 100,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPlayerExtraPrefs {
    pub auto_skip_ending: bool,
    pub hud_auto_hide_ms: u32,
    pub preferred_audio_lang: Option<SmolStr>,
    pub preferred_sub_lang: Option<SmolStr>,
    pub auto_next_on_ending: bool,
}

impl Default for StoredPlayerExtraPrefs {
    fn default() -> Self {
        Self {
            auto_skip_ending: false,
            hud_auto_hide_ms: 2500,
            preferred_audio_lang: None,
            preferred_sub_lang: None,
            auto_next_on_ending: false,
        }
    }
}

// The unversioned postcard layout starts with `auto_skip_ending` (bool: 0 or 1).
const PLAYER_EXTRA_PREFS_VERSION: u8 = 2;

fn decode_player_extra_prefs(blob: &[u8]) -> postcard::Result<StoredPlayerExtraPrefs> {
    if let [PLAYER_EXTRA_PREFS_VERSION, payload @ ..] = blob {
        return postcard::from_bytes(payload);
    }

    #[derive(Deserialize)]
    struct LegacyPlayerExtraPrefs {
        auto_skip_ending: bool,
        hud_auto_hide_ms: u32,
        preferred_audio_lang: Option<SmolStr>,
        preferred_sub_lang: Option<SmolStr>,
    }

    let old: LegacyPlayerExtraPrefs = postcard::from_bytes(blob)?;
    Ok(StoredPlayerExtraPrefs {
        auto_skip_ending: old.auto_skip_ending,
        hud_auto_hide_ms: old.hud_auto_hide_ms,
        preferred_audio_lang: old.preferred_audio_lang,
        preferred_sub_lang: old.preferred_sub_lang,
        auto_next_on_ending: false,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StoredWindowSize {
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMediaTranslation {
    pub source: VideoSourceKind,
    pub translation_id: SmolStr,
}

/// Advanced player, source priority, Discord RPC, and notification preferences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredPlayerAdvancedPrefs {
    pub sub_scale_pct: u16,
    pub sub_pos: u8,
    pub sub_delay_ms: i32,
    pub audio_normalize: bool,
    pub remember_volume: bool,
    pub remember_speed: bool,
    /// `0` = AniLiberty -> Kodik, `1` = Kodik -> AniLiberty
    pub source_priority: u8,
    pub auto_fallback_source: bool,
    pub discord_rpc_enabled: bool,
    pub discord_rpc_hide_adult: bool,
    pub airing_notifications: bool,
    pub hide_fillers_default: bool,
}

impl Default for StoredPlayerAdvancedPrefs {
    fn default() -> Self {
        Self {
            sub_scale_pct: 100,
            sub_pos: 100,
            sub_delay_ms: 0,
            audio_normalize: false,
            remember_volume: true,
            remember_speed: true,
            source_priority: 0,
            auto_fallback_source: true,
            discord_rpc_enabled: false,
            discord_rpc_hide_adult: true,
            airing_notifications: true,
            hide_fillers_default: false,
        }
    }
}

// The two unversioned postcard layouts start with a bool (0 or 1).
// Tag new writes so deleting a field cannot silently shift subsequent values.
const APP_SETTINGS_VERSION: u8 = 3;

fn decode_app_settings(blob: &[u8]) -> postcard::Result<AppSettings> {
    if let [APP_SETTINGS_VERSION, payload @ ..] = blob {
        return postcard::from_bytes(payload);
    }

    #[derive(Deserialize)]
    struct LegacySettings {
        prefer_russian_titles: bool,
        _obsolete_cover_flag: bool,
        auto_skip_opening: bool,
        auto_next_episode: bool,
        cover_cache_budget_mib: u16,
        max_concurrent_images: u8,
        preferred_quality: u16,
        catalog_source: aniwatch_types::CatalogSource,
        theme_skin: aniwatch_types::ThemeSkin,
        player_upscale: aniwatch_types::PlayerUpscaleMode,
    }

    let (old, tail) = postcard::take_from_bytes::<LegacySettings>(blob)?;
    let censorship_enabled = match tail {
        [] => true, // V1 predates this setting.
        [_] => postcard::from_bytes(tail)?,
        _ => return Err(postcard::Error::DeserializeBadEncoding),
    };
    Ok(AppSettings {
        prefer_russian_titles: old.prefer_russian_titles,
        auto_skip_opening: old.auto_skip_opening,
        auto_next_episode: old.auto_next_episode,
        cover_cache_budget_mib: old.cover_cache_budget_mib,
        max_concurrent_images: old.max_concurrent_images,
        preferred_quality: old.preferred_quality,
        catalog_source: old.catalog_source,
        theme_skin: old.theme_skin,
        player_upscale: old.player_upscale,
        censorship_enabled,
    })
}

impl SqliteStore {
    /// Non-generic raw read from `settings_kv`.
    pub fn get_setting_raw(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let conn = self.read_conn();
        let mut stmt =
            conn.prepare_cached("SELECT value_blob FROM settings_kv WHERE key = ?1")?;
        stmt.query_row(params![key], |r| r.get(0))
            .optional()
            .map_err(Into::into)
    }

    /// Non-generic raw write to `settings_kv`.
    pub fn set_setting_raw(
        &self,
        key: &str,
        blob: &[u8],
        now_ms: u64,
    ) -> Result<(), StoreError> {
        if key.is_empty() {
            return Err(StoreError::InvalidKey("empty setting key"));
        }
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO settings_kv (key, value_blob, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
                 value_blob = excluded.value_blob,
                 updated_at_ms = excluded.updated_at_ms",
        )?;
        stmt.execute(params![key, blob, now_i64])?;
        Ok(())
    }

    /// Reads a typed setting from `settings_kv`.
    pub fn get_setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, StoreError> {
        let blob = self.get_setting_raw(key)?;
        blob.map(|b| Ok(postcard::from_bytes(&b)?)).transpose()
    }

    /// Writes a typed setting to `settings_kv`.
    pub fn set_setting<T: Serialize>(
        &self,
        key: &str,
        value: &T,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        if key.is_empty() {
            return Err(StoreError::InvalidKey("empty setting key"));
        }
        let blob = postcard::to_allocvec(value)?;
        self.set_setting_raw(key, &blob, now_ms)
    }

    fn evict_corrupt_setting(&self, key: &str, err: &postcard::Error) -> Result<(), StoreError> {
        tracing::warn!(
            key,
            error = %err,
            "evicting incompatible or corrupt settings_kv entry"
        );
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("DELETE FROM settings_kv WHERE key = ?1")?;
        stmt.execute(params![key])?;
        Ok(())
    }

    /// Loads `AppSettings` or returns `AppSettings::default()`.
    pub fn get_app_settings(&self) -> Result<AppSettings, StoreError> {
        let Some(blob) = self.get_setting_raw("app_settings")? else {
            return Ok(AppSettings::default());
        };
        match decode_app_settings(&blob) {
            Ok(settings) => Ok(settings),
            Err(err) => {
                self.evict_corrupt_setting("app_settings", &err)?;
                Ok(AppSettings::default())
            }
        }
    }

    /// Persists `AppSettings`.
    pub fn set_app_settings(&self, settings: &AppSettings, now_ms: u64) -> Result<(), StoreError> {
        self.set_setting("app_settings", &(APP_SETTINGS_VERSION, settings), now_ms)
    }

    /// Loads persisted `StoredProxyConfig` from `settings_kv`, decrypting its password via `TokenVault`.
    pub fn get_proxy_config(&self) -> Result<StoredProxyConfig, StoreError> {
        let mut cfg = match self.get_setting::<StoredProxyConfig>("proxy_config") {
            Ok(Some(cfg)) => cfg,
            Ok(None) => return Ok(StoredProxyConfig::default()),
            Err(StoreError::Serialization(err)) => {
                self.evict_corrupt_setting("proxy_config", &err)?;
                return Ok(StoredProxyConfig::default());
            }
            Err(err) => return Err(err),
        };
        if let Some(enc) = self.get_setting_raw("proxy_password_enc")? {
            match self.vault.decrypt(&enc) {
                Ok(mut raw) => {
                    if let Ok(pw) = std::str::from_utf8(&raw) {
                        cfg.password = Some(SmolStr::from(pw));
                    }
                    raw.fill(0);
                }
                Err(err) => {
                    tracing::warn!(error = %err, "failed to decrypt proxy password");
                }
            }
        }
        Ok(cfg)
    }

    /// Persists `StoredProxyConfig` in `settings_kv` with password encrypted in `TokenVault`.
    pub fn set_proxy_config(
        &self,
        config: &StoredProxyConfig,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        let sanitized = StoredProxyConfig {
            mode: config.mode,
            url: config.url.clone(),
            username: config.username.clone(),
            password: None,
        };
        self.set_setting("proxy_config", &sanitized, now_ms)?;
        match config.password.as_deref().filter(|s| !s.is_empty()) {
            Some(pw) => {
                let enc = self.vault.encrypt(pw.as_bytes());
                self.set_setting_raw("proxy_password_enc", &enc, now_ms)?;
            }
            None => {
                let conn = self.conn.lock();
                let mut stmt = conn.prepare_cached(
                    "DELETE FROM settings_kv WHERE key = 'proxy_password_enc'",
                )?;
                stmt.execute([])?;
            }
        }
        Ok(())
    }

    /// Loads preferred Shikimori mirror domain from `settings_kv`.
    pub fn get_shiki_mirror(&self) -> Result<Option<SmolStr>, StoreError> {
        match self.get_setting::<SmolStr>("shiki_mirror") {
            Ok(val) => Ok(val.filter(|s| !s.is_empty())),
            Err(StoreError::Serialization(err)) => {
                self.evict_corrupt_setting("shiki_mirror", &err)?;
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    /// Persists or clears preferred Shikimori mirror domain in `settings_kv`.
    pub fn set_shiki_mirror(&self, mirror: Option<&str>, now_ms: u64) -> Result<(), StoreError> {
        match mirror.map(str::trim).filter(|s| !s.is_empty()) {
            Some(domain) => self.set_setting("shiki_mirror", &SmolStr::new(domain), now_ms),
            None => {
                let conn = self.conn.lock();
                let mut stmt =
                    conn.prepare_cached("DELETE FROM settings_kv WHERE key = 'shiki_mirror'")?;
                stmt.execute([])?;
                Ok(())
            }
        }
    }

    /// Reads persisted rate-limit backoff `(pause_until_ms, fail_streak)` for a source.
    pub fn get_rate_limit(&self, source: &str) -> Result<Option<(u64, u32)>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT pause_until_ms, fail_streak FROM rate_limit_state WHERE source = ?1",
        )?;
        let row: Option<(i64, i64)> = stmt
            .query_row(params![source], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        Ok(row.map(|(until, streak)| {
            (
                u64::try_from(until).unwrap_or(0),
                u32::try_from(streak).unwrap_or(0),
            )
        }))
    }

    /// Persists rate-limit backoff state for a source.
    pub fn set_rate_limit(
        &self,
        source: &str,
        pause_until_ms: u64,
        fail_streak: u32,
    ) -> Result<(), StoreError> {
        if source.is_empty() {
            return Err(StoreError::InvalidKey("empty rate_limit source"));
        }
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO rate_limit_state (source, pause_until_ms, fail_streak)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(source) DO UPDATE SET
                 pause_until_ms = excluded.pause_until_ms,
                 fail_streak = excluded.fail_streak",
        )?;
        stmt.execute(params![
            source,
            i64::try_from(pause_until_ms).unwrap_or(i64::MAX),
            i64::from(fail_streak)
        ])?;
        Ok(())
    }

    /// Loads persisted player volume, mute, and playback speed.
    pub fn get_player_state(&self) -> Result<StoredPlayerState, StoreError> {
        match self.get_setting("player_state") {
            Ok(Some(state)) => Ok(state),
            Ok(None) => Ok(StoredPlayerState::default()),
            Err(StoreError::Serialization(err)) => {
                self.evict_corrupt_setting("player_state", &err)?;
                Ok(StoredPlayerState::default())
            }
            Err(err) => Err(err),
        }
    }

    /// Persists player volume, mute, and playback speed.
    pub fn set_player_state(
        &self,
        state: &StoredPlayerState,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        self.set_setting("player_state", state, now_ms)
    }

    /// Loads extra player preferences (auto-skip ending, auto-next on ending, HUD timeout, preferred track langs).
    pub fn get_player_extra_prefs(&self) -> Result<StoredPlayerExtraPrefs, StoreError> {
        let Some(blob) = self.get_setting_raw("player_extra_prefs")? else {
            return Ok(StoredPlayerExtraPrefs::default());
        };
        match decode_player_extra_prefs(&blob) {
            Ok(prefs) => Ok(prefs),
            Err(err) => {
                self.evict_corrupt_setting("player_extra_prefs", &err)?;
                Ok(StoredPlayerExtraPrefs::default())
            }
        }
    }

    /// Persists extra player preferences.
    pub fn set_player_extra_prefs(
        &self,
        prefs: &StoredPlayerExtraPrefs,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        self.set_setting(
            "player_extra_prefs",
            &(PLAYER_EXTRA_PREFS_VERSION, prefs),
            now_ms,
        )
    }

    /// Loads persisted desktop window dimensions if valid.
    pub fn get_window_size(&self) -> Result<Option<StoredWindowSize>, StoreError> {
        match self.get_setting::<StoredWindowSize>("window_size") {
            Ok(Some(s))
                if s.width.is_finite()
                    && s.height.is_finite()
                    && s.width >= 960.0
                    && s.height >= 640.0 =>
            {
                Ok(Some(s))
            }
            Ok(_) => Ok(None),
            Err(StoreError::Serialization(err)) => {
                self.evict_corrupt_setting("window_size", &err)?;
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    /// Persists desktop window dimensions.
    pub fn set_window_size(&self, size: StoredWindowSize, now_ms: u64) -> Result<(), StoreError> {
        self.set_setting("window_size", &size, now_ms)
    }

    /// Loads persisted preferred source and translation for a given `media_id`.
    pub fn get_media_translation(
        &self,
        media_id: MediaId,
    ) -> Result<Option<StoredMediaTranslation>, StoreError> {
        let key = format!("media_tr:{}", media_id.get());
        match self.get_setting(&key) {
            Ok(val) => Ok(val),
            Err(StoreError::Serialization(err)) => {
                self.evict_corrupt_setting(&key, &err)?;
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    /// Persists preferred source and translation for a given `media_id`.
    pub fn set_media_translation(
        &self,
        media_id: MediaId,
        pref: &StoredMediaTranslation,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        let key = format!("media_tr:{}", media_id.get());
        self.set_setting(&key, pref, now_ms)
    }

    /// Loads advanced player, source-priority, Discord RPC, and notification preferences.
    pub fn get_player_advanced_prefs(&self) -> Result<StoredPlayerAdvancedPrefs, StoreError> {
        match self.get_setting("player_advanced_prefs") {
            Ok(Some(prefs)) => Ok(prefs),
            Ok(None) => Ok(StoredPlayerAdvancedPrefs::default()),
            Err(StoreError::Serialization(err)) => {
                self.evict_corrupt_setting("player_advanced_prefs", &err)?;
                Ok(StoredPlayerAdvancedPrefs::default())
            }
            Err(err) => Err(err),
        }
    }

    /// Persists advanced player preferences.
    pub fn set_player_advanced_prefs(
        &self,
        prefs: &StoredPlayerAdvancedPrefs,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        self.set_setting("player_advanced_prefs", prefs, now_ms)
    }

    /// Loads pending OAuth sync queue (media IDs waiting to push after offline/error).
    pub fn get_pending_sync_ids(&self) -> Result<Vec<MediaId>, StoreError> {
        match self.get_setting::<Vec<u32>>("pending_sync_queue") {
            Ok(Some(raw)) => Ok(raw
                .into_iter()
                .filter_map(|id| MediaId::try_from(id).ok())
                .collect()),
            Ok(None) => Ok(Vec::new()),
            Err(StoreError::Serialization(err)) => {
                self.evict_corrupt_setting("pending_sync_queue", &err)?;
                Ok(Vec::new())
            }
            Err(err) => Err(err),
        }
    }

    /// Persists pending OAuth sync queue (capped to 500 unique IDs).
    pub fn set_pending_sync_ids(&self, ids: &[MediaId], now_ms: u64) -> Result<(), StoreError> {
        let mut raw: Vec<u32> = ids.iter().map(|id| id.get()).collect();
        raw.sort_unstable();
        raw.dedup();
        if raw.len() > 500 {
            raw.drain(0..raw.len() - 500);
        }
        self.set_setting("pending_sync_queue", &raw, now_ms)
    }

    /// Loads custom user tags mapping `(media_id -> tags)`.
    pub fn get_collection_tags(&self) -> Result<Vec<(u32, Vec<SmolStr>)>, StoreError> {
        match self.get_setting::<Vec<(u32, Vec<SmolStr>)>>("collection_tags") {
            Ok(Some(val)) => Ok(val),
            Ok(None) => Ok(Vec::new()),
            Err(StoreError::Serialization(err)) => {
                self.evict_corrupt_setting("collection_tags", &err)?;
                Ok(Vec::new())
            }
            Err(err) => Err(err),
        }
    }

    /// Persists custom user tags mapping.
    pub fn set_collection_tags(
        &self,
        tags: &[(u32, Vec<SmolStr>)],
        now_ms: u64,
    ) -> Result<(), StoreError> {
        self.set_setting("collection_tags", &tags, now_ms)
    }

    /// Loads already-notified `(media_id, episode)` pairs for airing alerts.
    pub fn get_notified_airing(&self) -> Result<Vec<(u32, u16)>, StoreError> {
        match self.get_setting::<Vec<(u32, u16)>>("notified_airing") {
            Ok(Some(val)) => Ok(val),
            Ok(None) => Ok(Vec::new()),
            Err(StoreError::Serialization(err)) => {
                self.evict_corrupt_setting("notified_airing", &err)?;
                Ok(Vec::new())
            }
            Err(err) => Err(err),
        }
    }

    /// Persists notified `(media_id, episode)` pairs (capped at 500 most recent).
    pub fn set_notified_airing(&self, pairs: &[(u32, u16)], now_ms: u64) -> Result<(), StoreError> {
        let start = pairs.len().saturating_sub(500);
        self.set_setting("notified_airing", &&pairs[start..], now_ms)
    }
}
