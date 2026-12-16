use std::hint::black_box;
use std::io::Cursor;
use std::num::NonZeroU32;

use aniwatch_desktop::image_cache::{
    DecodedImageKey, L1BudgetTracker, decode_and_resize_to_rgba,
};
use aniwatch_desktop::theme::truncate_text;
use aniwatch_desktop::upscaler::{TILE_IN, fill_padded_tile};
use aniwatch_types::{ImageId, ImageKey, ImageVariant};
use criterion::{Criterion, criterion_group, criterion_main};
use image::{DynamicImage, ImageFormat, RgbaImage};

fn make_test_image_bytes(format: ImageFormat, w: u32, h: u32) -> Vec<u8> {
    let mut img = RgbaImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = image::Rgba([
            ((x * 3) % 255) as u8,
            ((y * 5) % 255) as u8,
            (((x ^ y) * 7) % 255) as u8,
            255,
        ]);
    }
    let dyn_img = match format {
        ImageFormat::Jpeg => DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(img).to_rgb8()),
        _ => DynamicImage::ImageRgba8(img),
    };
    let mut buf = Vec::new();
    dyn_img
        .write_to(&mut Cursor::new(&mut buf), format)
        .expect("encode benchmark image");
    buf
}

fn bench_l1_budget_tracker_churn(c: &mut Criterion) {
    c.bench_function("l1_budget_tracker_churn_512_mixed", |b| {
        b.iter(|| {
            let mut tracker = L1BudgetTracker::new(64 * 1024 * 1024, 512);
            for i in 1..=768u32 {
                let key = DecodedImageKey {
                    key: ImageKey {
                        id: ImageId::new(NonZeroU32::new(i).expect("non-zero")),
                        variant: ImageVariant::Cover,
                    },
                    target_width: 224,
                    target_height: 320,
                    upscaled: false,
                };
                black_box(tracker.record_insert(key, 256 * 1024));
                if i > 16 {
                    let hit = DecodedImageKey {
                        key: ImageKey {
                            id: ImageId::new(NonZeroU32::new(i - 8).expect("non-zero")),
                            variant: ImageVariant::Cover,
                        },
                        target_width: 224,
                        target_height: 320,
                        upscaled: false,
                    };
                    black_box(tracker.touch(&hit));
                }
            }
            black_box(tracker.len())
        });
    });
}

fn bench_decode_and_resize(c: &mut Criterion) {
    let jpeg_bytes = make_test_image_bytes(ImageFormat::Jpeg, 440, 620);
    let png_bytes = make_test_image_bytes(ImageFormat::Png, 440, 620);

    c.bench_function("decode_and_resize_jpeg_220x310", |b| {
        b.iter(|| {
            black_box(decode_and_resize_to_rgba(
                black_box(&jpeg_bytes),
                220,
                310,
                None,
            ))
            .expect("jpeg decode")
        });
    });

    c.bench_function("decode_and_resize_png_220x310", |b| {
        b.iter(|| {
            black_box(decode_and_resize_to_rgba(
                black_box(&png_bytes),
                220,
                310,
                None,
            ))
            .expect("png decode")
        });
    });
}

fn bench_truncate_text(c: &mut Criterion) {
    let short = "Attack on Titan";
    let long = "Созданный в Бездне: Солнце, вспыхнувшее в Золотом городе — расширенное издание";

    c.bench_function("truncate_text_short_ascii", |b| {
        b.iter(|| black_box(truncate_text(black_box(short), 28)));
    });

    c.bench_function("truncate_text_long_utf8", |b| {
        b.iter(|| black_box(truncate_text(black_box(long), 28)));
    });
}

fn bench_upscaler_fill_padded_tile(c: &mut Criterion) {
    let w = 220usize;
    let h = 310usize;
    let src = vec![0xABu8; w * h * 4];
    let mut dst = vec![0u8; TILE_IN * TILE_IN * 4];

    c.bench_function("upscaler_fill_padded_tile", |b| {
        b.iter(|| {
            fill_padded_tile(black_box(&src), w, h, 0, 0, black_box(&mut dst));
            black_box(dst[0])
        });
    });
}

criterion_group!(
    benches,
    bench_l1_budget_tracker_churn,
    bench_decode_and_resize,
    bench_truncate_text,
    bench_upscaler_fill_padded_tile
);
criterion_main!(benches);
