use std::sync::Arc;

use aniwatch_store::{BlobStore, CacheLookup, SqliteStore, TokenVault, MAX_SINGLE_BLOB_BYTES};
use aniwatch_types::{
    AccountProfile, AppSettings, CollectionEntry, ImageVariant, MalId, MediaCard, MediaDetail,
    MediaFormat, MediaId, MediaSeason, OAuthProvider, OAuthToken, SafeImageUrl, Score100,
    WatchStatus,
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
        auto_skip_opening: true,
        auto_next_episode: false,
        cover_cache_budget_mib: 512,
        max_concurrent_images: 6,
        preferred_quality: 720,
        catalog_source: aniwatch_types::CatalogSource::Shikimori,
        theme_skin: aniwatch_types::ThemeSkin::Amoled,
        player_upscale: aniwatch_types::PlayerUpscaleMode::Anime4kQuality,
        censorship_enabled: false,
    };
    store.set_app_settings(&custom, 1_000).unwrap();
    assert_eq!(store.get_app_settings().unwrap(), custom);

    for player_upscale in [
        aniwatch_types::PlayerUpscaleMode::RtxVsr,
        aniwatch_types::PlayerUpscaleMode::AmdVideoSr,
    ] {
        let settings = AppSettings { player_upscale, ..custom };
        store.set_app_settings(&settings, 1_500).unwrap();
        assert_eq!(store.get_app_settings().unwrap(), settings);
    }

    assert_eq!(store.get_rate_limit("anilist").unwrap(), None);
    store.set_rate_limit("anilist", 99_000, 2).unwrap();
    assert_eq!(store.get_rate_limit("anilist").unwrap(), Some((99_000, 2)));
}

#[test]
fn legacy_settings_preserve_video_and_other_preferences_after_save() {
    let store = SqliteStore::open_in_memory().unwrap();
    let expected = AppSettings {
        prefer_russian_titles: false,
        auto_skip_opening: true,
        auto_next_episode: false,
        cover_cache_budget_mib: 128,
        max_concurrent_images: 2,
        preferred_quality: 480,
        catalog_source: aniwatch_types::CatalogSource::AniList,
        theme_skin: aniwatch_types::ThemeSkin::Light,
        player_upscale: aniwatch_types::PlayerUpscaleMode::Anime4kQuality,
        censorship_enabled: true,
    };
    for obsolete_flag in [false, true] {
        // Postcard encodes struct fields in order, without names or a field count.
        let v1 = (
            expected.prefer_russian_titles,
            obsolete_flag,
            expected.auto_skip_opening,
            expected.auto_next_episode,
            expected.cover_cache_budget_mib,
            expected.max_concurrent_images,
            expected.preferred_quality,
            expected.catalog_source,
            expected.theme_skin,
            expected.player_upscale,
        );
        store.set_setting("app_settings", &v1, 1_000).unwrap();
        assert_eq!(store.get_app_settings().unwrap(), expected);

        let v2 = (v1, false);
        store.set_setting("app_settings", &v2, 2_000).unwrap();
        let migrated = store.get_app_settings().unwrap();
        assert_eq!(
            migrated,
            AppSettings {
                censorship_enabled: false,
                ..expected
            }
        );
        store.set_app_settings(&migrated, 3_000).unwrap();
        assert_eq!(store.get_app_settings().unwrap(), migrated);
    }
}

#[test]
fn truncated_settings_are_evicted_instead_of_shifting_preferences() {
    let store = SqliteStore::open_in_memory().unwrap();
    store.set_app_settings(&AppSettings::default(), 1_000).unwrap();
    let mut blob = store.get_setting_raw("app_settings").unwrap().unwrap();
    blob.pop();
    store.set_setting_raw("app_settings", &blob, 2_000).unwrap();
    assert_eq!(store.get_app_settings().unwrap(), AppSettings::default());
    assert!(store.get_setting_raw("app_settings").unwrap().is_none());
}

#[test]
fn player_extra_prefs_round_trip_and_legacy_migration() {
    use aniwatch_store::StoredPlayerExtraPrefs;
    use smol_str::SmolStr;

    let store = SqliteStore::open_in_memory().unwrap();
    assert_eq!(
        store.get_player_extra_prefs().unwrap(),
        StoredPlayerExtraPrefs::default()
    );
    assert!(!store.get_player_extra_prefs().unwrap().auto_next_on_ending);

    let custom = StoredPlayerExtraPrefs {
        auto_skip_ending: true,
        hud_auto_hide_ms: 4000,
        preferred_audio_lang: Some(SmolStr::new_static("rus")),
        preferred_sub_lang: Some(SmolStr::new_static("off")),
        auto_next_on_ending: true,
    };
    store.set_player_extra_prefs(&custom, 1_000).unwrap();
    assert_eq!(store.get_player_extra_prefs().unwrap(), custom);

    for auto_skip_ending in [false, true] {
        let legacy = (
            auto_skip_ending,
            6000u32,
            Some(SmolStr::new_static("jpn")),
            None::<SmolStr>,
        );
        store
            .set_setting("player_extra_prefs", &legacy, 2_000)
            .unwrap();
        let migrated = store.get_player_extra_prefs().unwrap();
        assert_eq!(
            migrated,
            StoredPlayerExtraPrefs {
                auto_skip_ending,
                hud_auto_hide_ms: 6000,
                preferred_audio_lang: Some(SmolStr::new_static("jpn")),
                preferred_sub_lang: None,
                auto_next_on_ending: false,
            }
        );
    }

    let mut blob = store.get_setting_raw("player_extra_prefs").unwrap().unwrap();
    blob.pop();
    store
        .set_setting_raw("player_extra_prefs", &blob, 3_000)
        .unwrap();
    assert_eq!(
        store.get_player_extra_prefs().unwrap(),
        StoredPlayerExtraPrefs::default()
    );
    assert!(store.get_setting_raw("player_extra_prefs").unwrap().is_none());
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

#[test]
fn player_state_and_media_translation_roundtrip() {
    use aniwatch_store::{StoredMediaTranslation, StoredPlayerState};
    use aniwatch_types::video::VideoSourceKind;

    let store = SqliteStore::open_in_memory().unwrap();
    assert_eq!(store.get_player_state().unwrap(), StoredPlayerState::default());

    let p_state = StoredPlayerState {
        volume: 65,
        muted: true,
        speed_x100: 150,
    };
    store.set_player_state(&p_state, 1000).unwrap();
    assert_eq!(store.get_player_state().unwrap(), p_state);

    let media_id = MediaId::try_from(42u32).unwrap();
    assert_eq!(store.get_media_translation(media_id).unwrap(), None);

    let tr = StoredMediaTranslation {
        source: VideoSourceKind::Kodik,
        translation_id: "610".into(),
    };
    store.set_media_translation(media_id, &tr, 2000).unwrap();
    assert_eq!(store.get_media_translation(media_id).unwrap(), Some(tr));
}

#[test]
fn token_vault_and_oauth_accounts_and_merge() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("aniwatch.db");
    let vault = TokenVault::open_for_db(&db_path).unwrap();

    let secret = b"my-secret-oauth-token-12345";
    let mut enc = vault.encrypt(secret);
    assert_eq!(vault.decrypt(&enc).unwrap(), secret);
    enc[20] ^= 0x01; // tamper ciphertext
    assert!(vault.decrypt(&enc).is_err());

    let store = SqliteStore::open(&db_path).unwrap();
    let profile = AccountProfile {
        provider: OAuthProvider::AniList,
        user_id: 999,
        username: "ivan_test".into(),
        avatar_url: Some(SafeImageUrl::try_from("https://s4.anilist.co/avatar/1.png").unwrap()),
        synced_at_ms: None,
    };
    let tok = OAuthToken::try_from("anilist-bearer-xyz").unwrap();
    store
        .save_oauth_account(&profile, Some(&tok), None, Some(2_000_000), 1000)
        .unwrap();

    let status = store.auth_status().unwrap();
    assert_eq!(status.anilist.as_ref().unwrap().username, "ivan_test");
    assert!(status.shikimori.is_none());

    let (loaded_prof, loaded_tok, loaded_ref, exp) = store
        .load_oauth_token(OAuthProvider::AniList)
        .unwrap()
        .unwrap();
    assert_eq!(loaded_prof.user_id, 999);
    assert_eq!(loaded_tok.unwrap().expose_secret(), "anilist-bearer-xyz");
    assert!(loaded_ref.is_none());
    assert_eq!(exp, Some(2_000_000));

    store
        .update_account_synced_at(OAuthProvider::AniList, 5555)
        .unwrap();
    assert_eq!(
        store
            .auth_status()
            .unwrap()
            .anilist
            .unwrap()
            .synced_at_ms,
        Some(5555)
    );

    // Reverse dataset lookup
    store
        .bulk_replace_dataset(&[(1535, "Тетрадь смерти")], &[(1535, 1535)], "v1", None)
        .unwrap();
    assert_eq!(
        store
            .lookup_anilist_by_mal(MalId::try_from(1535u32).unwrap())
            .unwrap(),
        Some(MediaId::try_from(1535u32).unwrap())
    );

    // Collection merge: last-write-wins by updated_at_ms
    let local_newer = CollectionEntry {
        media_id: MediaId::try_from(1u32).unwrap(),
        mal_id: Some(MalId::try_from(1u32).unwrap()),
        status: WatchStatus::Completed,
        progress: 26,
        score: Some(Score100::try_from(90u8).unwrap()),
        updated_at_ms: 5000,
    };
    store.upsert_collection(&local_newer).unwrap();

    let remote_older = CollectionEntry {
        media_id: MediaId::try_from(1u32).unwrap(),
        mal_id: Some(MalId::try_from(1u32).unwrap()),
        status: WatchStatus::Watching,
        progress: 5,
        score: None,
        updated_at_ms: 3000,
    };
    let remote_new = CollectionEntry {
        media_id: MediaId::try_from(2u32).unwrap(),
        mal_id: None,
        status: WatchStatus::Planning,
        progress: 0,
        score: None,
        updated_at_ms: 4000,
    };
    let (imported, skipped) = store
        .merge_collection_entries(&[remote_older, remote_new])
        .unwrap();
    assert_eq!(imported, 1);
    assert_eq!(skipped, 1);
    assert_eq!(store.list_collection().unwrap().len(), 2);

    store.delete_oauth_account(OAuthProvider::AniList).unwrap();
    assert!(store.auth_status().unwrap().anilist.is_none());
}

#[test]
fn bulk_replace_dataset_deduplicates_conflicting_ids() {
    let store = SqliteStore::open_in_memory().unwrap();
    assert_eq!(
        store.dataset_stats().unwrap(),
        aniwatch_store::DatasetStats::default()
    );

    // Duplicate mal_id in titles and duplicate anilist_id in mal_map (as in animori-data 2026.12.14-2124).
    store
        .bulk_replace_dataset(
            &[
                (120, "Первое название"),
                (120, "Обновлённое название"),
                (500, "Вторичный МАЛ"),
            ],
            &[(500, 42), (120, 42), (501, 43)],
            "2026-12-14T21:24:21.420Z",
            Some("\"etag-2026\""),
        )
        .unwrap();

    let id42 = MediaId::try_from(42u32).unwrap();
    let mal120 = MalId::try_from(120u32).unwrap();
    assert_eq!(store.lookup_mal_id(id42).unwrap(), Some(mal120));
    assert_eq!(
        store.lookup_russian_title_by_anilist(id42).unwrap().as_deref(),
        Some("Обновлённое название")
    );

    let stats = store.dataset_stats().unwrap();
    assert_eq!(stats.titles_count, 2);
    assert_eq!(stats.pairs_count, 2);
    assert_eq!(
        stats.built_at.as_deref(),
        Some("2026-12-14T21:24:21.420Z")
    );
}

#[test]
fn proxy_password_is_encrypted_at_rest_and_redacted_in_debug() {
    use aniwatch_store::{StoredProxyConfig, StoredProxyMode};

    let store = SqliteStore::open_in_memory().unwrap();
    let cfg = StoredProxyConfig {
        mode: StoredProxyMode::Http,
        url: "http://127.0.0.1:8080".into(),
        username: Some("alice".into()),
        password: Some("super-secret-proxy-pass".into()),
    };
    let dbg = format!("{cfg:?}");
    assert!(!dbg.contains("super-secret-proxy-pass"));
    assert!(dbg.contains("REDACTED"));

    store.set_proxy_config(&cfg, 1000).unwrap();
    let raw_blob = store.get_setting_raw("proxy_config").unwrap().unwrap();
    assert!(
        !raw_blob
            .windows(b"super-secret-proxy-pass".len())
            .any(|w| w == b"super-secret-proxy-pass"),
        "plaintext password must not be stored in proxy_config blob"
    );

    let loaded = store.get_proxy_config().unwrap();
    assert_eq!(loaded, cfg);
}

#[test]
fn oauth_user_switch_clears_previous_tokens() {
    let store = SqliteStore::open_in_memory().unwrap();
    let p1 = AccountProfile {
        provider: OAuthProvider::Shikimori,
        user_id: 100,
        username: "user_one".into(),
        avatar_url: None,
        synced_at_ms: Some(1000),
    };
    let tok1 = OAuthToken::try_from("token-user-one").unwrap();
    store
        .save_oauth_account(&p1, Some(&tok1), None, Some(999_999), 1000)
        .unwrap();

    // Switching to a different user_id without tokens (nickname connect) must NOT inherit user 100's token.
    let p2 = AccountProfile {
        provider: OAuthProvider::Shikimori,
        user_id: 200,
        username: "user_two".into(),
        avatar_url: None,
        synced_at_ms: None,
    };
    store
        .save_oauth_account(&p2, None, None, None, 2000)
        .unwrap();

    let (loaded_profile, access, refresh, expires) =
        store.load_oauth_token(OAuthProvider::Shikimori).unwrap().unwrap();
    assert_eq!(loaded_profile.user_id, 200);
    assert!(access.is_none());
    assert!(refresh.is_none());
    assert!(expires.is_none());
}

#[test]
fn upsert_media_card_table_matches_single_card_wire_format() {
    use aniwatch_types::MediaCardTable;

    let store = SqliteStore::open_in_memory().unwrap();
    let card = sample_card(77);
    let mut table = MediaCardTable::new();
    table.push(card.clone(), Some("Тест".into()));

    store.upsert_media_card_table(&table, 1000).unwrap();
    let loaded = store.get_media_card(card.id).unwrap().unwrap();
    assert_eq!(loaded, card);
}

#[test]
fn get_collection_entry_and_prune_expired_swr() {
    let store = SqliteStore::open_in_memory().unwrap();
    let id1 = MediaId::try_from(11u32).unwrap();
    let entry = CollectionEntry {
        media_id: id1,
        mal_id: None,
        status: WatchStatus::Watching,
        progress: 3,
        score: None,
        updated_at_ms: 500,
    };
    store.upsert_collection(&entry).unwrap();
    assert_eq!(store.get_collection_entry(id1).unwrap(), Some(entry));
    assert_eq!(
        store
            .get_collection_entry(MediaId::try_from(999u32).unwrap())
            .unwrap(),
        None
    );

    store.swr_set("expired_1", &1u32, 1_000, 10, None).unwrap();
    store
        .swr_set("permanent_1", &2u32, 1_000, u64::MAX, None)
        .unwrap();
    let removed = store.prune_expired_swr(100_000, 10).unwrap();
    assert_eq!(removed, 1);
    assert_eq!(
        store.swr_get::<u32>("expired_1", 100_000).unwrap(),
        CacheLookup::Miss
    );
    assert_eq!(
        store.swr_get::<u32>("permanent_1", 100_000).unwrap(),
        CacheLookup::Fresh(2)
    );
}

#[test]
fn search_russian_titles_handles_cyrillic_yo_punctuation_and_ranking() {
    let store = SqliteStore::open_in_memory().unwrap();

    // Empty database
    let empty = store.search_russian_titles("фрирен", 20).unwrap();
    assert!(!empty.dataset_non_empty);
    assert!(empty.media_ids.is_empty());
    assert!(empty.exact_ids.is_empty());
    assert_eq!(empty.total_matches, 0);

    let titles = [
        (52991, "Провожающая в последний путь Фрирен"),
        (34572, "Чёрный клевер"),
        (38000, "Клинок, рассекающий демонов"),
        (44511, "Человек-бензопила"),
        (31240, "Re:Zero. Жизнь с нуля в альтернативном мире"),
        (19, "Монстр"),
        (90001, "Монстр за соседней партой"),
        (90002, "Мой карманный монстр"),
    ];
    let mal_map = [
        (52991, 154587),
        (34572, 97940),
        (38000, 101922),
        (44511, 127230),
        (31240, 21355),
        (19, 19),
        (90001, 200019),
        (90002, 300019),
    ];
    store
        .bulk_replace_dataset(&titles, &mal_map, "v1", None)
        .unwrap();

    // Case-insensitive Cyrillic word match
    let frieren = store.search_russian_titles("ФРИРЕН", 20).unwrap();
    assert!(frieren.dataset_non_empty);
    assert_eq!(frieren.media_ids, vec![MediaId::try_from(154587u32).unwrap()]);
    assert!(frieren.exact_ids.is_empty());

    // ё -> е normalization
    let clover = store.search_russian_titles("черный клевер", 20).unwrap();
    assert_eq!(clover.media_ids, vec![MediaId::try_from(97940u32).unwrap()]);
    assert_eq!(clover.exact_ids, vec![MediaId::try_from(97940u32).unwrap()]);

    // Punctuation stripping (comma, hyphen)
    let kimetsu = store
        .search_russian_titles("клинок рассекающий демонов", 20)
        .unwrap();
    assert_eq!(kimetsu.media_ids, vec![MediaId::try_from(101922u32).unwrap()]);
    let csm = store.search_russian_titles("человек бензопила", 20).unwrap();
    assert_eq!(csm.media_ids, vec![MediaId::try_from(127230u32).unwrap()]);

    // Mixed Latin + Cyrillic / out-of-order tokens
    let rezero = store.search_russian_titles("re zero жизнь", 20).unwrap();
    assert_eq!(rezero.media_ids, vec![MediaId::try_from(21355u32).unwrap()]);

    // Exact match ranked ahead of prefix and word-boundary matches
    let monster = store.search_russian_titles("монстр", 20).unwrap();
    assert_eq!(monster.total_matches, 3);
    assert_eq!(
        monster.exact_ids,
        vec![MediaId::try_from(19u32).unwrap()]
    );
    assert_eq!(
        monster.media_ids,
        vec![
            MediaId::try_from(19u32).unwrap(),
            MediaId::try_from(200019u32).unwrap(),
            MediaId::try_from(300019u32).unwrap(),
        ]
    );

    // Punctuation-only query returns empty with dataset_non_empty == true
    let punct = store.search_russian_titles("!!! — ...", 20).unwrap();
    assert!(punct.dataset_non_empty);
    assert!(punct.media_ids.is_empty());
    assert_eq!(punct.total_matches, 0);
}

#[test]
fn enrich_related_with_russian_titles_fills_missing_mal_and_russian() {
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .bulk_replace_dataset(
            &[
                (52991, "Провожающая в последний путь Фрирен"),
                (31240, "Re:Zero. Жизнь с нуля"),
            ],
            &[(52991, 154587), (31240, 21355)],
            "v1",
            None,
        )
        .unwrap();

    let mut related = vec![
        aniwatch_types::RelatedMedia {
            id: MediaId::try_from(154587u32).unwrap(),
            mal_id: None,
            title: "Frieren".into(),
            russian_title: None,
            relation: "SEQUEL".into(),
            thumb_url: None,
            cover_url: None,
        },
        aniwatch_types::RelatedMedia {
            id: MediaId::try_from(21355u32).unwrap(),
            mal_id: Some(MalId::try_from(31240u32).unwrap()),
            title: "Re:Zero".into(),
            russian_title: Some("Уже есть".into()),
            relation: "PREQUEL".into(),
            thumb_url: None,
            cover_url: None,
        },
    ];
    store
        .enrich_related_with_russian_titles(&mut related)
        .unwrap();

    assert_eq!(related[0].mal_id, Some(MalId::try_from(52991u32).unwrap()));
    assert_eq!(
        related[0].russian_title.as_deref(),
        Some("Провожающая в последний путь Фрирен")
    );
    assert_eq!(related[1].russian_title.as_deref(), Some("Уже есть"));
}
