use std::sync::Arc;

use aniwatch_types::{
    AppSettings, EpisodeNumber, HomeSnapshot, ImageId, ImageKey, ImageVariant, MalId, MediaCard,
    MediaFormat, MediaId, NetHealth, SafeImageUrl, Score100, ShelfKind, ShelfSnapshot, UiCommand,
    UiEvent, ViewportRange, WatchStatus,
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

    let event = UiEvent::HomeUpdated(Box::new(HomeSnapshot {
        shelves: Box::new([ShelfSnapshot {
            kind: ShelfKind::Top,
            title: "Top Rated".into(),
            cards: Box::new([card]),
            has_more: true,
        }]),
        airing: Box::new([]),
        net_health: NetHealth {
            online: true,
            anilist_rate_limited: false,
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
