use std::sync::atomic::Ordering;

use aniwatch_net::{
    probe_url, ProxySettings, ANILIBERTY_API_BASE, ANILIST_GRAPHQL_ENDPOINT, KODIK_SEARCH_BASE,
};
use aniwatch_store::{
    BlobStats, DatasetStats, StoredMediaTranslation, StoredPlayerAdvancedPrefs,
    StoredPlayerExtraPrefs, StoredPlayerState, StoredProxyConfig, StoredWindowSize,
};
use aniwatch_types::{
    AiringNotification, AppSettings, EpisodeNumber, MediaId, ProxyDiagnostics, WatchPosition,
    WatchStatus,
};
use smallvec::SmallVec;
use smol_str::SmolStr;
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
        self.0.video_sources.lock().clear();
        self.0.resolved_streams.lock().clear();
        self.0.standby_hls.lock().clear();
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
        self.0.notify_wifi_local_change();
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
            aniskip_base: self.0.aniskip_base.clone(),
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
        self.0.standby_hls.lock().clear();
        let _ = self.0.db.delete_swr_prefix("video_sources:v1:");
        let _ = self.0.db.delete_swr_prefix("recommendations:v1:");
        let _ = self.0.db.delete_swr_prefix("search:v1:");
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
        self.0
            .db
            .set_media_translation(media_id, pref, now_unix_ms())?;
        self.0.notify_wifi_local_change();
        Ok(())
    }

    pub fn get_player_extra_prefs(&self) -> Result<StoredPlayerExtraPrefs, CoreError> {
        Ok(self.0.db.get_player_extra_prefs()?)
    }

    pub fn save_player_extra_prefs(&self, prefs: &StoredPlayerExtraPrefs) -> Result<(), CoreError> {
        self.0
            .db
            .set_player_extra_prefs(prefs, now_unix_ms())?;
        self.0.notify_wifi_local_change();
        Ok(())
    }

    pub fn get_window_size(&self) -> Result<Option<StoredWindowSize>, CoreError> {
        Ok(self.0.db.get_window_size()?)
    }

    pub fn save_window_size(&self, size: StoredWindowSize) -> Result<(), CoreError> {
        Ok(self.0.db.set_window_size(size, now_unix_ms())?)
    }

    pub fn get_player_advanced_prefs(&self) -> Result<StoredPlayerAdvancedPrefs, CoreError> {
        Ok(self.0.db.get_player_advanced_prefs()?)
    }

    pub fn save_player_advanced_prefs(
        &self,
        prefs: &StoredPlayerAdvancedPrefs,
    ) -> Result<(), CoreError> {
        self.0
            .db
            .set_player_advanced_prefs(prefs, now_unix_ms())?;
        self.0.notify_wifi_local_change();
        Ok(())
    }

    pub fn get_pending_sync_count(&self) -> Result<u32, CoreError> {
        Ok(u32::try_from(self.0.db.get_pending_sync_ids()?.len()).unwrap_or(u32::MAX))
    }

    pub fn get_collection_tags(&self) -> Result<Vec<(u32, Vec<SmolStr>)>, CoreError> {
        Ok(self.0.db.get_collection_tags()?)
    }

    pub fn set_media_tags(&self, media_id: MediaId, tags: Vec<SmolStr>) -> Result<(), CoreError> {
        let mut all = self.0.db.get_collection_tags()?;
        let mut cleaned: Vec<SmolStr> = tags
            .into_iter()
            .map(|t| SmolStr::from(t.trim()))
            .filter(|t| !t.is_empty())
            .collect();
        cleaned.sort();
        cleaned.dedup();
        let raw_id = media_id.get();
        if cleaned.is_empty() {
            all.retain(|(id, _)| *id != raw_id);
        } else if let Some((_, slot)) = all.iter_mut().find(|(id, _)| *id == raw_id) {
            *slot = cleaned;
        } else {
            all.push((raw_id, cleaned));
        }
        self.0.db.set_collection_tags(&all, now_unix_ms())?;
        self.0.notify_wifi_local_change();
        Ok(())
    }

    pub fn import_collection_tags(&self, incoming: &[(u32, Vec<SmolStr>)]) -> Result<(), CoreError> {
        let mut all = self.0.db.get_collection_tags()?;
        for (raw_id, tags) in incoming {
            let mut cleaned: Vec<SmolStr> = tags
                .iter()
                .map(|t| SmolStr::from(t.trim()))
                .filter(|t| !t.is_empty())
                .collect();
            if cleaned.is_empty() {
                continue;
            }
            if let Some((_, existing)) = all.iter_mut().find(|(id, _)| id == raw_id) {
                existing.append(&mut cleaned);
                existing.sort();
                existing.dedup();
            } else {
                cleaned.sort();
                cleaned.dedup();
                all.push((*raw_id, cleaned));
            }
        }
        Ok(self.0.db.set_collection_tags(&all, now_unix_ms())?)
    }

    pub fn list_all_watch_positions(&self) -> Result<Vec<WatchPosition>, CoreError> {
        Ok(self.0.db.list_all_watch_positions()?)
    }

    pub fn import_watch_positions(&self, items: &[WatchPosition]) -> Result<usize, CoreError> {
        let count = self.0.db.upsert_watch_positions_batch(items)?;
        let history = self.0.db.list_recent_watch_history(50)?;
        self.0
            .emit(CoreEvent::WatchHistoryLoaded(history.into_boxed_slice()));
        Ok(count)
    }

    /// Checks newly aired episodes belonging to titles in `Watching`/`Planning` and marks them notified.
    pub fn check_new_airing_notifications(
        &self,
        airing: &aniwatch_types::soa::AiringTable,
        now_secs: i64,
    ) -> Result<Vec<AiringNotification>, CoreError> {
        let prefs = self.0.db.get_player_advanced_prefs()?;
        if !prefs.airing_notifications {
            return Ok(Vec::new());
        }
        let collection = self.0.db.list_collection()?;
        let tracked: std::collections::HashSet<MediaId> = collection
            .into_iter()
            .filter(|e| {
                matches!(
                    e.status,
                    WatchStatus::Watching | WatchStatus::Planning | WatchStatus::Repeating
                )
            })
            .map(|e| e.media_id)
            .collect();
        if tracked.is_empty() {
            return Ok(Vec::new());
        }
        let mut notified = self.0.db.get_notified_airing()?;
        let mut alerts = Vec::new();
        let window_start = now_secs - 24 * 3600;
        for i in 0..airing.len() {
            let media_id = airing.media_ids[i];
            let ep_num = airing.episodes[i];
            let airing_at = airing.airing_at_secs[i];
            if !tracked.contains(&media_id) || airing_at > now_secs || airing_at < window_start {
                continue;
            }
            let key = (media_id.get(), ep_num.get());
            if notified.contains(&key) {
                continue;
            }
            let title = airing.russian_titles[i]
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(airing.titles[i].as_str());
            if let Ok(episode) = EpisodeNumber::try_from(ep_num.get()) {
                alerts.push(AiringNotification {
                    media_id,
                    episode,
                    title: SmolStr::from(title),
                });
                notified.push(key);
            }
        }
        if !alerts.is_empty() {
            self.0.db.set_notified_airing(&notified, now_unix_ms())?;
        }
        Ok(alerts)
    }
}
