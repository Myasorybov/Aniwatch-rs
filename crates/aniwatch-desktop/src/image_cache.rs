use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use aniwatch_types::ImageKey;
use fast_image_resize::images::Image as FirImage;
use fast_image_resize::{FilterType as FirFilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use gpui::{App, RenderImage, Window};
use image::{Frame, ImageBuffer, Rgba};
use smallvec::smallvec;
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::upscaler::NcnnUpscaler;

/// Default L1 decoded `RenderImage` memory budget (192 MiB).
pub const DEFAULT_L1_IMAGE_BUDGET_BYTES: usize = 192 * 1024 * 1024;
/// Default L1 decoded `RenderImage` entry cap.
pub const DEFAULT_L1_IMAGE_MAX_ENTRIES: usize = 512;

thread_local! {
    static THREAD_RESIZER: RefCell<Resizer> = RefCell::new(Resizer::new());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DecodedImageKey {
    pub key: ImageKey,
    pub target_width: u16,
    pub target_height: u16,
    pub upscaled: bool,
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

struct CacheEntry {
    image: Arc<RenderImage>,
    bytes: usize,
    last_used: u64,
}

/// Bounded L1 cache of decoded BGRA `RenderImage`s with GPU texture drop on eviction.
pub struct L1ImageCache {
    entries: HashMap<DecodedImageKey, CacheEntry>,
    total_bytes: usize,
    max_bytes: usize,
    max_entries: usize,
    access_seq: u64,
}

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

/// Decodes compressed image bytes off-thread via SIMD `zune-jpeg` (direct BGRA)
/// or `image` fallback, optionally runs 2x NCNN upscaling, and SIMD-resizes via
/// `fast_image_resize` into a `gpui::RenderImage`.
pub fn decode_and_resize_to_render_image(
    raw_bytes: &[u8],
    target_w: u32,
    target_h: u32,
    upscaler: Option<&NcnnUpscaler>,
) -> Result<Arc<RenderImage>, ImageDecodeError> {
    let (mut bgra, mut src_w, mut src_h) = decode_to_bgra(raw_bytes)?;
    if src_w == 0 || src_h == 0 {
        return Err(ImageDecodeError::EmptyDimensions);
    }

    if let Some(up) = upscaler {
        if (target_w > 0 && src_w < target_w)
            || (target_h > 0 && src_h < target_h)
            || src_w <= 360
        {
            if let Some((up_buf, up_w, up_h)) = up.upscale_bgra_2x(&bgra, src_w, src_h) {
                bgra = up_buf;
                src_w = up_w;
                src_h = up_h;
            }
        }
    }

    if target_w > 0 && target_h > 0 && (src_w > target_w || src_h > target_h) {
        let (dst_w, dst_h) = fit_preserving_aspect(src_w, src_h, target_w, target_h);
        if let Some(resized) = simd_resize_bgra(bgra.as_mut_slice(), src_w, src_h, dst_w, dst_h) {
            bgra = resized;
            src_w = dst_w;
            src_h = dst_h;
        }
    }

    let buf = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(src_w, src_h, bgra)
        .ok_or(ImageDecodeError::EmptyDimensions)?;
    let frame = Frame::new(buf);
    Ok(Arc::new(RenderImage::new(smallvec![frame])))
}

fn decode_to_bgra(raw_bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), ImageDecodeError> {
    if raw_bytes.len() >= 2 && raw_bytes[0] == 0xFF && raw_bytes[1] == 0xD8 {
        if let Some(decoded) = try_decode_jpeg_bgra(raw_bytes) {
            return Ok(decoded);
        }
    }

    let img = image::load_from_memory(raw_bytes).map_err(ImageDecodeError::Decode)?;
    let w = img.width();
    let h = img.height();
    let mut rgba = img.into_rgba8().into_raw();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok((rgba, w, h))
}

fn try_decode_jpeg_bgra(raw_bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA);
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

fn simd_resize_bgra(
    src_bgra: &mut [u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Option<Vec<u8>> {
    let src_img = FirImage::from_slice_u8(src_w, src_h, src_bgra, PixelType::U8x4).ok()?;
    let mut dst_img = FirImage::new(dst_w, dst_h, PixelType::U8x4);
    let opts = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FirFilterType::Bilinear));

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
    use crate::upscaler::UpscalerStatus;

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
            decode_and_resize_to_render_image(&png_bytes, 180, 260, None).expect("decode png");
        let size = render_img.size(0);
        assert!(size.width.0 <= 180);
        assert!(size.height.0 <= 260);
        assert!(size.width.0 > 0 && size.height.0 > 0);
        let bytes = render_img.as_bytes(0).expect("frame 0 bytes");
        assert_eq!(&bytes[..4], &[20, 40, 200, 255]);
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

        let render_img =
            decode_and_resize_to_render_image(&jpg_bytes, 172, 248, None).expect("decode jpeg");
        let size = render_img.size(0);
        assert!(size.width.0 <= 172);
        assert!(size.height.0 <= 248);
        assert!(size.width.0 > 0 && size.height.0 > 0);
    }

    #[test]
    fn ncnn_upscaler_2x_inference_when_model_present() {
        let upscaler = NcnnUpscaler::new();
        if upscaler.status() == UpscalerStatus::Unavailable {
            return;
        }
        let w = 64u32;
        let h = 64u32;
        let mut src_bgra = vec![0u8; (w * h * 4) as usize];
        for (i, px) in src_bgra.chunks_exact_mut(4).enumerate() {
            px[0] = ((i * 3) % 255) as u8;
            px[1] = ((i * 5) % 255) as u8;
            px[2] = ((i * 7) % 255) as u8;
            px[3] = 255;
        }
        let (out, ow, oh) = upscaler
            .upscale_bgra_2x(&src_bgra, w, h)
            .expect("ncnn 2x upscale");
        assert_eq!(ow, w * 2);
        assert_eq!(oh, h * 2);
        assert_eq!(out.len(), (ow * oh * 4) as usize);
        assert!(out.iter().any(|&b| b != 0));
    }
}
