#![allow(non_camel_case_types, dead_code)]

use std::ffi::{CString, c_char, c_int, c_uint, c_void};

type EGLDisplay = *mut c_void;
type EGLConfig = *mut c_void;
type EGLContext = *mut c_void;
type EGLSurface = *mut c_void;
type EGLint = i32;
type EGLBoolean = u32;
type EGLenum = u32;

const EGL_TRUE: EGLBoolean = 1;
const EGL_NONE: EGLint = 0x3038;
const EGL_RED_SIZE: EGLint = 0x3024;
const EGL_GREEN_SIZE: EGLint = 0x3023;
const EGL_BLUE_SIZE: EGLint = 0x3022;
const EGL_ALPHA_SIZE: EGLint = 0x3021;
const EGL_SURFACE_TYPE: EGLint = 0x3033;
const EGL_PBUFFER_BIT: EGLint = 0x0001;
const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
const EGL_OPENGL_BIT: EGLint = 0x0008;
const EGL_OPENGL_API: EGLenum = 0x30A2;
const EGL_WIDTH: EGLint = 0x3057;
const EGL_HEIGHT: EGLint = 0x3056;
const EGL_PLATFORM_SURFACELESS_MESA: EGLenum = 0x31DD;

const GL_TEXTURE_2D: c_uint = 0x0DE1;
const GL_TEXTURE_MIN_FILTER: c_uint = 0x2801;
const GL_TEXTURE_MAG_FILTER: c_uint = 0x2800;
const GL_TEXTURE_WRAP_S: c_uint = 0x2802;
const GL_TEXTURE_WRAP_T: c_uint = 0x2803;
const GL_LINEAR: c_int = 0x2601;
const GL_CLAMP_TO_EDGE: c_int = 0x812F;
const GL_RGBA8: c_int = 0x8058;
const GL_RGBA: c_uint = 0x1908;
const GL_UNSIGNED_BYTE: c_uint = 0x1401;
const GL_PACK_ALIGNMENT: c_uint = 0x0D05;
const GL_FRAMEBUFFER: c_uint = 0x8D40;
const GL_READ_FRAMEBUFFER: c_uint = 0x8CA8;
const GL_COLOR_ATTACHMENT0: c_uint = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: c_uint = 0x8CD5;
const GL_PIXEL_PACK_BUFFER: c_uint = 0x88EB;
const GL_STREAM_READ: c_uint = 0x88E1;
const GL_MAP_READ_BIT: c_uint = 0x0001;
const GL_COLOR_BUFFER_BIT: c_uint = 0x0000_4000;

type GlGenFramebuffersFn = unsafe extern "C" fn(n: c_int, framebuffers: *mut c_uint);
type GlDeleteFramebuffersFn = unsafe extern "C" fn(n: c_int, framebuffers: *const c_uint);
type GlBindFramebufferFn = unsafe extern "C" fn(target: c_uint, framebuffer: c_uint);
type GlFramebufferTexture2DFn = unsafe extern "C" fn(
    target: c_uint,
    attachment: c_uint,
    textarget: c_uint,
    texture: c_uint,
    level: c_int,
);
type GlCheckFramebufferStatusFn = unsafe extern "C" fn(target: c_uint) -> c_uint;
type GlGenBuffersFn = unsafe extern "C" fn(n: c_int, buffers: *mut c_uint);
type GlDeleteBuffersFn = unsafe extern "C" fn(n: c_int, buffers: *const c_uint);
type GlBindBufferFn = unsafe extern "C" fn(target: c_uint, buffer: c_uint);
type GlBufferDataFn =
    unsafe extern "C" fn(target: c_uint, size: isize, data: *const c_void, usage: c_uint);
type GlMapBufferRangeFn = unsafe extern "C" fn(
    target: c_uint,
    offset: isize,
    length: isize,
    access: c_uint,
) -> *mut c_void;
type GlUnmapBufferFn = unsafe extern "C" fn(target: c_uint) -> u8;

unsafe extern "C" {
    fn eglGetDisplay(display_id: *mut c_void) -> EGLDisplay;
    fn eglGetPlatformDisplay(
        platform: EGLenum,
        native_display: *mut c_void,
        attrib_list: *const isize,
    ) -> EGLDisplay;
    fn eglInitialize(dpy: EGLDisplay, major: *mut EGLint, minor: *mut EGLint) -> EGLBoolean;
    fn eglTerminate(dpy: EGLDisplay) -> EGLBoolean;
    fn eglBindAPI(api: EGLenum) -> EGLBoolean;
    fn eglChooseConfig(
        dpy: EGLDisplay,
        attrib_list: *const EGLint,
        configs: *mut EGLConfig,
        config_size: EGLint,
        num_config: *mut EGLint,
    ) -> EGLBoolean;
    fn eglCreatePbufferSurface(
        dpy: EGLDisplay,
        config: EGLConfig,
        attrib_list: *const EGLint,
    ) -> EGLSurface;
    fn eglDestroySurface(dpy: EGLDisplay, surface: EGLSurface) -> EGLBoolean;
    fn eglCreateContext(
        dpy: EGLDisplay,
        config: EGLConfig,
        share_context: EGLContext,
        attrib_list: *const EGLint,
    ) -> EGLContext;
    fn eglDestroyContext(dpy: EGLDisplay, ctx: EGLContext) -> EGLBoolean;
    fn eglMakeCurrent(
        dpy: EGLDisplay,
        draw: EGLSurface,
        read: EGLSurface,
        ctx: EGLContext,
    ) -> EGLBoolean;
    fn eglGetProcAddress(procname: *const c_char) -> *mut c_void;
    fn eglGetError() -> EGLint;

    fn glGenTextures(n: c_int, textures: *mut c_uint);
    fn glDeleteTextures(n: c_int, textures: *const c_uint);
    fn glBindTexture(target: c_uint, texture: c_uint);
    fn glTexParameteri(target: c_uint, pname: c_uint, param: c_int);
    fn glTexImage2D(
        target: c_uint,
        level: c_int,
        internalformat: c_int,
        width: c_int,
        height: c_int,
        border: c_int,
        format: c_uint,
        type_: c_uint,
        pixels: *const c_void,
    );
    fn glPixelStorei(pname: c_uint, param: c_int);
    fn glColorMask(red: u8, green: u8, blue: u8, alpha: u8);
    fn glClearColor(red: f32, green: f32, blue: f32, alpha: f32);
    fn glClear(mask: c_uint);
    fn glReadPixels(
        x: c_int,
        y: c_int,
        width: c_int,
        height: c_int,
        format: c_uint,
        type_: c_uint,
        pixels: *mut c_void,
    );
}

/// Callback passed to `mpv_render_context_create` (`MPV_RENDER_PARAM_OPENGL_INIT_PARAMS`).
pub unsafe extern "C" fn egl_get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: Caller passes a valid NUL-terminated OpenGL symbol name.
    unsafe { eglGetProcAddress(name) }
}

unsafe fn load_gl_fn<T: Copy>(name: &str) -> Result<T, String> {
    let c_name = CString::new(name).map_err(|e| e.to_string())?;
    // SAFETY: `c_name` is NUL-terminated and an EGL context is current.
    let ptr = unsafe { eglGetProcAddress(c_name.as_ptr()) };
    if ptr.is_null() {
        return Err(format!("eglGetProcAddress({name}) returned null"));
    }
    // SAFETY: Caller specifies the exact C function pointer signature matching `name`.
    Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&ptr) })
}

struct GlFboProcs {
    gen_framebuffers: GlGenFramebuffersFn,
    delete_framebuffers: GlDeleteFramebuffersFn,
    bind_framebuffer: GlBindFramebufferFn,
    framebuffer_texture_2d: GlFramebufferTexture2DFn,
    check_framebuffer_status: GlCheckFramebufferStatusFn,
}

struct GlPboProcs {
    gen_buffers: GlGenBuffersFn,
    delete_buffers: GlDeleteBuffersFn,
    bind_buffer: GlBindBufferFn,
    buffer_data: GlBufferDataFn,
    map_buffer_range: GlMapBufferRangeFn,
    unmap_buffer: GlUnmapBufferFn,
}

impl GlPboProcs {
    fn try_load() -> Option<Self> {
        // SAFETY: Exact OpenGL 3.0+ PBO function signatures.
        unsafe {
            Some(Self {
                gen_buffers: load_gl_fn("glGenBuffers").ok()?,
                delete_buffers: load_gl_fn("glDeleteBuffers").ok()?,
                bind_buffer: load_gl_fn("glBindBuffer").ok()?,
                buffer_data: load_gl_fn("glBufferData").ok()?,
                map_buffer_range: load_gl_fn("glMapBufferRange").ok()?,
                unmap_buffer: load_gl_fn("glUnmapBuffer").ok()?,
            })
        }
    }
}

impl GlFboProcs {
    fn load() -> Result<Self, String> {
        // SAFETY: Exact OpenGL 3.0+ FBO function signatures.
        unsafe {
            Ok(Self {
                gen_framebuffers: load_gl_fn("glGenFramebuffers")?,
                delete_framebuffers: load_gl_fn("glDeleteFramebuffers")?,
                bind_framebuffer: load_gl_fn("glBindFramebuffer")?,
                framebuffer_texture_2d: load_gl_fn("glFramebufferTexture2D")?,
                check_framebuffer_status: load_gl_fn("glCheckFramebufferStatus")?,
            })
        }
    }
}

/// Headless offscreen EGL + OpenGL FBO context for GPU `libmpv` rendering (Anime4K GLSL shaders).
pub struct EglOffscreenContext {
    display: EGLDisplay,
    surface: EGLSurface,
    context: EGLContext,
    procs: GlFboProcs,
    pbo_procs: Option<GlPboProcs>,
    pbos: [c_uint; 2],
    pbo_idx: usize,
    pbo_primed: bool,
    pbo_bytes: usize,
    fbo: c_uint,
    tex: c_uint,
    width: u32,
    height: u32,
}

impl EglOffscreenContext {
    pub fn new() -> Result<Self, String> {
        // SAFETY: Standard EGL initialization sequence on a dedicated render thread.
        unsafe {
            let mut display = eglGetPlatformDisplay(
                EGL_PLATFORM_SURFACELESS_MESA,
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            if display.is_null() {
                display = eglGetDisplay(std::ptr::null_mut());
            }
            if display.is_null() {
                return Err(format!("eglGetDisplay failed (err=0x{:x})", eglGetError()));
            }

            let mut major = 0;
            let mut minor = 0;
            if eglInitialize(display, &mut major, &mut minor) != EGL_TRUE {
                return Err(format!("eglInitialize failed (err=0x{:x})", eglGetError()));
            }

            if eglBindAPI(EGL_OPENGL_API) != EGL_TRUE {
                let err = eglGetError();
                eglTerminate(display);
                return Err(format!("eglBindAPI(OPENGL) failed (err=0x{err:x})"));
            }

            let surfaceless_attribs = [
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_BIT,
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                EGL_ALPHA_SIZE,
                8,
                EGL_NONE,
            ];
            let pbuffer_attribs = [
                EGL_SURFACE_TYPE,
                EGL_PBUFFER_BIT,
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_BIT,
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                EGL_ALPHA_SIZE,
                8,
                EGL_NONE,
            ];

            let mut config: EGLConfig = std::ptr::null_mut();
            let mut num_cfg = 0;
            let mut surface: EGLSurface = std::ptr::null_mut();

            let mut ok = eglChooseConfig(
                display,
                surfaceless_attribs.as_ptr(),
                &mut config,
                1,
                &mut num_cfg,
            ) == EGL_TRUE
                && num_cfg > 0;

            if !ok {
                ok = eglChooseConfig(
                    display,
                    pbuffer_attribs.as_ptr(),
                    &mut config,
                    1,
                    &mut num_cfg,
                ) == EGL_TRUE
                    && num_cfg > 0;
                if ok {
                    let pb_size = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
                    surface = eglCreatePbufferSurface(display, config, pb_size.as_ptr());
                }
            }

            if !ok || config.is_null() {
                let err = eglGetError();
                eglTerminate(display);
                return Err(format!("eglChooseConfig(OPENGL) failed (err=0x{err:x})"));
            }

            let ctx_attribs = [EGL_NONE];
            let context =
                eglCreateContext(display, config, std::ptr::null_mut(), ctx_attribs.as_ptr());
            if context.is_null() {
                let err = eglGetError();
                if !surface.is_null() {
                    eglDestroySurface(display, surface);
                }
                eglTerminate(display);
                return Err(format!("eglCreateContext(OPENGL) failed (err=0x{err:x})"));
            }

            if eglMakeCurrent(display, surface, surface, context) != EGL_TRUE {
                let err = eglGetError();
                eglDestroyContext(display, context);
                if !surface.is_null() {
                    eglDestroySurface(display, surface);
                }
                eglTerminate(display);
                return Err(format!("eglMakeCurrent failed (err=0x{err:x})"));
            }

            let procs = match GlFboProcs::load() {
                Ok(p) => p,
                Err(err) => {
                    eglMakeCurrent(
                        display,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    );
                    eglDestroyContext(display, context);
                    if !surface.is_null() {
                        eglDestroySurface(display, surface);
                    }
                    eglTerminate(display);
                    return Err(err);
                }
            };

            let pbo_procs = GlPboProcs::try_load();
            Ok(Self {
                display,
                surface,
                context,
                procs,
                pbo_procs,
                pbos: [0, 0],
                pbo_idx: 0,
                pbo_primed: false,
                pbo_bytes: 0,
                fbo: 0,
                tex: 0,
                width: 0,
                height: 0,
            })
        }
    }

    pub fn ensure_fbo(&mut self, w: u32, h: u32) -> Result<c_int, String> {
        if self.fbo != 0 && self.width == w && self.height == h {
            return Ok(c_int::try_from(self.fbo).unwrap_or(0));
        }

        // SAFETY: Current EGL context is active on this thread.
        unsafe {
            if self.fbo == 0 {
                (self.procs.gen_framebuffers)(1, &mut self.fbo);
            }
            if self.tex == 0 {
                glGenTextures(1, &mut self.tex);
            }

            glBindTexture(GL_TEXTURE_2D, self.tex);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            let w_i = c_int::try_from(w).map_err(|_| "FBO width overflow".to_owned())?;
            let h_i = c_int::try_from(h).map_err(|_| "FBO height overflow".to_owned())?;
            if w_i <= 0 || h_i <= 0 {
                return Err("FBO dimensions must be positive".to_owned());
            }
            glTexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGBA8,
                w_i,
                h_i,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                std::ptr::null(),
            );
            glBindTexture(GL_TEXTURE_2D, 0);

            (self.procs.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo);
            (self.procs.framebuffer_texture_2d)(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                self.tex,
                0,
            );
            let status = (self.procs.check_framebuffer_status)(GL_FRAMEBUFFER);
            (self.procs.bind_framebuffer)(GL_FRAMEBUFFER, 0);

            if status != GL_FRAMEBUFFER_COMPLETE {
                return Err(format!("incomplete GL framebuffer: 0x{status:x}"));
            }
        }

        self.width = w;
        self.height = h;
        c_int::try_from(self.fbo).map_err(|_| "FBO handle overflow".to_owned())
    }

    pub fn readback_rgba(&mut self, w: u32, h: u32, buf: &mut [u8]) {
        let Ok(w_i) = c_int::try_from(w) else {
            return;
        };
        let Ok(h_i) = c_int::try_from(h) else {
            return;
        };
        if w_i <= 0 || h_i <= 0 || self.fbo == 0 {
            return;
        }
        let Some(needed) = (w as usize)
            .checked_mul(h as usize)
            .and_then(|px| px.checked_mul(4))
        else {
            return;
        };
        if buf.len() < needed {
            return;
        }
        // SAFETY: `buf` is at least `w * h * 4` bytes and `self.fbo` is complete.
        unsafe {
            // Force alpha = 1.0 on GPU to eliminate the per-frame CPU loop over millions of pixels.
            (self.procs.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo);
            glColorMask(0, 0, 0, 1);
            glClearColor(0.0, 0.0, 0.0, 1.0);
            glClear(GL_COLOR_BUFFER_BIT);
            glColorMask(1, 1, 1, 1);

            (self.procs.bind_framebuffer)(GL_READ_FRAMEBUFFER, self.fbo);
            glPixelStorei(GL_PACK_ALIGNMENT, 4);

            if let Some(ref pbo) = self.pbo_procs {
                if self.pbos[0] == 0 {
                    (pbo.gen_buffers)(2, self.pbos.as_mut_ptr());
                }
                if self.pbo_bytes != needed {
                    for &id in &self.pbos {
                        (pbo.bind_buffer)(GL_PIXEL_PACK_BUFFER, id);
                        (pbo.buffer_data)(
                            GL_PIXEL_PACK_BUFFER,
                            needed as isize,
                            std::ptr::null(),
                            GL_STREAM_READ,
                        );
                    }
                    self.pbo_bytes = needed;
                    self.pbo_primed = false;
                }

                let write_idx = self.pbo_idx;
                (pbo.bind_buffer)(GL_PIXEL_PACK_BUFFER, self.pbos[write_idx]);
                glReadPixels(
                    0,
                    0,
                    w_i,
                    h_i,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    std::ptr::null_mut(),
                );

                let read_idx = if self.pbo_primed {
                    write_idx ^ 1
                } else {
                    write_idx
                };
                (pbo.bind_buffer)(GL_PIXEL_PACK_BUFFER, self.pbos[read_idx]);
                let mapped = (pbo.map_buffer_range)(
                    GL_PIXEL_PACK_BUFFER,
                    0,
                    needed as isize,
                    GL_MAP_READ_BIT,
                );
                if !mapped.is_null() {
                    std::ptr::copy_nonoverlapping(
                        mapped.cast::<u8>(),
                        buf.as_mut_ptr(),
                        needed,
                    );
                    let _ = (pbo.unmap_buffer)(GL_PIXEL_PACK_BUFFER);
                } else {
                    // Driver refused map; unbind and fall back synchronously for this frame.
                    (pbo.bind_buffer)(GL_PIXEL_PACK_BUFFER, 0);
                    glReadPixels(
                        0,
                        0,
                        w_i,
                        h_i,
                        GL_RGBA,
                        GL_UNSIGNED_BYTE,
                        buf.as_mut_ptr().cast::<c_void>(),
                    );
                }
                (pbo.bind_buffer)(GL_PIXEL_PACK_BUFFER, 0);
                self.pbo_primed = true;
                self.pbo_idx = write_idx ^ 1;
            } else {
                glReadPixels(
                    0,
                    0,
                    w_i,
                    h_i,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    buf.as_mut_ptr().cast::<c_void>(),
                );
            }

            (self.procs.bind_framebuffer)(GL_FRAMEBUFFER, 0);
        }
    }
}

impl Drop for EglOffscreenContext {
    fn drop(&mut self) {
        // SAFETY: Runs on the render thread after `MpvGlRenderer` has been dropped.
        unsafe {
            if let Some(ref pbo) = self.pbo_procs {
                if self.pbos[0] != 0 {
                    (pbo.delete_buffers)(2, self.pbos.as_ptr());
                }
            }
            if self.fbo != 0 {
                (self.procs.delete_framebuffers)(1, &self.fbo);
            }
            if self.tex != 0 {
                glDeleteTextures(1, &self.tex);
            }
            eglMakeCurrent(
                self.display,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            eglDestroyContext(self.display, self.context);
            if !self.surface.is_null() {
                eglDestroySurface(self.display, self.surface);
            }
            eglTerminate(self.display);
        }
    }
}
