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
pub struct StoredMediaTranslation {
    pub source: VideoSourceKind,
    pub translation_id: SmolStr,
}

impl SqliteStore {
    /// Non-generic raw read from `settings_kv`.
    pub fn get_setting_raw(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let conn = self.conn.lock();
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
        #[derive(Deserialize)]
        struct LegacyAppSettingsV1 {
            prefer_russian_titles: bool,
            enable_ncnn_upscale: bool,
            auto_skip_opening: bool,
            auto_next_episode: bool,
            cover_cache_budget_mib: u16,
            max_concurrent_images: u8,
            preferred_quality: u16,
            catalog_source: aniwatch_types::CatalogSource,
            theme_skin: aniwatch_types::ThemeSkin,
            player_upscale: aniwatch_types::PlayerUpscaleMode,
        }

        let blob: Option<Vec<u8>> = {
            let conn = self.conn.lock();
            let mut stmt =
                conn.prepare_cached("SELECT value_blob FROM settings_kv WHERE key = ?1")?;
            stmt.query_row(params!["app_settings"], |r| r.get(0))
                .optional()?
        };
        let Some(blob) = blob else {
            return Ok(AppSettings::default());
        };
        match postcard::from_bytes::<AppSettings>(&blob) {
            Ok(settings) => Ok(settings),
            Err(err) => {
                if let Ok(legacy) = postcard::from_bytes::<LegacyAppSettingsV1>(&blob) {
                    return Ok(AppSettings {
                        prefer_russian_titles: legacy.prefer_russian_titles,
                        enable_ncnn_upscale: legacy.enable_ncnn_upscale,
                        auto_skip_opening: legacy.auto_skip_opening,
                        auto_next_episode: legacy.auto_next_episode,
                        cover_cache_budget_mib: legacy.cover_cache_budget_mib,
                        max_concurrent_images: legacy.max_concurrent_images,
                        preferred_quality: legacy.preferred_quality,
                        catalog_source: legacy.catalog_source,
                        theme_skin: legacy.theme_skin,
                        player_upscale: legacy.player_upscale,
                        censorship_enabled: true,
                    });
                }
                self.evict_corrupt_setting("app_settings", &err)?;
                Ok(AppSettings::default())
            }
        }
    }

    /// Persists `AppSettings`.
    pub fn set_app_settings(&self, settings: &AppSettings, now_ms: u64) -> Result<(), StoreError> {
        self.set_setting("app_settings", settings, now_ms)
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
        let conn = self.conn.lock();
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
}
