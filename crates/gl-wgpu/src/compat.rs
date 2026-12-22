//! Compatibility-profile features used by Minecraft 1.16 and older: matrix stacks, fixed
//! function (generated as GLSL 1.20 and linked like any other program), immediate mode,
//! display lists and the attribute stacks.

use std::sync::Arc;

use rustc_hash::FxHashMap;
use rustgl_glsl::Stage;

use crate::consts as gl;
use crate::context::{Context, Shared};
use crate::draw::{self, DrawCall, Indices};
use crate::indices;
use crate::math::Mat4;
use crate::program::{self, Executable};
use crate::state::{AttribValue, PixelStore, State};
use crate::texture::TARGET_2D;
use crate::vertex::{self, AttribFormat, InputKind, Vao};

pub const MAX_LIGHTS: usize = 8;
pub const TEXTURE_UNITS: usize = 8;
const FIXED_UNITS: usize = 4;
const MODELVIEW_DEPTH: usize = 64;
const OTHER_DEPTH: usize = 16;

#[derive(Clone, Copy, Debug)]
pub struct Light {
    pub ambient: [f32; 4],
    pub diffuse: [f32; 4],
    pub specular: [f32; 4],
    /// Eye space.
    pub position: [f32; 4],
    pub spot_direction: [f32; 3],
    pub spot_exponent: f32,
    pub spot_cutoff: f32,
    pub attenuation: [f32; 3],
}

impl Light {
    fn new(index: usize) -> Self {
        let on = if index == 0 { 1.0 } else { 0.0 };
        Self {
            ambient: [0.0, 0.0, 0.0, 1.0],
            diffuse: [on, on, on, 1.0],
            specular: [on, on, on, 1.0],
            position: [0.0, 0.0, 1.0, 0.0],
            spot_direction: [0.0, 0.0, -1.0],
            spot_exponent: 0.0,
            spot_cutoff: 180.0,
            attenuation: [1.0, 0.0, 0.0],
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Material {
    pub emission: [f32; 4],
    pub ambient: [f32; 4],
    pub diffuse: [f32; 4],
    pub specular: [f32; 4],
    pub shininess: f32,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            emission: [0.0, 0.0, 0.0, 1.0],
            ambient: [0.2, 0.2, 0.2, 1.0],
            diffuse: [0.8, 0.8, 0.8, 1.0],
            specular: [0.0, 0.0, 0.0, 1.0],
            shininess: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Fog {
    pub mode: u32,
    pub density: f32,
    pub start: f32,
    pub end: f32,
    pub color: [f32; 4],
    pub coord_src: u32,
    pub distance_mode: u32,
}

impl Default for Fog {
    fn default() -> Self {
        Self {
            mode: gl::EXP,
            density: 1.0,
            start: 0.0,
            end: 1.0,
            color: [0.0; 4],
            coord_src: gl::FRAGMENT_DEPTH,
            distance_mode: gl::EYE_PLANE_ABSOLUTE_NV,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TexEnv {
    pub mode: u32,
    pub color: [f32; 4],
    pub combine_rgb: u32,
    pub combine_alpha: u32,
    pub src_rgb: [u32; 3],
    pub src_alpha: [u32; 3],
    pub op_rgb: [u32; 3],
    pub op_alpha: [u32; 3],
    pub rgb_scale: f32,
    pub alpha_scale: f32,
}

impl Default for TexEnv {
    fn default() -> Self {
        Self {
            mode: gl::MODULATE,
            color: [0.0; 4],
            combine_rgb: gl::MODULATE,
            combine_alpha: gl::MODULATE,
            src_rgb: [gl::TEXTURE, gl::PREVIOUS, gl::CONSTANT],
            src_alpha: [gl::TEXTURE, gl::PREVIOUS, gl::CONSTANT],
            op_rgb: [gl::SRC_COLOR, gl::SRC_COLOR, gl::SRC_ALPHA],
            op_alpha: [gl::SRC_ALPHA; 3],
            rgb_scale: 1.0,
            alpha_scale: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TexGen {
    /// Generation mode per coordinate (s, t, r, q).
    pub mode: [u32; 4],
    pub enabled: [bool; 4],
    pub object_plane: [[f32; 4]; 4],
    pub eye_plane: [[f32; 4]; 4],
}

impl Default for TexGen {
    fn default() -> Self {
        let planes = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0; 4], [0.0; 4]];
        Self {
            mode: [gl::EYE_LINEAR; 4],
            enabled: [false; 4],
            object_plane: planes,
            eye_plane: planes,
        }
    }
}

/// Fixed-function state saved and restored by `glPushAttrib`.
#[derive(Clone)]
pub struct FixedState {
    pub matrix_mode: u32,
    pub color: [f32; 4],
    pub secondary: [f32; 4],
    pub normal: [f32; 3],
    pub texcoord: [[f32; 4]; TEXTURE_UNITS],
    pub fog_coord: f32,
    pub alpha_test: bool,
    pub alpha_func: u32,
    pub alpha_ref: f32,
    pub lighting: bool,
    /// Bit per enabled light.
    pub lights_enabled: u8,
    pub lights: [Light; MAX_LIGHTS],
    pub light_model_ambient: [f32; 4],
    pub material: Material,
    pub color_material: bool,
    pub color_material_mode: u32,
    pub fog_enabled: bool,
    pub fog: Fog,
    pub normalize: bool,
    pub rescale_normal: bool,
    /// `GL_TEXTURE_2D` enable per unit.
    pub texture_enabled: [bool; TEXTURE_UNITS],
    pub tex_env: [TexEnv; TEXTURE_UNITS],
    pub tex_gen: [TexGen; TEXTURE_UNITS],
    pub clip_planes: [[f32; 4]; 6],
    pub shade_model: u32,
}

impl Default for FixedState {
    fn default() -> Self {
        Self {
            matrix_mode: gl::MODELVIEW,
            color: [1.0; 4],
            secondary: [0.0, 0.0, 0.0, 1.0],
            normal: [0.0, 0.0, 1.0],
            texcoord: [[0.0, 0.0, 0.0, 1.0]; TEXTURE_UNITS],
            fog_coord: 0.0,
            alpha_test: false,
            alpha_func: gl::ALWAYS,
            alpha_ref: 0.0,
            lighting: false,
            lights_enabled: 0,
            lights: std::array::from_fn(Light::new),
            light_model_ambient: [0.2, 0.2, 0.2, 1.0],
            material: Material::default(),
            color_material: false,
            color_material_mode: gl::AMBIENT_AND_DIFFUSE,
            fog_enabled: false,
            fog: Fog::default(),
            normalize: false,
            rescale_normal: false,
            texture_enabled: [false; TEXTURE_UNITS],
            tex_env: [TexEnv::default(); TEXTURE_UNITS],
            tex_gen: [TexGen::default(); TEXTURE_UNITS],
            clip_planes: [[0.0; 4]; 6],
            shade_model: gl::SMOOTH,
        }
    }
}

pub type ListCommand = Arc<dyn Fn(&mut Context, &mut Shared) + Send + Sync>;
pub type DisplayList = Arc<Vec<ListCommand>>;

struct ListBuilder {
    id: u32,
    mode: u32,
    commands: Vec<ListCommand>,
    saved: ([f32; 4], [f32; 3], [[f32; 4]; TEXTURE_UNITS]),
}

/// Floats per immediate-mode vertex: position, color, normal (+pad), 4 texture coordinates.
const STRIDE: usize = 28;
const HAS_COLOR: u32 = 1;
const HAS_NORMAL: u32 = 2;
const HAS_TEXCOORD: u32 = 4;

struct Immediate {
    mode: u32,
    vertices: Vec<f32>,
    set: u32,
}

struct SavedClient {
    mask: u32,
    vao: Vao,
    array_buffer: u32,
    pack: PixelStore,
    unpack: PixelStore,
}

pub struct Compat {
    pub fixed: FixedState,
    pub modelview: Vec<Mat4>,
    pub projection: Vec<Mat4>,
    pub texture_matrices: Vec<Vec<Mat4>>,
    pub client_texture: usize,
    pub list_base: u32,
    immediate: Option<Immediate>,
    compiling: Option<ListBuilder>,
    call_depth: u32,
    programs: FxHashMap<FixedKey, Option<Box<Executable>>>,
    attrib_stack: Vec<(u32, Box<State>, Box<FixedState>)>,
    client_stack: Vec<SavedClient>,
}

impl Default for Compat {
    fn default() -> Self {
        Self {
            fixed: FixedState::default(),
            modelview: vec![Mat4::IDENTITY],
            projection: vec![Mat4::IDENTITY],
            texture_matrices: vec![vec![Mat4::IDENTITY]; TEXTURE_UNITS],
            client_texture: 0,
            list_base: 0,
            immediate: None,
            compiling: None,
            call_depth: 0,
            programs: Default::default(),
            attrib_stack: Vec::new(),
            client_stack: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Display lists

/// Adds a command to the list being compiled. Returns true if the caller must not execute it
/// now (`GL_COMPILE`).
pub fn record(c: &mut Context, f: impl Fn(&mut Context, &mut Shared) + Send + Sync + 'static) -> bool {
    match &mut c.compat.compiling {
        Some(list) => {
            list.commands.push(Arc::new(f));
            list.mode == gl::COMPILE
        }
        None => false,
    }
}

pub fn compiling(c: &Context) -> bool {
    c.compat.compiling.is_some()
}

pub fn in_begin(c: &Context) -> bool {
    c.compat.immediate.is_some()
}

pub fn gen_lists(s: &mut Shared, range: i32) -> u32 {
    if range <= 0 {
        return 0;
    }
    let range = range as u32;
    let mut first = 1;
    while (first..first + range).any(|i| s.lists.contains_key(&i)) {
        first += range;
    }
    for i in first..first + range {
        s.lists.insert(i, Arc::new(Vec::new()));
    }
    first
}

pub fn delete_lists(s: &mut Shared, first: u32, range: i32) {
    for i in 0..range.max(0) as u32 {
        s.lists.remove(&first.wrapping_add(i));
    }
}

pub fn new_list(c: &mut Context, id: u32, mode: u32) {
    if id == 0 {
        return c.set_error(gl::INVALID_VALUE);
    }
    if mode != gl::COMPILE && mode != gl::COMPILE_AND_EXECUTE {
        return c.set_error(gl::INVALID_ENUM);
    }
    if c.compat.compiling.is_some() {
        return c.set_error(gl::INVALID_OPERATION);
    }
    let f = &c.compat.fixed;
    c.compat.compiling = Some(ListBuilder {
        id,
        mode,
        commands: Vec::new(),
        saved: (f.color, f.normal, f.texcoord),
    });
}

pub fn end_list(c: &mut Context, s: &mut Shared) {
    let Some(list) = c.compat.compiling.take() else {
        return c.set_error(gl::INVALID_OPERATION);
    };
    if list.mode == gl::COMPILE {
        let f = &mut c.compat.fixed;
        (f.color, f.normal, f.texcoord) = list.saved;
    }
    s.lists.insert(list.id, Arc::new(list.commands));
}

pub fn call_list(c: &mut Context, s: &mut Shared, id: u32) {
    let Some(list) = s.lists.get(&id).cloned() else {
        return;
    };
    if c.compat.call_depth >= 64 {
        return;
    }
    c.compat.call_depth += 1;
    // Commands executed from a list are never recorded again.
    let compiling = c.compat.compiling.take();
    for command in list.iter() {
        command(c, s);
    }
    c.compat.compiling = compiling;
    c.compat.call_depth -= 1;
}

/// Decodes the names of `glCallLists`.
///
/// # Safety
/// `lists` must hold `n` elements of `ty`.
pub unsafe fn list_offsets(n: i32, ty: u32, lists: *const u8) -> Vec<u32> {
    if lists.is_null() || n <= 0 {
        return Vec::new();
    }
    (0..n as usize)
        .map(|i| {
            let at = |k: usize| lists.add(k).read() as u32;
            match ty {
                gl::BYTE => (lists.add(i).read() as i8) as u32,
                gl::UNSIGNED_BYTE => at(i),
                gl::SHORT => lists.cast::<i16>().add(i).read_unaligned() as u32,
                gl::UNSIGNED_SHORT => lists.cast::<u16>().add(i).read_unaligned() as u32,
                gl::INT | gl::UNSIGNED_INT => lists.cast::<u32>().add(i).read_unaligned(),
                gl::FLOAT => lists.cast::<f32>().add(i).read_unaligned() as u32,
                gl::N2_BYTES => at(i * 2) << 8 | at(i * 2 + 1),
                gl::N3_BYTES => at(i * 3) << 16 | at(i * 3 + 1) << 8 | at(i * 3 + 2),
                gl::N4_BYTES => at(i * 4) << 24 | at(i * 4 + 1) << 16 | at(i * 4 + 2) << 8 | at(i * 4 + 3),
                _ => 0,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Immediate mode and client array capture

pub fn begin(c: &mut Context, mode: u32) {
    if c.compat.immediate.is_some() {
        return c.set_error(gl::INVALID_OPERATION);
    }
    if indices::topology(mode, false).is_none() {
        return c.set_error(gl::INVALID_ENUM);
    }
    c.compat.immediate = Some(Immediate {
        mode,
        vertices: Vec::with_capacity(64 * STRIDE),
        set: 0,
    });
}

pub fn vertex(c: &mut Context, position: [f32; 4]) {
    let f = &c.compat.fixed;
    let (color, normal, texcoord) = (f.color, f.normal, f.texcoord);
    let Some(im) = c.compat.immediate.as_mut() else {
        return;
    };
    im.vertices.extend_from_slice(&position);
    im.vertices.extend_from_slice(&color);
    im.vertices.extend_from_slice(&[normal[0], normal[1], normal[2], 0.0]);
    for unit in texcoord.iter().take(FIXED_UNITS) {
        im.vertices.extend_from_slice(unit);
    }
}

pub fn set_color(c: &mut Context, color: [f32; 4]) {
    c.compat.fixed.color = color;
    if let Some(im) = c.compat.immediate.as_mut() {
        im.set |= HAS_COLOR;
    }
}

pub fn set_normal(c: &mut Context, normal: [f32; 3]) {
    c.compat.fixed.normal = normal;
    if let Some(im) = c.compat.immediate.as_mut() {
        im.set |= HAS_NORMAL;
    }
}

pub fn set_texcoord(c: &mut Context, unit: usize, value: [f32; 4]) {
    if unit >= TEXTURE_UNITS {
        return;
    }
    c.compat.fixed.texcoord[unit] = value;
    if let Some(im) = c.compat.immediate.as_mut() {
        if unit < FIXED_UNITS {
            im.set |= HAS_TEXCOORD << unit;
        }
    }
}

pub fn end(c: &mut Context, s: &mut Shared) {
    let Some(im) = c.compat.immediate.take() else {
        return c.set_error(gl::INVALID_OPERATION);
    };
    if let Some(list) = &c.compat.compiling {
        let execute = list.mode != gl::COMPILE;
        let batch = Arc::new(im);
        let replay = batch.clone();
        let f = &c.compat.fixed;
        let (color, normal, texcoord) = (f.color, f.normal, f.texcoord);
        record(c, move |c, s| {
            draw_batch(c, s, replay.mode, &replay.vertices, replay.set);
            // Attributes set inside the batch stay current afterwards.
            let f = &mut c.compat.fixed;
            if replay.set & HAS_COLOR != 0 {
                f.color = color;
            }
            if replay.set & HAS_NORMAL != 0 {
                f.normal = normal;
            }
            for unit in 0..FIXED_UNITS {
                if replay.set & (HAS_TEXCOORD << unit) != 0 {
                    f.texcoord[unit] = texcoord[unit];
                }
            }
        });
        if execute {
            draw_batch(c, s, batch.mode, &batch.vertices, batch.set);
        }
        return;
    }
    // Attributes not set inside the batch are constant: leave their arrays disabled too.
    draw_batch(c, s, im.mode, &im.vertices, im.set);
}

fn draw_batch(c: &mut Context, s: &mut Shared, mode: u32, data: &[f32], set: u32) {
    let count = data.len() / STRIDE;
    if count == 0 {
        return;
    }
    let base = data.as_ptr() as usize;
    let stride = (STRIDE * 4) as i32;
    let mut vao = Vao::default();
    let mut enable = |index: usize, size: i32, offset: usize| {
        vao.set_pointer(index, size, gl::FLOAT, false, false, stride, base + offset * 4, 0);
        vao.set_enabled(index, true);
    };
    enable(0, 4, 0);
    if set & HAS_COLOR != 0 {
        enable(3, 4, 4);
    }
    if set & HAS_NORMAL != 0 {
        enable(2, 3, 8);
    }
    for unit in 0..FIXED_UNITS {
        if set & (HAS_TEXCOORD << unit) != 0 {
            enable(8 + unit, 4, 12 + unit * 4);
        }
    }
    let saved_vao = std::mem::replace(&mut c.default_vao, vao);
    let saved_name = std::mem::replace(&mut c.state.vao, 0);
    draw::draw(
        c,
        s,
        DrawCall {
            mode,
            count: count as u32,
            indices: Indices::Arrays { first: 0 },
            base_vertex: 0,
            instances: 1,
        },
    );
    c.default_vao = saved_vao;
    c.state.vao = saved_name;
}

/// During list compilation array draws capture their vertex data immediately. Returns true if
/// the draw was consumed by the list.
pub fn capture_draw(c: &mut Context, s: &mut Shared, call: DrawCall) -> bool {
    let Some(mode_flag) = c.compat.compiling.as_ref().map(|l| l.mode) else {
        return false;
    };
    let vao = c.vao();
    if !vao.is_enabled(0) {
        return mode_flag == gl::COMPILE;
    }
    let element = |k: u32| -> Option<i64> {
        let k = k as usize;
        match call.indices {
            Indices::Arrays { first } => Some(first as i64 + k as i64),
            Indices::Elements { ty, offset } => {
                let size = indices::index_size(ty)?;
                let data = &s.buffers.get(vao.element_buffer)?.data;
                let bytes = data.get(offset + k * size..offset + (k + 1) * size)?;
                Some(indices::read_indices(bytes, ty)[0] as i64 + call.base_vertex as i64)
            }
            Indices::Client { ty, ptr } => {
                let size = indices::index_size(ty)?;
                // SAFETY: GL requires `count` readable indices at the client pointer.
                let bytes = unsafe { std::slice::from_raw_parts(ptr.add(k * size), size) };
                Some(indices::read_indices(bytes, ty)[0] as i64 + call.base_vertex as i64)
            }
        }
    };
    let attributes: [(usize, usize, [f32; 4]); 7] = [
        (0, 0, [0.0, 0.0, 0.0, 1.0]),
        (3, 4, [0.0, 0.0, 0.0, 1.0]),
        (2, 8, [0.0, 0.0, 1.0, 0.0]),
        (8, 12, [0.0, 0.0, 0.0, 1.0]),
        (9, 16, [0.0, 0.0, 0.0, 1.0]),
        (10, 20, [0.0, 0.0, 0.0, 1.0]),
        (11, 24, [0.0, 0.0, 0.0, 1.0]),
    ];
    let mut set = 0;
    for (i, &(index, _, _)) in attributes.iter().enumerate().skip(1) {
        if vao.is_enabled(index) {
            set |= match i {
                1 => HAS_COLOR,
                2 => HAS_NORMAL,
                _ => HAS_TEXCOORD << (i - 3),
            };
        }
    }
    let mut vertices = Vec::with_capacity(call.count as usize * STRIDE);
    for k in 0..call.count {
        let Some(v) = element(k) else {
            break;
        };
        let at = vertices.len();
        vertices.resize(at + STRIDE, 0.0);
        for &(index, offset, default) in &attributes {
            let mut value = default;
            if vao.is_enabled(index) {
                let format = vao.attribs[index];
                let binding = vao.bindings[format.binding as usize];
                let address = binding.offset + format.relative_offset as usize + v.max(0) as usize * binding.stride as usize;
                read_attribute(s, &format, binding.buffer, address, &mut value);
            }
            vertices[at + offset..at + offset + 4].copy_from_slice(&value);
        }
    }
    let batch = Arc::new(Immediate {
        mode: call.mode,
        vertices,
        set,
    });
    let replay = batch.clone();
    record(c, move |c, s| draw_batch(c, s, replay.mode, &replay.vertices, replay.set));
    mode_flag == gl::COMPILE
}

/// `glArrayElement`: emits element `index` of the enabled client arrays.
pub fn array_element(c: &mut Context, s: &Shared, index: i32) {
    let vao = c.vao();
    let read = |attribute: usize, default: [f32; 4]| -> Option<[f32; 4]> {
        if !vao.is_enabled(attribute) {
            return None;
        }
        let format = vao.attribs[attribute];
        let binding = vao.bindings[format.binding as usize];
        let address = binding.offset + format.relative_offset as usize + index.max(0) as usize * binding.stride as usize;
        let mut value = default;
        read_attribute(s, &format, binding.buffer, address, &mut value);
        Some(value)
    };
    let color = read(3, [0.0, 0.0, 0.0, 1.0]);
    let normal = read(2, [0.0, 0.0, 1.0, 0.0]);
    let texcoords: [Option<[f32; 4]>; FIXED_UNITS] = std::array::from_fn(|u| read(8 + u, [0.0, 0.0, 0.0, 1.0]));
    let position = read(0, [0.0, 0.0, 0.0, 1.0]);
    if let Some(v) = color {
        set_color(c, v);
    }
    if let Some(n) = normal {
        set_normal(c, [n[0], n[1], n[2]]);
    }
    for (unit, v) in texcoords.into_iter().enumerate() {
        if let Some(v) = v {
            set_texcoord(c, unit, v);
        }
    }
    if let Some(v) = position {
        vertex(c, v);
    }
}

fn read_attribute(s: &Shared, format: &AttribFormat, buffer: u32, address: usize, value: &mut [f32; 4]) {
    let Some(size) = vertex::element_size(format.size, format.ty) else {
        return;
    };
    let size = size as usize;
    let data: &[u8] = if buffer == 0 {
        if address == 0 {
            return;
        }
        // SAFETY: GL requires client arrays to cover every referenced vertex.
        unsafe { std::slice::from_raw_parts(address as *const u8, size) }
    } else {
        match s.buffers.get(buffer).and_then(|b| b.data.get(address..address + size)) {
            Some(d) => d,
            None => return,
        }
    };
    let mut converted = Vec::with_capacity(16);
    vertex::convert_element(data, format, InputKind::Float, &mut converted);
    for (v, chunk) in value.iter_mut().zip(converted.chunks_exact(4)) {
        *v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
}

// ---------------------------------------------------------------------------------------------
// Matrices

fn current_stack(c: &mut Context) -> (&mut Vec<Mat4>, usize) {
    let unit = c.state.active_texture.min(TEXTURE_UNITS - 1);
    match c.compat.fixed.matrix_mode {
        gl::PROJECTION => (&mut c.compat.projection, OTHER_DEPTH),
        gl::TEXTURE => (&mut c.compat.texture_matrices[unit], OTHER_DEPTH),
        _ => (&mut c.compat.modelview, MODELVIEW_DEPTH),
    }
}

pub fn load_matrix(c: &mut Context, m: Mat4) {
    let (stack, _) = current_stack(c);
    *stack.last_mut().expect("stack is never empty") = m;
}

pub fn mult_matrix(c: &mut Context, m: Mat4) {
    let (stack, _) = current_stack(c);
    let top = stack.last_mut().expect("stack is never empty");
    *top = top.mul(&m);
}

pub fn push_matrix(c: &mut Context) {
    let (stack, depth) = current_stack(c);
    if stack.len() >= depth {
        return c.set_error(gl::STACK_OVERFLOW);
    }
    let top = *stack.last().expect("stack is never empty");
    stack.push(top);
}

pub fn pop_matrix(c: &mut Context) {
    let (stack, _) = current_stack(c);
    if stack.len() <= 1 {
        return c.set_error(gl::STACK_UNDERFLOW);
    }
    stack.pop();
}

/// The matrix a `glGet` name refers to.
pub fn matrix(c: &Context, pname: u32) -> Option<Mat4> {
    let unit = c.state.active_texture.min(TEXTURE_UNITS - 1);
    let top = |v: &Vec<Mat4>| v.last().copied();
    match pname {
        gl::MODELVIEW_MATRIX => top(&c.compat.modelview),
        gl::PROJECTION_MATRIX => top(&c.compat.projection),
        gl::TEXTURE_MATRIX => top(&c.compat.texture_matrices[unit]),
        gl::TRANSPOSE_MODELVIEW_MATRIX => top(&c.compat.modelview).map(|m| m.transpose()),
        gl::TRANSPOSE_PROJECTION_MATRIX => top(&c.compat.projection).map(|m| m.transpose()),
        _ => None,
    }
}

pub fn stack_depth(c: &Context, pname: u32) -> Option<usize> {
    let unit = c.state.active_texture.min(TEXTURE_UNITS - 1);
    match pname {
        gl::MODELVIEW_STACK_DEPTH => Some(c.compat.modelview.len()),
        gl::PROJECTION_STACK_DEPTH => Some(c.compat.projection.len()),
        gl::TEXTURE_STACK_DEPTH => Some(c.compat.texture_matrices[unit].len()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Capabilities

/// Handles compatibility-only `glEnable` caps. Returns false for other caps.
pub fn set_cap(c: &mut Context, cap: u32, on: bool) -> bool {
    let unit = c.state.active_texture.min(TEXTURE_UNITS - 1);
    let f = &mut c.compat.fixed;
    match cap {
        gl::ALPHA_TEST => f.alpha_test = on,
        gl::LIGHTING => f.lighting = on,
        gl::COLOR_MATERIAL => f.color_material = on,
        gl::FOG => f.fog_enabled = on,
        gl::NORMALIZE => f.normalize = on,
        gl::RESCALE_NORMAL => f.rescale_normal = on,
        gl::TEXTURE_2D => f.texture_enabled[unit] = on,
        gl::TEXTURE_GEN_S | gl::TEXTURE_GEN_T | gl::TEXTURE_GEN_R | gl::TEXTURE_GEN_Q => {
            f.tex_gen[unit].enabled[(cap - gl::TEXTURE_GEN_S) as usize] = on;
        }
        _ if (gl::LIGHT0..gl::LIGHT0 + MAX_LIGHTS as u32).contains(&cap) => {
            let bit = 1 << (cap - gl::LIGHT0);
            if on {
                f.lights_enabled |= bit;
            } else {
                f.lights_enabled &= !bit;
            }
        }
        _ => return false,
    }
    true
}

pub fn is_enabled(c: &Context, cap: u32) -> Option<bool> {
    let unit = c.state.active_texture.min(TEXTURE_UNITS - 1);
    let f = &c.compat.fixed;
    Some(match cap {
        gl::ALPHA_TEST => f.alpha_test,
        gl::LIGHTING => f.lighting,
        gl::COLOR_MATERIAL => f.color_material,
        gl::FOG => f.fog_enabled,
        gl::NORMALIZE => f.normalize,
        gl::RESCALE_NORMAL => f.rescale_normal,
        gl::TEXTURE_2D => f.texture_enabled[unit],
        _ if (gl::LIGHT0..gl::LIGHT0 + MAX_LIGHTS as u32).contains(&cap) => {
            f.lights_enabled & (1 << (cap - gl::LIGHT0)) != 0
        }
        _ => return None,
    })
}

/// `glEnableClientState` array names mapped to their aliased attribute index.
pub fn client_array(c: &Context, array: u32) -> Option<usize> {
    Some(match array {
        gl::VERTEX_ARRAY => 0,
        gl::NORMAL_ARRAY => 2,
        gl::COLOR_ARRAY => 3,
        gl::SECONDARY_COLOR_ARRAY => 4,
        gl::FOG_COORD_ARRAY => 5,
        gl::TEXTURE_COORD_ARRAY => 8 + c.compat.client_texture.min(FIXED_UNITS - 1),
        _ => return None,
    })
}

/// Current value used when a compatibility attribute has no array enabled.
pub fn current_attrib(c: &Context, name: &str) -> Option<AttribValue> {
    let f = &c.compat.fixed;
    let v = match name {
        "rr_Vertex" => [0.0, 0.0, 0.0, 1.0],
        "rr_Color" => f.color,
        "rr_SecondaryColor" => f.secondary,
        "rr_Normal" => [f.normal[0], f.normal[1], f.normal[2], 1.0],
        "rr_FogCoord" => [f.fog_coord, 0.0, 0.0, 1.0],
        _ => {
            let unit: usize = name.strip_prefix("rr_MultiTexCoord")?.parse().ok()?;
            *f.texcoord.get(unit)?
        }
    };
    Some(AttribValue::Float(v))
}

// ---------------------------------------------------------------------------------------------
// Attribute stacks

pub fn push_attrib(c: &mut Context, mask: u32) {
    if c.compat.attrib_stack.len() >= 16 {
        return c.set_error(gl::STACK_OVERFLOW);
    }
    let state = Box::new(c.state.clone());
    let fixed = Box::new(c.compat.fixed.clone());
    c.compat.attrib_stack.push((mask, state, fixed));
}

pub fn pop_attrib(c: &mut Context) {
    let Some((mask, saved, fixed)) = c.compat.attrib_stack.pop() else {
        return c.set_error(gl::STACK_UNDERFLOW);
    };
    let st = &mut c.state;
    let f = &mut c.compat.fixed;
    let on = |bit: u32| mask & bit != 0;
    if on(gl::ENABLE_BIT) {
        st.enables = saved.enables.clone();
        st.blend_enabled = saved.blend_enabled;
        f.alpha_test = fixed.alpha_test;
        f.lighting = fixed.lighting;
        f.lights_enabled = fixed.lights_enabled;
        f.color_material = fixed.color_material;
        f.fog_enabled = fixed.fog_enabled;
        f.normalize = fixed.normalize;
        f.rescale_normal = fixed.rescale_normal;
        f.texture_enabled = fixed.texture_enabled;
        for (g, s) in f.tex_gen.iter_mut().zip(&fixed.tex_gen) {
            g.enabled = s.enabled;
        }
    }
    if on(gl::COLOR_BUFFER_BIT) {
        st.blend = saved.blend;
        st.blend_enabled = saved.blend_enabled;
        st.blend_color = saved.blend_color;
        st.color_mask = saved.color_mask;
        st.clear_color = saved.clear_color;
        st.logic_op = saved.logic_op;
        st.enables.color_logic_op = saved.enables.color_logic_op;
        f.alpha_test = fixed.alpha_test;
        f.alpha_func = fixed.alpha_func;
        f.alpha_ref = fixed.alpha_ref;
    }
    if on(gl::DEPTH_BUFFER_BIT) {
        st.depth_func = saved.depth_func;
        st.depth_mask = saved.depth_mask;
        st.clear_depth = saved.clear_depth;
        st.enables.depth_test = saved.enables.depth_test;
    }
    if on(gl::STENCIL_BUFFER_BIT) {
        st.stencil_front = saved.stencil_front;
        st.stencil_back = saved.stencil_back;
        st.clear_stencil = saved.clear_stencil;
        st.enables.stencil_test = saved.enables.stencil_test;
    }
    if on(gl::CURRENT_BIT) {
        f.color = fixed.color;
        f.secondary = fixed.secondary;
        f.normal = fixed.normal;
        f.texcoord = fixed.texcoord;
        f.fog_coord = fixed.fog_coord;
    }
    if on(gl::LIGHTING_BIT) {
        f.lighting = fixed.lighting;
        f.lights_enabled = fixed.lights_enabled;
        f.lights = fixed.lights;
        f.light_model_ambient = fixed.light_model_ambient;
        f.material = fixed.material;
        f.color_material = fixed.color_material;
        f.color_material_mode = fixed.color_material_mode;
        f.shade_model = fixed.shade_model;
    }
    if on(gl::FOG_BIT) {
        f.fog = fixed.fog;
        f.fog_enabled = fixed.fog_enabled;
    }
    if on(gl::TEXTURE_BIT) {
        st.textures = saved.textures.clone();
        st.active_texture = saved.active_texture;
        f.tex_env = fixed.tex_env;
        f.tex_gen = fixed.tex_gen;
    }
    if on(gl::TRANSFORM_BIT) {
        f.matrix_mode = fixed.matrix_mode;
        f.normalize = fixed.normalize;
        f.rescale_normal = fixed.rescale_normal;
        f.clip_planes = fixed.clip_planes;
    }
    if on(gl::VIEWPORT_BIT) {
        st.viewport = saved.viewport;
        st.depth_range = saved.depth_range;
    }
    if on(gl::SCISSOR_BIT) {
        st.scissor = saved.scissor;
        st.enables.scissor_test = saved.enables.scissor_test;
    }
    if on(gl::POLYGON_BIT) {
        st.cull_face = saved.cull_face;
        st.front_face = saved.front_face;
        st.polygon_mode = saved.polygon_mode;
        st.polygon_offset_factor = saved.polygon_offset_factor;
        st.polygon_offset_units = saved.polygon_offset_units;
        st.enables.cull_face = saved.enables.cull_face;
        st.enables.polygon_offset_fill = saved.enables.polygon_offset_fill;
    }
    if on(gl::LINE_BIT) {
        st.line_width = saved.line_width;
    }
    if on(gl::POINT_BIT) {
        st.point_size = saved.point_size;
    }
}

pub fn push_client_attrib(c: &mut Context, mask: u32) {
    if c.compat.client_stack.len() >= 16 {
        return c.set_error(gl::STACK_OVERFLOW);
    }
    let saved = SavedClient {
        mask,
        vao: c.vao().clone(),
        array_buffer: c.state.array_buffer,
        pack: c.state.pack,
        unpack: c.state.unpack,
    };
    c.compat.client_stack.push(saved);
}

pub fn pop_client_attrib(c: &mut Context) {
    let Some(saved) = c.compat.client_stack.pop() else {
        return c.set_error(gl::STACK_UNDERFLOW);
    };
    if saved.mask & gl::CLIENT_PIXEL_STORE_BIT != 0 {
        c.state.pack = saved.pack;
        c.state.unpack = saved.unpack;
    }
    if saved.mask & gl::CLIENT_VERTEX_ARRAY_BIT != 0 {
        *c.vao_mut() = saved.vao;
        c.state.array_buffer = saved.array_buffer;
    }
}

// ---------------------------------------------------------------------------------------------
// Renderer-supplied uniforms

/// Fixed-function state read by compatibility shaders, parsed from the uniform name once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    ModelView,
    Projection,
    Mvp,
    NormalMatrix,
    TextureMatrix,
    ModelViewInverse,
    ProjectionInverse,
    MvpInverse,
    ModelViewTranspose,
    ProjectionTranspose,
    NormalScale,
    FogColor,
    FogDensity,
    FogStart,
    FogEnd,
    FogScale,
    DepthNear,
    DepthFar,
    DepthDiff,
    Light(u8, LightField),
    LightModelAmbient,
    Material(MaterialField),
    ClipPlane,
    AlphaFunc,
    AlphaRef,
    EnvColor(u8),
    ObjectPlane(u8, u8),
    EyePlane(u8, u8),
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightField {
    Ambient,
    Diffuse,
    Specular,
    Position,
    HalfVector,
    SpotDirection,
    SpotExponent,
    SpotCutoff,
    SpotCosCutoff,
    Constant,
    Linear,
    Quadratic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaterialField {
    Emission,
    Ambient,
    Diffuse,
    Specular,
    Shininess,
}

pub fn classify(name: &str) -> Builtin {
    use Builtin as B;
    match name {
        "rr_ModelViewMatrix" => B::ModelView,
        "rr_ProjectionMatrix" => B::Projection,
        "rr_ModelViewProjectionMatrix" => B::Mvp,
        "rr_NormalMatrix" => B::NormalMatrix,
        "rr_TextureMatrix" => B::TextureMatrix,
        "rr_ModelViewMatrixInverse" => B::ModelViewInverse,
        "rr_ProjectionMatrixInverse" => B::ProjectionInverse,
        "rr_ModelViewProjectionMatrixInverse" => B::MvpInverse,
        "rr_ModelViewMatrixTranspose" => B::ModelViewTranspose,
        "rr_ProjectionMatrixTranspose" => B::ProjectionTranspose,
        "rr_NormalScale" => B::NormalScale,
        "rr_Fog.color" => B::FogColor,
        "rr_Fog.density" => B::FogDensity,
        "rr_Fog.start" => B::FogStart,
        "rr_Fog.end" => B::FogEnd,
        "rr_Fog.scale" => B::FogScale,
        "rr_DepthRange.near" => B::DepthNear,
        "rr_DepthRange.far" => B::DepthFar,
        "rr_DepthRange.diff" => B::DepthDiff,
        "rr_LightModel.ambient" => B::LightModelAmbient,
        "rr_ClipPlane" => B::ClipPlane,
        "rr_AlphaFunc" => B::AlphaFunc,
        "rr_AlphaRef" => B::AlphaRef,
        _ => classify_indexed(name).unwrap_or(B::Unknown),
    }
}

fn classify_indexed(name: &str) -> Option<Builtin> {
    if let Some(rest) = name.strip_prefix("rr_LightSource[") {
        let (index, field) = rest.split_once("].")?;
        use LightField as F;
        let field = match field {
            "ambient" => F::Ambient,
            "diffuse" => F::Diffuse,
            "specular" => F::Specular,
            "position" => F::Position,
            "halfVector" => F::HalfVector,
            "spotDirection" => F::SpotDirection,
            "spotExponent" => F::SpotExponent,
            "spotCutoff" => F::SpotCutoff,
            "spotCosCutoff" => F::SpotCosCutoff,
            "constantAttenuation" => F::Constant,
            "linearAttenuation" => F::Linear,
            "quadraticAttenuation" => F::Quadratic,
            _ => return None,
        };
        return Some(Builtin::Light(index.parse().ok()?, field));
    }
    if let Some(field) = name.strip_prefix("rr_FrontMaterial.") {
        use MaterialField as F;
        return Some(Builtin::Material(match field {
            "emission" => F::Emission,
            "ambient" => F::Ambient,
            "diffuse" => F::Diffuse,
            "specular" => F::Specular,
            "shininess" => F::Shininess,
            _ => return None,
        }));
    }
    if let Some(unit) = name.strip_prefix("rr_EnvColor") {
        return Some(Builtin::EnvColor(unit.parse().ok()?));
    }
    let plane = |rest: &str| -> Option<(u8, u8)> {
        let (unit, coord) = rest.split_once('_')?;
        Some((unit.parse().ok()?, coord.parse().ok()?))
    };
    if let Some(rest) = name.strip_prefix("rr_ObjectPlane") {
        let (u, c) = plane(rest)?;
        return Some(Builtin::ObjectPlane(u, c));
    }
    if let Some(rest) = name.strip_prefix("rr_EyePlane") {
        let (u, c) = plane(rest)?;
        return Some(Builtin::EyePlane(u, c));
    }
    None
}

/// Writes the fixed-function state a compatibility program reads.
pub fn update_builtins(c: &Context, exe: &mut Executable) {
    for index in 0..exe.builtins.len() {
        let builtin = exe.builtins[index];
        let f = &c.compat.fixed;
        let mv = *c.compat.modelview.last().expect("stack is never empty");
        let proj = *c.compat.projection.last().expect("stack is never empty");
        let mut set = |element: u32, values: &[f32]| program::set_builtin(exe, index, element, values);
        use Builtin as B;
        match builtin {
            B::ModelView => set(0, &mv.0),
            B::Projection => set(0, &proj.0),
            B::Mvp => set(0, &proj.mul(&mv).0),
            B::NormalMatrix => set(0, &mv.normal_matrix()),
            B::TextureMatrix => {
                for (unit, stack) in c.compat.texture_matrices.iter().enumerate() {
                    set(unit as u32, &stack.last().copied().unwrap_or_default().0);
                }
            }
            B::ModelViewInverse => set(0, &mv.inverse().0),
            B::ProjectionInverse => set(0, &proj.inverse().0),
            B::MvpInverse => set(0, &proj.mul(&mv).inverse().0),
            B::ModelViewTranspose => set(0, &mv.transpose().0),
            B::ProjectionTranspose => set(0, &proj.transpose().0),
            B::NormalScale => {
                let i = mv.inverse().0;
                let len = (i[2] * i[2] + i[6] * i[6] + i[10] * i[10]).sqrt();
                set(0, &[if len > 0.0 { 1.0 / len } else { 1.0 }]);
            }
            B::FogColor => set(0, &f.fog.color),
            B::FogDensity => set(0, &[f.fog.density]),
            B::FogStart => set(0, &[f.fog.start]),
            B::FogEnd => set(0, &[f.fog.end]),
            B::FogScale => {
                let d = f.fog.end - f.fog.start;
                set(0, &[if d != 0.0 { 1.0 / d } else { 1.0 }]);
            }
            B::DepthNear => set(0, &[c.state.depth_range[0]]),
            B::DepthFar => set(0, &[c.state.depth_range[1]]),
            B::DepthDiff => set(0, &[c.state.depth_range[1] - c.state.depth_range[0]]),
            B::Light(i, field) => {
                let Some(l) = f.lights.get(i as usize) else {
                    continue;
                };
                use LightField as F;
                match field {
                    F::Ambient => set(0, &l.ambient),
                    F::Diffuse => set(0, &l.diffuse),
                    F::Specular => set(0, &l.specular),
                    F::Position => set(0, &l.position),
                    F::HalfVector => {
                        let p = normalize3([l.position[0], l.position[1], l.position[2]]);
                        let h = normalize3([p[0], p[1], p[2] + 1.0]);
                        set(0, &[h[0], h[1], h[2], 1.0]);
                    }
                    F::SpotDirection => set(0, &l.spot_direction),
                    F::SpotExponent => set(0, &[l.spot_exponent]),
                    F::SpotCutoff => set(0, &[l.spot_cutoff]),
                    F::SpotCosCutoff => set(0, &[l.spot_cutoff.to_radians().cos()]),
                    F::Constant => set(0, &[l.attenuation[0]]),
                    F::Linear => set(0, &[l.attenuation[1]]),
                    F::Quadratic => set(0, &[l.attenuation[2]]),
                }
            }
            B::LightModelAmbient => set(0, &f.light_model_ambient),
            B::Material(field) => match field {
                MaterialField::Emission => set(0, &f.material.emission),
                MaterialField::Ambient => set(0, &f.material.ambient),
                MaterialField::Diffuse => set(0, &f.material.diffuse),
                MaterialField::Specular => set(0, &f.material.specular),
                MaterialField::Shininess => set(0, &[f.material.shininess]),
            },
            B::ClipPlane => {
                for (i, plane) in f.clip_planes.iter().enumerate() {
                    set(i as u32, plane);
                }
            }
            B::AlphaFunc => {
                let func = if f.alpha_test { f.alpha_func } else { gl::ALWAYS };
                set(0, &[func as f32]);
            }
            B::AlphaRef => set(0, &[f.alpha_ref]),
            B::EnvColor(unit) => {
                if let Some(env) = f.tex_env.get(unit as usize) {
                    set(0, &env.color);
                }
            }
            B::ObjectPlane(unit, coord) | B::EyePlane(unit, coord) => {
                if let Some(g) = f.tex_gen.get(unit as usize) {
                    let plane = if matches!(builtin, B::ObjectPlane(..)) {
                        g.object_plane[coord as usize & 3]
                    } else {
                        g.eye_plane[coord as usize & 3]
                    };
                    set(0, &plane);
                }
            }
            B::Unknown => {}
        }
    }
}

fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 0.0 {
        v.map(|x| x / len)
    } else {
        v
    }
}

// ---------------------------------------------------------------------------------------------
// Fixed-function programs

#[derive(Clone, PartialEq, Eq, Hash)]
struct Unit {
    mode: u32,
    /// Base internal format of the bound texture.
    base: u32,
    combine: Option<[u32; 16]>,
    /// Generation mode per coordinate, 0 when disabled.
    gen: [u32; 4],
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FixedKey {
    units: [Option<Unit>; FIXED_UNITS],
    /// (enabled lights, lights with spot or attenuation, color material mode).
    lighting: Option<(u8, u8, u32)>,
    /// (mode, radial distance, explicit fog coordinate).
    fog: Option<(u32, bool, bool)>,
    /// 0 none, 1 normalize, 2 rescale.
    normalize: u8,
}

fn key_of(c: &Context, s: &Shared) -> FixedKey {
    let f = &c.compat.fixed;
    let units = std::array::from_fn(|u| {
        if !f.texture_enabled[u] {
            return None;
        }
        let name = c.state.textures[u][TARGET_2D];
        let info = s.textures.get(name).and_then(|t| t.tex.as_ref().and(t.info))?;
        let env = &f.tex_env[u];
        let combine = (env.mode == gl::COMBINE).then(|| {
            [
                env.combine_rgb,
                env.combine_alpha,
                env.src_rgb[0],
                env.src_rgb[1],
                env.src_rgb[2],
                env.src_alpha[0],
                env.src_alpha[1],
                env.src_alpha[2],
                env.op_rgb[0],
                env.op_rgb[1],
                env.op_rgb[2],
                env.op_alpha[0],
                env.op_alpha[1],
                env.op_alpha[2],
                env.rgb_scale.to_bits(),
                env.alpha_scale.to_bits(),
            ]
        });
        let gen = &f.tex_gen[u];
        Some(Unit {
            mode: env.mode,
            base: info.base,
            combine,
            gen: std::array::from_fn(|i| if gen.enabled[i] { gen.mode[i] } else { 0 }),
        })
    });
    let lighting = f.lighting.then(|| {
        let mut complex = 0u8;
        for (i, l) in f.lights.iter().enumerate() {
            if l.spot_cutoff != 180.0 || l.attenuation != [1.0, 0.0, 0.0] || l.position[3] != 0.0 {
                complex |= 1 << i;
            }
        }
        let material = if f.color_material { f.color_material_mode } else { 0 };
        (f.lights_enabled, complex & f.lights_enabled, material)
    });
    let fog = f.fog_enabled.then(|| {
        (
            f.fog.mode,
            f.fog.distance_mode == gl::EYE_RADIAL_NV,
            f.fog.coord_src == gl::FOG_COORD,
        )
    });
    let normalize = if f.normalize {
        1
    } else if f.rescale_normal {
        2
    } else {
        0
    };
    FixedKey {
        units,
        lighting,
        fog,
        normalize,
    }
}

fn vertex_source(key: &FixedKey) -> String {
    use std::fmt::Write;
    let mut uniforms = String::new();
    let mut body = String::from(
        "    vec4 eye = gl_ModelViewMatrix * gl_Vertex;\n    gl_Position = gl_ProjectionMatrix * eye;\n",
    );
    let needs_normal = key.lighting.is_some()
        || key.units.iter().flatten().any(|u| {
            u.gen
                .iter()
                .any(|&m| matches!(m, gl::SPHERE_MAP | gl::REFLECTION_MAP | gl::NORMAL_MAP))
        });
    if needs_normal {
        body.push_str("    vec3 n = gl_NormalMatrix * gl_Normal;\n");
        match key.normalize {
            1 => body.push_str("    n = normalize(n);\n"),
            2 => body.push_str("    n *= gl_NormalScale;\n"),
            _ => {}
        }
    }
    match key.lighting {
        Some((lights, complex, material)) => {
            let source = |name: &str, mode: &[u32]| {
                if mode.contains(&material) {
                    "gl_Color".to_string()
                } else {
                    format!("gl_FrontMaterial.{name}")
                }
            };
            let emission = source("emission", &[gl::EMISSION]);
            let ambient = source("ambient", &[gl::AMBIENT, gl::AMBIENT_AND_DIFFUSE]);
            let diffuse = source("diffuse", &[gl::DIFFUSE, gl::AMBIENT_AND_DIFFUSE]);
            let specular = source("specular", &[gl::SPECULAR]);
            let _ = write!(
                body,
                "    vec4 ambient = {ambient};\n    vec4 diffuse = {diffuse};\n    vec4 specular = {specular};\n    vec3 color = ({emission} + ambient * gl_LightModel.ambient).rgb;\n"
            );
            for i in 0..MAX_LIGHTS {
                if lights & (1 << i) == 0 {
                    continue;
                }
                let l = format!("gl_LightSource[{i}]");
                body.push_str("    {\n");
                if complex & (1 << i) != 0 {
                    let _ = write!(
                        body,
                        "        vec3 L; float att = 1.0;\n        if ({l}.position.w == 0.0) {{ L = normalize({l}.position.xyz); }}\n        else {{\n            vec3 d = {l}.position.xyz / {l}.position.w - eye.xyz / eye.w;\n            float dist = length(d);\n            L = d / max(dist, 0.000001);\n            att = 1.0 / ({l}.constantAttenuation + {l}.linearAttenuation * dist + {l}.quadraticAttenuation * dist * dist);\n            if ({l}.spotCutoff != 180.0) {{\n                float spot = dot(-L, normalize({l}.spotDirection));\n                att *= spot < {l}.spotCosCutoff ? 0.0 : pow(max(spot, 0.000001), {l}.spotExponent);\n            }}\n        }}\n"
                    );
                } else {
                    let _ = write!(body, "        vec3 L = normalize({l}.position.xyz); float att = 1.0;\n");
                }
                let _ = write!(
                    body,
                    "        float nl = max(dot(n, L), 0.0);\n        vec3 c = ambient.rgb * {l}.ambient.rgb + nl * diffuse.rgb * {l}.diffuse.rgb;\n        if (nl > 0.0) {{\n            float nh = max(dot(n, normalize(L + vec3(0.0, 0.0, 1.0))), 0.0);\n            c += pow(max(nh, 0.000001), max(gl_FrontMaterial.shininess, 0.000001)) * specular.rgb * {l}.specular.rgb;\n        }}\n        color += att * c;\n    }}\n"
                );
            }
            body.push_str("    gl_FrontColor = clamp(vec4(color, diffuse.a), 0.0, 1.0);\n");
        }
        None => body.push_str("    gl_FrontColor = gl_Color;\n"),
    }
    for (u, unit) in key.units.iter().enumerate() {
        let Some(unit) = unit else {
            continue;
        };
        let _ = write!(body, "    vec4 coord{u} = gl_MultiTexCoord{u};\n");
        for (i, &mode) in unit.gen.iter().enumerate() {
            let c = ["s", "t", "p", "q"][i];
            let value = match mode {
                gl::OBJECT_LINEAR => {
                    let _ = write!(uniforms, "uniform vec4 rr_ObjectPlane{u}_{i};\n");
                    format!("dot(gl_Vertex, rr_ObjectPlane{u}_{i})")
                }
                gl::EYE_LINEAR => {
                    let _ = write!(uniforms, "uniform vec4 rr_EyePlane{u}_{i};\n");
                    format!("dot(eye, rr_EyePlane{u}_{i})")
                }
                gl::SPHERE_MAP => {
                    let comp = if i == 0 { "x" } else { "y" };
                    format!("(reflect(normalize(eye.xyz), n).{comp} / (2.0 * length(reflect(normalize(eye.xyz), n) + vec3(0.0, 0.0, 1.0))) + 0.5)")
                }
                gl::REFLECTION_MAP => format!("reflect(normalize(eye.xyz), n).{}", ["x", "y", "z", "z"][i]),
                gl::NORMAL_MAP => format!("n.{}", ["x", "y", "z", "z"][i]),
                _ => continue,
            };
            let _ = write!(body, "    coord{u}.{c} = {value};\n");
        }
        let _ = write!(body, "    gl_TexCoord[{u}] = gl_TextureMatrix[{u}] * coord{u};\n");
    }
    if let Some((_, radial, coord)) = key.fog {
        body.push_str(if coord {
            "    gl_FogFragCoord = gl_FogCoord;\n"
        } else if radial {
            "    gl_FogFragCoord = length(eye.xyz);\n"
        } else {
            "    gl_FogFragCoord = abs(eye.z);\n"
        });
    }
    format!("#version 120\n{uniforms}void main() {{\n{body}}}\n")
}

/// GLSL for one operand of a combine stage.
fn combine_operand(unit: usize, source: u32, operand: u32) -> String {
    let base = match source {
        gl::TEXTURE => format!("tex{unit}"),
        gl::CONSTANT => format!("rr_EnvColor{unit}"),
        gl::PRIMARY_COLOR => "primary".into(),
        gl::PREVIOUS => "color".into(),
        s if (gl::TEXTURE0..gl::TEXTURE0 + FIXED_UNITS as u32).contains(&s) => format!("tex{}", s - gl::TEXTURE0),
        _ => "color".into(),
    };
    match operand {
        gl::SRC_COLOR => format!("{base}.rgb"),
        gl::ONE_MINUS_SRC_COLOR => format!("(vec3(1.0) - {base}.rgb)"),
        gl::ONE_MINUS_SRC_ALPHA => format!("(vec3(1.0) - {base}.aaa)"),
        _ => format!("{base}.aaa"),
    }
}

fn combine_alpha_operand(unit: usize, source: u32, operand: u32) -> String {
    let rgb = combine_operand(unit, source, gl::SRC_ALPHA);
    let a = rgb.replace(".aaa", ".a");
    if operand == gl::ONE_MINUS_SRC_ALPHA {
        format!("(1.0 - {a})")
    } else {
        a
    }
}

fn combine_expression(func: u32, a: &[String; 3], half: &str) -> String {
    match func {
        gl::REPLACE => a[0].clone(),
        gl::ADD => format!("{} + {}", a[0], a[1]),
        gl::ADD_SIGNED => format!("{} + {} - {half}", a[0], a[1]),
        gl::INTERPOLATE => format!("mix({}, {}, {})", a[1], a[0], a[2]),
        gl::SUBTRACT => format!("{} - {}", a[0], a[1]),
        _ => format!("{} * {}", a[0], a[1]),
    }
}

fn fragment_source(key: &FixedKey) -> String {
    use std::fmt::Write;
    let mut uniforms = String::new();
    let mut body = String::from("    vec4 color = gl_Color;\n    vec4 primary = gl_Color;\n");
    let referenced = |u: usize| {
        key.units.iter().flatten().any(|unit| {
            unit.combine.is_some_and(|c| c[2..8].contains(&(gl::TEXTURE0 + u as u32)))
        })
    };
    for u in 0..FIXED_UNITS {
        if key.units[u].is_some() || referenced(u) {
            let _ = write!(uniforms, "uniform sampler2D rr_Sampler{u};\n");
            if key.units[u].is_some() {
                let _ = write!(body, "    vec4 tex{u} = texture2DProj(rr_Sampler{u}, gl_TexCoord[{u}]);\n");
            } else {
                let _ = write!(body, "    vec4 tex{u} = vec4(1.0);\n");
            }
        }
    }
    for (u, unit) in key.units.iter().enumerate() {
        let Some(unit) = unit else {
            continue;
        };
        let has_color = unit.base != gl::ALPHA;
        let has_alpha = !matches!(unit.base, gl::RGB | gl::LUMINANCE);
        let tex = format!("tex{u}");
        match unit.mode {
            gl::REPLACE => {
                if has_color {
                    let _ = write!(body, "    color.rgb = {tex}.rgb;\n");
                }
                if has_alpha {
                    let _ = write!(body, "    color.a = {tex}.a;\n");
                }
            }
            gl::DECAL => {
                if unit.base == gl::RGB {
                    let _ = write!(body, "    color.rgb = {tex}.rgb;\n");
                } else {
                    let _ = write!(body, "    color.rgb = mix(color.rgb, {tex}.rgb, {tex}.a);\n");
                }
            }
            gl::BLEND => {
                let _ = write!(uniforms, "uniform vec4 rr_EnvColor{u};\n");
                if has_color {
                    let _ = write!(body, "    color.rgb = mix(color.rgb, rr_EnvColor{u}.rgb, {tex}.rgb);\n");
                }
                if has_alpha {
                    let _ = write!(body, "    color.a *= {tex}.a;\n");
                }
            }
            gl::ADD => {
                if has_color {
                    let _ = write!(body, "    color.rgb = min(color.rgb + {tex}.rgb, vec3(1.0));\n");
                }
                if has_alpha {
                    let _ = write!(body, "    color.a *= {tex}.a;\n");
                }
            }
            gl::COMBINE => {
                let c = unit.combine.unwrap_or_default();
                if c[2..8].contains(&gl::CONSTANT) {
                    let _ = write!(uniforms, "uniform vec4 rr_EnvColor{u};\n");
                }
                let rgb = [0, 1, 2].map(|i| combine_operand(u, c[2 + i], c[8 + i]));
                let alpha = [0, 1, 2].map(|i| combine_alpha_operand(u, c[5 + i], c[11 + i]));
                let (rgb_scale, alpha_scale) = (f32::from_bits(c[14]), f32::from_bits(c[15]));
                let rgb_expr = if matches!(c[0], gl::DOT3_RGB | gl::DOT3_RGBA) {
                    format!("vec3(4.0 * dot({} - 0.5, {} - 0.5))", rgb[0], rgb[1])
                } else {
                    combine_expression(c[0], &rgb, "0.5")
                };
                let alpha_expr = if c[0] == gl::DOT3_RGBA {
                    format!("4.0 * dot({} - 0.5, {} - 0.5)", rgb[0], rgb[1])
                } else {
                    combine_expression(c[1], &alpha, "0.5")
                };
                let _ = write!(
                    body,
                    "    color = clamp(vec4(({rgb_expr}) * {rgb_scale:?}, ({alpha_expr}) * {alpha_scale:?}), 0.0, 1.0);\n"
                );
            }
            _ => {
                if has_color {
                    let _ = write!(body, "    color.rgb *= {tex}.rgb;\n");
                }
                if has_alpha {
                    let _ = write!(body, "    color.a *= {tex}.a;\n");
                }
            }
        }
    }
    if let Some((mode, _, _)) = key.fog {
        let factor = match mode {
            gl::LINEAR => "(gl_Fog.end - gl_FogFragCoord) * gl_Fog.scale",
            gl::EXP2 => "exp(-gl_Fog.density * gl_Fog.density * gl_FogFragCoord * gl_FogFragCoord)",
            _ => "exp(-gl_Fog.density * gl_FogFragCoord)",
        };
        let _ = write!(body, "    color.rgb = mix(gl_Fog.color.rgb, color.rgb, clamp({factor}, 0.0, 1.0));\n");
    }
    format!("#version 120\n{uniforms}void main() {{\n{body}    gl_FragColor = color;\n}}\n")
}

fn build_fixed(c: &Context, key: &FixedKey) -> Option<Box<Executable>> {
    let vs = vertex_source(key);
    let fs = fragment_source(key);
    match program::build(&c.gpu, &[(Stage::Vertex, &vs), (Stage::Fragment, &fs)], &[], &[], c.glsl_version) {
        Ok(mut exe) => {
            for (i, sampler) in exe.linked.samplers.iter().enumerate() {
                if let Some(unit) = sampler.name.strip_prefix("rr_Sampler").and_then(|u| u.parse().ok()) {
                    exe.sampler_units[i] = vec![unit];
                }
            }
            Some(exe)
        }
        Err(e) => {
            log::error!("fixed-function program failed: {e}\n{vs}\n{fs}");
            None
        }
    }
}

/// Draws without a program: generate (or reuse) the program for the current fixed state.
pub fn draw_fixed(c: &mut Context, s: &mut Shared, call: DrawCall) -> Result<(), u32> {
    if !c.vao().is_enabled(0) {
        return Ok(());
    }
    let key = key_of(c, s);
    let exe = match c.compat.programs.remove(&key) {
        Some(exe) => exe,
        None => build_fixed(c, &key),
    };
    let Some(mut exe) = exe else {
        c.compat.programs.insert(key, None);
        return Err(gl::INVALID_OPERATION);
    };
    update_builtins(c, &mut exe);
    let result = draw::submit(c, s, &mut exe, call);
    c.compat.programs.insert(key, Some(exe));
    result
}
