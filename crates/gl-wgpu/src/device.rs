//! The process-wide wgpu instance, adapter and device.

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use rustc_hash::FxHashMap;

pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub features: wgpu::Features,
    pub limits: wgpu::Limits,
    pub info: wgpu::AdapterInfo,
    next_id: AtomicU64,
    /// Cache of wgpu shader modules keyed by SPIR-V content hash.
    /// Avoids re-creating (and re-validating) identical shader modules on relink.
    pub shader_module_cache: Mutex<FxHashMap<u64, wgpu::ShaderModule>>,
    /// Cache of linked GLSL results keyed by source hash.
    /// Avoids re-running the GLSL linker on identical shader sources.
    pub linked_cache: Mutex<FxHashMap<u64, Arc<rustgl_glsl::Linked>>>,
    /// Cache of GLSL compile results keyed by (stage, source) hash.
    /// Avoids re-running rustgl_glsl::check on identical shader sources.
    pub compile_cache: Mutex<FxHashMap<u64, (bool, String)>>,
}

impl Gpu {
    /// Unique id for cache keys.
    pub fn id(&self) -> u64 {
        self.next_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    pub fn is_gles(&self) -> bool {
        self.info.backend == wgpu::Backend::Gl
    }

    pub fn has(&self, f: wgpu::Features) -> bool {
        self.features.contains(f)
    }
}

pub fn block_on<F: std::future::Future>(future: F) -> F::Output {
    block_on_timeout(future, None).expect("block_on without timeout never times out")
}

/// Spin-polls `future` to completion. With a deadline, returns `None` when the future
/// does not resolve in time — mobile drivers (notably Mali's Vulkan error scopes) can
/// leave wgpu futures unresolved, and an unbounded spin here freezes the whole game.
pub fn block_on_timeout<F: std::future::Future>(future: F, timeout: Option<std::time::Duration>) -> Option<F::Output> {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    fn raw() -> RawWaker {
        static VTABLE: RawWakerVTable = RawWakerVTable::new(|_| raw(), |_| {}, |_| {}, |_| {});
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    // SAFETY: the vtable functions are all no-ops on a null pointer.
    let waker = unsafe { Waker::from_raw(raw()) };
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    let start = std::time::Instant::now();
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
            return Some(v);
        }
        if let Some(timeout) = timeout {
            if start.elapsed() > timeout {
                return None;
            }
        }
        std::thread::yield_now();
    }
}

/// Deadline for one device-creation step (`request_adapter`, `request_device`,
/// an error-scope pop). A driver that does not answer within this window is
/// treated as wedged: boot surfaces an error (and falls back to another
/// backend) instead of freezing the game on the launcher splash forever.
const BOOT_STEP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Pops a validation error scope with a deadline. Mobile drivers (notably
/// Mali's Vulkan error scopes) can leave the scope future unresolved forever;
/// on timeout we log and continue as if no error occurred rather than
/// freezing the game.
pub(crate) fn pop_error_scope(scope: wgpu::ErrorScopeGuard) -> Option<wgpu::Error> {
    match block_on_timeout(scope.pop(), Some(BOOT_STEP_TIMEOUT)) {
        Some(error) => error,
        None => {
            log::warn!("error scope did not resolve in time; assuming no error");
            None
        }
    }
}

/// `RUSTGL_BACKEND=vulkan|gles` restricts the choice (`RENDERER_BACKEND` belongs to the
/// other renderer implementation, whose launcher settings default to `gles`).
fn backends() -> wgpu::Backends {
    match std::env::var("RUSTGL_BACKEND").unwrap_or_default().to_ascii_lowercase().as_str() {
        "vulkan" | "vk" => wgpu::Backends::VULKAN,
        "gles" | "gl" => wgpu::Backends::GL,
        // Android: OpenGL only. wgpu initializes the Vulkan driver eagerly inside
        // `Instance::new` (ICD load, vkCreateInstance) — before `request_adapter`
        // is ever polled — and half-working mobile Vulkan drivers (Mali pre-1.2,
        // PanVK, …) can wedge there without returning an error. That froze the
        // game on the launcher splash forever: no timeout can rescue a call we
        // never get to poll. The vendor GLES driver always works, and Vulkan
        // stays opt-in via RUSTGL_BACKEND=vulkan (waits are bounded below).
        #[cfg(target_os = "android")]
        _ => wgpu::Backends::GL,
        // Desktop: try Vulkan first, fall back to OpenGL (wgpu's GLES backend)
        // on devices where Vulkan 1.2 / required extensions are missing.
        #[cfg(not(target_os = "android"))]
        _ => wgpu::Backends::VULKAN | wgpu::Backends::GL,
    }
}

fn wanted_features() -> wgpu::Features {
    use wgpu::Features as F;
    F::TEXTURE_BINDING_ARRAY
        | F::POLYGON_MODE_LINE
        | F::POLYGON_MODE_POINT
        | F::DEPTH_CLIP_CONTROL
        | F::DEPTH32FLOAT_STENCIL8
        | F::TEXTURE_COMPRESSION_BC
        | F::ADDRESS_MODE_CLAMP_TO_BORDER
        | F::ADDRESS_MODE_CLAMP_TO_ZERO
        | F::TEXTURE_FORMAT_16BIT_NORM
        | F::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
        | F::RG11B10UFLOAT_RENDERABLE
        | F::FLOAT32_FILTERABLE
        | F::FLOAT32_BLENDABLE
        | F::CLIP_DISTANCES
        | F::TIMESTAMP_QUERY
        | F::TIMESTAMP_QUERY_INSIDE_ENCODERS
        | F::DUAL_SOURCE_BLENDING
        | F::TEXTURE_COMPONENT_SWIZZLE
        | F::INDIRECT_FIRST_INSTANCE
        | F::VERTEX_WRITABLE_STORAGE
        | F::PRIMITIVE_INDEX
}

fn create() -> Result<Gpu, String> {
    crate::logger::init();
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = backends();
    let instance = wgpu::Instance::new(descriptor);
    let options = wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    };
    // Bounded: a driver that never answers must surface as an error (so boot
    // can fail cleanly or fall back) instead of spinning here forever.
    let adapter = block_on_timeout(instance.request_adapter(&options), Some(BOOT_STEP_TIMEOUT))
        .ok_or("no adapter: request_adapter never completed (driver wedged?)")?
        .map_err(|e| format!("no adapter: {e}"))?;
    let features = adapter.features() & wanted_features();
    let limits = adapter.limits();
    let (device, queue) = block_on_timeout(
        adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("RustGL"),
            required_features: features,
            required_limits: limits.clone(),
            default_queue: Default::default(),
            experimental_features: Default::default(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }),
        Some(BOOT_STEP_TIMEOUT),
    )
    .ok_or("request_device never completed (driver wedged?)")?
    .map_err(|e| format!("request_device: {e}"))?;
    // wgpu panics on validation errors by default; report them instead.
    device.on_uncaptured_error(Arc::new(|e: wgpu::Error| log::error!("wgpu: {e}")));
    let info = adapter.get_info();
    log::info!("adapter {} ({:?})", info.name, info.backend);
    Ok(Gpu {
        instance,
        adapter,
        device,
        queue,
        features,
        limits,
        info,
        next_id: AtomicU64::new(1),
        shader_module_cache: Mutex::new(FxHashMap::default()),
        linked_cache: Mutex::new(FxHashMap::default()),
        compile_cache: Mutex::new(FxHashMap::default()),
    })
}

/// The shared device, created on first use.
pub fn gpu() -> Option<Arc<Gpu>> {
    static GPU: OnceLock<Option<Arc<Gpu>>> = OnceLock::new();
    GPU.get_or_init(|| match create() {
        Ok(g) => Some(Arc::new(g)),
        Err(e) => {
            log::error!("{e}");
            None
        }
    })
    .clone()
}
