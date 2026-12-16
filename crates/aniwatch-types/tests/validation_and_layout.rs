use std::sync::Arc;

use aniwatch_types::{
    diff_viewport_into, season_and_year_from_unix_secs, select_spotlight_ids, AiringTable,
    AppSettings, CollectionEntry, CollectionTable, EpisodeNumber, EpisodeTable, HomeSnapshot,
    ImageId, ImageKey, ImageVariant, MalId, MediaCard, MediaCardTable, MediaFormat, MediaId,
    MediaSeason, NetHealth, OAuthToken, SafeImageUrl, Score100, ShelfKind, ShelfSnapshot,
    UiCommand, UiEvent, ViewportRange, WatchStatus,
};

#[test]
fn ids_reject_zero_and_negative() {
    assert!(MediaId::try_from(0u32).is_err());
    assert!(MediaId::try_from(-1i64).is_err());
    assert!(MediaId::try_from(i64::from(u32::MAX) + 1).is_err());
    assert_eq!(MediaId::try_from(42u32).unwrap().get(), 42);

    assert!(MalId::try_from(0u32).is_err());
    assert_eq!(MalId::try_from(1535i64).unwrap().get(), 1535);

    assert!(ImageId::try_from(0u32).is_err());
    assert_eq!(ImageId::try_from(7u32).unwrap().get(), 7);
}

#[test]
fn score_and_episode_boundaries() {
    assert_eq!(Score100::try_from(0u8).unwrap().get(), 0);
    assert_eq!(Score100::try_from(100u8).unwrap().get(), 100);
    assert!(Score100::try_from(101u8).is_err());
    assert!(Score100::try_from(-5i64).is_err());

    assert!(EpisodeNumber::try_from(0u16).is_err());
    assert_eq!(EpisodeNumber::try_from(1u16).unwrap().get(), 1);
    assert_eq!(EpisodeNumber::try_from(u16::MAX).unwrap().get(), u16::MAX);
}

#[test]
fn safe_image_url_validation() {
    assert!(SafeImageUrl::try_from("https://s4.anilist.co/file/anilistcdn/media/anime/cover/medium/1.jpg").is_ok());
    assert!(SafeImageUrl::try_from("").is_err());
    assert!(SafeImageUrl::try_from("http://example.com/a.jpg").is_err());
    assert!(SafeImageUrl::try_from("https://").is_err());
    assert!(SafeImageUrl::try_from("https://example.com/a b.jpg").is_err());
    let too_long = format!("https://example.com/{}", "a".repeat(2050));
    assert!(SafeImageUrl::try_from(too_long).is_err());
}

#[test]
fn serde_rejects_invalid_deserialized_values() {
    assert!(serde_json::from_str::<MediaId>("0").is_err());
    assert!(serde_json::from_str::<Score100>("150").is_err());
    assert!(serde_json::from_str::<EpisodeNumber>("0").is_err());
    assert!(serde_json::from_str::<SafeImageUrl>("\"http://insecure.local/x.png\"").is_err());
}

#[test]
fn viewport_range_validation() {
    assert!(ViewportRange::new(1, 0, 10, 0, 20).is_ok());
    assert!(ViewportRange::new(1, 11, 10, 0, 20).is_err());
    assert!(ViewportRange::new(1, 0, 10, 25, 20).is_err());
}

#[test]
fn postcard_roundtrip_home_and_commands() {
    let card = MediaCard {
        id: MediaId::try_from(1u32).unwrap(),
        mal_id: Some(MalId::try_from(1u32).unwrap()),
        title: "Cowboy Bebop".into(),
        thumb_url: Some(
            SafeImageUrl::try_from("https://s4.anilist.co/file/cover/medium/1.jpg").unwrap(),
        ),
        cover_url: None,
        genres: Arc::from(["Action".into(), "Sci-Fi".into()]),
        episodes: Some(26),
        year: Some(1998),
        score: Some(Score100::try_from(89u8).unwrap()),
        format: MediaFormat::Tv,
        watch_status: Some(WatchStatus::Completed),
    };

    let mut cards = MediaCardTable::new();
    cards.push(card, Some("Ковбой Бибоп".into()));

    let event = UiEvent::HomeUpdated(Box::new(HomeSnapshot {
        shelves: Box::new([ShelfSnapshot {
            kind: ShelfKind::Top,
            title: "Top Rated".into(),
            cards,
            has_more: true,
        }]),
        airing: AiringTable::new(),
        net_health: NetHealth {
            online: true,
            anilist_rate_limited: false,
            anilist_blocked: false,
            active_source: aniwatch_types::CatalogSource::Auto,
            retry_after_secs: 0,
            in_flight: 1,
        },
        from_cache: true,
        generated_at_ms: 1_700_000_000_000,
    }));

    let bytes = postcard::to_allocvec(&event).unwrap();
    let decoded: UiEvent = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(event, decoded);

    let cmd = UiCommand::UpdateSettings(AppSettings::default());
    let cmd_bytes = postcard::to_allocvec(&cmd).unwrap();
    let cmd_decoded: UiCommand = postcard::from_bytes(&cmd_bytes).unwrap();
    assert_eq!(cmd, cmd_decoded);

    let key = ImageKey {
        id: ImageId::try_from(99u32).unwrap(),
        variant: ImageVariant::Thumb,
    };
    let key_bytes = postcard::to_allocvec(&key).unwrap();
    let key_decoded: ImageKey = postcard::from_bytes(&key_bytes).unwrap();
    assert_eq!(key, key_decoded);
}

#[test]
fn soa_tables_invariants_filter_and_sort() {
    let mut table = MediaCardTable::with_capacity(2);
    table.push(
        MediaCard {
            id: MediaId::try_from(1u32).unwrap(),
            mal_id: Some(MalId::try_from(1u32).unwrap()),
            title: "Show A".into(),
            thumb_url: None,
            cover_url: None,
            genres: Arc::from([]),
            episodes: Some(12),
            year: Some(2024),
            score: Some(Score100::try_from(88u8).unwrap()),
            format: MediaFormat::Tv,
            watch_status: Some(WatchStatus::Watching),
        },
        Some("Шоу А".into()),
    );
    table.push(
        MediaCard {
            id: MediaId::try_from(2u32).unwrap(),
            mal_id: None,
            title: "Movie B".into(),
            thumb_url: None,
            cover_url: None,
            genres: Arc::from([]),
            episodes: Some(1),
            year: Some(2023),
            score: Some(Score100::try_from(70u8).unwrap()),
            format: MediaFormat::Movie,
            watch_status: None,
        },
        None,
    );
    table.assert_invariants();
    assert_eq!(table.ids_slice(0..10).len(), 2);
    assert_eq!(
        table.filter_indices(Some(MediaFormat::Tv), Some(Score100::try_from(80u8).unwrap()), None),
        vec![0]
    );
    assert_eq!(table.get(0).unwrap().display_title(true), "Шоу А");
    assert!(table.set_watch_status(MediaId::try_from(2u32).unwrap(), Some(WatchStatus::Planning)));
    assert_eq!(table.watch_statuses[1], Some(WatchStatus::Planning));

    let mut coll = CollectionTable::new();
    coll.push(
        &CollectionEntry {
            media_id: MediaId::try_from(1u32).unwrap(),
            mal_id: None,
            status: WatchStatus::Watching,
            progress: 3,
            score: None,
            updated_at_ms: 100,
        },
        Some(12),
        "Show A".into(),
        None,
        None,
    );
    coll.assert_invariants();
    assert_eq!(coll.filter_by_status(Some(WatchStatus::Watching)), vec![0]);
    assert_eq!(coll.find_index(MediaId::try_from(1u32).unwrap()), Some(0));

    let mut airing = AiringTable::new();
    airing.push(
        MediaId::try_from(2u32).unwrap(),
        EpisodeNumber::try_from(5u16).unwrap(),
        200,
        "Later".into(),
        None,
        None,
    );
    airing.push(
        MediaId::try_from(1u32).unwrap(),
        EpisodeNumber::try_from(1u16).unwrap(),
        100,
        "Earlier".into(),
        None,
        None,
    );
    airing.sort_by_airing_at();
    airing.assert_invariants();
    assert_eq!(airing.get(0).unwrap().title, "Earlier");

    let mut eps = EpisodeTable::new();
    eps.push(1, "Ep 1".into(), None, None, None, Some(90), Some(180), false, 45, 1440);
    eps.assert_invariants();
    assert_eq!(eps.find_by_number(1), Some(0));
}

#[test]
fn oauth_token_validation_and_debug_redaction() {
    assert!(OAuthToken::try_from("").is_err());
    assert!(OAuthToken::try_from("   \t  ").is_err());
    assert!(OAuthToken::try_from("tok\nen").is_err());
    assert!(OAuthToken::try_from("tok\x7fen").is_err());
    let oversized = "a".repeat(OAuthToken::MAX_LEN + 1);
    assert!(OAuthToken::try_from(oversized).is_err());

    let tok = OAuthToken::try_from("  super-secret-bearer-token  ").unwrap();
    assert_eq!(tok.expose_secret(), "super-secret-bearer-token");
    let dbg = format!("{tok:?}");
    assert!(!dbg.contains("super-secret-bearer-token"));
    assert!(dbg.contains("REDACTED"));
    assert!(serde_json::from_str::<OAuthToken>("\"\"").is_err());
}

#[test]
fn viewport_diff_computes_cancel_visible_and_preload() {
    let prev = ViewportRange::new(1, 10, 15, 8, 18).unwrap();
    let next = ViewportRange::new(1, 13, 18, 11, 21).unwrap();
    let mut cancel = Vec::with_capacity(32);
    let mut visible = Vec::with_capacity(32);
    let mut preload = Vec::with_capacity(32);
    diff_viewport_into(prev, next, &mut cancel, &mut visible, &mut preload);

    assert_eq!(cancel, vec![8, 9, 10]);
    assert_eq!(visible, vec![15, 16, 17]);
    assert_eq!(preload, vec![18, 19, 20]);
}

#[test]
fn soa_deserialization_rejects_mismatched_column_lengths() {
    let mut cards = MediaCardTable::new();
    cards.ids.push(MediaId::try_from(1u32).unwrap());
    let bad_cards = postcard::to_allocvec(&cards).unwrap();
    assert!(postcard::from_bytes::<MediaCardTable>(&bad_cards).is_err());

    let mut coll = CollectionTable::new();
    coll.media_ids.push(MediaId::try_from(1u32).unwrap());
    let bad_coll = postcard::to_allocvec(&coll).unwrap();
    assert!(postcard::from_bytes::<CollectionTable>(&bad_coll).is_err());

    let mut airing = AiringTable::new();
    airing.media_ids.push(MediaId::try_from(1u32).unwrap());
    let bad_airing = postcard::to_allocvec(&airing).unwrap();
    assert!(postcard::from_bytes::<AiringTable>(&bad_airing).is_err());

    let mut eps = EpisodeTable::new();
    eps.numbers.push(1);
    let bad_eps = postcard::to_allocvec(&eps).unwrap();
    assert!(postcard::from_bytes::<EpisodeTable>(&bad_eps).is_err());
}

#[test]
fn anime_seasons_follow_calendar_quarters() {
    // 2026-01-15 -> Winter 2026
    assert_eq!(
        season_and_year_from_unix_secs(1_768_435_200),
        (MediaSeason::Winter, 2026)
    );
    // 2026-04-15 -> Spring 2026
    assert_eq!(
        season_and_year_from_unix_secs(1_776_211_200),
        (MediaSeason::Spring, 2026)
    );
    // 2026-07-15 -> Summer 2026
    assert_eq!(
        season_and_year_from_unix_secs(1_784_073_600),
        (MediaSeason::Summer, 2026)
    );
    // 2026-12-16 -> Fall 2026 (must not jump backward to Winter 2026)
    assert_eq!(
        season_and_year_from_unix_secs(1_797_379_200),
        (MediaSeason::Fall, 2026)
    );
}

#[test]
fn spotlight_prioritizes_new_airing_above_six_and_rotates() {
    let mk = |id: u32, year: u16, score: Option<u8>| MediaCard {
        id: MediaId::try_from(id).unwrap(),
        mal_id: None,
        title: format!("Title {id}").into(),
        thumb_url: None,
        cover_url: None,
        genres: Arc::from([]),
        episodes: Some(12),
        year: Some(year),
        score: score.map(|s| Score100::try_from(s).unwrap()),
        format: MediaFormat::Tv,
        watch_status: None,
    };

    let trending = ShelfSnapshot {
        kind: ShelfKind::Trending,
        title: "Trending".into(),
        cards: MediaCardTable::from_cards([
            mk(1, 2013, Some(90)),
            mk(2, 2026, Some(85)),
        ]),
        has_more: false,
    };
    let airing = ShelfSnapshot {
        kind: ShelfKind::Airing,
        title: "Airing".into(),
        cards: MediaCardTable::from_cards([
            mk(10, 1999, Some(87)), // old long-runner
            mk(11, 2026, Some(59)), // below 6.0
            mk(12, 2026, Some(60)), // exactly 6.0 (not strictly > 6.0)
            mk(13, 2026, Some(61)),
            mk(14, 2025, Some(74)),
            mk(15, 2026, Some(82)),
            mk(16, 2026, Some(79)),
        ]),
        has_more: false,
    };

    let shelves = [trending, airing];

    // Deterministic order (seed = 0): strictly new airing > 60 first, then older airing > 60, then new trending > 60.
    let ordered = select_spotlight_ids(&shelves, 2026, 0, &[], 6);
    assert_eq!(
        ordered,
        [13u32, 14, 15, 16, 10, 2]
            .into_iter()
            .map(|n| MediaId::try_from(n).unwrap())
            .collect::<Vec<_>>()
    );

    // With 4+ items in tier 0 and limit = 2, refresh avoids previously shown IDs and picks different ones.
    let first_pick = select_spotlight_ids(&shelves, 2026, 0x1234_5678, &[], 2);
    assert_eq!(first_pick.len(), 2);
    assert!(first_pick.iter().all(|id| [13, 14, 15, 16].contains(&id.get())));

    let second_pick = select_spotlight_ids(&shelves, 2026, 0x9ABC_DEF0, &first_pick, 2);
    assert_eq!(second_pick.len(), 2);
    assert!(second_pick.iter().all(|id| [13, 14, 15, 16].contains(&id.get())));
    assert!(second_pick.iter().all(|id| !first_pick.contains(id)));
}
