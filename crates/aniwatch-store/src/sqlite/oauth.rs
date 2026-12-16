use aniwatch_types::{AccountProfile, AuthStatus, OAuthProvider, OAuthToken, SafeImageUrl};
use rusqlite::{params, OptionalExtension};
use smol_str::SmolStr;

use crate::error::StoreError;

use super::SqliteStore;

impl SqliteStore {
    /// Saves or updates an OAuth account profile and encrypted access/refresh tokens.
    pub fn save_oauth_account(
        &self,
        profile: &AccountProfile,
        access_token: Option<&OAuthToken>,
        refresh_token: Option<&OAuthToken>,
        expires_at_ms: Option<u64>,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        let provider_i64 = i64::from(profile.provider as u8);
        let user_id_i64 = i64::try_from(profile.user_id).unwrap_or(i64::MAX);
        let avatar = profile.avatar_url.as_ref().map(SafeImageUrl::as_str);
        let access_enc = access_token.map(|t| self.vault.encrypt(t.expose_secret().as_bytes()));
        let refresh_enc = refresh_token.map(|t| self.vault.encrypt(t.expose_secret().as_bytes()));
        let expires_i64 = expires_at_ms.map(|v| i64::try_from(v).unwrap_or(i64::MAX));
        let synced_i64 = profile
            .synced_at_ms
            .map(|v| i64::try_from(v).unwrap_or(i64::MAX));
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);

        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO oauth_accounts (
                provider, user_id, username, avatar_url,
                access_token_enc, refresh_token_enc, expires_at_ms, synced_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(provider) DO UPDATE SET
                user_id = excluded.user_id,
                username = excluded.username,
                avatar_url = excluded.avatar_url,
                access_token_enc = CASE
                    WHEN excluded.user_id = oauth_accounts.user_id
                        THEN COALESCE(excluded.access_token_enc, oauth_accounts.access_token_enc)
                    ELSE excluded.access_token_enc
                END,
                refresh_token_enc = CASE
                    WHEN excluded.user_id = oauth_accounts.user_id
                        THEN COALESCE(excluded.refresh_token_enc, oauth_accounts.refresh_token_enc)
                    ELSE excluded.refresh_token_enc
                END,
                expires_at_ms = CASE
                    WHEN excluded.user_id = oauth_accounts.user_id
                        THEN COALESCE(excluded.expires_at_ms, oauth_accounts.expires_at_ms)
                    ELSE excluded.expires_at_ms
                END,
                synced_at_ms = CASE
                    WHEN excluded.user_id = oauth_accounts.user_id
                        THEN COALESCE(excluded.synced_at_ms, oauth_accounts.synced_at_ms)
                    ELSE excluded.synced_at_ms
                END,
                updated_at_ms = excluded.updated_at_ms",
        )?;
        stmt.execute(params![
            provider_i64,
            user_id_i64,
            profile.username.as_str(),
            avatar,
            access_enc,
            refresh_enc,
            expires_i64,
            synced_i64,
            now_i64,
        ])?;
        Ok(())
    }

    /// Loads an account profile and decrypted OAuth tokens for a provider (for internal `aniwatch-core` use only).
    #[allow(clippy::type_complexity)]
    pub fn load_oauth_token(
        &self,
        provider: OAuthProvider,
    ) -> Result<
        Option<(
            AccountProfile,
            Option<OAuthToken>,
            Option<OAuthToken>,
            Option<u64>,
        )>,
        StoreError,
    > {
        let provider_i64 = i64::from(provider as u8);
        let row: Option<(
            i64,
            String,
            Option<String>,
            Option<Vec<u8>>,
            Option<Vec<u8>>,
            Option<i64>,
            Option<i64>,
        )> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT user_id, username, avatar_url, access_token_enc, refresh_token_enc,
                        expires_at_ms, synced_at_ms
                 FROM oauth_accounts WHERE provider = ?1",
            )?;
            stmt.query_row(params![provider_i64], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })
            .optional()?
        };

        let Some((user_id_raw, username, avatar_raw, access_enc, refresh_enc, expires_raw, synced_raw)) =
            row
        else {
            return Ok(None);
        };

        let avatar_url = avatar_raw
            .as_deref()
            .and_then(|u| SafeImageUrl::try_from(u).ok());
        let profile = AccountProfile {
            provider,
            user_id: u64::try_from(user_id_raw).unwrap_or(0),
            username: SmolStr::from(username),
            avatar_url,
            synced_at_ms: synced_raw.and_then(|v| u64::try_from(v).ok()),
        };

        let access_token = self.decrypt_token_opt(access_enc.as_deref(), "decrypted token")?;
        let refresh_token =
            self.decrypt_token_opt(refresh_enc.as_deref(), "decrypted refresh token")?;
        let expires_at_ms = expires_raw.and_then(|v| u64::try_from(v).ok());

        Ok(Some((profile, access_token, refresh_token, expires_at_ms)))
    }

    fn decrypt_token_opt(
        &self,
        enc: Option<&[u8]>,
        label: &str,
    ) -> Result<Option<OAuthToken>, StoreError> {
        let Some(enc_bytes) = enc else {
            return Ok(None);
        };
        let mut bytes = self.vault.decrypt(enc_bytes)?;
        let token = match std::str::from_utf8(&bytes) {
            Ok(raw) => OAuthToken::try_from(raw),
            Err(_) => {
                bytes.fill(0);
                return Err(StoreError::Vault(if label == "decrypted token" {
                    "decrypted token is not valid UTF-8"
                } else {
                    "decrypted refresh token is not valid UTF-8"
                }));
            }
        };
        bytes.fill(0);
        Ok(Some(token?))
    }

    /// Returns connected account profiles without decrypting or exposing tokens.
    pub fn auth_status(&self) -> Result<AuthStatus, StoreError> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT provider, user_id, username, avatar_url, synced_at_ms FROM oauth_accounts",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<i64>>(4)?,
            ))
        })?;

        let mut status = AuthStatus::default();
        for row in rows {
            let (prov_raw, user_id_raw, username, avatar_raw, synced_raw) = row?;
            let provider = match prov_raw {
                0 => OAuthProvider::AniList,
                1 => OAuthProvider::Shikimori,
                _ => continue,
            };
            let profile = AccountProfile {
                provider,
                user_id: u64::try_from(user_id_raw).unwrap_or(0),
                username: SmolStr::from(username),
                avatar_url: avatar_raw
                    .as_deref()
                    .and_then(|u| SafeImageUrl::try_from(u).ok()),
                synced_at_ms: synced_raw.and_then(|v| u64::try_from(v).ok()),
            };
            match provider {
                OAuthProvider::AniList => status.anilist = Some(profile),
                OAuthProvider::Shikimori => status.shikimori = Some(profile),
            }
        }
        Ok(status)
    }

    /// Updates the last successful sync timestamp for a connected provider.
    pub fn update_account_synced_at(
        &self,
        provider: OAuthProvider,
        synced_at_ms: u64,
    ) -> Result<(), StoreError> {
        let provider_i64 = i64::from(provider as u8);
        let synced_i64 = i64::try_from(synced_at_ms).unwrap_or(i64::MAX);
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "UPDATE oauth_accounts SET synced_at_ms = ?2, updated_at_ms = ?2 WHERE provider = ?1",
        )?;
        stmt.execute(params![provider_i64, synced_i64])?;
        Ok(())
    }

    /// Removes a connected OAuth account and its encrypted tokens.
    pub fn delete_oauth_account(&self, provider: OAuthProvider) -> Result<(), StoreError> {
        let provider_i64 = i64::from(provider as u8);
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("DELETE FROM oauth_accounts WHERE provider = ?1")?;
        stmt.execute(params![provider_i64])?;
        Ok(())
    }
}
