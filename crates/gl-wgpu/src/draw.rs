//! Draw calls: resolve GL state into a pipeline, bind groups and vertex/index buffers.

use std::hash::{Hash, Hasher};
use std::num::NonZeroU64;

use rustc_hash::{FxHashMap, FxHasher};
use rustgl_glsl::{SamplerDim, SamplerInfo};

use crate::buffer::padded_size;
use crate::consts as gl;
use crate::context::{Context, Shared};
use crate::device::Gpu;
use crate::framebuffer::{self, Targets};
use crate::pass::BUFFER_USAGES;
use crate::indices;
use crate::program::{Executable, ShaderProgramObject};
use crate::state::{Blend, State, Stencil};
use crate::texture::{self, SamplerParams};
use crate::vertex::{self, AttribFormat, InputKind};

#[derive(Clone, Copy, Debug)]
pub enum Indices {
    Arrays { first: u32 },
    /// Offset into the bound element array buffer.
    Elements { ty: u32, offset: usize },
    Client { ty: u32, ptr: *const u8 },
}

#[derive(Clone, Copy, Debug)]
pub struct DrawCall {
    pub mode: u32,
    pub count: u32,
    pub indices: Indices,
    pub base_vertex: i32,
    pub instances: u32,
}

/// Bind group and pipeline layouts for one combination of sampled texture types.
pub struct Layouts {
    pub id: u64,
    pub groups: Vec<Option<wgpu::BindGroupLayout>>,
    pub pipeline_layout: wgpu::PipelineLayout,
    /// Number of leading uniform entries that use dynamic offsets.
    pub dynamic: usize,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct VertexLayout {
    stride: u64,
    step: wgpu::VertexStepMode,
    attributes: Vec<wgpu::VertexAttribute>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PipelineKey {
    layout: u64,
    topology: wgpu::PrimitiveTopology,
    strip_format: Option<wgpu::IndexFormat>,
    front_face: wgpu::FrontFace,
    cull: Option<wgpu::Face>,
    polygon_mode: wgpu::PolygonMode,
    unclipped_depth: bool,
    colors: Vec<Option<wgpu::ColorTargetState>>,
    depth: Option<wgpu::DepthStencilState>,
    samples: u32,
    mask: u32,
    alpha_to_coverage: bool,
    buffers: Vec<VertexLayout>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SampleKind {
    Float,
    Unfilterable,
    Sint,
    Uint,
    Depth,
}

#[derive(PartialEq, Eq, Hash)]
struct UniformKey {
    layout: u64,
    buffers: Vec<(wgpu::Buffer, u64, u64)>,
}

#[derive(PartialEq, Eq, Hash)]
struct TextureKey {
    layout: u64,
    entries: Vec<(wgpu::TextureView, wgpu::Sampler)>,
}

pub struct DrawCaches {
    uniforms: FxHashMap<UniformKey, (wgpu::BindGroup, u64)>,
    textures: FxHashMap<TextureKey, (wgpu::BindGroup, u64)>,
    samplers: FxHashMap<(SamplerParams, SampleKind), wgpu::Sampler>,
    dummies: FxHashMap<(wgpu::TextureViewDimension, SampleKind, bool), wgpu::TextureView>,
    /// Highest index of element buffer ranges: (version, offset, count, type, restart).
    ranges: FxHashMap<(u64, usize, u32, u32, Option<u32>), Option<u32>>,
    /// Cached converted vertex stream uploads: hash of source identity →
    /// (per-stream (buffer, offset, size), per-stream needed sizes).
    /// Avoids re-converting client/non-direct vertex attributes on every draw when the
    /// source data hasn't changed (common for static geometry drawn every frame).
    /// Buffers are dedicated (created via device.create_buffer) so they persist across
    /// frames; they are updated only when the source hash changes.
    converted_streams: FxHashMap<u64, (Vec<(wgpu::Buffer, u64, u64)>, Vec<u64>)>,
    /// Geometry conversion: hidden buffer slot → hash key currently stored in that slot
    /// (see expand_geometry). Only skipping upload when the *slot itself* holds this exact
    /// key prevents a second draw from overwriting the slot and causing stale replays.
    pub geom_expanded: FxHashMap<u32, u64>,
    atomics: Option<wgpu::Buffer>,
    frame: u64,
}

impl DrawCaches {
    pub fn new(_gpu: &Gpu) -> Self {
        Self {
            uniforms: Default::default(),
            textures: Default::default(),
            samplers: Default::default(),
            dummies: Default::default(),
            ranges: Default::default(),
            converted_streams: Default::default(),
            geom_expanded: Default::default(),
            atomics: None,
            frame: 0,
        }
    }

    /// Drops bind groups that were not used recently (they keep textures alive).
    pub fn end_frame(&mut self) {
        self.frame += 1;
        let oldest = self.frame.saturating_sub(3);
        self.uniforms.retain(|_, v| v.1 >= oldest);
        self.textures.retain(|_, v| v.1 >= oldest);
        if self.ranges.len() > 20_000 {
            self.ranges.clear();
        }
        if self.samplers.len() > 1000 {
            self.samplers.clear();
        }
        // Bound converted-stream cache memory across chunk reloads and world changes.
        if self.converted_streams.len() > 512 {
            self.converted_streams.clear();
        }
    }

    /// Releases references to textures (after deletions).
    pub fn forget_textures(&mut self) {
        self.textures.clear();
    }
}

/// Entry point for every `glDraw*` call.
pub fn draw(c: &mut Context, s: &mut Shared, call: DrawCall) {
    if call.count == 0 || call.instances == 0 {
        return;
    }
    if indices::topology(call.mode, false).is_none() {
        c.set_error(gl::INVALID_ENUM);
        return;
    }
    c.frame.flush_if_large();
    c.frame.note_draw();
    let program = c.state.program;
    let result = if program != 0 {
        let exe = match s.programs.get_mut(program) {
            Some(ShaderProgramObject::Program(p)) => p.exe.take(),
            _ => None,
        };
        let Some(mut exe) = exe else {
            c.set_error(gl::INVALID_OPERATION);
            return;
        };
        crate::compat::update_builtins(c, &mut exe);
        let call = match expand_geometry(c, s, &exe, call) {
            Ok(call) => call,
            Err(e) => {
                c.set_error(e);
                return;
            }
        };
        let result = submit(c, s, &mut exe, call);
        if let Some(ShaderProgramObject::Program(p)) = s.programs.get_mut(program) {
            p.exe = Some(exe);
        }
        result
    } else {
        crate::compat::draw_fixed(c, s, call)
    };
    if let Err(e) = result {
        c.set_error(e);
    }
}

fn scissor_rect(state: &State, width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (0i64, 0i64, width as i64, height as i64);
    if state.enables.scissor_test {
        let [x, y, w, h] = state.scissor.map(i64::from);
        x0 = x0.max(x);
        y0 = y0.max(y);
        x1 = x1.min(x + w);
        y1 = y1.min(y + h);
    }
    (x1 > x0 && y1 > y0).then(|| (x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}

fn is_triangle_mode(mode: u32) -> bool {
    !matches!(mode, gl::POINTS | gl::LINES | gl::LINE_LOOP | gl::LINE_STRIP)
}

/// Draws with `exe`; errors are GL error codes.
pub fn submit(c: &mut Context, s: &mut Shared, exe: &mut Executable, call: DrawCall) -> Result<(), u32> {
    let Some(targets) = framebuffer::draw_targets(c, s) else {
        let status = framebuffer::status(c, s, gl::DRAW_FRAMEBUFFER);
        log::debug!("draw skipped: no draw targets (fbo status {status:#x})");
        return match status {
            gl::FRAMEBUFFER_COMPLETE => Ok(()),
            _ => Err(gl::INVALID_FRAMEBUFFER_OPERATION),
        };
    };
    if c.state.enables.rasterizer_discard {
        log::debug!("draw skipped: rasterizer discard");
        return Ok(());
    }
    if c.state.enables.cull_face && c.state.cull_face == gl::FRONT_AND_BACK && is_triangle_mode(call.mode) {
        log::debug!("draw skipped: cull front-and-back");
        return Ok(());
    }
    let [vx, vy, vw, vh] = c.state.viewport;
    if vw <= 0 || vh <= 0 {
        log::debug!("draw skipped: empty viewport {vx},{vy},{vw},{vh}");
        return Ok(());
    }
    let Some(scissor) = scissor_rect(&c.state, targets.width, targets.height) else {
        log::debug!(
            "draw skipped: empty scissor (test={}, box={:?}, target={}x{})",
            c.state.enables.scissor_test,
            c.state.scissor,
            targets.width,
            targets.height
        );
        return Ok(());
    };
    let flat = exe.linked.flat_inputs;

    // Textures first: this may record copies, which must happen outside the render pass.
    let textures = prepare_textures(c, s, exe, &targets);
    let layouts = layouts_for(&c.gpu, exe, &textures);
    let uniforms = prepare_uniforms(c, s, exe, &layouts)?;
    let inputs = vertex_inputs(c, exe);
    let max_buffers = c.gpu.limits.max_vertex_buffers as usize;
    let mut streams = plan_streams(&inputs, false);
    if streams.len() > max_buffers {
        streams = plan_streams(&inputs, true);
    }
    if streams.len() > max_buffers {
        log::warn!("too many vertex streams ({})", streams.len());
        return Ok(());
    }
    let need_range = streams
        .iter()
        .any(|st| matches!(st.source, StreamSource::Client { .. } | StreamSource::Converted { .. }));
    let plan = plan_indices(c, s, call, flat, need_range)?;
    if plan.count == 0 {
        log::debug!("draw skipped: zero primitives (mode={})", call.mode);
        return Ok(());
    }
    let buffers = realize_streams(c, s, &streams, &plan, call.instances)?;

    let topology = indices::topology(call.mode, flat).ok_or(gl::INVALID_ENUM)?;
    let key = pipeline_key(
        c,
        exe,
        &targets,
        &layouts,
        topology,
        plan.strip_format,
        streams.iter().map(|st| st.layout.clone()).collect(),
    );
    if !exe.pipelines.contains_key(&key) {
        let pipeline = create_pipeline(&c.gpu, exe, &layouts, &key);
        exe.pipelines.insert(key.clone(), pipeline);
    }
    let Some(pipeline) = exe.pipelines.get(&key).cloned().flatten() else {
        return Err(gl::INVALID_OPERATION);
    };
    let uniform_group = uniform_bind_group(c, &layouts, &uniforms);
    let texture_group = texture_bind_group(c, &layouts, &textures);
    let atomics_group = atomics_bind_group(c, s, exe, &layouts);

    // Fixed-function state that lives in the pass.
    let state = &c.state;
    let max_dim = c.gpu.limits.max_texture_dimension_2d as f32;
    let viewport = (
        (vx as f32).clamp(-max_dim, max_dim),
        (vy as f32).clamp(-max_dim, max_dim),
        (vw as f32).min(max_dim),
        (vh as f32).min(max_dim),
    );
    let [near, far] = state.depth_range.map(|d| d.clamp(0.0, 1.0));
    let reference = state.stencil_front.reference.clamp(0, 255) as u32;
    let blend_color = blend_constant(state);
    let base_vertex = plan.base_vertex;

    let pass = c.frame.pass(&targets, None);
    pass.set_pipeline(&pipeline);
    pass.set_viewport(viewport.0, viewport.1, viewport.2, viewport.3, near.min(far), near.max(far));
    pass.set_scissor_rect(scissor.0, scissor.1, scissor.2, scissor.3);
    pass.set_stencil_reference(reference);
    pass.set_blend_constant(blend_color);
    if let Some(group) = &uniform_group {
        pass.set_bind_group(0, group, &uniforms.offsets);
    }
    if let Some(group) = &texture_group {
        pass.set_bind_group(1, group, &[]);
    }
    if let Some(group) = &atomics_group {
        pass.set_bind_group(2, group, &[]);
    }
    for (slot, (buffer, offset, size)) in buffers.iter().enumerate() {
        pass.set_vertex_buffer(slot as u32, buffer.slice(*offset..*offset + *size));
    }
    match &plan.index {
        Some(index) => {
            pass.set_index_buffer(index.buffer.slice(index.offset..index.offset + index.size), index.format);
            let first = index.first_index;
            pass.draw_indexed(first..first + plan.count, base_vertex, 0..call.instances);
        }
        None => pass.draw(plan.first..plan.first + plan.count, 0..call.instances),
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Textures

struct TextureBinding {
    view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    dimension: wgpu::TextureViewDimension,
    kind: SampleKind,
    multisampled: bool,
}

fn target_of(info: &SamplerInfo) -> usize {
    use texture::*;
    match (info.dim, info.arrayed, info.multisampled) {
        (SamplerDim::D1, false, _) => TARGET_1D,
        (SamplerDim::D1, true, _) => TARGET_1D_ARRAY,
        (SamplerDim::D2, false, false) => TARGET_2D,
        (SamplerDim::D2, true, false) => TARGET_2D_ARRAY,
        (SamplerDim::D2, false, true) => TARGET_2D_MS,
        (SamplerDim::D2, true, true) => TARGET_2D_MS_ARRAY,
        (SamplerDim::D3, _, _) => TARGET_3D,
        (SamplerDim::Cube, false, _) => TARGET_CUBE,
        (SamplerDim::Cube, true, _) => TARGET_CUBE_ARRAY,
        (SamplerDim::Rect, _, _) => TARGET_RECT,
        (SamplerDim::Buffer, _, _) => TARGET_BUFFER,
    }
}

fn dimension_of(info: &SamplerInfo) -> wgpu::TextureViewDimension {
    use wgpu::TextureViewDimension as D;
    match (info.dim, info.arrayed) {
        (SamplerDim::D1, false) => D::D1,
        (SamplerDim::D1, true) | (SamplerDim::D2, true) => D::D2Array,
        (SamplerDim::D2 | SamplerDim::Rect | SamplerDim::Buffer, _) => D::D2,
        (SamplerDim::D3, _) => D::D3,
        (SamplerDim::Cube, false) => D::Cube,
        (SamplerDim::Cube, true) => D::CubeArray,
    }
}

fn declared_kind(info: &SamplerInfo) -> SampleKind {
    match (info.shadow, info.component) {
        (true, _) => SampleKind::Depth,
        (_, 1) => SampleKind::Sint,
        (_, 2) => SampleKind::Uint,
        _ => SampleKind::Float,
    }
}

fn prepare_textures(c: &mut Context, s: &mut Shared, exe: &Executable, targets: &Targets) -> Vec<TextureBinding> {
    let mut out = Vec::new();
    for (i, info) in exe.linked.samplers.iter().enumerate() {
        for element in 0..info.count.max(1) {
            let unit = exe.sampler_units[i].get(element as usize).copied().unwrap_or(0) as usize;
            let binding = resolve_texture(c, s, info, unit, targets).unwrap_or_else(|| dummy_binding(c, info));
            out.push(binding);
        }
    }
    out
}

fn resolve_texture(
    c: &mut Context,
    s: &mut Shared,
    info: &SamplerInfo,
    unit: usize,
    targets: &Targets,
) -> Option<TextureBinding> {
    let slot = target_of(info);
    let bound = c.state.textures.get(unit)?;
    let mut name = bound[slot];
    if name == 0 && slot == texture::TARGET_2D {
        name = bound[texture::TARGET_RECT];
    }
    if name == 0 {
        return None;
    }
    let sampler_object = c.state.samplers[unit];
    let epoch = c.frame.epoch;
    let gpu = c.gpu.clone();

    if info.dim == SamplerDim::Buffer {
        let tex = s.textures.get_mut(name)?;
        let buffer = s.buffers.get(tex.buffer)?;
        if !tex.update_from_buffer(&gpu, buffer) {
            return None;
        }
    }
    let attached = targets.colors.iter().flatten().any(|t| t.texture == name)
        || targets.depth.as_ref().is_some_and(|d| d.texture == name);
    let object_params = (sampler_object != 0)
        .then(|| s.samplers.get(sampler_object).map(|o| o.params.clone()))
        .flatten();
    let tex = s.textures.get_mut(name)?;
    let format_info = tex.info?;
    let params = object_params.unwrap_or_else(|| tex.params.clone());
    let format = format_info.format;
    let stencil = tex.depth_stencil_mode == gl::STENCIL_INDEX && format.has_stencil_aspect() && info.component == 2;
    let aspect = if format.has_depth_aspect() && format.has_stencil_aspect() {
        Some(if stencil {
            wgpu::TextureAspect::StencilOnly
        } else {
            wgpu::TextureAspect::DepthOnly
        })
    } else {
        None
    };
    let sample_type = format.sample_type(aspect, Some(gpu.features))?;
    let multisampled = tex.samples > 1;
    if multisampled != info.multisampled {
        return None;
    }
    let kind = match declared_kind(info) {
        SampleKind::Depth if format.has_depth_aspect() => SampleKind::Depth,
        SampleKind::Sint if matches!(sample_type, wgpu::TextureSampleType::Sint) => SampleKind::Sint,
        SampleKind::Uint if matches!(sample_type, wgpu::TextureSampleType::Uint) => SampleKind::Uint,
        SampleKind::Float => match sample_type {
            _ if multisampled => SampleKind::Unfilterable,
            wgpu::TextureSampleType::Float { filterable: true } => SampleKind::Float,
            wgpu::TextureSampleType::Float { filterable: false } | wgpu::TextureSampleType::Depth => {
                SampleKind::Unfilterable
            }
            _ => return None,
        },
        _ => return None,
    };
    let dimension = dimension_of(info);
    let swizzle = gpu.has(wgpu::Features::TEXTURE_COMPONENT_SWIZZLE);
    let view = if attached {
        let mut copy = tex.snapshot(&mut c.frame)?;
        tex.used_epoch = epoch;
        copy.sample_view(&params, stencil, swizzle)?
    } else {
        tex.used_epoch = epoch;
        tex.sample_view(&params, stencil, swizzle)?
    };
    // A view must have the dimension the shader declares.
    let tex_dimension = match tex.target {
        gl::TEXTURE_1D => wgpu::TextureViewDimension::D1,
        gl::TEXTURE_3D => wgpu::TextureViewDimension::D3,
        gl::TEXTURE_CUBE_MAP => wgpu::TextureViewDimension::Cube,
        gl::TEXTURE_CUBE_MAP_ARRAY => wgpu::TextureViewDimension::CubeArray,
        gl::TEXTURE_2D_ARRAY | gl::TEXTURE_1D_ARRAY | gl::TEXTURE_2D_MULTISAMPLE_ARRAY => {
            wgpu::TextureViewDimension::D2Array
        }
        _ => wgpu::TextureViewDimension::D2,
    };
    if tex_dimension != dimension {
        return None;
    }
    let sampler = sampler_for(c, params, kind);
    Some(TextureBinding {
        view,
        sampler,
        dimension,
        kind,
        multisampled,
    })
}

fn address_mode(gpu: &Gpu, mode: u32) -> wgpu::AddressMode {
    match mode {
        gl::REPEAT => wgpu::AddressMode::Repeat,
        gl::MIRRORED_REPEAT | gl::MIRROR_CLAMP_TO_EDGE => wgpu::AddressMode::MirrorRepeat,
        gl::CLAMP_TO_BORDER if gpu.has(wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER) => wgpu::AddressMode::ClampToBorder,
        _ => wgpu::AddressMode::ClampToEdge,
    }
}

pub fn compare_function(func: u32) -> wgpu::CompareFunction {
    use wgpu::CompareFunction as F;
    match func {
        gl::NEVER => F::Never,
        gl::LESS => F::Less,
        gl::EQUAL => F::Equal,
        gl::LEQUAL => F::LessEqual,
        gl::GREATER => F::Greater,
        gl::NOTEQUAL => F::NotEqual,
        gl::GEQUAL => F::GreaterEqual,
        _ => F::Always,
    }
}

fn sampler_for(c: &mut Context, params: SamplerParams, kind: SampleKind) -> wgpu::Sampler {
    let gpu = &c.gpu;
    c.caches
        .samplers
        .entry((params, kind))
        .or_insert_with_key(|(p, kind)| {
            let nearest = matches!(kind, SampleKind::Unfilterable | SampleKind::Sint | SampleKind::Uint);
            let filter = |linear: bool| {
                if linear && !nearest {
                    wgpu::FilterMode::Linear
                } else {
                    wgpu::FilterMode::Nearest
                }
            };
            let mag = filter(p.mag_filter == gl::LINEAR);
            let min = filter(matches!(
                p.min_filter,
                gl::LINEAR | gl::LINEAR_MIPMAP_NEAREST | gl::LINEAR_MIPMAP_LINEAR
            ));
            let mip_linear = matches!(p.min_filter, gl::NEAREST_MIPMAP_LINEAR | gl::LINEAR_MIPMAP_LINEAR) && !nearest;
            let (lod_min, lod_max) = if p.uses_mipmaps() {
                let min = p.min_lod.max(0.0);
                (min, p.max_lod.max(min))
            } else {
                // The Vulkan recipe for GL's non-mipmapped min filters.
                (0.0, 0.25)
            };
            let all_linear = mag == wgpu::FilterMode::Linear && min == wgpu::FilterMode::Linear && mip_linear;
            let border = gpu.has(wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER)
                && p.wrap.contains(&gl::CLAMP_TO_BORDER);
            gpu.device.create_sampler(&wgpu::SamplerDescriptor {
                label: None,
                address_mode_u: address_mode(gpu, p.wrap[0]),
                address_mode_v: address_mode(gpu, p.wrap[1]),
                address_mode_w: address_mode(gpu, p.wrap[2]),
                mag_filter: mag,
                min_filter: min,
                mipmap_filter: if mip_linear {
                    wgpu::MipmapFilterMode::Linear
                } else {
                    wgpu::MipmapFilterMode::Nearest
                },
                lod_min_clamp: lod_min,
                lod_max_clamp: lod_max,
                compare: (*kind == SampleKind::Depth).then(|| {
                    if p.compare_mode == gl::COMPARE_REF_TO_TEXTURE {
                        compare_function(p.compare_func)
                    } else {
                        wgpu::CompareFunction::LessEqual
                    }
                }),
                anisotropy_clamp: if all_linear { p.max_anisotropy.clamp(1.0, 16.0) as u16 } else { 1 },
                border_color: border.then(|| {
                    if p.border[3] == 0.0 {
                        wgpu::SamplerBorderColor::TransparentBlack
                    } else if p.border[0] >= 0.5 {
                        wgpu::SamplerBorderColor::OpaqueWhite
                    } else {
                        wgpu::SamplerBorderColor::OpaqueBlack
                    }
                }),
            })
        })
        .clone()
}

/// Stand-in for incomplete or mismatched textures: samples as (0, 0, 0, 1).
fn dummy_binding(c: &mut Context, info: &SamplerInfo) -> TextureBinding {
    let dimension = dimension_of(info);
    let kind = declared_kind(info);
    let multisampled = info.multisampled;
    let kind = if multisampled && kind == SampleKind::Float {
        SampleKind::Unfilterable
    } else {
        kind
    };
    let gpu = c.gpu.clone();
    let view = c
        .caches
        .dummies
        .entry((dimension, kind, multisampled))
        .or_insert_with(|| {
            use wgpu::TextureViewDimension as D;
            let format = match kind {
                SampleKind::Float | SampleKind::Unfilterable => wgpu::TextureFormat::Rgba8Unorm,
                SampleKind::Sint => wgpu::TextureFormat::Rgba8Sint,
                SampleKind::Uint => wgpu::TextureFormat::Rgba8Uint,
                SampleKind::Depth => wgpu::TextureFormat::Depth32Float,
            };
            let layers = match dimension {
                D::Cube | D::CubeArray => 6,
                _ => 1,
            };
            let mut usage = wgpu::TextureUsages::TEXTURE_BINDING;
            if multisampled {
                usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
            } else if kind != SampleKind::Depth {
                usage |= wgpu::TextureUsages::COPY_DST;
            }
            let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("dummy"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: layers,
                },
                mip_level_count: 1,
                sample_count: if multisampled { 4 } else { 1 },
                dimension: match dimension {
                    D::D1 => wgpu::TextureDimension::D1,
                    D::D3 => wgpu::TextureDimension::D3,
                    _ => wgpu::TextureDimension::D2,
                },
                format,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            if usage.contains(wgpu::TextureUsages::COPY_DST) {
                let texel: [u8; 4] = match kind {
                    SampleKind::Sint | SampleKind::Uint => [0, 0, 0, 1],
                    _ => [0, 0, 0, 255],
                };
                for layer in 0..layers {
                    gpu.queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &tex,
                            mip_level: 0,
                            origin: wgpu::Origin3d { x: 0, y: 0, z: layer },
                            aspect: wgpu::TextureAspect::All,
                        },
                        &texel,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(4),
                            rows_per_image: Some(1),
                        },
                        wgpu::Extent3d {
                            width: 1,
                            height: 1,
                            depth_or_array_layers: 1,
                        },
                    );
                }
            }
            tex.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(dimension),
                ..Default::default()
            })
        })
        .clone();
    let sampler = sampler_for(c, SamplerParams::default(), if kind == SampleKind::Float { SampleKind::Unfilterable } else { kind });
    TextureBinding {
        view,
        sampler,
        dimension,
        kind,
        multisampled,
    }
}

// ---------------------------------------------------------------------------------------------
// Layouts, bind groups and pipelines

fn layouts_for(gpu: &Gpu, exe: &mut Executable, textures: &[TextureBinding]) -> LayoutRef {
    let mut hasher = FxHasher::default();
    for t in textures {
        (t.dimension, t.kind, t.multisampled).hash(&mut hasher);
    }
    let signature = hasher.finish();
    if !exe.layouts.contains_key(&signature) {
        let layouts = create_layouts(gpu, exe, textures);
        exe.layouts.insert(signature, layouts);
    }
    let l = &exe.layouts[&signature];
    LayoutRef {
        id: l.id,
        groups: l.groups.clone(),
        pipeline_layout: l.pipeline_layout.clone(),
        dynamic: l.dynamic,
    }
}

/// A cheap clone of [`Layouts`] (wgpu handles are reference counted).
struct LayoutRef {
    id: u64,
    groups: Vec<Option<wgpu::BindGroupLayout>>,
    pipeline_layout: wgpu::PipelineLayout,
    dynamic: usize,
}

/// (vk binding, size) of every uniform buffer the program declares, sorted by binding.
fn uniform_entries(exe: &Executable) -> Vec<(u32, u64, Option<usize>, Option<usize>)> {
    let mut entries: Vec<(u32, u64, Option<usize>, Option<usize>)> = exe
        .linked
        .defaults
        .iter()
        .enumerate()
        .map(|(i, d)| (d.vk_binding, d.size as u64, Some(i), None))
        .chain(
            exe.linked
                .blocks
                .iter()
                .enumerate()
                .map(|(i, b)| (b.vk_binding, (b.size as u64).max(16), None, Some(i))),
        )
        .collect();
    entries.sort_by_key(|e| e.0);
    entries
}

fn create_layouts(gpu: &Gpu, exe: &Executable, textures: &[TextureBinding]) -> Layouts {
    let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
    let uniforms = uniform_entries(exe);
    let dynamic = uniforms
        .len()
        .min(gpu.limits.max_dynamic_uniform_buffers_per_pipeline_layout as usize);
    let uniform_layout_entries: Vec<wgpu::BindGroupLayoutEntry> = uniforms
        .iter()
        .enumerate()
        .map(|(i, &(binding, size, _, _))| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: both,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: i < dynamic,
                min_binding_size: NonZeroU64::new(size),
            },
            count: None,
        })
        .collect();
    let mut texture_entries = Vec::new();
    let mut at = 0;
    let bindings = exe
        .linked
        .samplers
        .iter()
        .flat_map(|s| (0..s.count.max(1)).map(move |k| s.vk_binding + 2 * k));
    for binding in bindings {
        let t = &textures[at];
        at += 1;
        texture_entries.push(wgpu::BindGroupLayoutEntry {
            binding,
            visibility: both,
            ty: wgpu::BindingType::Texture {
                sample_type: match t.kind {
                    SampleKind::Float => wgpu::TextureSampleType::Float { filterable: true },
                    SampleKind::Unfilterable => wgpu::TextureSampleType::Float { filterable: false },
                    SampleKind::Sint => wgpu::TextureSampleType::Sint,
                    SampleKind::Uint => wgpu::TextureSampleType::Uint,
                    SampleKind::Depth => wgpu::TextureSampleType::Depth,
                },
                view_dimension: t.dimension,
                multisampled: t.multisampled,
            },
            count: None,
        });
        texture_entries.push(wgpu::BindGroupLayoutEntry {
            binding: binding + 1,
            visibility: both,
            ty: wgpu::BindingType::Sampler(match t.kind {
                SampleKind::Float => wgpu::SamplerBindingType::Filtering,
                SampleKind::Depth => wgpu::SamplerBindingType::Comparison,
                _ => wgpu::SamplerBindingType::NonFiltering,
            }),
            count: None,
        });
    }
    let layout = |entries: &[wgpu::BindGroupLayoutEntry]| {
        (!entries.is_empty()).then(|| {
            gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries,
            })
        })
    };
    let mut groups = vec![layout(&uniform_layout_entries), layout(&texture_entries)];
    if !exe.linked.storage_blocks.is_empty() {
        let storage_entries: Vec<wgpu::BindGroupLayoutEntry> = exe
            .linked
            .storage_blocks
            .iter()
            .map(|sb| {
                let mut visibility = wgpu::ShaderStages::empty();
                if sb.stage_mask & 1 != 0 {
                    visibility |= wgpu::ShaderStages::VERTEX;
                }
                if sb.stage_mask & (1 << 4) != 0 {
                    visibility |= wgpu::ShaderStages::FRAGMENT;
                }
                if sb.stage_mask & (1 << 5) != 0 {
                    visibility |= wgpu::ShaderStages::COMPUTE;
                }
                if visibility.is_empty() {
                    visibility = both;
                }
                wgpu::BindGroupLayoutEntry {
                    binding: sb.vk_binding,
                    visibility,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: sb.readonly },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }
            })
            .collect();
        groups.push(layout(&storage_entries));
    } else if exe.linked.atomics_mask != 0 {
        let mut visibility = wgpu::ShaderStages::empty();
        if exe.linked.atomics_mask & 1 != 0 {
            visibility |= wgpu::ShaderStages::VERTEX;
        }
        if exe.linked.atomics_mask & (1 << 4) != 0 {
            visibility |= wgpu::ShaderStages::FRAGMENT;
        }
        groups.push(layout(&[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: false },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }]));
    }
    while groups.last().is_some_and(Option::is_none) {
        groups.pop();
    }
    let refs: Vec<Option<&wgpu::BindGroupLayout>> = groups.iter().map(Option::as_ref).collect();
    let pipeline_layout = gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &refs,
        immediate_size: 0,
    });
    Layouts {
        id: gpu.id(),
        groups,
        pipeline_layout,
        dynamic,
    }
}

struct Uniforms {
    /// (buffer, static offset, size) per entry, in binding order.
    buffers: Vec<(u32, wgpu::Buffer, u64, u64)>,
    offsets: Vec<u32>,
}

fn prepare_uniforms(
    c: &mut Context,
    s: &mut Shared,
    exe: &mut Executable,
    layouts: &LayoutRef,
) -> Result<Uniforms, u32> {
    let mut buffers = Vec::new();
    let mut offsets = Vec::new();
    let align = c.gpu.limits.min_uniform_buffer_offset_alignment as u64;
    let limit = c.gpu.limits.max_uniform_buffer_binding_size as u64;
    for (index, (binding, size, default, block)) in uniform_entries(exe).into_iter().enumerate() {
        if size > limit {
            return Err(gl::INVALID_OPERATION);
        }
        let (buffer, offset) = if let Some(d) = default {
            let fresh = match &exe.uploaded[d] {
                Some((buffer, offset, version, epoch)) if *version == exe.uniform_version && *epoch == c.frame.epoch => {
                    Some((buffer.clone(), *offset))
                }
                _ => None,
            };
            fresh.unwrap_or_else(|| {
                let (buffer, offset) = c.frame.upload(&exe.uniform_data[d]);
                exe.uploaded[d] = Some((buffer.clone(), offset, exe.uniform_version, c.frame.epoch));
                (buffer, offset)
            })
        } else {
            let b = block.expect("block entry");
            let point = exe.block_bindings[b] as usize;
            let range = c.state.uniform_bindings.get(point).copied().unwrap_or_default();
            let source = s.buffers.get_mut(range.buffer);
            let direct = source.and_then(|buffer| {
                let len = buffer.data.len();
                let start = range.offset.min(len);
                let available = if range.size > 0 {
                    range.size.min(len - start)
                } else {
                    len - start
                } as u64;
                if available >= size && start as u64 % align == 0 {
                    let (gpu_buffer, base) = buffer.realize(&mut c.frame);
                    Some(Ok((gpu_buffer, base + start as u64)))
                } else {
                    Some(Err(buffer.data[start..start + available as usize].to_vec()))
                }
            });
            match direct {
                Some(Ok(found)) => found,
                Some(Err(data)) => {
                    let data = &data[..data.len().min(size as usize)];
                    c.frame.upload_padded(data, size)
                }
                None => c.frame.upload_padded(&[], size),
            }
        };
        if index < layouts.dynamic {
            offsets.push(offset as u32);
            buffers.push((binding, buffer, 0, size));
        } else {
            buffers.push((binding, buffer, offset, size));
        }
    }
    Ok(Uniforms { buffers, offsets })
}

fn uniform_bind_group(c: &mut Context, layouts: &LayoutRef, uniforms: &Uniforms) -> Option<wgpu::BindGroup> {
    let layout = layouts.groups.first()?.as_ref()?;
    let key = UniformKey {
        layout: layouts.id,
        buffers: uniforms.buffers.iter().map(|(_, b, o, s)| (b.clone(), *o, *s)).collect(),
    };
    let frame = c.caches.frame;
    let device = &c.gpu.device;
    let entry = c.caches.uniforms.entry(key).or_insert_with(|| {
        let entries: Vec<wgpu::BindGroupEntry> = uniforms
            .buffers
            .iter()
            .map(|(binding, buffer, offset, size)| wgpu::BindGroupEntry {
                binding: *binding,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer,
                    offset: *offset,
                    size: NonZeroU64::new(*size),
                }),
            })
            .collect();
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout,
            entries: &entries,
        });
        (group, frame)
    });
    entry.1 = frame;
    Some(entry.0.clone())
}

fn texture_bind_group(c: &mut Context, layouts: &LayoutRef, textures: &[TextureBinding]) -> Option<wgpu::BindGroup> {
    let layout = layouts.groups.get(1)?.as_ref()?;
    let key = TextureKey {
        layout: layouts.id,
        entries: textures.iter().map(|t| (t.view.clone(), t.sampler.clone())).collect(),
    };
    let frame = c.caches.frame;
    let device = &c.gpu.device;
    let bindings: Vec<u32> = layouts_texture_bindings(textures.len());
    let entry = c.caches.textures.entry(key).or_insert_with(|| {
        let entries: Vec<wgpu::BindGroupEntry> = textures
            .iter()
            .zip(bindings)
            .flat_map(|(t, binding)| {
                [
                    wgpu::BindGroupEntry {
                        binding,
                        resource: wgpu::BindingResource::TextureView(&t.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: binding + 1,
                        resource: wgpu::BindingResource::Sampler(&t.sampler),
                    },
                ]
            })
            .collect();
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout,
            entries: &entries,
        });
        (group, frame)
    });
    entry.1 = frame;
    Some(entry.0.clone())
}

/// Set 1 bindings are dense (texture, sampler pairs) in sampler element order.
fn layouts_texture_bindings(count: usize) -> Vec<u32> {
    (0..count as u32).map(|i| i * 2).collect()
}

fn atomics_bind_group(c: &mut Context, s: &mut Shared, exe: &Executable, layouts: &LayoutRef) -> Option<wgpu::BindGroup> {
    if exe.linked.storage_blocks.is_empty() && exe.linked.atomics_mask == 0 {
        return None;
    }
    let layout = layouts.groups.get(2)?.as_ref()?;
    let device = &c.gpu.device;
    if exe.linked.storage_blocks.is_empty() {
        let buffer = c.caches.atomics.get_or_insert_with(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("atomic counters"),
                size: 4096,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        });
        return Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        }));
    }

    let dummy = c
        .caches
        .atomics
        .get_or_insert_with(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("atomic counters"),
                size: 4096,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        })
        .clone();

    let mut resources: Vec<(u32, wgpu::Buffer, u64, Option<NonZeroU64>)> =
        Vec::with_capacity(exe.linked.storage_blocks.len());
    for sb in &exe.linked.storage_blocks {
        let slot = c.state.storage_bindings.get(sb.binding as usize).copied();
        if let Some(binding) = slot.filter(|b| b.buffer != 0) {
            if let Some(buf) = s.buffers.get_mut(binding.buffer) {
                let total = padded_size(buf.data.len());
                let (gpu_buf, base) = buf.realize_dedicated(&mut c.frame);
                if !sb.readonly {
                    buf.gpu_dirty = true;
                }
                let offset = base + binding.offset as u64;
                let size = if binding.size > 0 {
                    NonZeroU64::new((binding.size as u64).min(total.saturating_sub(binding.offset as u64)))
                } else {
                    NonZeroU64::new(total.saturating_sub(binding.offset as u64))
                };
                resources.push((sb.vk_binding, gpu_buf, offset, size));
                continue;
            }
        }
        resources.push((sb.vk_binding, dummy.clone(), 0, None));
    }
    let entries: Vec<wgpu::BindGroupEntry> = resources
        .iter()
        .map(|(binding, buffer, offset, size)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset: *offset,
                size: *size,
            }),
        })
        .collect();
    Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &entries,
    }))
}

fn blend_factor(factor: u32, dual: bool) -> wgpu::BlendFactor {
    use wgpu::BlendFactor as F;
    match factor {
        gl::ZERO => F::Zero,
        gl::SRC_COLOR => F::Src,
        gl::ONE_MINUS_SRC_COLOR => F::OneMinusSrc,
        gl::DST_COLOR => F::Dst,
        gl::ONE_MINUS_DST_COLOR => F::OneMinusDst,
        gl::SRC_ALPHA => F::SrcAlpha,
        gl::ONE_MINUS_SRC_ALPHA => F::OneMinusSrcAlpha,
        gl::DST_ALPHA => F::DstAlpha,
        gl::ONE_MINUS_DST_ALPHA => F::OneMinusDstAlpha,
        gl::SRC_ALPHA_SATURATE => F::SrcAlphaSaturated,
        gl::CONSTANT_COLOR | gl::CONSTANT_ALPHA => F::Constant,
        gl::ONE_MINUS_CONSTANT_COLOR | gl::ONE_MINUS_CONSTANT_ALPHA => F::OneMinusConstant,
        gl::SRC1_COLOR if dual => F::Src1,
        gl::ONE_MINUS_SRC1_COLOR if dual => F::OneMinusSrc1,
        gl::SRC1_ALPHA if dual => F::Src1Alpha,
        gl::ONE_MINUS_SRC1_ALPHA if dual => F::OneMinusSrc1Alpha,
        _ => F::One,
    }
}

fn blend_component(src: u32, dst: u32, equation: u32, dual: bool) -> wgpu::BlendComponent {
    let operation = match equation {
        gl::FUNC_SUBTRACT => wgpu::BlendOperation::Subtract,
        gl::FUNC_REVERSE_SUBTRACT => wgpu::BlendOperation::ReverseSubtract,
        gl::MIN => wgpu::BlendOperation::Min,
        gl::MAX => wgpu::BlendOperation::Max,
        _ => wgpu::BlendOperation::Add,
    };
    if matches!(operation, wgpu::BlendOperation::Min | wgpu::BlendOperation::Max) {
        return wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation,
        };
    }
    wgpu::BlendComponent {
        src_factor: blend_factor(src, dual),
        dst_factor: blend_factor(dst, dual),
        operation,
    }
}

fn blend_state(b: &Blend, dual: bool) -> wgpu::BlendState {
    let saturate_alpha = |f: u32| if f == gl::SRC_ALPHA_SATURATE { gl::ONE } else { f };
    wgpu::BlendState {
        color: blend_component(b.src_rgb, b.dst_rgb, b.eq_rgb, dual),
        alpha: blend_component(saturate_alpha(b.src_alpha), saturate_alpha(b.dst_alpha), b.eq_alpha, dual),
    }
}

/// Approximates `glLogicOp` with blending (exact for 0/1 values with XOR, OR, AND, INVERT).
fn logic_op_blend(op: u32) -> Option<wgpu::BlendState> {
    use wgpu::BlendFactor as F;
    let (src, dst) = match op {
        gl::COPY => return None,
        gl::CLEAR => (F::Zero, F::Zero),
        gl::NOOP => (F::Zero, F::One),
        gl::SET => (F::One, F::One),
        gl::AND => (F::Dst, F::Zero),
        gl::XOR => (F::OneMinusDst, F::OneMinusSrc),
        gl::INVERT => (F::OneMinusDst, F::Zero),
        gl::COPY_INVERTED => return None,
        _ => (F::OneMinusDst, F::One),
    };
    let component = wgpu::BlendComponent {
        src_factor: src,
        dst_factor: dst,
        operation: wgpu::BlendOperation::Add,
    };
    Some(wgpu::BlendState {
        color: component,
        alpha: component,
    })
}

fn blend_constant(state: &State) -> wgpu::Color {
    let uses = |f: u32| matches!(f, gl::CONSTANT_ALPHA | gl::ONE_MINUS_CONSTANT_ALPHA);
    let uses_color = |f: u32| matches!(f, gl::CONSTANT_COLOR | gl::ONE_MINUS_CONSTANT_COLOR);
    let factors = |b: &Blend| [b.src_rgb, b.dst_rgb];
    let alpha_as_color = state.blend.iter().any(|b| factors(b).into_iter().any(uses))
        && !state.blend.iter().any(|b| factors(b).into_iter().any(uses_color));
    let [r, g, b, a] = state.blend_color.map(f64::from);
    if alpha_as_color {
        wgpu::Color { r: a, g: a, b: a, a }
    } else {
        wgpu::Color { r, g, b, a }
    }
}

fn stencil_face(s: &Stencil) -> wgpu::StencilFaceState {
    let op = |o: u32| match o {
        gl::ZERO => wgpu::StencilOperation::Zero,
        gl::REPLACE => wgpu::StencilOperation::Replace,
        gl::INCR => wgpu::StencilOperation::IncrementClamp,
        gl::DECR => wgpu::StencilOperation::DecrementClamp,
        gl::INVERT => wgpu::StencilOperation::Invert,
        gl::INCR_WRAP => wgpu::StencilOperation::IncrementWrap,
        gl::DECR_WRAP => wgpu::StencilOperation::DecrementWrap,
        _ => wgpu::StencilOperation::Keep,
    };
    wgpu::StencilFaceState {
        compare: compare_function(s.func),
        fail_op: op(s.fail),
        depth_fail_op: op(s.depth_fail),
        pass_op: op(s.pass),
    }
}

fn pipeline_key(
    c: &Context,
    exe: &Executable,
    targets: &Targets,
    layouts: &LayoutRef,
    topology: wgpu::PrimitiveTopology,
    strip_format: Option<wgpu::IndexFormat>,
    buffers: Vec<VertexLayout>,
) -> PipelineKey {
    let state = &c.state;
    let gpu = &c.gpu;
    let triangles = matches!(
        topology,
        wgpu::PrimitiveTopology::TriangleList | wgpu::PrimitiveTopology::TriangleStrip
    );
    let polygon_mode = match state.polygon_mode {
        gl::LINE if gpu.has(wgpu::Features::POLYGON_MODE_LINE) => wgpu::PolygonMode::Line,
        gl::POINT if gpu.has(wgpu::Features::POLYGON_MODE_POINT) => wgpu::PolygonMode::Point,
        _ => wgpu::PolygonMode::Fill,
    };
    // Vertex shaders flip y to keep GL's row order, which mirrors the winding.
    let front_face = if state.front_face == gl::CCW {
        wgpu::FrontFace::Cw
    } else {
        wgpu::FrontFace::Ccw
    };
    let cull = (state.enables.cull_face && triangles).then(|| match state.cull_face {
        gl::FRONT => wgpu::Face::Front,
        _ => wgpu::Face::Back,
    });
    let dual = gpu.has(wgpu::Features::DUAL_SOURCE_BLENDING);
    let colors = (0..targets.color_count())
        .map(|i| {
            targets.colors[i].as_ref().map(|target| {
                let written = exe.linked.outputs.iter().any(|o| {
                    o.index == 0 && (o.location..o.location + o.locations.max(1)).contains(&(i as u32))
                });
                let blendable = texture::features_of(gpu, target.format)
                    .flags
                    .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE);
                let blend = if !blendable {
                    None
                } else if state.enables.color_logic_op {
                    logic_op_blend(state.logic_op)
                } else if state.blend_enabled & (1 << i) != 0 {
                    Some(blend_state(&state.blend[i], dual))
                } else {
                    None
                };
                let [r, g, b, a] = state.color_mask[i];
                let mut mask = wgpu::ColorWrites::empty();
                if written {
                    mask.set(wgpu::ColorWrites::RED, r);
                    mask.set(wgpu::ColorWrites::GREEN, g);
                    mask.set(wgpu::ColorWrites::BLUE, b);
                    mask.set(wgpu::ColorWrites::ALPHA, a);
                }
                wgpu::ColorTargetState {
                    format: target.format,
                    blend,
                    write_mask: mask,
                }
            })
        })
        .collect();
    let depth = targets.depth.as_ref().map(|d| {
        let has_depth = d.format.has_depth_aspect();
        let test = state.enables.depth_test && has_depth;
        let offset = triangles
            && match polygon_mode {
                wgpu::PolygonMode::Fill => state.enables.polygon_offset_fill,
                wgpu::PolygonMode::Line => state.enables.polygon_offset_line,
                wgpu::PolygonMode::Point => state.enables.polygon_offset_point,
            };
        let stencil = if state.enables.stencil_test && d.format.has_stencil_aspect() {
            wgpu::StencilState {
                front: stencil_face(&state.stencil_front),
                back: stencil_face(&state.stencil_back),
                read_mask: state.stencil_front.value_mask & 0xFF,
                write_mask: state.stencil_front.write_mask & 0xFF,
            }
        } else {
            wgpu::StencilState::default()
        };
        wgpu::DepthStencilState {
            format: d.format,
            depth_write_enabled: has_depth.then_some(test && state.depth_mask),
            depth_compare: has_depth.then(|| {
                if test {
                    compare_function(state.depth_func)
                } else {
                    wgpu::CompareFunction::Always
                }
            }),
            stencil,
            bias: if offset {
                wgpu::DepthBiasState {
                    constant: state.polygon_offset_units as i32,
                    slope_scale: state.polygon_offset_factor,
                    clamp: 0.0,
                }
            } else {
                Default::default()
            },
        }
    });
    PipelineKey {
        layout: layouts.id,
        topology,
        strip_format,
        front_face,
        cull,
        polygon_mode,
        unclipped_depth: state.enables.depth_clamp && gpu.has(wgpu::Features::DEPTH_CLIP_CONTROL),
        colors,
        depth,
        samples: targets.samples,
        mask: if state.enables.sample_mask { state.sample_mask_value } else { !0 },
        alpha_to_coverage: state.enables.sample_alpha_to_coverage && targets.samples > 1,
        buffers,
    }
}

fn create_pipeline(gpu: &Gpu, exe: &Executable, layouts: &LayoutRef, key: &PipelineKey) -> Option<wgpu::RenderPipeline> {
    let buffers: Vec<Option<wgpu::VertexBufferLayout>> = key
        .buffers
        .iter()
        .map(|l| {
            Some(wgpu::VertexBufferLayout {
                array_stride: l.stride,
                step_mode: l.step,
                attributes: &l.attributes,
            })
        })
        .collect();
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let pipeline = gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&layouts.pipeline_layout),
        vertex: wgpu::VertexState {
            module: exe.vs.as_ref().unwrap(),
            entry_point: Some("main"),
            compilation_options: Default::default(),
            buffers: &buffers,
        },
        primitive: wgpu::PrimitiveState {
            topology: key.topology,
            strip_index_format: key.strip_format,
            front_face: key.front_face,
            cull_mode: key.cull,
            unclipped_depth: key.unclipped_depth,
            polygon_mode: key.polygon_mode,
            conservative: false,
        },
        depth_stencil: key.depth.clone(),
        multisample: wgpu::MultisampleState {
            count: key.samples,
            mask: key.mask as u64,
            alpha_to_coverage_enabled: key.alpha_to_coverage,
        },
        fragment: exe.fs.as_ref().map(|module| wgpu::FragmentState {
            module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            targets: &key.colors,
        }),
        multiview_mask: None,
        cache: None,
    });
    match crate::device::pop_error_scope(scope) {
        Some(e) => {
            log::error!("pipeline creation failed: {e}");
            None
        }
        None => Some(pipeline),
    }
}

/// Build (or fetch from cache) the compute bind-group/pipeline layout (set 0 uniforms,
/// set 1 samplers placeholder, set 2 SSBOs).
fn compute_layouts(gpu: &Gpu, exe: &mut Executable) -> LayoutRef {
    const COMPUTE_SIG: u64 = 0xC040_0000_0000_0001;
    if !exe.layouts.contains_key(&COMPUTE_SIG) {
        let stage = wgpu::ShaderStages::COMPUTE;
        let uniforms = uniform_entries(exe);
        let dynamic = uniforms
            .len()
            .min(gpu.limits.max_dynamic_uniform_buffers_per_pipeline_layout as usize);
        let uniform_layout_entries: Vec<wgpu::BindGroupLayoutEntry> = uniforms
            .iter()
            .enumerate()
            .map(|(i, &(binding, size, _, _))| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: stage,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: i < dynamic,
                    min_binding_size: NonZeroU64::new(size),
                },
                count: None,
            })
            .collect();
        let make_layout = |entries: &[wgpu::BindGroupLayoutEntry]| {
            (!entries.is_empty()).then(|| {
                gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: None,
                    entries,
                })
            })
        };
        let mut groups: Vec<Option<wgpu::BindGroupLayout>> = vec![make_layout(&uniform_layout_entries), None];
        if !exe.linked.storage_blocks.is_empty() {
            let storage_entries: Vec<wgpu::BindGroupLayoutEntry> = exe
                .linked
                .storage_blocks
                .iter()
                .map(|sb| wgpu::BindGroupLayoutEntry {
                    binding: sb.vk_binding,
                    visibility: stage,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: sb.readonly },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                })
                .collect();
            groups.push(make_layout(&storage_entries));
        } else if exe.linked.atomics_mask != 0 {
            groups.push(make_layout(&[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: stage,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }]));
        }
        while groups.last().is_some_and(Option::is_none) {
            groups.pop();
        }
        let refs: Vec<Option<&wgpu::BindGroupLayout>> = groups.iter().map(Option::as_ref).collect();
        let pipeline_layout = gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &refs,
            immediate_size: 0,
        });
        exe.layouts.insert(
            COMPUTE_SIG,
            Layouts {
                id: gpu.id(),
                groups,
                pipeline_layout,
                dynamic,
            },
        );
    }
    let l = &exe.layouts[&COMPUTE_SIG];
    LayoutRef {
        id: l.id,
        groups: l.groups.clone(),
        pipeline_layout: l.pipeline_layout.clone(),
        dynamic: l.dynamic,
    }
}

/// Create a compute pipeline using the program's explicit descriptor-set layout.
pub(crate) fn create_compute_pipeline(
    gpu: &Gpu,
    exe: &Executable,
    layout: &wgpu::PipelineLayout,
) -> Option<wgpu::ComputePipeline> {
    let cs = exe.cs.as_ref()?;
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let pipeline = gpu.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: Some(layout),
        module: cs,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    match crate::device::pop_error_scope(scope) {
        Some(e) => {
            log::error!("compute pipeline creation failed: {e}");
            None
        }
        None => Some(pipeline),
    }
}

/// Executes `glDispatchCompute` or `glDispatchComputeIndirect` with bound uniforms and SSBOs.
pub(crate) fn dispatch_compute(
    c: &mut Context,
    s: &mut Shared,
    indirect: Option<(wgpu::Buffer, u64)>,
    x: u32,
    y: u32,
    z: u32,
) -> Result<(), u32> {
    let program = c.state.program;
    if program == 0 {
        return Err(gl::INVALID_OPERATION);
    }
    let mut exe = match s.programs.get_mut(program) {
        Some(ShaderProgramObject::Program(p)) => p.exe.take(),
        _ => None,
    }
    .ok_or(gl::INVALID_OPERATION)?;

    if exe.cs.is_none() {
        if let Some(ShaderProgramObject::Program(p)) = s.programs.get_mut(program) {
            p.exe = Some(exe);
        }
        return Err(gl::INVALID_OPERATION);
    }

    let gpu = c.gpu.clone();
    let layouts = compute_layouts(&gpu, &mut exe);
    let pipeline = match exe.compute_pipelines.get(&(0, 0, 0)) {
        Some(cached) => cached.clone(),
        None => {
            let built = create_compute_pipeline(&gpu, &exe, &layouts.pipeline_layout);
            exe.compute_pipelines.insert((0, 0, 0), built.clone());
            built
        }
    };
    let result = if let Some(pipeline) = pipeline {
        let uniforms = prepare_uniforms(c, s, &mut exe, &layouts)?;
        let mut bind_groups: Vec<(u32, wgpu::BindGroup)> = Vec::new();
        if let Some(bg) = uniform_bind_group(c, &layouts, &uniforms) {
            bind_groups.push((0, bg));
        }
        if let Some(bg) = atomics_bind_group(c, s, &exe, &layouts) {
            bind_groups.push((2, bg));
        }
        match indirect {
            Some((buf, offset)) => c.frame.dispatch_compute_indirect(&pipeline, &bind_groups, &buf, offset),
            None => c.frame.dispatch_compute(&pipeline, &bind_groups, x, y, z),
        }
        Ok(())
    } else {
        Err(gl::INVALID_OPERATION)
    };
    if let Some(ShaderProgramObject::Program(p)) = s.programs.get_mut(program) {
        p.exe = Some(exe);
    }
    result
}

// ---------------------------------------------------------------------------------------------
// Indices

struct IndexBinding {
    buffer: wgpu::Buffer,
    offset: u64,
    size: u64,
    format: wgpu::IndexFormat,
    first_index: u32,
}

struct Plan {
    index: Option<IndexBinding>,
    /// Vertices (non-indexed) or indices to draw.
    count: u32,
    first: u32,
    base_vertex: i32,
    strip_format: Option<wgpu::IndexFormat>,
    /// Highest vertex read, when client memory or converted attributes need it.
    max_vertex: u32,
}

fn restart_value(state: &State, ty: u32) -> Option<u32> {
    let type_max = match ty {
        gl::UNSIGNED_BYTE => 0xFF,
        gl::UNSIGNED_SHORT => 0xFFFF,
        _ => u32::MAX,
    };
    if state.enables.primitive_restart_fixed {
        Some(type_max)
    } else if state.enables.primitive_restart && state.restart_index <= type_max {
        Some(state.restart_index)
    } else {
        None
    }
}

fn plan_indices(
    c: &mut Context,
    s: &mut Shared,
    call: DrawCall,
    flat: bool,
    need_range: bool,
) -> Result<Plan, u32> {
    let strip = matches!(call.mode, gl::LINE_STRIP | gl::TRIANGLE_STRIP) && !flat;
    let ty = match call.indices {
        Indices::Arrays { first } => {
            let max_vertex = first.saturating_add(call.count - 1);
            if indices::is_native(call.mode, flat) {
                return Ok(Plan {
                    index: None,
                    count: call.count,
                    first,
                    base_vertex: 0,
                    strip_format: None,
                    max_vertex,
                });
            }
            let source: Vec<u32> = (first..=max_vertex).collect();
            let lowered = indices::lower_segments(call.mode, &source, None, flat);
            return Ok(upload_indices(c, &lowered, 0, max_vertex, false));
        }
        Indices::Elements { ty, .. } | Indices::Client { ty, .. } => ty,
    };
    let size = indices::index_size(ty).ok_or(gl::INVALID_ENUM)?;
    let restart = restart_value(&c.state, ty);
    let bytes = call.count as usize * size;
    let data: Vec<u8> = match call.indices {
        Indices::Elements { offset, .. } => {
            let element_buffer = c.vao().element_buffer;
            let buffer = s.buffers.get_mut(element_buffer).ok_or(gl::INVALID_OPERATION)?;
            let end = offset.checked_add(bytes).filter(|&e| e <= buffer.data.len());
            let Some(end) = end else {
                return Err(gl::INVALID_OPERATION);
            };
            let native = size > 1
                && offset % size == 0
                && indices::is_native(call.mode, flat)
                && restart.is_none_or(|r| strip && r == if size == 2 { 0xFFFF } else { u32::MAX });
            if native {
                let max_vertex = if need_range {
                    let key = (buffer.version, offset, call.count, ty, restart);
                    let max = *c
                        .caches
                        .ranges
                        .entry(key)
                        .or_insert_with(|| indices::max_index(&indices::read_indices(&buffer.data[offset..end], ty), restart));
                    let Some(max) = max else {
                        return Ok(empty_plan());
                    };
                    (max as i64 + call.base_vertex as i64).max(0) as u32
                } else {
                    0
                };
                let format = if size == 2 {
                    wgpu::IndexFormat::Uint16
                } else {
                    wgpu::IndexFormat::Uint32
                };
                let len = buffer.data.len();
                let (gpu_buffer, base) = buffer.realize(&mut c.frame);
                return Ok(Plan {
                    index: Some(IndexBinding {
                        buffer: gpu_buffer,
                        offset: base,
                        size: padded_size(len),
                        format,
                        first_index: (offset / size) as u32,
                    }),
                    count: call.count,
                    first: 0,
                    base_vertex: call.base_vertex,
                    strip_format: strip.then_some(format),
                    max_vertex,
                });
            }
            buffer.data[offset..end].to_vec()
        }
        Indices::Client { ptr, .. } => {
            if ptr.is_null() {
                return Err(gl::INVALID_OPERATION);
            }
            // SAFETY: GL requires `count` readable indices at the client pointer.
            unsafe { std::slice::from_raw_parts(ptr, bytes) }.to_vec()
        }
        Indices::Arrays { .. } => unreachable!("handled above"),
    };
    let source = indices::read_indices(&data, ty);
    let Some(max) = indices::max_index(&source, restart) else {
        return Ok(empty_plan());
    };
    let max_vertex = (max as i64 + call.base_vertex as i64).max(0) as u32;
    if strip && restart.is_some() {
        // Keep native restart: map the GL restart value to the format's own.
        let narrow = max < 0xFFFF;
        let (bytes, format): (Vec<u8>, _) = if narrow {
            let data = source
                .iter()
                .flat_map(|&i| if Some(i) == restart { u16::MAX } else { i as u16 }.to_le_bytes())
                .collect();
            (data, wgpu::IndexFormat::Uint16)
        } else {
            let data = source
                .iter()
                .flat_map(|&i| if Some(i) == restart { u32::MAX } else { i }.to_le_bytes())
                .collect();
            (data, wgpu::IndexFormat::Uint32)
        };
        let (buffer, offset) = c.frame.upload(&bytes);
        return Ok(Plan {
            index: Some(IndexBinding {
                buffer,
                offset,
                size: (bytes.len() as u64 + 3) & !3,
                format,
                first_index: 0,
            }),
            count: source.len() as u32,
            first: 0,
            base_vertex: call.base_vertex,
            strip_format: Some(format),
            max_vertex,
        });
    }
    let lowered = indices::lower_segments(call.mode, &source, restart, flat);
    Ok(upload_indices(c, &lowered, call.base_vertex, max_vertex, strip))
}

fn empty_plan() -> Plan {
    Plan {
        index: None,
        count: 0,
        first: 0,
        base_vertex: 0,
        strip_format: None,
        max_vertex: 0,
    }
}

fn upload_indices(c: &mut Context, lowered: &[u32], base_vertex: i32, max_vertex: u32, strip: bool) -> Plan {
    if lowered.is_empty() {
        return empty_plan();
    }
    let (data, format) = indices::pack(lowered);
    let (buffer, offset) = c.frame.upload(&data);
    Plan {
        index: Some(IndexBinding {
            buffer,
            offset,
            size: (data.len() as u64 + 3) & !3,
            format,
            first_index: 0,
        }),
        count: lowered.len() as u32,
        first: 0,
        base_vertex,
        strip_format: strip.then_some(format),
        max_vertex,
    }
}

// ---------------------------------------------------------------------------------------------
// Geometry conversion

/// Hidden buffer names for converted geometry shaders start above any plausible
/// application-generated name.
const GEOM_NAME_BASE: u32 = 0xFF00_0000;

fn hidden_buffer(s: &mut Shared, slot: u32, data: Vec<u8>) -> u32 {
    let name = GEOM_NAME_BASE + slot;
    // A fresh object avoids stale dedicated/stream state on reused names.
    s.buffers.remove(name);
    let buffer = s.buffers.get_or_create(name, crate::buffer::Buffer::default);
    buffer.data = data;
    buffer.version += 1;
    name
}

/// Bytes one element of an attribute occupies in its buffer.
fn attrib_span(format: &crate::vertex::AttribFormat) -> usize {
    let scalar = match format.ty {
        gl::BYTE | gl::UNSIGNED_BYTE => 1,
        gl::SHORT | gl::UNSIGNED_SHORT | gl::HALF_FLOAT => 2,
        gl::INT | gl::UNSIGNED_INT | gl::FLOAT => 4,
        gl::DOUBLE => 8,
        _ => 4,
    };
    format.size as usize * scalar
}

/// Rewrites a draw call whose program contains a converted geometry shader: every
/// stream becomes slot-indexed (slot = one emitted output vertex), with generated
/// per-slot corner / primitive-id / input-vertex streams feeding the converter's
/// attributes. All data expansion happens on the CPU and is cached per source
/// version, so repeated draws are upload-free.
fn expand_geometry(c: &mut Context, s: &mut Shared, exe: &Executable, call: DrawCall) -> Result<DrawCall, u32> {
    let info = match &exe.geometry {
        Some(info) => info.clone(),
        None => return Ok(call),
    };
    let in_per_prim = match info.in_mode {
        crate::geom::InMode::Triangles => 3,
        crate::geom::InMode::Points => 1,
    };
    if call.count == 0 || call.count as usize % in_per_prim as usize != 0 {
        return Err(gl::INVALID_VALUE);
    }
    // Gather input vertex ids.
    let input_vertices: Vec<u32> = match call.indices {
        Indices::Arrays { first } => (first..first + call.count).collect(),
        Indices::Elements { ty, offset } => {
            let name = c.vao().element_buffer;
            let size = indices::index_size(ty).ok_or(gl::INVALID_ENUM)?;
            let buffer = s.buffers.get(name).ok_or(gl::INVALID_OPERATION)?;
            let start = offset as usize;
            let end = start + call.count as usize * size;
            let bytes = buffer.data.get(start..end).ok_or(gl::INVALID_OPERATION)?;
            match ty {
                gl::UNSIGNED_INT => bytes.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect(),
                gl::UNSIGNED_SHORT => {
                    bytes.chunks_exact(2).map(|b| u16::from_le_bytes(b.try_into().unwrap()) as u32).collect()
                }
                _ => return Err(gl::INVALID_ENUM),
            }
        }
        Indices::Client { .. } => return Err(gl::INVALID_OPERATION),
    };
    let prims = (call.count / in_per_prim) as usize;
    let ipp = crate::geom::indices_per_prim(&info) as usize;
    let out_total = prims * ipp;

    // Slot -> (emit corner, input vertex id).
    let mut corners: Vec<u32> = Vec::with_capacity(out_total);
    let mut input_at: Vec<u32> = Vec::with_capacity(out_total);
    for p in 0..prims as u32 {
        match info.out_mode {
            crate::geom::OutMode::Points => {
                for k in 0..info.emits {
                    corners.push(k);
                    input_at.push(input_vertices[(p * in_per_prim) as usize]);
                }
            }
            crate::geom::OutMode::TriangleStrip => {
                let tris = info.emits.saturating_sub(2);
                for t in 0..tris {
                    // GL strip winding: odd triangles are emitted reversed.
                    let (a, b, d): (u32, u32, u32) = if t % 2 == 0 {
                        (t, t + 1, t + 2)
                    } else {
                        (t + 2, t + 1, t)
                    };
                    for k in [a, b, d] {
                        corners.push(k);
                        input_at.push(match info.in_mode {
                            crate::geom::InMode::Triangles => input_vertices[(p * 3 + k.min(2)) as usize],
                            crate::geom::InMode::Points => input_vertices[p as usize],
                        });
                    }
                }
            }
        }
    }

    let u32s = |v: &[u32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    hidden_buffer(s, 0, u32s(&corners));
    hidden_buffer(s, 1, u32s(&(0..out_total as u32).map(|s| s / ipp as u32).collect::<Vec<_>>()));
    hidden_buffer(s, 2, u32s(&input_at));

    // Expand every application attribute stream to slot order (cached per version).
    for input in vertex_inputs(c, exe) {
        let Some(a) = input.array else { continue };
        if a.buffer >= GEOM_NAME_BASE {
            continue;
        }
        let span = attrib_span(&a.format);
        let mut expanded = Vec::with_capacity(out_total * span);
        let version = s.buffers.get(a.buffer).map(|b| b.version).unwrap_or(0);
        let key = (a.buffer as u64) << 32
            | ((a.address as u64) ^ ((a.stride as u64) << 20) ^ ((span as u64) << 44) ^ (version << 8))
            | ((out_total as u64) << 52);
        let slot = 4 + input.location;
        if c.caches.geom_expanded.get(&slot) != Some(&key) {
            for &v in &input_at {
                let bytes = attrib_bytes(s, &a, v as usize, span)?;
                expanded.extend_from_slice(&bytes);
            }
            let data = std::mem::take(&mut expanded);
            hidden_buffer(s, slot, data);
            c.caches.geom_expanded.insert(slot, key);
        }
    }
    let _ = out_total;

    Ok(DrawCall {
        mode: match info.out_mode {
            crate::geom::OutMode::Points => gl::POINTS,
            crate::geom::OutMode::TriangleStrip => gl::TRIANGLES,
        },
        count: out_total as u32,
        indices: Indices::Arrays { first: 0 },
        base_vertex: 0,
        instances: call.instances,
    })
}

/// One element of `a` for input vertex `index`, from the buffer's CPU copy or client memory.
fn attrib_bytes(s: &Shared, a: &ArraySource, index: usize, span: usize) -> Result<Vec<u8>, u32> {
    if a.buffer != 0 {
        let buffer = s.buffers.get(a.buffer).ok_or(gl::INVALID_OPERATION)?;
        let start = a.address + index * a.stride as usize;
        return Ok(buffer.data.get(start..start + span).ok_or(gl::INVALID_OPERATION)?.to_vec());
    }
    // SAFETY: GL requires client arrays to cover every referenced vertex.
    let ptr = a.address as *const u8;
    Ok(unsafe { std::slice::from_raw_parts(ptr.add(index * a.stride as usize), span) }.to_vec())
}

// ---------------------------------------------------------------------------------------------
// Vertex streams

#[derive(Clone, Copy)]
struct ArraySource {
    format: AttribFormat,
    buffer: u32,
    /// Offset in the buffer, or client address.
    address: usize,
    stride: u32,
    divisor: u32,
}

struct Input {
    location: u32,
    kind: InputKind,
    components: u32,
    array: Option<ArraySource>,
    constant: [u8; 16],
}

impl Input {
    fn direct(&self) -> Option<wgpu::VertexFormat> {
        let a = self.array?;
        if a.divisor > 1 || a.stride % 4 != 0 || a.stride > 2048 {
            return None;
        }
        vertex::direct_format(&a.format, self.kind, self.components)
    }

}

fn vertex_inputs(c: &Context, exe: &Executable) -> Vec<Input> {
    let vao = c.vao();
    let mut out = Vec::new();
    for var in &exe.linked.inputs {
        let (kind, components, _) = vertex::input_shape(var.gl_type);
        for l in 0..var.locations.max(1) {
            let location = var.location + l;
            let i = location as usize;
            if i >= crate::state::MAX_VERTEX_ATTRIBS {
                continue;
            }
            // Geometry-conversion streams are generated per draw (see expand_geometry).
            if exe.geometry.is_some() {
                let slot = match var.name.as_str() {
                    crate::geom::CORNER_VAR => Some(0),
                    crate::geom::PRIM_VAR => Some(1),
                    "rustgl_vertex" => Some(2),
                    _ => None,
                };
                if let Some(slot) = slot {
                    out.push(Input {
                        location,
                        kind,
                        components,
                        array: Some(ArraySource {
                            format: crate::vertex::AttribFormat {
                                size: 1,
                                ty: gl::UNSIGNED_INT,
                                normalized: false,
                                integer: true,
                                bgra: false,
                                relative_offset: 0,
                                binding: 0,
                            },
                            buffer: GEOM_NAME_BASE + slot,
                            address: 0,
                            stride: 4,
                            divisor: 0,
                        }),
                        constant: [0; 16],
                    });
                    continue;
                }
            }
            let array = vao.is_enabled(i).then(|| {
                let format = vao.attribs[i];
                let binding = vao.bindings[format.binding as usize];
                ArraySource {
                    format,
                    buffer: binding.buffer,
                    address: binding.offset.wrapping_add(format.relative_offset as usize),
                    stride: binding.stride,
                    divisor: binding.divisor,
                }
            });
            // A null client pointer would crash; use the current value instead.
            let array = array.filter(|a| a.buffer != 0 || a.address != 0);
            let value = crate::compat::current_attrib(c, &var.name).unwrap_or(c.state.attribs[i]);
            out.push(Input {
                location,
                kind,
                components,
                array,
                constant: vertex::constant_bytes(value, kind),
            });
        }
    }
    out
}

enum StreamSource {
    /// Read straight from a buffer object, starting at `base`.
    Buffer { name: u32, base: usize },
    /// Copy from client memory starting at `base`; each vertex reads `span` bytes.
    Client { base: usize, span: u32 },
    /// Converted to 32-bit components on the CPU: (source, kind).
    Converted { attributes: Vec<(ArraySource, InputKind)> },
    Constant(Vec<u8>),
}

struct Stream {
    layout: VertexLayout,
    source: StreamSource,
    divisor: u32,
    /// Bytes of one element actually read (for bounds checks).
    end: u64,
}

fn step_of(divisor: u32) -> wgpu::VertexStepMode {
    if divisor == 0 {
        wgpu::VertexStepMode::Vertex
    } else {
        wgpu::VertexStepMode::Instance
    }
}

fn plan_streams(inputs: &[Input], convert_all: bool) -> Vec<Stream> {
    let mut direct: Vec<(ArraySource, wgpu::VertexFormat, u32)> = Vec::new();
    let mut converted: [Vec<(ArraySource, InputKind, u32)>; 2] = Default::default();
    let mut constants: Vec<(u32, InputKind, [u8; 16])> = Vec::new();
    for input in inputs {
        match input.array {
            None => constants.push((input.location, input.kind, input.constant)),
            Some(a) => match input.direct().filter(|_| !convert_all) {
                Some(format) => direct.push((a, format, input.location)),
                None => converted[usize::from(a.divisor != 0)].push((a, input.kind, input.location)),
            },
        }
    }
    direct.sort_by_key(|(a, _, _)| (a.buffer, a.stride, a.divisor, a.address));
    let mut streams: Vec<Stream> = Vec::new();
    // Group interleaved attributes into one vertex buffer.
    for (a, format, location) in direct {
        let size = format.size();
        let alignment = size.min(4);
        // wgpu requires every attribute to end within the stride.
        let fits = |base: usize| {
            let relative = (a.address - base) as u64;
            relative % alignment == 0 && relative + size <= a.stride as u64
        };
        let group = streams.iter_mut().find(|st| {
            st.divisor == a.divisor
                && st.layout.stride == a.stride as u64
                && match st.source {
                    StreamSource::Buffer { name, base } => name == a.buffer && a.address >= base && fits(base) && a.stride > 0,
                    StreamSource::Client { base, .. } => a.buffer == 0 && a.address >= base && fits(base) && a.stride > 0,
                    _ => false,
                }
        });
        let (stream, base) = match group {
            Some(st) => {
                let base = match st.source {
                    StreamSource::Buffer { base, .. } | StreamSource::Client { base, .. } => base,
                    _ => 0,
                };
                (st, base)
            }
            None => {
                // Vertex buffer offsets must be 4-aligned.
                let base = if a.buffer == 0 { a.address } else { a.address & !3 };
                if !fits(base) {
                    converted[usize::from(a.divisor != 0)].push((
                        a,
                        input_kind_of(format),
                        location,
                    ));
                    continue;
                }
                streams.push(Stream {
                    layout: VertexLayout {
                        stride: a.stride as u64,
                        step: step_of(a.divisor),
                        attributes: Vec::new(),
                    },
                    source: if a.buffer == 0 {
                        StreamSource::Client { base, span: 0 }
                    } else {
                        StreamSource::Buffer { name: a.buffer, base }
                    },
                    divisor: a.divisor,
                    end: 0,
                });
                (streams.last_mut().expect("pushed"), base)
            }
        };
        let relative = (a.address - base) as u64;
        stream.layout.attributes.push(wgpu::VertexAttribute {
            format,
            offset: relative,
            shader_location: location,
        });
        stream.end = stream.end.max(relative + size);
        if let StreamSource::Client { span, .. } = &mut stream.source {
            *span = stream.end as u32;
        }
    }
    for (rate, list) in converted.iter().enumerate() {
        if list.is_empty() {
            continue;
        }
        let mut attributes = Vec::new();
        let mut offset = 0;
        for &(a, kind, location) in list {
            let format = vertex::converted_format(&a.format, kind);
            attributes.push(wgpu::VertexAttribute {
                format,
                offset,
                shader_location: location,
            });
            offset += format.size();
        }
        streams.push(Stream {
            layout: VertexLayout {
                stride: offset,
                step: step_of(rate as u32),
                attributes,
            },
            source: StreamSource::Converted {
                attributes: list.iter().map(|&(a, k, _)| (a, k)).collect(),
            },
            divisor: rate as u32,
            end: offset,
        });
    }
    if !constants.is_empty() {
        let mut data = Vec::with_capacity(constants.len() * 16);
        let attributes = constants
            .iter()
            .enumerate()
            .map(|(i, &(location, kind, bytes))| {
                data.extend_from_slice(&bytes);
                let format = match kind {
                    InputKind::Float => wgpu::VertexFormat::Float32x4,
                    InputKind::Sint => wgpu::VertexFormat::Sint32x4,
                    InputKind::Uint => wgpu::VertexFormat::Uint32x4,
                };
                wgpu::VertexAttribute {
                    format,
                    offset: i as u64 * 16,
                    shader_location: location,
                }
            })
            .collect();
        // Current values are per-instance data repeated for every instance: a stride of 0
        // means "tightly packed" to GL drivers.
        streams.push(Stream {
            layout: VertexLayout {
                stride: data.len() as u64,
                step: wgpu::VertexStepMode::Instance,
                attributes,
            },
            source: StreamSource::Constant(data),
            divisor: 1,
            end: 0,
        });
    }
    streams
}

fn input_kind_of(format: wgpu::VertexFormat) -> InputKind {
    use wgpu::VertexFormat as F;
    match format {
        F::Sint8 | F::Sint8x2 | F::Sint8x4 | F::Sint16 | F::Sint16x2 | F::Sint16x4 | F::Sint32 | F::Sint32x2
        | F::Sint32x3 | F::Sint32x4 => InputKind::Sint,
        F::Uint8 | F::Uint8x2 | F::Uint8x4 | F::Uint16 | F::Uint16x2 | F::Uint16x4 | F::Uint32 | F::Uint32x2
        | F::Uint32x3 | F::Uint32x4 => InputKind::Uint,
        _ => InputKind::Float,
    }
}

/// Bytes of a vertex buffer attribute source: a buffer object or client memory.
fn read_source<'a>(s: &'a Shared, a: &ArraySource, element: usize) -> &'a [u8] {
    let size = vertex::element_size(a.format.size, a.format.ty).unwrap_or(4) as usize;
    let at = a.address.wrapping_add(element * a.stride as usize);
    if a.buffer == 0 {
        // SAFETY: GL requires client arrays to cover every vertex the draw references.
        unsafe { std::slice::from_raw_parts(at as *const u8, size) }
    } else {
        s.buffers
            .get(a.buffer)
            .and_then(|b| b.data.get(at..at + size))
            .unwrap_or(&[])
    }
}

/// Hash a stream's source identity into `hasher` so the converted-stream cache can
/// detect when source data has changed.
fn hash_stream_source(hasher: &mut FxHasher, stream: &Stream, s: &Shared) {
    match &stream.source {
        StreamSource::Buffer { name, base } => {
            hasher.write_u32(*name);
            hasher.write_usize(*base);
            if let Some(buf) = s.buffers.get(*name) {
                hasher.write_u64(buf.version);
            } else {
                hasher.write_u64(0);
            }
        }
        StreamSource::Client { base, span } => {
            hasher.write_usize(*base);
            hasher.write_u32(*span);
        }
        StreamSource::Converted { attributes } => {
            for (a, kind) in attributes {
                hasher.write_u32(a.format.size);
                hasher.write_u32(a.format.ty);
                hasher.write_u8(a.format.normalized as u8);
                hasher.write_u8(a.format.integer as u8);
                hasher.write_u8(match *kind {
                    vertex::InputKind::Float => 0,
                    vertex::InputKind::Sint => 1,
                    vertex::InputKind::Uint => 2,
                });
                hasher.write_u32(a.buffer);
                hasher.write_usize(a.address);
                hasher.write_u32(a.stride);
                hasher.write_u32(a.divisor);
                if let Some(buf) = s.buffers.get(a.buffer) {
                    hasher.write_u64(buf.version);
                }
            }
        }
        StreamSource::Constant(_) => {
            hasher.write_u8(1); // constant data never changes
        }
    }
    hasher.write_u64(stream.layout.stride);
    hasher.write_u32(stream.divisor);
    hasher.write_u64(stream.end);
}

/// Create a dedicated GPU buffer for `data`, returning `(buffer, offset, size)`.
/// The buffer persists across frames; contents are written once and reused on cache hits.
fn dedicate_buffer(
    c: &mut Context,
    data: &[u8],
    min_size: u64,
) -> Result<(wgpu::Buffer, u64, u64), u32> {
    let device = &c.gpu.device;
    let queue = &c.gpu.queue;
    let size = min_size.max(data.len() as u64);

    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("converted vertex stream"),
        size,
        usage: BUFFER_USAGES,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buffer, 0, data);
    Ok((buffer, 0, size))
}

fn realize_streams(
    c: &mut Context,
    s: &mut Shared,
    streams: &[Stream],
    plan: &Plan,
    instances: u32,
) -> Result<Vec<(wgpu::Buffer, u64, u64)>, u32> {
    // Only cache converted buffer-backed streams. `StreamSource::Buffer` is already
    // cached inside `Buffer::realize` (caching it here only hashes/clones and keeps
    // deleted buffers alive). Raw client pointers and constants have unstable identity:
    // allocator reuse hands a freed display-list batch's address to the next draw, and
    // constants (the current color) differ per draw.
    let cacheable = streams.iter().any(|st| matches!(st.source, StreamSource::Converted { .. }))
        && streams.iter().all(|stream| match &stream.source {
            StreamSource::Buffer { .. } => true,
            StreamSource::Converted { attributes } => attributes.iter().all(|(a, _)| a.buffer != 0),
            _ => false,
        });
    let cache_key = cacheable.then(|| {
        let mut hasher = FxHasher::default();
        for stream in streams {
            hash_stream_source(&mut hasher, stream, s);
        }
        hasher.finish()
    });

    // Check cache: if all streams are cached and buffers are large enough, reuse.
    let elements_per_stream: Vec<u64> = streams
        .iter()
        .map(|stream| {
            if stream.divisor != 0 {
                instances.div_ceil(stream.divisor) as u64
            } else {
                plan.max_vertex as u64 + 1
            }
        })
        .collect();
    let needed_sizes: Vec<u64> = streams
        .iter()
        .zip(&elements_per_stream)
        .map(|(stream, elements)| (elements - 1) * stream.layout.stride + stream.end)
        .collect();

    if let Some(cache_key) = cache_key {
        if let Some((cached_buffers, _cached_sizes)) = c.caches.converted_streams.get(&cache_key) {
            if cached_buffers.len() == streams.len()
                && cached_buffers
                    .iter()
                    .zip(needed_sizes.iter())
                    .all(|((_, _, cached_size), needed)| cached_size >= needed)
            {
                return Ok(cached_buffers.clone());
            }
        }
    }

    let mut out = Vec::with_capacity(streams.len());
    for (stream, elements) in streams.iter().zip(&elements_per_stream) {
        let stride = stream.layout.stride;
        let bound = match &stream.source {
            StreamSource::Buffer { name, base } => {
                let buffer = s.buffers.get_mut(*name).ok_or(gl::INVALID_OPERATION)?;
                let len = buffer.data.len();
                let total = padded_size(len);
                if *base as u64 >= total {
                    return Err(gl::INVALID_OPERATION);
                }
                let (gpu_buffer, offset) = buffer.realize(&mut c.frame);
                let size = total - *base as u64;
                // wgpu rejects (and so loses the whole pass for) draws reading past the end.
                if plan.index.is_none() && stream.divisor == 0 {
                    let needed = (plan.first as u64 + plan.count as u64 - 1) * stride + stream.end;
                    if needed > size {
                        return Err(gl::INVALID_OPERATION);
                    }
                }
                if stream.divisor != 0 && (elements - 1) * stride + stream.end > size {
                    return Err(gl::INVALID_OPERATION);
                }
                (gpu_buffer, offset + *base as u64, size)
            }
            StreamSource::Client { base, span } => {
                let length = ((elements - 1) * stride + *span as u64) as usize;
                // SAFETY: GL requires client arrays to cover every referenced vertex.
                let data = unsafe { std::slice::from_raw_parts(*base as *const u8, length) };
                let (buf, offset) = c.frame.upload_padded(data, length as u64);
                (buf, offset, length as u64)
            }
            StreamSource::Converted { attributes } => {
                let mut data = Vec::with_capacity((elements * stride) as usize);
                for element in 0..*elements as usize {
                    for (a, kind) in attributes {
                        // Instance rates above 1 are expanded to one element per instance.
                        let index = element / a.divisor.max(1) as usize;
                        let src = read_source(s, a, index);
                        vertex::convert_element(src, &a.format, *kind, &mut data);
                    }
                }
                let needed = (elements - 1) * stride + stream.end;
                if cacheable {
                    dedicate_buffer(c, &data, needed)?
                } else {
                    let size = needed.max(data.len() as u64);
                    let (buf, offset) = c.frame.upload_padded(&data, size);
                    (buf, offset, size)
                }
            }
            StreamSource::Constant(data) => {
                let data = data.repeat(instances as usize);
                let size = data.len() as u64;
                let (buf, offset) = c.frame.upload_padded(&data, size);
                (buf, offset, size)
            }
        };
        out.push(bound);
    }

    // Store in cache for reuse next frame (only for stable-identity converted streams).
    if let Some(cache_key) = cache_key {
        let sizes: Vec<u64> = out.iter().map(|(_, _, s)| *s).collect();
        c.caches.converted_streams.insert(cache_key, (out.clone(), sizes));
    }

    Ok(out)
}
