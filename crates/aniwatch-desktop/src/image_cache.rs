use std::collections::HashMap;
use std::sync::Arc;

use aniwatch_types::ImageKey;
use gpui::{App, RenderImage, Window};
use image::imageops::FilterType;
use image::{Frame, ImageBuffer, Rgba};
use smallvec::smallvec;

/// Default L1 decoded `RenderImage` memory budget (192 MiB).
pub const DEFAULT_L1_IMAGE_BUDGET_BYTES: usize = 192 * 1024 * 1024;
/// Default L1 decoded `RenderImage` entry cap.
pub const DEFAULT_L1_IMAGE_MAX_ENTRIES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DecodedImageKey {
    pub key: ImageKey,
    pub target_width: u16,
    pub target_height: u16,
}

#[derive(Debug)]
pub enum ImageDecodeError {
    Decode(image::ImageError),
    EmptyDimensions,
}

impl std::fmt::Display for ImageDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Decode(err) => write!(f, "image decode error: {err}"),
            Self::EmptyDimensions => write!(f, "decoded image has zero dimensions"),
        }
    }
}

impl std::error::Error for ImageDecodeError {}

#[allow(dead_code)]
struct CacheEntry {
    image: Arc<RenderImage>,
    bytes: usize,
    last_used: u64,
}

/// Bounded L1 cache of decoded BGRA `RenderImage`s with GPU texture drop on eviction.
#[allow(dead_code)]
pub struct L1ImageCache {
    entries: HashMap<DecodedImageKey, CacheEntry>,
    total_bytes: usize,
    max_bytes: usize,
    max_entries: usize,
    access_seq: u64,
}

#[allow(dead_code)]
impl L1ImageCache {
    #[must_use]
    pub fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            entries: HashMap::with_capacity(max_entries.min(256)),
            total_bytes: 0,
            max_bytes: max_bytes.max(1024 * 1024),
            max_entries: max_entries.max(8),
            access_seq: 0,
        }
    }

    #[must_use]
    pub fn with_defaults() -> Self {
        Self::new(DEFAULT_L1_IMAGE_BUDGET_BYTES, DEFAULT_L1_IMAGE_MAX_ENTRIES)
    }

    #[must_use]
    pub fn get(&mut self, key: &DecodedImageKey) -> Option<Arc<RenderImage>> {
        let entry = self.entries.get_mut(key)?;
        self.access_seq = self.access_seq.wrapping_add(1);
        entry.last_used = self.access_seq;
        Some(Arc::clone(&entry.image))
    }

    pub fn insert(
        &mut self,
        key: DecodedImageKey,
        image: Arc<RenderImage>,
        window: Option<&mut Window>,
        cx: &mut App,
    ) {
        let size = image.size(0);
        let bytes = (size.width.0.max(0) as usize)
            .saturating_mul(size.height.0.max(0) as usize)
            .saturating_mul(4);

        if let Some(old) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
            cx.drop_image(old.image, None);
        }

        self.access_seq = self.access_seq.wrapping_add(1);
        let seq = self.access_seq;
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.entries.insert(
            key,
            CacheEntry {
                image,
                bytes,
                last_used: seq,
            },
        );

        self.evict_until_within_budget(window, cx);
    }

    pub fn clear(&mut self, mut window: Option<&mut Window>, cx: &mut App) {
        for (_, entry) in self.entries.drain() {
            cx.drop_image(entry.image, window.as_deref_mut());
        }
        self.total_bytes = 0;
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    fn evict_until_within_budget(&mut self, mut window: Option<&mut Window>, cx: &mut App) {
        while (self.total_bytes > self.max_bytes || self.entries.len() > self.max_entries)
            && !self.entries.is_empty()
        {
            let Some(victim_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| *key)
            else {
                break;
            };
            if let Some(victim) = self.entries.remove(&victim_key) {
                self.total_bytes = self.total_bytes.saturating_sub(victim.bytes);
                cx.drop_image(victim.image, window.as_deref_mut());
            }
        }
    }
}

/// Decodes compressed image bytes off-thread, downscales to target pixel bounds,
/// and converts RGBA -> BGRA for `gpui::RenderImage`.
#[allow(dead_code)]
pub fn decode_and_resize_to_render_image(
    raw_bytes: &[u8],
    target_w: u32,
    target_h: u32,
) -> Result<Arc<RenderImage>, ImageDecodeError> {
    let img = image::load_from_memory(raw_bytes).map_err(ImageDecodeError::Decode)?;
    let (src_w, src_h) = (img.width(), img.height());
    if src_w == 0 || src_h == 0 {
        return Err(ImageDecodeError::EmptyDimensions);
    }

    let resized = if target_w > 0 && target_h > 0 && (src_w > target_w || src_h > target_h) {
        img.resize(target_w, target_h, FilterType::Triangle)
    } else {
        img
    };

    let mut rgba: ImageBuffer<Rgba<u8>, Vec<u8>> = resized.into_rgba8();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }

    let frame = Frame::new(rgba);
    Ok(Arc::new(RenderImage::new(smallvec![frame])))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageFormat, Rgb, RgbImage};

    use super::*;

    #[test]
    fn decode_and_resize_produces_bounded_bgra_render_image() {
        let mut img = RgbImage::new(400, 600);
        for pixel in img.pixels_mut() {
            *pixel = Rgb([200, 40, 20]);
        }
        let mut png_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .expect("encode png");

        let render_img =
            decode_and_resize_to_render_image(&png_bytes, 180, 260).expect("decode png");
        let size = render_img.size(0);
        assert!(size.width.0 <= 180);
        assert!(size.height.0 <= 260);
        assert!(size.width.0 > 0 && size.height.0 > 0);
        // Verify RGBA (200, 40, 20, 255) was swapped to BGRA (20, 40, 200, 255).
        let bytes = render_img.as_bytes(0).expect("frame 0 bytes");
        assert_eq!(&bytes[..4], &[20, 40, 200, 255]);
    }
}
