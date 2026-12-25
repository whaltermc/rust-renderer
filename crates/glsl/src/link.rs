//! Program linking: preprocessing, glslang, SPIR-V transforms and reflection.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::preprocess::{self, Options};
use crate::spirv::{self, dec, op, Info, Module, SamplerVar, Type};
use crate::{ffi, Stage};

#[derive(Clone, Debug, Default)]
pub struct LinkOptions {
    /// `glBindAttribLocation` requests.
    pub attrib_bindings: Vec<(String, u32)>,
    /// `glBindFragDataLocation[Indexed]` requests: (name, color number, index).
    pub frag_bindings: Vec<(String, u32, u32)>,
    /// Add the clip-space epilogue to the last vertex stage.
    pub clip_fix: bool,
    /// Emulate the fixed-function alpha test in compatibility fragment shaders.
    pub alpha_test: bool,
}

#[derive(Clone, Debug)]
pub struct IoVar {
    pub name: String,
    pub location: u32,
    pub gl_type: u32,
    pub array_size: u32,
    /// Number of consecutive locations used.
    pub locations: u32,
    pub flat: bool,
    pub index: u32,
}

/// Placement of a default-block uniform inside one stage's block.
#[derive(Clone, Copy, Debug)]
pub struct Slot {
    pub block: usize,
    pub offset: u32,
    pub array_stride: u32,
    pub matrix_stride: u32,
    pub row_major: bool,
}

#[derive(Clone, Debug)]
pub struct Uniform {
    pub name: String,
    pub gl_type: u32,
    pub array_size: u32,
    pub is_array: bool,
    /// Index into [`Linked::blocks`] for members of named uniform blocks.
    pub block: Option<usize>,
    pub offset: u32,
    pub array_stride: u32,
    pub matrix_stride: u32,
    pub row_major: bool,
    /// Per-stage default-block storage.
    pub slots: Vec<Slot>,
    pub sampler: Option<usize>,
    /// First location, or -1 for block members.
    pub location: i32,
}

#[derive(Clone, Debug)]
pub struct BlockInfo {
    pub name: String,
    pub size: u32,
    /// Initial `glUniformBlockBinding` value.
    pub binding: u32,
    pub vk_binding: u32,
    pub stage_mask: u32,
    pub uniforms: Vec<usize>,
}

#[derive(Clone, Debug)]
pub struct DefaultBlock {
    pub stage: Stage,
    pub size: u32,
    pub vk_binding: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SamplerDim {
    D1,
    D2,
    D3,
    Cube,
    Rect,
    Buffer,
}

#[derive(Clone, Debug)]
pub struct SamplerInfo {
    pub name: String,
    pub gl_type: u32,
    pub dim: SamplerDim,
    pub arrayed: bool,
    pub multisampled: bool,
    pub shadow: bool,
    /// 0 float, 1 int, 2 uint.
    pub component: u32,
    pub count: u32,
    pub is_array: bool,
    /// Binding of element 0's texture in set 1. Element `k` uses `vk_binding + 2k` for the
    /// texture and `vk_binding + 2k + 1` for the sampler; set 1 bindings are dense.
    pub vk_binding: u32,
    pub stage_mask: u32,
    pub initial_unit: u32,
}

#[derive(Clone, Debug)]
pub struct StorageBlockInfo {
    pub name: String,
    /// Initial `layout(binding = N)` value (0 if unspecified).
    pub binding: u32,
    /// Dense binding index in descriptor set 2.
    pub vk_binding: u32,
    pub stage_mask: u32,
    pub readonly: bool,
}

#[derive(Debug)]
pub struct Linked {
    pub stages: Vec<(Stage, Vec<u32>)>,
    pub log: String,
    pub inputs: Vec<IoVar>,
    pub outputs: Vec<IoVar>,
    /// Application-visible active uniforms.
    pub uniforms: Vec<Uniform>,
    /// Renderer-supplied uniforms (fixed-function state used by compatibility shaders).
    pub builtins: Vec<Uniform>,
    pub blocks: Vec<BlockInfo>,
    pub storage_blocks: Vec<StorageBlockInfo>,
    pub defaults: Vec<DefaultBlock>,
    pub samplers: Vec<SamplerInfo>,
    /// Stages (bit = stage index) using storage/atomic-counter buffers at set 2.
    pub atomics_mask: u32,
    pub flat_inputs: bool,
}

pub const DEFAULT_BLOCK: &str = "rr_Globals";

/// A uniform block variable waiting for its final binding number.
enum BlockRef {
    Default(usize),
    Named(usize),
}

fn glslang_link(units: &[(Stage, String)]) -> Result<(Vec<Vec<u32>>, String, String), String> {
    let stages: Vec<i32> = units.iter().map(|(s, _)| *s as i32).collect();
    let sources: Vec<std::ffi::CString> = units
        .iter()
        .map(|(_, s)| std::ffi::CString::new(s.replace('\0', " ")).expect("no interior nul"))
        .collect();
    let ptrs: Vec<*const std::os::raw::c_char> = sources.iter().map(|s| s.as_ptr()).collect();
    unsafe {
        let r = ffi::rr_glsl_link(stages.as_ptr(), ptrs.as_ptr(), units.len() as i32);
        let cstr = |p| std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
        let log = cstr(ffi::rr_glsl_log(r));
        if ffi::rr_glsl_ok(r) == 0 {
            ffi::rr_glsl_free(r);
            return Err(log);
        }
        let info = cstr(ffi::rr_glsl_info(r));
        let mut out = vec![Vec::new(); 6];
        for (i, slot) in out.iter_mut().enumerate() {
            let mut n = 0usize;
            let p = ffi::rr_glsl_spirv(r, i as i32, &mut n);
            if !p.is_null() && n > 0 {
                *slot = std::slice::from_raw_parts(p, n).to_vec();
            }
        }
        ffi::rr_glsl_free(r);
        Ok((out, log, info))
    }
}

struct Explicit {
    location: HashMap<(usize, bool, String), u32>,
    index: HashMap<(usize, bool, String), u32>,
    binding: HashMap<String, u32>,
}

fn parse_explicit(info: &str) -> Explicit {
    let mut e = Explicit {
        location: HashMap::new(),
        index: HashMap::new(),
        binding: HashMap::new(),
    };
    for line in info.lines() {
        let mut it = line.split(' ');
        let (Some(kind), Some(stage), Some(storage), Some(value), Some(name)) =
            (it.next(), it.next(), it.next(), it.next(), it.next())
        else {
            continue;
        };
        let (Ok(stage), Ok(value)) = (stage.parse::<usize>(), value.parse::<u32>()) else {
            continue;
        };
        let out = storage == "out";
        match kind {
            "L" => {
                e.location.insert((stage, out, name.to_string()), value);
            }
            "X" => {
                e.index.insert((stage, out, name.to_string()), value);
            }
            "B" => {
                e.binding.insert(name.to_string(), value);
            }
            _ => {}
        }
    }
    e
}

pub fn gl_type_of(info: &Info, ty: u32) -> u32 {
    let scalar = |t: u32| -> usize {
        match info.types.get(&t) {
            Some(Type::Float { width: 64 }) => 4,
            Some(Type::Int { signed: true, .. }) => 1,
            Some(Type::Int { signed: false, .. }) => 2,
            Some(Type::Bool) => 3,
            _ => 0,
        }
    };
    const SCALAR: [u32; 5] = [0x1406, 0x1404, 0x1405, 0x8B56, 0x140A];
    const VEC: [[u32; 3]; 5] = [
        [0x8B50, 0x8B51, 0x8B52],
        [0x8B53, 0x8B54, 0x8B55],
        [0x8DC6, 0x8DC7, 0x8DC8],
        [0x8B57, 0x8B58, 0x8B59],
        [0x8FFC, 0x8FFD, 0x8FFE],
    ];
    match info.types.get(&ty) {
        Some(Type::Vector { elem, count }) => VEC[scalar(*elem)][(*count as usize).clamp(2, 4) - 2],
        Some(Type::Matrix { column, count }) => {
            let (rows, elem) = match info.types.get(column) {
                Some(Type::Vector { elem, count }) => (*count, *elem),
                _ => (4, 0),
            };
            let double = scalar(elem) == 4;
            let (f, d) = match (*count, rows) {
                (2, 2) => (0x8B5A, 0x8F46),
                (3, 3) => (0x8B5B, 0x8F47),
                (4, 4) => (0x8B5C, 0x8F48),
                (2, 3) => (0x8B65, 0x8F49),
                (2, 4) => (0x8B66, 0x8F4A),
                (3, 2) => (0x8B67, 0x8F4B),
                (3, 4) => (0x8B68, 0x8F4C),
                (4, 2) => (0x8B69, 0x8F4D),
                _ => (0x8B6A, 0x8F4E),
            };
            if double {
                d
            } else {
                f
            }
        }
        _ => SCALAR[scalar(ty)],
    }
}

fn sampler_gl_type(component: u32, dim: SamplerDim, arrayed: bool, ms: bool, shadow: bool) -> u32 {
    use SamplerDim::*;
    let c = component as usize;
    if ms {
        return if arrayed { [0x910B, 0x910C, 0x910D][c] } else { [0x9108, 0x9109, 0x910A][c] };
    }
    match (dim, arrayed) {
        (D1, false) => if shadow { 0x8B61 } else { [0x8B5D, 0x8DC9, 0x8DD1][c] },
        (D1, true) => if shadow { 0x8DC3 } else { [0x8DC0, 0x8DCE, 0x8DD6][c] },
        (D2, false) => if shadow { 0x8B62 } else { [0x8B5E, 0x8DCA, 0x8DD2][c] },
        (D2, true) => if shadow { 0x8DC4 } else { [0x8DC1, 0x8DCF, 0x8DD7][c] },
        (D3, _) => [0x8B5F, 0x8DCB, 0x8DD3][c],
        (Cube, false) => if shadow { 0x8DC5 } else { [0x8B60, 0x8DCC, 0x8DD4][c] },
        (Cube, true) => if shadow { 0x900D } else { [0x900C, 0x900E, 0x900F][c] },
        (Rect, _) => if shadow { 0x8B64 } else { [0x8B63, 0x8DCD, 0x8DD5][c] },
        (Buffer, _) => [0x8DC2, 0x8DD0, 0x8DD8][c],
    }
}

fn type_size(info: &Info, ty: u32, matrix_stride: u32, row_major: bool) -> u32 {
    match info.types.get(&ty) {
        Some(Type::Float { width } | Type::Int { width, .. }) => width / 8,
        Some(Type::Bool) => 4,
        Some(Type::Vector { elem, count }) => count * type_size(info, *elem, 0, false),
        Some(Type::Matrix { column, count }) => {
            let rows = match info.types.get(column) {
                Some(Type::Vector { count, .. }) => *count,
                _ => 4,
            };
            if row_major {
                rows * matrix_stride
            } else {
                count * matrix_stride
            }
        }
        Some(Type::Array { len, .. }) => {
            info.array_len(*len) * info.decoration(ty, dec::ARRAY_STRIDE).unwrap_or(16)
        }
        Some(Type::Struct { members }) => {
            let mut end = 0;
            for (j, m) in members.iter().enumerate() {
                let j = j as u32;
                let off = info.member_decoration(ty, j, dec::OFFSET).unwrap_or(0);
                let ms = info.member_decoration(ty, j, dec::MATRIX_STRIDE).unwrap_or(0);
                let rm = info.member_decoration(ty, j, dec::ROW_MAJOR).is_some();
                end = end.max(off + type_size(info, *m, ms, rm));
            }
            (end + 15) & !15
        }
        _ => 0,
    }
}

struct Leaf {
    name: String,
    gl_type: u32,
    offset: u32,
    array_size: u32,
    is_array: bool,
    array_stride: u32,
    matrix_stride: u32,
    row_major: bool,
}

#[allow(clippy::too_many_arguments)]
fn expand(info: &Info, ty: u32, name: String, offset: u32, ms: u32, rm: bool, out: &mut Vec<Leaf>) {
    match info.types.get(&ty) {
        Some(Type::Struct { members }) => {
            for (j, m) in members.iter().enumerate() {
                let j = j as u32;
                let field = info.member_names.get(&(ty, j)).cloned().unwrap_or_default();
                let full = if name.is_empty() { field } else { format!("{name}.{field}") };
                let off = offset + info.member_decoration(ty, j, dec::OFFSET).unwrap_or(0);
                let ms = info.member_decoration(ty, j, dec::MATRIX_STRIDE).unwrap_or(0);
                let rm = info.member_decoration(ty, j, dec::ROW_MAJOR).is_some();
                expand(info, *m, full, off, ms, rm, out);
            }
        }
        Some(Type::Array { elem, len }) => {
            let n = info.array_len(*len);
            let stride = info.decoration(ty, dec::ARRAY_STRIDE).unwrap_or(16);
            match info.types.get(elem) {
                Some(Type::Struct { .. } | Type::Array { .. }) => {
                    for i in 0..n {
                        expand(info, *elem, format!("{name}[{i}]"), offset + i * stride, ms, rm, out);
                    }
                }
                _ => out.push(Leaf {
                    name,
                    gl_type: gl_type_of(info, *elem),
                    offset,
                    array_size: n,
                    is_array: true,
                    array_stride: stride,
                    matrix_stride: ms,
                    row_major: rm,
                }),
            }
        }
        Some(Type::RuntimeArray { .. }) | None => {}
        _ => out.push(Leaf {
            name,
            gl_type: gl_type_of(info, ty),
            offset,
            array_size: 1,
            is_array: false,
            array_stride: 0,
            matrix_stride: ms,
            row_major: rm,
        }),
    }
}

struct Io {
    var: u32,
    name: String,
    ty: u32,
    count: u32,
    locations: u32,
    flat: bool,
}

fn location_count(info: &Info, ty: u32) -> u32 {
    match info.types.get(&ty) {
        Some(Type::Vector { elem, count }) => {
            let wide = matches!(info.types.get(elem), Some(Type::Float { width: 64 }));
            if wide && *count > 2 {
                2
            } else {
                1
            }
        }
        Some(Type::Matrix { column, count }) => count * location_count(info, *column),
        Some(Type::Array { elem, len }) => info.array_len(*len) * location_count(info, *elem),
        Some(Type::Struct { members }) => members.iter().map(|m| location_count(info, *m)).sum(),
        _ => 1,
    }
}

fn is_builtin(info: &Info, var: u32, ty: u32) -> bool {
    if info.decoration(var, dec::BUILTIN).is_some() {
        return true;
    }
    let mut t = ty;
    if let Some(Type::Array { elem, .. }) = info.types.get(&t) {
        t = *elem;
    }
    matches!(info.types.get(&t), Some(Type::Struct { .. }))
        && info.member_decoration(t, 0, dec::BUILTIN).is_some()
}

fn interface(info: &Info, stage: Stage, class: u32) -> Vec<Io> {
    let mut out = Vec::new();
    for &(var, ptr, c) in &info.variables {
        if c != class {
            continue;
        }
        let mut ty = info.pointee(ptr);
        if is_builtin(info, var, ty) {
            continue;
        }
        let patch = info.decoration(var, dec::PATCH).is_some();
        let per_vertex = !patch
            && match stage {
                Stage::Geometry | Stage::TessEval => class == spirv::SC_INPUT,
                Stage::TessControl => true,
                _ => false,
            };
        if per_vertex {
            if let Some(Type::Array { elem, .. }) = info.types.get(&ty) {
                ty = *elem;
            }
        }
        let mut name = info.name(var).to_string();
        let mut inner = ty;
        let mut count = 1;
        if let Some(Type::Array { elem, len }) = info.types.get(&inner) {
            count = info.array_len(*len);
            inner = *elem;
        }
        if matches!(info.types.get(&inner), Some(Type::Struct { .. })) {
            // Interface blocks match between stages by block name.
            name = info.name(inner).to_string();
        }
        out.push(Io {
            var,
            name,
            ty: inner,
            count,
            locations: location_count(info, ty),
            flat: info.decoration(var, dec::FLAT).is_some(),
        });
    }
    out
}

struct Allocator {
    used: HashSet<u32>,
}

impl Allocator {
    fn new() -> Self {
        Self { used: HashSet::new() }
    }
    fn reserve(&mut self, at: u32, n: u32) {
        for i in at..at + n {
            self.used.insert(i);
        }
    }
    fn free(&mut self, n: u32) -> u32 {
        let mut at = 0;
        while (at..at + n).any(|i| self.used.contains(&i)) {
            at += 1;
        }
        self.reserve(at, n);
        at
    }
}

fn set_location(m: &mut Module, var: u32, loc: u32) {
    m.set_decoration(var, dec::LOCATION, loc);
}

struct StageModule {
    stage: Stage,
    module: Module,
    samplers: Vec<SamplerVar>,
}

pub fn link(sources: &[(Stage, &str)], options: &LinkOptions) -> Result<Linked, String> {
    if sources.is_empty() {
        return Err("no shaders attached".into());
    }
    let has = |s: Stage| sources.iter().any(|(st, _)| *st == s);
    if has(Stage::Compute) && sources.iter().any(|(s, _)| *s != Stage::Compute) {
        return Err("compute shaders cannot be linked with other stages".into());
    }
    let scans: Vec<_> = sources.iter().map(|(_, s)| preprocess::scan(s)).collect();
    let texcoords = scans.iter().map(|s| s.texcoords).max().unwrap_or(0);
    let frag_data = scans.iter().map(|s| s.frag_data).max().unwrap_or(0);
    let pure_vs = !has(Stage::Geometry) && !has(Stage::TessEval) && !has(Stage::TessControl);

    let mut renames: HashMap<String, String> = HashMap::new();
    let mut units = Vec::new();
    for (stage, src) in sources {
        let p = preprocess::prepare(
            src,
            &Options {
                stage: *stage,
                last_vertex_stage: options.clip_fix && pure_vs && *stage == Stage::Vertex,
                texcoords,
                frag_data,
                alpha_test: options.alpha_test,
            },
        );
        renames.extend(p.renames.iter().cloned());
        units.push((*stage, p.source));
    }
    let (spirv_words, log, info_text) = glslang_link(&units)?;
    let explicit = parse_explicit(&info_text);
    let app_name = |n: &str| renames.get(n).cloned().unwrap_or_else(|| n.to_string());

    let order = [
        Stage::Vertex,
        Stage::TessControl,
        Stage::TessEval,
        Stage::Geometry,
        Stage::Fragment,
        Stage::Compute,
    ];
    let mut modules = Vec::new();
    for stage in order {
        let words = &spirv_words[stage as usize];
        if words.is_empty() {
            continue;
        }
        let mut module = Module::parse(words)?;
        let samplers = spirv::split_samplers(&mut module)?;
        spirv::lower_texel_buffers(&mut module);
        modules.push(StageModule { stage, module, samplers });
    }

    // ---- Interface locations -------------------------------------------------------------
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut flat_inputs = false;
    let mut producer_locations: HashMap<String, u32> = HashMap::new();
    for i in 0..modules.len() {
        let stage = modules[i].stage;
        if stage == Stage::Compute {
            continue;
        }
        let info = Info::collect(&modules[i].module);
        let ins = interface(&info, stage, spirv::SC_INPUT);
        let mut alloc = Allocator::new();
        let mut assigned = Vec::new();
        let is_first = i == 0;
        if stage == Stage::Vertex {
            // Explicit layout wins, then glBindAttribLocation, then the lowest free slot.
            let mut pending = Vec::new();
            for io in &ins {
                let name = app_name(&io.name);
                let loc = explicit
                    .location
                    .get(&(stage as usize, false, io.name.clone()))
                    .copied()
                    .or_else(|| {
                        options
                            .attrib_bindings
                            .iter()
                            .find(|(n, _)| *n == name)
                            .map(|(_, l)| *l)
                    })
                    .or_else(|| builtin_attrib_location(&io.name));
                match loc {
                    Some(l) => {
                        alloc.reserve(l, io.locations);
                        assigned.push((io, l));
                    }
                    None => pending.push(io),
                }
            }
            for io in pending {
                let l = alloc.free(io.locations);
                assigned.push((io, l));
            }
            assigned.sort_by_key(|(io, _)| io.var);
            for (io, l) in &assigned {
                set_location(&mut modules[i].module, io.var, *l);
                let gl_type = gl_type_of(&info, io.ty);
                inputs.push(IoVar {
                    name: app_name(&io.name),
                    location: *l,
                    gl_type,
                    array_size: io.count,
                    locations: io.locations,
                    flat: false,
                    index: 0,
                });
            }
        } else {
            let mut pending = Vec::new();
            for io in &ins {
                if let Some(&l) = producer_locations.get(&io.name) {
                    alloc.reserve(l, io.locations);
                    set_location(&mut modules[i].module, io.var, l);
                } else if let Some(&l) = explicit.location.get(&(stage as usize, false, io.name.clone())) {
                    alloc.reserve(l, io.locations);
                    set_location(&mut modules[i].module, io.var, l);
                } else {
                    pending.push(io);
                }
                if stage == Stage::Fragment && io.flat {
                    flat_inputs = true;
                }
            }
            for io in pending {
                if !is_first {
                    // Never written by the previous stage (WebGPU rejects that).
                    spirv::privatize(&mut modules[i].module, io.var);
                    continue;
                }
                let l = alloc.free(io.locations);
                set_location(&mut modules[i].module, io.var, l);
            }
        }

        let outs = interface(&info, stage, spirv::SC_OUTPUT);
        let mut alloc = Allocator::new();
        let mut pending = Vec::new();
        producer_locations.clear();
        for io in &outs {
            let name = app_name(&io.name);
            let binding = options.frag_bindings.iter().find(|(n, _, _)| *n == name);
            let loc = explicit
                .location
                .get(&(stage as usize, true, io.name.clone()))
                .copied()
                .or_else(|| {
                    if stage == Stage::Fragment {
                        binding.map(|(_, c, _)| *c)
                    } else {
                        None
                    }
                });
            let index = explicit
                .index
                .get(&(stage as usize, true, io.name.clone()))
                .copied()
                .or_else(|| binding.map(|(_, _, i)| *i))
                .unwrap_or(0);
            match loc {
                Some(l) => {
                    if index == 0 {
                        alloc.reserve(l, io.locations);
                    }
                    pending.push((io, Some(l), index));
                }
                None => pending.push((io, None, index)),
            }
        }
        for (io, loc, index) in pending {
            let l = loc.unwrap_or_else(|| alloc.free(io.locations));
            set_location(&mut modules[i].module, io.var, l);
            if index != 0 {
                modules[i].module.set_decoration(io.var, 32, index);
            }
            producer_locations.insert(io.name.clone(), l);
            if stage == Stage::Fragment {
                outputs.push(IoVar {
                    name: app_name(&io.name),
                    location: l,
                    gl_type: gl_type_of(&info, io.ty),
                    array_size: io.count,
                    locations: io.locations,
                    flat: false,
                    index,
                });
            }
        }
    }

    // ---- Uniforms, blocks and samplers ------------------------------------------------------
    let mut uniforms: Vec<Uniform> = Vec::new();
    let mut builtins: Vec<Uniform> = Vec::new();
    let mut blocks: Vec<BlockInfo> = Vec::new();
    let mut storage_blocks: Vec<StorageBlockInfo> = Vec::new();
    let mut defaults = Vec::new();
    let mut samplers: Vec<SamplerInfo> = Vec::new();
    let mut atomics_mask = 0;
    let mut by_name: BTreeMap<String, (bool, usize)> = BTreeMap::new();
    let mut block_vars: Vec<(usize, u32, BlockRef)> = Vec::new();
    let mut next_sampler_binding = 0;

    for (module_index, sm) in modules.iter_mut().enumerate() {
        let stage_bit = 1u32 << (sm.stage as u32);
        let info = Info::collect(&sm.module);
        let vars = info.variables.clone();
        for (var, ptr, class) in vars {
            let ty = info.pointee(ptr);
            if class == spirv::SC_STORAGE_BUFFER
                || (class == spirv::SC_UNIFORM && info.decoration(ty, dec::BUFFER_BLOCK).is_some())
            {
                let (block_ty, _) = match info.types.get(&ty) {
                    Some(Type::Array { elem, .. }) => (*elem, 1),
                    _ => (ty, 1),
                };
                let block_name = info.name(block_ty).to_string();
                let binding = explicit
                    .binding
                    .get(&block_name)
                    .copied()
                    .or_else(|| info.decoration(var, dec::BINDING))
                    .unwrap_or(0);
                let index = if let Some(i) = storage_blocks.iter().position(|b| b.name == block_name) {
                    storage_blocks[i].stage_mask |= stage_bit;
                    i
                } else {
                    let i = storage_blocks.len();
                    storage_blocks.push(StorageBlockInfo {
                        name: block_name,
                        binding,
                        vk_binding: i as u32,
                        stage_mask: stage_bit,
                        readonly: false,
                    });
                    i
                };
                atomics_mask |= stage_bit;
                sm.module.set_decoration(var, dec::DESCRIPTOR_SET, 2);
                sm.module.set_decoration(var, dec::BINDING, storage_blocks[index].vk_binding);
                continue;
            }
            if class != spirv::SC_UNIFORM {
                continue;
            }
            let (block_ty, _block_array) = match info.types.get(&ty) {
                Some(Type::Array { elem, len }) => (*elem, info.array_len(*len)),
                _ => (ty, 1),
            };
            let block_name = info.name(block_ty).to_string();
            let size = type_size(&info, block_ty, 0, false);
            let mut leaves = Vec::new();
            expand(&info, block_ty, String::new(), 0, 0, false, &mut leaves);
            if block_name == DEFAULT_BLOCK {
                let slot_index = defaults.len();
                defaults.push(DefaultBlock { stage: sm.stage, size: size.max(16), vk_binding: 0 });
                block_vars.push((module_index, var, BlockRef::Default(slot_index)));
                for leaf in leaves {
                    let hidden = leaf.name.starts_with("rr_") && !leaf.name.starts_with("rr_id_");
                    let name = app_name(&leaf.name);
                    let slot = Slot {
                        block: slot_index,
                        offset: leaf.offset,
                        array_stride: leaf.array_stride,
                        matrix_stride: leaf.matrix_stride,
                        row_major: leaf.row_major,
                    };
                    let list = if hidden { &mut builtins } else { &mut uniforms };
                    if let Some(&(h, idx)) = by_name.get(&name) {
                        let list = if h { &mut builtins } else { &mut uniforms };
                        list[idx].slots.push(slot);
                        list[idx].array_size = list[idx].array_size.max(leaf.array_size);
                    } else {
                        by_name.insert(name.clone(), (hidden, list.len()));
                        list.push(Uniform {
                            name,
                            gl_type: leaf.gl_type,
                            array_size: leaf.array_size,
                            is_array: leaf.is_array,
                            block: None,
                            offset: 0,
                            array_stride: 0,
                            matrix_stride: 0,
                            row_major: false,
                            slots: vec![slot],
                            sampler: None,
                            location: -1,
                        });
                    }
                }
                continue;
            }
            let index = if let Some(i) = blocks.iter().position(|b| b.name == block_name) {
                blocks[i].stage_mask |= stage_bit;
                blocks[i].size = blocks[i].size.max(size);
                i
            } else {
                let i = blocks.len();
                let instance = info.name(var).to_string();
                let mut members = Vec::new();
                for leaf in leaves {
                    let name = if instance.is_empty() {
                        leaf.name.clone()
                    } else {
                        format!("{block_name}.{}", leaf.name)
                    };
                    members.push(uniforms.len());
                    uniforms.push(Uniform {
                        name,
                        gl_type: leaf.gl_type,
                        array_size: leaf.array_size,
                        is_array: leaf.is_array,
                        block: Some(i),
                        offset: leaf.offset,
                        array_stride: leaf.array_stride,
                        matrix_stride: leaf.matrix_stride,
                        row_major: leaf.row_major,
                        slots: Vec::new(),
                        sampler: None,
                        location: -1,
                    });
                }
                blocks.push(BlockInfo {
                    name: block_name.clone(),
                    size,
                    binding: explicit.binding.get(&block_name).copied().unwrap_or(0),
                    vk_binding: 0,
                    stage_mask: stage_bit,
                    uniforms: members,
                });
                i
            };
            block_vars.push((module_index, var, BlockRef::Named(index)));
        }

        for sv in sm.samplers.clone() {
            let name = app_name(&sv.name);
            let dim = match sv.image.dim {
                0 => SamplerDim::D1,
                1 => SamplerDim::D2,
                2 => SamplerDim::D3,
                3 => SamplerDim::Cube,
                4 => SamplerDim::Rect,
                _ => SamplerDim::Buffer,
            };
            let index = if let Some(i) = samplers.iter().position(|s| s.name == name) {
                samplers[i].stage_mask |= stage_bit;
                i
            } else {
                let i = samplers.len();
                let shadow = sv.image.depth == 1;
                samplers.push(SamplerInfo {
                    name: name.clone(),
                    gl_type: sampler_gl_type(sv.component, dim, sv.image.arrayed != 0, sv.image.ms != 0, shadow),
                    dim,
                    arrayed: sv.image.arrayed != 0,
                    multisampled: sv.image.ms != 0,
                    shadow,
                    component: sv.component,
                    count: sv.count,
                    is_array: sv.is_array,
                    vk_binding: next_sampler_binding,
                    stage_mask: stage_bit,
                    initial_unit: explicit.binding.get(&sv.name).copied().unwrap_or(0),
                });
                next_sampler_binding += 2 * sv.count;
                uniforms.push(Uniform {
                    name,
                    gl_type: samplers[i].gl_type,
                    array_size: sv.count,
                    is_array: sv.is_array,
                    block: None,
                    offset: 0,
                    array_stride: 0,
                    matrix_stride: 0,
                    row_major: false,
                    slots: Vec::new(),
                    sampler: Some(i),
                    location: -1,
                });
                i
            };
            let binding = samplers[index].vk_binding;
            for (k, &(image_var, sampler_var)) in sv.vars.iter().enumerate() {
                if k as u32 >= samplers[index].count {
                    break;
                }
                let at = binding + 2 * k as u32;
                sm.module.set_decoration(image_var, dec::DESCRIPTOR_SET, 1);
                sm.module.set_decoration(image_var, dec::BINDING, at);
                sm.module.set_decoration(sampler_var, dec::DESCRIPTOR_SET, 1);
                sm.module.set_decoration(sampler_var, dec::BINDING, at + 1);
            }
        }
    }

    // Set 0 bindings must be dense: wgpu numbers Vulkan descriptor bindings sequentially
    // and passthrough SPIR-V is not remapped.
    for (i, d) in defaults.iter_mut().enumerate() {
        d.vk_binding = i as u32;
    }
    for (i, b) in blocks.iter_mut().enumerate() {
        b.vk_binding = (defaults.len() + i) as u32;
    }
    for (module_index, var, block) in block_vars {
        let binding = match block {
            BlockRef::Default(i) => defaults[i].vk_binding,
            BlockRef::Named(i) => blocks[i].vk_binding,
        };
        let module = &mut modules[module_index].module;
        module.set_decoration(var, dec::DESCRIPTOR_SET, 0);
        module.set_decoration(var, dec::BINDING, binding);
    }

    let mut next = 0;
    for u in &mut uniforms {
        if u.block.is_none() {
            u.location = next;
            next += u.array_size as i32;
        }
    }
    let _ = op::VARIABLE;

    // Scalar and vector interfaces only, with matching interpolation.
    for sm in &mut modules {
        if sm.stage != Stage::Compute {
            spirv::flatten_interface(&mut sm.module);
        }
    }
    for i in 1..modules.len() {
        let (before, after) = modules.split_at_mut(i);
        spirv::match_interpolation(&mut before[i - 1].module, &after[0].module);
    }

    Ok(Linked {
        stages: modules.iter().map(|m| (m.stage, m.module.words())).collect(),
        log,
        inputs,
        outputs,
        uniforms,
        builtins,
        blocks,
        storage_blocks,
        defaults,
        samplers,
        atomics_mask,
        flat_inputs,
    })
}

/// Compatibility attributes alias the fixed-function array slots.
fn builtin_attrib_location(name: &str) -> Option<u32> {
    Some(match name {
        "rr_Vertex" => 0,
        "rr_Normal" => 2,
        "rr_Color" => 3,
        "rr_SecondaryColor" => 4,
        "rr_FogCoord" => 5,
        "rr_MultiTexCoord0" => 8,
        "rr_MultiTexCoord1" => 9,
        "rr_MultiTexCoord2" => 10,
        "rr_MultiTexCoord3" => 11,
        _ => return None,
    })
}
