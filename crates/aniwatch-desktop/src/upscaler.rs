//! Safe RAII FFI wrapper over `/usr/include/ncnn/c_api.h` for 2x anime cover upscaling.

#[cfg(feature = "ncnn-upscale")]
use std::path::PathBuf;

pub const TILE_CONTENT: usize = 128;
pub const TILE_PAD: usize = 8;
pub const TILE_IN: usize = TILE_CONTENT + TILE_PAD * 2; // 144 (multiple of 8)
pub const TILE_OUT: usize = TILE_IN * 2; // 288

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum UpscalerStatus {
    Vulkan = 0,
    Cpu = 1,
    Unavailable = 2,
}

impl UpscalerStatus {
    #[cfg(feature = "ncnn-upscale")]
    fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Vulkan,
            1 => Self::Cpu,
            _ => Self::Unavailable,
        }
    }
}

/// Fills a `TILE_IN x TILE_IN` RGBA/BGRA tile with `TILE_PAD` border clamping.
pub fn fill_padded_tile(
    src: &[u8],
    w: usize,
    h: usize,
    x0: usize,
    y0: usize,
    dst: &mut [u8],
) {
    if w == 0 || h == 0 {
        return;
    }
    let left_clamp = TILE_PAD.saturating_sub(x0).min(TILE_IN);
    let sx_start = (x0 + left_clamp).saturating_sub(TILE_PAD);
    let copy_px = if sx_start < w {
        (w - sx_start).min(TILE_IN - left_clamp)
    } else {
        0
    };
    let right_start = left_clamp + copy_px;

    for ty in 0..TILE_IN {
        let sy = (y0 + ty).saturating_sub(TILE_PAD).min(h - 1);
        let src_row_off = sy * w * 4;
        let dst_row = &mut dst[ty * TILE_IN * 4..(ty + 1) * TILE_IN * 4];

        if left_clamp > 0 {
            let first_px = &src[src_row_off..src_row_off + 4];
            for tx in 0..left_clamp {
                dst_row[tx * 4..tx * 4 + 4].copy_from_slice(first_px);
            }
        }
        if copy_px > 0 {
            let s_off = src_row_off + sx_start * 4;
            let d_off = left_clamp * 4;
            dst_row[d_off..d_off + copy_px * 4]
                .copy_from_slice(&src[s_off..s_off + copy_px * 4]);
        }
        if right_start < TILE_IN {
            let last_px = &src[src_row_off + (w - 1) * 4..src_row_off + w * 4];
            for tx in right_start..TILE_IN {
                dst_row[tx * 4..tx * 4 + 4].copy_from_slice(last_px);
            }
        }
    }
}

#[cfg(feature = "ncnn-upscale")]
mod imp {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::path::{Path, PathBuf};
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicU8, Ordering};

    use parking_lot::Mutex;

    use super::{
        TILE_CONTENT, TILE_IN, TILE_OUT, UpscalerStatus, discover_model_paths, fill_padded_tile,
    };

    const NCNN_MAT_PIXEL_RGB: c_int = 1;
    const NCNN_MAT_PIXEL_RGBA: c_int = 4;
    const RGBA_TO_RGB: c_int = NCNN_MAT_PIXEL_RGBA | (NCNN_MAT_PIXEL_RGB << 16);
    const RGB_TO_RGBA: c_int = NCNN_MAT_PIXEL_RGB | (NCNN_MAT_PIXEL_RGBA << 16);

    #[repr(C)]
    struct NcnnOptionOpaque {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct NcnnNetOpaque {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct NcnnMatOpaque {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct NcnnExtractorOpaque {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct NcnnAllocatorOpaque {
        _private: [u8; 0],
    }

    type NcnnOptionT = *mut NcnnOptionOpaque;
    type NcnnNetT = *mut NcnnNetOpaque;
    type NcnnMatT = *mut NcnnMatOpaque;
    type NcnnExtractorT = *mut NcnnExtractorOpaque;
    type NcnnAllocatorT = *mut NcnnAllocatorOpaque;

    unsafe extern "C" {
        fn ncnn_option_create() -> NcnnOptionT;
        fn ncnn_option_destroy(opt: NcnnOptionT);
        fn ncnn_option_set_num_threads(opt: NcnnOptionT, num_threads: c_int);
        fn ncnn_option_set_use_vulkan_compute(opt: NcnnOptionT, enable: c_int);
        fn ncnn_option_set_use_fp16_packed(opt: NcnnOptionT, enable: c_int);
        fn ncnn_option_set_use_fp16_storage(opt: NcnnOptionT, enable: c_int);
        fn ncnn_option_set_use_fp16_arithmetic(opt: NcnnOptionT, enable: c_int);

        fn ncnn_net_create() -> NcnnNetT;
        fn ncnn_net_destroy(net: NcnnNetT);
        fn ncnn_net_set_option(net: NcnnNetT, opt: NcnnOptionT);
        fn ncnn_net_load_param(net: NcnnNetT, path: *const c_char) -> c_int;
        fn ncnn_net_load_model(net: NcnnNetT, path: *const c_char) -> c_int;

        fn ncnn_extractor_create(net: NcnnNetT) -> NcnnExtractorT;
        fn ncnn_extractor_destroy(ex: NcnnExtractorT);
        fn ncnn_extractor_input(
            ex: NcnnExtractorT,
            name: *const c_char,
            mat: NcnnMatT,
        ) -> c_int;
        fn ncnn_extractor_extract(
            ex: NcnnExtractorT,
            name: *const c_char,
            mat: *mut NcnnMatT,
        ) -> c_int;

        fn ncnn_mat_from_pixels(
            pixels: *const u8,
            pixel_type: c_int,
            w: c_int,
            h: c_int,
            stride: c_int,
            allocator: NcnnAllocatorT,
        ) -> NcnnMatT;
        fn ncnn_mat_to_pixels(
            mat: NcnnMatT,
            pixels: *mut u8,
            pixel_type: c_int,
            stride: c_int,
        );
        fn ncnn_mat_substract_mean_normalize(
            mat: NcnnMatT,
            mean_vals: *const f32,
            norm_vals: *const f32,
        );
        fn ncnn_mat_destroy(mat: NcnnMatT);
        fn ncnn_mat_get_w(mat: NcnnMatT) -> c_int;
        fn ncnn_mat_get_h(mat: NcnnMatT) -> c_int;
        fn ncnn_mat_get_c(mat: NcnnMatT) -> c_int;
        fn ncnn_mat_get_data(mat: NcnnMatT) -> *mut c_void;
    }

    struct NcnnOption(NcnnOptionT);

    impl NcnnOption {
        fn new(use_vulkan: bool) -> Option<Self> {
            // SAFETY: `ncnn_option_create` allocates an opaque ncnn_option_t or returns null.
            let raw = unsafe { ncnn_option_create() };
            if raw.is_null() {
                return None;
            }
            // SAFETY: `raw` is non-null and owned by `NcnnOption`.
            unsafe {
                ncnn_option_set_num_threads(raw, 4);
                ncnn_option_set_use_vulkan_compute(raw, c_int::from(use_vulkan));
                ncnn_option_set_use_fp16_packed(raw, 1);
                ncnn_option_set_use_fp16_storage(raw, 1);
                ncnn_option_set_use_fp16_arithmetic(raw, 1);
            }
            Some(Self(raw))
        }
    }

    impl Drop for NcnnOption {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was created by `ncnn_option_create` and is destroyed once.
                unsafe { ncnn_option_destroy(self.0) };
            }
        }
    }

    struct NcnnNet(NcnnNetT);

    // SAFETY: Access to `NcnnNet` is serialized behind `parking_lot::Mutex`.
    unsafe impl Send for NcnnNet {}

    impl NcnnNet {
        fn load(param_path: &Path, bin_path: &Path, use_vulkan: bool) -> Option<Self> {
            let param_c = CString::new(param_path.to_string_lossy().as_bytes()).ok()?;
            let bin_c = CString::new(bin_path.to_string_lossy().as_bytes()).ok()?;
            let opt = NcnnOption::new(use_vulkan)?;

            // SAFETY: `ncnn_net_create` returns a fresh opaque net handle or null.
            let raw = unsafe { ncnn_net_create() };
            if raw.is_null() {
                return None;
            }
            let net = Self(raw);

            // SAFETY: `net.0` and `opt.0` are valid non-null handles, and CStrings are NUL-terminated.
            let rc = unsafe {
                ncnn_net_set_option(net.0, opt.0);
                let r1 = ncnn_net_load_param(net.0, param_c.as_ptr());
                let r2 = if r1 == 0 {
                    ncnn_net_load_model(net.0, bin_c.as_ptr())
                } else {
                    -1
                };
                r1 | r2
            };
            if rc != 0 {
                return None;
            }
            Some(net)
        }

        fn infer_tile_144_rgba(&self, tile_in_rgba: &[u8], tile_out_rgba: &mut [u8]) -> bool {
            self.infer_tile_144_with_format(tile_in_rgba, tile_out_rgba, RGBA_TO_RGB, RGB_TO_RGBA)
        }

        fn infer_tile_144_with_format(
            &self,
            tile_in: &[u8],
            tile_out: &mut [u8],
            in_fmt: c_int,
            out_fmt: c_int,
        ) -> bool {
            debug_assert_eq!(tile_in.len(), TILE_IN * TILE_IN * 4);
            debug_assert_eq!(tile_out.len(), TILE_OUT * TILE_OUT * 4);

            const IN_NAME: &CStr = c"in0";
            const OUT_NAME: &CStr = c"out0";
            const NORM_IN: [f32; 3] = [1.0 / 255.0, 1.0 / 255.0, 1.0 / 255.0];
            const SCALE_OUT: [f32; 3] = [255.0, 255.0, 255.0];

            // SAFETY: `tile_in` has exact `TILE_IN * TILE_IN * 4` bytes.
            let in_mat = unsafe {
                ncnn_mat_from_pixels(
                    tile_in.as_ptr(),
                    in_fmt,
                    TILE_IN as c_int,
                    TILE_IN as c_int,
                    (TILE_IN * 4) as c_int,
                    null_mut(),
                )
            };
            if in_mat.is_null() {
                return false;
            }

            // SAFETY: `in_mat` is valid 3-channel mat; `NORM_IN` has 3 floats.
            unsafe {
                ncnn_mat_substract_mean_normalize(in_mat, std::ptr::null(), NORM_IN.as_ptr());
            }

            // SAFETY: `self.0` is a loaded `ncnn_net_t`.
            let ex = unsafe { ncnn_extractor_create(self.0) };
            if ex.is_null() {
                // SAFETY: `in_mat` was allocated by `ncnn_mat_from_pixels`.
                unsafe { ncnn_mat_destroy(in_mat) };
                return false;
            }

            let mut out_mat: NcnnMatT = null_mut();
            // SAFETY: `ex`, `IN_NAME`, `OUT_NAME`, and `in_mat` are valid.
            let rc = unsafe {
                let r1 = ncnn_extractor_input(ex, IN_NAME.as_ptr(), in_mat);
                let r2 = if r1 == 0 {
                    ncnn_extractor_extract(ex, OUT_NAME.as_ptr(), &mut out_mat)
                } else {
                    -1
                };
                ncnn_extractor_destroy(ex);
                ncnn_mat_destroy(in_mat);
                r1 | r2
            };

            if rc != 0 || out_mat.is_null() {
                if !out_mat.is_null() {
                    // SAFETY: `out_mat` is non-null.
                    unsafe { ncnn_mat_destroy(out_mat) };
                }
                return false;
            }

            // SAFETY: `out_mat` is a valid extracted mat.
            let (ow, oh, oc, has_data) = unsafe {
                (
                    ncnn_mat_get_w(out_mat),
                    ncnn_mat_get_h(out_mat),
                    ncnn_mat_get_c(out_mat),
                    !ncnn_mat_get_data(out_mat).is_null(),
                )
            };

            let ok = ow == TILE_OUT as c_int
                && oh == TILE_OUT as c_int
                && oc == 3
                && has_data;

            if ok {
                // SAFETY: `out_mat` is 288x288x3; `SCALE_OUT` has 3 floats; `tile_out` has 288*288*4 bytes.
                unsafe {
                    ncnn_mat_substract_mean_normalize(
                        out_mat,
                        std::ptr::null(),
                        SCALE_OUT.as_ptr(),
                    );
                    ncnn_mat_to_pixels(
                        out_mat,
                        tile_out.as_mut_ptr(),
                        out_fmt,
                        (TILE_OUT * 4) as c_int,
                    );
                }
            }

            // SAFETY: `out_mat` is destroyed once.
            unsafe { ncnn_mat_destroy(out_mat) };
            ok
        }
    }

    impl Drop for NcnnNet {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was created by `ncnn_net_create`.
                unsafe { ncnn_net_destroy(self.0) };
            }
        }
    }

    struct InnerState {
        net: Option<NcnnNet>,
        param_path: PathBuf,
        bin_path: PathBuf,
        tile_in: Vec<u8>,
        tile_out: Vec<u8>,
    }

    pub struct NcnnUpscaler {
        status: AtomicU8,
        inner: Mutex<InnerState>,
    }

    impl Default for NcnnUpscaler {
        fn default() -> Self {
            Self::new()
        }
    }

    impl NcnnUpscaler {
        #[must_use]
        pub fn new() -> Self {
            let Some((param_path, bin_path)) = discover_model_paths() else {
                return Self {
                    status: AtomicU8::new(UpscalerStatus::Unavailable as u8),
                    inner: Mutex::new(InnerState {
                        net: None,
                        param_path: PathBuf::new(),
                        bin_path: PathBuf::new(),
                        tile_in: Vec::new(),
                        tile_out: Vec::new(),
                    }),
                };
            };

            if let Some(net) = NcnnNet::load(&param_path, &bin_path, true) {
                tracing::info!("ncnn 2x upscaler initialized (Vulkan FP16)");
                return Self {
                    status: AtomicU8::new(UpscalerStatus::Vulkan as u8),
                    inner: Mutex::new(InnerState {
                        net: Some(net),
                        param_path,
                        bin_path,
                        tile_in: vec![0u8; TILE_IN * TILE_IN * 4],
                        tile_out: vec![0u8; TILE_OUT * TILE_OUT * 4],
                    }),
                };
            }

            if let Some(net) = NcnnNet::load(&param_path, &bin_path, false) {
                tracing::info!("ncnn 2x upscaler initialized (CPU fallback)");
                return Self {
                    status: AtomicU8::new(UpscalerStatus::Cpu as u8),
                    inner: Mutex::new(InnerState {
                        net: Some(net),
                        param_path,
                        bin_path,
                        tile_in: vec![0u8; TILE_IN * TILE_IN * 4],
                        tile_out: vec![0u8; TILE_OUT * TILE_OUT * 4],
                    }),
                };
            }

            Self {
                status: AtomicU8::new(UpscalerStatus::Unavailable as u8),
                inner: Mutex::new(InnerState {
                    net: None,
                    param_path,
                    bin_path,
                    tile_in: Vec::new(),
                    tile_out: Vec::new(),
                }),
            }
        }

        #[must_use]
        pub fn status(&self) -> UpscalerStatus {
            UpscalerStatus::from_u8(self.status.load(Ordering::Acquire))
        }

        /// Upscales a packed RGBA8 image 2x using tiled `144x144` inference (`128x128` + `8px` pad).
        pub fn upscale_rgba_2x(
            &self,
            src_rgba: &[u8],
            src_w: u32,
            src_h: u32,
        ) -> Option<(Vec<u8>, u32, u32)> {
            let w = usize::try_from(src_w).ok()?;
            let h = usize::try_from(src_h).ok()?;
            if w == 0 || h == 0 {
                return None;
            }
            let expected_in = w.checked_mul(h)?.checked_mul(4)?;
            if src_rgba.len() != expected_in {
                return None;
            }

            let out_w_u32 = src_w.checked_mul(2)?;
            let out_h_u32 = src_h.checked_mul(2)?;
            let out_w = w.checked_mul(2)?;
            let out_h = h.checked_mul(2)?;
            let out_bytes = out_w.checked_mul(out_h)?.checked_mul(4)?;

            let mut guard = self.inner.lock();
            let state = &mut *guard;
            state.net.as_ref()?;

            if state.tile_in.len() != TILE_IN * TILE_IN * 4 {
                state.tile_in.resize(TILE_IN * TILE_IN * 4, 0);
            }
            if state.tile_out.len() != TILE_OUT * TILE_OUT * 4 {
                state.tile_out.resize(TILE_OUT * TILE_OUT * 4, 0);
            }

            let mut out = vec![0u8; out_bytes];

            let tiles_x = w.div_ceil(TILE_CONTENT);
            let tiles_y = h.div_ceil(TILE_CONTENT);
            let pad_out = super::TILE_PAD * 2;

            for ty in 0..tiles_y {
                for tx in 0..tiles_x {
                    let src_x0 = tx * TILE_CONTENT;
                    let src_y0 = ty * TILE_CONTENT;
                    fill_padded_tile(src_rgba, w, h, src_x0, src_y0, &mut state.tile_in);

                    let mut ok = state
                        .net
                        .as_ref()
                        .is_some_and(|n| n.infer_tile_144_rgba(&state.tile_in, &mut state.tile_out));

                    // If Vulkan fails at runtime, fall back once to CPU net.
                    if !ok && self.status() == UpscalerStatus::Vulkan {
                        tracing::warn!("ncnn Vulkan tile failed; falling back to CPU");
                        if let Some(cpu_net) =
                            NcnnNet::load(&state.param_path, &state.bin_path, false)
                        {
                            ok = cpu_net.infer_tile_144_rgba(&state.tile_in, &mut state.tile_out);
                            state.net = Some(cpu_net);
                            self.status.store(UpscalerStatus::Cpu as u8, Ordering::Release);
                        }
                    }

                    if !ok {
                        return None;
                    }

                    let copy_w = (w - src_x0).min(TILE_CONTENT) * 2;
                    let copy_h = (h - src_y0).min(TILE_CONTENT) * 2;
                    let dst_x0 = src_x0 * 2;
                    let dst_y0 = src_y0 * 2;

                    for row in 0..copy_h {
                        let src_off = ((pad_out + row) * TILE_OUT + pad_out) * 4;
                        let dst_off = ((dst_y0 + row) * out_w + dst_x0) * 4;
                        out[dst_off..dst_off + copy_w * 4]
                            .copy_from_slice(&state.tile_out[src_off..src_off + copy_w * 4]);
                    }
                }
            }

            Some((out, out_w_u32, out_h_u32))
        }
    }
}

#[cfg(not(feature = "ncnn-upscale"))]
mod imp {
    use super::UpscalerStatus;

    pub struct NcnnUpscaler;

    impl Default for NcnnUpscaler {
        fn default() -> Self {
            Self::new()
        }
    }

    impl NcnnUpscaler {
        #[must_use]
        pub fn new() -> Self {
            Self
        }

        #[must_use]
        pub fn status(&self) -> UpscalerStatus {
            UpscalerStatus::Unavailable
        }

        pub fn upscale_rgba_2x(
            &self,
            _src_rgba: &[u8],
            _src_w: u32,
            _src_h: u32,
        ) -> Option<(Vec<u8>, u32, u32)> {
            None
        }
    }
}

pub use imp::NcnnUpscaler;

#[cfg(feature = "ncnn-upscale")]
fn discover_model_paths() -> Option<(PathBuf, PathBuf)> {
    const PARAM_NAME: &str = "2x_adore_renarchi_fp16.ncnn.param";
    const BIN_NAME: &str = "2x_adore_renarchi_fp16.ncnn.bin";

    let mut dirs: Vec<PathBuf> = Vec::with_capacity(4);
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if !local.is_empty() {
            dirs.push(PathBuf::from(local).join("aniwatch/models"));
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            dirs.push(PathBuf::from(xdg).join("aniwatch/models"));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            dirs.push(PathBuf::from(home).join(".local/share/aniwatch/models"));
        }
    }
    dirs.push(PathBuf::from("./assets/models"));

    for dir in dirs {
        let param = dir.join(PARAM_NAME);
        let bin = dir.join(BIN_NAME);
        if param.is_file() && bin.is_file() {
            return Some((param, bin));
        }
    }
    None
}
