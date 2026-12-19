#![allow(non_camel_case_types, dead_code)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::NonNull;

#[cfg(windows)]
pub const LC_NUMERIC_PLATFORM: c_int = 4;
#[cfg(not(windows))]
pub const LC_NUMERIC_PLATFORM: c_int = 1;

pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;

pub const MPV_EVENT_NONE: c_int = 0;
pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

pub const MPV_END_FILE_REASON_EOF: c_int = 0;
pub const MPV_END_FILE_REASON_ERROR: c_int = 4;

pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
pub const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
pub const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
pub const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
pub const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
pub const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

pub const MPV_RENDER_UPDATE_FRAME: u64 = 1 << 0;

#[repr(C)]
pub struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
pub struct MpvRenderContext {
    _private: [u8; 0],
}

#[repr(C)]
pub struct MpvRenderParam {
    pub param_type: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventEndFile {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

pub type MpvGetProcAddressFn =
    Option<unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void>;

#[repr(C)]
pub struct MpvOpenGlInitParams {
    pub get_proc_address: MpvGetProcAddressFn,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct MpvOpenGlFbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

pub type MpvRenderUpdateFn = Option<unsafe extern "C" fn(cb_ctx: *mut c_void)>;

unsafe extern "C" {
    fn setlocale(category: c_int, locale: *const c_char) -> *const c_char;

    fn mpv_create() -> *mut MpvHandle;
    fn mpv_initialize(ctx: *mut MpvHandle) -> c_int;
    fn mpv_terminate_destroy(ctx: *mut MpvHandle);
    fn mpv_set_option_string(
        ctx: *mut MpvHandle,
        name: *const c_char,
        data: *const c_char,
    ) -> c_int;
    fn mpv_command(ctx: *mut MpvHandle, args: *const *const c_char) -> c_int;
    fn mpv_command_async(
        ctx: *mut MpvHandle,
        reply_userdata: u64,
        args: *const *const c_char,
    ) -> c_int;
    fn mpv_set_property(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int;
    fn mpv_set_property_async(
        ctx: *mut MpvHandle,
        reply_userdata: u64,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int;
    fn mpv_get_property_string(ctx: *mut MpvHandle, name: *const c_char) -> *mut c_char;
    fn mpv_free(data: *mut c_void);
    fn mpv_observe_property(
        mpv: *mut MpvHandle,
        reply_userdata: u64,
        name: *const c_char,
        format: c_int,
    ) -> c_int;
    fn mpv_wait_event(ctx: *mut MpvHandle, timeout: f64) -> *mut MpvEvent;
    fn mpv_wakeup(ctx: *mut MpvHandle);
    fn mpv_error_string(error: c_int) -> *const c_char;

    fn mpv_render_context_create(
        res: *mut *mut MpvRenderContext,
        mpv: *mut MpvHandle,
        params: *mut MpvRenderParam,
    ) -> c_int;
    fn mpv_render_context_set_update_callback(
        ctx: *mut MpvRenderContext,
        callback: MpvRenderUpdateFn,
        callback_ctx: *mut c_void,
    );
    fn mpv_render_context_update(ctx: *mut MpvRenderContext) -> u64;
    fn mpv_render_context_render(ctx: *mut MpvRenderContext, params: *mut MpvRenderParam)
        -> c_int;
    fn mpv_render_context_free(ctx: *mut MpvRenderContext);
}

/// Ensures `LC_NUMERIC` is `"C"` as required by `libmpv` before `mpv_create()`.
pub fn ensure_c_numeric_locale() {
    // SAFETY: Passing a static `"C\0"` string to `setlocale(LC_NUMERIC, "C")`.
    unsafe {
        setlocale(LC_NUMERIC_PLATFORM, c"C".as_ptr());
    }
}

#[must_use]
pub fn error_string(err: c_int) -> String {
    // SAFETY: `mpv_error_string` returns a static NUL-terminated C string.
    unsafe {
        let ptr = mpv_error_string(err);
        if ptr.is_null() {
            format!("mpv error {err}")
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    }
}

pub struct MpvInstance {
    ptr: NonNull<MpvHandle>,
}

// SAFETY: `libmpv` client API is thread-safe (`mpv_wakeup`, `mpv_wait_event`, etc.).
unsafe impl Send for MpvInstance {}
unsafe impl Sync for MpvInstance {}

#[derive(Debug, Clone, Copy)]
pub enum DecodedMpvProperty {
    Double(f64),
    Flag(bool),
    Int64(i64),
    Other,
}

#[derive(Debug, Clone, Copy)]
pub enum DecodedMpvEvent {
    None,
    Shutdown,
    FileLoaded,
    EndFile {
        reason: c_int,
        error: c_int,
    },
    PropertyChange {
        reply_userdata: u64,
        value: DecodedMpvProperty,
    },
    Other(c_int),
}

impl MpvInstance {
    pub fn create() -> Result<Self, String> {
        // SAFETY: `mpv_create` takes no arguments and returns null on OOM.
        let raw = unsafe { mpv_create() };
        NonNull::new(raw)
            .map(|ptr| Self { ptr })
            .ok_or_else(|| "mpv_create returned null".to_owned())
    }

    pub fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let c_val = CString::new(value).map_err(|e| e.to_string())?;
        // SAFETY: Valid handle and NUL-terminated strings.
        let rc = unsafe { mpv_set_option_string(self.ptr.as_ptr(), c_name.as_ptr(), c_val.as_ptr()) };
        if rc < 0 {
            Err(format!("mpv_set_option_string({name}): {}", error_string(rc)))
        } else {
            Ok(())
        }
    }

    pub fn initialize(&self) -> Result<(), String> {
        // SAFETY: Valid uninitialized `mpv_handle`.
        let rc = unsafe { mpv_initialize(self.ptr.as_ptr()) };
        if rc < 0 {
            Err(format!("mpv_initialize: {}", error_string(rc)))
        } else {
            Ok(())
        }
    }

    pub fn command(&self, args: &[&str]) -> Result<(), String> {
        let c_args: Vec<CString> = args
            .iter()
            .map(|s| CString::new(*s))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        // SAFETY: NULL-terminated array of valid C strings.
        let rc = unsafe { mpv_command(self.ptr.as_ptr(), ptrs.as_ptr()) };
        if rc < 0 {
            Err(format!("mpv_command: {}", error_string(rc)))
        } else {
            Ok(())
        }
    }

    pub fn command_async(&self, args: &[&str]) -> Result<(), String> {
        let c_args: Vec<CString> = args
            .iter()
            .map(|s| CString::new(*s))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        // SAFETY: NULL-terminated array of valid C strings; mpv copies arguments before returning.
        let rc = unsafe { mpv_command_async(self.ptr.as_ptr(), 0, ptrs.as_ptr()) };
        if rc < 0 {
            Err(format!("mpv_command_async: {}", error_string(rc)))
        } else {
            Ok(())
        }
    }

    pub fn set_double(&self, name: &str, mut value: f64) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        // SAFETY: `value` points to a valid `f64` for `MPV_FORMAT_DOUBLE`.
        let rc = unsafe {
            mpv_set_property(
                self.ptr.as_ptr(),
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut value as *mut f64).cast::<c_void>(),
            )
        };
        if rc < 0 {
            Err(format!("mpv_set_property({name}): {}", error_string(rc)))
        } else {
            Ok(())
        }
    }

    pub fn set_double_async(&self, name: &str, mut value: f64) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        // SAFETY: `value` is copied synchronously by `mpv_set_property_async` for `MPV_FORMAT_DOUBLE`.
        let rc = unsafe {
            mpv_set_property_async(
                self.ptr.as_ptr(),
                0,
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut value as *mut f64).cast::<c_void>(),
            )
        };
        if rc < 0 {
            Err(format!(
                "mpv_set_property_async({name}): {}",
                error_string(rc)
            ))
        } else {
            Ok(())
        }
    }

    pub fn set_flag(&self, name: &str, value: bool) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let mut flag: c_int = i32::from(value);
        // SAFETY: `flag` points to a valid `c_int` for `MPV_FORMAT_FLAG`.
        let rc = unsafe {
            mpv_set_property(
                self.ptr.as_ptr(),
                c_name.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut flag as *mut c_int).cast::<c_void>(),
            )
        };
        if rc < 0 {
            Err(format!("mpv_set_property({name}): {}", error_string(rc)))
        } else {
            Ok(())
        }
    }

    pub fn set_flag_async(&self, name: &str, value: bool) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let mut flag: c_int = i32::from(value);
        // SAFETY: `flag` is copied synchronously by `mpv_set_property_async` for `MPV_FORMAT_FLAG`.
        let rc = unsafe {
            mpv_set_property_async(
                self.ptr.as_ptr(),
                0,
                c_name.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut flag as *mut c_int).cast::<c_void>(),
            )
        };
        if rc < 0 {
            Err(format!(
                "mpv_set_property_async({name}): {}",
                error_string(rc)
            ))
        } else {
            Ok(())
        }
    }

    pub fn get_property_string(&self, name: &str) -> Option<String> {
        let c_name = CString::new(name).ok()?;
        // SAFETY: Valid handle and NUL-terminated property name; returned pointer must be freed via `mpv_free`.
        unsafe {
            let ptr = mpv_get_property_string(self.ptr.as_ptr(), c_name.as_ptr());
            if ptr.is_null() {
                return None;
            }
            let out = CStr::from_ptr(ptr).to_string_lossy().into_owned();
            mpv_free(ptr.cast::<c_void>());
            Some(out)
        }
    }

    pub fn observe(&self, userdata: u64, name: &str, format: c_int) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        // SAFETY: Valid handle and NUL-terminated property name.
        let rc = unsafe { mpv_observe_property(self.ptr.as_ptr(), userdata, c_name.as_ptr(), format) };
        if rc < 0 {
            Err(format!("mpv_observe_property({name}): {}", error_string(rc)))
        } else {
            Ok(())
        }
    }

    pub fn wait_event(&self, timeout_secs: f64) -> DecodedMpvEvent {
        // SAFETY: `mpv_wait_event` never returns NULL; pointer is valid until next `wait_event` or destroy.
        let ev = unsafe { &*mpv_wait_event(self.ptr.as_ptr(), timeout_secs) };
        match ev.event_id {
            MPV_EVENT_NONE => DecodedMpvEvent::None,
            MPV_EVENT_SHUTDOWN => DecodedMpvEvent::Shutdown,
            MPV_EVENT_FILE_LOADED => DecodedMpvEvent::FileLoaded,
            MPV_EVENT_END_FILE => {
                if ev.data.is_null() {
                    DecodedMpvEvent::Other(ev.event_id)
                } else {
                    // SAFETY: `MPV_EVENT_END_FILE` sets `data` to `*mut MpvEventEndFile`.
                    let end = unsafe { &*ev.data.cast::<MpvEventEndFile>() };
                    DecodedMpvEvent::EndFile {
                        reason: end.reason,
                        error: end.error,
                    }
                }
            }
            MPV_EVENT_PROPERTY_CHANGE if !ev.data.is_null() => {
                // SAFETY: `MPV_EVENT_PROPERTY_CHANGE` sets `data` to `*mut MpvEventProperty`.
                let prop = unsafe { &*ev.data.cast::<MpvEventProperty>() };
                let value = if prop.data.is_null() {
                    DecodedMpvProperty::Other
                } else {
                    match prop.format {
                        MPV_FORMAT_DOUBLE => {
                            // SAFETY: `MPV_FORMAT_DOUBLE` sets `prop.data` to `*mut f64`.
                            DecodedMpvProperty::Double(unsafe { *prop.data.cast::<f64>() })
                        }
                        MPV_FORMAT_FLAG => {
                            // SAFETY: `MPV_FORMAT_FLAG` sets `prop.data` to `*mut c_int`.
                            DecodedMpvProperty::Flag(unsafe { *prop.data.cast::<c_int>() } != 0)
                        }
                        MPV_FORMAT_INT64 => {
                            // SAFETY: `MPV_FORMAT_INT64` sets `prop.data` to `*mut i64`.
                            DecodedMpvProperty::Int64(unsafe { *prop.data.cast::<i64>() })
                        }
                        _ => DecodedMpvProperty::Other,
                    }
                };
                DecodedMpvEvent::PropertyChange {
                    reply_userdata: ev.reply_userdata,
                    value,
                }
            }
            other => DecodedMpvEvent::Other(other),
        }
    }

    pub fn wakeup(&self) {
        // SAFETY: `mpv_wakeup` is thread-safe on a valid `mpv_handle`.
        unsafe {
            mpv_wakeup(self.ptr.as_ptr());
        }
    }

    pub fn create_sw_renderer(&self) -> Result<MpvSwRenderer, String> {
        let mut ctx: *mut MpvRenderContext = std::ptr::null_mut();
        let api_type = c"sw";
        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr().cast_mut().cast::<c_void>(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];
        // SAFETY: Valid `mpv_handle` and terminated `MpvRenderParam` array.
        let rc = unsafe {
            mpv_render_context_create(&mut ctx, self.ptr.as_ptr(), params.as_mut_ptr())
        };
        if rc < 0 {
            return Err(format!("mpv_render_context_create: {}", error_string(rc)));
        }
        NonNull::new(ctx)
            .map(|ptr| MpvSwRenderer { ptr })
            .ok_or_else(|| "mpv_render_context_create returned null".to_owned())
    }

    pub fn create_gl_renderer(
        &self,
        get_proc_address: MpvGetProcAddressFn,
        get_proc_address_ctx: *mut c_void,
    ) -> Result<MpvGlRenderer, String> {
        let mut ctx: *mut MpvRenderContext = std::ptr::null_mut();
        let api_type = c"opengl";
        let mut gl_init = MpvOpenGlInitParams {
            get_proc_address,
            get_proc_address_ctx,
        };
        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr().cast_mut().cast::<c_void>(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: (&mut gl_init as *mut MpvOpenGlInitParams).cast::<c_void>(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];
        // SAFETY: Valid `mpv_handle` and terminated `MpvRenderParam` array.
        let rc = unsafe {
            mpv_render_context_create(&mut ctx, self.ptr.as_ptr(), params.as_mut_ptr())
        };
        if rc < 0 {
            return Err(format!("mpv_render_context_create(opengl): {}", error_string(rc)));
        }
        NonNull::new(ctx)
            .map(|ptr| MpvGlRenderer { ptr })
            .ok_or_else(|| "mpv_render_context_create(opengl) returned null".to_owned())
    }
}

impl Drop for MpvInstance {
    fn drop(&mut self) {
        // SAFETY: `MpvSwRenderer` must already be dropped before `MpvInstance`.
        unsafe {
            mpv_terminate_destroy(self.ptr.as_ptr());
        }
    }
}

pub struct MpvSwRenderer {
    ptr: NonNull<MpvRenderContext>,
}

// SAFETY: Used exclusively on the dedicated render thread once created.
unsafe impl Send for MpvSwRenderer {}

impl MpvSwRenderer {
    pub fn set_update_callback(&self, cb: MpvRenderUpdateFn, ctx: *mut c_void) {
        // SAFETY: Valid render context; callback must not call any `mpv_*` API.
        unsafe {
            mpv_render_context_set_update_callback(self.ptr.as_ptr(), cb, ctx);
        }
    }

    pub fn update(&self) -> u64 {
        // SAFETY: Valid render context on render thread.
        unsafe { mpv_render_context_update(self.ptr.as_ptr()) }
    }

    pub fn render_sw_rgba(&self, width: u32, height: u32, buf: &mut [u8]) -> Result<(), String> {
        self.render_sw_fmt(width, height, buf, c"rgb0")
    }

    fn render_sw_fmt(
        &self,
        width: u32,
        height: u32,
        buf: &mut [u8],
        fmt: &CStr,
    ) -> Result<(), String> {
        let w_i = c_int::try_from(width).map_err(|_| "sw render width overflow".to_owned())?;
        let h_i = c_int::try_from(height).map_err(|_| "sw render height overflow".to_owned())?;
        if w_i <= 0 || h_i <= 0 {
            return Err("sw render dimensions must be positive".to_owned());
        }
        let mut stride: usize = (width as usize)
            .checked_mul(4)
            .ok_or_else(|| "sw render stride overflow".to_owned())?;
        let needed = stride
            .checked_mul(height as usize)
            .ok_or_else(|| "sw render buffer size overflow".to_owned())?;
        if buf.len() < needed {
            return Err("sw render buffer too small".to_owned());
        }
        let mut size: [c_int; 2] = [w_i, h_i];
        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_SIZE,
                data: size.as_mut_ptr().cast::<c_void>(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_FORMAT,
                data: fmt.as_ptr().cast_mut().cast::<c_void>(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_STRIDE,
                data: (&mut stride as *mut usize).cast::<c_void>(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_SW_POINTER,
                data: buf.as_mut_ptr().cast::<c_void>(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];
        // SAFETY: `buf` has at least `width * height * 4` bytes matching `stride` and `size`.
        let rc = unsafe { mpv_render_context_render(self.ptr.as_ptr(), params.as_mut_ptr()) };
        if rc < 0 {
            Err(format!("mpv_render_context_render: {}", error_string(rc)))
        } else {
            Ok(())
        }
    }
}

impl Drop for MpvSwRenderer {
    fn drop(&mut self) {
        // SAFETY: Clears update callback and frees the render context before `MpvInstance` drops.
        unsafe {
            mpv_render_context_set_update_callback(self.ptr.as_ptr(), None, std::ptr::null_mut());
            mpv_render_context_free(self.ptr.as_ptr());
        }
    }
}

pub struct MpvGlRenderer {
    ptr: NonNull<MpvRenderContext>,
}

// SAFETY: Used exclusively on the dedicated OpenGL render thread where the EGL context is current.
unsafe impl Send for MpvGlRenderer {}

impl MpvGlRenderer {
    pub fn set_update_callback(&self, cb: MpvRenderUpdateFn, ctx: *mut c_void) {
        // SAFETY: Valid render context; callback must not call any `mpv_*` API.
        unsafe {
            mpv_render_context_set_update_callback(self.ptr.as_ptr(), cb, ctx);
        }
    }

    pub fn update(&self) -> u64 {
        // SAFETY: Valid render context on render thread.
        unsafe { mpv_render_context_update(self.ptr.as_ptr()) }
    }

    pub fn render_fbo(&self, fbo: c_int, w: u32, h: u32, flip_y: bool) -> Result<(), String> {
        let mut fbo_param = MpvOpenGlFbo {
            fbo,
            w: c_int::try_from(w).unwrap_or(1920),
            h: c_int::try_from(h).unwrap_or(1080),
            internal_format: 0,
        };
        let mut flip: c_int = i32::from(flip_y);
        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_OPENGL_FBO,
                data: (&mut fbo_param as *mut MpvOpenGlFbo).cast::<c_void>(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_FLIP_Y,
                data: (&mut flip as *mut c_int).cast::<c_void>(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];
        // SAFETY: Valid OpenGL render context and FBO params on current EGL thread.
        let rc = unsafe { mpv_render_context_render(self.ptr.as_ptr(), params.as_mut_ptr()) };
        if rc < 0 {
            Err(format!("mpv_render_context_render(opengl): {}", error_string(rc)))
        } else {
            Ok(())
        }
    }
}

impl Drop for MpvGlRenderer {
    fn drop(&mut self) {
        // SAFETY: Clears update callback and frees the render context before `EglOffscreenContext` drops.
        unsafe {
            mpv_render_context_set_update_callback(self.ptr.as_ptr(), None, std::ptr::null_mut());
            mpv_render_context_free(self.ptr.as_ptr());
        }
    }
}
