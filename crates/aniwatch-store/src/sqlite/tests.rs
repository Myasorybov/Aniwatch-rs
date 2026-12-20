use aniwatch_types::{AppSettings, MediaId};
use rusqlite::params;

use super::{CacheLookup, SqliteStore};

#[test]
fn corrupt_postcard_entries_self_heal_and_evict() {
    let store = SqliteStore::open_in_memory().unwrap();
    let bad_bytes: &[u8] = &[0xFF, 0xFF, 0xFF, 0x7F];
    let id = MediaId::try_from(42u32).unwrap();

    {
        let conn = store.conn.lock();
        conn.execute(
            "INSERT INTO swr_cache (key, payload_blob, fetched_at_ms, ttl_secs, etag)
             VALUES ('bad:swr', ?1, 1000, 900, NULL)",
            params![bad_bytes],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO media_cards (media_id, mal_id, payload_blob, updated_at_ms)
             VALUES (42, NULL, ?1, 1000)",
            params![bad_bytes],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO media_details (media_id, payload_blob, updated_at_ms)
             VALUES (42, ?1, 1000)",
            params![bad_bytes],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO settings_kv (key, value_blob, updated_at_ms)
             VALUES ('app_settings', ?1, 1000)",
            params![bad_bytes],
        )
        .unwrap();
    }

    // swr_get returns Miss and deletes the corrupt row.
    assert_eq!(
        store.swr_get::<Vec<u32>>("bad:swr", 1500).unwrap(),
        CacheLookup::Miss
    );
    {
        let conn = store.conn.lock();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM swr_cache WHERE key = 'bad:swr'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    // get_media_card, get_media_detail, get_app_settings self-heal cleanly.
    assert_eq!(store.get_media_card(id).unwrap(), None);
    assert_eq!(store.get_media_detail(id).unwrap(), None);
    assert_eq!(store.get_app_settings().unwrap(), AppSettings::default());
}

#[test]
fn downloads_crud_and_interrupted_recovery() {
    use aniwatch_types::{
        DownloadStatus, DownloadedEpisode, EpisodeNumber, VideoQuality, VideoSourceKind,
    };
    use smol_str::SmolStr;

    let store = SqliteStore::open_in_memory().unwrap();
    let media_id = MediaId::try_from(154587u32).unwrap();
    let ep1 = EpisodeNumber::try_from(1u16).unwrap();
    let ep2 = EpisodeNumber::try_from(2u16).unwrap();

    let item1 = DownloadedEpisode {
        media_id,
        episode: ep1,
        source: VideoSourceKind::Aniliberty,
        translation_id: SmolStr::new_static("aniliberty"),
        translation_title: SmolStr::new_static("AniLiberty"),
        quality: VideoQuality::Q1080,
        media_title: SmolStr::new_static("Frieren"),
        russian_title: Some(SmolStr::new_static("Фрирен")),
        episode_title: SmolStr::new_static("Конец приключения"),
        thumb_url: None,
        file_path: "/tmp/frieren_01.mp4".into(),
        status: DownloadStatus::Downloading,
        progress_pct: 45,
        downloaded_bytes: 50_000_000,
        total_bytes: Some(100_000_000),
        duration_sec: 1440,
        opening_start_sec: Some(90),
        opening_end_sec: Some(180),
        error_msg: None,
        created_at_ms: 1000,
        updated_at_ms: 2000,
    };
    let mut item2 = item1.clone();
    item2.episode = ep2;
    item2.status = DownloadStatus::Completed;
    item2.progress_pct = 100;
    item2.file_path = "/tmp/frieren_02.mp4".into();

    store.upsert_download(&item1).unwrap();
    store.upsert_download(&item2).unwrap();

    let got = store.get_download(media_id, ep1).unwrap().unwrap();
    assert_eq!(got.status, DownloadStatus::Downloading);
    assert_eq!(got.progress_pct, 45);

    let interrupted = store.mark_interrupted_downloads_failed(3000).unwrap();
    assert_eq!(interrupted, 1);
    let got_after = store.get_download(media_id, ep1).unwrap().unwrap();
    assert_eq!(got_after.status, DownloadStatus::Failed);
    assert!(got_after.error_msg.is_some());

    store
        .update_download_progress(
            media_id,
            ep1,
            DownloadStatus::Completed,
            100,
            100_000_000,
            None,
            None,
            None,
            4000,
        )
        .unwrap();
    assert_eq!(
        store.get_download(media_id, ep1).unwrap().unwrap().status,
        DownloadStatus::Completed
    );

    let list = store.list_downloads_for_media(media_id).unwrap();
    assert_eq!(list.len(), 2);

    let deleted_path = store.delete_download(media_id, ep1).unwrap();
    assert_eq!(deleted_path.as_deref(), Some("/tmp/frieren_01.mp4"));
    assert_eq!(store.list_downloads().unwrap().len(), 1);
}

#[test]
fn file_backed_wal_allows_read_during_write_lock() {
    let dir = std::env::temp_dir().join(format!(
        "aniwatch-wal-ro-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let db_path = dir.join("store.sqlite");
    let store = SqliteStore::open(&db_path).unwrap();
    assert!(store.read_conn.is_some());

    store.set_setting_raw("k", b"hello", 1000).unwrap();

    // Hold the writer mutex while executing a read through the dedicated read-only WAL connection.
    let _write_guard = store.conn.lock();
    let got = store.get_setting_raw("k").unwrap();
    assert_eq!(got.as_deref(), Some(b"hello".as_slice()));
    drop(_write_guard);

    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}
