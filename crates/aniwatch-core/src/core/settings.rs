use std::sync::atomic::Ordering;

use aniwatch_net::{
    probe_url, ProxySettings, ANILIBERTY_API_BASE, ANILIST_GRAPHQL_ENDPOINT, KODIK_SEARCH_BASE,
};
use aniwatch_store::{
    BlobStats, DatasetStats, StoredMediaTranslation, StoredPlayerState, StoredProxyConfig,
};
use aniwatch_types::{AppSettings, MediaId, ProxyDiagnostics};
use smallvec::SmallVec;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::CoreEvent;

use super::{build_net_clients, now_unix_ms, proxy_from_stored, proxy_to_stored, CoreConfig, CoreHandle};

impl CoreHandle {
    pub fn blob_stats(&self) -> Result<BlobStats, CoreError> {
        Ok(self.0.blobs.stats()?)
    }

    pub fn dataset_stats(&self) -> Result<DatasetStats, CoreError> {
        Ok(self.0.db.dataset_stats()?)
    }

    pub fn clear_cache(&self) -> Result<BlobStats, CoreError> {
        if self.0.blob_dir.exists() {
            for entry in std::fs::read_dir(&self.0.blob_dir)? {
                let entry = entry?;
                let path = entry.path();
                if matches!(
                    path.extension().and_then(|e| e.to_str()),
                    Some("bin" | "tmp")
                ) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        self.0.db.clear_caches()?;
        let stats = BlobStats {
            count: 0,
            total_bytes: 0,
            max_bytes: self.0.blobs.max_bytes(),
        };
        self.0.emit(CoreEvent::CacheCleared(stats));
        Ok(stats)
    }

    pub fn get_settings(&self) -> Result<AppSettings, CoreError> {
        Ok(*self.0.settings.read())
    }

    pub fn update_settings(&self, settings: AppSettings) -> Result<(), CoreError> {
        self.0.db.set_app_settings(&settings, now_unix_ms())?;
        *self.0.settings.write() = settings;
        let budget_bytes = u64::from(settings.cover_cache_budget_mib.max(16)) * 1024 * 1024;
        self.0.blobs.set_max_bytes(budget_bytes);
        self.0
            .emit(CoreEvent::SettingsUpdated(Box::new(settings)));
        self.0.emit(CoreEvent::NetHealthChanged(self.net_health()));
        Ok(())
    }

    fn rebuild_net_clients(
        &self,
        proxy: ProxySettings,
        shiki_mirror: Option<&str>,
    ) -> Result<(), CoreError> {
        let settings = *self.0.settings.read();
        let temp_cfg = CoreConfig {
            db_path: None,
            blob_dir: self.0.blob_dir.clone(),
            downloads_dir: self.0.downloads_dir.clone(),
            anilist_endpoint: self.0.anilist_endpoint.clone(),
            anilist_oauth_base: self.0.anilist_oauth_base.clone(),
            shikimori_base: self.0.shikimori_base.clone(),
            shikimori_oauth_base: self.0.shikimori_oauth_base.clone(),
            aniliberty_base: self.0.aniliberty_base.clone(),
            kodik_search_base: self.0.kodik_search_base.clone(),
            kodik_player_base: self.0.kodik_player_base.clone(),
            animethemes_endpoint: self.0.animethemes_endpoint.clone(),
            proxy: proxy.clone(),
            home_ttl_secs: self.0.home_ttl_secs,
            detail_ttl_secs: self.0.detail_ttl_secs,
            https_only: self.0.https_only,
        };
        let new_clients =
            build_net_clients(&settings, proxy, shiki_mirror, &self.0.blobs, &temp_cfg)?;
        *self.0.clients.write() = new_clients;
        self.0.video_sources.lock().clear();
        self.0.resolved_streams.lock().clear();
        self.0.anilist_blocked_until_ms.store(0, Ordering::Relaxed);
        self.0.emit(CoreEvent::NetHealthChanged(self.net_health()));
        Ok(())
    }

    /// Persists proxy settings, hot-reloads all network clients without restart,
    /// and resets the AniList circuit breaker.
    pub fn update_proxy(&self, proxy: ProxySettings) -> Result<(), CoreError> {
        let now_ms = now_unix_ms();
        let stored = proxy_to_stored(&proxy);
        self.0.db.set_proxy_config(&stored, now_ms)?;
        let shiki_mirror = self.0.db.get_shiki_mirror()?;
        self.rebuild_net_clients(proxy, shiki_mirror.as_deref())
    }

    /// Rebuilds all HTTP clients, drops stale connection pools/DNS/video caches,
    /// and resets the AniList circuit breaker (e.g. after VPN toggle or network switch).
    pub fn reset_network(&self) -> Result<(), CoreError> {
        let stored = self.0.db.get_proxy_config()?;
        let proxy = proxy_from_stored(&stored);
        self.rebuild_net_clients(proxy, None)
    }

    pub fn get_proxy_config(&self) -> Result<StoredProxyConfig, CoreError> {
        Ok(self.0.db.get_proxy_config()?)
    }

    pub fn reset_anilist_circuit_breaker(&self) {
        self.0.anilist_blocked_until_ms.store(0, Ordering::Relaxed);
        self.0.emit(CoreEvent::NetHealthChanged(self.net_health()));
    }

    pub async fn test_proxy(&self) {
        let clients = self.0.clients();
        let cancel = CancellationToken::new();
        let anilist_url = self
            .0
            .anilist_endpoint
            .as_deref()
            .unwrap_or(ANILIST_GRAPHQL_ENDPOINT);
        let shiki_url = format!("https://{}/api/animes/1", clients.shikimori.active_mirror());
        let alib_url = format!(
            "{}/anime/releases/latest?limit=1",
            self.0
                .aniliberty_base
                .as_deref()
                .unwrap_or(ANILIBERTY_API_BASE)
        );
        let kodik_url = self
            .0
            .kodik_search_base
            .as_deref()
            .unwrap_or(KODIK_SEARCH_BASE);

        let (p_ani, p_shiki, p_alib, p_kodik) = tokio::join!(
            probe_url(&clients.net, "AniList", anilist_url, &cancel),
            probe_url(&clients.net, "Shikimori", &shiki_url, &cancel),
            probe_url(&clients.net, "AniLiberty", &alib_url, &cancel),
            probe_url(&clients.net, "Kodik", kodik_url, &cancel),
        );

        let mut probes = SmallVec::new();
        probes.push(p_ani);
        probes.push(p_shiki);
        probes.push(p_alib);
        probes.push(p_kodik);
        self.0
            .emit(CoreEvent::ProxyDiagnostics(Box::new(ProxyDiagnostics {
                probes,
            })));
    }

    pub fn get_player_state_prefs(&self) -> Result<StoredPlayerState, CoreError> {
        Ok(self.0.db.get_player_state()?)
    }

    pub fn save_player_state_prefs(&self, prefs: StoredPlayerState) -> Result<(), CoreError> {
        Ok(self.0.db.set_player_state(&prefs, now_unix_ms())?)
    }

    pub fn get_media_translation_pref(
        &self,
        media_id: MediaId,
    ) -> Result<Option<StoredMediaTranslation>, CoreError> {
        Ok(self.0.db.get_media_translation(media_id)?)
    }

    pub fn save_media_translation_pref(
        &self,
        media_id: MediaId,
        pref: &StoredMediaTranslation,
    ) -> Result<(), CoreError> {
        Ok(self
            .0
            .db
            .set_media_translation(media_id, pref, now_unix_ms())?)
    }
}
