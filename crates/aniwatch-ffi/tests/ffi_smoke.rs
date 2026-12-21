use aniwatch_ffi::{
    install_panic_hook, AniwatchClient, FfiDownloadEpisodeRequest, FfiDownloadStatus, FfiEvent,
    FfiImageVariant, FfiPlayerUpscaleMode, FfiProxyMode, FfiThemeSkin, FfiVideoQuality,
    FfiVideoSourceKind, FfiWatchStatus,
};
use tempfile::tempdir;

#[test]
fn ffi_client_boots_persists_collection_and_streams_events() {
    install_panic_hook();
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("aniwatch.db");
    let blob_dir = dir.path().join("blobs");

    let client = AniwatchClient::new(
        db_path.to_string_lossy().into_owned(),
        blob_dir.to_string_lossy().into_owned(),
    )
    .unwrap();

    assert!(client
        .start_hls_proxy_session("https://example.com/video.mp4".to_owned(), None, 0)
        .is_none());
    let hls = client
        .start_hls_proxy_session(
            "https://cache.libria.fun/videos/1/720.m3u8".to_owned(),
            None,
            0,
        )
        .expect("should start loopback HLS proxy session");
    assert!(hls.local_url().starts_with("http://127.0.0.1:"));
    assert!(hls.local_url().ends_with(".m3u8"));
    hls.shutdown();

    let stream = client.subscribe();
    client
        .set_watch_status(1535, FfiWatchStatus::Watching, 5)
        .unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let ev = rt
        .block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                stream.next_event(),
            )
            .await
        })
        .expect("timeout waiting for FfiEvent")
        .expect("event stream closed");
    assert!(matches!(ev, FfiEvent::CollectionUpdated { .. }));

    let items = client.list_collection().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].media_id, 1535);
    assert_eq!(items[0].progress, 5);

    let auth = client.auth_status().unwrap();
    assert!(auth.anilist.is_none());
    assert!(auth.shikimori.is_none());

    assert!(client
        .blob_path_if_cached(1535, FfiImageVariant::Thumb)
        .is_none());
    assert!(client.set_watch_status(0, FfiWatchStatus::Watching, 1).is_err());

    let wifi = client.get_wifi_sync_snapshot();
    assert!(!wifi.config.enabled);
    assert!(!wifi.running);
    let mut cfg = wifi.config;
    cfg.device_name = "SmokeDevice".to_owned();
    cfg.auto_sync = false;
    client.update_wifi_sync_config(cfg).unwrap();
    let wifi_after = client.get_wifi_sync_snapshot();
    assert_eq!(wifi_after.config.device_name, "SmokeDevice");
    assert!(!wifi_after.config.auto_sync);

    let party = client.get_watch_party_snapshot();
    assert!(!party.active);
    let invite = aniwatch_types::WatchPartyInvite {
        host_id: [0x11; 32],
        room_secret: [0x22; 16],
        relay_url: None,
        direct_addrs: Box::new([smol_str::SmolStr::new_static("127.0.0.1:4433")]),
        media_id: Some(aniwatch_types::MediaId::try_from(1535u32).unwrap()),
        mal_id: None,
        episode: Some(2),
    };
    let party_url = aniwatch_core::encode_watch_party_magic_link(&invite).unwrap();
    let parsed_party = client.parse_magic_link(party_url).unwrap();
    assert!(matches!(
        parsed_party,
        aniwatch_ffi::FfiMagicLink::WatchParty { .. }
    ));
}

#[test]
fn desktop_amd_video_sr_maps_to_mobile_gpu_quality() {
    assert_eq!(
        FfiPlayerUpscaleMode::from(aniwatch_types::PlayerUpscaleMode::AmdVideoSr),
        FfiPlayerUpscaleMode::HighQuality
    );
}

#[test]
fn ffi_settings_proxy_dataset_and_downloads_roundtrip() {
    install_panic_hook();
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("aniwatch.db");
    let blob_dir = dir.path().join("blobs");

    let client = AniwatchClient::new(
        db_path.to_string_lossy().into_owned(),
        blob_dir.to_string_lossy().into_owned(),
    )
    .unwrap();

    let mut settings = client.get_settings().unwrap();
    settings.theme_skin = FfiThemeSkin::Light;
    settings.prefer_russian_titles = false;
    settings.player_upscale = FfiPlayerUpscaleMode::Anime4kQuality;
    client.update_settings(settings).unwrap();
    let updated = client.get_settings().unwrap();
    assert_eq!(updated.theme_skin, FfiThemeSkin::Light);
    assert!(!updated.prefer_russian_titles);
    assert_eq!(updated.player_upscale, FfiPlayerUpscaleMode::Anime4kQuality);

    let stats = client.dataset_stats().unwrap();
    assert_eq!(stats.titles_count, 0);

    client
        .update_proxy(FfiProxyMode::Http, "http://127.0.0.1:8080".to_owned())
        .unwrap();
    let proxy = client.get_proxy_config().unwrap();
    assert_eq!(proxy.mode, FfiProxyMode::Http);
    assert_eq!(proxy.url, "http://127.0.0.1:8080");
    client.reset_anilist_circuit_breaker();

    client
        .enqueue_download(FfiDownloadEpisodeRequest {
            media_id: 1535,
            mal_id: Some(1535),
            episode: 1,
            source: FfiVideoSourceKind::Aniliberty,
            translation_id: "alib".to_owned(),
            translation_title: "AniLiberty".to_owned(),
            quality: FfiVideoQuality::Q1080,
            media_title: "Death Note".to_owned(),
            russian_title: Some("Тетрадь смерти".to_owned()),
            episode_title: "Rebirth".to_owned(),
            thumb_url: None,
            duration_sec: 1440,
            opening_start_sec: Some(10),
            opening_end_sec: Some(90),
        })
        .unwrap();
    let list = client.list_downloads().unwrap();
    assert_eq!(list.len(), 1);
    client.cancel_download(1535, 1).unwrap();
    let after_cancel = client.list_downloads().unwrap();
    assert_eq!(after_cancel[0].status, FfiDownloadStatus::Cancelled);
    client.delete_download(1535, 1).unwrap();
    assert!(client.list_downloads().unwrap().is_empty());

    // Magic links smoke test
    let anime_link = client
        .build_anime_magic_link(154587, Some(52991))
        .unwrap();
    match client.parse_magic_link(anime_link).unwrap() {
        aniwatch_ffi::FfiMagicLink::Anime { media_id, mal_id } => {
            assert_eq!(media_id, 154587);
            assert_eq!(mal_id, Some(52991));
        }
        other => panic!("unexpected parsed link: {other:?}"),
    }

    client
        .set_watch_status(154587, FfiWatchStatus::Completed, 28)
        .unwrap();
    let col_link = client
        .build_collection_magic_link("Избранное".to_owned(), None)
        .unwrap();
    match client.parse_magic_link(col_link).unwrap() {
        aniwatch_ffi::FfiMagicLink::Collection { title, entries } => {
            assert_eq!(title, "Избранное");
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].media_id, 154587);
            assert_eq!(entries[0].progress, 28);
        }
        other => panic!("unexpected parsed collection link: {other:?}"),
    }
}
