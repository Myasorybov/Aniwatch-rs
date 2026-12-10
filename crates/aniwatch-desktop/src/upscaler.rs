//! Safe RAII FFI wrapper over `/usr/include/ncnn/c_api.h` for 2x anime cover upscaling.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum UpscalerStatus {
    Vulkan = 0,
    Cpu = 1,
    Unavailable = 2,
}

#[cfg(feature = "ncnn-upscale")]
mod imp {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::path::{Path, PathBuf};
    use std::ptr::null_mut;

    use parking_lot::Mutex;

    use super::{UpscalerStatus, discover_model_paths};

    const TILE_CONTENT: usize = 128;
    const TILE_PAD: usize = 8;
    const TILE_IN: usize = TILE_CONTENT + TILE_PAD * 2; // 144 (multiple of 8)
    const TILE_OUT: usize = TILE_IN * 2; // 288

    const NCNN_MAT_PIXEL_RGB: c_int = 1;
    const NCNN_MAT_PIXEL_BGRA: c_int = 5;
    const BGRA_TO_RGB: c_int = NCNN_MAT_PIXEL_BGRA | (NCNN_MAT_PIXEL_RGB << 16);
    const RGB_TO_BGRA: c_int = NCNN_MAT_PIXEL_RGB | (NCNN_MAT_PIXEL_BGRA << 16);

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

        fn infer_tile_144_bgra(&self, tile_in_bgra: &[u8], tile_out_bgra: &mut [u8]) -> bool {
            debug_assert_eq!(tile_in_bgra.len(), TILE_IN * TILE_IN * 4);
            debug_assert_eq!(tile_out_bgra.len(), TILE_OUT * TILE_OUT * 4);

            const IN_NAME: &CStr = c"in0";
            const OUT_NAME: &CStr = c"out0";
            const NORM_IN: [f32; 3] = [1.0 / 255.0, 1.0 / 255.0, 1.0 / 255.0];
            const SCALE_OUT: [f32; 3] = [255.0, 255.0, 255.0];

            // SAFETY: `tile_in_bgra` has exact `TILE_IN * TILE_IN * 4` bytes.
            let in_mat = unsafe {
                ncnn_mat_from_pixels(
                    tile_in_bgra.as_ptr(),
                    BGRA_TO_RGB,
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
                // SAFETY: `out_mat` is 288x288x3; `SCALE_OUT` has 3 floats; `tile_out_bgra` has 288*288*4 bytes.
                unsafe {
                    ncnn_mat_substract_mean_normalize(
                        out_mat,
                        std::ptr::null(),
                        SCALE_OUT.as_ptr(),
                    );
                    ncnn_mat_to_pixels(
                        out_mat,
                        tile_out_bgra.as_mut_ptr(),
                        RGB_TO_BGRA,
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
        status: UpscalerStatus,
        param_path: PathBuf,
        bin_path: PathBuf,
    }

    pub struct NcnnUpscaler {
        inner: Mutex<InnerState>,
    }

    impl NcnnUpscaler {
        #[must_use]
        pub fn new() -> Self {
            let Some((param_path, bin_path)) = discover_model_paths() else {
                return Self {
                    inner: Mutex::new(InnerState {
                        net: None,
                        status: UpscalerStatus::Unavailable,
                        param_path: PathBuf::new(),
                        bin_path: PathBuf::new(),
                    }),
                };
            };

            if let Some(net) = NcnnNet::load(&param_path, &bin_path, true) {
                tracing::info!("ncnn 2x upscaler initialized (Vulkan FP16)");
                return Self {
                    inner: Mutex::new(InnerState {
                        net: Some(net),
                        status: UpscalerStatus::Vulkan,
                        param_path,
                        bin_path,
                    }),
                };
            }

            if let Some(net) = NcnnNet::load(&param_path, &bin_path, false) {
                tracing::info!("ncnn 2x upscaler initialized (CPU fallback)");
                return Self {
                    inner: Mutex::new(InnerState {
                        net: Some(net),
                        status: UpscalerStatus::Cpu,
                        param_path,
                        bin_path,
                    }),
                };
            }

            Self {
                inner: Mutex::new(InnerState {
                    net: None,
                    status: UpscalerStatus::Unavailable,
                    param_path,
                    bin_path,
                }),
            }
        }

        #[must_use]
        pub fn status(&self) -> UpscalerStatus {
            self.inner.lock().status
        }

        /// Upscales a packed BGRA8 image 2x using tiled `144x144` inference (`128x128` + `8px` pad).
        pub fn upscale_bgra_2x(
            &self,
            src_bgra: &[u8],
            src_w: u32,
            src_h: u32,
        ) -> Option<(Vec<u8>, u32, u32)> {
            let w = usize::try_from(src_w).ok()?;
            let h = usize::try_from(src_h).ok()?;
            if w == 0 || h == 0 || src_bgra.len() != w * h * 4 {
                return None;
            }

            let mut guard = self.inner.lock();
            guard.net.as_ref()?;

            let out_w = w * 2;
            let out_h = h * 2;
            let mut out_bgra = vec![0u8; out_w * out_h * 4];
            let mut tile_in = vec![0u8; TILE_IN * TILE_IN * 4];
            let mut tile_out = vec![0u8; TILE_OUT * TILE_OUT * 4];

            let tiles_x = w.div_ceil(TILE_CONTENT);
            let tiles_y = h.div_ceil(TILE_CONTENT);

            for ty in 0..tiles_y {
                for tx in 0..tiles_x {
                    let src_x0 = tx * TILE_CONTENT;
                    let src_y0 = ty * TILE_CONTENT;
                    fill_padded_tile(src_bgra, w, h, src_x0, src_y0, &mut tile_in);

                    let mut ok = guard
                        .net
                        .as_ref()
                        .is_some_and(|n| n.infer_tile_144_bgra(&tile_in, &mut tile_out));

                    // If Vulkan fails at runtime, fall back once to CPU net.
                    if !ok && guard.status == UpscalerStatus::Vulkan {
                        tracing::warn!("ncnn Vulkan tile failed; falling back to CPU");
                        if let Some(cpu_net) =
                            NcnnNet::load(&guard.param_path, &guard.bin_path, false)
                        {
                            ok = cpu_net.infer_tile_144_bgra(&tile_in, &mut tile_out);
                            guard.net = Some(cpu_net);
                            guard.status = UpscalerStatus::Cpu;
                        }
                    }

                    if !ok {
                        return None;
                    }

                    let copy_w = (w - src_x0).min(TILE_CONTENT) * 2;
                    let copy_h = (h - src_y0).min(TILE_CONTENT) * 2;
                    let pad_out = TILE_PAD * 2;
                    let dst_x0 = src_x0 * 2;
                    let dst_y0 = src_y0 * 2;

                    for row in 0..copy_h {
                        let src_off = ((pad_out + row) * TILE_OUT + pad_out) * 4;
                        let dst_off = ((dst_y0 + row) * out_w + dst_x0) * 4;
                        out_bgra[dst_off..dst_off + copy_w * 4]
                            .copy_from_slice(&tile_out[src_off..src_off + copy_w * 4]);
                    }
                }
            }

            Some((out_bgra, src_w * 2, src_h * 2))
        }
    }

    fn fill_padded_tile(
        src: &[u8],
        w: usize,
        h: usize,
        x0: usize,
        y0: usize,
        dst: &mut [u8],
    ) {
        for ty in 0..TILE_IN {
            let sy = (y0 + ty).saturating_sub(TILE_PAD).min(h - 1);
            let src_row = sy * w;
            let dst_row = ty * TILE_IN;
            for tx in 0..TILE_IN {
                let sx = (x0 + tx).saturating_sub(TILE_PAD).min(w - 1);
                let s_off = (src_row + sx) * 4;
                let d_off = (dst_row + tx) * 4;
                dst[d_off..d_off + 4].copy_from_slice(&src[s_off..s_off + 4]);
            }
        }
    }
}

#[cfg(not(feature = "ncnn-upscale"))]
mod imp {
    use super::UpscalerStatus;

    pub struct NcnnUpscaler;

    impl NcnnUpscaler {
        #[must_use]
        pub fn new() -> Self {
            Self
        }

        #[must_use]
        pub fn status(&self) -> UpscalerStatus {
            UpscalerStatus::Unavailable
        }

        pub fn upscale_bgra_2x(
            &self,
            _src_bgra: &[u8],
            _src_w: u32,
            _src_h: u32,
        ) -> Option<(Vec<u8>, u32, u32)> {
            None
        }
    }
}

pub use imp::NcnnUpscaler;

fn discover_model_paths() -> Option<(PathBuf, PathBuf)> {
    const PARAM_NAME: &str = "2x_adore_renarchi_fp16.ncnn.param";
    const BIN_NAME: &str = "2x_adore_renarchi_fp16.ncnn.bin";

    let mut dirs: Vec<PathBuf> = Vec::with_capacity(3);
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
