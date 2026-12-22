//! Vertex array objects, attribute pointers and current attribute values.

use std::ffi::c_void;

use super::{read_array, recordable, with, write};
use crate::compat;
use crate::consts as gl;
use crate::context::{self, Context};
use crate::formats::half_to_f32;
use crate::objects::read_names;
use crate::state::{AttribValue, MAX_VERTEX_ATTRIBS};
use crate::vertex::{Vao, VertexBinding};

#[no_mangle]
pub unsafe extern "C" fn glGenVertexArrays(n: i32, arrays: *mut u32) {
    with(|c, _| c.vaos.gen_into(n, arrays));
}

#[no_mangle]
pub unsafe extern "C" fn glCreateVertexArrays(n: i32, arrays: *mut u32) {
    with(|c, _| {
        c.vaos.gen_into(n, arrays);
        for name in read_names(n, arrays) {
            c.vaos.insert(name, Vao::default());
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glDeleteVertexArrays(n: i32, arrays: *const u32) {
    let names = read_names(n, arrays);
    with(|c, _| {
        for name in names {
            c.vaos.remove(name);
            if c.state.vao == name {
                c.state.vao = 0;
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn glBindVertexArray(array: u32) {
    recordable(move |c, _| {
        if array != 0 {
            c.vaos.get_or_create(array, Vao::default);
        }
        c.state.vao = array;
    });
}

#[no_mangle]
pub extern "C" fn glIsVertexArray(array: u32) -> u8 {
    context::with(0, |c, _| c.vaos.contains(array) as u8)
}

fn set_enabled(c: &mut Context, index: u32, on: bool) {
    if index as usize >= MAX_VERTEX_ATTRIBS {
        return c.set_error(gl::INVALID_VALUE);
    }
    c.vao_mut().set_enabled(index as usize, on);
}

#[no_mangle]
pub extern "C" fn glEnableVertexAttribArray(index: u32) {
    with(|c, _| set_enabled(c, index, true));
}

#[no_mangle]
pub extern "C" fn glDisableVertexAttribArray(index: u32) {
    with(|c, _| set_enabled(c, index, false));
}

fn pointer(index: u32, size: i32, ty: u32, normalized: bool, integer: bool, stride: i32, pointer: *const c_void) {
    with(|c, _| {
        if index as usize >= MAX_VERTEX_ATTRIBS || stride < 0 {
            return c.set_error(gl::INVALID_VALUE);
        }
        let buffer = c.state.array_buffer;
        if !c.vao_mut().set_pointer(index as usize, size, ty, normalized, integer, stride, pointer as usize, buffer) {
            c.set_error(gl::INVALID_VALUE);
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glVertexAttribPointer(
    index: u32,
    size: i32,
    ty: u32,
    normalized: u8,
    stride: i32,
    ptr: *const c_void,
) {
    pointer(index, size, ty, normalized != 0, false, stride, ptr);
}

#[no_mangle]
pub unsafe extern "C" fn glVertexAttribIPointer(index: u32, size: i32, ty: u32, stride: i32, ptr: *const c_void) {
    pointer(index, size, ty, false, true, stride, ptr);
}

#[no_mangle]
pub extern "C" fn glVertexAttribDivisor(index: u32, divisor: u32) {
    with(|c, _| {
        if index as usize >= MAX_VERTEX_ATTRIBS {
            return c.set_error(gl::INVALID_VALUE);
        }
        let vao = c.vao_mut();
        vao.attribs[index as usize].binding = index;
        vao.bindings[index as usize].divisor = divisor;
    });
}

// ---- ARB_vertex_attrib_binding (4.3) -----------------------------------------------------------

#[no_mangle]
pub extern "C" fn glBindVertexBuffer(binding: u32, buffer: u32, offset: isize, stride: i32) {
    with(|c, _| {
        if binding as usize >= MAX_VERTEX_ATTRIBS || offset < 0 || stride < 0 {
            return c.set_error(gl::INVALID_VALUE);
        }
        let vao = c.vao_mut();
        let divisor = vao.bindings[binding as usize].divisor;
        vao.bindings[binding as usize] = VertexBinding {
            buffer,
            offset: offset as usize,
            stride: stride as u32,
            divisor,
        };
    });
}

fn attrib_format(attrib: u32, size: i32, ty: u32, normalized: bool, integer: bool, offset: u32) {
    with(|c, _| {
        let bgra = size == gl::BGRA as i32;
        let size = if bgra { 4 } else { size };
        if attrib as usize >= MAX_VERTEX_ATTRIBS || !(1..=4).contains(&size) {
            return c.set_error(gl::INVALID_VALUE);
        }
        let a = &mut c.vao_mut().attribs[attrib as usize];
        a.size = size as u32;
        a.ty = ty;
        a.normalized = normalized;
        a.integer = integer;
        a.bgra = bgra;
        a.relative_offset = offset;
    });
}

#[no_mangle]
pub extern "C" fn glVertexAttribFormat(attrib: u32, size: i32, ty: u32, normalized: u8, offset: u32) {
    attrib_format(attrib, size, ty, normalized != 0, false, offset);
}

#[no_mangle]
pub extern "C" fn glVertexAttribIFormat(attrib: u32, size: i32, ty: u32, offset: u32) {
    attrib_format(attrib, size, ty, false, true, offset);
}

#[no_mangle]
pub extern "C" fn glVertexAttribBinding(attrib: u32, binding: u32) {
    with(|c, _| {
        if attrib as usize >= MAX_VERTEX_ATTRIBS || binding as usize >= MAX_VERTEX_ATTRIBS {
            return c.set_error(gl::INVALID_VALUE);
        }
        c.vao_mut().attribs[attrib as usize].binding = binding;
    });
}

#[no_mangle]
pub extern "C" fn glVertexBindingDivisor(binding: u32, divisor: u32) {
    with(|c, _| {
        if binding as usize >= MAX_VERTEX_ATTRIBS {
            return c.set_error(gl::INVALID_VALUE);
        }
        c.vao_mut().bindings[binding as usize].divisor = divisor;
    });
}

// ---- queries ----------------------------------------------------------------------------------

fn attrib_query(c: &mut Context, index: u32, pname: u32) -> Option<[f64; 4]> {
    if index as usize >= MAX_VERTEX_ATTRIBS {
        c.set_error(gl::INVALID_VALUE);
        return None;
    }
    if pname == gl::CURRENT_VERTEX_ATTRIB {
        return Some(crate::get::attrib_value(c.state.attribs[index as usize]));
    }
    let vao = c.vao();
    let a = vao.attribs[index as usize];
    let b = vao.bindings[a.binding as usize];
    let v = match pname {
        gl::VERTEX_ATTRIB_ARRAY_ENABLED => vao.is_enabled(index as usize) as u32,
        gl::VERTEX_ATTRIB_ARRAY_SIZE => a.size,
        gl::VERTEX_ATTRIB_ARRAY_STRIDE => b.stride,
        gl::VERTEX_ATTRIB_ARRAY_TYPE => a.ty,
        gl::VERTEX_ATTRIB_ARRAY_NORMALIZED => a.normalized as u32,
        gl::VERTEX_ATTRIB_ARRAY_INTEGER => a.integer as u32,
        gl::VERTEX_ATTRIB_ARRAY_DIVISOR => b.divisor,
        gl::VERTEX_ATTRIB_ARRAY_BUFFER_BINDING => b.buffer,
        _ => {
            c.set_error(gl::INVALID_ENUM);
            return None;
        }
    };
    Some([v as f64, 0.0, 0.0, 0.0])
}

unsafe fn get_attrib<T>(index: u32, pname: u32, params: *mut T, convert: fn(f64) -> T) {
    with(|c, _| {
        if let Some(v) = attrib_query(c, index, pname) {
            let n = if pname == gl::CURRENT_VERTEX_ATTRIB { 4 } else { 1 };
            if !params.is_null() {
                for (i, value) in v.iter().take(n).enumerate() {
                    write(params.add(i), convert(*value));
                }
            }
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetVertexAttribiv(index: u32, pname: u32, params: *mut i32) {
    get_attrib(index, pname, params, |v| v as i32);
}

#[no_mangle]
pub unsafe extern "C" fn glGetVertexAttribfv(index: u32, pname: u32, params: *mut f32) {
    get_attrib(index, pname, params, |v| v as f32);
}

#[no_mangle]
pub unsafe extern "C" fn glGetVertexAttribdv(index: u32, pname: u32, params: *mut f64) {
    get_attrib(index, pname, params, |v| v);
}

#[no_mangle]
pub unsafe extern "C" fn glGetVertexAttribIiv(index: u32, pname: u32, params: *mut i32) {
    get_attrib(index, pname, params, |v| v as i32);
}

#[no_mangle]
pub unsafe extern "C" fn glGetVertexAttribIuiv(index: u32, pname: u32, params: *mut u32) {
    get_attrib(index, pname, params, |v| v as u32);
}

#[no_mangle]
pub unsafe extern "C" fn glGetVertexAttribPointerv(index: u32, _pname: u32, pointer: *mut *const c_void) {
    with(|c, _| {
        if index as usize >= MAX_VERTEX_ATTRIBS {
            return c.set_error(gl::INVALID_VALUE);
        }
        let vao = c.vao();
        let binding = vao.bindings[vao.attribs[index as usize].binding as usize];
        write(pointer, binding.offset as *const c_void);
    });
}

// ---- current values ---------------------------------------------------------------------------

fn set_value(index: u32, value: AttribValue) {
    recordable(move |c, _| {
        if index as usize >= MAX_VERTEX_ATTRIBS {
            return c.set_error(gl::INVALID_VALUE);
        }
        c.state.attribs[index as usize] = value;
        // Attribute 0 provokes a vertex between glBegin and glEnd.
        if index == 0 && compat::in_begin(c) {
            let v = match value {
                AttribValue::Float(v) => v,
                AttribValue::Int(v) => v.map(|x| x as f32),
                AttribValue::Uint(v) => v.map(|x| x as f32),
            };
            compat::vertex(c, v);
        }
    });
}

fn floats(index: u32, v: &[f32]) {
    let mut out = [0.0, 0.0, 0.0, 1.0];
    out[..v.len()].copy_from_slice(v);
    set_value(index, AttribValue::Float(out));
}

fn ints(index: u32, v: &[i32]) {
    let mut out = [0, 0, 0, 1];
    out[..v.len()].copy_from_slice(v);
    set_value(index, AttribValue::Int(out));
}

fn uints(index: u32, v: &[u32]) {
    let mut out = [0, 0, 0, 1];
    out[..v.len()].copy_from_slice(v);
    set_value(index, AttribValue::Uint(out));
}

macro_rules! attrib_scalar {
    ($name:ident, $setter:ident, $ty:ty, $out:ty, $($a:ident),+) => {
        #[no_mangle]
        pub extern "C" fn $name(index: u32, $($a: $ty),+) {
            $setter(index, &[$($a as $out),+]);
        }
    };
}

macro_rules! attrib_vector {
    ($name:ident, $setter:ident, $ty:ty, $n:literal, $convert:expr) => {
        #[no_mangle]
        pub unsafe extern "C" fn $name(index: u32, v: *const $ty) {
            let a: [$ty; $n] = read_array(v);
            $setter(index, &a.map($convert));
        }
    };
}

attrib_scalar!(glVertexAttrib1f, floats, f32, f32, x);
attrib_scalar!(glVertexAttrib2f, floats, f32, f32, x, y);
attrib_scalar!(glVertexAttrib3f, floats, f32, f32, x, y, z);
attrib_scalar!(glVertexAttrib4f, floats, f32, f32, x, y, z, w);
attrib_scalar!(glVertexAttrib1d, floats, f64, f32, x);
attrib_scalar!(glVertexAttrib2d, floats, f64, f32, x, y);
attrib_scalar!(glVertexAttrib3d, floats, f64, f32, x, y, z);
attrib_scalar!(glVertexAttrib4d, floats, f64, f32, x, y, z, w);
attrib_scalar!(glVertexAttrib1s, floats, i16, f32, x);
attrib_scalar!(glVertexAttrib2s, floats, i16, f32, x, y);
attrib_scalar!(glVertexAttrib3s, floats, i16, f32, x, y, z);
attrib_scalar!(glVertexAttrib4s, floats, i16, f32, x, y, z, w);
attrib_vector!(glVertexAttrib1fv, floats, f32, 1, |v| v);
attrib_vector!(glVertexAttrib2fv, floats, f32, 2, |v| v);
attrib_vector!(glVertexAttrib3fv, floats, f32, 3, |v| v);
attrib_vector!(glVertexAttrib4fv, floats, f32, 4, |v| v);
attrib_vector!(glVertexAttrib1dv, floats, f64, 1, |v| v as f32);
attrib_vector!(glVertexAttrib2dv, floats, f64, 2, |v| v as f32);
attrib_vector!(glVertexAttrib3dv, floats, f64, 3, |v| v as f32);
attrib_vector!(glVertexAttrib4dv, floats, f64, 4, |v| v as f32);
attrib_vector!(glVertexAttrib1sv, floats, i16, 1, |v| v as f32);
attrib_vector!(glVertexAttrib2sv, floats, i16, 2, |v| v as f32);
attrib_vector!(glVertexAttrib3sv, floats, i16, 3, |v| v as f32);
attrib_vector!(glVertexAttrib4sv, floats, i16, 4, |v| v as f32);
attrib_vector!(glVertexAttrib4bv, floats, i8, 4, |v| v as f32);
attrib_vector!(glVertexAttrib4iv, floats, i32, 4, |v| v as f32);
attrib_vector!(glVertexAttrib4ubv, floats, u8, 4, |v| v as f32);
attrib_vector!(glVertexAttrib4usv, floats, u16, 4, |v| v as f32);
attrib_vector!(glVertexAttrib4uiv, floats, u32, 4, |v| v as f32);
attrib_vector!(glVertexAttrib4Nbv, floats, i8, 4, |v| (v as f32 / 127.0).max(-1.0));
attrib_vector!(glVertexAttrib4Nsv, floats, i16, 4, |v| (v as f32 / 32767.0).max(-1.0));
attrib_vector!(glVertexAttrib4Niv, floats, i32, 4, |v| (v as f64 / i32::MAX as f64).max(-1.0) as f32);
attrib_vector!(glVertexAttrib4Nubv, floats, u8, 4, |v| v as f32 / 255.0);
attrib_vector!(glVertexAttrib4Nusv, floats, u16, 4, |v| v as f32 / 65535.0);
attrib_vector!(glVertexAttrib4Nuiv, floats, u32, 4, |v| (v as f64 / u32::MAX as f64) as f32);

#[no_mangle]
pub extern "C" fn glVertexAttrib4Nub(index: u32, x: u8, y: u8, z: u8, w: u8) {
    floats(index, &[x, y, z, w].map(|v| v as f32 / 255.0));
}

attrib_scalar!(glVertexAttribI1i, ints, i32, i32, x);
attrib_scalar!(glVertexAttribI2i, ints, i32, i32, x, y);
attrib_scalar!(glVertexAttribI3i, ints, i32, i32, x, y, z);
attrib_scalar!(glVertexAttribI4i, ints, i32, i32, x, y, z, w);
attrib_scalar!(glVertexAttribI1ui, uints, u32, u32, x);
attrib_scalar!(glVertexAttribI2ui, uints, u32, u32, x, y);
attrib_scalar!(glVertexAttribI3ui, uints, u32, u32, x, y, z);
attrib_scalar!(glVertexAttribI4ui, uints, u32, u32, x, y, z, w);
attrib_vector!(glVertexAttribI1iv, ints, i32, 1, |v| v);
attrib_vector!(glVertexAttribI2iv, ints, i32, 2, |v| v);
attrib_vector!(glVertexAttribI3iv, ints, i32, 3, |v| v);
attrib_vector!(glVertexAttribI4iv, ints, i32, 4, |v| v);
attrib_vector!(glVertexAttribI1uiv, uints, u32, 1, |v| v);
attrib_vector!(glVertexAttribI2uiv, uints, u32, 2, |v| v);
attrib_vector!(glVertexAttribI3uiv, uints, u32, 3, |v| v);
attrib_vector!(glVertexAttribI4uiv, uints, u32, 4, |v| v);
attrib_vector!(glVertexAttribI4bv, ints, i8, 4, |v| v as i32);
attrib_vector!(glVertexAttribI4sv, ints, i16, 4, |v| v as i32);
attrib_vector!(glVertexAttribI4ubv, uints, u8, 4, |v| v as u32);
attrib_vector!(glVertexAttribI4usv, uints, u16, 4, |v| v as u32);

/// Unpacks a `glVertexAttribP*` / `glVertexP*` value.
pub(crate) fn unpack_packed(ty: u32, normalized: bool, v: u32) -> [f32; 4] {
    match ty {
        gl::UNSIGNED_INT_2_10_10_10_REV => {
            let c = [v & 1023, (v >> 10) & 1023, (v >> 20) & 1023, v >> 30];
            std::array::from_fn(|i| {
                let max = if i < 3 { 1023.0 } else { 3.0 };
                if normalized {
                    c[i] as f32 / max
                } else {
                    c[i] as f32
                }
            })
        }
        gl::INT_2_10_10_10_REV => {
            let c = [
                ((v << 22) as i32) >> 22,
                ((v << 12) as i32) >> 22,
                ((v << 2) as i32) >> 22,
                (v as i32) >> 30,
            ];
            std::array::from_fn(|i| {
                let max = if i < 3 { 511.0 } else { 1.0 };
                if normalized {
                    (c[i] as f32 / max).max(-1.0)
                } else {
                    c[i] as f32
                }
            })
        }
        gl::UNSIGNED_INT_10F_11F_11F_REV => {
            // Widen each small float through a half float.
            let r = half_to_f32((((v & 0x7FF) as u16) << 4).min(0x7BFF));
            let g = half_to_f32(((((v >> 11) & 0x7FF) as u16) << 4).min(0x7BFF));
            let b = half_to_f32((((v >> 22) as u16) << 5).min(0x7BFF));
            [r, g, b, 1.0]
        }
        _ => [0.0, 0.0, 0.0, 1.0],
    }
}

macro_rules! attrib_packed {
    ($name:ident, $n:literal) => {
        #[no_mangle]
        pub extern "C" fn $name(index: u32, ty: u32, normalized: u8, value: u32) {
            floats(index, &unpack_packed(ty, normalized != 0, value)[..$n]);
        }
    };
}

macro_rules! attrib_packed_vector {
    ($name:ident, $n:literal) => {
        #[no_mangle]
        pub unsafe extern "C" fn $name(index: u32, ty: u32, normalized: u8, value: *const u32) {
            let [v] = read_array::<u32, 1>(value);
            floats(index, &unpack_packed(ty, normalized != 0, v)[..$n]);
        }
    };
}

attrib_packed!(glVertexAttribP1ui, 1);
attrib_packed!(glVertexAttribP2ui, 2);
attrib_packed!(glVertexAttribP3ui, 3);
attrib_packed!(glVertexAttribP4ui, 4);
attrib_packed_vector!(glVertexAttribP1uiv, 1);
attrib_packed_vector!(glVertexAttribP2uiv, 2);
attrib_packed_vector!(glVertexAttribP3uiv, 3);
attrib_packed_vector!(glVertexAttribP4uiv, 4);
