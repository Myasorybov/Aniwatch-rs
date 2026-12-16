use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aniwatch_core::{merge_watch_positions, CoreConfig, CoreHandle, ImageTarget};
use aniwatch_types::soa::EpisodeTable;
use aniwatch_types::video::WatchPosition;
use aniwatch_types::{
    CollectionEntry, EpisodeNumber, MalId, MediaCard, MediaCardTable, MediaFormat, MediaId,
    SafeImageUrl, Score100, ShelfKind, ShelfSnapshot, ViewportRange, WatchStatus,
};
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use tempfile::tempdir;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn bench_core_hot_paths(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    let dir = tempdir().unwrap();
    let cfg = CoreConfig::new(dir.path().join("core_bench.db"), dir.path().join("blobs"));
    let handle = CoreHandle::new(&cfg).unwrap();
    handle.attach_runtime(rt.handle().clone());

    // Seed SWR home shelves
    let mut cards = MediaCardTable::with_capacity(20);
    for i in 1..=20u32 {
        cards.push(
            MediaCard {
                id: MediaId::try_from(i).unwrap(),
                mal_id: Some(MalId::try_from(i + 1000).unwrap()),
                title: format!("Anime #{i}").into(),
                thumb_url: Some(
                    SafeImageUrl::try_from(format!("https://s4.anilist.co/m/{i}.jpg")).unwrap(),
                ),
                cover_url: None,
                genres: Arc::from(["Action".into()]),
                episodes: Some(12),
                year: Some(2025),
                score: Some(Score100::try_from(85u8).unwrap()),
                format: MediaFormat::Tv,
                watch_status: None,
            },
            Some(format!("Аниме #{i}").into()),
        );
    }
    let shelves = vec![
        ShelfSnapshot {
            kind: ShelfKind::Trending,
            title: "Trending".into(),
            cards: cards.clone(),
            has_more: true,
        },
        ShelfSnapshot {
            kind: ShelfKind::Airing,
            title: "Airing".into(),
            cards: cards.clone(),
            has_more: true,
        },
        ShelfSnapshot {
            kind: ShelfKind::Top,
            title: "Top".into(),
            cards,
            has_more: true,
        },
    ];
    handle
        .inner()
        .db()
        .swr_set("anilist:home:shelves:v3", &shelves, now_ms(), 3600, None)
        .unwrap();
    handle
        .inner()
        .db()
        .set_setting("dataset_checked_at_ms", &now_ms(), now_ms())
        .unwrap();
    handle
        .inner()
        .db()
        .bulk_replace_dataset(&[(1001, "Аниме #1")], &[(1001, 1)], "bench", None)
        .unwrap();

    // Seed 1,000 collection entries
    for i in 1..=1_000u32 {
        handle
            .inner()
            .db()
            .upsert_collection(&CollectionEntry {
                media_id: MediaId::try_from(i).unwrap(),
                mal_id: Some(MalId::try_from(i + 1000).unwrap()),
                status: WatchStatus::Watching,
                progress: 3,
                score: Some(Score100::try_from(85u8).unwrap()),
                updated_at_ms: 1_000_000,
            })
            .unwrap();
    }

    c.bench_function("core_net_health_cached", |b| {
        b.iter(|| {
            let h = handle.net_health();
            black_box(h);
        });
    });

    c.bench_function("core_load_home_swr_hit", |b| {
        b.iter(|| {
            let snap = rt.block_on(handle.load_home(false)).unwrap();
            black_box(snap.shelves.len());
        });
    });

    let save_id = MediaId::try_from(500u32).unwrap();
    let save_ep = EpisodeNumber::try_from(2u16).unwrap();
    c.bench_function("core_save_watch_position_1000_collection", |b| {
        b.iter(|| {
            handle
                .save_watch_position(black_box(save_id), black_box(save_ep), 120, 1440)
                .unwrap();
        });
    });

    let mut episodes_template = EpisodeTable::with_capacity(500);
    let mut positions = Vec::with_capacity(500);
    for i in 1..=500u16 {
        episodes_template.push(
            i,
            format!("Ep {i}").into(),
            None,
            None,
            None,
            None,
            None,
            false,
            0,
            1440,
        );
        positions.push(WatchPosition {
            media_id: save_id,
            episode: EpisodeNumber::try_from(i).unwrap(),
            position_sec: 1300,
            duration_sec: 1440,
            updated_at_ms: 1_000,
        });
    }
    c.bench_function("core_merge_watch_positions_500x500", |b| {
        b.iter_batched(
            || episodes_template.clone(),
            |mut eps| {
                merge_watch_positions(&mut eps, black_box(&positions));
                black_box(eps.len());
            },
            criterion::BatchSize::SmallInput,
        );
    });

    let targets: Vec<ImageTarget> = (1..=50u32)
        .map(|i| ImageTarget {
            media_id: MediaId::try_from(i).unwrap(),
            thumb_url: Some(
                SafeImageUrl::try_from(format!("https://s4.anilist.co/m/{i}.jpg")).unwrap(),
            ),
            cover_url: None,
            banner_url: None,
        })
        .collect();
    // Pre-populate blobs so update_viewport hits disk without hitting network.
    let img_bytes = vec![0xFFu8; 256];
    for t in &targets {
        handle
            .inner()
            .blobs()
            .put(t.media_id, aniwatch_types::ImageVariant::Thumb, &img_bytes, 1000)
            .unwrap();
    }
    c.bench_function("core_viewport_update_churn_50_targets", |b| {
        let _guard = rt.enter();
        b.iter(|| {
            let range = ViewportRange::new(1, 0, 25, 0, 50).unwrap();
            handle.update_viewport(black_box(range), black_box(&targets[..25]), black_box(&targets[25..]));
        });
    });
}

criterion_group!(benches, bench_core_hot_paths);
criterion_main!(benches);
