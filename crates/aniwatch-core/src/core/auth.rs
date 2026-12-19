use std::collections::HashMap;
use std::sync::Arc;

use aniwatch_types::{
    AccountProfile, AccountSyncSummary, AuthStatus, CollectionEntry, ConnectAccountRequest, MalId,
    MediaId, OAuthProvider, OAuthToken,
};
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::CoreEvent;

use super::{now_unix_ms, CoreHandle};

impl CoreHandle {
    pub fn auth_status(&self) -> Result<AuthStatus, CoreError> {
        Ok(self.0.db.auth_status()?)
    }

    pub async fn connect_account(
        &self,
        req: ConnectAccountRequest,
    ) -> Result<AccountProfile, CoreError> {
        let cancel = CancellationToken::new();
        let clients = self.0.clients();
        let now_ms = now_unix_ms();

        let (profile, access_token, refresh_token, expires_at_ms): (
            AccountProfile,
            Option<OAuthToken>,
            Option<OAuthToken>,
            Option<u64>,
        ) = match req {
            ConnectAccountRequest::AniListToken { token } => {
                let profile = clients.oauth.fetch_anilist_viewer(&token, &cancel).await?;
                (profile, Some(token), None, None)
            }
            ConnectAccountRequest::AniListCode {
                client_id,
                client_secret,
                code,
                redirect_uri,
            } => {
                let token = clients
                    .oauth
                    .exchange_anilist_code(&client_id, &client_secret, &code, &redirect_uri, &cancel)
                    .await?;
                let profile = clients.oauth.fetch_anilist_viewer(&token, &cancel).await?;
                (profile, Some(token), None, None)
            }
            ConnectAccountRequest::ShikimoriToken {
                token,
                refresh_token,
                expires_at_ms,
            } => {
                let profile = clients.oauth.fetch_shikimori_whoami(&token, &cancel).await?;
                (profile, Some(token), refresh_token, expires_at_ms)
            }
            ConnectAccountRequest::ShikimoriCode {
                client_id,
                client_secret,
                code,
                redirect_uri,
            } => {
                let (token, refresh, exp) = clients
                    .oauth
                    .exchange_shikimori_code(
                        &client_id,
                        &client_secret,
                        &code,
                        &redirect_uri,
                        &cancel,
                    )
                    .await?;
                let profile = clients.oauth.fetch_shikimori_whoami(&token, &cancel).await?;
                (profile, Some(token), refresh, exp)
            }
            ConnectAccountRequest::ShikimoriNickname { nickname } => {
                let profile = clients
                    .oauth
                    .find_shikimori_user_by_nick(&nickname, &cancel)
                    .await?;
                (profile, None, None, None)
            }
        };

        let provider = profile.provider;
        let db = Arc::clone(&self.0.db);
        let status = tokio::task::spawn_blocking(move || {
            db.save_oauth_account(
                &profile,
                access_token.as_ref(),
                refresh_token.as_ref(),
                expires_at_ms,
                now_ms,
            )?;
            let status = db.auth_status()?;
            Ok::<_, aniwatch_store::StoreError>((profile, status))
        })
        .await??;
        let (profile, status) = status;
        self.0.emit(CoreEvent::AuthStatusChanged(Box::new(status)));
        let _ = self.sync_account(provider).await?;
        Ok(profile)
    }

    pub fn disconnect_account(&self, provider: OAuthProvider) -> Result<(), CoreError> {
        self.0.db.delete_oauth_account(provider)?;
        let status = self.0.db.auth_status()?;
        self.0.emit(CoreEvent::AuthStatusChanged(Box::new(status)));
        Ok(())
    }

    pub async fn sync_account(
        &self,
        provider: OAuthProvider,
    ) -> Result<AccountSyncSummary, CoreError> {
        let db = Arc::clone(&self.0.db);
        let Some((profile, access_token, _, _)) =
            tokio::task::spawn_blocking(move || db.load_oauth_token(provider)).await??
        else {
            return Err(CoreError::Store(aniwatch_store::StoreError::InvalidKey(
                "account not connected",
            )));
        };
        let cancel = CancellationToken::new();
        let clients = self.0.clients();

        let incoming: Vec<CollectionEntry> = match provider {
            OAuthProvider::AniList => {
                let Some(token) = access_token.as_ref() else {
                    return Err(CoreError::Store(aniwatch_store::StoreError::InvalidKey(
                        "AniList token missing",
                    )));
                };
                clients
                    .oauth
                    .fetch_anilist_collection(profile.user_id, token, &cancel)
                    .await?
            }
            OAuthProvider::Shikimori => {
                let rates = clients
                    .oauth
                    .fetch_shikimori_rates(profile.user_id, access_token.as_ref(), &cancel)
                    .await?;
                let mal_ids: Vec<MalId> = rates.iter().map(|(m, _)| *m).collect();
                let db = Arc::clone(&self.0.db);
                let ani_by_mal = tokio::task::spawn_blocking(move || {
                    db.lookup_anilist_ids_by_mal(&mal_ids)
                })
                .await??;
                let mut mapped = Vec::with_capacity(rates.len());
                for (mal_id, mut entry) in rates {
                    let Some(&media_id) = ani_by_mal.get(&mal_id) else {
                        continue;
                    };
                    entry.media_id = media_id;
                    entry.mal_id = Some(mal_id);
                    mapped.push(entry);
                }
                mapped
            }
        };

        let remote_map: HashMap<MediaId, u64> = incoming
            .iter()
            .map(|e| (e.media_id, e.updated_at_ms))
            .collect();
        let db = Arc::clone(&self.0.db);
        let (imported, skipped, local_all) = tokio::task::spawn_blocking(move || {
            let (imported, skipped) = db.merge_collection_entries(&incoming)?;
            let local_all = db.list_collection()?;
            Ok::<_, aniwatch_store::StoreError>((imported, skipped, local_all))
        })
        .await??;

        let mut pushed = 0u32;
        if let Some(token) = access_token.as_ref() {
            for local in &local_all {
                let remote_ts = remote_map.get(&local.media_id).copied().unwrap_or(0);
                if local.updated_at_ms > remote_ts {
                    let ok = match provider {
                        OAuthProvider::AniList => {
                            clients.oauth.push_anilist_entry(token, local, &cancel).await.is_ok()
                        }
                        OAuthProvider::Shikimori => {
                            let Some(mal_id) = local.mal_id else {
                                continue;
                            };
                            clients
                                .oauth
                                .push_shikimori_rate(profile.user_id, mal_id, token, local, &cancel)
                                .await
                                .is_ok()
                        }
                    };
                    if ok {
                        pushed = pushed.saturating_add(1);
                    }
                }
            }
        }

        let synced_at_ms = now_unix_ms();
        let db = Arc::clone(&self.0.db);
        let (table, status) = tokio::task::spawn_blocking(move || {
            db.update_account_synced_at(provider, synced_at_ms)?;
            let table = db.load_collection_table()?;
            let status = db.auth_status()?;
            Ok::<_, aniwatch_store::StoreError>((table, status))
        })
        .await??;
        self.0
            .emit(CoreEvent::CollectionUpdated(Arc::new(table)));
        self.0.emit(CoreEvent::AuthStatusChanged(Box::new(status)));

        let summary = AccountSyncSummary {
            provider,
            imported,
            pushed,
            skipped,
            synced_at_ms,
        };
        self.0.emit(CoreEvent::AccountSynced(Box::new(summary)));
        let _ = self.flush_pending_sync().await;
        Ok(summary)
    }
}
