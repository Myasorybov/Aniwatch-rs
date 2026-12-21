use crate::error::StoreError;

use super::SqliteStore;

const CURRENT_SCHEMA_VERSION: u32 = 7;

impl SqliteStore {
    pub(super) fn migrate(&self) -> Result<(), StoreError> {
        let mut conn = self.conn.lock();
        let version: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version >= CURRENT_SCHEMA_VERSION {
            return Ok(());
        }

        let tx = conn.transaction()?;
        if version < 1 {
            tx.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS swr_cache (
                    key TEXT PRIMARY KEY NOT NULL,
                    payload_blob BLOB NOT NULL,
                    fetched_at_ms INTEGER NOT NULL,
                    ttl_secs INTEGER NOT NULL,
                    etag TEXT
                );

                CREATE TABLE IF NOT EXISTS media_cards (
                    media_id INTEGER PRIMARY KEY NOT NULL,
                    mal_id INTEGER,
                    payload_blob BLOB NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_media_cards_mal ON media_cards(mal_id);

                CREATE TABLE IF NOT EXISTS media_details (
                    media_id INTEGER PRIMARY KEY NOT NULL,
                    payload_blob BLOB NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS collection_entries (
                    media_id INTEGER PRIMARY KEY NOT NULL,
                    mal_id INTEGER,
                    status INTEGER NOT NULL,
                    progress INTEGER NOT NULL,
                    score INTEGER,
                    updated_at_ms INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_collection_status ON collection_entries(status);

                CREATE TABLE IF NOT EXISTS settings_kv (
                    key TEXT PRIMARY KEY NOT NULL,
                    value_blob BLOB NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS blob_index (
                    blob_key TEXT PRIMARY KEY NOT NULL,
                    size_bytes INTEGER NOT NULL,
                    last_accessed_at_ms INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_blob_lru ON blob_index(last_accessed_at_ms ASC);

                CREATE TABLE IF NOT EXISTS rate_limit_state (
                    source TEXT PRIMARY KEY NOT NULL,
                    pause_until_ms INTEGER NOT NULL,
                    fail_streak INTEGER NOT NULL
                );
                ",
            )?;
        }
        if version < 2 {
            tx.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS dataset_titles (
                    mal_id INTEGER PRIMARY KEY NOT NULL,
                    ru_title TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS dataset_mal_map (
                    anilist_id INTEGER PRIMARY KEY NOT NULL,
                    mal_id INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS dataset_meta (
                    key TEXT PRIMARY KEY NOT NULL,
                    value TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS watch_positions (
                    media_id INTEGER NOT NULL,
                    episode INTEGER NOT NULL,
                    position_sec INTEGER NOT NULL,
                    duration_sec INTEGER NOT NULL,
                    updated_at_ms INTEGER NOT NULL,
                    PRIMARY KEY (media_id, episode)
                );
                ",
            )?;
        }
        if version < 3 {
            // Pre-SoA AoS postcard blobs in swr_cache are incompatible with SoA tables.
            tx.execute("DELETE FROM swr_cache", [])?;
        }
        if version < 4 {
            tx.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS oauth_accounts (
                    provider INTEGER PRIMARY KEY NOT NULL,
                    user_id INTEGER NOT NULL,
                    username TEXT NOT NULL,
                    avatar_url TEXT,
                    access_token_enc BLOB,
                    refresh_token_enc BLOB,
                    expires_at_ms INTEGER,
                    synced_at_ms INTEGER,
                    updated_at_ms INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_dataset_mal_map_mal ON dataset_mal_map(mal_id);
                ",
            )?;
        }
        if version < 5 {
            tx.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS downloaded_episodes (
                    media_id INTEGER NOT NULL,
                    episode INTEGER NOT NULL,
                    source INTEGER NOT NULL,
                    translation_id TEXT NOT NULL,
                    translation_title TEXT NOT NULL,
                    quality INTEGER NOT NULL,
                    media_title TEXT NOT NULL,
                    russian_title TEXT,
                    episode_title TEXT NOT NULL,
                    thumb_url TEXT,
                    file_path TEXT NOT NULL,
                    status INTEGER NOT NULL,
                    progress_pct INTEGER NOT NULL,
                    downloaded_bytes INTEGER NOT NULL,
                    total_bytes INTEGER,
                    duration_sec INTEGER NOT NULL,
                    opening_start_sec INTEGER,
                    opening_end_sec INTEGER,
                    error_msg TEXT,
                    created_at_ms INTEGER NOT NULL,
                    updated_at_ms INTEGER NOT NULL,
                    PRIMARY KEY (media_id, episode)
                );
                CREATE INDEX IF NOT EXISTS idx_downloads_status ON downloaded_episodes(status, updated_at_ms DESC);
                ",
            )?;
        }
        if version < 6 {
            tx.execute_batch(
                "
                CREATE INDEX IF NOT EXISTS idx_watch_positions_updated
                    ON watch_positions(updated_at_ms DESC);
                CREATE INDEX IF NOT EXISTS idx_collection_updated
                    ON collection_entries(updated_at_ms DESC);
                CREATE INDEX IF NOT EXISTS idx_downloads_updated
                    ON downloaded_episodes(updated_at_ms DESC, media_id ASC, episode ASC);
                ",
            )?;
        }
        if version < 7 {
            tx.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS sync_tombstones (
                    entity_kind INTEGER NOT NULL,
                    entity_key TEXT NOT NULL,
                    deleted_at_ms INTEGER NOT NULL,
                    PRIMARY KEY (entity_kind, entity_key)
                );
                CREATE INDEX IF NOT EXISTS idx_sync_tombstones_deleted
                    ON sync_tombstones(deleted_at_ms);

                CREATE TABLE IF NOT EXISTS wifi_paired_devices (
                    device_id TEXT PRIMARY KEY NOT NULL,
                    device_name TEXT NOT NULL,
                    shared_secret_enc BLOB NOT NULL,
                    last_addr TEXT,
                    last_synced_at_ms INTEGER,
                    paired_at_ms INTEGER NOT NULL
                );
                ",
            )?;
        }
        tx.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
        tx.commit()?;
        Ok(())
    }
}
