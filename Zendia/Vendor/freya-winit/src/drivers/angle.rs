//! Windows ANGLE (Direct3D 11 + DirectComposition) OpenGL ES graphics driver.
//!
//! Uses the bundled `libEGL.dll` + `libGLESv2.dll` (Google ANGLE) with `EGL_DIRECT_COMPOSITION_ANGLE`
//! and `WS_EX_NOREDIRECTIONBITMAP` so per-pixel premultiplied alpha compositing over Windows 11
//! Acrylic/Mica works reliably on every GPU vendor (including AMD Radeon drivers where legacy WGL
//! `SwapBuffers` forces the window backbuffer opaque).
//!
//! Also supports zero-copy cross-process Direct3D 12 -> ANGLE Direct3D 11 texture import via
//! `ID3D11Device1::OpenSharedResource1` + `EGL_D3D11_TEXTURE_ANGLE` + `glEGLImageTargetTexture2DOES`
//! so `ladybird-gpu` frames render directly from VRAM without GPU->CPU readback or CPU->GPU upload.

use std::{
    any::Any,
    cell::{Cell, RefCell},
    ffi::{CStr, CString, c_char, c_int, c_uint, c_void},
    mem::ManuallyDrop,
    rc::{Rc, Weak},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use freya_engine::prelude::{
    AlphaType, Budgeted, ColorType, DirectContext, Format, FramebufferInfo, IPoint, ISize, Image as SkImage, ImageInfo,
    Interface, Surface as SkiaSurface, SurfaceOrigin, backend_render_targets, direct_contexts, gpu,
    gpu::PurgeResourceOptions, render_target,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use winit::{
    dpi::PhysicalSize,
    event_loop::ActiveEventLoop,
    platform::windows::WindowAttributesExtWindows,
    window::{Window, WindowAttributes},
};

use crate::drivers::{DriverError, shader_cache, skia_shaders, surface::wrap_render_target};

type EglDisplay = *mut c_void;
type EglConfig = *mut c_void;
type EglContext = *mut c_void;
type EglSurface = *mut c_void;
type EglImage = *mut c_void;
type EglDevice = *mut c_void;
type EglNativeWindowType = *mut c_void;
type EglNativeDisplayType = *mut c_void;
type EglBoolean = c_uint;
type EglInt = c_int;
type EglEnum = c_uint;
type EglAttrib = isize;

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
const EGL_CONTEXT_LOST: EglInt = 0x300E;
const EGL_CORE_NATIVE_ENGINE: EglInt = 0x305B;
const EGL_DIRECT_COMPOSITION_ANGLE: EglInt = 0x33A5;
const EGL_DEVICE_EXT: EglInt = 0x322C;
const EGL_D3D11_DEVICE_ANGLE: EglInt = 0x33A1;
const EGL_D3D11_TEXTURE_ANGLE: EglEnum = 0x3484;

const GL_VENDOR: c_uint = 0x1F00;
const GL_RENDERER: c_uint = 0x1F01;
const GL_VERSION: c_uint = 0x1F02;
const GL_TEXTURE_2D: c_uint = 0x0DE1;
const GL_TEXTURE_MAG_FILTER: c_uint = 0x2800;
const GL_TEXTURE_MIN_FILTER: c_uint = 0x2801;
const GL_TEXTURE_WRAP_S: c_uint = 0x2802;
const GL_TEXTURE_WRAP_T: c_uint = 0x2803;
const GL_LINEAR: c_int = 0x2601;
const GL_CLAMP_TO_EDGE: c_int = 0x812F;

#[repr(C)]
#[derive(Clone, Copy)]
struct ComGuid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

// Verified against Windows SDK `d3d11_1.h` / `d3d11.h` (`windows` 0.62.2 WinMD metadata).
const IID_ID3D11_DEVICE1: ComGuid = ComGuid {
    data1: 0xa04b_fb29,
    data2: 0x08ef,
    data3: 0x43d6,
    data4: [0xa4, 0x9c, 0xa9, 0xbd, 0xbd, 0xcb, 0xe6, 0x86],
};
const IID_ID3D11_TEXTURE2D: ComGuid = ComGuid {
    data1: 0x6f15_aaf2,
    data2: 0xd208,
    data3: 0x4e89,
    data4: [0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c],
};

// `IUnknown` (slots 0..2) + `ID3D11Device` (40 methods, slots 3..42) +
// `ID3D11Device1` (`GetImmediateContext1`..`CreateDeviceContextState` = slots 43..47, `OpenSharedResource1` = slot 48).
const COM_SLOT_QUERY_INTERFACE: usize = 0;
const COM_SLOT_RELEASE: usize = 2;
const ID3D11_DEVICE_SLOT_GET_DEVICE_REMOVED_REASON: usize = 39;
const ID3D11_DEVICE1_SLOT_OPEN_SHARED_RESOURCE1: usize = 48;

unsafe fn com_query_interface(obj: *mut c_void, iid: &ComGuid) -> Option<*mut c_void> {
    if obj.is_null() {
        return None;
    }
    let vtbl = unsafe { *(obj as *const *const *const c_void) };
    let qi: unsafe extern "system" fn(*mut c_void, *const ComGuid, *mut *mut c_void) -> i32 =
        unsafe { core::mem::transmute(*vtbl.add(COM_SLOT_QUERY_INTERFACE)) };
    let mut out: *mut c_void = core::ptr::null_mut();
    let hr = unsafe { qi(obj, iid, &mut out) };
    (hr >= 0 && !out.is_null()).then_some(out)
}

unsafe fn com_release(obj: *mut c_void) {
    if obj.is_null() {
        return;
    }
    let vtbl = unsafe { *(obj as *const *const *const c_void) };
    let release: unsafe extern "system" fn(*mut c_void) -> u32 =
        unsafe { core::mem::transmute(*vtbl.add(COM_SLOT_RELEASE)) };
    let _ = unsafe { release(obj) };
}

unsafe fn d3d11_device1_open_shared_resource1(
    device1: *mut c_void,
    nt_handle: *mut c_void,
    iid: &ComGuid,
) -> Result<*mut c_void, i32> {
    let vtbl = unsafe { *(device1 as *const *const *const c_void) };
    let open: unsafe extern "system" fn(*mut c_void, *mut c_void, *const ComGuid, *mut *mut c_void) -> i32 =
        unsafe { core::mem::transmute(*vtbl.add(ID3D11_DEVICE1_SLOT_OPEN_SHARED_RESOURCE1)) };
    let mut out: *mut c_void = core::ptr::null_mut();
    let hr = unsafe { open(device1, nt_handle, iid, &mut out) };
    if hr >= 0 && !out.is_null() { Ok(out) } else { Err(hr) }
}

/// Why Direct3D took the device away, or a success code while it is there.
unsafe fn d3d11_device_removed_reason(device: *mut c_void) -> i32 {
    let vtbl = unsafe { *(device as *const *const *const c_void) };
    let reason: unsafe extern "system" fn(*mut c_void) -> i32 =
        unsafe { core::mem::transmute(*vtbl.add(ID3D11_DEVICE_SLOT_GET_DEVICE_REMOVED_REASON)) };
    unsafe { reason(device) }
}

type EglGetProcAddressFn = unsafe extern "system" fn(*const c_char) -> *const c_void;
type EglGetDisplayFn = unsafe extern "system" fn(EglNativeDisplayType) -> EglDisplay;
type EglGetPlatformDisplayExtFn = unsafe extern "system" fn(EglEnum, *mut c_void, *const EglInt) -> EglDisplay;
type EglInitializeFn = unsafe extern "system" fn(EglDisplay, *mut EglInt, *mut EglInt) -> EglBoolean;
type EglTerminateFn = unsafe extern "system" fn(EglDisplay) -> EglBoolean;
type EglWaitNativeFn = unsafe extern "system" fn(EglInt) -> EglBoolean;
type EglChooseConfigFn =
    unsafe extern "system" fn(EglDisplay, *const EglInt, *mut EglConfig, EglInt, *mut EglInt) -> EglBoolean;
type EglBindApiFn = unsafe extern "system" fn(EglEnum) -> EglBoolean;
type EglCreateContextFn = unsafe extern "system" fn(EglDisplay, EglConfig, EglContext, *const EglInt) -> EglContext;
type EglCreateWindowSurfaceFn =
    unsafe extern "system" fn(EglDisplay, EglConfig, EglNativeWindowType, *const EglInt) -> EglSurface;
type EglMakeCurrentFn = unsafe extern "system" fn(EglDisplay, EglSurface, EglSurface, EglContext) -> EglBoolean;
type EglSwapBuffersFn = unsafe extern "system" fn(EglDisplay, EglSurface) -> EglBoolean;
type EglSwapIntervalFn = unsafe extern "system" fn(EglDisplay, EglInt) -> EglBoolean;
type EglDestroySurfaceFn = unsafe extern "system" fn(EglDisplay, EglSurface) -> EglBoolean;
type EglDestroyContextFn = unsafe extern "system" fn(EglDisplay, EglContext) -> EglBoolean;
type EglGetErrorFn = unsafe extern "system" fn() -> EglInt;
type EglQueryDisplayAttribExtFn = unsafe extern "system" fn(EglDisplay, EglInt, *mut EglAttrib) -> EglBoolean;
type EglQueryDeviceAttribExtFn = unsafe extern "system" fn(EglDevice, EglInt, *mut EglAttrib) -> EglBoolean;
type EglCreateImageFn =
    unsafe extern "system" fn(EglDisplay, EglContext, EglEnum, *mut c_void, *const EglAttrib) -> EglImage;
type EglDestroyImageFn = unsafe extern "system" fn(EglDisplay, EglImage) -> EglBoolean;
type EglSetBlobFn = unsafe extern "C" fn(*const c_void, isize, *const c_void, isize);
type EglGetBlobFn = unsafe extern "C" fn(*const c_void, isize, *mut c_void, isize) -> isize;
type EglSetBlobCacheFuncsAndroidFn = unsafe extern "system" fn(EglDisplay, EglSetBlobFn, EglGetBlobFn);
type GlGetStringFn = unsafe extern "system" fn(c_uint) -> *const c_char;
type GlGenTexturesFn = unsafe extern "system" fn(c_int, *mut c_uint);
type GlBindTextureFn = unsafe extern "system" fn(c_uint, c_uint);
type GlTexParameteriFn = unsafe extern "system" fn(c_uint, c_uint, c_int);
type GlDeleteTexturesFn = unsafe extern "system" fn(c_int, *const c_uint);
type GlEglImageTargetTexture2DOesFn = unsafe extern "system" fn(c_uint, EglImage);

struct AngleLibrary {
    lib_egl: HMODULE,
    lib_gles: HMODULE,
    egl_get_proc_address: EglGetProcAddressFn,
    egl_get_display: EglGetDisplayFn,
    egl_get_platform_display_ext: Option<EglGetPlatformDisplayExtFn>,
    egl_initialize: EglInitializeFn,
    egl_terminate: EglTerminateFn,
    egl_wait_native: EglWaitNativeFn,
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
    egl_query_display_attrib_ext: Option<EglQueryDisplayAttribExtFn>,
    egl_query_device_attrib_ext: Option<EglQueryDeviceAttribExtFn>,
    egl_create_image: Option<EglCreateImageFn>,
    egl_destroy_image: Option<EglDestroyImageFn>,
    egl_set_blob_cache_funcs_android: Option<EglSetBlobCacheFuncsAndroidFn>,
    gl_get_string: Option<GlGetStringFn>,
    gl_gen_textures: Option<GlGenTexturesFn>,
    gl_bind_texture: Option<GlBindTextureFn>,
    gl_tex_parameteri: Option<GlTexParameteriFn>,
    gl_delete_textures: Option<GlDeleteTexturesFn>,
    gl_egl_image_target_texture_2d: Option<GlEglImageTargetTexture2DOesFn>,
}

// SAFETY: Loaded Win32 DLL handles and resolved function pointers are process-global immutable addresses.
unsafe impl Send for AngleLibrary {}
unsafe impl Sync for AngleLibrary {}

impl AngleLibrary {
    fn load() -> Result<&'static Self, String> {
        static LIB: OnceLock<Result<AngleLibrary, String>> = OnceLock::new();
        LIB.get_or_init(|| unsafe {
            let load_bundled_dll = |file_name: &str| -> HMODULE {
                use std::os::windows::ffi::OsStrExt;
                if let Ok(exe) = std::env::current_exe()
                    && let Some(dir) = exe.parent()
                {
                    let full = dir.join(file_name);
                    let wide: Vec<u16> = full.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
                    let handle = LoadLibraryExW(
                        wide.as_ptr(),
                        core::ptr::null_mut(),
                        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                    );
                    if !handle.is_null() {
                        return handle;
                    }
                }
                let wide: Vec<u16> = file_name.encode_utf16().chain(std::iter::once(0)).collect();
                LoadLibraryExW(
                    wide.as_ptr(),
                    core::ptr::null_mut(),
                    LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            };
            let lib_egl = load_bundled_dll("libEGL.dll");
            if lib_egl.is_null() {
                return Err("could not load libEGL.dll".to_string());
            }
            let lib_gles = load_bundled_dll("libGLESv2.dll");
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
            let egl_get_display: EglGetDisplayFn = load_sym!(lib_egl, "eglGetDisplay", EglGetDisplayFn);
            let egl_initialize: EglInitializeFn = load_sym!(lib_egl, "eglInitialize", EglInitializeFn);
            let egl_terminate: EglTerminateFn = load_sym!(lib_egl, "eglTerminate", EglTerminateFn);
            let egl_wait_native: EglWaitNativeFn = load_sym!(lib_egl, "eglWaitNative", EglWaitNativeFn);
            let egl_choose_config: EglChooseConfigFn = load_sym!(lib_egl, "eglChooseConfig", EglChooseConfigFn);
            let egl_bind_api: EglBindApiFn = load_sym!(lib_egl, "eglBindAPI", EglBindApiFn);
            let egl_create_context: EglCreateContextFn = load_sym!(lib_egl, "eglCreateContext", EglCreateContextFn);
            let egl_create_window_surface: EglCreateWindowSurfaceFn =
                load_sym!(lib_egl, "eglCreateWindowSurface", EglCreateWindowSurfaceFn);
            let egl_make_current: EglMakeCurrentFn = load_sym!(lib_egl, "eglMakeCurrent", EglMakeCurrentFn);
            let egl_swap_buffers: EglSwapBuffersFn = load_sym!(lib_egl, "eglSwapBuffers", EglSwapBuffersFn);
            let egl_swap_interval: EglSwapIntervalFn = load_sym!(lib_egl, "eglSwapInterval", EglSwapIntervalFn);
            let egl_destroy_surface: EglDestroySurfaceFn = load_sym!(lib_egl, "eglDestroySurface", EglDestroySurfaceFn);
            let egl_destroy_context: EglDestroyContextFn = load_sym!(lib_egl, "eglDestroyContext", EglDestroyContextFn);
            let egl_get_error: EglGetErrorFn = load_sym!(lib_egl, "eglGetError", EglGetErrorFn);

            let resolve_egl = |name: &CStr| -> *const c_void {
                let p = egl_get_proc_address(name.as_ptr());
                if !p.is_null() {
                    return p;
                }
                GetProcAddress(lib_egl, name.as_ptr().cast())
                    .map(|f| f as *const c_void)
                    .unwrap_or(core::ptr::null())
            };
            let resolve_gles = |name: &CStr| -> *const c_void {
                if let Some(f) = GetProcAddress(lib_gles, name.as_ptr().cast()) {
                    return f as *const c_void;
                }
                egl_get_proc_address(name.as_ptr())
            };

            let opt_fn = |ptr: *const c_void| (!ptr.is_null()).then_some(ptr);
            let egl_get_platform_display_ext = opt_fn(resolve_egl(c"eglGetPlatformDisplayEXT"))
                .map(|p| core::mem::transmute::<*const c_void, EglGetPlatformDisplayExtFn>(p));
            let egl_query_display_attrib_ext = opt_fn(resolve_egl(c"eglQueryDisplayAttribEXT"))
                .map(|p| core::mem::transmute::<*const c_void, EglQueryDisplayAttribExtFn>(p));
            let egl_query_device_attrib_ext = opt_fn(resolve_egl(c"eglQueryDeviceAttribEXT"))
                .map(|p| core::mem::transmute::<*const c_void, EglQueryDeviceAttribExtFn>(p));
            let egl_create_image = opt_fn(resolve_egl(c"eglCreateImage"))
                .or_else(|| opt_fn(resolve_egl(c"eglCreateImageKHR")))
                .map(|p| core::mem::transmute::<*const c_void, EglCreateImageFn>(p));
            let egl_destroy_image = opt_fn(resolve_egl(c"eglDestroyImage"))
                .or_else(|| opt_fn(resolve_egl(c"eglDestroyImageKHR")))
                .map(|p| core::mem::transmute::<*const c_void, EglDestroyImageFn>(p));
            let egl_set_blob_cache_funcs_android = opt_fn(resolve_egl(c"eglSetBlobCacheFuncsANDROID"))
                .map(|p| core::mem::transmute::<*const c_void, EglSetBlobCacheFuncsAndroidFn>(p));

            let gl_get_string =
                opt_fn(resolve_gles(c"glGetString")).map(|p| core::mem::transmute::<*const c_void, GlGetStringFn>(p));
            let gl_gen_textures = opt_fn(resolve_gles(c"glGenTextures"))
                .map(|p| core::mem::transmute::<*const c_void, GlGenTexturesFn>(p));
            let gl_bind_texture = opt_fn(resolve_gles(c"glBindTexture"))
                .map(|p| core::mem::transmute::<*const c_void, GlBindTextureFn>(p));
            let gl_tex_parameteri = opt_fn(resolve_gles(c"glTexParameteri"))
                .map(|p| core::mem::transmute::<*const c_void, GlTexParameteriFn>(p));
            let gl_delete_textures = opt_fn(resolve_gles(c"glDeleteTextures"))
                .map(|p| core::mem::transmute::<*const c_void, GlDeleteTexturesFn>(p));
            let gl_egl_image_target_texture_2d = opt_fn(resolve_gles(c"glEGLImageTargetTexture2DOES"))
                .map(|p| core::mem::transmute::<*const c_void, GlEglImageTargetTexture2DOesFn>(p));

            Ok(AngleLibrary {
                lib_egl,
                lib_gles,
                egl_get_proc_address,
                egl_get_display,
                egl_get_platform_display_ext,
                egl_initialize,
                egl_terminate,
                egl_wait_native,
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
                egl_query_display_attrib_ext,
                egl_query_device_attrib_ext,
                egl_create_image,
                egl_destroy_image,
                egl_set_blob_cache_funcs_android,
                gl_get_string,
                gl_gen_textures,
                gl_bind_texture,
                gl_tex_parameteri,
                gl_delete_textures,
                gl_egl_image_target_texture_2d,
            })
        })
        .as_ref()
        .map_err(Clone::clone)
    }

    fn has_d3d11_import_entry_points(&self) -> bool {
        self.egl_query_display_attrib_ext.is_some()
            && self.egl_query_device_attrib_ext.is_some()
            && self.egl_create_image.is_some()
            && self.egl_destroy_image.is_some()
            && self.gl_egl_image_target_texture_2d.is_some()
            && self.gl_gen_textures.is_some()
            && self.gl_bind_texture.is_some()
            && self.gl_tex_parameteri.is_some()
            && self.gl_delete_textures.is_some()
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

    unsafe fn d3d11_display(&self) -> EglDisplay {
        let d3d11_attrs: [EglInt; 3] = [
            EGL_PLATFORM_ANGLE_TYPE_ANGLE,
            EGL_PLATFORM_ANGLE_TYPE_D3D11_ANGLE,
            EGL_NONE,
        ];
        self.egl_get_platform_display_ext
            .map(|f| unsafe { f(EGL_PLATFORM_ANGLE_ANGLE, core::ptr::null_mut(), d3d11_attrs.as_ptr()) })
            .filter(|d| !d.is_null())
            .unwrap_or_else(|| unsafe { (self.egl_get_display)(core::ptr::null_mut()) })
    }

    /// Initializes `display`, the one that [`Self::d3d11_display`] gives, and lets it keep the shaders it compiles.
    unsafe fn initialize(&self, display: EglDisplay) -> EglBoolean {
        let (mut major, mut minor) = (0, 0);
        let initialized = unsafe { (self.egl_initialize)(display, &mut major, &mut minor) };
        // A display takes the functions only once, and has them before any thread can make a context with it.
        if initialized != EGL_FALSE
            && shader_cache::is_on()
            && let Some(set_functions) = self.egl_set_blob_cache_funcs_android
            && !KEEPS_SHADERS.swap(true, Ordering::AcqRel)
        {
            unsafe { set_functions(display, shader_cache::set_blob, shader_cache::get_blob) };
        }
        initialized
    }

    /// Ends `display`, whose device is lost, so that [`Self::initialize`] makes a new device. Without this it does nothing:
    /// ANGLE has one display for the whole process, which stays lost, and refuses everything, until it is terminated.
    /// Every context, surface and image it had is gone after this, and their handles can be given to new ones.
    unsafe fn terminate_lost(&self, display: EglDisplay) {
        let nothing = core::ptr::null_mut();
        // NB: A context that is still current would keep the device.
        let _ = unsafe { (self.egl_make_current)(display, nothing, nothing, nothing) };
        CURRENT_EGL_BINDING.with(|cell| cell.set((nothing, nothing, nothing)));
        if unsafe { (self.egl_terminate)(display) } == EGL_FALSE {
            tracing::error!("ANGLE eglTerminate failed: 0x{:x}", unsafe { (self.egl_get_error)() });
        }
        KEEPS_SHADERS.store(false, Ordering::Release);
    }
}

/// Loads ANGLE DLLs and initializes the process-wide D3D11 `EGLDisplay` ahead of time on a
/// background thread so it overlaps with out-of-process Hub initialization.
pub(crate) fn prewarm() {
    let Ok(lib) = AngleLibrary::load() else {
        return;
    };
    unsafe {
        let display = lib.d3d11_display();
        if !display.is_null() {
            let _ = lib.initialize(display);
        }
    }
}

/// Whether the display has the functions that keep its shaders. It forgets them when it is terminated.
static KEEPS_SHADERS: AtomicBool = AtomicBool::new(false);
static ACTIVE_ANGLE_INITIALIZED: AtomicBool = AtomicBool::new(false);
static ACTIVE_ANGLE_D3D_SHARING: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The context every ANGLE window draws with, for as long as one is open.
    static SHARED_ANGLE: RefCell<Weak<AngleInner>> = const { RefCell::new(Weak::new()) };
    /// The context pages' textures are imported into: the shared one, unless a window had to use another renderer.
    static ACTIVE_ANGLE: RefCell<Option<Weak<AngleInner>>> = const { RefCell::new(None) };
    /// What `eglMakeCurrent` bound last. Every call to it has to update this, or a window goes on drawing to nothing.
    static CURRENT_EGL_BINDING: Cell<(EglDisplay, EglSurface, EglContext)> =
        const { Cell::new((core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut())) };
    /// Whether the display lost its device, and has to be terminated before it can make another context.
    static IS_DISPLAY_LOST: Cell<bool> = const { Cell::new(false) };
    static ACTIVE_ANGLE_PRESENT_RESOURCES: RefCell<Option<Vec<Rc<dyn Any>>>> = const { RefCell::new(None) };
}

/// Marks that a non-ANGLE renderer (OpenGL, Vulkan, or Software) is active on Windows, disabling
/// zero-copy ANGLE D3D11 shared-texture presentation so views fall back to CPU backing stores.
pub(crate) fn set_active_driver_non_angle() {
    ACTIVE_ANGLE_INITIALIZED.store(true, Ordering::Release);
    ACTIVE_ANGLE_D3D_SHARING.store(false, Ordering::Release);
    ACTIVE_ANGLE.with(|slot| *slot.borrow_mut() = None);
}

/// Whether zero-copy Direct3D 12 -> ANGLE Direct3D 11 GPU texture presentation is active (or
/// expected to be active once the first ANGLE window opens).
pub fn supports_d3d_shared_texture_presentation() -> bool {
    if ACTIVE_ANGLE_INITIALIZED.load(Ordering::Acquire) {
        return ACTIVE_ANGLE_D3D_SHARING.load(Ordering::Acquire)
            && ACTIVE_ANGLE.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .and_then(Weak::upgrade)
                    .is_some_and(|inner| inner.d3d_sharing_supported)
            });
    }
    let env_renderer = std::env::var("FREYA_RENDERER").unwrap_or_default().to_ascii_lowercase();
    if matches!(env_renderer.as_str(), "software" | "opengl" | "vulkan") {
        return false;
    }
    AngleLibrary::load().is_ok_and(|lib| lib.has_d3d11_import_entry_points())
}

/// The EGL context and Skia state that all windows share, as [`super::vulkan`]'s do. A page's texture lives in the context
/// it was imported into, and it's imported before anyone knows which window draws it, so there can only be one.
struct AngleInner {
    lib: &'static AngleLibrary,
    display: EglDisplay,
    config: EglConfig,
    context: EglContext,
    /// The surfaces of the open windows.
    surfaces: RefCell<Vec<EglSurface>>,
    gr_context: RefCell<ManuallyDrop<DirectContext>>,
    d3d11_device1: *mut c_void,
    d3d_sharing_supported: bool,
    gpu_name: Option<String>,
    /// Whether its device is lost. The handles are then no longer its own: once another context was made they can be that
    /// one's, so nothing may be done with them, not even destroying them.
    is_lost: Cell<bool>,
}

impl AngleInner {
    /// Binds `surface` to this context. Returns `Ok(true)` on success, `Ok(false)` on a transient non-device-lost
    /// EGL error (caller must skip drawing rather than draw into the wrong surface), and `Err(DriverError::DeviceLost)`
    /// when `EGL_CONTEXT_LOST` occurs.
    fn bind(&self, surface: EglSurface) -> Result<bool, DriverError> {
        if self.is_lost.get() {
            return Err(DriverError::DeviceLost);
        }
        let wanted = (self.display, surface, self.context);
        if CURRENT_EGL_BINDING.with(|cell| cell.get()) == wanted {
            return Ok(true);
        }
        // SAFETY: Display and context are owned by `self`, and `surface` is a live window's or none.
        let bound = unsafe { (self.lib.egl_make_current)(self.display, surface, surface, self.context) } != EGL_FALSE;
        if bound {
            CURRENT_EGL_BINDING.with(|cell| cell.set(wanted));
            Ok(true)
        } else {
            self.check_for_lost_device("eglMakeCurrent")?;
            Ok(false)
        }
    }

    /// Reads the error of the call that just failed, and has the next frame bind its surface anew.
    fn check_for_lost_device(&self, call: &str) -> Result<(), DriverError> {
        // SAFETY: Only reads the last error.
        let error = unsafe { (self.lib.egl_get_error)() };
        tracing::error!("ANGLE {call} failed: 0x{error:x}");
        CURRENT_EGL_BINDING
            .with(|cell| cell.set((core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut())));
        if error == EGL_CONTEXT_LOST || self.is_device_removed() {
            Err(self.lose())
        } else {
            Ok(())
        }
    }

    /// Whether Direct3D took the device away, as it does when the graphics driver hung and was started again.
    fn is_device_removed(&self) -> bool {
        // SAFETY: The device is referenced by `self`.
        !self.d3d11_device1.is_null() && unsafe { d3d11_device_removed_reason(self.d3d11_device1) } < 0
    }

    /// Gives this context up, so that the windows and pages that come next get a new one.
    fn lose(&self) -> DriverError {
        if !self.is_lost.replace(true) {
            // NB: Skia must not release what it has. Its names of textures mean others in the context that comes next.
            self.gr_context.borrow_mut().abandon();
            SHARED_ANGLE.with(|slot| *slot.borrow_mut() = Weak::new());
            ACTIVE_ANGLE.with(|slot| *slot.borrow_mut() = None);
            IS_DISPLAY_LOST.set(true);
        }
        DriverError::DeviceLost
    }

    /// Makes the context current for work that draws to no window. Which window's surface comes with it doesn't matter.
    fn ensure_current(&self) {
        let (display, _, context) = CURRENT_EGL_BINDING.with(|cell| cell.get());
        if (display, context) != (self.display, self.context)
            && let Some(surface) = self.surfaces.borrow().last().copied()
        {
            let _ = self.bind(surface);
        }
    }

    fn add_surface(&self, window: &Window, transparent: bool) -> Result<EglSurface, Box<dyn std::error::Error>> {
        // SAFETY: Display and config are owned by `self`, and `window` is alive.
        let surface = unsafe { create_window_surface(self.lib, self.display, self.config, window, transparent) }?;
        self.surfaces.borrow_mut().push(surface);
        Ok(surface)
    }

    /// Destroys a closed window's surface, and switches the context to another live window's surface (or unbinds it
    /// cleanly without assuming `EGL_KHR_surfaceless_context` when no surfaces remain).
    fn remove_surface(&self, surface: EglSurface) {
        self.surfaces.borrow_mut().retain(|&other| other != surface);
        if self.is_lost.get() {
            return;
        }
        if CURRENT_EGL_BINDING.with(|cell| cell.get().1) == surface {
            if let Some(other) = self.surfaces.borrow().last().copied() {
                let _ = self.bind(other);
            } else {
                // SAFETY: Unbinding the context releases `surface` without requiring surfaceless context support.
                unsafe {
                    let _ = (self.lib.egl_make_current)(
                        self.display,
                        core::ptr::null_mut(),
                        core::ptr::null_mut(),
                        core::ptr::null_mut(),
                    );
                }
                CURRENT_EGL_BINDING
                    .with(|cell| cell.set((core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut())));
            }
        }
        // SAFETY: The surface belonged to the window that closed. EGL keeps one that is still current until it no longer is.
        let _ = unsafe { (self.lib.egl_destroy_surface)(self.display, surface) };
    }
}

impl Drop for AngleInner {
    fn drop(&mut self) {
        self.ensure_current();
        // SAFETY: The context belongs to `self`; release Skia GPU resources before destroying it.
        unsafe {
            ManuallyDrop::drop(self.gr_context.get_mut());
            if self.is_lost.get() {
                com_release(self.d3d11_device1);
                return;
            }
            let _ = (self.lib.egl_make_current)(
                self.display,
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                core::ptr::null_mut(),
            );
            CURRENT_EGL_BINDING
                .with(|cell| cell.set((core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut())));
            let _ = (self.lib.egl_destroy_context)(self.display, self.context);
            com_release(self.d3d11_device1);
        }
    }
}

/// # Safety
///
/// `display` and `config` must be `lib`'s, initialized and chosen for windows.
unsafe fn create_window_surface(
    lib: &AngleLibrary,
    display: EglDisplay,
    config: EglConfig,
    window: &Window,
    transparent: bool,
) -> Result<EglSurface, Box<dyn std::error::Error>> {
    let RawWindowHandle::Win32(win32) = window.window_handle()?.as_raw() else {
        return Err("missing Win32 window handle".into());
    };
    let attributes: &[EglInt] = if transparent {
        &[EGL_DIRECT_COMPOSITION_ANGLE, EGL_TRUE as EglInt, EGL_NONE]
    } else {
        &[EGL_NONE]
    };
    let hwnd = win32.hwnd.get() as EglNativeWindowType;
    let surface = unsafe { (lib.egl_create_window_surface)(display, config, hwnd, attributes.as_ptr()) };
    if surface.is_null() {
        return Err(format!(
            "ANGLE eglCreateWindowSurface(DirectComposition={transparent}) failed: 0x{:x}",
            unsafe { (lib.egl_get_error)() }
        )
        .into());
    }
    Ok(surface)
}

impl AngleInner {
    /// Makes the shared context along with the first window's surface.
    fn new(
        window: &Window,
        gpu_resource_cache_limit: usize,
        transparent: bool,
    ) -> Result<(Rc<Self>, EglSurface), Box<dyn std::error::Error>> {
        let lib = AngleLibrary::load()?;

        // SAFETY: Calling loaded ANGLE EGL entry points with valid null-terminated attribute lists and HWND.
        unsafe {
            let display = lib.d3d11_display();
            if display.is_null() {
                return Err("eglGetPlatformDisplayEXT(D3D11) returned null".into());
            }

            if IS_DISPLAY_LOST.take() {
                lib.terminate_lost(display);
            }
            if lib.initialize(display) == EGL_FALSE {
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
                    8,
                    EGL_STENCIL_SIZE,
                    8,
                    EGL_NONE,
                ];
                let mut config: EglConfig = core::ptr::null_mut();
                let mut count: EglInt = 0;
                if (lib.egl_choose_config)(display, attribs.as_ptr(), &mut config, 1, &mut count) != EGL_FALSE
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
                    choose_cfg(EGL_OPENGL_ES2_BIT).ok_or("ANGLE eglChooseConfig returned no matching RGBA8 config")?,
                    2,
                ),
            };

            let surface = create_window_surface(lib, display, config, window, transparent)?;

            let ctx_attrs: [EglInt; 3] = [EGL_CONTEXT_CLIENT_VERSION, gles_version, EGL_NONE];
            let context = (lib.egl_create_context)(display, config, core::ptr::null_mut(), ctx_attrs.as_ptr());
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
            CURRENT_EGL_BINDING.with(|cell| cell.set((display, surface, context)));

            // Query ANGLE's underlying ID3D11Device1 so cross-process D3D12 shared textures can be
            // imported directly into VRAM with zero CPU copies.
            let d3d11_device1 = if lib.has_d3d11_import_entry_points() {
                let mut egl_device: EglAttrib = 0;
                let mut raw_d3d11: EglAttrib = 0;
                let ok_dev = lib
                    .egl_query_display_attrib_ext
                    .is_some_and(|f| f(display, EGL_DEVICE_EXT, &mut egl_device) != EGL_FALSE)
                    && egl_device != 0;
                let ok_d3d = ok_dev
                    && lib.egl_query_device_attrib_ext.is_some_and(|f| {
                        f(egl_device as EglDevice, EGL_D3D11_DEVICE_ANGLE, &mut raw_d3d11) != EGL_FALSE
                    })
                    && raw_d3d11 != 0;
                if ok_d3d {
                    com_query_interface(raw_d3d11 as *mut c_void, &IID_ID3D11_DEVICE1).unwrap_or(core::ptr::null_mut())
                } else {
                    core::ptr::null_mut()
                }
            } else {
                core::ptr::null_mut()
            };
            let d3d_sharing_supported = !d3d11_device1.is_null();

            let gpu_name = lib.gl_get_string.and_then(|get_str| {
                let ptr = get_str(GL_RENDERER);
                (!ptr.is_null()).then(|| CStr::from_ptr(ptr).to_string_lossy().into_owned())
            });

            let cleanup_partial = || {
                let _ = (lib.egl_make_current)(
                    display,
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                );
                CURRENT_EGL_BINDING
                    .with(|cell| cell.set((core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut())));
                let _ = (lib.egl_destroy_surface)(display, surface);
                let _ = (lib.egl_destroy_context)(display, context);
                com_release(d3d11_device1);
            };

            let Some(interface) = Interface::new_load_with(|name| lib.resolve_gl(name)) else {
                cleanup_partial();
                return Err("could not build Skia GLES interface for ANGLE".into());
            };
            let describe = |name| {
                let text = lib
                    .gl_get_string
                    .map_or(core::ptr::null(), |get_string| get_string(name));
                (!text.is_null()).then(|| CStr::from_ptr(text).to_bytes())
            };
            let device = [GL_VENDOR, GL_RENDERER, GL_VERSION].map(|name| describe(name).unwrap_or_default());
            let options = skia_shaders::context_options(&device);
            let Some(mut gr_context) = direct_contexts::make_gl(interface, &options) else {
                cleanup_partial();
                return Err("could not build Skia Ganesh GLES DirectContext for ANGLE".into());
            };
            gr_context.set_resource_cache_limit(gpu_resource_cache_limit);

            tracing::info!(
                d3d_sharing_supported,
                "Initialized shared ANGLE D3D11 DirectComposition Skia context"
            );

            let inner = Rc::new(Self {
                lib,
                display,
                config,
                context,
                surfaces: RefCell::new(vec![surface]),
                gr_context: RefCell::new(ManuallyDrop::new(gr_context)),
                d3d11_device1,
                d3d_sharing_supported,
                gpu_name,
                is_lost: Cell::new(false),
            });
            Ok((inner, surface))
        }
    }
}

/// Zero-copy Direct3D 12 shared RGBA8 texture imported into ANGLE's Direct3D 11 `DirectContext`
/// as a borrowed Skia `Image`.
pub struct ImportedD3DTexture {
    inner: Weak<AngleInner>,
    egl_image: EglImage,
    gl_texture: c_uint,
    sk_image: ManuallyDrop<SkImage>,
    width: u32,
    height: u32,
}

impl ImportedD3DTexture {
    /// Returns whether this imported texture still belongs to a live, non-lost ANGLE context.
    pub fn is_alive(&self) -> bool {
        self.inner.upgrade().is_some_and(|inner| !inner.is_lost.get())
    }

    pub fn sk_image(&self) -> &SkImage {
        &self.sk_image
    }

    /// Registers `release_guard` with the active `AngleDriver::present` pass so the backing store
    /// is not returned to the D3D12 Compositor until after ANGLE submits and swaps the replacement frame.
    pub fn record_drawn(&self, release_guard: Rc<dyn Any>) {
        ACTIVE_ANGLE_PRESENT_RESOURCES.with(|slot| {
            if let Some(list) = slot.borrow_mut().as_mut() {
                list.push(release_guard);
            }
        });
    }

    /// On-demand CPU readback (screenshots, region capture, WebChat cropping) returning tightly
    /// packed premultiplied BGRA8888 pixels.
    pub fn read_bgra_pixels(&self) -> Option<(u32, u32, Vec<u8>)> {
        let inner = self.inner.upgrade()?;
        inner.ensure_current();
        if inner.is_lost.get() {
            return None;
        }
        let w = self.width as usize;
        let h = self.height as usize;
        let row_bytes = w.checked_mul(4)?;
        let mut pixels = vec![0u8; row_bytes.checked_mul(h)?];
        let info = ImageInfo::new(
            ISize::new(self.width as i32, self.height as i32),
            ColorType::BGRA8888,
            AlphaType::Premul,
            None,
        );
        let mut gr_context = inner.gr_context.borrow_mut();
        let mut surface = render_target(
            &mut **gr_context,
            Budgeted::No,
            &info,
            None,
            SurfaceOrigin::TopLeft,
            None,
            false,
            None,
        )?;
        surface.canvas().draw_image(&*self.sk_image, (0.0, 0.0), None);
        let ok = surface.read_pixels(&info, &mut pixels, row_bytes, IPoint::new(0, 0));
        ok.then_some((self.width, self.height, pixels))
    }
}

impl Drop for ImportedD3DTexture {
    fn drop(&mut self) {
        let inner = self.inner.upgrade().inspect(|inner| inner.ensure_current());
        if let Some(inner) = inner.filter(|inner| !inner.is_lost.get()) {
            // Drop Skia's borrowed `SkImage` before deleting the underlying GL texture and EGLImage.
            unsafe {
                ManuallyDrop::drop(&mut self.sk_image);
                if let Some(delete_textures) = inner.lib.gl_delete_textures {
                    delete_textures(1, &self.gl_texture);
                }
                if let Some(destroy_image) = inner.lib.egl_destroy_image {
                    let _ = destroy_image(inner.display, self.egl_image);
                }
            }
        } else {
            unsafe {
                ManuallyDrop::drop(&mut self.sk_image);
            }
        }
    }
}

/// Imports a cross-process Direct3D 12 shared texture NT `HANDLE` directly into Freya's active
/// Windows ANGLE Direct3D 11 Skia `DirectContext` with zero CPU copies.
pub fn import_d3d_shared_texture(
    nt_handle: *mut c_void,
    width: u32,
    height: u32,
) -> Result<Rc<ImportedD3DTexture>, String> {
    if nt_handle.is_null() || width == 0 || height == 0 {
        return Err("invalid D3D shared texture handle or dimensions".into());
    }
    let inner = ACTIVE_ANGLE
        .with(|slot| slot.borrow().as_ref().and_then(Weak::upgrade))
        .ok_or_else(|| "no active ANGLE context for D3D shared texture import".to_string())?;
    inner.ensure_current();
    if inner.is_lost.get() {
        return Err("the Direct3D device was lost".into());
    }
    if !inner.d3d_sharing_supported || inner.d3d11_device1.is_null() {
        return Err("active ANGLE context does not support D3D11 shared texture import".into());
    }

    let egl_create_image = inner.lib.egl_create_image.ok_or("missing eglCreateImage")?;
    let egl_destroy_image = inner.lib.egl_destroy_image.ok_or("missing eglDestroyImage")?;
    let gl_gen_textures = inner.lib.gl_gen_textures.ok_or("missing glGenTextures")?;
    let gl_bind_texture = inner.lib.gl_bind_texture.ok_or("missing glBindTexture")?;
    let gl_tex_parameteri = inner.lib.gl_tex_parameteri.ok_or("missing glTexParameteri")?;
    let gl_delete_textures = inner.lib.gl_delete_textures.ok_or("missing glDeleteTextures")?;
    let gl_egl_image_target_texture_2d = inner
        .lib
        .gl_egl_image_target_texture_2d
        .ok_or("missing glEGLImageTargetTexture2DOES")?;

    // Open the D3D12 NT shared handle on ANGLE's D3D11 device.
    let d3d11_tex =
        unsafe { d3d11_device1_open_shared_resource1(inner.d3d11_device1, nt_handle, &IID_ID3D11_TEXTURE2D) }
            .map_err(|hr| format!("ID3D11Device1::OpenSharedResource1 failed: 0x{:08x}", hr as u32))?;

    let egl_image = unsafe {
        egl_create_image(
            inner.display,
            core::ptr::null_mut(),
            EGL_D3D11_TEXTURE_ANGLE,
            d3d11_tex,
            core::ptr::null(),
        )
    };
    // ANGLE's EGLImage retains its own COM reference to `d3d11_tex`.
    unsafe { com_release(d3d11_tex) };
    if egl_image.is_null() {
        let err = unsafe { (inner.lib.egl_get_error)() };
        return Err(format!("eglCreateImage(EGL_D3D11_TEXTURE_ANGLE) failed: 0x{err:x}"));
    }

    inner.ensure_current();
    if inner.is_lost.get() {
        unsafe {
            let _ = egl_destroy_image(inner.display, egl_image);
        }
        return Err("the Direct3D device was lost".into());
    }
    let mut gl_texture: c_uint = 0;
    unsafe {
        gl_gen_textures(1, &mut gl_texture);
        if gl_texture == 0 {
            let _ = egl_destroy_image(inner.display, egl_image);
            return Err("glGenTextures returned 0".into());
        }
        gl_bind_texture(GL_TEXTURE_2D, gl_texture);
        gl_tex_parameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        gl_tex_parameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        gl_tex_parameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        gl_tex_parameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        gl_egl_image_target_texture_2d(GL_TEXTURE_2D, egl_image);
        gl_bind_texture(GL_TEXTURE_2D, 0);
    }

    let texture_info = gpu::gl::TextureInfo {
        target: GL_TEXTURE_2D,
        id: gl_texture,
        format: Format::RGBA8.into(),
        protected: gpu::Protected::No,
    };
    let backend_tex = unsafe {
        gpu::backend_textures::make_gl(
            (width as i32, height as i32),
            gpu::Mipmapped::No,
            texture_info,
            "LadybirdD3DSharedTexture",
        )
    };

    let sk_image = {
        let mut gr_context = inner.gr_context.borrow_mut();
        gr_context.reset(Some(gpu::gl::BackendState::TEXTURE_BINDING.bits()));
        gpu::images::borrow_texture_from(
            &mut **gr_context,
            &backend_tex,
            SurfaceOrigin::TopLeft,
            ColorType::RGBA8888,
            AlphaType::Premul,
            None,
        )
    };

    let Some(sk_image) = sk_image else {
        unsafe {
            gl_delete_textures(1, &gl_texture);
            let _ = egl_destroy_image(inner.display, egl_image);
        }
        return Err("Skia borrow_texture_from failed for ANGLE D3D11 shared texture".into());
    };

    Ok(Rc::new(ImportedD3DTexture {
        inner: Rc::downgrade(&inner),
        egl_image,
        gl_texture,
        sk_image: ManuallyDrop::new(sk_image),
        width,
        height,
    }))
}

/// Hardware-accelerated Windows graphics driver backed by ANGLE Direct3D 11 + DirectComposition.
pub struct AngleDriver {
    /// Goes before the context it belongs to.
    skia_surface: ManuallyDrop<SkiaSurface>,
    inner: Rc<AngleInner>,
    surface: EglSurface,
    vsync_enabled: bool,
    last_present: Option<Instant>,
    /// Holds release tokens for D3D12 shared textures sampled in the most recently submitted frame
    /// until the next frame has been submitted and swapped.
    previous_frame_resources: Vec<Rc<dyn Any>>,
    /// Whether the window was in the taskbar when this was made, and has been there since. The driver is then made for no
    /// area at all, and nothing tells it when the window is back, as that has the size it had before.
    has_no_area: bool,
}

impl Drop for AngleDriver {
    fn drop(&mut self) {
        self.inner.ensure_current();
        // SAFETY: Nothing uses the Skia surface after this.
        unsafe { ManuallyDrop::drop(&mut self.skia_surface) };
        self.previous_frame_resources.clear();
        // If this is the final window sharing `AngleInner`, release Skia GPU resources while `self.surface` is still
        // bound so `AngleInner::drop` never needs `EGL_KHR_surfaceless_context`.
        if Rc::strong_count(&self.inner) == 1 && !self.inner.is_lost.get() {
            self.inner.gr_context.borrow_mut().release_resources_and_abandon();
        }
        self.inner.remove_surface(self.surface);
    }
}

/// Whether the window is in the taskbar, where it has no size.
fn has_no_area(window: &Window) -> bool {
    let size = window.inner_size();
    size.width == 0 || size.height == 0
}

fn wrap_window_framebuffer(gr_context: &mut DirectContext, size: PhysicalSize<u32>) -> Option<SkiaSurface> {
    let fb_info = FramebufferInfo {
        fboid: 0,
        format: Format::RGBA8.into(),
        ..Default::default()
    };
    let size = (size.width.max(1) as i32, size.height.max(1) as i32);
    let render_target = backend_render_targets::make_gl(size, 0, 8, fb_info);
    wrap_render_target(
        gr_context,
        &render_target,
        SurfaceOrigin::BottomLeft,
        ColorType::RGBA8888,
    )
}

impl AngleDriver {
    pub fn resource_cache_usage(&self) -> (usize, usize) {
        let gr_context = self.inner.gr_context.borrow();
        let usage = gr_context.resource_cache_usage();
        (usage.resource_bytes, gr_context.resource_cache_limit())
    }

    pub fn gpu_name(&self) -> Option<&str> {
        self.inner.gpu_name.as_deref()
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
        // A window can open before any other has noticed that the device is gone.
        let shared = SHARED_ANGLE.with(|slot| slot.borrow().upgrade()).filter(|inner| {
            let is_removed = inner.is_device_removed();
            if is_removed {
                inner.lose();
            }
            !is_removed
        });
        let (inner, surface) = match shared {
            Some(inner) => {
                let surface = inner.add_surface(window, transparent)?;
                (inner, surface)
            }
            None => {
                let (inner, surface) = AngleInner::new(window, gpu_resource_cache_limit, transparent)
                    .inspect_err(|_| IS_DISPLAY_LOST.set(true))?;
                SHARED_ANGLE.with(|slot| *slot.borrow_mut() = Rc::downgrade(&inner));
                (inner, surface)
            }
        };

        let bound = matches!(inner.bind(surface), Ok(true));
        // SAFETY: The window's surface is current, which is the one the interval is for.
        let vsync_enabled = bound && unsafe { (inner.lib.egl_swap_interval)(inner.display, 1) } != EGL_FALSE;
        let skia_surface =
            bound.then(|| wrap_window_framebuffer(&mut inner.gr_context.borrow_mut(), window.inner_size()));
        let Some(skia_surface) = skia_surface.flatten() else {
            inner.remove_surface(surface);
            return Err("could not wrap ANGLE framebuffer as Skia surface".into());
        };

        ACTIVE_ANGLE_INITIALIZED.store(true, Ordering::Release);
        ACTIVE_ANGLE_D3D_SHARING.store(inner.d3d_sharing_supported, Ordering::Release);
        ACTIVE_ANGLE.with(|slot| *slot.borrow_mut() = Some(Rc::downgrade(&inner)));

        Ok(Self {
            skia_surface: ManuallyDrop::new(skia_surface),
            has_no_area: has_no_area(window),
            inner,
            surface,
            vsync_enabled,
            last_present: None,
            previous_frame_resources: Vec::new(),
        })
    }

    pub fn present(&mut self, window: &Window, render: impl FnOnce(&mut SkiaSurface)) -> Result<(), DriverError> {
        if !self.inner.bind(self.surface)? {
            return Ok(());
        }
        if self.has_no_area && !has_no_area(window) {
            self.has_no_area = false;
            // SAFETY: The window's surface is current. This has ANGLE look at the window's size, which it otherwise does
            //         only after a frame, so that the first one would be lost.
            unsafe { (self.inner.lib.egl_wait_native)(EGL_CORE_NATIVE_ENGINE) };
            self.resize(window.inner_size())?;
        }
        ACTIVE_ANGLE_PRESENT_RESOURCES.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
        render(&mut self.skia_surface);
        let drawn_resources = ACTIVE_ANGLE_PRESENT_RESOURCES
            .with(|slot| slot.borrow_mut().take())
            .unwrap_or_default();

        window.pre_present_notify();
        self.inner.gr_context.borrow_mut().flush_and_submit();
        // SAFETY: Present DirectComposition swapchain buffer.
        let swapped = unsafe { (self.inner.lib.egl_swap_buffers)(self.inner.display, self.surface) } != EGL_FALSE;
        if !swapped {
            self.inner.check_for_lost_device("eglSwapBuffers")?;
        } else if self.inner.is_device_removed() {
            // ANGLE calls some failed presents a success.
            tracing::error!("The Direct3D device was removed");
            return Err(self.inner.lose());
        }
        // Release backing store tokens from the previous frame only after the replacement frame has
        // been submitted and swapped, ensuring D3D11 finishes sampling before D3D12 reuses a store.
        self.previous_frame_resources = drawn_resources;

        // Only pace manually if `eglSwapInterval(1)` failed; otherwise DirectComposition + DXGI
        // already paces presents to the monitor's native refresh rate (60/120/144/240+ Hz).
        if !self.vsync_enabled {
            crate::drivers::wait_for_display(window, &mut self.last_present);
        }
        Ok(())
    }

    pub fn perform_deferred_cleanup(&mut self, not_used: Duration) {
        self.inner.ensure_current();
        self.inner
            .gr_context
            .borrow_mut()
            .perform_deferred_cleanup(not_used, None);
    }

    pub fn purge_unlocked_resources(&mut self, scratch_only: bool) {
        self.inner.ensure_current();
        let opts = if scratch_only {
            PurgeResourceOptions::ScratchResourcesOnly
        } else {
            PurgeResourceOptions::AllResources
        };
        self.inner.gr_context.borrow_mut().purge_unlocked_resources(opts);
    }

    pub fn on_minimized(&mut self) {
        self.inner.ensure_current();
        self.inner.gr_context.borrow_mut().flush_and_submit();
        self.previous_frame_resources.clear();
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) -> Result<(), DriverError> {
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        if !self.inner.bind(self.surface)? {
            return Ok(());
        }
        // Flush pending Skia GPU work and release previous D3D12/D3D11 shared-texture tokens before
        // recreating the window framebuffer so rapid maximize/restore transitions never stall the GPU queue.
        self.inner.gr_context.borrow_mut().flush_and_submit();
        self.previous_frame_resources.clear();
        *self.skia_surface =
            wrap_window_framebuffer(&mut self.inner.gr_context.borrow_mut(), size).ok_or(DriverError::DeviceLost)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use freya_engine::prelude::{Color, Data, Paint, RuntimeEffect};
    use winit::{
        application::ApplicationHandler,
        event::WindowEvent,
        event_loop::{ActiveEventLoop, EventLoop},
        platform::windows::EventLoopBuilderExtWindows,
        window::WindowId,
    };

    use super::*;

    const CACHE_LIMIT: usize = 16 * 1024 * 1024;

    fn open(event_loop: &ActiveEventLoop) -> (AngleDriver, Window) {
        let attributes = Window::default_attributes()
            .with_visible(false)
            .with_inner_size(PhysicalSize::new(200, 120));
        let window = event_loop.create_window(attributes).expect("a window");
        // NB: An opaque window draws the same way, and Wine has no DirectComposition.
        let driver = AngleDriver::from_window(&window, CACHE_LIMIT, false).expect("an ANGLE driver");
        (driver, window)
    }

    /// What the window holds in its middle after it drew `draw` over black, as RGBA.
    fn drawn(driver: &mut AngleDriver, window: &Window, draw: impl FnOnce(&mut SkiaSurface)) -> [u8; 4] {
        let mut pixel = [0; 4];
        let presented = driver.present(window, |surface| {
            surface.canvas().clear(Color::BLACK);
            draw(surface);
            let info = ImageInfo::new(ISize::new(1, 1), ColorType::RGBA8888, AlphaType::Premul, None);
            assert!(
                surface.read_pixels(&info, &mut pixel, 4, IPoint::new(50, 50)),
                "no pixels to read"
            );
        });
        assert!(presented.is_ok(), "the window could not be drawn");
        pixel
    }

    /// A picture that lives where a page's shared textures are imported.
    fn imported_picture(color: Color) -> SkImage {
        let inner = ACTIVE_ANGLE
            .with(|slot| slot.borrow().as_ref().and_then(Weak::upgrade))
            .expect("a context to import into");
        inner.ensure_current();
        let info = ImageInfo::new(ISize::new(100, 100), ColorType::RGBA8888, AlphaType::Premul, None);
        let mut gr_context = inner.gr_context.borrow_mut();
        let mut surface = render_target(
            &mut **gr_context,
            Budgeted::No,
            &info,
            None,
            SurfaceOrigin::TopLeft,
            None,
            false,
            None,
        )
        .expect("a GPU surface");
        surface.canvas().clear(color);
        let picture = surface.image_snapshot();
        gr_context.flush_and_submit();
        picture
    }

    fn recover(window: &Window) -> AngleDriver {
        AngleDriver::from_window(window, CACHE_LIMIT, false).expect("a driver on a new device")
    }

    /// Has a Direct3D device say that it was removed, for as long as this lives.
    struct LostDevice {
        slot: *mut *const c_void,
        reason: *const c_void,
    }

    impl LostDevice {
        fn pretend(device: *mut c_void) -> Self {
            unsafe extern "system" fn hung(_: *mut c_void) -> i32 {
                0x887A_0006_u32 as i32 // DXGI_ERROR_DEVICE_HUNG
            }
            // SAFETY: A COM object starts with the address of its table of functions, which has this one.
            unsafe {
                let slot = (*(device as *const *mut *const c_void)).add(ID3D11_DEVICE_SLOT_GET_DEVICE_REMOVED_REASON);
                let reason = *slot;
                Self::set(slot, hung as *const c_void);
                Self { slot, reason }
            }
        }

        unsafe fn set(slot: *mut *const c_void, function: *const c_void) {
            use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
            let (size, mut before) = (size_of::<*const c_void>(), 0);
            unsafe {
                assert_ne!(VirtualProtect(slot.cast(), size, PAGE_READWRITE, &mut before), 0);
                *slot = function;
                VirtualProtect(slot.cast(), size, before, &mut before);
            }
        }
    }

    impl Drop for LostDevice {
        fn drop(&mut self) {
            // SAFETY: The device's library stays loaded.
            unsafe { Self::set(self.slot, self.reason) };
        }
    }

    /// Green, by way of enough work that no compiler sees it at once.
    const EFFECT: &str = "half4 main(float2 at) {
        float sum = 0;
        for (int i = 0; i < 24; i++) {
            float2 turned = float2(cos(float(i)), sin(float(i))) * length(at - float2(50, 50));
            sum += smoothstep(0, 1, abs(sin(turned.x * 0.3)) * exp(-turned.y * turned.y * 0.01)) + pow(abs(turned.x), 0.4);
        }
        return half4(0, sum < -1 ? 0 : 1, 0, 1);
    }";

    struct Checks(Vec<&'static str>);

    impl ApplicationHandler for Checks {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            let failed = &mut self.0;
            let mut check = |name, seen: [u8; 4], wanted: [u8; 4]| {
                println!("{name}: {seen:?}, wanted {wanted:?}");
                if seen != wanted {
                    failed.push(name);
                }
            };
            let clear = |color| {
                move |surface: &mut SkiaSurface| {
                    surface.canvas().clear(color);
                }
            };
            let (red, green, blue) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]);

            let (mut browser, browser_window) = open(event_loop);
            check("alone", drawn(&mut browser, &browser_window, clear(Color::RED)), red);

            // As glass is drawn: by a shader of our own. The second time it is there already.
            let effect = RuntimeEffect::make_for_shader(EFFECT, None).expect("an effect");
            for time in ["first", "second"] {
                let effect = &effect;
                let begin = Instant::now();
                let seen = drawn(&mut browser, &browser_window, |surface| {
                    let mut paint = Paint::default();
                    paint.set_shader(effect.make_shader(Data::new_empty(), &[], None));
                    surface.canvas().draw_paint(&paint);
                });
                println!("drawn with a shader for the {time} time in {:?}", begin.elapsed());
                check("a shader of our own", seen, green);
            }

            let (mut settings, settings_window) = open(event_loop);
            check(
                "second window",
                drawn(&mut settings, &settings_window, clear(Color::BLUE)),
                blue,
            );

            let page = imported_picture(Color::GREEN);
            let draw_page = |surface: &mut SkiaSurface| {
                surface.canvas().draw_image(&page, (0.0, 0.0), None);
            };
            check(
                "page imported with a second window open",
                drawn(&mut browser, &browser_window, draw_page),
                green,
            );
            check(
                "the same page in the second window",
                drawn(&mut settings, &settings_window, draw_page),
                green,
            );

            assert!(settings.resize(PhysicalSize::new(160, 90)).is_ok());
            check(
                "first window",
                drawn(&mut browser, &browser_window, clear(Color::RED)),
                red,
            );
            drop((settings, settings_window));
            check(
                "after the second window closed",
                drawn(&mut browser, &browser_window, clear(Color::BLUE)),
                blue,
            );
            check(
                "page after the second window closed",
                drawn(&mut browser, &browser_window, draw_page),
                green,
            );

            // The window that opened first can also be the first to go.
            let (mut other, other_window) = open(event_loop);
            check("third window", drawn(&mut other, &other_window, clear(Color::RED)), red);
            drop((browser, browser_window));
            check(
                "after the first window closed",
                drawn(&mut other, &other_window, clear(Color::BLUE)),
                blue,
            );
            check(
                "page after the first window closed",
                drawn(&mut other, &other_window, draw_page),
                green,
            );
            drop(page);
            drop((other, other_window));

            // Nothing is left of the context, and the next window makes a new one.
            let (mut last, last_window) = open(event_loop);
            check(
                "after every window closed",
                drawn(&mut last, &last_window, clear(Color::GREEN)),
                green,
            );

            // The graphics driver is started again under two windows.
            let (mut second, second_window) = open(event_loop);
            check(
                "second window before the device was lost",
                drawn(&mut second, &second_window, clear(Color::RED)),
                red,
            );
            let page = imported_picture(Color::GREEN);
            {
                let _device = LostDevice::pretend(last.inner.d3d11_device1);
                assert!(last.present(&last_window, |_| {}).is_err(), "nobody noticed the loss");
            }
            drop(last);
            let mut last = recover(&last_window);
            check(
                "first window with a new device",
                drawn(&mut last, &last_window, clear(Color::BLUE)),
                blue,
            );
            // This one still has what it had before, and must not touch what the first one has by now.
            assert!(
                second.present(&second_window, |_| {}).is_err(),
                "a window drew with the lost device"
            );
            drop(page);
            drop(second);
            let mut second = recover(&second_window);
            assert!(Rc::ptr_eq(&last.inner, &second.inner), "the windows no longer share");
            check(
                "second window with a new device",
                drawn(&mut second, &second_window, clear(Color::RED)),
                red,
            );
            let page = imported_picture(Color::GREEN);
            let draw_page = |surface: &mut SkiaSurface| {
                surface.canvas().draw_image(&page, (0.0, 0.0), None);
            };
            for (name, driver, window) in [
                ("page in the first window with a new device", &mut last, &last_window),
                (
                    "page in the second window with a new device",
                    &mut second,
                    &second_window,
                ),
            ] {
                check(name, drawn(driver, window, draw_page), green);
            }

            // Once more, with a window in the taskbar. It has no size there, and gets back the one it had.
            let size = second_window.inner_size();
            second_window.set_minimized(true);
            {
                let _device = LostDevice::pretend(second.inner.d3d11_device1);
                assert!(
                    second.present(&second_window, |_| {}).is_err(),
                    "nobody noticed the second loss"
                );
            }
            drop(second);
            let mut second = recover(&second_window);
            assert!(
                second.present(&second_window, |_| {}).is_ok(),
                "it can't draw in the taskbar"
            );
            second_window.set_minimized(false);
            assert_eq!(second_window.inner_size(), size);
            check(
                "window back from the taskbar with a new device",
                drawn(&mut second, &second_window, clear(Color::GREEN)),
                green,
            );
            event_loop.exit();
        }

        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
    }

    #[test]
    #[ignore = "needs a screen, and ANGLE's libraries next to the test"]
    fn windows_draw_the_same_pages_and_outlive_each_other() {
        // Kept from one run of this test to the next when a folder is given.
        let kept = std::env::var_os("SHADER_CACHE").map(std::path::PathBuf::from);
        let shaders = kept
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join(format!("angle-test-shaders-{}", std::process::id())));
        shader_cache::keep_shaders_in(shaders.clone(), "test");
        let mut checks = Checks(Vec::new());
        let event_loop = EventLoop::builder()
            .with_any_thread(true)
            .build()
            .expect("an event loop");
        event_loop.run_app(&mut checks).expect("the event loop to run");
        assert!(checks.0.is_empty(), "wrong: {:?}", checks.0);

        let count = || std::fs::read_dir(&shaders).map_or(0, |files| files.count());
        let end = Instant::now() + Duration::from_secs(10);
        while count() == 0 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("{} shaders are kept", count());
        assert!(count() > 0, "no compiled shader was kept");
        if kept.is_none() {
            let _ = std::fs::remove_dir_all(shaders);
        }
    }
}
