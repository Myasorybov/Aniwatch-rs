use std::sync::Arc;

use aniwatch_store::{BlobStore, CacheLookup, SqliteStore, MAX_SINGLE_BLOB_BYTES};
use aniwatch_types::{
    AppSettings, CollectionEntry, ImageVariant, MalId, MediaCard, MediaDetail, MediaFormat,
    MediaId, MediaSeason, SafeImageUrl, Score100, WatchStatus,
};
use tempfile::tempdir;

fn sample_card(id: u32) -> MediaCard {
    MediaCard {
        id: MediaId::try_from(id).unwrap(),
        mal_id: Some(MalId::try_from(id + 1000).unwrap()),
        title: format!("Anime #{id}").into(),
        thumb_url: Some(
            SafeImageUrl::try_from("https://s4.anilist.co/file/cover/medium/1.jpg").unwrap(),
        ),
        cover_url: None,
        genres: Arc::from(["Action".into(), "Drama".into()]),
        episodes: Some(12),
        year: Some(2024),
        score: Some(Score100::try_from(85u8).unwrap()),
        format: MediaFormat::Tv,
        watch_status: Some(WatchStatus::Watching),
    }
}

#[test]
fn swr_cache_fresh_stale_miss_and_jitter() {
    let store = SqliteStore::open_in_memory().unwrap();
    let key = "shelf:trending:1";

    assert_eq!(store.swr_get::<Vec<u32>>(key, 1_000).unwrap(), CacheLookup::Miss);

    let spread = SqliteStore::ttl_spread_factor(key);
    assert!((0.80..=1.20).contains(&spread), "spread out of bounds: {spread}");

    store
        .swr_set(key, &vec![1u32, 2, 3], 10_000, 100, Some("etag-v1"))
        .unwrap();
    assert_eq!(store.swr_etag(key).unwrap().as_deref(), Some("etag-v1"));

    // Within 50s -> always Fresh regardless of ±20% jitter (min TTL is 80s).
    assert_eq!(
        store.swr_get::<Vec<u32>>(key, 60_000).unwrap(),
        CacheLookup::Fresh(vec![1, 2, 3])
    );

    // Past 125s -> always Stale regardless of ±20% jitter (max TTL is 120s).
    assert_eq!(
        store.swr_get::<Vec<u32>>(key, 135_000).unwrap(),
        CacheLookup::Stale(vec![1, 2, 3])
    );
}

#[test]
fn collection_crud_and_media_cache() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("aniwatch.db");
    let store = SqliteStore::open(&db_path).unwrap();

    let id1 = MediaId::try_from(10u32).unwrap();
    let id2 = MediaId::try_from(20u32).unwrap();

    store
        .upsert_collection(&CollectionEntry {
            media_id: id1,
            mal_id: Some(MalId::try_from(1010u32).unwrap()),
            status: WatchStatus::Watching,
            progress: 5,
            score: Some(Score100::try_from(80u8).unwrap()),
            updated_at_ms: 100,
        })
        .unwrap();
    store
        .upsert_collection(&CollectionEntry {
            media_id: id2,
            mal_id: None,
            status: WatchStatus::Completed,
            progress: 12,
            score: Some(Score100::try_from(92u8).unwrap()),
            updated_at_ms: 200,
        })
        .unwrap();

    let list = store.list_collection().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].media_id, id2);
    assert_eq!(list[1].media_id, id1);

    assert!(store.delete_collection(id1).unwrap());
    assert!(!store.delete_collection(id1).unwrap());
    assert_eq!(store.list_collection().unwrap().len(), 1);

    let card = sample_card(10);
    store.upsert_media_card(&card, 500).unwrap();
    assert_eq!(store.get_media_card(id1).unwrap(), Some(card.clone()));

    let detail = MediaDetail {
        card,
        native_title: Some("テスト".into()),
        russian_title: Some("Тест".into()),
        banner_url: None,
        description: "Synopsis".into(),
        studios: ["Bones".into()].into_iter().collect(),
        tags: Box::new(["Sci-Fi".into()]),
        duration_mins: Some(24),
        season: Some(MediaSeason::Spring),
        is_adult: false,
        shiki_score: Some(Score100::try_from(86u8).unwrap()),
        related: Box::new([]),
        characters: Box::new([]),
    };
    store.upsert_media_detail(&detail, 600).unwrap();
    assert_eq!(store.get_media_detail(id1).unwrap(), Some(detail));
}

#[test]
fn settings_and_rate_limit_persistence() {
    let store = SqliteStore::open_in_memory().unwrap();
    assert_eq!(store.get_app_settings().unwrap(), AppSettings::default());

    let custom = AppSettings {
        prefer_russian_titles: false,
        enable_ncnn_upscale: true,
        cover_cache_budget_mib: 512,
        max_concurrent_images: 6,
        preferred_quality: 720,
        catalog_source: aniwatch_types::CatalogSource::Shikimori,
        theme_skin: aniwatch_types::ThemeSkin::Amoled,
    };
    store.set_app_settings(&custom, 1_000).unwrap();
    assert_eq!(store.get_app_settings().unwrap(), custom);

    assert_eq!(store.get_rate_limit("anilist").unwrap(), None);
    store.set_rate_limit("anilist", 99_000, 2).unwrap();
    assert_eq!(store.get_rate_limit("anilist").unwrap(), Some((99_000, 2)));
}

#[test]
fn blob_store_put_get_and_lru_eviction() {
    let dir = tempdir().unwrap();
    let db = Arc::new(SqliteStore::open(&dir.path().join("aniwatch.db")).unwrap());
    let blobs = BlobStore::new(dir.path().join("blobs"), 100, db).unwrap();

    let id1 = MediaId::try_from(1u32).unwrap();
    let id2 = MediaId::try_from(2u32).unwrap();
    let id3 = MediaId::try_from(3u32).unwrap();

    // Reject empty and oversized payloads.
    assert!(blobs.put(id1, ImageVariant::Thumb, &[], 1).is_err());
    let oversized = vec![0xABu8; MAX_SINGLE_BLOB_BYTES + 1];
    assert!(blobs.put(id1, ImageVariant::Thumb, &oversized, 1).is_err());

    // Put 45 bytes each for id1 and id2 (total 90 <= 100).
    blobs.put(id1, ImageVariant::Thumb, &[1u8; 45], 10).unwrap();
    blobs.put(id2, ImageVariant::Thumb, &[2u8; 45], 20).unwrap();

    // Touch id1 at t=30 so id2 (t=20) becomes the oldest!
    assert_eq!(
        blobs.get_bytes(id1, ImageVariant::Thumb, 30).unwrap().unwrap().len(),
        45
    );

    // Put id3 (45 bytes -> total would be 135 > 100), should evict id2.
    blobs.put(id3, ImageVariant::Thumb, &[3u8; 45], 40).unwrap();

    assert!(blobs.get_path(id2, ImageVariant::Thumb, 50).unwrap().is_none());
    assert!(blobs.get_path(id1, ImageVariant::Thumb, 50).unwrap().is_some());
    assert!(blobs.get_path(id3, ImageVariant::Thumb, 50).unwrap().is_some());

    let stats = blobs.stats().unwrap();
    assert_eq!(stats.count, 2);
    assert_eq!(stats.total_bytes, 90);
}

#[test]
fn dataset_soa_collection_and_watch_positions() {
    use aniwatch_types::{EpisodeNumber, MediaCardTable, WatchPosition};

    let store = SqliteStore::open_in_memory().unwrap();
    let id1 = MediaId::try_from(1u32).unwrap();
    let id2 = MediaId::try_from(2u32).unwrap();
    let mal1 = MalId::try_from(101u32).unwrap();

    // Populate indexed dataset.
    store
        .bulk_replace_dataset(
            &[(101, "Ковбой Бибоп"), (102, "Триган")],
            &[(101, 1), (102, 2)],
            "2026-12-01",
            Some("\"etag-ds\""),
        )
        .unwrap();

    assert_eq!(store.lookup_mal_id(id1).unwrap(), Some(mal1));
    assert_eq!(
        store.lookup_russian_title(mal1).unwrap().as_deref(),
        Some("Ковбой Бибоп")
    );
    assert_eq!(
        store.lookup_russian_title_by_anilist(id2).unwrap().as_deref(),
        Some("Триган")
    );
    assert_eq!(store.get_dataset_meta("built_at").unwrap().as_deref(), Some("2026-12-01"));

    // SoA MediaCardTable batch upsert + Russian title enrichment.
    let mut cards = MediaCardTable::new();
    let mut c1 = sample_card(1);
    c1.mal_id = None;
    cards.push(c1, None);
    cards.push(sample_card(2), None);

    store.enrich_cards_with_russian_titles(&mut cards).unwrap();
    assert_eq!(cards.mal_ids[0], Some(mal1));
    assert_eq!(cards.russian_titles[0].as_deref(), Some("Ковбой Бибоп"));
    store.upsert_media_card_table(&cards, 1000).unwrap();

    // CollectionTable joined with media_cards + dataset_titles.
    store
        .upsert_collection(&CollectionEntry {
            media_id: id1,
            mal_id: None,
            status: WatchStatus::Watching,
            progress: 4,
            score: Some(Score100::try_from(95u8).unwrap()),
            updated_at_ms: 500,
        })
        .unwrap();

    let coll = store.load_collection_table().unwrap();
    coll.assert_invariants();
    assert_eq!(coll.len(), 1);
    let row = coll.get(0).unwrap();
    assert_eq!(row.title, "Anime #1");
    assert_eq!(row.russian_title, Some("Ковбой Бибоп"));
    assert_eq!(row.display_title(true), "Ковбой Бибоп");

    // Watch positions.
    store
        .upsert_watch_position(&WatchPosition {
            media_id: id1,
            episode: EpisodeNumber::try_from(1u16).unwrap(),
            position_sec: 420,
            duration_sec: 1440,
            updated_at_ms: 1000,
        })
        .unwrap();
    store
        .upsert_watch_position(&WatchPosition {
            media_id: id1,
            episode: EpisodeNumber::try_from(2u16).unwrap(),
            position_sec: 120,
            duration_sec: 1440,
            updated_at_ms: 2000,
        })
        .unwrap();

    let positions = store.list_watch_positions(id1).unwrap();
    assert_eq!(positions.len(), 2);
    assert_eq!(positions[0].episode.get(), 1);
    assert_eq!(positions[0].position_sec, 420);
    assert_eq!(positions[1].episode.get(), 2);
}

#[test]
fn proxy_config_shiki_mirror_and_watch_history() {
    use aniwatch_store::{StoredProxyConfig, StoredProxyMode};
    use aniwatch_types::{EpisodeNumber, WatchPosition};

    let store = SqliteStore::open_in_memory().unwrap();

    // Proxy config roundtrip.
    assert_eq!(store.get_proxy_config().unwrap(), StoredProxyConfig::default());
    let proxy = StoredProxyConfig {
        mode: StoredProxyMode::Socks5,
        url: "socks5://127.0.0.1:1080".into(),
        username: Some("user".into()),
        password: Some("pass".into()),
    };
    store.set_proxy_config(&proxy, 100).unwrap();
    assert_eq!(store.get_proxy_config().unwrap(), proxy);

    // Shikimori mirror roundtrip + clear.
    assert_eq!(store.get_shiki_mirror().unwrap(), None);
    store.set_shiki_mirror(Some("shikimori.me"), 200).unwrap();
    assert_eq!(
        store.get_shiki_mirror().unwrap().as_deref(),
        Some("shikimori.me")
    );
    store.set_shiki_mirror(None, 300).unwrap();
    assert_eq!(store.get_shiki_mirror().unwrap(), None);

    // Watch history joined with media_cards + dataset_titles.
    let id1 = MediaId::try_from(10u32).unwrap();
    store.upsert_media_card(&sample_card(10), 400).unwrap();
    store
        .bulk_replace_dataset(&[(1010, "Аниме #10")], &[(1010, 10)], "2026-12-10", None)
        .unwrap();
    store
        .upsert_watch_position(&WatchPosition {
            media_id: id1,
            episode: EpisodeNumber::try_from(3u16).unwrap(),
            position_sec: 300,
            duration_sec: 1440,
            updated_at_ms: 5000,
        })
        .unwrap();

    let history = store.list_recent_watch_history(10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].media_id, id1);
    assert_eq!(history[0].episode.get(), 3);
    assert_eq!(history[0].title, "Anime #10");
    assert_eq!(history[0].russian_title.as_deref(), Some("Аниме #10"));
}
