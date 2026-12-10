use std::sync::Arc;

use aniwatch_types::{
    AiringTable, AppSettings, CollectionEntry, CollectionTable, EpisodeNumber, EpisodeTable,
    HomeSnapshot, ImageId, ImageKey, ImageVariant, MalId, MediaCard, MediaCardTable, MediaFormat,
    MediaId, NetHealth, SafeImageUrl, Score100, ShelfKind, ShelfSnapshot, UiCommand, UiEvent,
    ViewportRange, WatchStatus,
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
