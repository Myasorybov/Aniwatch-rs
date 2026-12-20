use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;

pub use aniwatch_core::synthetic_image_media_id;
use aniwatch_types::{ImageKey, ImageVariant, MediaId, SafeImageUrl};
use fast_image_resize::images::Image as FirImage;
use fast_image_resize::{
    FilterType as FirFilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
};
use rust_glass::{Context, ImageId};
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

/// Default L1 decoded RGBA `ImageId` memory budget (192 MiB).
pub const DEFAULT_L1_IMAGE_BUDGET_BYTES: usize = 192 * 1024 * 1024;
/// Default L1 decoded RGBA `ImageId` entry cap.
pub const DEFAULT_L1_IMAGE_MAX_ENTRIES: usize = 512;

thread_local! {
    static THREAD_RESIZER: RefCell<Resizer> = RefCell::new(Resizer::new());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DecodedImageKey {
    pub key: ImageKey,
    pub target_width: u16,
    pub target_height: u16,
}

impl DecodedImageKey {
    pub(crate) fn new(
        media_id: MediaId,
        variant: ImageVariant,
        target_width: u16,
        target_height: u16,
    ) -> Self {
        Self {
            key: ImageKey {
                id: aniwatch_types::ImageId::new(media_id.as_nonzero()),
                variant,
            },
            target_width,
            target_height,
        }
    }

    pub(crate) fn thumbnail(id: MediaId) -> Self {
        Self::new(id, ImageVariant::Thumb, 112, 156)
    }

    pub(crate) fn banner_for_width(url: &SafeImageUrl, viewport_w: f32) -> Self {
        let id = synthetic_image_media_id(url.as_str());
        let (w, h) = if viewport_w <= 1280.0 {
            (1280, 720)
        } else if viewport_w <= 1600.0 {
            (1600, 900)
        } else {
            (1920, 1080)
        };
        Self::new(id, ImageVariant::Banner, w, h)
    }
}

#[derive(Debug, Clone)]
pub struct DecodedRgbaImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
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

#[derive(Clone, Copy, Debug)]
struct CacheEntry {
    image_id: ImageId,
    width: u32,
    height: u32,
}

#[derive(Debug)]
struct LruNode<V> {
    key: DecodedImageKey,
    value: V,
    bytes: usize,
    prev: Option<usize>,
    next: Option<usize>,
}

/// O(1) index-based doubly-linked LRU core shared by `L1BudgetTracker` and `L1ImageCache`.
#[derive(Debug)]
struct LruCore<V> {
    map: HashMap<DecodedImageKey, usize>,
    nodes: Vec<Option<LruNode<V>>>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
    total_bytes: usize,
    max_bytes: usize,
    max_entries: usize,
}

impl<V> Default for LruCore<V> {
    fn default() -> Self {
        Self::new(DEFAULT_L1_IMAGE_BUDGET_BYTES, DEFAULT_L1_IMAGE_MAX_ENTRIES)
    }
}

impl<V> LruCore<V> {
    fn new(max_bytes: usize, max_entries: usize) -> Self {
        let cap = max_entries.clamp(8, 256);
        Self {
            map: HashMap::with_capacity(cap),
            nodes: Vec::with_capacity(cap),
            free: Vec::new(),
            head: None,
            tail: None,
            total_bytes: 0,
            max_bytes: max_bytes.max(1024 * 1024),
            max_entries: max_entries.max(8),
        }
    }

    fn len(&self) -> usize {
        self.map.len()
    }

    fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    fn contains(&self, key: &DecodedImageKey) -> bool {
        self.map.contains_key(key)
    }

    fn unlink(&mut self, idx: usize) {
        let (prev, next) = {
            let node = self.nodes[idx].as_ref().expect("valid LRU node");
            (node.prev, node.next)
        };
        if let Some(p) = prev {
            if let Some(pn) = self.nodes[p].as_mut() {
                pn.next = next;
            }
        } else {
            self.head = next;
        }
        if let Some(n) = next {
            if let Some(nn) = self.nodes[n].as_mut() {
                nn.prev = prev;
            }
        } else {
            self.tail = prev;
        }
        if let Some(node) = self.nodes[idx].as_mut() {
            node.prev = None;
            node.next = None;
        }
    }

    fn link_front(&mut self, idx: usize) {
        let old_head = self.head;
        if let Some(node) = self.nodes[idx].as_mut() {
            node.prev = None;
            node.next = old_head;
        }
        if let Some(h) = old_head {
            if let Some(hn) = self.nodes[h].as_mut() {
                hn.prev = Some(idx);
            }
        } else {
            self.tail = Some(idx);
        }
        self.head = Some(idx);
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        self.unlink(idx);
        self.link_front(idx);
    }

    fn get_and_touch(&mut self, key: &DecodedImageKey) -> Option<&V> {
        let &idx = self.map.get(key)?;
        self.move_to_front(idx);
        self.nodes[idx].as_ref().map(|n| &n.value)
    }

    fn remove_idx(&mut self, idx: usize) -> Option<(DecodedImageKey, V)> {
        self.unlink(idx);
        let node = self.nodes[idx].take()?;
        self.free.push(idx);
        self.map.remove(&node.key);
        self.total_bytes = self.total_bytes.saturating_sub(node.bytes);
        Some((node.key, node.value))
    }

    fn insert(
        &mut self,
        key: DecodedImageKey,
        value: V,
        bytes: usize,
        mut on_evict: impl FnMut(DecodedImageKey, V),
    ) -> Option<V> {
        let replaced = if let Some(&idx) = self.map.get(&key) {
            let node = self.nodes[idx].as_mut().expect("valid LRU node");
            self.total_bytes = self
                .total_bytes
                .saturating_sub(node.bytes)
                .saturating_add(bytes);
            node.bytes = bytes;
            let old = std::mem::replace(&mut node.value, value);
            self.move_to_front(idx);
            Some(old)
        } else {
            let node = Some(LruNode {
                key,
                value,
                bytes,
                prev: None,
                next: None,
            });
            let idx = if let Some(slot) = self.free.pop() {
                self.nodes[slot] = node;
                slot
            } else {
                self.nodes.push(node);
                self.nodes.len() - 1
            };
            self.map.insert(key, idx);
            self.total_bytes = self.total_bytes.saturating_add(bytes);
            self.link_front(idx);
            None
        };

        while (self.total_bytes > self.max_bytes || self.map.len() > self.max_entries)
            && !self.map.is_empty()
        {
            let Some(victim_idx) = self.tail else {
                break;
            };
            if let Some((v_key, v_val)) = self.remove_idx(victim_idx) {
                on_evict(v_key, v_val);
            } else {
                break;
            }
        }
        replaced
    }

    fn drain_all(&mut self, mut on_drop: impl FnMut(DecodedImageKey, V)) {
        for node in self.nodes.drain(..).flatten() {
            on_drop(node.key, node.value);
        }
        self.map.clear();
        self.free.clear();
        self.head = None;
        self.tail = None;
        self.total_bytes = 0;
    }
}

/// Pure-accounting L1 image budget tracker (shared with `L1ImageCache` and headless frame-budget tests).
#[derive(Debug, Default)]
pub struct L1BudgetTracker {
    lru: LruCore<()>,
}

impl L1BudgetTracker {
    #[must_use]
    pub fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            lru: LruCore::new(max_bytes, max_entries),
        }
    }

    #[must_use]
    pub fn total_bytes(&self) -> usize {
        self.lru.total_bytes
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.lru.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lru.is_empty()
    }

    pub fn touch(&mut self, key: &DecodedImageKey) -> bool {
        self.lru.get_and_touch(key).is_some()
    }

    pub fn record_insert(&mut self, key: DecodedImageKey, bytes: usize) -> Vec<DecodedImageKey> {
        let mut evicted = Vec::new();
        self.lru.insert(key, (), bytes, |k, ()| {
            evicted.push(k);
        });
        evicted
    }
}

/// Bounded L1 cache of GPU-uploaded RGBA `ImageId`s with immediate `ctx.remove_image` on eviction.
pub struct L1ImageCache {
    lru: LruCore<CacheEntry>,
}

impl Default for L1ImageCache {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl L1ImageCache {
    #[must_use]
    pub fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            lru: LruCore::new(max_bytes, max_entries),
        }
    }

    #[must_use]
    pub fn with_defaults() -> Self {
        Self::new(DEFAULT_L1_IMAGE_BUDGET_BYTES, DEFAULT_L1_IMAGE_MAX_ENTRIES)
    }

    #[must_use]
    pub fn get(&mut self, key: &DecodedImageKey) -> Option<(ImageId, u32, u32)> {
        let entry = self.lru.get_and_touch(key)?;
        Some((entry.image_id, entry.width, entry.height))
    }

    #[must_use]
    pub fn contains(&self, key: &DecodedImageKey) -> bool {
        self.lru.contains(key)
    }

    pub fn insert(
        &mut self,
        key: DecodedImageKey,
        img: DecodedRgbaImage,
        ctx: &mut Context,
    ) -> ImageId {
        let width = img.width;
        let height = img.height;
        let bytes = img.rgba.len();
        let image_id = ctx.add_image(width, height, img.rgba);

        let replaced = self.lru.insert(
            key,
            CacheEntry {
                image_id,
                width,
                height,
            },
            bytes,
            |_, victim| ctx.remove_image(victim.image_id),
        );
        if let Some(old) = replaced {
            ctx.remove_image(old.image_id);
        }
        image_id
    }

    pub fn clear(&mut self, ctx: &mut Context) {
        self.lru.drain_all(|_, entry| {
            ctx.remove_image(entry.image_id);
        });
    }
}

/// Decodes compressed image bytes off-thread via SIMD `zune-jpeg` (direct RGBA)
/// or `image` fallback. Downscales oversized images while preserving aspect ratio.
pub fn decode_and_resize_to_rgba(
    raw_bytes: &[u8],
    target_w: u32,
    target_h: u32,
) -> Result<DecodedRgbaImage, ImageDecodeError> {
    let (mut rgba, mut src_w, mut src_h) = decode_to_rgba(raw_bytes)?;
    if src_w == 0 || src_h == 0 {
        return Err(ImageDecodeError::EmptyDimensions);
    }

    if target_w > 0 && target_h > 0 && (src_w > target_w || src_h > target_h) {
        let (dst_w, dst_h) = fit_preserving_aspect(src_w, src_h, target_w, target_h);
        if let Some(resized) = simd_resize_rgba(rgba.as_mut_slice(), src_w, src_h, dst_w, dst_h) {
            rgba = resized;
            src_w = dst_w;
            src_h = dst_h;
        }
    }

    Ok(DecodedRgbaImage {
        width: src_w,
        height: src_h,
        rgba,
    })
}

fn decode_to_rgba(raw_bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), ImageDecodeError> {
    if raw_bytes.len() >= 2 && raw_bytes[0] == 0xFF && raw_bytes[1] == 0xD8 {
        if let Some(decoded) = try_decode_jpeg_rgba(raw_bytes) {
            return Ok(decoded);
        }
    }

    let img = image::load_from_memory(raw_bytes).map_err(ImageDecodeError::Decode)?;
    let w = img.width();
    let h = img.height();
    let rgba = img.into_rgba8().into_raw();
    Ok((rgba, w, h))
}

fn try_decode_jpeg_rgba(raw_bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(raw_bytes), options);
    let pixels = decoder.decode().ok()?;
    let info = decoder.info()?;
    let w = u32::from(info.width);
    let h = u32::from(info.height);
    if w == 0 || h == 0 || pixels.len() != (w as usize) * (h as usize) * 4 {
        return None;
    }
    Some((pixels, w, h))
}

fn fit_preserving_aspect(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let scale_w = f64::from(max_w) / f64::from(src_w);
    let scale_h = f64::from(max_h) / f64::from(src_h);
    let scale = scale_w.min(scale_h);
    let dst_w = ((f64::from(src_w) * scale).round() as u32).max(1);
    let dst_h = ((f64::from(src_h) * scale).round() as u32).max(1);
    (dst_w, dst_h)
}

fn simd_resize_rgba(
    src_rgba: &mut [u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Option<Vec<u8>> {
    let src_img = FirImage::from_slice_u8(src_w, src_h, src_rgba, PixelType::U8x4).ok()?;
    let mut dst_img = FirImage::new(dst_w, dst_h, PixelType::U8x4);
    let opts = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FirFilterType::CatmullRom));

    THREAD_RESIZER.with(|cell| {
        let mut resizer = cell.borrow_mut();
        resizer.resize(&src_img, &mut dst_img, &opts).ok()?;
        Some(dst_img.into_vec())
    })
}

#[cfg(test)]
mod tests {
    use image::{ImageFormat, Rgb, RgbImage};

    use super::*;

    #[test]
    fn replacing_lru_entry_updates_budget_without_eviction() {
        let mut lru = LruCore::new(1024 * 1024, 8);
        let key = DecodedImageKey::thumbnail(MediaId::try_from(9u32).unwrap());
        let mut evicted = Vec::new();
        assert_eq!(lru.insert(key, 1, 200, |_, v| evicted.push(v)), None);
        assert_eq!(lru.insert(key, 2, 80, |_, v| evicted.push(v)), Some(1));
        assert!(evicted.is_empty());
        assert_eq!(lru.total_bytes, 80);
        assert_eq!(lru.get_and_touch(&key), Some(&2));
    }

    #[test]
    fn clearing_lru_reuses_slots_and_drops_each_live_image_once() {
        let mut lru = LruCore::new(1024 * 1024, 8);
        for _ in 0..10 {
            let mut dropped = Vec::new();
            for id in 1..=12_u32 {
                let key = DecodedImageKey::thumbnail(MediaId::try_from(id).unwrap());
                lru.insert(key, id, 100, |_, value| dropped.push(value));
            }
            assert_eq!(lru.len(), 8);
            assert!(lru.nodes.len() <= 9);
            lru.drain_all(|_, value| dropped.push(value));
            dropped.sort_unstable();
            assert_eq!(dropped, (1..=12).collect::<Vec<_>>());
            assert!(lru.nodes.is_empty());
            assert_eq!(lru.total_bytes, 0);
        }
    }

    #[test]
    fn decode_and_resize_produces_bounded_rgba_image() {
        let mut img = RgbImage::new(400, 600);
        for pixel in img.pixels_mut() {
            *pixel = Rgb([200, 40, 20]);
        }
        let mut png_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .expect("encode png");

        let decoded = decode_and_resize_to_rgba(&png_bytes, 180, 260).expect("decode png");
        assert!(decoded.width <= 180);
        assert!(decoded.height <= 260);
        assert!(decoded.width > 0 && decoded.height > 0);
        assert_eq!(&decoded.rgba[..4], &[200, 40, 20, 255]);
    }

    #[test]
    fn simd_jpeg_decode_and_fast_image_resize() {
        let mut img = RgbImage::new(400, 600);
        for pixel in img.pixels_mut() {
            *pixel = Rgb([20, 60, 220]);
        }
        let mut jpg_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut jpg_bytes), ImageFormat::Jpeg)
            .expect("encode jpeg");

        let decoded = decode_and_resize_to_rgba(&jpg_bytes, 172, 248).expect("decode jpeg");
        assert!(decoded.width <= 172);
        assert!(decoded.height <= 248);
        assert!(decoded.width > 0 && decoded.height > 0);
    }

    #[test]
    fn small_images_keep_their_original_pixels() {
        let img = image::RgbaImage::from_pixel(2, 3, image::Rgba([90, 60, 30, 128]));
        let mut png = Cursor::new(Vec::new());
        img.write_to(&mut png, ImageFormat::Png).unwrap();
        let decoded = decode_and_resize_to_rgba(png.get_ref(), 520, 756).unwrap();
        assert_eq!((decoded.width, decoded.height), img.dimensions());
        assert_eq!(decoded.rgba, img.into_raw());
    }
}
