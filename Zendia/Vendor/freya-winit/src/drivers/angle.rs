//! Windows ANGLE (Direct3D 11 + DirectComposition) OpenGL ES graphics driver.
//!
//! Uses the bundled `libEGL.dll` + `libGLESv2.dll` (Google ANGLE) with `EGL_DIRECT_COMPOSITION_ANGLE`
//! and `WS_EX_NOREDIRECTIONBITMAP` so per-pixel premultiplied alpha compositing over Windows 11
//! Acrylic/Mica works reliably on every GPU vendor (including AMD Radeon drivers where legacy WGL
//! `SwapBuffers` forces the window backbuffer opaque).

use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_void},
    sync::OnceLock,
    time::{Duration, Instant},
};

use freya_engine::prelude::{
    ColorType, DirectContext, Format, FramebufferInfo, Interface, Surface as SkiaSurface,
    SurfaceOrigin, backend_render_targets, direct_contexts, gpu::PurgeResourceOptions,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use winit::{
    dpi::PhysicalSize,
    event_loop::ActiveEventLoop,
    platform::windows::WindowAttributesExtWindows,
    window::{Window, WindowAttributes},
};

use crate::drivers::surface::wrap_render_target;

type EglDisplay = *mut c_void;
type EglConfig = *mut c_void;
type EglContext = *mut c_void;
type EglSurface = *mut c_void;
type EglNativeWindowType = *mut c_void;
type EglNativeDisplayType = *mut c_void;
type EglBoolean = c_uint;
type EglInt = c_int;
type EglEnum = c_uint;

const EGL_FALSE: EglBoolean = 0;
const EGL_TRUE: EglBoolean = 1;
const EGL_NONE: EglInt = 0x3038;
const EGL_ALPHA_SIZE: EglInt = 0x3021;
const EGL_BLUE_SIZE: EglInt = 0x3022;
const EGL_GREEN_SIZE: EglInt = 0x3023;
const EGL_RED_SIZE: EglInt = 0x3024;
const EGL_STENCIL_SIZE: EglInt = 0x3026;
const EGL_SURFACE_TYPE: EglInt = 0x3033;
const EGL_WINDOW_BIT: EglInt = 0x0004;
const EGL_RENDERABLE_TYPE: EglInt = 0x3040;
const EGL_OPENGL_ES2_BIT: EglInt = 0x0004;
const EGL_OPENGL_ES3_BIT: EglInt = 0x0040;
const EGL_OPENGL_ES_API: EglEnum = 0x30A0;
const EGL_CONTEXT_CLIENT_VERSION: EglInt = 0x3098;
const EGL_PLATFORM_ANGLE_ANGLE: EglEnum = 0x3202;
const EGL_PLATFORM_ANGLE_TYPE_ANGLE: EglInt = 0x3203;
const EGL_PLATFORM_ANGLE_TYPE_D3D11_ANGLE: EglInt = 0x3208;
const EGL_DIRECT_COMPOSITION_ANGLE: EglInt = 0x33A5;
const GL_RENDERER: c_uint = 0x1F01;

type EglGetProcAddressFn = unsafe extern "system" fn(*const c_char) -> *const c_void;
type EglGetDisplayFn = unsafe extern "system" fn(EglNativeDisplayType) -> EglDisplay;
type EglGetPlatformDisplayExtFn =
    unsafe extern "system" fn(EglEnum, *mut c_void, *const EglInt) -> EglDisplay;
type EglInitializeFn = unsafe extern "system" fn(EglDisplay, *mut EglInt, *mut EglInt) -> EglBoolean;
type EglChooseConfigFn = unsafe extern "system" fn(
    EglDisplay,
    *const EglInt,
    *mut EglConfig,
    EglInt,
    *mut EglInt,
) -> EglBoolean;
type EglBindApiFn = unsafe extern "system" fn(EglEnum) -> EglBoolean;
type EglCreateContextFn =
    unsafe extern "system" fn(EglDisplay, EglConfig, EglContext, *const EglInt) -> EglContext;
type EglCreateWindowSurfaceFn = unsafe extern "system" fn(
    EglDisplay,
    EglConfig,
    EglNativeWindowType,
    *const EglInt,
) -> EglSurface;
type EglMakeCurrentFn =
    unsafe extern "system" fn(EglDisplay, EglSurface, EglSurface, EglContext) -> EglBoolean;
type EglSwapBuffersFn = unsafe extern "system" fn(EglDisplay, EglSurface) -> EglBoolean;
type EglSwapIntervalFn = unsafe extern "system" fn(EglDisplay, EglInt) -> EglBoolean;
type EglDestroySurfaceFn = unsafe extern "system" fn(EglDisplay, EglSurface) -> EglBoolean;
type EglDestroyContextFn = unsafe extern "system" fn(EglDisplay, EglContext) -> EglBoolean;
type EglGetErrorFn = unsafe extern "system" fn() -> EglInt;
type GlGetStringFn = unsafe extern "system" fn(c_uint) -> *const c_char;

struct AngleLibrary {
    lib_egl: HMODULE,
    lib_gles: HMODULE,
    egl_get_proc_address: EglGetProcAddressFn,
    egl_get_display: EglGetDisplayFn,
    egl_get_platform_display_ext: Option<EglGetPlatformDisplayExtFn>,
    egl_initialize: EglInitializeFn,
    egl_choose_config: EglChooseConfigFn,
    egl_bind_api: EglBindApiFn,
    egl_create_context: EglCreateContextFn,
    egl_create_window_surface: EglCreateWindowSurfaceFn,
    egl_make_current: EglMakeCurrentFn,
    egl_swap_buffers: EglSwapBuffersFn,
    egl_swap_interval: EglSwapIntervalFn,
    egl_destroy_surface: EglDestroySurfaceFn,
    egl_destroy_context: EglDestroyContextFn,
    egl_get_error: EglGetErrorFn,
    gl_get_string: Option<GlGetStringFn>,
}

// SAFETY: Loaded Win32 DLL handles and resolved function pointers are process-global immutable addresses.
unsafe impl Send for AngleLibrary {}
unsafe impl Sync for AngleLibrary {}

impl AngleLibrary {
    fn load() -> Result<&'static Self, String> {
        static LIB: OnceLock<Result<AngleLibrary, String>> = OnceLock::new();
        LIB.get_or_init(|| unsafe {
            let egl_w: Vec<u16> = "libEGL.dll\0".encode_utf16().collect();
            let gles_w: Vec<u16> = "libGLESv2.dll\0".encode_utf16().collect();
            let lib_egl = LoadLibraryW(egl_w.as_ptr());
            if lib_egl.is_null() {
                return Err("could not load libEGL.dll".to_string());
            }
            let lib_gles = LoadLibraryW(gles_w.as_ptr());
            if lib_gles.is_null() {
                return Err("could not load libGLESv2.dll".to_string());
            }

            macro_rules! load_sym {
                ($mod:expr, $name:literal, $ty:ty) => {{
                    let sym = GetProcAddress($mod, concat!($name, "\0").as_ptr().cast());
                    match sym {
                        Some(f) => core::mem::transmute::<_, $ty>(f),
                        None => return Err(format!("missing symbol {}", $name)),
                    }
                }};
            }

            let egl_get_proc_address: EglGetProcAddressFn =
                load_sym!(lib_egl, "eglGetProcAddress", EglGetProcAddressFn);
            let egl_get_display: EglGetDisplayFn =
                load_sym!(lib_egl, "eglGetDisplay", EglGetDisplayFn);
            let egl_initialize: EglInitializeFn =
                load_sym!(lib_egl, "eglInitialize", EglInitializeFn);
            let egl_choose_config: EglChooseConfigFn =
                load_sym!(lib_egl, "eglChooseConfig", EglChooseConfigFn);
            let egl_bind_api: EglBindApiFn = load_sym!(lib_egl, "eglBindAPI", EglBindApiFn);
            let egl_create_context: EglCreateContextFn =
                load_sym!(lib_egl, "eglCreateContext", EglCreateContextFn);
            let egl_create_window_surface: EglCreateWindowSurfaceFn =
                load_sym!(lib_egl, "eglCreateWindowSurface", EglCreateWindowSurfaceFn);
            let egl_make_current: EglMakeCurrentFn =
                load_sym!(lib_egl, "eglMakeCurrent", EglMakeCurrentFn);
            let egl_swap_buffers: EglSwapBuffersFn =
                load_sym!(lib_egl, "eglSwapBuffers", EglSwapBuffersFn);
            let egl_swap_interval: EglSwapIntervalFn =
                load_sym!(lib_egl, "eglSwapInterval", EglSwapIntervalFn);
            let egl_destroy_surface: EglDestroySurfaceFn =
                load_sym!(lib_egl, "eglDestroySurface", EglDestroySurfaceFn);
            let egl_destroy_context: EglDestroyContextFn =
                load_sym!(lib_egl, "eglDestroyContext", EglDestroyContextFn);
            let egl_get_error: EglGetErrorFn = load_sym!(lib_egl, "eglGetError", EglGetErrorFn);

            let ext_ptr = egl_get_proc_address(c"eglGetPlatformDisplayEXT".as_ptr());
            let egl_get_platform_display_ext = if ext_ptr.is_null() {
                None
            } else {
                Some(core::mem::transmute::<*const c_void, EglGetPlatformDisplayExtFn>(ext_ptr))
            };

            let gl_get_string = GetProcAddress(lib_gles, c"glGetString".as_ptr().cast())
                .map(|f| core::mem::transmute::<_, GlGetStringFn>(f));

            Ok(AngleLibrary {
                lib_egl,
                lib_gles,
                egl_get_proc_address,
                egl_get_display,
                egl_get_platform_display_ext,
                egl_initialize,
                egl_choose_config,
                egl_bind_api,
                egl_create_context,
                egl_create_window_surface,
                egl_make_current,
                egl_swap_buffers,
                egl_swap_interval,
                egl_destroy_surface,
                egl_destroy_context,
                egl_get_error,
                gl_get_string,
            })
        })
        .as_ref()
        .map_err(Clone::clone)
    }

    fn resolve_gl(&self, name: &str) -> *const c_void {
        let Ok(c_name) = CString::new(name) else {
            return core::ptr::null();
        };
        // SAFETY: `self.lib_gles`, `self.lib_egl`, and `eglGetProcAddress` are valid for process lifetime.
        unsafe {
            if let Some(p) = GetProcAddress(self.lib_gles, c_name.as_ptr().cast()) {
                return p as *const c_void;
            }
            let p = (self.egl_get_proc_address)(c_name.as_ptr());
            if !p.is_null() {
                return p;
            }
            if let Some(p) = GetProcAddress(self.lib_egl, c_name.as_ptr().cast()) {
                return p as *const c_void;
            }
            core::ptr::null()
        }
    }
}

/// Hardware-accelerated Windows graphics driver backed by ANGLE Direct3D 11 + DirectComposition.
pub struct AngleDriver {
    lib: &'static AngleLibrary,
    display: EglDisplay,
    surface: EglSurface,
    context: EglContext,
    gr_context: DirectContext,
    fb_info: FramebufferInfo,
    skia_surface: SkiaSurface,
    gpu_name: Option<String>,
    vsync_enabled: bool,
    last_present: Option<Instant>,
}

impl Drop for AngleDriver {
    fn drop(&mut self) {
        // SAFETY: Context and surface belong to this driver; release Skia GPU resources before destroying EGL objects.
        unsafe {
            let _ = (self.lib.egl_make_current)(
                self.display,
                self.surface,
                self.surface,
                self.context,
            );
            self.gr_context.release_resources_and_abandon();
            let _ = (self.lib.egl_make_current)(
                self.display,
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                core::ptr::null_mut(),
            );
            let _ = (self.lib.egl_destroy_surface)(self.display, self.surface);
            let _ = (self.lib.egl_destroy_context)(self.display, self.context);
        }
    }
}

impl AngleDriver {
    pub fn resource_cache_usage(&self) -> (usize, usize) {
        let usage = self.gr_context.resource_cache_usage();
        (usage.resource_bytes, self.gr_context.resource_cache_limit())
    }

    pub fn gpu_name(&self) -> Option<&str> {
        self.gpu_name.as_deref()
    }

    pub fn new(
        event_loop: &ActiveEventLoop,
        window_attributes: WindowAttributes,
        gpu_resource_cache_limit: usize,
    ) -> Result<(Self, Window), Box<dyn std::error::Error>> {
        // Verify ANGLE is loadable before creating the no-redirection-bitmap window.
        let _ = AngleLibrary::load()?;
        let transparent = window_attributes.transparent;
        let undecorated = !window_attributes.decorations;
        let attrs = if transparent {
            let attrs = window_attributes.with_no_redirection_bitmap(true);
            // For undecorated transparent windows we extend the DWM frame across the full client area
            // (`DwmExtendFrameIntoClientArea(-1)` + `DWMWCP_ROUND`), which already provides the native
            // Windows 11 drop shadow. Disabling winit's legacy 1px `WM_NCCALCSIZE` shadow offset avoids
            // leaving a 1px non-client top strip that clashes with DWM Acrylic and caption layout.
            if undecorated {
                attrs.with_undecorated_shadow(false)
            } else {
                attrs
            }
        } else {
            window_attributes
        };
        let window = event_loop.create_window(attrs)?;
        let driver = Self::from_window(&window, gpu_resource_cache_limit, transparent)?;
        Ok((driver, window))
    }

    pub fn from_window(
        window: &Window,
        gpu_resource_cache_limit: usize,
        transparent: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let lib = AngleLibrary::load()?;
        let RawWindowHandle::Win32(win32) = window.window_handle()?.as_raw() else {
            return Err("missing Win32 window handle".into());
        };
        let hwnd = win32.hwnd.get() as EglNativeWindowType;

        // SAFETY: Calling loaded ANGLE EGL entry points with valid null-terminated attribute lists and HWND.
        unsafe {
            let d3d11_attrs: [EglInt; 3] = [
                EGL_PLATFORM_ANGLE_TYPE_ANGLE,
                EGL_PLATFORM_ANGLE_TYPE_D3D11_ANGLE,
                EGL_NONE,
            ];
            let display = lib
                .egl_get_platform_display_ext
                .map(|f| f(EGL_PLATFORM_ANGLE_ANGLE, core::ptr::null_mut(), d3d11_attrs.as_ptr()))
                .filter(|d| !d.is_null())
                .unwrap_or_else(|| (lib.egl_get_display)(core::ptr::null_mut()));
            if display.is_null() {
                return Err("eglGetPlatformDisplayEXT(D3D11) returned null".into());
            }

            let mut major = 0;
            let mut minor = 0;
            if (lib.egl_initialize)(display, &mut major, &mut minor) == EGL_FALSE {
                return Err(format!("eglInitialize failed: 0x{:x}", (lib.egl_get_error)()).into());
            }
            if (lib.egl_bind_api)(EGL_OPENGL_ES_API) == EGL_FALSE {
                return Err(format!("eglBindAPI(GLES) failed: 0x{:x}", (lib.egl_get_error)()).into());
            }

            let choose_cfg = |renderable_bit: EglInt| -> Option<EglConfig> {
                let attribs: [EglInt; 15] = [
                    EGL_SURFACE_TYPE,
                    EGL_WINDOW_BIT,
                    EGL_RENDERABLE_TYPE,
                    renderable_bit,
                    EGL_RED_SIZE,
                    8,
                    EGL_GREEN_SIZE,
                    8,
                    EGL_BLUE_SIZE,
                    8,
                    EGL_ALPHA_SIZE,
                    if transparent { 8 } else { 0 },
                    EGL_STENCIL_SIZE,
                    8,
                    EGL_NONE,
                ];
                let mut config: EglConfig = core::ptr::null_mut();
                let mut count: EglInt = 0;
                if (lib.egl_choose_config)(display, attribs.as_ptr(), &mut config, 1, &mut count)
                    != EGL_FALSE
                    && count > 0
                    && !config.is_null()
                {
                    Some(config)
                } else {
                    None
                }
            };

            let (config, gles_version) = match choose_cfg(EGL_OPENGL_ES3_BIT) {
                Some(cfg) => (cfg, 3),
                None => (
                    choose_cfg(EGL_OPENGL_ES2_BIT)
                        .ok_or("ANGLE eglChooseConfig returned no matching RGBA8 config")?,
                    2,
                ),
            };

            let surface_attrs_dcomp: [EglInt; 3] =
                [EGL_DIRECT_COMPOSITION_ANGLE, EGL_TRUE as EglInt, EGL_NONE];
            let surface_attrs_plain: [EglInt; 1] = [EGL_NONE];
            let surface_attrs = if transparent {
                surface_attrs_dcomp.as_ptr()
            } else {
                surface_attrs_plain.as_ptr()
            };
            let surface = (lib.egl_create_window_surface)(display, config, hwnd, surface_attrs);
            if surface.is_null() {
                return Err(format!(
                    "ANGLE eglCreateWindowSurface(DirectComposition={transparent}) failed: 0x{:x}",
                    (lib.egl_get_error)()
                )
                .into());
            }

            let ctx_attrs: [EglInt; 3] = [EGL_CONTEXT_CLIENT_VERSION, gles_version, EGL_NONE];
            let context =
                (lib.egl_create_context)(display, config, core::ptr::null_mut(), ctx_attrs.as_ptr());
            if context.is_null() {
                let err = (lib.egl_get_error)();
                let _ = (lib.egl_destroy_surface)(display, surface);
                return Err(format!("ANGLE eglCreateContext failed: 0x{err:x}").into());
            }

            if (lib.egl_make_current)(display, surface, surface, context) == EGL_FALSE {
                let err = (lib.egl_get_error)();
                let _ = (lib.egl_destroy_surface)(display, surface);
                let _ = (lib.egl_destroy_context)(display, context);
                return Err(format!("ANGLE eglMakeCurrent failed: 0x{err:x}").into());
            }
            let vsync_enabled = (lib.egl_swap_interval)(display, 1) != EGL_FALSE;

            let gpu_name = lib.gl_get_string.and_then(|get_str| {
                let ptr = get_str(GL_RENDERER);
                (!ptr.is_null()).then(|| CStr::from_ptr(ptr).to_string_lossy().into_owned())
            });

            let interface = Interface::new_load_with(|name| lib.resolve_gl(name))
                .ok_or("could not build Skia GLES interface for ANGLE")?;
            let mut gr_context = direct_contexts::make_gl(interface, None)
                .ok_or("could not build Skia Ganesh GLES DirectContext for ANGLE")?;
            gr_context.set_resource_cache_limit(gpu_resource_cache_limit);

            let size = window.inner_size();
            let fb_info = FramebufferInfo {
                fboid: 0,
                format: Format::RGBA8.into(),
                ..Default::default()
            };
            let render_target = backend_render_targets::make_gl(
                (size.width.max(1) as i32, size.height.max(1) as i32),
                0,
                8,
                fb_info,
            );
            let skia_surface = wrap_render_target(
                &mut gr_context,
                &render_target,
                SurfaceOrigin::BottomLeft,
                ColorType::RGBA8888,
            )
            .ok_or("could not wrap ANGLE framebuffer as Skia surface")?;

            Ok(AngleDriver {
                lib,
                display,
                surface,
                context,
                gr_context,
                fb_info,
                skia_surface,
                gpu_name,
                vsync_enabled,
                last_present: None,
            })
        }
    }

    pub fn present(&mut self, window: &Window, render: impl FnOnce(&mut SkiaSurface)) {
        // SAFETY: EGL display, surface, and context are owned by this driver and live until Drop.
        unsafe {
            let _ = (self.lib.egl_make_current)(
                self.display,
                self.surface,
                self.surface,
                self.context,
            );
        }
        render(&mut self.skia_surface);
        window.pre_present_notify();
        self.gr_context.flush_and_submit();
        // SAFETY: Present DirectComposition swapchain buffer.
        unsafe {
            if (self.lib.egl_swap_buffers)(self.display, self.surface) == EGL_FALSE {
                tracing::error!(
                    "ANGLE eglSwapBuffers failed: 0x{:x}",
                    (self.lib.egl_get_error)()
                );
            }
        }
        // Only pace manually if `eglSwapInterval(1)` failed; otherwise DirectComposition + DXGI
        // already paces presents to the monitor's native refresh rate (60/120/144/240+ Hz).
        if !self.vsync_enabled {
            crate::drivers::wait_for_display(window, &mut self.last_present);
        }
    }

    pub fn perform_deferred_cleanup(&mut self, not_used: Duration) {
        unsafe {
            let _ = (self.lib.egl_make_current)(
                self.display,
                self.surface,
                self.surface,
                self.context,
            );
        }
        self.gr_context.perform_deferred_cleanup(not_used, None);
    }

    pub fn purge_unlocked_resources(&mut self, scratch_only: bool) {
        unsafe {
            let _ = (self.lib.egl_make_current)(
                self.display,
                self.surface,
                self.surface,
                self.context,
            );
        }
        let opts = if scratch_only {
            PurgeResourceOptions::ScratchResourcesOnly
        } else {
            PurgeResourceOptions::AllResources
        };
        self.gr_context.purge_unlocked_resources(opts);
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        // SAFETY: Make context current before recreating Skia render target for the new size.
        unsafe {
            let _ = (self.lib.egl_make_current)(
                self.display,
                self.surface,
                self.surface,
                self.context,
            );
        }
        let render_target = backend_render_targets::make_gl(
            (size.width.max(1) as i32, size.height.max(1) as i32),
            0,
            8,
            self.fb_info,
        );
        self.skia_surface = wrap_render_target(
            &mut self.gr_context,
            &render_target,
            SurfaceOrigin::BottomLeft,
            ColorType::RGBA8888,
        )
        .expect("Could not resize ANGLE skia surface");
    }
}
