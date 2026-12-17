use std::sync::Arc;

use aniwatch_store::{BlobStore, SqliteStore, TokenVault};
use aniwatch_types::video::{DownloadStatus, DownloadedEpisode, VideoQuality, VideoSourceKind};
use aniwatch_types::{
    CollectionEntry, EpisodeNumber, ImageVariant, MalId, MediaCard, MediaCardTable, MediaFormat,
    MediaId, SafeImageUrl, Score100, WatchPosition, WatchStatus,
};
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use tempfile::tempdir;

fn bench_store_hot_paths(c: &mut Criterion) {
    let dir = tempdir().unwrap();
    let db = Arc::new(SqliteStore::open(&dir.path().join("bench.db")).unwrap());
    let store = db.as_ref();

    // Seed SWR cache
    let payload: Vec<u32> = (1..=50).collect();
    store
        .swr_set("anilist:home:shelves:v2", &payload, 1_000_000, 900, None)
        .unwrap();

    // Seed 10,000 dataset rows for < 1ms lookup verification
    let mut titles = Vec::with_capacity(10_000);
    let mut pairs = Vec::with_capacity(10_000);
    for i in 1..=10_000u32 {
        titles.push((i, format!("Русское название #{i}")));
        pairs.push((i * 10, i));
    }
    let title_refs: Vec<(u32, &str)> = titles.iter().map(|(id, t)| (*id, t.as_str())).collect();
    store
        .bulk_replace_dataset(&title_refs, &pairs, "bench-v1", None)
        .unwrap();

    c.bench_function("swr_lookup_fresh_with_jitter", |b| {
        b.iter(|| {
            let res = store
                .swr_get::<Vec<u32>>(black_box("anilist:home:shelves:v2"), black_box(1_005_000))
                .unwrap();
            black_box(res);
        });
    });

    c.bench_function("swr_lookup_stale_with_jitter", |b| {
        b.iter(|| {
            let res = store
                .swr_get::<Vec<u32>>(black_box("anilist:home:shelves:v2"), black_box(5_000_000))
                .unwrap();
            black_box(res);
        });
    });

    let target_media = MediaId::try_from(75_000u32).unwrap();
    c.bench_function("dataset_lookup_ru_title_10k_rows", |b| {
        b.iter(|| {
            let res = store
                .lookup_russian_title_by_anilist(black_box(target_media))
                .unwrap();
            black_box(res);
        });
    });

    let target_mal = MalId::try_from(7_500u32).unwrap();
    c.bench_function("dataset_lookup_mal_id_10k_rows", |b| {
        b.iter(|| {
            let res = store.lookup_anilist_by_mal(black_box(target_mal)).unwrap();
            black_box(res);
        });
    });

    let mut card_table = MediaCardTable::with_capacity(100);
    for i in 1..=100u32 {
        card_table.push(
            MediaCard {
                id: MediaId::try_from(i).unwrap(),
                mal_id: None,
                title: format!("Anime #{i}").into(),
                thumb_url: Some(
                    SafeImageUrl::try_from(format!("https://s4.anilist.co/m/{i}.jpg")).unwrap(),
                ),
                cover_url: None,
                genres: Arc::from(["Action".into(), "Drama".into()]),
                episodes: Some(12),
                year: Some(2025),
                score: Some(Score100::try_from(84u8).unwrap()),
                format: MediaFormat::Tv,
                watch_status: None,
            },
            None,
        );
    }

    c.bench_function("upsert_media_card_table_100", |b| {
        b.iter(|| {
            store
                .upsert_media_card_table(black_box(&card_table), 2_000_000)
                .unwrap();
        });
    });

    c.bench_function("enrich_cards_ru_titles_50_vs_10k", |b| {
        b.iter_batched(
            || {
                let mut t = MediaCardTable::with_capacity(50);
                for i in 1..=50u32 {
                    t.push(
                        MediaCard {
                            id: MediaId::try_from(i * 10).unwrap(),
                            mal_id: None,
                            title: format!("Anime #{i}").into(),
                            thumb_url: None,
                            cover_url: None,
                            genres: Arc::from([]),
                            episodes: Some(12),
                            year: Some(2025),
                            score: None,
                            format: MediaFormat::Tv,
                            watch_status: None,
                        },
                        None,
                    );
                }
                t
            },
            |mut t| {
                store.enrich_cards_with_russian_titles(&mut t).unwrap();
                black_box(t.len());
            },
            criterion::BatchSize::SmallInput,
        );
    });

    let mut coll_entries = Vec::with_capacity(1_000);
    for i in 1..=1_000u32 {
        let entry = CollectionEntry {
            media_id: MediaId::try_from(i).unwrap(),
            mal_id: Some(MalId::try_from(i + 100).unwrap()),
            status: WatchStatus::Watching,
            progress: (i % 24) as u16,
            score: Some(Score100::try_from(85u8).unwrap()),
            updated_at_ms: u64::from(i) * 1000,
        };
        store.upsert_collection(&entry).unwrap();
        coll_entries.push(entry);
    }
    let mut page = MediaCardTable::from_cards((0..24).filter_map(|i| card_table.to_card(i)));
    c.bench_function("collection_status_page_24_of_1000", |b| {
        b.iter(|| {
            store.apply_watch_statuses(black_box(&mut page)).unwrap();
            black_box(&page.watch_statuses);
        });
    });

    c.bench_function("collection_load_table_1000", |b| {
        b.iter(|| black_box(store.load_collection_table().unwrap()));
    });

    let target_coll = MediaId::try_from(500u32).unwrap();
    c.bench_function("collection_get_single_1000_rows", |b| {
        b.iter(|| {
            let entry = store.get_collection_entry(black_box(target_coll)).unwrap();
            black_box(entry);
        });
    });

    c.bench_function("merge_collection_entries_500", |b| {
        let slice = &coll_entries[..500];
        b.iter(|| {
            let res = store.merge_collection_entries(black_box(slice)).unwrap();
            black_box(res);
        });
    });

    for i in 1..=2_000u32 {
        store
            .upsert_watch_position(&WatchPosition {
                media_id: MediaId::try_from((i % 200) + 1).unwrap(),
                episode: EpisodeNumber::try_from(((i / 200) + 1) as u16).unwrap(),
                position_sec: i,
                duration_sec: 1440,
                updated_at_ms: u64::from(i) * 1000,
            })
            .unwrap();
    }
    c.bench_function("watch_history_recent_2000", |b| {
        b.iter(|| {
            let rows = store.list_recent_watch_history(black_box(50)).unwrap();
            black_box(rows.len());
        });
    });

    for i in 1..=50u32 {
        store
            .upsert_download(&DownloadedEpisode {
                media_id: MediaId::try_from(i).unwrap(),
                episode: EpisodeNumber::try_from(1u16).unwrap(),
                source: VideoSourceKind::Aniliberty,
                translation_id: "anilibria".into(),
                translation_title: "AniLiberty".into(),
                quality: VideoQuality::Q1080,
                media_title: format!("Anime #{i}").into(),
                russian_title: Some(format!("Аниме #{i}").into()),
                episode_title: "Серия 1".into(),
                thumb_url: None,
                file_path: format!("/tmp/ep_{i}.mp4").into_boxed_str(),
                status: DownloadStatus::Downloading,
                progress_pct: 50,
                downloaded_bytes: 1024,
                total_bytes: Some(2048),
                duration_sec: 1440,
                opening_start_sec: None,
                opening_end_sec: None,
                error_msg: None,
                created_at_ms: 1000,
                updated_at_ms: u64::from(i) * 1000,
            })
            .unwrap();
    }
    let dl_id = MediaId::try_from(1u32).unwrap();
    let dl_ep = EpisodeNumber::try_from(1u16).unwrap();
    c.bench_function("downloads_update_and_list_50", |b| {
        b.iter(|| {
            store
                .update_download_progress(
                    dl_id,
                    dl_ep,
                    DownloadStatus::Downloading,
                    55,
                    2048,
                    Some(4096),
                    None,
                    None,
                    99_999,
                )
                .unwrap();
            let list = store.list_downloads().unwrap();
            black_box(list.len());
        });
    });

    let blobs = BlobStore::new(dir.path().join("blobs"), 8 * 1024 * 1024, Arc::clone(&db)).unwrap();
    let blob_id = MediaId::try_from(42u32).unwrap();
    let miss_id = MediaId::try_from(999_999u32).unwrap();
    let payload = vec![0xABu8; 32 * 1024];
    blobs.put(blob_id, ImageVariant::Thumb, &payload, 1000).unwrap();
    c.bench_function("blob_put_32kb", |b| {
        b.iter(|| {
            let p = blobs
                .put(blob_id, ImageVariant::Cover, black_box(&payload), 2000)
                .unwrap();
            black_box(p);
        });
    });
    c.bench_function("blob_get_path_hit", |b| {
        b.iter(|| {
            let p = blobs.get_path(blob_id, ImageVariant::Thumb, 3000).unwrap();
            black_box(p);
        });
    });
    c.bench_function("blob_get_path_miss", |b| {
        b.iter(|| {
            let p = blobs.get_path(miss_id, ImageVariant::Thumb, 3000).unwrap();
            black_box(p);
        });
    });

    let vault = TokenVault::ephemeral();
    let secret = b"oauth2-access-token-sample-payload-for-benchmark";
    c.bench_function("token_vault_encrypt_decrypt", |b| {
        b.iter(|| {
            let enc = vault.encrypt(black_box(secret));
            let dec = vault.decrypt(&enc).unwrap();
            black_box(dec.len());
        });
    });
}

criterion_group!(benches, bench_store_hot_paths);
criterion_main!(benches);
