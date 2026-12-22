//! GL contexts, share groups and the current-context binding.

use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

use parking_lot::Mutex;
use rustc_hash::FxHashSet;

use crate::blit::Blitter;
use crate::buffer::Buffer;
use crate::compat::{Compat, DisplayList};
use crate::consts as gl;
use crate::device::Gpu;
use crate::draw::DrawCaches;
use crate::framebuffer::{DefaultFramebuffer, Framebuffer, Renderbuffer};
use crate::objects::Names;
use crate::pass::Frame;
use crate::program::ShaderProgramObject;
use crate::query::{Query, SyncObject};
use crate::state::State;
use crate::texture::{SamplerObject, Texture};
use crate::vertex::Vao;

/// Objects shared between the contexts of a share group.
#[derive(Default)]
pub struct Shared {
    pub buffers: Names<Buffer>,
    pub textures: Names<Texture>,
    pub renderbuffers: Names<Renderbuffer>,
    pub samplers: Names<SamplerObject>,
    /// Shaders and programs share one name space.
    pub programs: Names<ShaderProgramObject>,
    pub syncs: rustc_hash::FxHashMap<usize, SyncObject>,
    pub next_sync: usize,
    pub lists: rustc_hash::FxHashMap<u32, DisplayList>,
}

pub struct Context {
    pub gpu: Arc<Gpu>,
    pub shared: Arc<Mutex<Shared>>,
    pub state: State,
    pub vaos: Names<Vao>,
    pub default_vao: Vao,
    pub fbos: Names<Framebuffer>,
    pub queries: Names<Query>,
    pub default_fb: DefaultFramebuffer,
    pub frame: Frame,
    pub caches: DrawCaches,
    pub compat: Compat,
    pub blitter: Blitter,
    /// Result of the last proxy texture query: (width, height, depth, internal format).
    pub proxy_image: (i32, i32, i32, u32),
    pub error: u32,
    /// Set when a surface was bound for the first time (initialises viewport and scissor).
    pub had_surface: bool,
    /// Negotiated OpenGL version (major, minor). Supported range: 2.0–4.6.
    pub gl_version: (u32, u32),
    /// Negotiated GLSL version (major, minor).
    pub glsl_version: (u32, u32),
    /// Context profile mask (COMPATIBILITY or CORE).
    pub profile: u32,
}

impl Context {
    pub fn new(
        gpu: Arc<Gpu>,
        share: Option<Arc<Mutex<Shared>>>,
        version: (u32, u32),
        profile: u32,
    ) -> Self {
        let shared = share.unwrap_or_default();
        let (glsl_major, glsl_minor) = glsl_version_for_gl_version(version.0, version.1);
        Self {
            frame: Frame::new(gpu.clone()),
            caches: DrawCaches::new(&gpu),
            gpu,
            shared,
            state: State::default(),
            vaos: Names::default(),
            default_vao: Vao::default(),
            fbos: Names::default(),
            queries: Names::default(),
            default_fb: DefaultFramebuffer::default(),
            compat: Compat::default(),
            blitter: Blitter::default(),
            proxy_image: (0, 0, 0, 0),
            error: gl::NO_ERROR,
            had_surface: false,
            gl_version: version,
            glsl_version: (glsl_major, glsl_minor),
            profile,
        }
    }

    pub fn set_error(&mut self, e: u32) {
        if self.error == gl::NO_ERROR {
            self.error = e;
            log::debug!("GL error {e:#06x}");
        }
    }

    pub fn vao(&self) -> &Vao {
        match self.state.vao {
            0 => &self.default_vao,
            n => match self.vaos.get(n) {
                Some(v) => v,
                None => {
                    warn_missing_vao(n);
                    &self.default_vao
                }
            },
        }
    }

    pub fn vao_mut(&mut self) -> &mut Vao {
        let n = self.state.vao;
        if n != 0 && self.vaos.contains(n) {
            self.vaos.get_mut(n).expect("checked")
        } else {
            if n != 0 {
                warn_missing_vao(n);
            }
            &mut self.default_vao
        }
    }
}

/// Maps an OpenGL version to its corresponding GLSL version.
fn glsl_version_for_gl_version(major: u32, minor: u32) -> (u32, u32) {
    match (major, minor) {
        (2, 0) => (1, 10),
        (2, 1) => (1, 20),
        (3, 0) => (1, 30),
        (3, 1) => (1, 40),
        (3, 2) => (1, 50),
        (3, 3) => (3, 30),
        (4, 0) => (4, 00),
        (4, 1) => (4, 10),
        (4, 2) => (4, 20),
        (4, 3) => (4, 30),
        (4, 4) => (4, 40),
        (4, 5) => (4, 50),
        (4, 6) => (4, 60),
        _ => (4, 00),
    }
}

pub type ContextRef = Arc<Mutex<Context>>;

/// Logs each unknown VAO name once: binding a name this context never
/// generated falls back to the empty default VAO, which silently drops draws.
fn warn_missing_vao(n: u32) {
    static SEEN: std::sync::Mutex<Option<rustc_hash::FxHashSet<u32>>> = std::sync::Mutex::new(None);
    if SEEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Default::default)
        .insert(n)
    {
        log::warn!("VAO {n} is not generated in this context; using the empty default VAO");
    }
}

thread_local! {
    static CURRENT: RefCell<Option<ContextRef>> = const { RefCell::new(None) };
}

pub fn set_current(context: Option<ContextRef>) {
    CURRENT.with(|c| *c.borrow_mut() = context);
}

pub fn current() -> Option<ContextRef> {
    CURRENT.with(|c| c.borrow().clone())
}

fn panic_message(e: &(dyn std::any::Any + Send)) -> &str {
    e.downcast_ref::<&str>()
        .copied()
        .or_else(|| e.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown panic")
}

/// Runs `f` on the current context. GL calls without a context are ignored, and panics are
/// contained so they never unwind into the application.
pub fn with<R>(default: R, f: impl FnOnce(&mut Context, &mut Shared) -> R) -> R {
    CURRENT.with(|current| {
        let current = current.borrow();
        let Some(context) = current.as_ref() else {
            return default;
        };
        let mut context = context.lock();
        let shared = context.shared.clone();
        let mut shared = shared.lock();
        match catch_unwind(AssertUnwindSafe(|| f(&mut context, &mut shared))) {
            Ok(r) => r,
            Err(e) => {
                log::error!("panic in GL call: {}", panic_message(e.as_ref()));
                default
            }
        }
    })
}

/// Logs the first call of each entry point that has no implementation.
pub fn unimplemented_call(name: &'static str) -> usize {
    static SEEN: Mutex<Option<FxHashSet<&'static str>>> = Mutex::new(None);
    if SEEN.lock().get_or_insert_with(Default::default).insert(name) {
        log::warn!("{name} is not implemented; call ignored");
    }
    0
}
