use std::collections::HashMap;
use std::fmt::Write as _;

use aniwatch_types::{
    now_unix_ms, CollectionEntry, EpisodeNumber, MediaCard, MediaId, WifiSyncConfig,
};
use rusqlite::{params, OptionalExtension};
use smol_str::SmolStr;

use crate::error::StoreError;

use super::{prepare_id_query, SqliteStore, StoredMediaTranslation, ID_BATCH_SIZE};

pub const SYNC_TOMBSTONE_COLLECTION: i64 = 1;
pub const SYNC_TOMBSTONE_WATCH_POSITION: i64 = 2;

const WIFI_DEVICE_ID_KEY: &str = "wifi_sync_device_id";
const WIFI_CONFIG_KEY: &str = "wifi_sync_config";

/// Persisted metadata for a paired Wi-Fi peer (shared secret stays encrypted in SQLite).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPairedDevice {
    pub device_id: SmolStr,
    pub device_name: SmolStr,
    pub last_addr: Option<SmolStr>,
    pub last_synced_at_ms: Option<u64>,
    pub paired_at_ms: u64,
}

impl SqliteStore {
    /// Returns the persistent 16-byte device ID, generating and storing one on first call.
    pub fn get_or_create_wifi_device_id(&self) -> Result<[u8; 16], StoreError> {
        if let Some(raw) = self.get_setting_raw(WIFI_DEVICE_ID_KEY)? {
            if raw.len() == 16 {
                let mut id = [0u8; 16];
                id.copy_from_slice(&raw);
                return Ok(id);
            }
        }
        let mut id = [0u8; 16];
        getrandom::getrandom(&mut id).map_err(|_| StoreError::Vault("OS CSPRNG unavailable"))?;
        self.set_setting_raw(WIFI_DEVICE_ID_KEY, &id, now_unix_ms())?;
        Ok(id)
    }

    /// Loads persisted [`WifiSyncConfig`] or returns its default.
    pub fn get_wifi_sync_config(&self) -> Result<WifiSyncConfig, StoreError> {
        match self.get_setting::<WifiSyncConfig>(WIFI_CONFIG_KEY) {
            Ok(Some(cfg)) => Ok(cfg),
            Ok(None) => Ok(WifiSyncConfig::default()),
            Err(StoreError::Serialization(err)) => {
                tracing::warn!(error = %err, "evicting corrupt wifi_sync_config");
                let conn = self.conn.lock();
                let mut stmt =
                    conn.prepare_cached("DELETE FROM settings_kv WHERE key = ?1")?;
                stmt.execute(params![WIFI_CONFIG_KEY])?;
                Ok(WifiSyncConfig::default())
            }
            Err(err) => Err(err),
        }
    }

    /// Persists [`WifiSyncConfig`].
    pub fn set_wifi_sync_config(
        &self,
        config: &WifiSyncConfig,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        self.set_setting(WIFI_CONFIG_KEY, config, now_ms)
    }

    /// Inserts or updates a paired Wi-Fi peer, encrypting `shared_secret` with `TokenVault`.
    pub fn upsert_wifi_paired_device(
        &self,
        device_id: &str,
        device_name: &str,
        shared_secret: &[u8; 32],
        last_addr: Option<&str>,
        paired_at_ms: u64,
    ) -> Result<(), StoreError> {
        if device_id.is_empty() {
            return Err(StoreError::InvalidKey("empty wifi device_id"));
        }
        let enc = self.vault.encrypt(shared_secret);
        let ts = i64::try_from(paired_at_ms).unwrap_or(i64::MAX);
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO wifi_paired_devices (
                device_id, device_name, shared_secret_enc, last_addr, last_synced_at_ms, paired_at_ms
             ) VALUES (?1, ?2, ?3, ?4, NULL, ?5)
             ON CONFLICT(device_id) DO UPDATE SET
                device_name = excluded.device_name,
                shared_secret_enc = excluded.shared_secret_enc,
                last_addr = COALESCE(excluded.last_addr, wifi_paired_devices.last_addr),
                paired_at_ms = excluded.paired_at_ms",
        )?;
        stmt.execute(params![device_id, device_name, enc, last_addr, ts])?;
        Ok(())
    }

    /// Lists all paired Wi-Fi peers (without decrypting secrets).
    pub fn list_wifi_paired_devices(&self) -> Result<Vec<StoredPairedDevice>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT device_id, device_name, last_addr, last_synced_at_ms, paired_at_ms
             FROM wifi_paired_devices
             ORDER BY paired_at_ms DESC, device_id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(StoredPairedDevice {
                device_id: SmolStr::from(r.get::<_, String>(0)?),
                device_name: SmolStr::from(r.get::<_, String>(1)?),
                last_addr: r.get::<_, Option<String>>(2)?.map(SmolStr::from),
                last_synced_at_ms: r
                    .get::<_, Option<i64>>(3)?
                    .and_then(|v| u64::try_from(v).ok()),
                paired_at_ms: u64::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    /// Fast primary-key existence check for a paired peer.
    pub fn is_wifi_peer_paired(&self, device_id: &str) -> Result<bool, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT 1 FROM wifi_paired_devices WHERE device_id = ?1 LIMIT 1",
        )?;
        let hit: Option<i64> = stmt.query_row(params![device_id], |r| r.get(0)).optional()?;
        Ok(hit.is_some())
    }

    /// Point lookup for a paired peer's metadata (without decrypting its secret).
    pub fn get_wifi_paired_device(
        &self,
        device_id: &str,
    ) -> Result<Option<StoredPairedDevice>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT device_id, device_name, last_addr, last_synced_at_ms, paired_at_ms
             FROM wifi_paired_devices
             WHERE device_id = ?1",
        )?;
        stmt.query_row(params![device_id], |r| {
            Ok(StoredPairedDevice {
                device_id: SmolStr::from(r.get::<_, String>(0)?),
                device_name: SmolStr::from(r.get::<_, String>(1)?),
                last_addr: r.get::<_, Option<String>>(2)?.map(SmolStr::from),
                last_synced_at_ms: r
                    .get::<_, Option<i64>>(3)?
                    .and_then(|v| u64::try_from(v).ok()),
                paired_at_ms: u64::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
            })
        })
        .optional()
        .map_err(Into::into)
    }

    /// Loads and decrypts `(device_name, shared_secret)` for a paired peer.
    pub fn load_wifi_paired_secret(
        &self,
        device_id: &str,
    ) -> Result<Option<(SmolStr, [u8; 32])>, StoreError> {
        let row: Option<(String, Vec<u8>)> = {
            let conn = self.read_conn();
            let mut stmt = conn.prepare_cached(
                "SELECT device_name, shared_secret_enc
                 FROM wifi_paired_devices WHERE device_id = ?1",
            )?;
            stmt.query_row(params![device_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?
        };
        let Some((name, enc)) = row else {
            return Ok(None);
        };
        let mut plain = self.vault.decrypt(&enc)?;
        if plain.len() != 32 {
            plain.fill(0);
            return Err(StoreError::Vault("invalid wifi shared secret length"));
        }
        let mut secret = [0u8; 32];
        secret.copy_from_slice(&plain);
        plain.fill(0);
        Ok(Some((SmolStr::from(name), secret)))
    }

    /// Updates mutable metadata for a paired peer after a successful sync.
    pub fn update_wifi_peer_sync_meta(
        &self,
        device_id: &str,
        device_name: Option<&str>,
        last_addr: Option<&str>,
        synced_at_ms: u64,
    ) -> Result<(), StoreError> {
        let ts = i64::try_from(synced_at_ms).unwrap_or(i64::MAX);
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "UPDATE wifi_paired_devices
             SET device_name = COALESCE(?2, device_name),
                 last_addr = COALESCE(?3, last_addr),
                 last_synced_at_ms = ?4
             WHERE device_id = ?1",
        )?;
        stmt.execute(params![device_id, device_name, last_addr, ts])?;
        Ok(())
    }

    /// Removes a paired peer by `device_id`. Returns `true` if a row was deleted.
    pub fn delete_wifi_paired_device(&self, device_id: &str) -> Result<bool, StoreError> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("DELETE FROM wifi_paired_devices WHERE device_id = ?1")?;
        let changed = stmt.execute(params![device_id])?;
        Ok(changed > 0)
    }

    /// Reads `updated_at_ms` for a key in `settings_kv` (returns `0` if absent).
    pub fn get_setting_updated_at(&self, key: &str) -> Result<u64, StoreError> {
        let conn = self.read_conn();
        let mut stmt =
            conn.prepare_cached("SELECT updated_at_ms FROM settings_kv WHERE key = ?1")?;
        let ts: Option<i64> = stmt.query_row(params![key], |r| r.get(0)).optional()?;
        Ok(ts.and_then(|v| u64::try_from(v).ok()).unwrap_or(0))
    }

    /// Lists all persisted per-media preferred translations and their `updated_at_ms`.
    pub fn list_all_media_translations(
        &self,
    ) -> Result<Vec<(MediaId, StoredMediaTranslation, u64)>, StoreError> {
        let rows: Vec<(String, Vec<u8>, i64)> = {
            let conn = self.read_conn();
            let mut stmt = conn.prepare_cached(
                "SELECT key, value_blob, updated_at_ms
                 FROM settings_kv
                 WHERE key LIKE 'media_tr:%'",
            )?;
            let iter = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            iter.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut out = Vec::with_capacity(rows.len());
        for (key, blob, ts_raw) in rows {
            let Some(id_str) = key.strip_prefix("media_tr:") else {
                continue;
            };
            let Ok(id_num) = id_str.parse::<u32>() else {
                continue;
            };
            let Ok(media_id) = MediaId::try_from(id_num) else {
                continue;
            };
            let Ok(pref) = postcard::from_bytes::<StoredMediaTranslation>(&blob) else {
                continue;
            };
            out.push((media_id, pref, u64::try_from(ts_raw).unwrap_or(0)));
        }
        Ok(out)
    }

    /// Merges remote preferred translations using a single conditional LWW UPSERT per row.
    /// Returns the number of entries applied.
    pub fn merge_media_translations(
        &self,
        items: &[(MediaId, StoredMediaTranslation, u64)],
    ) -> Result<u32, StoreError> {
        if items.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut applied = 0u32;
        let mut key_buf = String::with_capacity(24);
        let mut val_buf = Vec::with_capacity(64);
        {
            let mut upsert_stmt = tx.prepare_cached(
                "INSERT INTO settings_kv (key, value_blob, updated_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET
                     value_blob = excluded.value_blob,
                     updated_at_ms = excluded.updated_at_ms
                 WHERE excluded.updated_at_ms > settings_kv.updated_at_ms",
            )?;
            for (media_id, pref, ts) in items {
                key_buf.clear();
                let _ = write!(&mut key_buf, "media_tr:{}", media_id.get());
                val_buf.clear();
                val_buf = postcard::to_extend(pref, val_buf)?;
                let ts_i64 = i64::try_from(*ts).unwrap_or(i64::MAX);
                let changed = upsert_stmt.execute(params![&key_buf, val_buf.as_slice(), ts_i64])?;
                if changed > 0 {
                    applied = applied.saturating_add(1);
                }
            }
        }
        tx.commit()?;
        Ok(applied)
    }

    /// Lists all collection deletion tombstones `(media_id, deleted_at_ms)`.
    pub fn list_collection_tombstones(&self) -> Result<Vec<(MediaId, u64)>, StoreError> {
        let rows: Vec<(String, i64)> = {
            let conn = self.read_conn();
            let mut stmt = conn.prepare_cached(
                "SELECT entity_key, deleted_at_ms
                 FROM sync_tombstones
                 WHERE entity_kind = ?1",
            )?;
            let iter = stmt.query_map(params![SYNC_TOMBSTONE_COLLECTION], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            iter.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut out = Vec::with_capacity(rows.len());
        for (key, ts_raw) in rows {
            if let Ok(num) = key.parse::<u32>() {
                if let Ok(media_id) = MediaId::try_from(num) {
                    out.push((media_id, u64::try_from(ts_raw).unwrap_or(0)));
                }
            }
        }
        Ok(out)
    }

    /// Lists all watch-position deletion tombstones `(media_id, episode, deleted_at_ms)`.
    pub fn list_watch_tombstones(&self) -> Result<Vec<(MediaId, EpisodeNumber, u64)>, StoreError> {
        let rows: Vec<(String, i64)> = {
            let conn = self.read_conn();
            let mut stmt = conn.prepare_cached(
                "SELECT entity_key, deleted_at_ms
                 FROM sync_tombstones
                 WHERE entity_kind = ?1",
            )?;
            let iter = stmt.query_map(params![SYNC_TOMBSTONE_WATCH_POSITION], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            iter.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut out = Vec::with_capacity(rows.len());
        for (key, ts_raw) in rows {
            let Some((m_str, e_str)) = key.split_once(':') else {
                continue;
            };
            if let (Ok(m_num), Ok(e_num)) = (m_str.parse::<u32>(), e_str.parse::<u16>()) {
                if let (Ok(media_id), Ok(episode)) =
                    (MediaId::try_from(m_num), EpisodeNumber::try_from(e_num))
                {
                    out.push((media_id, episode, u64::try_from(ts_raw).unwrap_or(0)));
                }
            }
        }
        Ok(out)
    }

    /// Removes sync tombstones older than `cutoff_ms`.
    pub fn prune_old_tombstones(&self, cutoff_ms: u64) -> Result<usize, StoreError> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("DELETE FROM sync_tombstones WHERE deleted_at_ms < ?1")?;
        let changed = stmt.execute(params![i64::try_from(cutoff_ms).unwrap_or(i64::MAX)])?;
        Ok(changed)
    }

    /// Merges remote collection entries and deletion tombstones using last-write-wins.
    /// On identical `updated_at_ms`, prefers higher `progress` and having a `score`.
    /// Returns the number of local changes applied.
    pub fn merge_collection_with_tombstones(
        &self,
        incoming: &[CollectionEntry],
        incoming_tombstones: &[(MediaId, u64)],
    ) -> Result<u32, StoreError> {
        if incoming.is_empty() && incoming_tombstones.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;

        let mut local_entries: HashMap<MediaId, (u64, u16, bool)> =
            HashMap::with_capacity(incoming.len());
        {
            let mut stmt = tx.prepare_cached(
                "SELECT media_id, updated_at_ms, progress, score FROM collection_entries",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let Ok(media_id) = MediaId::try_from(row.get::<_, i64>(0)?) else {
                    continue;
                };
                let ts = u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0);
                let progress = u16::try_from(row.get::<_, i64>(2)?).unwrap_or(0);
                let has_score = row.get::<_, Option<i64>>(3)?.is_some();
                local_entries.insert(media_id, (ts, progress, has_score));
            }
        }

        let mut local_tombs: HashMap<MediaId, u64> =
            HashMap::with_capacity(incoming_tombstones.len());
        {
            let mut stmt = tx.prepare_cached(
                "SELECT entity_key, deleted_at_ms FROM sync_tombstones WHERE entity_kind = ?1",
            )?;
            let mut rows = stmt.query(params![SYNC_TOMBSTONE_COLLECTION])?;
            while let Some(row) = rows.next()? {
                let key: String = row.get(0)?;
                if let Ok(num) = key.parse::<u32>() {
                    if let Ok(media_id) = MediaId::try_from(num) {
                        local_tombs.insert(media_id, u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0));
                    }
                }
            }
        }

        let mut changed = 0u32;
        let mut key_buf = String::with_capacity(16);
        {
            let mut upsert_entry = tx.prepare_cached(
                "INSERT INTO collection_entries (media_id, mal_id, status, progress, score, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(media_id) DO UPDATE SET
                     mal_id = COALESCE(excluded.mal_id, collection_entries.mal_id),
                     status = excluded.status,
                     progress = excluded.progress,
                     score = excluded.score,
                     updated_at_ms = excluded.updated_at_ms",
            )?;
            let mut delete_entry =
                tx.prepare_cached("DELETE FROM collection_entries WHERE media_id = ?1")?;
            let mut upsert_tomb = tx.prepare_cached(
                "INSERT INTO sync_tombstones (entity_kind, entity_key, deleted_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(entity_kind, entity_key) DO UPDATE SET
                     deleted_at_ms = MAX(sync_tombstones.deleted_at_ms, excluded.deleted_at_ms)",
            )?;
            let mut delete_tomb = tx.prepare_cached(
                "DELETE FROM sync_tombstones WHERE entity_kind = ?1 AND entity_key = ?2",
            )?;

            // Apply incoming tombstones first.
            for &(media_id, del_ts) in incoming_tombstones {
                let local_del = local_tombs.get(&media_id).copied().unwrap_or(0);
                let local_ts = local_entries.get(&media_id).map(|(t, _, _)| *t);

                if del_ts > local_del {
                    key_buf.clear();
                    let _ = write!(&mut key_buf, "{}", media_id.get());
                    upsert_tomb.execute(params![
                        SYNC_TOMBSTONE_COLLECTION,
                        &key_buf,
                        i64::try_from(del_ts).unwrap_or(i64::MAX),
                    ])?;
                    local_tombs.insert(media_id, del_ts);
                }
                if local_ts.is_some_and(|t| del_ts >= t) {
                    let removed = delete_entry.execute(params![i64::from(media_id.get())])?;
                    if removed > 0 {
                        local_entries.remove(&media_id);
                        changed = changed.saturating_add(1);
                    }
                }
            }

            // Apply incoming live entries if newer than both local entry and winning tombstone.
            for entry in incoming {
                let media_id = entry.media_id;
                let tomb_ts = local_tombs.get(&media_id).copied().unwrap_or(0);
                if tomb_ts >= entry.updated_at_ms {
                    continue;
                }
                let should_apply = match local_entries.get(&media_id).copied() {
                    None => true,
                    Some((local_ts, local_prog, local_has_score)) => {
                        if entry.updated_at_ms > local_ts {
                            true
                        } else if entry.updated_at_ms == local_ts {
                            entry.progress > local_prog
                                || (entry.progress == local_prog
                                    && entry.score.is_some()
                                    && !local_has_score)
                        } else {
                            false
                        }
                    }
                };
                if should_apply {
                    upsert_entry.execute(params![
                        i64::from(media_id.get()),
                        entry.mal_id.map(|m| i64::from(m.get())),
                        i64::from(entry.status as u8),
                        i64::from(entry.progress),
                        entry.score.map(|s| i64::from(s.get())),
                        i64::try_from(entry.updated_at_ms).unwrap_or(i64::MAX),
                    ])?;
                    if tomb_ts > 0 {
                        key_buf.clear();
                        let _ = write!(&mut key_buf, "{}", media_id.get());
                        delete_tomb.execute(params![SYNC_TOMBSTONE_COLLECTION, &key_buf])?;
                        local_tombs.remove(&media_id);
                    }
                    local_entries.insert(
                        media_id,
                        (entry.updated_at_ms, entry.progress, entry.score.is_some()),
                    );
                    changed = changed.saturating_add(1);
                }
            }
        }

        tx.commit()?;
        Ok(changed)
    }

    /// Merges remote watch positions and deletion tombstones using last-write-wins.
    /// Returns the number of local changes applied.
    pub fn merge_watch_positions_with_tombstones(
        &self,
        incoming: &[aniwatch_types::WatchPosition],
        incoming_tombstones: &[(MediaId, EpisodeNumber, u64)],
    ) -> Result<u32, StoreError> {
        if incoming.is_empty() && incoming_tombstones.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;

        let mut local_pos: HashMap<(MediaId, EpisodeNumber), u64> =
            HashMap::with_capacity(incoming.len());
        {
            let mut stmt = tx.prepare_cached(
                "SELECT media_id, episode, updated_at_ms FROM watch_positions",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let (Ok(mid), Ok(ep)) = (
                    MediaId::try_from(row.get::<_, i64>(0)?),
                    EpisodeNumber::try_from(row.get::<_, i64>(1)?),
                ) else {
                    continue;
                };
                let ts = u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0);
                local_pos.insert((mid, ep), ts);
            }
        }

        let mut local_tombs: HashMap<(MediaId, EpisodeNumber), u64> =
            HashMap::with_capacity(incoming_tombstones.len());
        {
            let mut stmt = tx.prepare_cached(
                "SELECT entity_key, deleted_at_ms FROM sync_tombstones WHERE entity_kind = ?1",
            )?;
            let mut rows = stmt.query(params![SYNC_TOMBSTONE_WATCH_POSITION])?;
            while let Some(row) = rows.next()? {
                let key: String = row.get(0)?;
                if let Some((m_str, e_str)) = key.split_once(':') {
                    if let (Ok(m_num), Ok(e_num)) = (m_str.parse::<u32>(), e_str.parse::<u16>()) {
                        if let (Ok(mid), Ok(ep)) =
                            (MediaId::try_from(m_num), EpisodeNumber::try_from(e_num))
                        {
                            local_tombs
                                .insert((mid, ep), u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0));
                        }
                    }
                }
            }
        }

        let mut changed = 0u32;
        let mut key_buf = String::with_capacity(24);
        {
            let mut upsert_pos = tx.prepare_cached(
                "INSERT INTO watch_positions (media_id, episode, position_sec, duration_sec, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(media_id, episode) DO UPDATE SET
                     position_sec = excluded.position_sec,
                     duration_sec = excluded.duration_sec,
                     updated_at_ms = excluded.updated_at_ms",
            )?;
            let mut delete_pos = tx.prepare_cached(
                "DELETE FROM watch_positions WHERE media_id = ?1 AND episode = ?2",
            )?;
            let mut upsert_tomb = tx.prepare_cached(
                "INSERT INTO sync_tombstones (entity_kind, entity_key, deleted_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(entity_kind, entity_key) DO UPDATE SET
                     deleted_at_ms = MAX(sync_tombstones.deleted_at_ms, excluded.deleted_at_ms)",
            )?;
            let mut delete_tomb = tx.prepare_cached(
                "DELETE FROM sync_tombstones WHERE entity_kind = ?1 AND entity_key = ?2",
            )?;

            for &(mid, ep, del_ts) in incoming_tombstones {
                let pair = (mid, ep);
                let local_del = local_tombs.get(&pair).copied().unwrap_or(0);
                if del_ts > local_del {
                    key_buf.clear();
                    let _ = write!(&mut key_buf, "{}:{}", mid.get(), ep.get());
                    upsert_tomb.execute(params![
                        SYNC_TOMBSTONE_WATCH_POSITION,
                        &key_buf,
                        i64::try_from(del_ts).unwrap_or(i64::MAX),
                    ])?;
                    local_tombs.insert(pair, del_ts);
                }
                if local_pos.get(&pair).is_some_and(|&t| del_ts >= t) {
                    let removed =
                        delete_pos.execute(params![i64::from(mid.get()), i64::from(ep.get())])?;
                    if removed > 0 {
                        local_pos.remove(&pair);
                        changed = changed.saturating_add(1);
                    }
                }
            }

            for pos in incoming {
                let pair = (pos.media_id, pos.episode);
                let tomb_ts = local_tombs.get(&pair).copied().unwrap_or(0);
                if tomb_ts >= pos.updated_at_ms {
                    continue;
                }
                let local_ts = local_pos.get(&pair).copied().unwrap_or(0);
                if pos.updated_at_ms > local_ts {
                    upsert_pos.execute(params![
                        i64::from(pos.media_id.get()),
                        i64::from(pos.episode.get()),
                        i64::from(pos.position_sec),
                        i64::from(pos.duration_sec),
                        i64::try_from(pos.updated_at_ms).unwrap_or(i64::MAX),
                    ])?;
                    if tomb_ts > 0 {
                        key_buf.clear();
                        let _ = write!(&mut key_buf, "{}:{}", pos.media_id.get(), pos.episode.get());
                        delete_tomb.execute(params![SYNC_TOMBSTONE_WATCH_POSITION, &key_buf])?;
                        local_tombs.remove(&pair);
                    }
                    local_pos.insert(pair, pos.updated_at_ms);
                    changed = changed.saturating_add(1);
                }
            }
        }

        tx.commit()?;
        Ok(changed)
    }

    /// Batch-loads cached `MediaCard`s in chunks of `ID_BATCH_SIZE` so synced collections
    /// display titles offline without N+1 queries.
    pub fn load_media_cards_by_ids(&self, ids: &[MediaId]) -> Result<Vec<MediaCard>, StoreError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut blobs = Vec::with_capacity(ids.len());
        {
            let conn = self.read_conn();
            for chunk in ids.chunks(ID_BATCH_SIZE) {
                let mut stmt = prepare_id_query(
                    &conn,
                    "SELECT media_id, payload_blob FROM media_cards WHERE media_id",
                    chunk.len(),
                )?;
                let mut rows = stmt.query(rusqlite::params_from_iter(chunk.iter().map(|id| id.get())))?;
                while let Some(row) = rows.next()? {
                    let raw_id: i64 = row.get(0)?;
                    let blob: Vec<u8> = row.get(1)?;
                    if let Ok(mid) = MediaId::try_from(raw_id) {
                        blobs.push((mid, blob));
                    }
                }
            }
        }
        let mut cards = Vec::with_capacity(blobs.len());
        for (mid, blob) in blobs {
            if let Some(card) = self.decode_card_or_evict(mid, &blob, "load_media_cards_by_ids")? {
                cards.push(card);
            }
        }
        Ok(cards)
    }

    /// Inserts cached `MediaCard`s only for IDs not already present locally using a reused buffer.
    pub fn upsert_media_cards_if_missing(
        &self,
        cards: &[MediaCard],
        now_ms: u64,
    ) -> Result<u32, StoreError> {
        if cards.is_empty() {
            return Ok(0);
        }
        let now_i64 = i64::try_from(now_ms).unwrap_or(i64::MAX);
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut inserted = 0u32;
        let mut buf = Vec::with_capacity(512);
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO media_cards (media_id, mal_id, payload_blob, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for card in cards {
                buf.clear();
                buf = postcard::to_extend(card, buf)?;
                let changed = stmt.execute(params![
                    i64::from(card.id.get()),
                    card.mal_id.map(|m| i64::from(m.get())),
                    buf.as_slice(),
                    now_i64,
                ])?;
                if changed > 0 {
                    inserted = inserted.saturating_add(1);
                }
            }
        }
        tx.commit()?;
        Ok(inserted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aniwatch_types::{Score100, WatchPosition, WatchStatus};
    use aniwatch_types::video::VideoSourceKind;

    #[test]
    fn schema_v7_paired_devices_and_encryption_roundtrip() {
        let store = SqliteStore::open_in_memory().expect("open store");
        let id_a = store.get_or_create_wifi_device_id().expect("device id");
        let id_b = store.get_or_create_wifi_device_id().expect("device id repeat");
        assert_eq!(id_a, id_b);

        let secret = [0x42u8; 32];
        store
            .upsert_wifi_paired_device("dev-1", "Phone", &secret, Some("192.168.1.5:47832"), 1000)
            .expect("upsert");

        let list = store.list_wifi_paired_devices().expect("list");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].device_id.as_str(), "dev-1");
        assert_eq!(list[0].device_name.as_str(), "Phone");

        let (name, loaded) = store
            .load_wifi_paired_secret("dev-1")
            .expect("load")
            .expect("present");
        assert_eq!(name.as_str(), "Phone");
        assert_eq!(loaded, secret);

        // Verify stored blob in SQLite is encrypted (not plaintext secret).
        let raw_enc: Vec<u8> = store
            .read_conn()
            .query_row(
                "SELECT shared_secret_enc FROM wifi_paired_devices WHERE device_id = 'dev-1'",
                [],
                |r| r.get(0),
            )
            .expect("raw enc");
        assert_ne!(raw_enc.as_slice(), &secret);

        assert!(store.is_wifi_peer_paired("dev-1").expect("is paired"));
        assert!(!store.is_wifi_peer_paired("dev-missing").expect("not paired"));
        assert!(store.get_wifi_paired_device("dev-1").expect("get").is_some());

        assert!(store.delete_wifi_paired_device("dev-1").expect("delete"));
        assert!(store.list_wifi_paired_devices().expect("list empty").is_empty());
    }

    #[test]
    fn batched_media_card_load_and_completed_download_count() {
        use aniwatch_types::{DownloadStatus, DownloadedEpisode, MediaFormat, VideoQuality};
        use std::sync::Arc;

        let store = SqliteStore::open_in_memory().expect("open store");
        let cards: Vec<MediaCard> = (1u32..=75)
            .map(|n| MediaCard {
                id: MediaId::try_from(n).unwrap(),
                mal_id: None,
                title: SmolStr::from(format!("Title {n}")),
                thumb_url: None,
                cover_url: None,
                genres: Arc::from([]),
                episodes: Some(12),
                year: Some(2024),
                score: None,
                format: MediaFormat::Tv,
                watch_status: None,
            })
            .collect();
        assert_eq!(store.upsert_media_cards_if_missing(&cards, 100).unwrap(), 75);
        assert_eq!(store.upsert_media_cards_if_missing(&cards, 200).unwrap(), 0);

        let ids: Vec<MediaId> = (1u32..=75).map(|n| MediaId::try_from(n).unwrap()).collect();
        let loaded = store.load_media_cards_by_ids(&ids).unwrap();
        assert_eq!(loaded.len(), 75);

        assert_eq!(store.count_completed_downloads().unwrap(), 0);
        store
            .upsert_download(&DownloadedEpisode {
                media_id: MediaId::try_from(1u32).unwrap(),
                episode: EpisodeNumber::try_from(1u16).unwrap(),
                source: VideoSourceKind::Aniliberty,
                translation_id: SmolStr::new_static("al"),
                translation_title: SmolStr::new_static("AL"),
                quality: VideoQuality::Q1080,
                media_title: SmolStr::new_static("T"),
                russian_title: None,
                episode_title: SmolStr::new_static("E1"),
                thumb_url: None,
                file_path: "/tmp/a.mp4".into(),
                status: DownloadStatus::Completed,
                progress_pct: 100,
                downloaded_bytes: 10,
                total_bytes: Some(10),
                duration_sec: 100,
                opening_start_sec: None,
                opening_end_sec: None,
                error_msg: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .unwrap();
        assert_eq!(store.count_completed_downloads().unwrap(), 1);
    }

    #[test]
    fn merge_collection_and_watch_history_respect_tombstones_and_lww() {
        let store = SqliteStore::open_in_memory().expect("open store");
        let m1 = MediaId::try_from(1u32).unwrap();
        let m2 = MediaId::try_from(2u32).unwrap();
        let ep1 = EpisodeNumber::try_from(1u16).unwrap();

        let e1_old = CollectionEntry {
            media_id: m1,
            mal_id: None,
            status: WatchStatus::Watching,
            progress: 2,
            score: None,
            updated_at_ms: 100,
        };
        store.upsert_collection(&e1_old).expect("insert e1");

        // Incoming tie on timestamp prefers higher progress and score.
        let e1_tie = CollectionEntry {
            media_id: m1,
            mal_id: None,
            status: WatchStatus::Watching,
            progress: 5,
            score: Some(Score100::try_from(85u8).unwrap()),
            updated_at_ms: 100,
        };
        let e2_new = CollectionEntry {
            media_id: m2,
            mal_id: None,
            status: WatchStatus::Completed,
            progress: 12,
            score: None,
            updated_at_ms: 200,
        };
        let changed = store
            .merge_collection_with_tombstones(&[e1_tie, e2_new], &[])
            .expect("merge");
        assert_eq!(changed, 2);
        assert_eq!(store.get_collection_entry(m1).unwrap().unwrap().progress, 5);

        // Incoming tombstone newer than e2 deletes it; older than e1 does not delete e1.
        let changed_del = store
            .merge_collection_with_tombstones(&[], &[(m1, 50), (m2, 250)])
            .expect("merge tombstones");
        assert_eq!(changed_del, 1);
        assert!(store.get_collection_entry(m1).unwrap().is_some());
        assert!(store.get_collection_entry(m2).unwrap().is_none());

        // Stale live entry for m2 cannot resurrect it over tombstone(250).
        let e2_stale = CollectionEntry {
            media_id: m2,
            mal_id: None,
            status: WatchStatus::Planning,
            progress: 0,
            score: None,
            updated_at_ms: 220,
        };
        assert_eq!(
            store.merge_collection_with_tombstones(&[e2_stale], &[]).unwrap(),
            0
        );
        assert!(store.get_collection_entry(m2).unwrap().is_none());

        // Watch position tombstone wins over older position.
        store
            .upsert_watch_position(&WatchPosition {
                media_id: m1,
                episode: ep1,
                position_sec: 120,
                duration_sec: 1400,
                updated_at_ms: 500,
            })
            .unwrap();
        assert_eq!(
            store
                .merge_watch_positions_with_tombstones(&[], &[(m1, ep1, 600)])
                .unwrap(),
            1
        );
        assert!(store.list_watch_positions(m1).unwrap().is_empty());

        // Translation merge LWW.
        let tr_old = StoredMediaTranslation {
            source: VideoSourceKind::Aniliberty,
            translation_id: SmolStr::new_static("al"),
        };
        let tr_new = StoredMediaTranslation {
            source: VideoSourceKind::Kodik,
            translation_id: SmolStr::new_static("kodik-610"),
        };
        assert_eq!(
            store.merge_media_translations(&[(m1, tr_old, 100)]).unwrap(),
            1
        );
        assert_eq!(
            store.merge_media_translations(&[(m1, tr_new.clone(), 200)]).unwrap(),
            1
        );
        assert_eq!(
            store.get_media_translation(m1).unwrap().unwrap(),
            tr_new
        );
    }
}
