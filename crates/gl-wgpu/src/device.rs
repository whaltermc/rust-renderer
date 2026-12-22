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
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    fn raw() -> RawWaker {
        static VTABLE: RawWakerVTable = RawWakerVTable::new(|_| raw(), |_| {}, |_| {}, |_| {});
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    // SAFETY: the vtable functions are all no-ops on a null pointer.
    let waker = unsafe { Waker::from_raw(raw()) };
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

/// `RUSTGL_BACKEND=vulkan|gles` restricts the choice (`RENDERER_BACKEND` belongs to the
/// other renderer implementation, whose launcher settings default to `gles`).
fn backends() -> wgpu::Backends {
    match std::env::var("RUSTGL_BACKEND").unwrap_or_default().to_ascii_lowercase().as_str() {
        "vulkan" | "vk" => wgpu::Backends::VULKAN,
        "gles" | "gl" => wgpu::Backends::GL,
        // Try Vulkan first for hardware acceleration on supported devices,
        // fall back to OpenGL (wgpu's GLES backend) on devices like Mali-G77
        // where Vulkan 1.2 / required extensions are missing.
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
    let adapter = block_on(instance.request_adapter(&options)).map_err(|e| format!("no adapter: {e}"))?;
    let features = adapter.features() & wanted_features();
    let limits = adapter.limits();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("RustGL"),
        required_features: features,
        required_limits: limits.clone(),
        default_queue: Default::default(),
        experimental_features: Default::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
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
