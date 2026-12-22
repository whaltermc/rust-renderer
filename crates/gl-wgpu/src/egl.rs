//! EGL 1.5 on wgpu. The launcher loads this library as its EGL implementation too, so the
//! system EGL is never used (except internally by wgpu's GLES fallback).

#![allow(non_snake_case)]

use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_void, CStr};

use parking_lot::Mutex;
use rustc_hash::FxHashSet;

use crate::blit::{Blit, SourceKind};
use crate::context::{self, Context, ContextRef};
use crate::consts as gl;
use crate::device::{self, Gpu};
use crate::framebuffer::DefaultFramebuffer;

type EGLBoolean = u32;
type EGLint = i32;
type EGLDisplay = *const c_void;
type EGLConfig = *const c_void;
type EGLContext = *const c_void;
type EGLSurface = *const c_void;

const TRUE: EGLBoolean = 1;
const FALSE: EGLBoolean = 0;
const DISPLAY: usize = 1;

mod e {
    pub const SUCCESS: i32 = 0x3000;
    pub const NOT_INITIALIZED: i32 = 0x3001;
    pub const BAD_ALLOC: i32 = 0x3003;
    pub const BAD_ATTRIBUTE: i32 = 0x3004;
    pub const BAD_CONFIG: i32 = 0x3005;
    pub const BAD_CONTEXT: i32 = 0x3006;
    pub const BAD_DISPLAY: i32 = 0x3008;
    pub const BAD_MATCH: i32 = 0x3009;
    pub const BAD_NATIVE_WINDOW: i32 = 0x300B;
    pub const BAD_PARAMETER: i32 = 0x300C;
    pub const BAD_SURFACE: i32 = 0x300D;

    pub const BUFFER_SIZE: i32 = 0x3020;
    pub const ALPHA_SIZE: i32 = 0x3021;
    pub const BLUE_SIZE: i32 = 0x3022;
    pub const GREEN_SIZE: i32 = 0x3023;
    pub const RED_SIZE: i32 = 0x3024;
    pub const DEPTH_SIZE: i32 = 0x3025;
    pub const STENCIL_SIZE: i32 = 0x3026;
    pub const CONFIG_CAVEAT: i32 = 0x3027;
    pub const CONFIG_ID: i32 = 0x3028;
    pub const LEVEL: i32 = 0x3029;
    pub const MAX_PBUFFER_HEIGHT: i32 = 0x302A;
    pub const MAX_PBUFFER_PIXELS: i32 = 0x302B;
    pub const MAX_PBUFFER_WIDTH: i32 = 0x302C;
    pub const NATIVE_RENDERABLE: i32 = 0x302D;
    pub const NATIVE_VISUAL_ID: i32 = 0x302E;
    pub const NATIVE_VISUAL_TYPE: i32 = 0x302F;
    pub const SAMPLES: i32 = 0x3031;
    pub const SAMPLE_BUFFERS: i32 = 0x3032;
    pub const SURFACE_TYPE: i32 = 0x3033;
    pub const TRANSPARENT_TYPE: i32 = 0x3034;
    pub const NONE: i32 = 0x3038;
    pub const BIND_TO_TEXTURE_RGB: i32 = 0x3039;
    pub const BIND_TO_TEXTURE_RGBA: i32 = 0x303A;
    pub const MIN_SWAP_INTERVAL: i32 = 0x303B;
    pub const MAX_SWAP_INTERVAL: i32 = 0x303C;
    pub const LUMINANCE_SIZE: i32 = 0x303D;
    pub const ALPHA_MASK_SIZE: i32 = 0x303E;
    pub const COLOR_BUFFER_TYPE: i32 = 0x303F;
    pub const RENDERABLE_TYPE: i32 = 0x3040;
    pub const MATCH_NATIVE_PIXMAP: i32 = 0x3041;
    pub const CONFORMANT: i32 = 0x3042;
    pub const RGB_BUFFER: i32 = 0x308E;
    pub const RECORDABLE_ANDROID: i32 = 0x3142;
    pub const FRAMEBUFFER_TARGET_ANDROID: i32 = 0x3147;

    pub const HEIGHT: i32 = 0x3056;
    pub const WIDTH: i32 = 0x3057;
    pub const LARGEST_PBUFFER: i32 = 0x3058;
    pub const SWAP_BEHAVIOR: i32 = 0x3093;
    pub const BUFFER_DESTROYED: i32 = 0x3095;
    pub const RENDER_BUFFER: i32 = 0x3086;
    pub const BACK_BUFFER: i32 = 0x3084;
    pub const HORIZONTAL_RESOLUTION: i32 = 0x3090;
    pub const VERTICAL_RESOLUTION: i32 = 0x3091;
    pub const PIXEL_ASPECT_RATIO: i32 = 0x3092;
    pub const TEXTURE_FORMAT: i32 = 0x3080;
    pub const TEXTURE_TARGET: i32 = 0x3081;
    pub const NO_TEXTURE: i32 = 0x305C;

    pub const VENDOR: i32 = 0x3053;
    pub const VERSION: i32 = 0x3054;
    pub const EXTENSIONS: i32 = 0x3055;
    pub const CLIENT_APIS: i32 = 0x308D;
    pub const CONTEXT_CLIENT_TYPE: i32 = 0x3097;
    pub const CONTEXT_CLIENT_VERSION: i32 = 0x3098;
    pub const CONTEXT_MAJOR_VERSION: i32 = 0x3098;
    pub const CONTEXT_MINOR_VERSION: i32 = 0x3099;
    pub const CONTEXT_OPENGL_PROFILE_MASK: i32 = 0x30FD;
    pub const CONTEXT_OPENGL_CORE_MASK: i32 = 0x30FB;
    pub const DRAW: i32 = 0x3059;
    pub const READ: i32 = 0x305A;
    pub const OPENGL_ES_API: u32 = 0x30A0;
    pub const OPENGL_API: u32 = 0x30A2;

    pub const WINDOW_BIT: i32 = 0x4;
    pub const PBUFFER_BIT: i32 = 0x1;
    pub const OPENGL_ES_BIT: i32 = 0x1;
    pub const OPENGL_ES2_BIT: i32 = 0x4;
    pub const OPENGL_BIT: i32 = 0x8;
    pub const OPENGL_ES3_BIT: i32 = 0x40;
}

#[derive(Clone, Copy)]
struct Config {
    id: i32,
    alpha: i32,
    depth: i32,
    stencil: i32,
}

const CONFIGS: [Config; 5] = [
    Config { id: 1, alpha: 8, depth: 24, stencil: 8 },
    Config { id: 2, alpha: 0, depth: 24, stencil: 8 },
    Config { id: 3, alpha: 8, depth: 24, stencil: 0 },
    Config { id: 4, alpha: 8, depth: 16, stencil: 0 },
    Config { id: 5, alpha: 8, depth: 0, stencil: 0 },
];

impl Config {
    fn attribute(&self, name: i32) -> Option<i32> {
        Some(match name {
            e::BUFFER_SIZE => 24 + self.alpha,
            e::RED_SIZE | e::GREEN_SIZE | e::BLUE_SIZE => 8,
            e::ALPHA_SIZE => self.alpha,
            e::DEPTH_SIZE => self.depth,
            e::STENCIL_SIZE => self.stencil,
            e::CONFIG_ID => self.id,
            e::CONFIG_CAVEAT | e::TRANSPARENT_TYPE => e::NONE,
            e::LEVEL | e::SAMPLES | e::SAMPLE_BUFFERS | e::LUMINANCE_SIZE | e::ALPHA_MASK_SIZE => 0,
            e::MAX_PBUFFER_WIDTH | e::MAX_PBUFFER_HEIGHT => 8192,
            e::MAX_PBUFFER_PIXELS => 8192 * 8192,
            e::NATIVE_RENDERABLE => 0,
            // AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM / R8G8B8X8_UNORM
            e::NATIVE_VISUAL_ID => {
                if self.alpha > 0 {
                    1
                } else {
                    2
                }
            }
            e::NATIVE_VISUAL_TYPE => e::NONE,
            e::SURFACE_TYPE => e::WINDOW_BIT | e::PBUFFER_BIT,
            e::BIND_TO_TEXTURE_RGB | e::BIND_TO_TEXTURE_RGBA => 0,
            e::MIN_SWAP_INTERVAL => 0,
            e::MAX_SWAP_INTERVAL => 1,
            e::COLOR_BUFFER_TYPE => e::RGB_BUFFER,
            e::RENDERABLE_TYPE | e::CONFORMANT => {
                e::OPENGL_BIT | e::OPENGL_ES_BIT | e::OPENGL_ES2_BIT | e::OPENGL_ES3_BIT
            }
            e::RECORDABLE_ANDROID => 0,
            e::FRAMEBUFFER_TARGET_ANDROID => 1,
            _ => return None,
        })
    }

    fn matches(&self, requested: &[(i32, i32)]) -> bool {
        requested.iter().all(|&(name, value)| {
            if value == -1 {
                return true; // EGL_DONT_CARE
            }
            match name {
                e::BUFFER_SIZE | e::RED_SIZE | e::GREEN_SIZE | e::BLUE_SIZE | e::ALPHA_SIZE | e::DEPTH_SIZE
                | e::STENCIL_SIZE | e::SAMPLES | e::SAMPLE_BUFFERS => self.attribute(name).is_some_and(|v| v >= value),
                e::SURFACE_TYPE | e::RENDERABLE_TYPE | e::CONFORMANT => {
                    self.attribute(name).is_some_and(|v| v & value == value)
                }
                e::CONFIG_ID => self.id == value,
                e::NATIVE_VISUAL_ID | e::MATCH_NATIVE_PIXMAP | e::NATIVE_VISUAL_TYPE => true,
                e::LEVEL | e::COLOR_BUFFER_TYPE => self.attribute(name) == Some(value),
                _ => true,
            }
        })
    }

    fn depth_format(&self, gpu: &Gpu) -> Option<wgpu::TextureFormat> {
        match (self.depth, self.stencil) {
            (0, 0) => None,
            (_, 0) => Some(wgpu::TextureFormat::Depth32Float),
            _ => Some(if gpu.has(wgpu::Features::DEPTH32FLOAT_STENCIL8) {
                wgpu::TextureFormat::Depth32FloatStencil8
            } else {
                wgpu::TextureFormat::Depth24PlusStencil8
            }),
        }
    }
}

fn config_of(handle: EGLConfig) -> Option<Config> {
    CONFIGS.iter().copied().find(|c| c.id as usize == handle as usize)
}

struct WindowSurface {
    window: *mut c_void,
    surface: wgpu::Surface<'static>,
    configuration: wgpu::SurfaceConfiguration,
}

struct SurfaceData {
    config: Config,
    framebuffer: DefaultFramebuffer,
    window: Option<WindowSurface>,
}

// SAFETY: the native window pointer is only used through thread-safe NDK calls.
unsafe impl Send for SurfaceData {}

struct SurfaceObject(Mutex<SurfaceData>);

struct ContextObject {
    gl: ContextRef,
    config: i32,
}

#[derive(Default)]
struct Registry {
    contexts: FxHashSet<usize>,
    surfaces: FxHashSet<usize>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

#[derive(Clone, Copy, Default)]
struct Current {
    context: usize,
    draw: usize,
    read: usize,
}

thread_local! {
    static ERROR: Cell<i32> = const { Cell::new(e::SUCCESS) };
    static CURRENT: RefCell<Current> = RefCell::new(Current::default());
    static API: Cell<u32> = const { Cell::new(e::OPENGL_ES_API) };
}

fn fail<T>(error: i32, value: T) -> T {
    ERROR.with(|c| c.set(error));
    log::debug!("EGL error {error:#x}");
    value
}

fn ok<T>(value: T) -> T {
    ERROR.with(|c| c.set(e::SUCCESS));
    value
}

fn registry<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    f(REGISTRY.lock().get_or_insert_with(Default::default))
}

/// # Safety
/// The pointer must come from `eglCreate*Surface` and not have been destroyed.
unsafe fn surface_ref<'a>(handle: EGLSurface) -> Option<&'a SurfaceObject> {
    registry(|r| r.surfaces.contains(&(handle as usize))).then(|| &*(handle as *const SurfaceObject))
}

unsafe fn context_ref<'a>(handle: EGLContext) -> Option<&'a ContextObject> {
    registry(|r| r.contexts.contains(&(handle as usize))).then(|| &*(handle as *const ContextObject))
}

fn valid_display(dpy: EGLDisplay) -> bool {
    dpy as usize == DISPLAY
}

unsafe fn attributes(list: *const EGLint) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    if list.is_null() {
        return out;
    }
    let mut i = 0;
    loop {
        let name = list.add(i).read();
        if name == e::NONE || out.len() > 64 {
            break;
        }
        out.push((name, list.add(i + 1).read()));
        i += 2;
    }
    out
}

/// Size of an `ANativeWindow`.
fn window_size(window: *mut c_void) -> Option<(u32, u32)> {
    type GetSize = unsafe extern "C" fn(*mut c_void) -> i32;
    static FUNCTIONS: std::sync::OnceLock<Option<(GetSize, GetSize)>> = std::sync::OnceLock::new();
    let functions = FUNCTIONS.get_or_init(|| {
        // SAFETY: the NDK functions have these signatures.
        unsafe {
            let lib = libloading::Library::new("libandroid.so").ok()?;
            let width = *lib.get::<GetSize>(b"ANativeWindow_getWidth\0").ok()?;
            let height = *lib.get::<GetSize>(b"ANativeWindow_getHeight\0").ok()?;
            std::mem::forget(lib);
            Some((width, height))
        }
    });
    let (width, height) = (*functions)?;
    // SAFETY: `window` is the live ANativeWindow given to eglCreateWindowSurface.
    let (w, h) = unsafe { (width(window), height(window)) };
    (w > 0 && h > 0).then_some((w as u32, h as u32))
}

#[cfg(target_os = "android")]
fn create_wgpu_surface(gpu: &Gpu, window: *mut c_void) -> Option<wgpu::Surface<'static>> {
    use raw_window_handle::{AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle};
    let handle = AndroidNdkWindowHandle::new(std::ptr::NonNull::new(window)?);
    // SAFETY: the window outlives the EGL surface, as EGL requires.
    let surface = unsafe {
        gpu.instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Android(AndroidDisplayHandle::new())),
            raw_window_handle: RawWindowHandle::AndroidNdk(handle),
        })
    };
    surface.map_err(|e| log::error!("surface creation failed: {e}")).ok()
}

#[cfg(not(target_os = "android"))]
fn create_wgpu_surface(_gpu: &Gpu, _window: *mut c_void) -> Option<wgpu::Surface<'static>> {
    log::error!("window surfaces are only supported on Android");
    None
}

fn configure_window(gpu: &Gpu, surface: &wgpu::Surface<'static>, width: u32, height: u32, interval: i32) -> Option<wgpu::SurfaceConfiguration> {
    let caps = surface.get_capabilities(&gpu.adapter);
    let format = [wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Bgra8Unorm]
        .into_iter()
        .find(|f| caps.formats.contains(f))
        .or_else(|| caps.formats.first().copied())?;
    let present_mode = if interval == 0 {
        [wgpu::PresentMode::Mailbox, wgpu::PresentMode::Immediate]
            .into_iter()
            .find(|m| caps.present_modes.contains(m))
            .unwrap_or(wgpu::PresentMode::Fifo)
    } else {
        wgpu::PresentMode::Fifo
    };
    let alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
        wgpu::CompositeAlphaMode::Opaque
    } else {
        caps.alpha_modes.first().copied().unwrap_or(wgpu::CompositeAlphaMode::Auto)
    };
    let view_formats = if format != format.remove_srgb_suffix() {
        vec![format.remove_srgb_suffix()]
    } else {
        Vec::new()
    };
    let configuration = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        color_space: wgpu::SurfaceColorSpace::Auto,
        width,
        height,
        present_mode,
        desired_maximum_frame_latency: 2,
        alpha_mode,
        view_formats,
    };
    surface.configure(&gpu.device, &configuration);
    Some(configuration)
}

/// Shows the back buffer of `data` (the current context's default framebuffer).
fn present(c: &mut Context, data: &mut SurfaceData) {
    let gpu = c.gpu.clone();
    let Some(window) = &mut data.window else {
        c.frame.submit();
        c.caches.end_frame();
        return;
    };
    let texture = match window.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Some(t),
        wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
            window.surface.configure(&gpu.device, &window.configuration);
            match window.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Some(t),
                _ => None,
            }
        }
        _ => None,
    };
    if let (Some(texture), Some((_, source))) = (&texture, &data.framebuffer.color) {
        let format = window.configuration.format.remove_srgb_suffix();
        let target = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(format),
            ..Default::default()
        });
        let (w, h) = (data.framebuffer.width, data.framebuffer.height);
        let (tw, th) = (window.configuration.width, window.configuration.height);
        let source = source.clone();
        let Context { blitter, frame, .. } = c;
        blitter.blit(
            frame,
            Blit {
                source: &source,
                kind: SourceKind::Sampled,
                target: &target,
                target_format: format,
                depth_slice: None,
                target_size: (tw, th),
                src: [0.0, 0.0, w as f32, h as f32],
                // GL row 0 is the bottom of the screen.
                dst: [0.0, th as f32, tw as f32, 0.0],
                linear: (w, h) != (tw, th),
                scissor: None,
            },
        );
    }
    c.frame.submit();
    if let Some(texture) = texture {
        gpu.queue.present(texture);
    }
    // Follow window size changes (rotation, split screen, resolution scale).
    if let Some((width, height)) = window_size(window.window) {
        if (width, height) != (window.configuration.width, window.configuration.height) {
            window.configuration.width = width;
            window.configuration.height = height;
            window.surface.configure(&gpu.device, &window.configuration);
            resize(&gpu, data, width, height);
            attach(c, data);
        }
    }
    c.caches.end_frame();
}

fn resize(gpu: &Gpu, data: &mut SurfaceData, width: u32, height: u32) {
    let depth = data.config.depth_format(gpu);
    data.framebuffer = DefaultFramebuffer::new(&gpu.device, width, height, depth);
}

/// Makes a surface the context's default framebuffer.
fn attach(c: &mut Context, data: &SurfaceData) {
    c.frame.end_pass();
    let (draw_buffer, read_buffer) = (c.default_fb.draw_buffer, c.default_fb.read_buffer);
    c.default_fb = data.framebuffer.clone();
    c.default_fb.draw_buffer = draw_buffer;
    c.default_fb.read_buffer = read_buffer;
    if !c.had_surface {
        c.had_surface = true;
        let size = [0, 0, data.framebuffer.width as i32, data.framebuffer.height as i32];
        c.state.viewport = size;
        c.state.scissor = size;
    }
}

fn create_surface(dpy: EGLDisplay, config: EGLConfig, make: impl FnOnce(&Gpu, Config) -> Option<SurfaceData>) -> EGLSurface {
    if !valid_display(dpy) {
        return fail(e::BAD_DISPLAY, std::ptr::null());
    }
    let Some(config) = config_of(config) else {
        return fail(e::BAD_CONFIG, std::ptr::null());
    };
    let Some(gpu) = device::gpu() else {
        return fail(e::NOT_INITIALIZED, std::ptr::null());
    };
    let Some(data) = make(&gpu, config) else {
        return fail(e::BAD_ALLOC, std::ptr::null());
    };
    let handle = Box::into_raw(Box::new(SurfaceObject(Mutex::new(data)))) as usize;
    registry(|r| r.surfaces.insert(handle));
    ok(handle as EGLSurface)
}

#[no_mangle]
pub extern "C" fn eglGetError() -> EGLint {
    ERROR.with(|c| c.replace(e::SUCCESS))
}

#[no_mangle]
pub extern "C" fn eglGetDisplay(_display_id: *const c_void) -> EGLDisplay {
    ok(DISPLAY as EGLDisplay)
}

#[no_mangle]
pub extern "C" fn eglGetPlatformDisplay(_platform: u32, _native: *const c_void, _attribs: *const isize) -> EGLDisplay {
    ok(DISPLAY as EGLDisplay)
}

#[no_mangle]
pub extern "C" fn eglGetPlatformDisplayEXT(_platform: u32, _native: *const c_void, _attribs: *const EGLint) -> EGLDisplay {
    ok(DISPLAY as EGLDisplay)
}

#[no_mangle]
pub unsafe extern "C" fn eglInitialize(dpy: EGLDisplay, major: *mut EGLint, minor: *mut EGLint) -> EGLBoolean {
    if !valid_display(dpy) {
        return fail(e::BAD_DISPLAY, FALSE);
    }
    crate::logger::init();
    if device::gpu().is_none() {
        return fail(e::NOT_INITIALIZED, FALSE);
    }
    if !major.is_null() {
        major.write(1);
    }
    if !minor.is_null() {
        minor.write(5);
    }
    ok(TRUE)
}

#[no_mangle]
pub extern "C" fn eglTerminate(dpy: EGLDisplay) -> EGLBoolean {
    if valid_display(dpy) {
        ok(TRUE)
    } else {
        fail(e::BAD_DISPLAY, FALSE)
    }
}

#[no_mangle]
pub extern "C" fn eglQueryString(dpy: EGLDisplay, name: EGLint) -> *const c_char {
    let s: &[u8] = match name {
        e::VENDOR => b"RustGL\0",
        e::VERSION => b"1.5 RustGL\0",
        e::CLIENT_APIS => b"OpenGL OpenGL_ES\0",
        e::EXTENSIONS => {
            if dpy.is_null() {
                b"EGL_EXT_client_extensions EGL_EXT_platform_base EGL_KHR_client_get_all_proc_addresses\0"
            } else {
                b"EGL_KHR_create_context EGL_KHR_surfaceless_context\0"
            }
        }
        _ => return fail(e::BAD_PARAMETER, std::ptr::null()),
    };
    ok(s.as_ptr().cast())
}

#[no_mangle]
pub unsafe extern "C" fn eglGetConfigs(dpy: EGLDisplay, configs: *mut EGLConfig, size: EGLint, count: *mut EGLint) -> EGLBoolean {
    if !valid_display(dpy) || count.is_null() {
        return fail(e::BAD_PARAMETER, FALSE);
    }
    write_configs(CONFIGS.iter(), configs, size, count);
    ok(TRUE)
}

unsafe fn write_configs<'a>(
    matching: impl Iterator<Item = &'a Config>,
    configs: *mut EGLConfig,
    size: EGLint,
    count: *mut EGLint,
) {
    let mut n = 0;
    for config in matching {
        if !configs.is_null() {
            if n >= size {
                break;
            }
            configs.add(n as usize).write(config.id as usize as EGLConfig);
        }
        n += 1;
    }
    count.write(n);
}

#[no_mangle]
pub unsafe extern "C" fn eglChooseConfig(
    dpy: EGLDisplay,
    attrib_list: *const EGLint,
    configs: *mut EGLConfig,
    size: EGLint,
    count: *mut EGLint,
) -> EGLBoolean {
    if !valid_display(dpy) {
        return fail(e::BAD_DISPLAY, FALSE);
    }
    if count.is_null() {
        return fail(e::BAD_PARAMETER, FALSE);
    }
    let requested = attributes(attrib_list);
    write_configs(CONFIGS.iter().filter(|c| c.matches(&requested)), configs, size, count);
    ok(TRUE)
}

#[no_mangle]
pub unsafe extern "C" fn eglGetConfigAttrib(dpy: EGLDisplay, config: EGLConfig, attribute: EGLint, value: *mut EGLint) -> EGLBoolean {
    if !valid_display(dpy) {
        return fail(e::BAD_DISPLAY, FALSE);
    }
    let Some(config) = config_of(config) else {
        return fail(e::BAD_CONFIG, FALSE);
    };
    match config.attribute(attribute) {
        Some(v) if !value.is_null() => {
            value.write(v);
            ok(TRUE)
        }
        _ => fail(e::BAD_ATTRIBUTE, FALSE),
    }
}

#[no_mangle]
pub extern "C" fn eglBindAPI(api: u32) -> EGLBoolean {
    if api == e::OPENGL_API || api == e::OPENGL_ES_API {
        API.with(|a| a.set(api));
        ok(TRUE)
    } else {
        fail(e::BAD_PARAMETER, FALSE)
    }
}

#[no_mangle]
pub extern "C" fn eglQueryAPI() -> u32 {
    API.with(Cell::get)
}

/// Negotiates an OpenGL context version in the supported range 2.0–4.6.
/// Defaults to 4.0 compatibility when no version attributes are given.
#[no_mangle]
pub unsafe extern "C" fn eglCreateContext(
    dpy: EGLDisplay,
    config: EGLConfig,
    share_context: EGLContext,
    attrib_list: *const EGLint,
) -> EGLContext {
    if !valid_display(dpy) {
        return fail(e::BAD_DISPLAY, std::ptr::null());
    }
    // EGL_NO_CONFIG_KHR is allowed.
    let config = config_of(config).unwrap_or(CONFIGS[0]);
    let share = if share_context.is_null() {
        None
    } else {
        match context_ref(share_context) {
            Some(c) => Some(c.gl.lock().shared.clone()),
            None => return fail(e::BAD_CONTEXT, std::ptr::null()),
        }
    };
    let Some(gpu) = device::gpu() else {
        return fail(e::NOT_INITIALIZED, std::ptr::null());
    };
    let requested = attributes(attrib_list);
    let mut major = 4u32;
    let mut minor = 0u32;
    let mut profile = gl::CONTEXT_COMPATIBILITY_PROFILE_BIT;
    for (name, value) in &requested {
        let v = *value;
        match *name {
            e::CONTEXT_MAJOR_VERSION => major = v.max(0) as u32,
            e::CONTEXT_MINOR_VERSION => minor = v.max(0) as u32,
            e::CONTEXT_OPENGL_PROFILE_MASK => {
                if v & e::CONTEXT_OPENGL_CORE_MASK as i32 != 0 {
                    profile = gl::CONTEXT_CORE_PROFILE_BIT;
                } else {
                    profile = gl::CONTEXT_COMPATIBILITY_PROFILE_BIT;
                }
            }
            _ => {}
        }
    }
    // Clamp to supported range 2.0–4.6.
    major = major.clamp(2, 4);
    if major == 4 {
        minor = minor.clamp(0, 6);
    } else {
        minor = minor.clamp(0, 9);
    }
    let gl = std::sync::Arc::new(Mutex::new(Context::new(
        gpu,
        share,
        (major, minor),
        profile,
    )));
    let handle = Box::into_raw(Box::new(ContextObject { gl, config: config.id })) as usize;
    registry(|r| r.contexts.insert(handle));
    ok(handle as EGLContext)
}

#[no_mangle]
pub unsafe extern "C" fn eglDestroyContext(dpy: EGLDisplay, context: EGLContext) -> EGLBoolean {
    if !valid_display(dpy) {
        return fail(e::BAD_DISPLAY, FALSE);
    }
    if !registry(|r| r.contexts.remove(&(context as usize))) {
        return fail(e::BAD_CONTEXT, FALSE);
    }
    // A current context stays alive through the thread's reference.
    drop(Box::from_raw(context as *mut ContextObject));
    ok(TRUE)
}

#[no_mangle]
pub unsafe extern "C" fn eglCreateWindowSurface(
    dpy: EGLDisplay,
    config: EGLConfig,
    window: *mut c_void,
    _attrib_list: *const EGLint,
) -> EGLSurface {
    if window.is_null() {
        return fail(e::BAD_NATIVE_WINDOW, std::ptr::null());
    }
    create_surface(dpy, config, |gpu, config| {
        let (width, height) = window_size(window).unwrap_or((1, 1));
        let surface = create_wgpu_surface(gpu, window)?;
        let configuration = configure_window(gpu, &surface, width, height, 1)?;
        Some(SurfaceData {
            config,
            framebuffer: DefaultFramebuffer::new(&gpu.device, width, height, config.depth_format(gpu)),
            window: Some(WindowSurface {
                window,
                surface,
                configuration,
            }),
        })
    })
}

#[no_mangle]
pub unsafe extern "C" fn eglCreatePlatformWindowSurface(
    dpy: EGLDisplay,
    config: EGLConfig,
    window: *mut c_void,
    _attrib_list: *const isize,
) -> EGLSurface {
    eglCreateWindowSurface(dpy, config, window, std::ptr::null())
}

#[no_mangle]
pub unsafe extern "C" fn eglCreatePlatformWindowSurfaceEXT(
    dpy: EGLDisplay,
    config: EGLConfig,
    window: *mut c_void,
    attrib_list: *const EGLint,
) -> EGLSurface {
    eglCreateWindowSurface(dpy, config, window, attrib_list)
}

#[no_mangle]
pub unsafe extern "C" fn eglCreatePbufferSurface(dpy: EGLDisplay, config: EGLConfig, attrib_list: *const EGLint) -> EGLSurface {
    let requested = attributes(attrib_list);
    let get = |name| requested.iter().find(|a| a.0 == name).map_or(1, |a| a.1.clamp(1, 8192) as u32);
    let (width, height) = (get(e::WIDTH), get(e::HEIGHT));
    create_surface(dpy, config, |gpu, config| {
        Some(SurfaceData {
            config,
            framebuffer: DefaultFramebuffer::new(&gpu.device, width, height, config.depth_format(gpu)),
            window: None,
        })
    })
}

#[no_mangle]
pub extern "C" fn eglCreatePixmapSurface(_dpy: EGLDisplay, _config: EGLConfig, _pixmap: *const c_void, _attribs: *const EGLint) -> EGLSurface {
    fail(e::BAD_MATCH, std::ptr::null())
}

#[no_mangle]
pub unsafe extern "C" fn eglDestroySurface(dpy: EGLDisplay, surface: EGLSurface) -> EGLBoolean {
    if !valid_display(dpy) {
        return fail(e::BAD_DISPLAY, FALSE);
    }
    if !registry(|r| r.surfaces.remove(&(surface as usize))) {
        return fail(e::BAD_SURFACE, FALSE);
    }
    drop(Box::from_raw(surface as *mut SurfaceObject));
    ok(TRUE)
}

#[no_mangle]
pub unsafe extern "C" fn eglQuerySurface(dpy: EGLDisplay, surface: EGLSurface, attribute: EGLint, value: *mut EGLint) -> EGLBoolean {
    if !valid_display(dpy) {
        return fail(e::BAD_DISPLAY, FALSE);
    }
    let Some(object) = surface_ref(surface) else {
        return fail(e::BAD_SURFACE, FALSE);
    };
    if value.is_null() {
        return fail(e::BAD_PARAMETER, FALSE);
    }
    let data = object.0.lock();
    let (width, height) = data
        .window
        .as_ref()
        .and_then(|w| window_size(w.window))
        .unwrap_or((data.framebuffer.width, data.framebuffer.height));
    let v = match attribute {
        e::WIDTH => width as i32,
        e::HEIGHT => height as i32,
        e::CONFIG_ID => data.config.id,
        e::RENDER_BUFFER => e::BACK_BUFFER,
        e::SWAP_BEHAVIOR => e::BUFFER_DESTROYED,
        e::LARGEST_PBUFFER => 0,
        e::HORIZONTAL_RESOLUTION | e::VERTICAL_RESOLUTION | e::PIXEL_ASPECT_RATIO => -1,
        e::TEXTURE_FORMAT | e::TEXTURE_TARGET => e::NO_TEXTURE,
        _ => return fail(e::BAD_ATTRIBUTE, FALSE),
    };
    value.write(v);
    ok(TRUE)
}

#[no_mangle]
pub extern "C" fn eglSurfaceAttrib(_dpy: EGLDisplay, _surface: EGLSurface, _attribute: EGLint, _value: EGLint) -> EGLBoolean {
    ok(TRUE)
}

#[no_mangle]
pub unsafe extern "C" fn eglMakeCurrent(dpy: EGLDisplay, draw: EGLSurface, read: EGLSurface, ctx: EGLContext) -> EGLBoolean {
    if !valid_display(dpy) {
        return fail(e::BAD_DISPLAY, FALSE);
    }
    let previous = CURRENT.with(|c| *c.borrow());
    let target = if ctx.is_null() {
        None
    } else {
        match context_ref(ctx) {
            Some(c) => Some(c.gl.clone()),
            None => return fail(e::BAD_CONTEXT, FALSE),
        }
    };
    let surface = if draw.is_null() {
        None
    } else {
        match surface_ref(draw) {
            Some(s) => Some(s),
            None => return fail(e::BAD_SURFACE, FALSE),
        }
    };
    if target.is_none() && surface.is_some() {
        return fail(e::BAD_MATCH, FALSE);
    }
    // Commands of the outgoing context must reach the GPU before another one runs.
    if let Some(old) = context::current() {
        if previous.context != ctx as usize || previous.draw != draw as usize {
            old.lock().frame.submit();
        }
    }
    if let (Some(gl), Some(surface)) = (&target, surface) {
        let data = surface.0.lock();
        attach(&mut gl.lock(), &data);
    }
    context::set_current(target);
    CURRENT.with(|c| {
        *c.borrow_mut() = Current {
            context: ctx as usize,
            draw: draw as usize,
            read: read as usize,
        }
    });
    ok(TRUE)
}

#[no_mangle]
pub extern "C" fn eglGetCurrentContext() -> EGLContext {
    CURRENT.with(|c| c.borrow().context as EGLContext)
}

#[no_mangle]
pub extern "C" fn eglGetCurrentSurface(readdraw: EGLint) -> EGLSurface {
    CURRENT.with(|c| {
        let c = c.borrow();
        match readdraw {
            e::DRAW => c.draw as EGLSurface,
            e::READ => c.read as EGLSurface,
            _ => fail(e::BAD_PARAMETER, std::ptr::null()),
        }
    })
}

#[no_mangle]
pub extern "C" fn eglGetCurrentDisplay() -> EGLDisplay {
    let current = CURRENT.with(|c| c.borrow().context);
    if current == 0 {
        std::ptr::null()
    } else {
        DISPLAY as EGLDisplay
    }
}

#[no_mangle]
pub unsafe extern "C" fn eglQueryContext(dpy: EGLDisplay, ctx: EGLContext, attribute: EGLint, value: *mut EGLint) -> EGLBoolean {
    if !valid_display(dpy) {
        return fail(e::BAD_DISPLAY, FALSE);
    }
    let Some(context) = context_ref(ctx) else {
        return fail(e::BAD_CONTEXT, FALSE);
    };
    let v = match attribute {
        e::CONFIG_ID => context.config,
        e::CONTEXT_CLIENT_TYPE => e::OPENGL_API as i32,
        e::CONTEXT_CLIENT_VERSION => 3,
        e::RENDER_BUFFER => e::BACK_BUFFER,
        _ => return fail(e::BAD_ATTRIBUTE, FALSE),
    };
    if !value.is_null() {
        value.write(v);
    }
    ok(TRUE)
}

#[no_mangle]
pub unsafe extern "C" fn eglSwapBuffers(dpy: EGLDisplay, surface: EGLSurface) -> EGLBoolean {
    if !valid_display(dpy) {
        return fail(e::BAD_DISPLAY, FALSE);
    }
    let Some(object) = surface_ref(surface) else {
        return fail(e::BAD_SURFACE, FALSE);
    };
    let Some(context) = context::current() else {
        return fail(e::BAD_CONTEXT, FALSE);
    };
    let mut context = context.lock();
    let mut data = object.0.lock();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| present(&mut context, &mut data)));
    if result.is_err() {
        return fail(e::BAD_SURFACE, FALSE);
    }
    ok(TRUE)
}

#[no_mangle]
pub unsafe extern "C" fn eglSwapInterval(dpy: EGLDisplay, interval: EGLint) -> EGLBoolean {
    if !valid_display(dpy) {
        return fail(e::BAD_DISPLAY, FALSE);
    }
    let draw = CURRENT.with(|c| c.borrow().draw);
    if let (Some(object), Some(gpu)) = (surface_ref(draw as EGLSurface), device::gpu()) {
        let mut data = object.0.lock();
        if let Some(window) = &mut data.window {
            let (w, h) = (window.configuration.width, window.configuration.height);
            if let Some(configuration) = configure_window(&gpu, &window.surface, w, h, interval) {
                window.configuration = configuration;
            }
        }
    }
    ok(TRUE)
}

#[no_mangle]
pub unsafe extern "C" fn eglReleaseThread() -> EGLBoolean {
    eglMakeCurrent(DISPLAY as EGLDisplay, std::ptr::null(), std::ptr::null(), std::ptr::null());
    ok(TRUE)
}

#[no_mangle]
pub extern "C" fn eglWaitClient() -> EGLBoolean {
    if let Some(context) = context::current() {
        context.lock().frame.finish();
    }
    ok(TRUE)
}

#[no_mangle]
pub extern "C" fn eglWaitGL() -> EGLBoolean {
    eglWaitClient()
}

#[no_mangle]
pub extern "C" fn eglWaitNative(_engine: EGLint) -> EGLBoolean {
    ok(TRUE)
}

#[no_mangle]
pub extern "C" fn eglCopyBuffers(_dpy: EGLDisplay, _surface: EGLSurface, _target: *const c_void) -> EGLBoolean {
    fail(e::BAD_MATCH, FALSE)
}

#[no_mangle]
pub extern "C" fn eglBindTexImage(_dpy: EGLDisplay, _surface: EGLSurface, _buffer: EGLint) -> EGLBoolean {
    fail(e::BAD_MATCH, FALSE)
}

#[no_mangle]
pub extern "C" fn eglReleaseTexImage(_dpy: EGLDisplay, _surface: EGLSurface, _buffer: EGLint) -> EGLBoolean {
    ok(TRUE)
}

#[no_mangle]
pub unsafe extern "C" fn eglGetProcAddress(name: *const c_char) -> *const c_void {
    if name.is_null() {
        return std::ptr::null();
    }
    CStr::from_ptr(name)
        .to_str()
        .ok()
        .and_then(crate::get_proc_address)
        .unwrap_or(std::ptr::null())
}

pub fn proc_address(name: &str) -> Option<*const c_void> {
    macro_rules! table {
        ($($f:ident),* $(,)?) => {
            match name {
                $(stringify!($f) => Some($f as *const () as *const c_void),)*
                _ => None,
            }
        };
    }
    table!(
        eglBindAPI, eglBindTexImage, eglChooseConfig, eglCopyBuffers, eglCreateContext, eglCreatePbufferSurface,
        eglCreatePixmapSurface, eglCreatePlatformWindowSurface, eglCreatePlatformWindowSurfaceEXT,
        eglCreateWindowSurface, eglDestroyContext, eglDestroySurface, eglGetConfigAttrib, eglGetConfigs,
        eglGetCurrentContext, eglGetCurrentDisplay, eglGetCurrentSurface, eglGetDisplay, eglGetError,
        eglGetPlatformDisplay, eglGetPlatformDisplayEXT, eglGetProcAddress, eglInitialize, eglMakeCurrent,
        eglQueryAPI, eglQueryContext, eglQueryString, eglQuerySurface, eglReleaseTexImage, eglReleaseThread,
        eglSurfaceAttrib, eglSwapBuffers, eglSwapInterval, eglTerminate, eglWaitClient, eglWaitGL, eglWaitNative,
    )
}
