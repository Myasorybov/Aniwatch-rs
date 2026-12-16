use std::sync::Arc;

use aniwatch_types::{
    diff_viewport_into, AiringTable, CollectionEntry, CollectionTable, EpisodeNumber, MalId,
    MediaCard, MediaCardTable, MediaFormat, MediaId, SafeImageUrl, Score100, ViewportRange,
    WatchStatus,
};
use criterion::{black_box, criterion_group, criterion_main, Criterion};

fn make_media_table(len: usize) -> MediaCardTable {
    let mut table = MediaCardTable::with_capacity(len);
    for i in 1..=len as u32 {
        table.push(
            MediaCard {
                id: MediaId::try_from(i).unwrap(),
                mal_id: Some(MalId::try_from(i + 1000).unwrap()),
                title: format!("Anime #{i}").into(),
                thumb_url: None,
                cover_url: None,
                genres: Arc::from(["Action".into(), "Drama".into()]),
                episodes: Some(12),
                year: Some(2024),
                score: Some(Score100::try_from((i % 100) as u8).unwrap()),
                format: if i % 5 == 0 {
                    MediaFormat::Movie
                } else {
                    MediaFormat::Tv
                },
                watch_status: (i % 3 == 0).then_some(WatchStatus::Watching),
            },
            Some(format!("Аниме #{i}").into()),
        );
    }
    table
}

fn make_collection_table(len: usize) -> CollectionTable {
    let mut table = CollectionTable::new();
    for i in 1..=len as u32 {
        let status = match i % 6 {
            0 => WatchStatus::Watching,
            1 => WatchStatus::Completed,
            2 => WatchStatus::Paused,
            3 => WatchStatus::Dropped,
            4 => WatchStatus::Planning,
            _ => WatchStatus::Repeating,
        };
        table.push(
            &CollectionEntry {
                media_id: MediaId::try_from(i).unwrap(),
                mal_id: Some(MalId::try_from(i + 1000).unwrap()),
                status,
                progress: (i % 24) as u16,
                score: Some(Score100::try_from(85u8).unwrap()),
                updated_at_ms: u64::from(i) * 1000,
            },
            Some(24),
            format!("Entry #{i}").into(),
            None,
            None,
        );
    }
    table
}

fn bench_viewport_and_soa(c: &mut Criterion) {
    let mut cancel = Vec::with_capacity(64);
    let mut visible = Vec::with_capacity(64);
    let mut preload = Vec::with_capacity(64);

    c.bench_function("viewport_range_diff_1000_scroll", |b| {
        b.iter(|| {
            for step in 0..1000u32 {
                let prev = ViewportRange::new(1, step, step + 12, step.saturating_sub(6), step + 18)
                    .unwrap();
                let next = ViewportRange::new(
                    1,
                    step + 4,
                    step + 16,
                    (step + 4).saturating_sub(6),
                    step + 22,
                )
                .unwrap();
                diff_viewport_into(
                    black_box(prev),
                    black_box(next),
                    &mut cancel,
                    &mut visible,
                    &mut preload,
                );
                black_box(cancel.len() + visible.len() + preload.len());
            }
        });
    });

    let media_table = make_media_table(1_000);
    let min_score = Some(Score100::try_from(80u8).unwrap());
    c.bench_function("soa_media_card_slice_and_filter_1000", |b| {
        b.iter(|| {
            let slice = media_table.ids_slice(black_box(100..220));
            let filtered = media_table.filter_indices(
                black_box(Some(MediaFormat::Tv)),
                black_box(min_score),
                black_box(None),
            );
            black_box((slice.len(), filtered.len()));
        });
    });

    let coll_table = make_collection_table(1_000);
    c.bench_function("soa_collection_filter_1000", |b| {
        b.iter(|| {
            let filtered = coll_table.filter_by_status(black_box(Some(WatchStatus::Watching)));
            black_box(filtered.len());
        });
    });

    let mut filter_buf = Vec::with_capacity(1_000);
    c.bench_function("soa_media_filter_into_reused_1000", |b| {
        b.iter(|| {
            media_table.filter_indices_into(
                black_box(Some(MediaFormat::Tv)),
                black_box(min_score),
                black_box(None),
                &mut filter_buf,
            );
            black_box(filter_buf.len());
        });
    });

    let mut airing_template = AiringTable::with_capacity(500);
    for i in 1..=500u32 {
        airing_template.push(
            MediaId::try_from(i).unwrap(),
            EpisodeNumber::try_from(((i % 24) + 1) as u16).unwrap(),
            500_000 - i64::from(i) * 100,
            format!("Airing #{i}").into(),
            Some(format!("Онгоинг #{i}").into()),
            Some(
                SafeImageUrl::try_from(format!("https://s4.anilist.co/thumb/{i}.jpg")).unwrap(),
            ),
        );
    }
    c.bench_function("soa_airing_sort_500_rows", |b| {
        b.iter_batched(
            || airing_template.clone(),
            |mut table| {
                table.sort_by_airing_at();
                black_box(table.len());
            },
            criterion::BatchSize::SmallInput,
        );
    });

    let media_100 = make_media_table(100);
    c.bench_function("postcard_media_table_roundtrip_100_cards", |b| {
        b.iter(|| {
            let bytes = postcard::to_allocvec(black_box(&media_100)).unwrap();
            let decoded: MediaCardTable = postcard::from_bytes(&bytes).unwrap();
            black_box(decoded.len());
        });
    });

    c.bench_function("viewport_diff_jump_scroll", |b| {
        let prev = ViewportRange::new(1, 10, 30, 0, 40).unwrap();
        let next = ViewportRange::new(1, 500, 520, 490, 530).unwrap();
        b.iter(|| {
            diff_viewport_into(
                black_box(prev),
                black_box(next),
                &mut cancel,
                &mut visible,
                &mut preload,
            );
            black_box(cancel.len() + visible.len() + preload.len());
        });
    });
}

criterion_group!(benches, bench_viewport_and_soa);
criterion_main!(benches);
