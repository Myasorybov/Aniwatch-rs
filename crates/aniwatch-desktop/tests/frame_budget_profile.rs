use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aniwatch_desktop::image_cache::{
    decode_and_resize_to_rgba, DecodedImageKey, L1BudgetTracker,
};
use aniwatch_types::{
    diff_viewport_into, ImageId, ImageKey, ImageVariant, MalId, MediaCard, MediaCardTable,
    MediaFormat, MediaId, Score100, ViewportRange, WatchStatus,
};
use image::{ImageBuffer, Rgba};

fn make_sample_jpeg(width: u32, height: u32) -> Vec<u8> {
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
        Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 255])
    });
    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let mut out = Vec::with_capacity(32 * 1024);
    rgb.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Jpeg)
        .unwrap();
    out
}

#[test]
fn simd_decode_and_resize_within_120fps_frame_budget() {
    let jpeg = make_sample_jpeg(460, 650);
    // Warm up thread-local fast_image_resize Resizer.
    let _ = decode_and_resize_to_rgba(&jpeg, 220, 310, None).unwrap();

    let started = Instant::now();
    let decoded = decode_and_resize_to_rgba(&jpeg, 220, 310, None).unwrap();
    let elapsed = started.elapsed();

    assert!(decoded.width > 0 && decoded.width <= 220);
    assert!(decoded.height > 0 && decoded.height <= 310);
    let budget = if cfg!(debug_assertions) {
        Duration::from_millis(500)
    } else {
        Duration::from_millis(8)
    };
    assert!(
        elapsed < budget,
        "SIMD JPEG decode+resize took {elapsed:?}, exceeding {budget:?} budget"
    );
}

#[test]
fn heavy_scrolling_10k_soa_frame_prep_stays_under_frame_budget() {
    let mut table = MediaCardTable::with_capacity(10_000);
    for i in 1..=10_000u32 {
        table.push(
            MediaCard {
                id: MediaId::try_from(i).unwrap(),
                mal_id: Some(MalId::try_from(i + 1000).unwrap()),
                title: format!("Anime #{i}").into(),
                thumb_url: None,
                cover_url: None,
                genres: Arc::from([]),
                episodes: Some(12),
                year: Some(2025),
                score: Some(Score100::try_from(85u8).unwrap()),
                format: MediaFormat::Tv,
                watch_status: Some(WatchStatus::Watching),
            },
            Some(format!("Аниме #{i}").into()),
        );
    }

    let mut cancel = Vec::with_capacity(64);
    let mut visible = Vec::with_capacity(64);
    let mut preload = Vec::with_capacity(64);
    let mut frame_times = Vec::with_capacity(2_000);

    for step in 0..2_000u32 {
        let t0 = Instant::now();
        let prev = ViewportRange::new(1, step * 4, step * 4 + 20, step * 4, step * 4 + 32).unwrap();
        let next =
            ViewportRange::new(1, step * 4 + 4, step * 4 + 24, step * 4, step * 4 + 36).unwrap();
        diff_viewport_into(prev, next, &mut cancel, &mut visible, &mut preload);

        let vis_start = (next.visible_start as usize).min(table.len());
        let vis_end = (next.visible_end as usize).min(table.len());
        let slice = table.ids_slice(vis_start..vis_end);
        std::hint::black_box(slice.len());
        frame_times.push(t0.elapsed());
    }

    frame_times.sort_unstable();
    let p99 = frame_times[(frame_times.len() * 99) / 100];
    assert!(
        p99 < Duration::from_millis(8),
        "p99 heavy-scroll frame prep took {p99:?}, exceeding 8.3ms 120fps budget"
    );
}

#[test]
fn l1_image_cache_budget_bounds_memory_under_heavy_scroll() {
    let max_bytes = 16 * 1024 * 1024;
    let max_entries = 64;
    let mut tracker = L1BudgetTracker::new(max_bytes, max_entries);

    // Simulate 1,000 decoded 220x310 BGRA posters (~272 KiB each = ~272 MiB total if unbounded).
    let poster_bytes = 220 * 310 * 4;
    for i in 1..=1_000u32 {
        let key = DecodedImageKey {
            key: ImageKey {
                id: ImageId::try_from(i).unwrap(),
                variant: ImageVariant::Thumb,
            },
            target_width: 220,
            target_height: 310,
            upscaled: false,
        };
        let _ = tracker.record_insert(key, poster_bytes);
        assert!(tracker.total_bytes() <= max_bytes);
        assert!(tracker.len() <= max_entries);
    }
    assert_eq!(tracker.len(), max_bytes / poster_bytes);
}
