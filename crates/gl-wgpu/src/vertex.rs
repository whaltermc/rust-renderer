//! Vertex array objects and the mapping of GL attribute layouts to wgpu vertex formats.

use wgpu::VertexFormat as Vf;

use crate::consts as gl;
use crate::formats::half_to_f32;
use crate::state::{AttribValue, MAX_VERTEX_ATTRIBS};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AttribFormat {
    pub size: u32,
    pub ty: u32,
    pub normalized: bool,
    /// Set with `glVertexAttribIPointer`: the shader input is an integer.
    pub integer: bool,
    pub bgra: bool,
    pub relative_offset: u32,
    pub binding: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct VertexBinding {
    pub buffer: u32,
    /// Offset into `buffer`, or a client address when `buffer` is 0.
    pub offset: usize,
    pub stride: u32,
    pub divisor: u32,
}

#[derive(Clone)]
pub struct Vao {
    pub enabled: u32,
    pub attribs: [AttribFormat; MAX_VERTEX_ATTRIBS],
    pub bindings: [VertexBinding; MAX_VERTEX_ATTRIBS],
    pub element_buffer: u32,
}

impl Default for Vao {
    fn default() -> Self {
        Self {
            enabled: 0,
            attribs: std::array::from_fn(|i| AttribFormat {
                size: 4,
                ty: gl::FLOAT,
                normalized: false,
                integer: false,
                bgra: false,
                relative_offset: 0,
                binding: i as u32,
            }),
            bindings: [VertexBinding {
                buffer: 0,
                offset: 0,
                stride: 16,
                divisor: 0,
            }; MAX_VERTEX_ATTRIBS],
            element_buffer: 0,
        }
    }
}

impl Vao {
    pub fn is_enabled(&self, i: usize) -> bool {
        self.enabled & (1 << i) != 0
    }

    pub fn set_enabled(&mut self, i: usize, on: bool) {
        if on {
            self.enabled |= 1 << i;
        } else {
            self.enabled &= !(1 << i);
        }
    }

    /// The `glVertexAttrib*Pointer` form: attribute `i` gets its own binding.
    pub fn set_pointer(
        &mut self,
        i: usize,
        size: i32,
        ty: u32,
        normalized: bool,
        integer: bool,
        stride: i32,
        pointer: usize,
        buffer: u32,
    ) -> bool {
        let bgra = size == gl::BGRA as i32;
        let size = if bgra { 4 } else { size };
        if i >= MAX_VERTEX_ATTRIBS || !(1..=4).contains(&size) || stride < 0 || element_size(size as u32, ty).is_none() {
            return false;
        }
        let size = size as u32;
        self.attribs[i] = AttribFormat {
            size,
            ty,
            normalized,
            integer,
            bgra,
            relative_offset: 0,
            binding: i as u32,
        };
        let binding = &mut self.bindings[i];
        binding.buffer = buffer;
        binding.offset = pointer;
        binding.stride = if stride == 0 {
            element_size(size, ty).unwrap_or(4)
        } else {
            stride as u32
        };
        true
    }
}

pub fn component_size(ty: u32) -> Option<u32> {
    Some(match ty {
        gl::BYTE | gl::UNSIGNED_BYTE => 1,
        gl::SHORT | gl::UNSIGNED_SHORT | gl::HALF_FLOAT | gl::HALF_FLOAT_OES => 2,
        gl::INT | gl::UNSIGNED_INT | gl::FLOAT | gl::FIXED => 4,
        gl::DOUBLE => 8,
        gl::INT_2_10_10_10_REV | gl::UNSIGNED_INT_2_10_10_10_REV | gl::UNSIGNED_INT_10F_11F_11F_REV => 4,
        _ => return None,
    })
}

fn is_packed(ty: u32) -> bool {
    matches!(
        ty,
        gl::INT_2_10_10_10_REV | gl::UNSIGNED_INT_2_10_10_10_REV | gl::UNSIGNED_INT_10F_11F_11F_REV
    )
}

/// Bytes of one element of `size` components of type `ty`.
pub fn element_size(size: u32, ty: u32) -> Option<u32> {
    let c = component_size(ty)?;
    Some(if is_packed(ty) { c } else { c * size })
}

/// Base type of a shader input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputKind {
    Float,
    Sint,
    Uint,
}

/// The wgpu format reading the attribute in place, if one exists. `components` is the
/// shader input's vector size, which decides whether 3-component data may be widened.
pub fn direct_format(a: &AttribFormat, kind: InputKind, components: u32) -> Option<Vf> {
    if a.bgra {
        return None;
    }
    // 8 and 16 bit formats have no 3-component form.
    let narrow = |one: Vf, two: Vf, four: Vf| match a.size {
        1 => Some(one),
        2 => Some(two),
        3 if components <= 3 => Some(four),
        4 => Some(four),
        _ => None,
    };
    let wide = |formats: [Vf; 4]| formats.get(a.size as usize - 1).copied();
    match kind {
        InputKind::Float => match (a.ty, a.normalized) {
            (gl::FLOAT, _) => wide([Vf::Float32, Vf::Float32x2, Vf::Float32x3, Vf::Float32x4]),
            (gl::HALF_FLOAT | gl::HALF_FLOAT_OES, _) => narrow(Vf::Float16, Vf::Float16x2, Vf::Float16x4),
            (gl::UNSIGNED_BYTE, true) => narrow(Vf::Unorm8, Vf::Unorm8x2, Vf::Unorm8x4),
            (gl::BYTE, true) => narrow(Vf::Snorm8, Vf::Snorm8x2, Vf::Snorm8x4),
            (gl::UNSIGNED_SHORT, true) => narrow(Vf::Unorm16, Vf::Unorm16x2, Vf::Unorm16x4),
            (gl::SHORT, true) => narrow(Vf::Snorm16, Vf::Snorm16x2, Vf::Snorm16x4),
            _ => None,
        },
        // Integer inputs take the bits as-is, so signedness follows the shader.
        InputKind::Sint => match a.ty {
            gl::BYTE | gl::UNSIGNED_BYTE => narrow(Vf::Sint8, Vf::Sint8x2, Vf::Sint8x4),
            gl::SHORT | gl::UNSIGNED_SHORT => narrow(Vf::Sint16, Vf::Sint16x2, Vf::Sint16x4),
            gl::INT | gl::UNSIGNED_INT => wide([Vf::Sint32, Vf::Sint32x2, Vf::Sint32x3, Vf::Sint32x4]),
            _ => None,
        },
        InputKind::Uint => match a.ty {
            gl::BYTE | gl::UNSIGNED_BYTE => narrow(Vf::Uint8, Vf::Uint8x2, Vf::Uint8x4),
            gl::SHORT | gl::UNSIGNED_SHORT => narrow(Vf::Uint16, Vf::Uint16x2, Vf::Uint16x4),
            gl::INT | gl::UNSIGNED_INT => wide([Vf::Uint32, Vf::Uint32x2, Vf::Uint32x3, Vf::Uint32x4]),
            _ => None,
        },
    }
}

/// The 32-bit format converted data uses.
pub fn converted_format(a: &AttribFormat, kind: InputKind) -> Vf {
    let n = if a.bgra { 4 } else { a.size.clamp(1, 4) } as usize - 1;
    match kind {
        InputKind::Float => [Vf::Float32, Vf::Float32x2, Vf::Float32x3, Vf::Float32x4][n],
        InputKind::Sint => [Vf::Sint32, Vf::Sint32x2, Vf::Sint32x3, Vf::Sint32x4][n],
        InputKind::Uint => [Vf::Uint32, Vf::Uint32x2, Vf::Uint32x3, Vf::Uint32x4][n],
    }
}

fn read_component(p: &[u8], a: &AttribFormat, i: usize) -> f64 {
    let norm = a.normalized;
    let u = |v: f64, max: f64| if norm { v / max } else { v };
    let s = |v: f64, max: f64| if norm { (v / max).max(-1.0) } else { v };
    let le16 = |o: usize| u16::from_le_bytes([p[o], p[o + 1]]);
    let le32 = |o: usize| u32::from_le_bytes([p[o], p[o + 1], p[o + 2], p[o + 3]]);
    match a.ty {
        gl::BYTE => s(p[i] as i8 as f64, 127.0),
        gl::UNSIGNED_BYTE => u(p[i] as f64, 255.0),
        gl::SHORT => s(le16(i * 2) as i16 as f64, 32767.0),
        gl::UNSIGNED_SHORT => u(le16(i * 2) as f64, 65535.0),
        gl::INT => s(le32(i * 4) as i32 as f64, i32::MAX as f64),
        gl::UNSIGNED_INT => u(le32(i * 4) as f64, u32::MAX as f64),
        gl::FLOAT => f32::from_bits(le32(i * 4)) as f64,
        gl::HALF_FLOAT | gl::HALF_FLOAT_OES => half_to_f32(le16(i * 2)) as f64,
        gl::FIXED => le32(i * 4) as i32 as f64 / 65536.0,
        gl::DOUBLE => f64::from_le_bytes(p[i * 8..i * 8 + 8].try_into().unwrap_or_default()),
        gl::INT_2_10_10_10_REV => {
            let v = le32(0);
            let (shift, bits) = if i < 3 { (i * 10, 10) } else { (30, 2) };
            let raw = ((v >> shift) << (32 - bits)) as i32 >> (32 - bits);
            s(raw as f64, ((1 << (bits - 1)) - 1) as f64)
        }
        gl::UNSIGNED_INT_2_10_10_10_REV => {
            let v = le32(0);
            let (shift, max) = if i < 3 { (i * 10, 1023) } else { (30, 3) };
            u(((v >> shift) & max) as f64, max as f64)
        }
        gl::UNSIGNED_INT_10F_11F_11F_REV => {
            let v = le32(0);
            let (shift, bits) = [(0, 11), (11, 11), (22, 10)][i.min(2)];
            let raw = (v >> shift) & ((1 << bits) - 1);
            let man_bits = bits - 5;
            let exp = raw >> man_bits;
            let man = (raw & ((1 << man_bits) - 1)) as f64 / (1u32 << man_bits) as f64;
            if exp == 0 {
                man * 2f64.powi(-14)
            } else {
                (1.0 + man) * 2f64.powi(exp as i32 - 15)
            }
        }
        _ => 0.0,
    }
}

/// Converts element data into `components` 32-bit values of `kind`, appending to `out`.
/// `src` starts at the element.
pub fn convert_element(src: &[u8], a: &AttribFormat, kind: InputKind, out: &mut Vec<u8>) {
    let n = a.size.clamp(1, 4) as usize;
    let mut values = [0.0f64; 4];
    if element_size(a.size, a.ty).is_some_and(|s| src.len() >= s as usize) {
        for (i, v) in values.iter_mut().enumerate().take(n) {
            *v = read_component(src, a, i);
        }
    }
    if a.bgra {
        values.swap(0, 2);
    }
    for &v in values.iter().take(n) {
        let bits = match kind {
            InputKind::Float => (v as f32).to_bits(),
            InputKind::Sint => v as i32 as u32,
            InputKind::Uint => v as u32,
        };
        out.extend_from_slice(&bits.to_le_bytes());
    }
}

/// Current generic attribute value as 16 bytes of the input kind.
pub fn constant_bytes(value: AttribValue, kind: InputKind) -> [u8; 16] {
    let as_f64: [f64; 4] = match value {
        AttribValue::Float(v) => v.map(f64::from),
        AttribValue::Int(v) => v.map(f64::from),
        AttribValue::Uint(v) => v.map(f64::from),
    };
    let mut out = [0u8; 16];
    for (i, v) in as_f64.iter().enumerate() {
        let bits = match kind {
            InputKind::Float => (*v as f32).to_bits(),
            InputKind::Sint => *v as i32 as u32,
            InputKind::Uint => *v as u32,
        };
        out[i * 4..i * 4 + 4].copy_from_slice(&bits.to_le_bytes());
    }
    out
}

/// (kind, components per location, locations) of a shader input's GL type.
pub fn input_shape(gl_type: u32) -> (InputKind, u32, u32) {
    use crate::program::{type_shape, Kind};
    let (kind, rows, columns) = type_shape(gl_type);
    let kind = match kind {
        Kind::Int => InputKind::Sint,
        Kind::Uint | Kind::Bool => InputKind::Uint,
        _ => InputKind::Float,
    };
    (kind, rows, columns)
}
