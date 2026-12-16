use std::collections::HashMap;
use std::sync::Arc;

use aniwatch_types::{
    diff_viewport_into, CollectionEntry, CollectionTable, ImageId, ImageKey, ImageVariant, MalId,
    MediaCard, MediaCardTable, MediaFormat, MediaId, SafeImageUrl, Score100, ViewportRange,
    WatchStatus,
};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

#[test]
fn steady_state_hot_paths_have_zero_heap_allocations() {
    // Warm up all data structures before starting dhat profiler.
    let mut cancel = Vec::with_capacity(64);
    let mut visible = Vec::with_capacity(64);
    let mut preload = Vec::with_capacity(64);

    let mut image_map: HashMap<ImageKey, u32> = HashMap::with_capacity(64);
    for i in 1..=32u32 {
        image_map.insert(
            ImageKey {
                id: ImageId::try_from(i).unwrap(),
                variant: ImageVariant::Thumb,
            },
            i,
        );
    }
    let lookup_key = ImageKey {
        id: ImageId::try_from(16u32).unwrap(),
        variant: ImageVariant::Thumb,
    };

    let mut media_table = MediaCardTable::with_capacity(64);
    for i in 1..=64u32 {
        media_table.push(
            MediaCard {
                id: MediaId::try_from(i).unwrap(),
                mal_id: Some(MalId::try_from(i + 1000).unwrap()),
                title: "Title".into(),
                thumb_url: None,
                cover_url: None,
                genres: Arc::from([]),
                episodes: Some(12),
                year: Some(2024),
                score: Some(Score100::try_from(85u8).unwrap()),
                format: MediaFormat::Tv,
                watch_status: Some(WatchStatus::Watching),
            },
            None,
        );
    }

    let mut coll = CollectionTable::new();
    let sample_entry = CollectionEntry {
        media_id: MediaId::try_from(1u32).unwrap(),
        mal_id: Some(MalId::try_from(1001u32).unwrap()),
        status: WatchStatus::Watching,
        progress: 4,
        score: Some(Score100::try_from(88u8).unwrap()),
        updated_at_ms: 1_700_000_000_000,
    };
    coll.push(&sample_entry, Some(12), "Title".into(), None, None);

    let mut postcard_buf = Vec::with_capacity(256);
    postcard_buf = postcard::to_extend(&sample_entry, postcard_buf).unwrap();

    let sample_url =
        SafeImageUrl::try_from("https://s4.anilist.co/file/anilistcdn/media/1.jpg").unwrap();
    let mut url_buf = Vec::with_capacity(256);
    url_buf = postcard::to_extend(&sample_url, url_buf).unwrap();
    let mut filter_out = Vec::with_capacity(64);
    media_table.filter_indices_into(Some(MediaFormat::Tv), None, None, &mut filter_out);

    // Start dhat testing profiler in steady state.
    let _profiler = dhat::Profiler::builder().testing().build();

    // 1. Steady-state diff_viewport_into over 1,000 shifts: 0 allocations.
    for step in 0..1000u32 {
        let prev = ViewportRange::new(1, step, step + 10, step.saturating_sub(4), step + 14).unwrap();
        let next =
            ViewportRange::new(1, step + 2, step + 12, step.saturating_sub(2), step + 16).unwrap();
        diff_viewport_into(prev, next, &mut cancel, &mut visible, &mut preload);
        std::hint::black_box(cancel.len() + visible.len() + preload.len());
    }

    // 2. Steady-state ImageKey lookup: 0 allocations.
    for _ in 0..1000 {
        std::hint::black_box(image_map.get(&lookup_key));
    }

    // 3. Steady-state SoA ids_slice & scalar count: 0 allocations.
    for _ in 0..1000 {
        let ids = media_table.ids_slice(10..30);
        let watching_count = coll
            .statuses
            .iter()
            .filter(|&&s| s == WatchStatus::Watching)
            .count();
        std::hint::black_box((ids.len(), watching_count));
    }

    // 4. Reused postcard encoding buffer (CollectionEntry + SafeImageUrl): 0 allocations.
    for _ in 0..1000 {
        postcard_buf.clear();
        let out = postcard::to_extend(&sample_entry, postcard_buf).unwrap();
        postcard_buf = out;
        std::hint::black_box(postcard_buf.len());

        url_buf.clear();
        let out_u = postcard::to_extend(&sample_url, url_buf).unwrap();
        url_buf = out_u;
        std::hint::black_box(url_buf.len());
    }

    // 5. Reused SoA filter buffer: 0 allocations.
    for _ in 0..1000 {
        media_table.filter_indices_into(Some(MediaFormat::Tv), None, None, &mut filter_out);
        std::hint::black_box(filter_out.len());
    }

    let stats = dhat::HeapStats::get();
    assert_eq!(
        stats.total_blocks, 0,
        "expected 0 heap allocations in steady-state hot paths, got {} blocks ({} bytes)",
        stats.total_blocks, stats.total_bytes
    );
    assert_eq!(stats.total_bytes, 0);
}
