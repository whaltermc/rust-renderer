//! Shader and program objects, linking, and uniform state.

use std::borrow::Cow;
use std::hash::Hasher;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHasher};
use rustgl_glsl::{Linked, LinkOptions, Stage, Uniform};

use crate::buffer::next_version;
use crate::consts as gl;
use crate::context::{Context, Shared};
use crate::device::Gpu;
use crate::draw::{Layouts, PipelineKey};

#[derive(Default)]
pub struct Shader {
    pub kind: u32,
    pub source: String,
    pub compiled: bool,
    pub log: String,
    pub delete_pending: bool,
    pub attach_count: u32,
}

pub struct Program {
    pub shaders: Vec<u32>,
    pub attrib_bindings: Vec<(String, u32)>,
    pub frag_bindings: Vec<(String, u32, u32)>,
    pub link_status: bool,
    pub validate_status: bool,
    pub log: String,
    pub delete_pending: bool,
    pub exe: Option<Box<Executable>>,
    pub varyings: Vec<String>,
}

impl Default for Program {
    fn default() -> Self {
        Self {
            shaders: Vec::new(),
            attrib_bindings: Vec::new(),
            frag_bindings: Vec::new(),
            link_status: false,
            validate_status: false,
            log: String::new(),
            delete_pending: false,
            exe: None,
            varyings: Vec::new(),
        }
    }
}

pub enum ShaderProgramObject {
    Shader(Shader),
    Program(Program),
}

/// A linked program: modules, reflection, uniform storage and pipeline caches.
pub struct Executable {
    pub serial: u64,
    pub linked: Arc<Linked>,
    pub vs: Option<wgpu::ShaderModule>,
    pub fs: Option<wgpu::ShaderModule>,
    pub cs: Option<wgpu::ShaderModule>,
    /// Contents of each default uniform block.
    pub uniform_data: Vec<Vec<u8>>,
    pub uniform_version: u64,
    /// Last upload of each default block: (buffer, offset, version, epoch).
    pub uploaded: Vec<Option<(wgpu::Buffer, u64, u64, u64)>>,
    /// Fixed-function state behind each of `linked.builtins`.
    pub builtins: Vec<crate::compat::Builtin>,
    /// Texture unit of every element of every sampler uniform.
    pub sampler_units: Vec<Vec<u32>>,
    pub block_bindings: Vec<u32>,
    /// Uniform location -> (uniform index, array element).
    pub locations: Vec<(usize, u32)>,
    pub layouts: FxHashMap<u64, Layouts>,
    /// `None` records a pipeline that failed to build.
    pub pipelines: FxHashMap<PipelineKey, Option<wgpu::RenderPipeline>>,
    /// Compute pipelines keyed by (workgroup_size_x, workgroup_size_y, workgroup_size_z).
    pub compute_pipelines: FxHashMap<(u32, u32, u32), Option<wgpu::ComputePipeline>>,
    /// Present when a geometry shader was folded into the vertex stage: the draw
    /// path must expand the vertex stream per output slot (see geom.rs).
    pub geometry: Option<crate::geom::GeometryInfo>,
}

pub fn shader_stage(kind: u32) -> Option<Stage> {
    Some(match kind {
        gl::VERTEX_SHADER => Stage::Vertex,
        gl::FRAGMENT_SHADER => Stage::Fragment,
        gl::GEOMETRY_SHADER => Stage::Geometry,
        gl::TESS_CONTROL_SHADER => Stage::TessControl,
        gl::TESS_EVALUATION_SHADER => Stage::TessEval,
        gl::COMPUTE_SHADER => Stage::Compute,
        _ => return None,
    })
}

pub fn compile(gpu: &Gpu, shader: &mut Shader) {
    let Some(stage) = shader_stage(shader.kind) else {
        return;
    };
    // Hash (stage, source) for cache lookup.
    let mut hasher = FxHasher::default();
    hasher.write_u32(stage as u32);
    hasher.write(shader.source.as_bytes());
    let hash = hasher.finish();

    // Return cached result if this exact source was compiled before.
    if let Some((ok, log)) = gpu.compile_cache.lock().get(&hash) {
        shader.compiled = *ok;
        shader.log = log.clone();
        return;
    }

    let (ok, log) = rustgl_glsl::check(stage, &shader.source);
    shader.compiled = ok;
    shader.log = log.clone();
    gpu.compile_cache.lock().insert(hash, (ok, log));
    if !ok {
        log::warn!("shader compile failed:\n{}", shader.log);
    }
}

fn module(gpu: &Gpu, words: &[u32], label: &str) -> Result<wgpu::ShaderModule, String> {
    // Hash SPIR-V words for cache lookup.
    let mut hasher = FxHasher::default();
    for &w in words {
        hasher.write_u32(w);
    }
    let hash = hasher.finish();

    // Return cached module if we already created this exact SPIR-V.
    if let Some(cached) = gpu.shader_module_cache.lock().get(&hash) {
        return Ok(cached.clone());
    }

    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::SpirV(Cow::Borrowed(words)),
    });
    match crate::device::pop_error_scope(scope) {
        Some(e) => Err(e.to_string()),
        None => {
            gpu.shader_module_cache.lock().insert(hash, module.clone());
            Ok(module)
        }
    }
}

/// Vertex shader used when a program has only a fragment shader (fixed-function vertex stage).
const FIXED_VERTEX: &str = "#version 120\nvoid main() {\n    gl_Position = ftransform();\n    gl_FrontColor = gl_Color;\n    gl_TexCoord[0] = gl_TextureMatrix[0] * gl_MultiTexCoord0;\n    gl_TexCoord[1] = gl_TextureMatrix[1] * gl_MultiTexCoord1;\n    gl_FogFragCoord = length((gl_ModelViewMatrix * gl_Vertex).xyz);\n}\n";

/// Builds an executable from shader sources.
pub fn build(
    gpu: &Gpu,
    sources: &[(Stage, &str)],
    attrib_bindings: &[(String, u32)],
    frag_bindings: &[(String, u32, u32)],
) -> Result<Box<Executable>, String> {
    // Geometry shaders are folded into the vertex stage (see geom.rs); tessellation
    // has no static equivalent and stays rejected.
    if sources.iter().any(|(s, _)| matches!(s, Stage::TessControl | Stage::TessEval)) {
        return Err("tessellation shaders are not supported by the wgpu backend".into());
    }
    let mut geometry_info = None;

    let is_compute_only = sources.iter().all(|(s, _)| *s == Stage::Compute);

    let mut sources = sources.to_vec();
    // Keeps converted sources alive for the rest of the function.
    let mut owned_sources: Vec<(Stage, String)> = Vec::new();
    if !is_compute_only {
        if !sources.iter().any(|(s, _)| *s == Stage::Vertex) {
            sources.push((Stage::Vertex, FIXED_VERTEX));
        }
        if !sources.iter().any(|(s, _)| *s == Stage::Fragment) {
            // wgpu needs a fragment stage whenever there are color attachments.
            sources.push((Stage::Fragment, "#version 330 core\nvoid main() {}\n"));
        }
        // Fold a geometry shader into the vertex stage: glslang then compiles a plain
        // vertex shader, and the draw path expands the vertex stream per output slot.
        if let Some(gs_at) = sources.iter().position(|(s, _)| *s == Stage::Geometry) {
            let (_, gs_source) = sources[gs_at];
            let Some(vs_at) = sources.iter().position(|(s, _)| *s == Stage::Vertex) else {
                return Err("geometry shader requires a vertex shader".into());
            };
            let vs_source = sources[vs_at].1;
            let (combined, info) = crate::geom::convert(vs_source, gs_source)?;
            owned_sources = sources
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != gs_at)
                .map(|(i, (s, src))| {
                    if *s == Stage::Vertex {
                        (Stage::Vertex, combined.clone())
                    } else {
                        (*s, (*src).to_string())
                    }
                })
                .collect();
            sources = owned_sources.iter().map(|(s, src)| (*s, src.as_str())).collect();
            geometry_info = Some(info);
        }
    }
    // Hash sources + bindings for linked-cache lookup.
    let mut hasher = FxHasher::default();
    for (stage, source) in &sources {
        hasher.write_u32(*stage as u32);
        hasher.write(source.as_bytes());
    }
    for (name, binding) in attrib_bindings {
        hasher.write(name.as_bytes());
        hasher.write_u32(*binding);
    }
    for (name, binding, location) in frag_bindings {
        hasher.write(name.as_bytes());
        hasher.write_u32(*binding);
        hasher.write_u32(*location);
    }
    let link_hash = hasher.finish();

    // Return cached linked result if the same sources/bindings were linked before.
    // The guard must be dropped before the miss path re-locks the same mutex:
    // `if let Some(x) = mutex.lock().get(..)` keeps the guard alive across the
    // whole if/else, so a plain `.lock()` inside `else` self-deadlocks the
    // thread on every cache miss — Minecraft froze forever on its first
    // glLinkProgram at boot (black screen, any backend).
    let linked = {
        let cached = gpu.linked_cache.lock().get(&link_hash).cloned();
        match cached {
            Some(cached) => cached,
            None => {
                let linked = rustgl_glsl::link(
                    &sources,
                    &LinkOptions {
                        attrib_bindings: attrib_bindings.to_vec(),
                        frag_bindings: frag_bindings.to_vec(),
                        clip_fix: true,
                        alpha_test: true,
                    },
                )?;
                let arc = Arc::new(linked);
                gpu.linked_cache.lock().insert(link_hash, Arc::clone(&arc));
                arc
            }
        }
    };
    let mut vs: Option<wgpu::ShaderModule> = None;
    let mut fs: Option<wgpu::ShaderModule> = None;
    let mut cs: Option<wgpu::ShaderModule> = None;
    for (stage, words) in &linked.stages {
        match stage {
            Stage::Vertex => vs = Some(module(gpu, words, "vertex")?),
            Stage::Fragment => fs = Some(module(gpu, words, "fragment")?),
            Stage::Compute => cs = Some(module(gpu, words, "compute")?),
            _ => {}
        }
    }
    if is_compute_only {
        let Some(cs) = cs else {
            return Err("no compute shader".into());
        };
        let uniform_data: Vec<Vec<u8>> = linked.defaults.iter().map(|d| vec![0; d.size as usize]).collect();
        let block_bindings = linked.blocks.iter().map(|b| b.binding).collect();
        let mut locations = Vec::new();
        for (i, u) in linked.uniforms.iter().enumerate() {
            if u.location >= 0 {
                let start = u.location as usize;
                if locations.len() < start + u.array_size as usize {
                    locations.resize(start + u.array_size as usize, (usize::MAX, 0));
                }
                for e in 0..u.array_size {
                    locations[start + e as usize] = (i, e);
                }
            }
        }
        let uploaded = vec![None; uniform_data.len()];
        let builtins = linked.builtins.iter().map(|u| crate::compat::classify(&u.name)).collect();
        return Ok(Box::new(Executable {
            serial: next_version(),
            linked,
            vs: Default::default(),
            fs: None,
            cs: Some(cs),
            uniform_data,
            uniform_version: next_version(),
            uploaded,
            builtins,
            sampler_units: Vec::new(),
            block_bindings,
            locations,
            layouts: Default::default(),
            pipelines: Default::default(),
            compute_pipelines: Default::default(),
            geometry: None,
        }));
    }
    let Some(vs) = vs else {
        return Err("no vertex shader".into());
    };
    let uniform_data: Vec<Vec<u8>> = linked.defaults.iter().map(|d| vec![0; d.size as usize]).collect();
    let sampler_units = linked
        .samplers
        .iter()
        .map(|s| (0..s.count.max(1)).map(|i| s.initial_unit + i).collect())
        .collect();
    let block_bindings = linked.blocks.iter().map(|b| b.binding).collect();
    let mut locations = Vec::new();
    for (i, u) in linked.uniforms.iter().enumerate() {
        if u.location >= 0 {
            let start = u.location as usize;
            if locations.len() < start + u.array_size as usize {
                locations.resize(start + u.array_size as usize, (usize::MAX, 0));
            }
            for e in 0..u.array_size {
                locations[start + e as usize] = (i, e);
            }
        }
    }
    let uploaded = vec![None; uniform_data.len()];
    let builtins = linked.builtins.iter().map(|u| crate::compat::classify(&u.name)).collect();
    // Resolve the converter's attribute locations from the linked program.
    if let Some(info) = geometry_info.as_mut() {
        for input in &linked.inputs {
            if input.name == crate::geom::CORNER_VAR {
                info.corner_attrib = input.location;
            } else if input.name == crate::geom::PRIM_VAR {
                info.prim_attrib = Some(input.location);
            }
        }
    }
    Ok(Box::new(Executable {
        serial: next_version(),
        linked,
        vs: Some(vs),
        fs,
        cs,
        uniform_data,
        uniform_version: next_version(),
        uploaded,
        builtins,
        sampler_units,
        block_bindings,
        locations,
        layouts: Default::default(),
        pipelines: Default::default(),
        compute_pipelines: Default::default(),
        geometry: geometry_info,
    }))
}

pub fn link_program(gpu: &Gpu, shared: &mut Shared, name: u32) {
    let Some(ShaderProgramObject::Program(program)) = shared.programs.get(name) else {
        return;
    };
    let attached = program.shaders.clone();
    let attribs = program.attrib_bindings.clone();
    let frags = program.frag_bindings.clone();
    let mut sources = Vec::new();
    let mut failure = None;
    for id in attached {
        match shared.programs.get(id) {
            Some(ShaderProgramObject::Shader(s)) if s.compiled => {
                if let Some(stage) = shader_stage(s.kind) {
                    sources.push((stage, s.source.clone()));
                }
            }
            _ => failure = Some("an attached shader is not compiled".to_string()),
        }
    }
    // GL allows several shader objects per stage; concatenate them without repeated directives.
    let mut merged: Vec<(Stage, String)> = Vec::new();
    for (stage, source) in sources {
        match merged.iter_mut().find(|(s, _)| *s == stage) {
            Some((_, text)) => {
                text.push('\n');
                for line in source.lines() {
                    if !line.trim_start().starts_with("#version") {
                        text.push_str(line);
                        text.push('\n');
                    }
                }
            }
            None => merged.push((stage, source)),
        }
    }
    let result = match failure {
        Some(e) => Err(e),
        None => {
            let refs: Vec<(Stage, &str)> = merged.iter().map(|(s, t)| (*s, t.as_str())).collect();
            build(gpu, &refs, &attribs, &frags)
        }
    };
    let Some(ShaderProgramObject::Program(program)) = shared.programs.get_mut(name) else {
        return;
    };
    match result {
        Ok(exe) => {
            program.log = exe.linked.log.clone();
            program.link_status = true;
            program.exe = Some(exe);
        }
        Err(e) => {
            log::warn!("program {name} link failed: {e}");
            for (stage, source) in &merged {
                log::debug!("program {name} {stage:?} source:\n{source}");
            }
            program.log = e;
            program.link_status = false;
            program.exe = None;
        }
    }
}

/// Scalar type of the data passed to a `glUniform*` call.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    F32,
    I32,
    U32,
    F64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Float,
    Int,
    Uint,
    Bool,
    Double,
    Sampler,
}

/// (scalar kind, rows, columns) of a GL uniform type.
pub fn type_shape(gl_type: u32) -> (Kind, u32, u32) {
    use Kind::*;
    match gl_type {
        gl::FLOAT => (Float, 1, 1),
        gl::FLOAT_VEC2 => (Float, 2, 1),
        gl::FLOAT_VEC3 => (Float, 3, 1),
        gl::FLOAT_VEC4 => (Float, 4, 1),
        gl::INT => (Int, 1, 1),
        gl::INT_VEC2 => (Int, 2, 1),
        gl::INT_VEC3 => (Int, 3, 1),
        gl::INT_VEC4 => (Int, 4, 1),
        gl::UNSIGNED_INT => (Uint, 1, 1),
        gl::UNSIGNED_INT_VEC2 => (Uint, 2, 1),
        gl::UNSIGNED_INT_VEC3 => (Uint, 3, 1),
        gl::UNSIGNED_INT_VEC4 => (Uint, 4, 1),
        gl::BOOL => (Bool, 1, 1),
        gl::BOOL_VEC2 => (Bool, 2, 1),
        gl::BOOL_VEC3 => (Bool, 3, 1),
        gl::BOOL_VEC4 => (Bool, 4, 1),
        gl::DOUBLE => (Double, 1, 1),
        gl::DOUBLE_VEC2 => (Double, 2, 1),
        gl::DOUBLE_VEC3 => (Double, 3, 1),
        gl::DOUBLE_VEC4 => (Double, 4, 1),
        gl::FLOAT_MAT2 => (Float, 2, 2),
        gl::FLOAT_MAT3 => (Float, 3, 3),
        gl::FLOAT_MAT4 => (Float, 4, 4),
        gl::FLOAT_MAT2x3 => (Float, 3, 2),
        gl::FLOAT_MAT2x4 => (Float, 4, 2),
        gl::FLOAT_MAT3x2 => (Float, 2, 3),
        gl::FLOAT_MAT3x4 => (Float, 4, 3),
        gl::FLOAT_MAT4x2 => (Float, 2, 4),
        gl::FLOAT_MAT4x3 => (Float, 3, 4),
        gl::DOUBLE_MAT2 => (Double, 2, 2),
        gl::DOUBLE_MAT3 => (Double, 3, 3),
        gl::DOUBLE_MAT4 => (Double, 4, 4),
        gl::DOUBLE_MAT2x3 => (Double, 3, 2),
        gl::DOUBLE_MAT2x4 => (Double, 4, 2),
        gl::DOUBLE_MAT3x2 => (Double, 2, 3),
        gl::DOUBLE_MAT3x4 => (Double, 4, 3),
        gl::DOUBLE_MAT4x2 => (Double, 2, 4),
        gl::DOUBLE_MAT4x3 => (Double, 3, 4),
        _ => (Sampler, 1, 1),
    }
}

struct Scalar;

impl Scalar {
    /// Reads component `i` of the client data as raw bits of the target kind.
    unsafe fn read(data: *const u8, i: usize, source: Source, kind: Kind) -> Option<u64> {
        let value = match source {
            Source::F32 => data.cast::<f32>().add(i).read_unaligned() as f64,
            Source::I32 => data.cast::<i32>().add(i).read_unaligned() as f64,
            Source::U32 => data.cast::<u32>().add(i).read_unaligned() as f64,
            Source::F64 => data.cast::<f64>().add(i).read_unaligned(),
        };
        Some(match (kind, source) {
            (Kind::Float, Source::F32 | Source::F64) => (value as f32).to_bits() as u64,
            (Kind::Int | Kind::Sampler, Source::I32) => (value as i32) as u32 as u64,
            (Kind::Uint, Source::U32) => value as u32 as u64,
            (Kind::Bool, _) => (value != 0.0) as u64,
            (Kind::Double, Source::F64 | Source::F32) => value.to_bits(),
            // Lenient: integer data for float uniforms, as some drivers accept.
            (Kind::Float, Source::I32 | Source::U32) => (value as f32).to_bits() as u64,
            _ => return None,
        })
    }
}

/// `glUniform*`: writes `count` elements of `rows`x`columns` client data at `location`.
///
/// # Safety
/// `data` must hold `count * rows * columns` values of `source` type.
pub unsafe fn set_uniform(
    exe: &mut Executable,
    location: i32,
    count: i32,
    source: Source,
    (rows, columns): (u32, u32),
    transpose: bool,
    data: *const u8,
) -> Result<(), u32> {
    if location == -1 {
        return Ok(());
    }
    if count < 0 {
        return Err(gl::INVALID_VALUE);
    }
    let &(index, element) = exe.locations.get(location as usize).ok_or(gl::INVALID_OPERATION)?;
    let uniform: &Uniform = exe.linked.uniforms.get(index).ok_or(gl::INVALID_OPERATION)?;
    let count = (count as u32).min(uniform.array_size - element);
    if count > 1 && !uniform.is_array {
        return Err(gl::INVALID_OPERATION);
    }
    let (kind, type_rows, type_cols) = type_shape(uniform.gl_type);
    let matrix = columns > 1;
    if kind == Kind::Sampler {
        if rows != 1 || columns != 1 || source != Source::I32 {
            return Err(gl::INVALID_OPERATION);
        }
        let sampler = uniform.sampler.ok_or(gl::INVALID_OPERATION)?;
        for i in 0..count {
            let unit = data.cast::<i32>().add(i as usize).read_unaligned();
            if unit < 0 || unit as usize >= crate::state::MAX_TEXTURE_UNITS {
                return Err(gl::INVALID_VALUE);
            }
            if let Some(u) = exe.sampler_units[sampler].get_mut((element + i) as usize) {
                *u = unit as u32;
            }
        }
        return Ok(());
    }
    if (matrix && (rows != type_rows || columns != type_cols)) || (!matrix && (type_cols != 1 || rows != type_rows)) {
        return Err(gl::INVALID_OPERATION);
    }
    let wide = kind == Kind::Double;
    let scalar_size = if wide { 8 } else { 4 };
    let per_element = (rows * columns) as usize;
    let mut changed = false;
    for slot in &uniform.slots {
        let block = &mut exe.uniform_data[slot.block];
        for e in 0..count {
            let base = slot.offset + (element + e) * slot.array_stride;
            for col in 0..columns {
                for row in 0..rows {
                    let src = e as usize * per_element
                        + if transpose {
                            (row * columns + col) as usize
                        } else {
                            (col * rows + row) as usize
                        };
                    let Some(bits) = Scalar::read(data, src, source, kind) else {
                        return Err(gl::INVALID_OPERATION);
                    };
                    let offset = if !matrix {
                        base + row * scalar_size
                    } else if slot.row_major {
                        base + row * slot.matrix_stride + col * scalar_size
                    } else {
                        base + col * slot.matrix_stride + row * scalar_size
                    } as usize;
                    let end = offset + scalar_size as usize;
                    if end > block.len() {
                        continue;
                    }
                    let bytes = bits.to_le_bytes();
                    let target = &mut block[offset..end];
                    if target != &bytes[..scalar_size as usize] {
                        target.copy_from_slice(&bytes[..scalar_size as usize]);
                        changed = true;
                    }
                }
            }
        }
    }
    if changed {
        exe.uniform_version = next_version();
    }
    Ok(())
}

/// Reads back a uniform (`glGetUniform*`), one value per component.
pub fn get_uniform(exe: &Executable, location: i32) -> Option<Vec<f64>> {
    let &(index, element) = exe.locations.get(usize::try_from(location).ok()?)?;
    let uniform = exe.linked.uniforms.get(index)?;
    let (kind, rows, columns) = type_shape(uniform.gl_type);
    if kind == Kind::Sampler {
        let sampler = uniform.sampler?;
        return Some(vec![*exe.sampler_units[sampler].get(element as usize)? as f64]);
    }
    let slot = uniform.slots.first()?;
    let block = &exe.uniform_data[slot.block];
    let base = slot.offset + element * slot.array_stride;
    let size = if kind == Kind::Double { 8 } else { 4 };
    let mut out = Vec::new();
    for col in 0..columns {
        for row in 0..rows {
            let offset = if columns == 1 {
                base + row * size
            } else if slot.row_major {
                base + row * slot.matrix_stride + col * size
            } else {
                base + col * slot.matrix_stride + row * size
            } as usize;
            let bytes = block.get(offset..offset + size as usize)?;
            out.push(match kind {
                Kind::Float => f32::from_le_bytes(bytes.try_into().ok()?) as f64,
                Kind::Double => f64::from_le_bytes(bytes.try_into().ok()?),
                Kind::Int => i32::from_le_bytes(bytes.try_into().ok()?) as f64,
                _ => u32::from_le_bytes(bytes.try_into().ok()?) as f64,
            });
        }
    }
    Some(out)
}

/// Splits `name[3]` into `("name", 3)`.
fn split_index(name: &str) -> (&str, Option<u32>) {
    if let Some(stripped) = name.strip_suffix(']') {
        if let Some(open) = stripped.rfind('[') {
            if let Ok(i) = stripped[open + 1..].parse() {
                return (&name[..open], Some(i));
            }
        }
    }
    (name, None)
}

pub fn uniform_location(exe: &Executable, name: &str) -> i32 {
    let find = |n: &str| exe.linked.uniforms.iter().find(|u| u.name == n && u.block.is_none());
    if let Some(u) = find(name) {
        return u.location;
    }
    let (base, index) = split_index(name);
    match (find(base), index) {
        (Some(u), Some(i)) if u.is_array && i < u.array_size => u.location + i as i32,
        _ => -1,
    }
}

pub fn attrib_location(exe: &Executable, name: &str) -> i32 {
    let (base, index) = split_index(name);
    exe.linked
        .inputs
        .iter()
        .find(|v| v.name == name || v.name == base)
        .map_or(-1, |v| {
            let per = v.locations / v.array_size.max(1);
            (v.location + index.unwrap_or(0) * per) as i32
        })
}

pub fn frag_data_location(exe: &Executable, name: &str) -> i32 {
    let (base, index) = split_index(name);
    exe.linked
        .outputs
        .iter()
        .find(|v| v.name == name || v.name == base)
        .map_or(-1, |v| (v.location + index.unwrap_or(0)) as i32)
}

/// Writes renderer-supplied (fixed-function state) uniforms of compatibility shaders.
pub fn set_builtin(exe: &mut Executable, index: usize, element: u32, values: &[f32]) {
    let Some(u) = exe.linked.builtins.get(index) else {
        return;
    };
    let (kind, rows, columns) = type_shape(u.gl_type);
    let mut changed = false;
    for slot in &u.slots {
        let block = &mut exe.uniform_data[slot.block];
        for col in 0..columns {
            for row in 0..rows {
                let Some(&v) = values.get((col * rows + row) as usize) else {
                    continue;
                };
                let bits = match kind {
                    Kind::Int | Kind::Uint | Kind::Bool => v as i32 as u32,
                    _ => v.to_bits(),
                };
                let mut offset = slot.offset + element * slot.array_stride;
                offset += if columns == 1 {
                    row * 4
                } else {
                    col * slot.matrix_stride + row * 4
                };
                let offset = offset as usize;
                if offset + 4 <= block.len() && block[offset..offset + 4] != bits.to_le_bytes() {
                    block[offset..offset + 4].copy_from_slice(&bits.to_le_bytes());
                    changed = true;
                }
            }
        }
    }
    if changed {
        exe.uniform_version = next_version();
    }
}

/// The executable draws should use: the bound program's, or `None` for fixed function.
pub fn current<'a>(c: &Context, s: &'a mut Shared) -> Option<&'a mut Executable> {
    let name = c.state.program;
    match s.programs.get_mut(name)? {
        ShaderProgramObject::Program(p) => p.exe.as_deref_mut(),
        _ => None,
    }
}
