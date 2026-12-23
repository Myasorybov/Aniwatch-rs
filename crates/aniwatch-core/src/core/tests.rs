use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use aniwatch_net::{NetError, ProxySettings, ANILIBERTY_TRANSLATION_ID};
use aniwatch_store::StoredProxyMode;
use aniwatch_types::soa::MediaCardTable;
use aniwatch_types::video::{VideoQuality, VideoSourceKind};
use aniwatch_types::{
    CatalogSort, CatalogSource, CollectionEntry, EpisodeNumber, ImageVariant, LoadPriority,
    MediaFormat, MediaId, SafeImageUrl, Score100, SearchFilter, ShelfKind, ShelfSnapshot,
    ViewportRange, WatchStatus,
};
use smol_str::SmolStr;
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::error::CoreError;
use crate::events::{CoreCommand, CoreEvent, ImageTarget, PrefetchTarget};

use super::{airing_swr_key, now_unix_ms, recv_event_timeout, CoreConfig, CoreHandle, HOME_SWR_KEY};

fn sample_shelf() -> ShelfSnapshot {
    let id = MediaId::try_from(154587u32).unwrap();
    let card = aniwatch_types::MediaCard {
        id,
        mal_id: None,
        title: SmolStr::new_static("Frieren"),
        thumb_url: Some(SafeImageUrl::try_from("https://s4.anilist.co/thumb.jpg").unwrap()),
        cover_url: None,
        genres: Arc::from([SmolStr::new_static("Fantasy")]),
        episodes: Some(28),
        year: Some(2023),
        score: Some(Score100::try_from(91u8).unwrap()),
        format: MediaFormat::Tv,
        watch_status: None,
    };
    let mut cards = MediaCardTable::with_capacity(1);
    cards.push(card, None);
    ShelfSnapshot {
        kind: ShelfKind::Trending,
        title: SmolStr::new_static("Trending Now"),
        cards,
        has_more: true,
    }
}

async fn spawn_mock_anilist_server(hits: Arc<AtomicUsize>) -> String {
    let body = r#"{"data":{"trending":{"pageInfo":{"hasNextPage":false},"media":[{"id":154587,"idMal":52991,"title":{"romaji":"Sousou no Frieren","english":"Frieren","native":null},"coverImage":{"medium":"https://s4.anilist.co/t.jpg","large":null,"extraLarge":null},"genres":["Fantasy"],"episodes":28,"seasonYear":2023,"averageScore":91,"format":"TV"}]},"seasonal":{"pageInfo":{"hasNextPage":false},"media":[]},"popular":{"pageInfo":{"hasNextPage":false},"media":[]}}}"#;
    spawn_http_json_mock(body, hits).await
}

#[test]
fn card_status_batches_preserve_order_and_clear_deleted_entries() {
    let store = aniwatch_store::SqliteStore::open_in_memory().unwrap();
    let mut cards = MediaCardTable::new();
    store.apply_watch_statuses(&mut cards).unwrap();
    let card = sample_shelf().cards.to_card(0).unwrap();
    let id = card.id;
    store
        .upsert_collection(&CollectionEntry {
            media_id: id,
            mal_id: None,
            status: WatchStatus::Paused,
            progress: 5,
            score: None,
            updated_at_ms: 1000,
        })
        .unwrap();

    cards.push(card.clone(), None);
    for i in 1..=64u32 {
        let mut other = card.clone();
        other.id = MediaId::try_from(i).unwrap();
        other.watch_status = Some(WatchStatus::Planning);
        cards.push(other, None);
    }
    cards.push(card, None);
    store.apply_watch_statuses(&mut cards).unwrap();
    assert_eq!(cards.watch_statuses[0], Some(WatchStatus::Paused));
    assert!(cards.watch_statuses[1..65].iter().all(Option::is_none));
    assert_eq!(cards.watch_statuses[65], Some(WatchStatus::Paused));

    store.delete_collection(id).unwrap();
    store.apply_watch_statuses(&mut cards).unwrap();
    assert!(cards.watch_statuses.iter().all(Option::is_none));
}

#[tokio::test]
async fn feed_reuses_provider_cache_and_refreshes_user_status() {
    let dir = tempdir().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let body = r#"[{"id":52991,"name":"Frieren","kind":"tv","episodes":28}]"#;
    let base = spawn_http_json_mock(body, Arc::clone(&hits)).await;
    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.shikimori_base = Some(base.into_boxed_str());
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    cfg.anilist_endpoint = Some(format!("http://{}", closed.local_addr().unwrap()).into());
    drop(closed);
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();
    let mut settings = handle.get_settings().unwrap();
    settings.catalog_source = CatalogSource::AniList;
    handle.update_settings(settings).unwrap();
    assert!(handle.load_home_feed_page(1).await.is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert!(!handle.net_health().anilist_blocked);

    settings.catalog_source = CatalogSource::Auto;
    handle.update_settings(settings).unwrap();
    let page = handle.load_home_feed_page(0).await.unwrap();
    assert_eq!(page.page, 1);
    assert_eq!(page.cards.watch_statuses, [None]);
    assert_eq!(handle.net_health().active_source, CatalogSource::Shikimori);
    let id = page.cards.ids[0];
    handle
        .inner()
        .db()
        .upsert_collection(&CollectionEntry {
            media_id: id,
            mal_id: None,
            status: WatchStatus::Watching,
            progress: 1,
            score: None,
            updated_at_ms: 1000,
        })
        .unwrap();
    let cached = handle.load_home_feed_page(1).await.unwrap();
    assert_eq!(cached.cards.watch_statuses, [Some(WatchStatus::Watching)]);
    handle.inner().db().delete_collection(id).unwrap();
    let cached = handle.load_home_feed_page(1).await.unwrap();
    assert_eq!(cached.cards.watch_statuses, [None]);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn instant_sqlite_cache_hit_and_collection_status_overlay() {
    let dir = tempdir().unwrap();
    let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();

    let media_id = MediaId::try_from(154587u32).unwrap();
    handle
        .upsert_collection(&CollectionEntry {
            media_id,
            mal_id: None,
            status: WatchStatus::Watching,
            progress: 10,
            score: None,
            updated_at_ms: 1000,
        })
        .unwrap();

    let now = now_unix_ms();
    handle
        .inner()
        .db()
        .swr_set(HOME_SWR_KEY, &vec![sample_shelf()], now, 900, None)
        .unwrap();

    let mut rx = handle.subscribe();
    let snap = handle.load_home(false).await.unwrap();
    assert!(snap.from_cache);
    assert_eq!(snap.shelves.len(), 1);
    assert_eq!(
        snap.shelves[0].cards.watch_statuses[0],
        Some(WatchStatus::Watching)
    );

    let ev1 = rx.recv().await.unwrap();
    assert!(matches!(ev1, CoreEvent::CollectionUpdated(_)));
    let ev2 = rx.recv().await.unwrap();
    assert!(matches!(ev2, CoreEvent::HomeUpdated(s) if s.from_cache));
}

#[tokio::test]
async fn stale_cache_emits_immediately_and_triggers_swr_background_refresh() {
    let dir = tempdir().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let endpoint = spawn_mock_anilist_server(Arc::clone(&hits)).await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.anilist_endpoint = Some(endpoint.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    // Seed expired SWR entry (fetched_at = 0, ttl = 1s -> definitely stale).
    handle
        .inner()
        .db()
        .swr_set(HOME_SWR_KEY, &vec![sample_shelf()], 0, 1, None)
        .unwrap();

    let mut rx = handle.subscribe();
    let snap = handle.load_home(false).await.unwrap();
    assert!(snap.from_cache);

    // Wait for background SWR HomeUpdated { from_cache: false }.
    let mut got_fresh = false;
    for _ in 0..10 {
        if let Some(CoreEvent::HomeUpdated(fresh)) =
            recv_event_timeout(&mut rx, Duration::from_secs(2)).await
        {
            if !fresh.from_cache {
                got_fresh = true;
                assert_eq!(fresh.shelves.len(), 3);
                assert_eq!(fresh.shelves[0].cards.titles[0], "Frieren");
                break;
            }
        }
    }
    assert!(got_fresh, "expected background SWR refresh event");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn viewport_update_cancels_scrolled_out_tokens() {
    let dir = tempdir().unwrap();
    let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();

    let old_id = MediaId::try_from(100u32).unwrap();
    let keep_id = MediaId::try_from(200u32).unwrap();
    let old_token = CancellationToken::new();
    let keep_token = CancellationToken::new();

    handle
        .inner()
        .images()
        .track_token_for_test(old_id, ImageVariant::Thumb, old_token.clone());
    handle
        .inner()
        .images()
        .track_token_for_test(keep_id, ImageVariant::Thumb, keep_token.clone());

    let range = ViewportRange::new(0, 1, 2, 2, 3).unwrap();
    let visible = vec![ImageTarget {
        media_id: keep_id,
        thumb_url: Some(SafeImageUrl::try_from("https://s4.anilist.co/keep.jpg").unwrap()),
        cover_url: None,
        banner_url: None,
    }];
    handle.update_viewport(range, &visible, &[]);

    assert!(old_token.is_cancelled());
    assert!(!keep_token.is_cancelled());
}

#[tokio::test]
async fn offline_collection_crud_persists_and_emits_events() {
    let dir = tempdir().unwrap();
    let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();
    let mut rx = handle.subscribe();

    let id = MediaId::try_from(42u32).unwrap();
    handle
        .set_watch_status(id, WatchStatus::Planning, 0)
        .unwrap();
    assert_eq!(handle.list_collection().unwrap().len(), 1);
    assert!(matches!(
        rx.recv().await.unwrap(),
        CoreEvent::CollectionUpdated(table) if table.len() == 1 && table.statuses[0] == WatchStatus::Planning
    ));

    handle
        .set_watch_status(id, WatchStatus::Watching, 5)
        .unwrap();
    let list = handle.list_collection().unwrap();
    assert_eq!(list[0].progress, 5);
    assert_eq!(list[0].status, WatchStatus::Watching);

    assert!(handle.delete_collection(id).unwrap());
    assert!(handle.list_collection().unwrap().is_empty());
}

#[tokio::test]
async fn image_pipeline_serves_l2_blob_cache_without_network() {
    let dir = tempdir().unwrap();
    let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();
    let id = MediaId::try_from(77u32).unwrap();
    let payload = b"fake-webp-bytes";
    handle
        .inner()
        .blobs()
        .put(id, ImageVariant::Thumb, payload, 1000)
        .unwrap();

    let url = SafeImageUrl::try_from("https://s4.anilist.co/unreachable.jpg").unwrap();
    let bytes = handle
        .request_image(
            id,
            ImageVariant::Thumb,
            url,
            LoadPriority::Visible,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(bytes.as_ref(), payload);
}

#[tokio::test]
async fn image_pipeline_thumb_falls_back_to_cached_cover() {
    let dir = tempdir().unwrap();
    let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();
    let id = MediaId::try_from(88u32).unwrap();
    let cover_payload = b"cached-cover-jpeg";
    handle
        .inner()
        .blobs()
        .put(id, ImageVariant::Cover, cover_payload, 1000)
        .unwrap();

    let url = SafeImageUrl::try_from("https://s4.anilist.co/unreachable-thumb.jpg").unwrap();
    let bytes = handle
        .request_image(
            id,
            ImageVariant::Thumb,
            url,
            LoadPriority::Visible,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(bytes.as_ref(), cover_payload);
}

#[tokio::test]
async fn stale_airing_cache_emits_immediately_and_refreshes_in_background() {
    let dir = tempdir().unwrap();
    let body = r#"{"data":{"Page":{"pageInfo":{"hasNextPage":false},"airingSchedules":[{"episode":5,"airingAt":1733688000,"media":{"id":154587,"isAdult":false,"title":{"romaji":"Sousou no Frieren","english":"Frieren","native":null},"coverImage":{"medium":"https://s4.anilist.co/t.jpg"}}}]}}}"#;
    let hits = Arc::new(AtomicUsize::new(0));
    let endpoint = spawn_http_json_mock(body, Arc::clone(&hits)).await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.anilist_endpoint = Some(endpoint.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let mut stale_table = aniwatch_types::soa::AiringTable::new();
    stale_table.push(
        MediaId::try_from(99u32).unwrap(),
        EpisodeNumber::try_from(1u16).unwrap(),
        1_733_600_000,
        SmolStr::new_static("Cached Entry"),
        None,
        None,
    );
    let key = airing_swr_key(CatalogSource::Auto, true);
    handle.inner().db().swr_set(key, &stale_table, 0, 1, None).unwrap();

    let mut rx = handle.subscribe();
    let initial = handle.load_airing_schedule().await.unwrap();
    assert_eq!(initial.titles[0], "Cached Entry");

    let ev1 = recv_event_timeout(&mut rx, Duration::from_secs(1))
        .await
        .expect("immediate stale airing emit");
    assert!(matches!(ev1, CoreEvent::AiringLoaded(t) if t.titles[0] == "Cached Entry"));

    let ev2 = recv_event_timeout(&mut rx, Duration::from_secs(2))
        .await
        .expect("background fresh airing emit");
    assert!(matches!(ev2, CoreEvent::AiringLoaded(t) if t.media_ids[0].get() == 154587));
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn save_watch_position_auto_advances_collection_at_85_percent() {
    let dir = tempdir().unwrap();
    let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();
    let id = MediaId::try_from(154587u32).unwrap();
    let ep1 = EpisodeNumber::try_from(1u16).unwrap();
    let ep2 = EpisodeNumber::try_from(2u16).unwrap();

    // Short duration (<= 60s) must NOT auto-advance.
    handle.save_watch_position(id, ep1, 55, 60).unwrap();
    assert!(handle.list_collection().unwrap().is_empty());

    // < 85% must NOT auto-advance.
    handle.save_watch_position(id, ep1, 800, 1000).unwrap();
    assert!(handle.list_collection().unwrap().is_empty());

    // >= 85% and > 60s MUST auto-advance collection progress.
    handle.save_watch_position(id, ep2, 850, 1000).unwrap();
    let col = handle.list_collection().unwrap();
    assert_eq!(col.len(), 1);
    assert_eq!(col[0].progress, 2);
    assert_eq!(col[0].status, WatchStatus::Watching);
}

async fn spawn_http_json_mock(body: &'static str, hits: Arc<AtomicUsize>) -> String {
    spawn_routed_json_mock(move |_| {
        hits.fetch_add(1, Ordering::SeqCst);
        body
    })
    .await
}

async fn spawn_routed_json_mock(respond: impl Fn(&str) -> &'static str + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap_or_default();
            let request = String::from_utf8_lossy(&buf[..n]);
            let body = respond(request.split_whitespace().nth(1).unwrap_or_default());
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn empty_video_sources_are_filtered_and_cache_hits_on_repeat() {
    let dir = tempdir().unwrap();
    let alib_hits = Arc::new(AtomicUsize::new(0));
    let kodik_hits = Arc::new(AtomicUsize::new(0));

    // Aniliberty returns empty episodes; Kodik returns 1 empty + 1 non-empty translation.
    let alib_body = r#"[{"id":1,"alias":"empty","name":{"main":"Empty"},"episodes":[]}]"#;
    let kodik_body = r#"{"results":[
        {"translation":{"id":10,"title":"EmptyDub"},"episodes_count":0,"seasons":{}},
        {"translation":{"id":20,"title":"AniDUB"},"episodes_count":1,"seasons":{"1":{"episodes":{"1":"https://kodik.info/s/1"}}}}
    ]}"#;

    let alib_base = spawn_http_json_mock(alib_body, Arc::clone(&alib_hits)).await;
    let kodik_base = spawn_http_json_mock(kodik_body, Arc::clone(&kodik_hits)).await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.aniliberty_base = Some(alib_base.into_boxed_str());
    cfg.kodik_search_base = Some(kodik_base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let id = MediaId::try_from(154587u32).unwrap();
    let mut rx = handle.subscribe();
    handle.load_video_sources(id, None, "Frieren").await.unwrap();

    let mut last_translations = None;
    while let Some(ev) = recv_event_timeout(&mut rx, Duration::from_millis(100)).await {
        if let CoreEvent::VideoSourcesLoaded { translations, .. } = ev {
            last_translations = Some(translations);
        }
    }
    let translations = last_translations.expect("expected VideoSourcesLoaded");
    assert_eq!(translations.len(), 1);
    assert_eq!(translations[0].id, "20");
    assert_eq!(translations[0].title, "AniDUB");
    assert_eq!(alib_hits.load(Ordering::SeqCst), 1);
    assert_eq!(kodik_hits.load(Ordering::SeqCst), 1);

    // Repeat call must serve from TTL cache without hitting HTTP servers again.
    handle.load_video_sources(id, None, "Frieren").await.unwrap();
    assert_eq!(alib_hits.load(Ordering::SeqCst), 1);
    assert_eq!(kodik_hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn empty_video_sources_are_not_cached() {
    let dir = tempdir().unwrap();
    let alib_hits = Arc::new(AtomicUsize::new(0));
    let kodik_hits = Arc::new(AtomicUsize::new(0));

    let alib_base = spawn_http_json_mock(r#"[]"#, Arc::clone(&alib_hits)).await;
    let kodik_base = spawn_http_json_mock(r#"{"results":[]}"#, Arc::clone(&kodik_hits)).await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.aniliberty_base = Some(alib_base.into_boxed_str());
    cfg.kodik_search_base = Some(kodik_base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let id = MediaId::try_from(154587u32).unwrap();
    handle.load_video_sources(id, None, "Frieren").await.unwrap();
    handle.load_video_sources(id, None, "Frieren").await.unwrap();
    assert_eq!(alib_hits.load(Ordering::SeqCst), 2);
    assert_eq!(kodik_hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn reset_network_clears_breaker_and_video_caches() {
    let dir = tempdir().unwrap();
    let alib_hits = Arc::new(AtomicUsize::new(0));
    let alib_body = r#"[{"id":1,"alias":"frieren","name":{"main":"Frieren"},"episodes":[{"ordinal":1,"name":"Ep 1","duration":1440,"hls_720":"https://cache.libria.fun/1/720.m3u8"}]}]"#;
    let kodik_body = r#"{"results":[]}"#;

    let alib_base = spawn_http_json_mock(alib_body, Arc::clone(&alib_hits)).await;
    let kodik_base = spawn_http_json_mock(kodik_body, Arc::new(AtomicUsize::new(0))).await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.aniliberty_base = Some(alib_base.into_boxed_str());
    cfg.kodik_search_base = Some(kodik_base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let id = MediaId::try_from(154587u32).unwrap();
    handle.load_video_sources(id, None, "Frieren").await.unwrap();
    assert_eq!(alib_hits.load(Ordering::SeqCst), 1);

    handle.inner().trip_anilist_breaker();
    assert!(handle.net_health().anilist_blocked);

    handle.reset_network().unwrap();
    assert!(!handle.net_health().anilist_blocked);

    handle.load_video_sources(id, None, "Frieren").await.unwrap();
    assert_eq!(alib_hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn prefetch_stream_warms_cache_silently_for_resolve_stream() {
    let dir = tempdir().unwrap();
    let alib_hits = Arc::new(AtomicUsize::new(0));
    let alib_body = r#"[{"id":1,"alias":"frieren","name":{"main":"Frieren"},"episodes":[{"ordinal":1,"name":"Ep 1","duration":1440,"hls_720":"https://cache.libria.fun/1/720.m3u8"}]}]"#;
    let kodik_body = r#"{"results":[]}"#;

    let alib_base = spawn_http_json_mock(alib_body, Arc::clone(&alib_hits)).await;
    let kodik_base = spawn_http_json_mock(kodik_body, Arc::new(AtomicUsize::new(0))).await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.aniliberty_base = Some(alib_base.into_boxed_str());
    cfg.kodik_search_base = Some(kodik_base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let id = MediaId::try_from(154587u32).unwrap();
    let ep1 = EpisodeNumber::try_from(1u16).unwrap();
    handle.load_video_sources(id, None, "Frieren").await.unwrap();

    let mut rx = handle.subscribe();
    // Drain VideoSourcesLoaded
    while recv_event_timeout(&mut rx, Duration::from_millis(50))
        .await
        .is_some()
    {}

    // PrefetchStream must NOT emit StreamResolved.
    handle
        .execute(CoreCommand::PrefetchStream {
            media_id: id,
            source: VideoSourceKind::Aniliberty,
            translation_id: SmolStr::new_static(ANILIBERTY_TRANSLATION_ID),
            episode: ep1,
            quality: VideoQuality::Q720,
            resume_sec: 0,
        })
        .await
        .unwrap();
    assert!(recv_event_timeout(&mut rx, Duration::from_millis(50))
        .await
        .is_none());

    // Subsequent resolve_stream hits cache and emits StreamResolved.
    let stream = handle
        .resolve_stream(
            id,
            VideoSourceKind::Aniliberty,
            ANILIBERTY_TRANSLATION_ID,
            ep1,
            VideoQuality::Q720,
        )
        .await
        .unwrap();
    assert_eq!(stream.url.as_str(), "https://cache.libria.fun/1/720.m3u8");
    assert!(matches!(
        recv_event_timeout(&mut rx, Duration::from_millis(50)).await,
        Some(CoreEvent::StreamResolved { .. })
    ));
}

#[tokio::test]
async fn anilist_detail_is_enriched_with_russian_description_from_shikimori() {
    let dir = tempdir().unwrap();
    let anilist_body = r#"{"data":{"Media":{"id":154587,"idMal":52991,"title":{"romaji":"Sousou no Frieren","english":"Frieren","native":null},"coverImage":{"medium":"https://s4.anilist.co/s.jpg","large":null,"extraLarge":null},"genres":["Fantasy"],"episodes":28,"seasonYear":2023,"averageScore":91,"format":"TV","bannerImage":null,"description":"English synopsis","studios":{"nodes":[{"name":"Madhouse"}]},"tags":[],"duration":24,"season":"FALL","isAdult":false}}}"#;
    let shiki_body = r#"{"id":52991,"name":"Sousou no Frieren","russian":"Провожающая в последний путь Фрирен","kind":"tv","score":"9.28","episodes":28,"aired_on":"2023-09-29","description":"Русское описание истории [character=1]Фрирен[/character].","genres":[],"studios":[],"screenshots":[]}"#;

    let anilist_url = spawn_http_json_mock(anilist_body, Arc::new(AtomicUsize::new(0))).await;
    let shiki_base = spawn_http_json_mock(shiki_body, Arc::new(AtomicUsize::new(0))).await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.anilist_endpoint = Some(anilist_url.into_boxed_str());
    cfg.shikimori_base = Some(shiki_base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let id = MediaId::try_from(154587u32).unwrap();
    let mut rx = handle.subscribe();
    let initial = handle.load_detail(id).await.unwrap();
    assert_eq!(initial.description.as_ref(), "English synopsis");

    let mut enriched = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        if let Some(CoreEvent::MediaLoaded(detail)) =
            recv_event_timeout(&mut rx, Duration::from_millis(200)).await
        {
            if detail.description.contains("Русское описание") {
                enriched = Some(detail);
                break;
            }
        }
    }
    let enriched = enriched.expect("expected enriched MediaLoaded with Russian description");
    assert_eq!(
        enriched.description.as_ref(),
        "Русское описание истории Фрирен."
    );
    assert!(enriched.shiki_score.is_some());

    let cached = handle.get_cached_detail(id).unwrap().unwrap();
    assert_eq!(
        cached.description.as_ref(),
        "Русское описание истории Фрирен."
    );

    // Subsequent load_detail must keep the Russian description instead of overwriting with English.
    let reloaded = handle.load_detail(id).await.unwrap();
    assert_eq!(
        reloaded.description.as_ref(),
        "Русское описание истории Фрирен."
    );
}

#[tokio::test]
async fn prefetch_media_warms_silently_and_cancels_idle_prefetch() {
    let dir = tempdir().unwrap();
    let detail_body = r#"{"data":{"Media":{"id":154587,"idMal":52991,"title":{"romaji":"Sousou no Frieren","english":"Frieren","native":null},"coverImage":{"medium":"https://s4.anilist.co/s.jpg","large":null,"extraLarge":null},"genres":["Fantasy"],"episodes":28,"seasonYear":2023,"averageScore":91,"format":"TV","bannerImage":null,"description":"Desc","studios":{"nodes":[{"name":"Madhouse"}]},"tags":[],"duration":24,"season":"FALL","isAdult":false}}}"#;
    let anilist_hits = Arc::new(AtomicUsize::new(0));
    let anilist_url = spawn_http_json_mock(detail_body, Arc::clone(&anilist_hits)).await;
    let alib_base = spawn_http_json_mock(r#"[]"#, Arc::new(AtomicUsize::new(0))).await;
    let kodik_base =
        spawn_http_json_mock(r#"{"results":[]}"#, Arc::new(AtomicUsize::new(0))).await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.anilist_endpoint = Some(anilist_url.into_boxed_str());
    cfg.aniliberty_base = Some(alib_base.into_boxed_str());
    cfg.kodik_search_base = Some(kodik_base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let id = MediaId::try_from(154587u32).unwrap();
    let mut rx = handle.subscribe();

    // Start IdlePrefetch, then immediately trigger PrefetchMedia which cancels idle_cancel.
    let idle_target = PrefetchTarget {
        media_id: MediaId::try_from(999u32).unwrap(),
        mal_id: None,
        title: SmolStr::new_static("Other"),
        cover_url: None,
    };
    handle.dispatch(CoreCommand::IdlePrefetch(Box::new([idle_target])));
    handle
        .execute(CoreCommand::PrefetchMedia(Box::new(PrefetchTarget {
            media_id: id,
            mal_id: None,
            title: SmolStr::new_static("Frieren"),
            cover_url: None,
        })))
        .await
        .unwrap();

    // Detail must be warmed in SQLite, and NO MediaLoaded / VideoSourcesLoaded events emitted.
    assert!(handle.inner().db().get_media_detail(id).unwrap().is_some());
    assert!(recv_event_timeout(&mut rx, Duration::from_millis(50))
        .await
        .is_none());
}

#[tokio::test]
async fn anilist_circuit_breaker_fails_over_to_shikimori() {
    let dir = tempdir().unwrap();
    let shiki_hits = Arc::new(AtomicUsize::new(0));
    let shiki_body = r#"[{"id":52991,"name":"Sousou no Frieren","russian":"Фрирен","image":{"preview":"https://shikimori.io/system/animes/preview/52991.jpg"},"kind":"tv","score":"9.3","episodes":28,"aired_on":"2023-09-29"}]"#;
    let shiki_base = spawn_http_json_mock(shiki_body, Arc::clone(&shiki_hits)).await;

    // Bind and immediately drop a listener to get a guaranteed refused port for AniList.
    let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_addr = closed_listener.local_addr().unwrap();
    drop(closed_listener);

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.anilist_endpoint = Some(format!("http://{dead_addr}/graphql").into_boxed_str());
    cfg.shikimori_base = Some(shiki_base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let snap = handle.load_home(true).await.unwrap();
    assert_eq!(snap.shelves.len(), 3);
    assert_eq!(snap.shelves[0].title, "Сейчас выходит");
    assert_eq!(
        snap.shelves[0].cards.get(0).unwrap().russian_title,
        Some("Фрирен")
    );
    assert_eq!(shiki_hits.load(Ordering::SeqCst), 3);

    let health = handle.net_health();
    assert!(health.anilist_blocked);
    assert_eq!(health.active_source, CatalogSource::Shikimori);
}

#[tokio::test]
async fn update_proxy_persists_hot_reloads_and_resets_breaker() {
    let dir = tempdir().unwrap();
    let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();

    handle.0.trip_anilist_breaker();
    assert!(handle.net_health().anilist_blocked);

    handle
        .update_proxy(ProxySettings::socks5("socks5h://127.0.0.1:1080"))
        .unwrap();

    let stored = handle.get_proxy_config().unwrap();
    assert_eq!(stored.mode, StoredProxyMode::Socks5);
    assert_eq!(stored.url, "socks5h://127.0.0.1:1080");
    assert!(!handle.net_health().anilist_blocked);
    assert_eq!(handle.net_health().active_source, CatalogSource::AniList);
}

#[test]
fn dispatch_from_std_thread_without_entered_reactor_uses_attached_runtime() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let dir = tempdir().unwrap();
    let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();
    handle.attach_runtime(rt.handle().clone());

    let mut rx = handle.subscribe();
    let h2 = handle.clone();
    std::thread::spawn(move || {
        h2.dispatch(CoreCommand::SaveWatchPosition {
            media_id: MediaId::try_from(42u32).unwrap(),
            episode: EpisodeNumber::try_from(1u16).unwrap(),
            position_sec: 120,
            duration_sec: 1440,
        });
    })
    .join()
    .expect("std thread must not panic");

    let ev = rt.block_on(recv_event_timeout(&mut rx, Duration::from_secs(2)));
    assert!(ev.is_none() || !matches!(ev, Some(CoreEvent::Error(_))));
    let pos = handle
        .inner()
        .db()
        .list_watch_positions(MediaId::try_from(42u32).unwrap())
        .unwrap();
    assert_eq!(pos.len(), 1);
    assert_eq!(pos[0].position_sec, 120);
}

#[test]
fn clear_cache_wipes_caches_but_preserves_user_data() {
    let dir = tempdir().unwrap();
    let handle = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();
    let db = handle.inner().db();

    let media_id = MediaId::try_from(154587u32).unwrap();
    handle
        .upsert_collection(&CollectionEntry {
            media_id,
            mal_id: None,
            status: WatchStatus::Watching,
            progress: 5,
            score: Some(Score100::try_from(90u8).unwrap()),
            updated_at_ms: now_unix_ms(),
        })
        .unwrap();

    let mut settings = handle.get_settings().unwrap();
    settings.prefer_russian_titles = false;
    handle.update_settings(settings).unwrap();

    handle
        .inner()
        .blobs()
        .put(media_id, ImageVariant::Thumb, b"fake-jpeg", now_unix_ms())
        .unwrap();
    db.swr_set(HOME_SWR_KEY, &sample_shelf(), now_unix_ms(), 60, None)
        .unwrap();

    let stats = handle.clear_cache().unwrap();
    assert_eq!(stats.count, 0);
    assert_eq!(stats.total_bytes, 0);
    assert!(matches!(
        db.swr_get::<ShelfSnapshot>(HOME_SWR_KEY, now_unix_ms()).unwrap(),
        aniwatch_store::CacheLookup::Miss
    ));
    assert_eq!(handle.list_collection().unwrap().len(), 1);
    assert!(!handle.get_settings().unwrap().prefer_russian_titles);
}

async fn spawn_delayed_http_json_mock(body: &'static str, delay: Duration) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf).await;
            tokio::time::sleep(delay).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });
    format!("http://{addr}")
}

async fn spawn_kodik_player_mock() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            let (content_type, body) = if first_line.starts_with("POST /ftor") {
                (
                    "application/json",
                    r#"{"links":{"720":[{"src":"//cdn.example.com/hls/master.m3u8"}]}}"#,
                )
            } else {
                (
                    "text/html; charset=utf-8",
                    r#"<script>
                        var domain = "kodikplayer.com";
                        var d_sign = "sig_d";
                        var pd = "kodikplayer.com";
                        var pd_sign = "sig_pd";
                        var ref = "";
                        var ref_sign = "sig_ref";
                        videoInfo.type = "seria";
                        videoInfo.id = "1001";
                        videoInfo.hash = "deadbeef";
                    </script>"#,
                )
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn cold_aniliberty_resolution_uses_card_and_reuses_all_qualities_while_kodik_stalls() {
    let dir = tempdir().unwrap();
    let slow = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let requests = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    let base = spawn_routed_json_mock(move |path| {
        seen.lock().push(path.to_owned());
        match path {
            "/app/search/releases?query=Frieren" => r#"[
                {"id":2,"name":{"main":"Frieren 2"},"episodes":[{"ordinal":1,"hls_720":"https://cache.libria.fun/other.m3u8"}]},
                {"id":9612,"name":{"main":"Фрирен","english":"Frieren"}}
            ]"#,
            "/anime/releases/9612" => r#"{"id":9612,"episodes":[{"ordinal":1,
                "hls_480":"https://cache.libria.fun/1/480.m3u8",
                "hls_720":"https://cache.libria.fun/1/720.m3u8",
                "hls_1080":"https://cache.libria.fun/1/1080.m3u8"}]}"#,
            _ => "[]",
        }
    }).await;
    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.aniliberty_base = Some(base.into());
    cfg.kodik_search_base = Some(format!("http://{}", slow.local_addr().unwrap()).into());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();
    let card = sample_shelf().cards.to_card(0).unwrap();
    handle.0.db.upsert_media_card(&card, now_unix_ms()).unwrap();
    let ep = EpisodeNumber::try_from(1u16).unwrap();
    for (quality, height) in [
        (VideoQuality::Q720, 720),
        (VideoQuality::Q480, 480),
        (VideoQuality::Q1080, 1080),
    ] {
        let stream = tokio::time::timeout(
            Duration::from_secs(1),
            handle.resolve_stream(
                card.id,
                VideoSourceKind::Aniliberty,
                ANILIBERTY_TRANSLATION_ID,
                ep,
                quality,
            ),
        )
        .await
        .expect("Kodik delayed AniLibria playback")
        .unwrap();
        assert_eq!(stream.quality, quality);
        assert_eq!(
            stream.url.as_str(),
            format!("https://cache.libria.fun/1/{height}.m3u8")
        );
    }
    assert!(!handle.0.video_sources.lock()[&card.id].complete);
    assert_eq!(
        requests.lock().as_slice(),
        ["/app/search/releases?query=Frieren", "/anime/releases/9612"]
    );
}

#[tokio::test]
async fn aniliberty_fallback_titles_do_not_fetch_same_release_twice() {
    let dir = tempdir().unwrap();
    let details = Arc::new(AtomicUsize::new(0));
    let hits = Arc::clone(&details);
    let base = spawn_routed_json_mock(move |path| {
        if path == "/anime/releases/9612" {
            hits.fetch_add(1, Ordering::SeqCst);
            r#"{"id":9612,"episodes":[]}"#
        } else {
            r#"[{"id":9612,"name":{"main":"Фрирен","english":"Frieren"}}]"#
        }
    })
    .await;
    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.aniliberty_base = Some(base.into());
    cfg.kodik_search_base = Some(
        spawn_http_json_mock(r#"{"results":[]}"#, Arc::new(AtomicUsize::new(0)))
            .await
            .into(),
    );
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();
    handle
        .0
        .db
        .bulk_replace_dataset(&[(55, "Фрирен")], &[(55, 42)], "test", None)
        .unwrap();
    let id = MediaId::try_from(42u32).unwrap();
    handle
        .load_video_sources(id, None, "Frieren")
        .await
        .unwrap();
    assert_eq!(details.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cold_resolution_uses_selected_provider_before_other_provider_responds() {
    let dir = tempdir().unwrap();
    let slow = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let body = r#"{"results":[{"translation":{"id":610,"title":"AniDUB"},"episodes_count":1,"seasons":{"1":{"episodes":{"1":"/seria/1001/deadbeef/720p"}}}}]}"#;
    let kodik = spawn_http_json_mock(body, Arc::new(AtomicUsize::new(0))).await;
    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.aniliberty_base = Some(format!("http://{}", slow.local_addr().unwrap()).into());
    cfg.kodik_search_base = Some(kodik.into());
    cfg.kodik_player_base = Some(spawn_kodik_player_mock().await.into());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();
    handle
        .0
        .db
        .bulk_replace_dataset(&[(55, "Тест")], &[(55, 42)], "test", None)
        .unwrap();
    let id = MediaId::try_from(42u32).unwrap();
    let ep = EpisodeNumber::try_from(1u16).unwrap();
    let stream = tokio::time::timeout(
        Duration::from_secs(1),
        handle.resolve_stream(id, VideoSourceKind::Kodik, "610", ep, VideoQuality::Q720),
    )
    .await
    .expect("unrelated provider delayed playback")
    .unwrap();
    assert_eq!(
        stream.url.as_str(),
        "https://cdn.example.com/hls/master.m3u8"
    );
    assert!(!handle.0.video_sources.lock()[&id].complete);
}

#[tokio::test]
async fn foreground_video_sources_join_silent_prefetch_before_slow_provider_finishes() {
    let dir = tempdir().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let kodik_body = r#"{"results":[{"translation":{"id":610,"title":"AniDUB"},"episodes_count":1,"seasons":{"1":{"episodes":{"1":"/seria/1001/deadbeef/720p"}}}}]}"#;
    let kodik = spawn_http_json_mock(kodik_body, Arc::clone(&hits)).await;
    let slow = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.aniliberty_base = Some(format!("http://{}", slow.local_addr().unwrap()).into());
    cfg.kodik_search_base = Some(kodik.into());
    cfg.kodik_player_base = Some(spawn_kodik_player_mock().await.into());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();
    let id = MediaId::try_from(42u32).unwrap();
    let mut rx = handle.subscribe();
    let loader = handle.clone();
    let warmup = tokio::spawn(async move {
        loader
            .load_video_sources_inner(id, None, "Test", false, &CancellationToken::new())
            .await
    });
    let (mut socket, _) = tokio::time::timeout(Duration::from_secs(2), slow.accept())
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while !handle.0.video_sources.lock().contains_key(&id) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(rx.try_recv().is_err(), "prefetch must stay silent");
    let loader = handle.clone();
    let start = std::time::Instant::now();
    let foreground = tokio::spawn(async move { loader.load_video_sources(id, None, "Test").await });
    let partial = recv_event_timeout(&mut rx, Duration::from_secs(1)).await;
    assert!(
        matches!(partial, Some(CoreEvent::VideoSourcesLoaded { translations, .. })
        if translations.len() == 1 && translations[0].id == "610")
    );
    let ep = EpisodeNumber::try_from(1u16).unwrap();
    let stream = handle
        .resolve_stream(id, VideoSourceKind::Kodik, "610", ep, VideoQuality::Q720)
        .await
        .unwrap();
    assert_eq!(
        stream.url.as_str(),
        "https://cdn.example.com/hls/master.m3u8"
    );
    eprintln!(
        "Kodik stream ready after {:?} with AniLiberty still blocked",
        start.elapsed()
    );
    assert!(!warmup.is_finished());
    let mut buf = [0; 4096];
    assert!(socket.read(&mut buf).await.unwrap() > 0);
    let body = r#"[{"id":1,"alias":"test","name":{"main":"Test"},"episodes":[{"ordinal":1,"hls_720":"https://cache.libria.fun/1/720.m3u8"}]}]"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).await.unwrap();
    warmup.await.unwrap().unwrap();
    foreground.await.unwrap().unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert!(matches!(
        rx.try_recv(),
        Ok(CoreEvent::StreamResolved { .. })
    ));
    assert!(
        matches!(rx.try_recv(), Ok(CoreEvent::VideoSourcesLoaded { translations, .. })
        if translations.len() == 2)
    );
}

#[tokio::test]
async fn progressive_kodik_emit_populates_cache_and_resolves_before_aniliberty_finishes() {
    let dir = tempdir().unwrap();
    let alib_base = spawn_delayed_http_json_mock("[]", Duration::from_millis(250)).await;
    let kodik_body = r#"{"results":[{"translation":{"id":610,"title":"AniDUB"},"episodes_count":1,"seasons":{"1":{"episodes":{"1":"/seria/1001/deadbeef/720p"}}}}]}"#;
    let kodik_base = spawn_http_json_mock(kodik_body, Arc::new(AtomicUsize::new(0))).await;
    let player_base = spawn_kodik_player_mock().await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.aniliberty_base = Some(alib_base.into_boxed_str());
    cfg.kodik_search_base = Some(kodik_base.into_boxed_str());
    cfg.kodik_player_base = Some(player_base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let id = MediaId::try_from(154587u32).unwrap();
    let ep1 = EpisodeNumber::try_from(1u16).unwrap();
    let mut rx = handle.subscribe();

    let loader = handle.clone();
    let load_task = tokio::spawn(async move { loader.load_video_sources(id, None, "Frieren").await });

    // Receive partial VideoSourcesLoaded while AniLiberty is still sleeping.
    let mut got_partial = false;
    while let Some(ev) = recv_event_timeout(&mut rx, Duration::from_millis(150)).await {
        if let CoreEvent::VideoSourcesLoaded { translations, episodes, .. } = ev {
            assert_eq!(translations.len(), 1);
            assert_eq!(translations[0].id, "610");
            assert_eq!(episodes.len(), 1);
            got_partial = true;
            break;
        }
    }
    assert!(got_partial, "expected partial VideoSourcesLoaded from Kodik");

    // Immediately selecting and resolving must succeed from the partial cache.
    handle
        .select_translation(id, VideoSourceKind::Kodik, "610")
        .unwrap();
    let stream = handle
        .resolve_stream(id, VideoSourceKind::Kodik, "610", ep1, VideoQuality::Q720)
        .await
        .expect("resolve_stream must succeed on partial cache");
    assert_eq!(stream.url.as_str(), "https://cdn.example.com/hls/master.m3u8");

    load_task.await.unwrap().unwrap();
}

#[tokio::test]
async fn duplicate_kodik_translation_ids_resolve_second_entry_episode() {
    let dir = tempdir().unwrap();
    let alib_base = spawn_http_json_mock("[]", Arc::new(AtomicUsize::new(0))).await;
    let kodik_body = r#"{"results":[
        {"translation":{"id":610,"title":"AniDUB"},"episodes_count":1,"seasons":{"1":{"episodes":{"1":"/seria/1001/deadbeef/720p"}}}},
        {"translation":{"id":610,"title":"AniDUB"},"episodes_count":1,"seasons":{"1":{"episodes":{"2":"/seria/1002/deadbeef/720p"}}}}
    ]}"#;
    let kodik_base = spawn_http_json_mock(kodik_body, Arc::new(AtomicUsize::new(0))).await;
    let player_base = spawn_kodik_player_mock().await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.aniliberty_base = Some(alib_base.into_boxed_str());
    cfg.kodik_search_base = Some(kodik_base.into_boxed_str());
    cfg.kodik_player_base = Some(player_base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let id = MediaId::try_from(154587u32).unwrap();
    let ep2 = EpisodeNumber::try_from(2u16).unwrap();
    handle.load_video_sources(id, None, "Frieren").await.unwrap();

    let stream = handle
        .resolve_stream(id, VideoSourceKind::Kodik, "610", ep2, VideoQuality::Q720)
        .await
        .expect("resolve_stream must find ep 2 from merged translation");
    assert_eq!(stream.url.as_str(), "https://cdn.example.com/hls/master.m3u8");
}

#[tokio::test]
async fn saved_aniliberty_pref_still_delivers_kodik_episodes_when_aniliberty_missing() {
    let dir = tempdir().unwrap();
    let alib_base = spawn_http_json_mock("[]", Arc::new(AtomicUsize::new(0))).await;
    let kodik_body = r#"{"results":[{"translation":{"id":610,"title":"AniDUB"},"episodes_count":2,"seasons":{"1":{"episodes":{"1":"/seria/1/a/720p","2":"/seria/2/b/720p"}}}}]}"#;
    let kodik_base = spawn_http_json_mock(kodik_body, Arc::new(AtomicUsize::new(0))).await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.aniliberty_base = Some(alib_base.into_boxed_str());
    cfg.kodik_search_base = Some(kodik_base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let id = MediaId::try_from(154587u32).unwrap();
    handle
        .save_media_translation_pref(
            id,
            &aniwatch_store::StoredMediaTranslation {
                source: VideoSourceKind::Aniliberty,
                translation_id: SmolStr::new_static(ANILIBERTY_TRANSLATION_ID),
            },
        )
        .unwrap();

    let mut rx = handle.subscribe();
    handle.load_video_sources(id, None, "Frieren").await.unwrap();

    let mut last_event = None;
    while let Some(ev) = recv_event_timeout(&mut rx, Duration::from_millis(100)).await {
        if let CoreEvent::VideoSourcesLoaded {
            translations,
            episodes,
            ..
        } = ev
        {
            last_event = Some((translations, episodes));
        }
    }
    let (translations, episodes) = last_event.expect("expected VideoSourcesLoaded");
    assert_eq!(translations.len(), 1);
    assert_eq!(episodes.len(), 2);
}

#[tokio::test]
async fn load_comments_resolves_topic_fetches_comments_and_uses_swr_cache() {
    use std::num::NonZeroU32;
    use aniwatch_types::MalId;

    let anime_hits = Arc::new(AtomicUsize::new(0));
    let comments_hits = Arc::new(AtomicUsize::new(0));
    let anime_hits_srv = Arc::clone(&anime_hits);
    let comments_hits_srv = Arc::clone(&comments_hits);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            let body = if first_line.contains("/api/animes/52991") {
                anime_hits_srv.fetch_add(1, Ordering::SeqCst);
                r#"{"id":52991,"topic_id":477808}"#
            } else if first_line.contains("/api/comments")
                && first_line.contains("commentable_id=477808")
                && first_line.contains("commentable_type=Topic")
            {
                comments_hits_srv.fetch_add(1, Ordering::SeqCst);
                r#"[{"id":9001,"body":"Отличное аниме","html_body":"Отличное аниме","created_at":"2026-12-12T09:00:00+03:00","is_offtopic":false,"is_summary":false,"user":{"nickname":"FrierenFan"}}]"#
            } else {
                "[]"
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    let mut cfg = CoreConfig::in_memory(std::env::temp_dir().join("aniwatch_comments_test"));
    cfg.https_only = false;
    cfg.shikimori_base = Some(format!("http://{addr}").into_boxed_str());
    let handle = CoreHandle::new(&cfg).unwrap();

    let media_id = MediaId::new(NonZeroU32::new(154587).unwrap());
    let mal_id = MalId::new(NonZeroU32::new(52991).unwrap());
    let mut rx = handle.subscribe();

    handle
        .execute(CoreCommand::LoadComments {
            media_id,
            mal_id: Some(mal_id),
            page: 1,
            desc: true,
        })
        .await
        .unwrap();

    let ev1 = recv_event_timeout(&mut rx, Duration::from_secs(2))
        .await
        .expect("expected CommentsLoaded");
    match ev1 {
        CoreEvent::CommentsLoaded(page) => {
            assert_eq!(page.media_id, media_id);
            assert_eq!(page.topic_id, Some(477_808));
            assert_eq!(page.comments.len(), 1);
            assert_eq!(page.comments[0].author.as_str(), "FrierenFan");
            assert_eq!(page.comments[0].body.as_ref(), "Отличное аниме");
        }
        other => panic!("unexpected event: {other:?}"),
    }
    assert_eq!(anime_hits.load(Ordering::SeqCst), 1);
    assert_eq!(comments_hits.load(Ordering::SeqCst), 1);

    // Repeat call should hit SQLite SWR cache without hitting mock HTTP server.
    handle
        .execute(CoreCommand::LoadComments {
            media_id,
            mal_id: Some(mal_id),
            page: 1,
            desc: true,
        })
        .await
        .unwrap();
    let ev2 = recv_event_timeout(&mut rx, Duration::from_secs(2))
        .await
        .expect("expected cached CommentsLoaded");
    assert!(matches!(ev2, CoreEvent::CommentsLoaded(p) if p.comments.len() == 1));
    assert_eq!(anime_hits.load(Ordering::SeqCst), 1);
    assert_eq!(comments_hits.load(Ordering::SeqCst), 1);
}

#[test]
fn net_cancelled_maps_to_core_cancelled() {
    let err = CoreError::from(NetError::Cancelled);
    assert!(matches!(err, CoreError::Cancelled));
    assert!(err.is_cancelled());
    assert!(CoreError::Net(NetError::Cancelled).is_cancelled());
    assert!(!CoreError::Net(NetError::MissingImageUrl).is_cancelled());
}

#[tokio::test]
async fn rapid_search_filter_switching_cancels_silently_without_error_event() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let req_count = Arc::new(AtomicUsize::new(0));
    let req_count_srv = Arc::clone(&req_count);

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let idx = req_count_srv.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let id = if idx == 0 {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    111u32
                } else {
                    222u32
                };
                let body = format!(
                    r#"{{"data":{{"Page":{{"pageInfo":{{"hasNextPage":false}},"media":[{{"id":{id},"idMal":null,"title":{{"romaji":"Title {id}","english":"Title {id}","native":null}},"coverImage":{{"medium":null,"large":null,"extraLarge":null}},"genres":["Action"],"episodes":12,"seasonYear":2024,"averageScore":80,"format":"TV"}}]}}}}}}"#
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    let dir = tempdir().unwrap();
    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.anilist_endpoint = Some(format!("http://{addr}").into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();
    handle.attach_runtime(tokio::runtime::Handle::current());
    let mut rx = handle.subscribe();

    let make_filter = |sort| {
        Box::new(SearchFilter {
            query: SmolStr::new_static(""),
            format: None,
            season: None,
            year: None,
            genres: smallvec::SmallVec::new(),
            studio: None,
            page: 1,
            sort,
        })
    };

    handle.dispatch(CoreCommand::Search(make_filter(CatalogSort::Popularity)));
    tokio::time::sleep(Duration::from_millis(30)).await;
    handle.dispatch(CoreCommand::Search(make_filter(CatalogSort::Score)));

    let mut loaded_ids = Vec::new();
    let mut errors = Vec::new();
    while let Some(ev) = recv_event_timeout(&mut rx, Duration::from_millis(350)).await {
        match ev {
            CoreEvent::SearchLoaded(res) => {
                loaded_ids.extend(res.cards.ids.iter().map(|id| id.get()));
            }
            CoreEvent::Error(err) => errors.push(err),
            _ => {}
        }
    }

    assert!(errors.is_empty(), "expected no error events, got {errors:?}");
    assert!(
        loaded_ids.contains(&222),
        "expected second search result (222), got {loaded_ids:?}"
    );
    assert!(
        !loaded_ids.contains(&111),
        "expected first search result (111) to be cancelled, got {loaded_ids:?}"
    );
}

#[tokio::test]
async fn censorship_setting_controls_anilist_and_shikimori_requests() {
    use std::sync::{Arc, Mutex as StdMutex};

    let recorded_requests: Arc<StdMutex<Vec<String>>> = Arc::new(StdMutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded_requests);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let is_shiki = req.starts_with("GET /api/");
            recorded_clone.lock().unwrap().push(req);

            let body = if is_shiki {
                "[]"
            } else {
                r#"{"data":{"Page":{"pageInfo":{"hasNextPage":false},"media":[]}}}"#
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    let dir = tempdir().unwrap();
    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    let base = format!("http://{addr}");
    cfg.anilist_endpoint = Some(base.clone().into_boxed_str());
    cfg.shikimori_base = Some(base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let filter = SearchFilter {
        query: SmolStr::new_static("test"),
        format: None,
        season: None,
        year: None,
        genres: smallvec::SmallVec::new(),
        studio: None,
        page: 1,
        sort: CatalogSort::Popularity,
    };

    // Default: censorship_enabled = true on AniList
    assert!(handle.get_settings().unwrap().censorship_enabled);
    handle.search(filter.clone()).await.unwrap();

    // Disable censorship on AniList
    let mut s = handle.get_settings().unwrap();
    s.censorship_enabled = false;
    handle.update_settings(s).unwrap();
    handle.search(filter.clone()).await.unwrap();

    // Switch to Shikimori with censorship_enabled = true, then false
    let mut s = handle.get_settings().unwrap();
    s.catalog_source = aniwatch_types::CatalogSource::Shikimori;
    s.censorship_enabled = true;
    handle.update_settings(s).unwrap();
    handle.search(filter.clone()).await.unwrap();

    let mut s = handle.get_settings().unwrap();
    s.censorship_enabled = false;
    handle.update_settings(s).unwrap();
    handle.search(filter).await.unwrap();

    let reqs = recorded_requests.lock().unwrap();
    assert_eq!(reqs.len(), 4);
    assert!(reqs[0].contains("\"isAdult\":false"), "req0: {}", reqs[0]);
    assert!(!reqs[1].contains("\"isAdult\""), "req1: {}", reqs[1]);
    assert!(reqs[2].contains("censored=true"), "req2: {}", reqs[2]);
    assert!(reqs[3].contains("censored=false"), "req3: {}", reqs[3]);
}

#[tokio::test]
async fn detail_flight_coalesces_concurrent_detail_and_spotlight_loads_and_prefetch_spotlight_warms() {
    let dir = tempdir().unwrap();
    let anilist_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&anilist_hits);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            hits_clone.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(45)).await;

            let id = if req.contains("202") { 202 } else { 101 };
            let body = format!(
                r#"{{"data":{{"Media":{{"id":{id},"idMal":{id},"title":{{"romaji":"Title {id}","english":"Title {id}","native":null}},"coverImage":{{"medium":null,"large":null,"extraLarge":null}},"genres":["Action"],"episodes":12,"seasonYear":2024,"averageScore":88,"format":"TV","bannerImage":null,"description":"Desc {id}","studios":{{"nodes":[]}},"tags":[],"duration":24,"season":"SPRING","isAdult":false}}}}}}"#
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.anilist_endpoint = Some(format!("http://{addr}").into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();
    let mut rx = handle.subscribe();

    let id1 = MediaId::try_from(101u32).unwrap();
    let id2 = MediaId::try_from(202u32).unwrap();

    // Concurrent LoadDetail + LoadSpotlight on the same MediaId must share one AniList roundtrip.
    let (r_detail, r_spot) = tokio::join!(handle.load_detail(id1), handle.load_spotlight(id1));
    assert_eq!(r_detail.unwrap().card.id, id1);
    assert_eq!(r_spot.unwrap().card.id, id1);
    assert_eq!(anilist_hits.load(Ordering::SeqCst), 1);
    assert!(handle.get_cached_detail(id1).unwrap().is_some());

    // Drain events before PrefetchSpotlight.
    while recv_event_timeout(&mut rx, Duration::from_millis(10))
        .await
        .is_some()
    {}

    // PrefetchSpotlight warms id2 and emits SpotlightLoaded for both cached (id1) and new (id2).
    handle
        .execute(CoreCommand::PrefetchSpotlight(Box::new([
            id1, id2, id1, id2,
        ])))
        .await
        .unwrap();

    let mut seen_spotlight = Vec::new();
    while let Some(ev) = recv_event_timeout(&mut rx, Duration::from_millis(50)).await {
        if let CoreEvent::SpotlightLoaded(d) = ev {
            seen_spotlight.push(d.card.id);
        }
    }
    assert_eq!(seen_spotlight.len(), 2);
    assert!(seen_spotlight.contains(&id1));
    assert!(seen_spotlight.contains(&id2));
    assert!(handle.get_cached_detail(id2).unwrap().is_some());
    assert_eq!(anilist_hits.load(Ordering::SeqCst), 2);
}

#[test]
fn resolve_continue_episode_tracks_watched_and_in_progress_states() {
    use crate::{resolve_continue_episode, ContinueEpisodeTarget};
    use aniwatch_types::soa::EpisodeTable;

    let empty = EpisodeTable::new();
    assert_eq!(resolve_continue_episode(&empty, 0), None);

    let make_eps = |states: &[(u16, bool, u32, u32)]| {
        let mut t = EpisodeTable::with_capacity(states.len());
        for &(num, watched, pos, dur) in states {
            t.push(
                num,
                SmolStr::from(format!("Ep {num}")),
                None,
                None,
                None,
                None,
                None,
                watched,
                pos,
                dur,
            );
        }
        t
    };

    // Unwatched -> "Смотреть" from episode 1.
    let eps = make_eps(&[(1, false, 0, 0), (2, false, 0, 0), (3, false, 0, 0)]);
    assert_eq!(
        resolve_continue_episode(&eps, 0),
        Some(ContinueEpisodeTarget {
            episode: 1,
            is_continue: false
        })
    );

    // Paused midway through episode 1 -> "Продолжить просмотр" on episode 1.
    let eps_mid_1 = make_eps(&[(1, false, 320, 1440), (2, false, 0, 0), (3, false, 0, 0)]);
    assert_eq!(
        resolve_continue_episode(&eps_mid_1, 0),
        Some(ContinueEpisodeTarget {
            episode: 1,
            is_continue: true
        })
    );

    // Finished episode 1 -> "Продолжить просмотр" on episode 2.
    let eps_done_1 = make_eps(&[(1, true, 1300, 1440), (2, false, 0, 0), (3, false, 0, 0)]);
    assert_eq!(
        resolve_continue_episode(&eps_done_1, 1),
        Some(ContinueEpisodeTarget {
            episode: 2,
            is_continue: true
        })
    );

    // Synced collection progress = 2 without local watch_positions -> episode 3.
    assert_eq!(
        resolve_continue_episode(&eps, 2),
        Some(ContinueEpisodeTarget {
            episode: 3,
            is_continue: true
        })
    );

    // Finished episode 1 and paused in episode 2 -> resume episode 2.
    let eps_mid_2 = make_eps(&[
        (1, true, 1300, 1440),
        (2, false, 450, 1440),
        (3, false, 0, 0),
    ]);
    assert_eq!(
        resolve_continue_episode(&eps_mid_2, 1),
        Some(ContinueEpisodeTarget {
            episode: 2,
            is_continue: true
        })
    );

    // All episodes watched -> restarts as "Смотреть" from episode 1.
    let eps_all_done = make_eps(&[
        (1, true, 1300, 1440),
        (2, true, 1300, 1440),
        (3, true, 1300, 1440),
    ]);
    assert_eq!(
        resolve_continue_episode(&eps_all_done, 3),
        Some(ContinueEpisodeTarget {
            episode: 1,
            is_continue: false
        })
    );
}

#[tokio::test]
async fn cyrillic_search_uses_local_dataset_and_anilist_id_in() {
    use std::sync::{Arc, Mutex as StdMutex};

    let anilist_bodies: Arc<StdMutex<Vec<String>>> = Arc::new(StdMutex::new(Vec::new()));
    let anilist_bodies_srv = Arc::clone(&anilist_bodies);
    let shiki_hits = Arc::new(AtomicUsize::new(0));
    let shiki_hits_srv = Arc::clone(&shiki_hits);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            if req.starts_with("GET /api/") {
                shiki_hits_srv.fetch_add(1, Ordering::SeqCst);
                let body = "[]";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                continue;
            }
            anilist_bodies_srv.lock().unwrap().push(req.clone());
            let body = if req.contains("154587") {
                r#"{"data":{"Page":{"pageInfo":{"hasNextPage":false},"media":[{"id":154587,"idMal":52991,"title":{"romaji":"Sousou no Frieren","english":"Frieren","native":null},"coverImage":{"medium":null,"large":null,"extraLarge":null},"genres":["Fantasy"],"episodes":28,"seasonYear":2023,"averageScore":91,"format":"TV"}]}}}"#
            } else {
                // Intentionally return the non-exact match first to verify exact promotion.
                r#"{"data":{"Page":{"pageInfo":{"hasNextPage":false},"media":[{"id":200019,"idMal":90001,"title":{"romaji":"Monster Next Door","english":"Monster Next Door","native":null},"coverImage":{"medium":null,"large":null,"extraLarge":null},"genres":["Comedy"],"episodes":12,"seasonYear":2024,"averageScore":75,"format":"TV"},{"id":19,"idMal":19,"title":{"romaji":"Monster","english":"Monster","native":null},"coverImage":{"medium":null,"large":null,"extraLarge":null},"genres":["Thriller"],"episodes":74,"seasonYear":2004,"averageScore":89,"format":"TV"}]}}}"#
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    let dir = tempdir().unwrap();
    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    let base = format!("http://{addr}");
    cfg.anilist_endpoint = Some(base.clone().into_boxed_str());
    cfg.shikimori_base = Some(base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    handle
        .inner()
        .db()
        .bulk_replace_dataset(
            &[
                (52991, "Провожающая в последний путь Фрирен"),
                (19, "Монстр"),
                (90001, "Монстр за соседней партой"),
            ],
            &[(52991, 154587), (19, 19), (90001, 200019)],
            "v1",
            None,
        )
        .unwrap();

    let frieren = handle
        .search(SearchFilter {
            query: SmolStr::new_static("фрирен"),
            format: None,
            season: None,
            year: None,
            genres: smallvec::SmallVec::new(),
            studio: None,
            page: 1,
            sort: CatalogSort::Popularity,
        })
        .await
        .unwrap();
    assert_eq!(frieren.cards.ids.iter().map(|id| id.get()).collect::<Vec<_>>(), vec![154587]);
    assert_eq!(
        frieren.cards.russian_titles[0].as_deref(),
        Some("Провожающая в последний путь Фрирен")
    );

    let monster = handle
        .search(SearchFilter {
            query: SmolStr::new_static("монстр"),
            format: None,
            season: None,
            year: None,
            genres: smallvec::SmallVec::new(),
            studio: None,
            page: 1,
            sort: CatalogSort::Popularity,
        })
        .await
        .unwrap();
    assert_eq!(
        monster.cards.ids.iter().map(|id| id.get()).collect::<Vec<_>>(),
        vec![19, 200019]
    );
    assert_eq!(monster.cards.russian_titles[0].as_deref(), Some("Монстр"));

    assert_eq!(shiki_hits.load(Ordering::SeqCst), 0);
    let bodies = anilist_bodies.lock().unwrap();
    assert_eq!(bodies.len(), 2);
    for req in bodies.iter() {
        assert!(req.contains("\"idIn\""), "expected idIn in AniList request: {req}");
        assert!(!req.contains("\"search\":"), "unexpected search variable: {req}");
        assert!(!req.contains("SEARCH_MATCH"), "unexpected SEARCH_MATCH sort: {req}");
    }
}

#[tokio::test]
async fn cyrillic_search_falls_back_to_shikimori_and_resolves_anilist_ids() {
    use std::sync::{Arc, Mutex as StdMutex};

    let shiki_reqs: Arc<StdMutex<Vec<String>>> = Arc::new(StdMutex::new(Vec::new()));
    let shiki_reqs_srv = Arc::clone(&shiki_reqs);
    let ani_reqs: Arc<StdMutex<Vec<String>>> = Arc::new(StdMutex::new(Vec::new()));
    let ani_reqs_srv = Arc::clone(&ani_reqs);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            if req.starts_with("GET /api/") {
                shiki_reqs_srv.lock().unwrap().push(req);
                let body = r#"[
                  {"id":31240,"name":"Re:Zero","russian":"Re:Zero. Жизнь с нуля","kind":"tv","score":"8.2","episodes":25,"aired_on":"2016-04-04"},
                  {"id":39587,"name":"Re:Zero 2","russian":"Re:Zero 2 сезон","kind":"tv","score":"8.3","episodes":13,"aired_on":"2020-07-08"}
                ]"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            } else {
                ani_reqs_srv.lock().unwrap().push(req);
                // Return in reverse order to verify Shikimori order restoration.
                let body = r#"{"data":{"Page":{"pageInfo":{"hasNextPage":false},"media":[
                  {"id":108632,"idMal":39587,"title":{"romaji":"Re:Zero 2","english":"Re:Zero 2","native":null},"coverImage":{"medium":null,"large":null,"extraLarge":null},"genres":["Drama"],"episodes":13,"seasonYear":2020,"averageScore":83,"format":"TV"},
                  {"id":21355,"idMal":31240,"title":{"romaji":"Re:Zero","english":"Re:Zero","native":null},"coverImage":{"medium":null,"large":null,"extraLarge":null},"genres":["Drama"],"episodes":25,"seasonYear":2016,"averageScore":82,"format":"TV"}
                ]}}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        }
    });

    let dir = tempdir().unwrap();
    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    let base = format!("http://{addr}");
    cfg.anilist_endpoint = Some(base.clone().into_boxed_str());
    cfg.shikimori_base = Some(base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let res = handle
        .search(SearchFilter {
            query: SmolStr::new_static("Ре зеро"),
            format: None,
            season: None,
            year: None,
            genres: smallvec::SmallVec::new(),
            studio: None,
            page: 2,
            sort: CatalogSort::Popularity,
        })
        .await
        .unwrap();

    assert_eq!(res.page, 2);
    assert_eq!(
        res.cards.ids.iter().map(|id| id.get()).collect::<Vec<_>>(),
        vec![21355, 108632]
    );
    assert_eq!(
        res.cards.russian_titles[0].as_deref(),
        Some("Re:Zero. Жизнь с нуля")
    );
    assert_eq!(
        res.cards.russian_titles[1].as_deref(),
        Some("Re:Zero 2 сезон")
    );

    let shiki = shiki_reqs.lock().unwrap();
    assert_eq!(shiki.len(), 1);
    assert!(shiki[0].contains("page=2"), "expected page=2 on Shikimori: {}", shiki[0]);
    assert!(shiki[0].contains("search=%D0%A0%D0%B5%20%D0%B7%D0%B5%D1%80%D0%BE"), "expected percent-encoded query: {}", shiki[0]);

    let ani = ani_reqs.lock().unwrap();
    assert_eq!(ani.len(), 1);
    assert!(ani[0].contains("\"idMalIn\":[31240,39587]"), "expected idMalIn: {}", ani[0]);
    assert!(ani[0].contains("\"page\":1"), "expected page:1 on AniList MAL resolution: {}", ani[0]);
}

#[tokio::test]
async fn cyrillic_search_trips_breaker_to_shikimori_when_anilist_fails() {
    let shiki_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let shiki_addr = shiki_listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = shiki_listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let body = r#"[{"id":52991,"name":"Sousou no Frieren","russian":"Провожающая в последний путь Фрирен","kind":"tv","score":"9.1","episodes":28,"aired_on":"2023-09-29"}]"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    let ani_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ani_addr = ani_listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = ani_listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let body = "forbidden";
            let resp = format!(
                "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    let dir = tempdir().unwrap();
    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.anilist_endpoint = Some(format!("http://{ani_addr}").into_boxed_str());
    cfg.shikimori_base = Some(format!("http://{shiki_addr}").into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    handle
        .inner()
        .db()
        .bulk_replace_dataset(
            &[(52991, "Провожающая в последний путь Фрирен")],
            &[(52991, 154587)],
            "v1",
            None,
        )
        .unwrap();

    let res = handle
        .search(SearchFilter {
            query: SmolStr::new_static("фрирен"),
            format: None,
            season: None,
            year: None,
            genres: smallvec::SmallVec::new(),
            studio: None,
            page: 1,
            sort: CatalogSort::Popularity,
        })
        .await
        .unwrap();

    assert_eq!(res.cards.len(), 1);
    assert_eq!(
        res.cards.russian_titles[0].as_deref(),
        Some("Провожающая в последний путь Фрирен")
    );
    assert!(handle.net_health().anilist_blocked);
    assert_eq!(handle.net_health().active_source, CatalogSource::Shikimori);
}

#[tokio::test]
async fn anilist_detail_enriches_full_franchise_with_high_res_covers() {
    let dir = tempdir().unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body = if req.starts_with("GET /api/animes/100/franchise") {
                r#"{
                  "nodes": [
                    {"id": 100, "name": "Сезон 1", "year": 2020, "date": 1},
                    {"id": 200, "name": "Сезон 2", "year": 2021, "date": 2},
                    {"id": 300, "name": "Сезон 3", "year": 2022, "date": 3},
                    {"id": 400, "name": "Сезон 4", "year": 2023, "date": 4}
                  ],
                  "links": [
                    {"source_id": 100, "target_id": 200, "relation": "sequel"},
                    {"source_id": 200, "target_id": 300, "relation": "sequel"},
                    {"source_id": 300, "target_id": 400, "relation": "sequel"}
                  ]
                }"#
            } else if req.starts_with("GET /api/animes/100/related") {
                "[]"
            } else if req.starts_with("GET /api/animes/100") {
                r#"{"id":100,"name":"Show S1","russian":"Шоу 1","kind":"tv","score":"8.5","episodes":12,"aired_on":"2020-01-01","description":"Русское описание.","genres":[],"studios":[],"screenshots":[]}"#
            } else if req.contains("idMalIn") {
                r#"{"data":{"Page":{"pageInfo":{"hasNextPage":false},"media":[
                  {"id":1030,"idMal":300,"title":{"romaji":"Show S3","english":"Show S3","native":null},"coverImage":{"medium":"https://s4.anilist.co/m3.jpg","large":"https://s4.anilist.co/l3.jpg","extraLarge":"https://s4.anilist.co/xl3.jpg"},"genres":[],"episodes":12,"seasonYear":2022,"averageScore":84,"format":"TV"},
                  {"id":1040,"idMal":400,"title":{"romaji":"Show S4","english":"Show S4","native":null},"coverImage":{"medium":"https://s4.anilist.co/m4.jpg","large":"https://s4.anilist.co/l4.jpg","extraLarge":"https://s4.anilist.co/xl4.jpg"},"genres":[],"episodes":12,"seasonYear":2023,"averageScore":86,"format":"TV"}
                ]}}}"#
            } else {
                r#"{"data":{"Media":{"id":1010,"idMal":100,"title":{"romaji":"Show S1","english":"Show S1","native":null},"coverImage":{"medium":"https://s4.anilist.co/m1.jpg","large":"https://s4.anilist.co/l1.jpg","extraLarge":"https://s4.anilist.co/xl1.jpg"},"genres":["Action"],"episodes":12,"seasonYear":2020,"averageScore":85,"format":"TV","bannerImage":null,"description":"English synopsis","studios":{"nodes":[]},"tags":[],"duration":24,"season":"WINTER","isAdult":false,"relations":{"edges":[{"relationType":"SEQUEL","node":{"id":1020,"idMal":200,"type":"ANIME","title":{"romaji":"Show S2","english":"Show S2","native":null},"coverImage":{"medium":"https://s4.anilist.co/m2.jpg","large":"https://s4.anilist.co/l2.jpg","extraLarge":"https://s4.anilist.co/xl2.jpg"}}}]}}}}"#
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    let base = format!("http://{addr}");
    cfg.anilist_endpoint = Some(base.clone().into_boxed_str());
    cfg.shikimori_base = Some(base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let id = MediaId::try_from(1010u32).unwrap();
    let mut rx = handle.subscribe();
    let initial = handle.load_detail(id).await.unwrap();
    assert_eq!(initial.related.len(), 1);
    assert_eq!(initial.related[0].id.get(), 1020);
    assert_eq!(
        initial.related[0].cover_url.as_ref().map(|u| u.as_str()),
        Some("https://s4.anilist.co/xl2.jpg")
    );

    let mut enriched = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        if let Some(CoreEvent::MediaLoaded(detail)) =
            recv_event_timeout(&mut rx, Duration::from_millis(200)).await
        {
            if detail.related.len() == 3 {
                enriched = Some(detail);
                break;
            }
        }
    }
    let enriched = enriched.expect("expected MediaLoaded with full franchise");
    let ids: Vec<u32> = enriched.related.iter().map(|r| r.id.get()).collect();
    assert_eq!(ids, vec![1020, 1030, 1040]);
    assert_eq!(
        enriched.related[1].cover_url.as_ref().map(|u| u.as_str()),
        Some("https://s4.anilist.co/xl3.jpg")
    );
    assert_eq!(
        enriched.related[1].russian_title.as_deref(),
        Some("Сезон 3")
    );
    assert_eq!(
        enriched.related[2].russian_title.as_deref(),
        Some("Сезон 4")
    );

    // Subsequent load_detail preserves all discovered franchise items.
    let reloaded = handle.load_detail(id).await.unwrap();
    assert_eq!(reloaded.related.len(), 3);
}

#[tokio::test]
async fn magic_link_shared_collection_resolves_and_imports_without_overwriting() {
    let dir = tempdir().unwrap();
    let anilist_body = r#"{"data":{"Page":{"pageInfo":{"hasNextPage":false},"media":[
      {"id":154587,"idMal":52991,"title":{"romaji":"Sousou no Frieren","english":"Frieren","native":null},"coverImage":{"medium":"https://s4.anilist.co/m1.jpg","large":"https://s4.anilist.co/l1.jpg","extraLarge":"https://s4.anilist.co/xl1.jpg"},"genres":["Fantasy"],"episodes":28,"seasonYear":2023,"averageScore":91,"format":"TV"},
      {"id":21355,"idMal":31240,"title":{"romaji":"Re:Zero","english":"Re:Zero","native":null},"coverImage":{"medium":"https://s4.anilist.co/m2.jpg","large":"https://s4.anilist.co/l2.jpg","extraLarge":"https://s4.anilist.co/xl2.jpg"},"genres":["Drama"],"episodes":25,"seasonYear":2016,"averageScore":82,"format":"TV"}
    ]}}}"#;
    let anilist_url = spawn_http_json_mock(anilist_body, Arc::new(AtomicUsize::new(0))).await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.anilist_endpoint = Some(anilist_url.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    // Seed sender's collection
    let id1 = MediaId::try_from(154587u32).unwrap();
    let id2 = MediaId::try_from(21355u32).unwrap();
    handle
        .upsert_collection(&CollectionEntry {
            media_id: id1,
            mal_id: Some(aniwatch_types::MalId::try_from(52991u32).unwrap()),
            status: WatchStatus::Completed,
            progress: 28,
            score: None,
            updated_at_ms: 1000,
        })
        .unwrap();
    handle
        .upsert_collection(&CollectionEntry {
            media_id: id2,
            mal_id: Some(aniwatch_types::MalId::try_from(31240u32).unwrap()),
            status: WatchStatus::Watching,
            progress: 12,
            score: None,
            updated_at_ms: 2000,
        })
        .unwrap();

    let link = handle
        .build_collection_magic_link("Топ-2", None)
        .unwrap();
    let parsed = crate::parse_magic_link(&link).unwrap();
    let aniwatch_types::MagicLink::Collection(payload) = parsed else {
        panic!("expected collection link");
    };

    // Receiver has id1 already with different progress (5), should NOT be overwritten.
    let recv_dir = tempdir().unwrap();
    let mut recv_cfg = CoreConfig::in_memory(recv_dir.path().to_path_buf());
    recv_cfg.anilist_endpoint = cfg.anilist_endpoint.clone();
    recv_cfg.https_only = false;
    let recv = CoreHandle::new(&recv_cfg).unwrap();
    recv.upsert_collection(&CollectionEntry {
        media_id: id1,
        mal_id: Some(aniwatch_types::MalId::try_from(52991u32).unwrap()),
        status: WatchStatus::Watching,
        progress: 5,
        score: None,
        updated_at_ms: 500,
    })
    .unwrap();

    let snap = recv.resolve_shared_collection(&link, payload).await.unwrap();
    assert_eq!(snap.title.as_str(), "Топ-2");
    assert_eq!(snap.items.len(), 2);
    assert!(snap.items.iter().all(|i| i.card.is_some()));

    let entries: Vec<_> = snap.items.iter().map(|i| i.entry.clone()).collect();
    let added = recv.import_shared_collection(&entries, false).unwrap();
    assert_eq!(added, 1);

    let list = recv.list_collection().unwrap();
    assert_eq!(list.len(), 2);
    let existing = list.iter().find(|e| e.media_id == id1).unwrap();
    assert_eq!(existing.progress, 5);
    assert_eq!(existing.status, WatchStatus::Watching);
    let new_item = list.iter().find(|e| e.media_id == id2).unwrap();
    assert_eq!(new_item.progress, 12);
}

#[tokio::test]
async fn studio_search_with_cyrillic_query_routes_through_shikimori() {
    let shiki_reqs: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let shiki_reqs_srv = Arc::clone(&shiki_reqs);
    let ani_reqs: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ani_reqs_srv = Arc::clone(&ani_reqs);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let raw = String::from_utf8_lossy(&buf[..n]).into_owned();
            let first_line = raw.lines().next().unwrap_or("");
            let path = first_line.split_whitespace().nth(1).unwrap_or("");

            let body = if path == "/api/studios" {
                shiki_reqs_srv.lock().unwrap().push(path.to_owned());
                r#"[{"id":11,"name":"Madhouse","filtered_name":"Madhouse"}]"#.to_owned()
            } else if path.starts_with("/api/animes?") {
                shiki_reqs_srv.lock().unwrap().push(path.to_owned());
                r#"[{"id":52991,"name":"Sousou no Frieren","russian":"Провожающая в последний путь Фрирен","kind":"tv","score":"9.2","episodes":28,"aired_on":"2023-09-29"}]"#.to_owned()
            } else {
                let payload = raw.split("\r\n\r\n").nth(1).unwrap_or("").to_owned();
                ani_reqs_srv.lock().unwrap().push(payload);
                r#"{"data":{"Page":{"pageInfo":{"hasNextPage":false},"media":[{"id":154587,"idMal":52991,"title":{"romaji":"Sousou no Frieren","english":"Frieren","native":null},"coverImage":{"medium":null,"large":null,"extraLarge":null},"genres":["Fantasy"],"episodes":28,"seasonYear":2023,"averageScore":91,"format":"TV"}]}}}"#.to_owned()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    let dir = tempdir().unwrap();
    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    let base = format!("http://{addr}");
    cfg.anilist_endpoint = Some(base.clone().into_boxed_str());
    cfg.shikimori_base = Some(base.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let res = handle
        .search(SearchFilter {
            query: SmolStr::new_static("фрирен"),
            format: None,
            season: None,
            year: None,
            genres: smallvec::SmallVec::new(),
            studio: Some(SmolStr::new_static("Madhouse")),
            page: 1,
            sort: CatalogSort::Score,
        })
        .await
        .unwrap();

    assert_eq!(res.cards.ids.iter().map(|id| id.get()).collect::<Vec<_>>(), vec![154587]);

    let shiki = shiki_reqs.lock().unwrap();
    assert!(shiki.iter().any(|p| p == "/api/studios"));
    assert!(
        shiki.iter().any(|p| p.contains("studio=11") && p.contains("order=ranked") && p.contains("search=")),
        "expected studio+sort+search on Shikimori: {shiki:?}"
    );
    let ani = ani_reqs.lock().unwrap();
    assert_eq!(ani.len(), 1);
    assert!(ani[0].contains("\"idMalIn\":[52991]"), "expected MAL resolution: {}", ani[0]);
}

#[tokio::test]
async fn video_sources_persist_in_sqlite_swr_across_restarts() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("aniwatch.db");
    let alib_hits = Arc::new(AtomicUsize::new(0));
    let alib_body = r#"[
      {
        "id": 9612,
        "alias": "sousou-no-frieren",
        "name": { "main": "Фрирен", "english": "Frieren" },
        "episodes": [
          {
            "ordinal": 1,
            "name": "Серия 1",
            "duration": 1440,
            "hls_1080": "https://cache.libria.fun/videos/1/1080.m3u8"
          }
        ]
      }
    ]"#;
    let alib_url = spawn_http_json_mock(alib_body, Arc::clone(&alib_hits)).await;
    let kodik_url = spawn_http_json_mock(r#"{"results":[]}"#, Arc::new(AtomicUsize::new(0))).await;

    let id = MediaId::try_from(154587u32).unwrap();
    {
        let mut cfg = CoreConfig::new(db_path.clone(), dir.path().join("blobs"));
        cfg.aniliberty_base = Some(alib_url.clone().into_boxed_str());
        cfg.kodik_search_base = Some(kodik_url.clone().into_boxed_str());
        cfg.https_only = false;
        let handle = CoreHandle::new(&cfg).unwrap();
        handle.load_video_sources(id, None, "Frieren").await.unwrap();
        assert_eq!(alib_hits.load(Ordering::SeqCst), 1);
    }

    // Reopen fresh CoreHandle on same SQLite DB: RAM cache is empty, must hit SQLite SWR with 0 new requests.
    {
        let mut cfg = CoreConfig::new(db_path, dir.path().join("blobs"));
        cfg.aniliberty_base = Some(alib_url.into_boxed_str());
        cfg.kodik_search_base = Some(kodik_url.into_boxed_str());
        cfg.https_only = false;
        let handle = CoreHandle::new(&cfg).unwrap();
        // A direct resume has neither a loaded detail page nor a cached card.
        let stream = handle
            .resolve_stream(
                id,
                VideoSourceKind::Aniliberty,
                ANILIBERTY_TRANSLATION_ID,
                EpisodeNumber::try_from(1u16).unwrap(),
                VideoQuality::Q1080,
            )
            .await
            .unwrap();
        assert_eq!(
            stream.url.as_str(),
            "https://cache.libria.fun/videos/1/1080.m3u8"
        );
        let mut rx = handle.subscribe();
        handle.load_video_sources(id, None, "Frieren").await.unwrap();
        let ev = recv_event_timeout(&mut rx, Duration::from_millis(300)).await;
        assert!(matches!(ev, Some(CoreEvent::VideoSourcesLoaded { media_id, translations, .. }) if media_id == id && !translations.is_empty()));
        assert_eq!(alib_hits.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn load_detail_skips_network_refetch_while_fresh() {
    let dir = tempdir().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let body = r#"{"data":{"Media":{"id":154587,"idMal":52991,"title":{"romaji":"Sousou no Frieren","english":"Frieren","native":null},"coverImage":{"medium":"https://s4.anilist.co/s.jpg","large":null,"extraLarge":null},"genres":["Fantasy"],"episodes":28,"seasonYear":2023,"averageScore":91,"format":"TV","bannerImage":null,"description":"Описание на русском","studios":{"nodes":[{"name":"Madhouse"}]},"tags":[],"duration":24,"season":"FALL","isAdult":false}}}"#;
    let url = spawn_http_json_mock(body, Arc::clone(&hits)).await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.anilist_endpoint = Some(url.into_boxed_str());
    cfg.detail_ttl_secs = 3600;
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();
    let id = MediaId::try_from(154587u32).unwrap();

    let _ = handle.load_detail(id).await.unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    let _ = handle.load_detail(id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn prefetch_stream_warms_standby_hls_proxy_reused_by_start() {
    let dir = tempdir().unwrap();
    let alib_body = r#"[{"id":9612,"alias":"test","name":{"main":"Test"},"episodes":[{"ordinal":1,"name":"Ep1","duration":60,"hls_720":"https://cache.libria.fun/videos/1/720.m3u8"}]}]"#;
    let alib_url = spawn_http_json_mock(alib_body, Arc::new(AtomicUsize::new(0))).await;
    let kodik_url = spawn_http_json_mock(r#"{"results":[]}"#, Arc::new(AtomicUsize::new(0))).await;

    let mut cfg = CoreConfig::in_memory(dir.path().to_path_buf());
    cfg.aniliberty_base = Some(alib_url.into_boxed_str());
    cfg.kodik_search_base = Some(kodik_url.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();
    let id = MediaId::try_from(42u32).unwrap();
    let ep1 = EpisodeNumber::try_from(1u16).unwrap();

    handle.load_video_sources(id, None, "Test").await.unwrap();
    handle
        .prefetch_stream(
            id,
            VideoSourceKind::Aniliberty,
            ANILIBERTY_TRANSLATION_ID,
            ep1,
            VideoQuality::Q720,
            0,
        )
        .await
        .unwrap();

    let standby_url = {
        let mut guard = handle.0.standby_hls.lock();
        assert_eq!(guard.len(), 1);
        // A 24-minute episode still has 4m48s to play at the 80% prefetch point.
        guard[0].created_at_ms -= 288_000;
        guard[0].session.local_url().to_owned()
    };

    let safe_url =
        SafeImageUrl::try_from("https://cache.libria.fun/videos/1/720.m3u8".to_owned()).unwrap();
    let reused = handle
        .start_hls_proxy_session(&safe_url, None, 0)
        .expect("should reuse standby session");
    assert_eq!(reused.local_url(), standby_url);
    // A second VideoSourcesLoaded event must not download the active episode twice.
    handle
        .prefetch_stream(
            id,
            VideoSourceKind::Aniliberty,
            ANILIBERTY_TRANSLATION_ID,
            ep1,
            VideoQuality::Q720,
            0,
        )
        .await
        .unwrap();
    assert!(handle.0.standby_hls.lock().is_empty());
}

#[tokio::test]
async fn prefetch_spotlight_batches_anilist_details_into_single_request() {
    let hits = Arc::new(AtomicUsize::new(0));
    let mock_body = r#"{
      "data": {
        "Page": {
          "media": [
            {
              "id": 101,
              "idMal": 1010,
              "title": { "romaji": "Show A", "english": "Show A", "native": null },
              "coverImage": { "medium": null, "large": null, "extraLarge": null },
              "bannerImage": null,
              "description": "Desc A",
              "genres": ["Action"],
              "episodes": 12,
              "duration": 24,
              "season": "SPRING",
              "seasonYear": 2024,
              "averageScore": 85,
              "format": "TV",
              "isAdult": false,
              "studios": { "nodes": [] },
              "tags": [],
              "relations": { "edges": [] },
              "characters": { "edges": [] }
            },
            {
              "id": 102,
              "idMal": 1020,
              "title": { "romaji": "Show B", "english": "Show B", "native": null },
              "coverImage": { "medium": null, "large": null, "extraLarge": null },
              "bannerImage": null,
              "description": "Desc B",
              "genres": ["Fantasy"],
              "episodes": 24,
              "duration": 24,
              "season": "FALL",
              "seasonYear": 2024,
              "averageScore": 88,
              "format": "TV",
              "isAdult": false,
              "studios": { "nodes": [] },
              "tags": [],
              "relations": { "edges": [] },
              "characters": { "edges": [] }
            },
            {
              "id": 103,
              "idMal": 1030,
              "title": { "romaji": "Show C", "english": "Show C", "native": null },
              "coverImage": { "medium": null, "large": null, "extraLarge": null },
              "bannerImage": null,
              "description": "Desc C",
              "genres": ["Drama"],
              "episodes": 13,
              "duration": 24,
              "season": "WINTER",
              "seasonYear": 2025,
              "averageScore": 90,
              "format": "TV",
              "isAdult": false,
              "studios": { "nodes": [] },
              "tags": [],
              "relations": { "edges": [] },
              "characters": { "edges": [] }
            }
          ]
        }
      }
    }"#;
    let url = spawn_http_json_mock(mock_body, Arc::clone(&hits)).await;
    let dir = std::env::temp_dir().join(format!(
        "aniwatch-spotlight-batch-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = CoreConfig::in_memory(dir.clone());
    cfg.anilist_endpoint = Some(url.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();
    let mut rx = handle.subscribe();

    let ids = [
        MediaId::try_from(101u32).unwrap(),
        MediaId::try_from(102u32).unwrap(),
        MediaId::try_from(103u32).unwrap(),
    ];
    handle.prefetch_spotlight(&ids).await;

    assert_eq!(hits.load(Ordering::SeqCst), 1);
    for id in ids {
        assert!(handle.0.db.get_media_detail(id).unwrap().is_some());
    }
    let mut spotlight_events = 0usize;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, CoreEvent::SpotlightLoaded(_)) {
            spotlight_events += 1;
        }
    }
    assert_eq!(spotlight_events, 3);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn personal_recommendations_uses_swr_cache() {
    let hits = Arc::new(AtomicUsize::new(0));
    let mock_body = r#"{
      "data": {
        "Page": {
          "pageInfo": { "hasNextPage": false },
          "media": [
            {
              "id": 9001,
              "idMal": 90010,
              "title": { "romaji": "Rec One", "english": "Rec One", "native": null },
              "coverImage": { "medium": null, "large": null, "extraLarge": null },
              "genres": ["Fantasy"],
              "episodes": 12,
              "seasonYear": 2024,
              "averageScore": 89,
              "format": "TV"
            }
          ]
        }
      }
    }"#;
    let url = spawn_http_json_mock(mock_body, Arc::clone(&hits)).await;
    let dir = std::env::temp_dir().join(format!(
        "aniwatch-recs-swr-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = CoreConfig::in_memory(dir.clone());
    cfg.anilist_endpoint = Some(url.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let seed_id = MediaId::try_from(1u32).unwrap();
    let seed_card = aniwatch_types::MediaCard {
        id: seed_id,
        mal_id: None,
        title: SmolStr::new_static("Seed"),
        thumb_url: None,
        cover_url: None,
        genres: Arc::from([SmolStr::new_static("Fantasy")]),
        episodes: Some(12),
        year: Some(2024),
        score: None,
        format: MediaFormat::Tv,
        watch_status: None,
    };
    handle.0.db.upsert_media_card(&seed_card, 1000).unwrap();
    handle
        .0
        .db
        .upsert_collection(&CollectionEntry {
            media_id: seed_id,
            mal_id: None,
            status: WatchStatus::Watching,
            progress: 1,
            score: None,
            updated_at_ms: 1000,
        })
        .unwrap();

    let first = handle.load_personal_recommendations().await.unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first.ids[0].get(), 9001);
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    let second = handle.load_personal_recommendations().await.unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second.ids[0].get(), 9001);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn search_uses_swr_cache_and_refreshes_watch_status() {
    let hits = Arc::new(AtomicUsize::new(0));
    let mock_body = r#"{
      "data": {
        "Page": {
          "pageInfo": { "hasNextPage": false },
          "media": [
            {
              "id": 777,
              "idMal": 7770,
              "title": { "romaji": "Cache Test", "english": "Cache Test", "native": null },
              "coverImage": { "medium": null, "large": null, "extraLarge": null },
              "genres": ["Action"],
              "episodes": 12,
              "seasonYear": 2024,
              "averageScore": 84,
              "format": "TV"
            }
          ]
        }
      }
    }"#;
    let url = spawn_http_json_mock(mock_body, Arc::clone(&hits)).await;
    let dir = std::env::temp_dir().join(format!(
        "aniwatch-search-swr-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = CoreConfig::in_memory(dir.clone());
    cfg.anilist_endpoint = Some(url.into_boxed_str());
    cfg.https_only = false;
    let handle = CoreHandle::new(&cfg).unwrap();

    let filter = SearchFilter {
        query: SmolStr::new_static("cache test"),
        format: None,
        season: None,
        year: None,
        genres: smallvec::SmallVec::new(),
        studio: None,
        page: 1,
        sort: CatalogSort::Popularity,
    };

    let first = handle.search(filter.clone()).await.unwrap();
    assert_eq!(first.cards.len(), 1);
    assert_eq!(first.cards.watch_statuses[0], None);
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    handle
        .0
        .db
        .upsert_collection(&CollectionEntry {
            media_id: MediaId::try_from(777u32).unwrap(),
            mal_id: None,
            status: WatchStatus::Watching,
            progress: 2,
            score: None,
            updated_at_ms: 2000,
        })
        .unwrap();

    let second = handle.search(filter).await.unwrap();
    assert_eq!(second.cards.len(), 1);
    assert_eq!(second.cards.watch_statuses[0], Some(WatchStatus::Watching));
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let _ = std::fs::remove_dir_all(&dir);
}
