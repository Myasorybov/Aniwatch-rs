use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aniwatch_core::{CoreConfig, CoreHandle, ImageTarget};
use aniwatch_net::{AniListClient, NetClient, NetConfig};
use aniwatch_store::SqliteStore;
use aniwatch_types::{
    MediaCard, MediaCardTable, MediaFormat, MediaId, SafeImageUrl, ShelfKind, ShelfSnapshot,
    ViewportRange,
};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

async fn spawn_delayed_anilist_server(delay: Duration, hits: Arc<AtomicUsize>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let hits = Arc::clone(&hits);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                hits.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(delay).await;

                let body = r#"{"data":{"trending":{"pageInfo":{"hasNextPage":false},"media":[{"id":1,"idMal":1,"title":{"romaji":"Refreshed","english":"Refreshed","native":null},"coverImage":{"medium":"https://s4.anilist.co/m/1.jpg","large":null,"extraLarge":null},"genres":["Action"],"episodes":12,"seasonYear":2025,"averageScore":85,"format":"TV"}]},"seasonal":{"pageInfo":{"hasNextPage":false},"media":[]},"popular":{"pageInfo":{"hasNextPage":false},"media":[]}}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/graphql")
}

#[tokio::test]
async fn cold_start_local_first_boot_under_50ms_on_300ms_network() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("aniwatch.db");
    let blob_dir = dir.path().join("blobs");

    {
        let store = SqliteStore::open(&db_path).unwrap();
        let mut cards = MediaCardTable::new();
        cards.push(
            MediaCard {
                id: MediaId::try_from(1u32).unwrap(),
                mal_id: None,
                title: "Cached Show".into(),
                thumb_url: None,
                cover_url: None,
                genres: Arc::from([]),
                episodes: Some(12),
                year: Some(2024),
                score: None,
                format: MediaFormat::Tv,
                watch_status: None,
            },
            None,
        );
        let stale_shelves = vec![ShelfSnapshot {
            kind: ShelfKind::Trending,
            title: "Trending".into(),
            cards,
            has_more: false,
        }];
        let old_ts = now_unix_ms().saturating_sub(3_600_000);
        store
            .swr_set("anilist:home:shelves:v3", &stale_shelves, old_ts, 900, None)
            .unwrap();
    }

    let hits = Arc::new(AtomicUsize::new(0));
    let endpoint = spawn_delayed_anilist_server(Duration::from_millis(300), Arc::clone(&hits)).await;

    let mut cfg = CoreConfig::new(db_path, blob_dir);
    cfg.anilist_endpoint = Some(endpoint.into());
    cfg.https_only = false;

    let started = Instant::now();
    let core = CoreHandle::new(&cfg).unwrap();
    let snap = core.load_home(false).await.unwrap();
    let boot_elapsed = started.elapsed();

    assert!(snap.from_cache);
    assert!(
        boot_elapsed < Duration::from_millis(50),
        "expected <50ms local-first boot, took {boot_elapsed:?}"
    );
    assert_eq!(snap.shelves[0].cards.titles[0], "Cached Show");

    tokio::time::sleep(Duration::from_millis(450)).await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn singleflight_coalesces_8_concurrent_slow_requests_to_1_hit() {
    let hits = Arc::new(AtomicUsize::new(0));
    let endpoint = spawn_delayed_anilist_server(Duration::from_millis(250), Arc::clone(&hits)).await;

    let net = Arc::new(
        NetClient::new(&NetConfig {
            https_only: false,
            ..NetConfig::default()
        })
        .unwrap(),
    );
    let client = Arc::new(AniListClient::with_endpoint(net, endpoint.as_str()));
    let cancel = CancellationToken::new();

    let mut handles = Vec::with_capacity(8);
    for _ in 0..8 {
        let c = Arc::clone(&client);
        let tok = cancel.clone();
        handles.push(tokio::spawn(async move {
            c.fetch_home_shelves(aniwatch_types::MediaSeason::Winter, 2025, 10, true, &tok)
                .await
        }));
    }

    for h in handles {
        let shelves = h.await.unwrap().unwrap();
        assert_eq!(shelves[0].cards.titles[0], "Refreshed");
    }
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn scroll_away_cancels_slow_viewport_items_immediately() {
    let dir = tempdir().unwrap();
    let core = CoreHandle::new(&CoreConfig::in_memory(dir.path().to_path_buf())).unwrap();

    let make_targets = |start: u32, count: u32| -> Vec<ImageTarget> {
        (start..start + count)
            .map(|id| ImageTarget {
                media_id: MediaId::try_from(id).unwrap(),
                thumb_url: Some(
                    SafeImageUrl::try_from(format!("https://192.0.2.1/poster_{id}.jpg").as_str())
                        .unwrap(),
                ),
                cover_url: None,
                banner_url: None,
            })
            .collect()
    };

    let first_visible = make_targets(1, 4);
    core.update_viewport(
        ViewportRange::new(1, 0, 4, 0, 4).unwrap(),
        &first_visible,
        &[],
    );
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert_eq!(core.inner().images().active_count(), 4);

    let next_visible = make_targets(100, 4);
    core.update_viewport(
        ViewportRange::new(1, 100, 104, 100, 104).unwrap(),
        &next_visible,
        &[],
    );
    assert_eq!(core.inner().images().active_count(), 4);
}
