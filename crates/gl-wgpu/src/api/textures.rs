//! Textures and sampler objects.

use std::ffi::c_void;

use super::{recordable, with, write};
use crate::consts as gl;
use crate::context::{self, Context, Shared};
use crate::framebuffer::Attachment;
use crate::objects::read_names;
use crate::state::MAX_TEXTURE_UNITS;
use crate::texture::{self, SamplerObject, SamplerParams, Texture};
use crate::transfer;

#[no_mangle]
pub unsafe extern "C" fn glGenTextures(n: i32, textures: *mut u32) {
    with(|_, s| s.textures.gen_into(n, textures));
}

#[no_mangle]
pub unsafe extern "C" fn glCreateTextures(target: u32, n: i32, textures: *mut u32) {
    with(|c, s| {
        if texture::target_index(target).is_none() {
            return c.set_error(gl::INVALID_ENUM);
        }
        s.textures.gen_into(n, textures);
        for name in read_names(n, textures) {
            s.textures.insert(name, Texture::new(target));
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glDeleteTextures(n: i32, textures: *const u32) {
    let names = read_names(n, textures);
    with(|c, s| {
        for name in names.into_iter().filter(|&n| n != 0) {
            if s.textures.remove(name).is_none() {
                continue;
            }
            for unit in c.state.textures.iter_mut() {
                unit.iter_mut().filter(|t| **t == name).for_each(|t| *t = 0);
            }
            // Deletion detaches from the bound framebuffers.
            for fbo_name in [c.state.draw_fbo, c.state.read_fbo] {
                if let Some(fbo) = c.fbos.get_mut(fbo_name) {
                    for a in fbo.color.iter_mut().chain([&mut fbo.depth, &mut fbo.stencil]) {
                        if matches!(a, Attachment::Texture { name: n, .. } if *n == name) {
                            *a = Attachment::None;
                        }
                    }
                }
            }
        }
        c.caches.forget_textures();
    });
}

#[no_mangle]
pub extern "C" fn glIsTexture(texture: u32) -> u8 {
    context::with(0, |_, s| s.textures.get(texture).is_some_and(|t| t.target != 0) as u8)
}

fn bind(c: &mut Context, s: &mut Shared, unit: usize, target: u32, name: u32) {
    let Some(slot) = texture::target_index(target) else {
        return c.set_error(gl::INVALID_ENUM);
    };
    if name != 0 {
        let tex = s.textures.get_or_create(name, Texture::default);
        if tex.target == 0 {
            tex.target = target;
        } else if texture::target_index(tex.target) != Some(slot) {
            return c.set_error(gl::INVALID_OPERATION);
        }
    }
    c.state.textures[unit][slot] = name;
}

#[no_mangle]
pub extern "C" fn glBindTexture(target: u32, texture: u32) {
    recordable(move |c, s| bind(c, s, c.state.active_texture, target, texture));
}

#[no_mangle]
pub extern "C" fn glBindTextureUnit(unit: u32, texture: u32) {
    with(|c, s| {
        let unit = unit as usize;
        if unit >= MAX_TEXTURE_UNITS {
            return c.set_error(gl::INVALID_VALUE);
        }
        if texture == 0 {
            c.state.textures[unit] = Default::default();
            return;
        }
        match s.textures.get(texture).map(|t| t.target) {
            Some(target) if target != 0 => bind(c, s, unit, target, texture),
            _ => c.set_error(gl::INVALID_OPERATION),
        }
    });
}

#[no_mangle]
pub extern "C" fn glActiveTexture(texture: u32) {
    recordable(move |c, _| {
        let unit = texture.wrapping_sub(gl::TEXTURE0) as usize;
        if unit >= MAX_TEXTURE_UNITS {
            return c.set_error(gl::INVALID_ENUM);
        }
        c.state.active_texture = unit;
    });
}

// ---- parameters -------------------------------------------------------------------------------

/// Applies a texture parameter given as floating point values.
fn parameter(c: &mut Context, s: &mut Shared, target: u32, pname: u32, values: &[f64]) {
    let Some(name) = transfer::bound_texture(c, target) else {
        return;
    };
    let Some(tex) = s.textures.get_mut(name) else {
        return;
    };
    let v = values.first().copied().unwrap_or(0.0);
    match pname {
        gl::TEXTURE_BASE_LEVEL | gl::TEXTURE_MAX_LEVEL if v < 0.0 => c.set_error(gl::INVALID_VALUE),
        gl::TEXTURE_BASE_LEVEL => tex.base_level = v as i32,
        gl::TEXTURE_MAX_LEVEL => tex.max_level = v as i32,
        gl::TEXTURE_SWIZZLE_R => tex.swizzle[0] = v as u32,
        gl::TEXTURE_SWIZZLE_G => tex.swizzle[1] = v as u32,
        gl::TEXTURE_SWIZZLE_B => tex.swizzle[2] = v as u32,
        gl::TEXTURE_SWIZZLE_A => tex.swizzle[3] = v as u32,
        gl::TEXTURE_SWIZZLE_RGBA => {
            for (i, v) in values.iter().take(4).enumerate() {
                tex.swizzle[i] = *v as u32;
            }
        }
        gl::DEPTH_STENCIL_TEXTURE_MODE => tex.depth_stencil_mode = v as u32,
        gl::GENERATE_MIPMAP => tex.auto_mipmap = v != 0.0,
        gl::TEXTURE_PRIORITY | gl::DEPTH_TEXTURE_MODE => {}
        _ => {
            if !tex.params.set(pname, values) {
                c.set_error(gl::INVALID_ENUM);
            }
        }
    }
}

fn record_parameter(target: u32, pname: u32, values: [f64; 4], n: usize) {
    recordable(move |c, s| parameter(c, s, target, pname, &values[..n]));
}

fn vector_length(pname: u32) -> usize {
    if matches!(pname, gl::TEXTURE_BORDER_COLOR | gl::TEXTURE_SWIZZLE_RGBA) {
        4
    } else {
        1
    }
}

/// Integer border colors are normalized unless given with the `I` entry points.
fn from_int(pname: u32, v: i32) -> f64 {
    if pname == gl::TEXTURE_BORDER_COLOR {
        (2.0 * v as f64 + 1.0) / u32::MAX as f64
    } else {
        v as f64
    }
}

unsafe fn values_of<T: Copy + Default>(pname: u32, params: *const T, convert: impl Fn(T) -> f64) -> ([f64; 4], usize) {
    let n = vector_length(pname);
    let mut out = [0.0; 4];
    if !params.is_null() {
        for (i, v) in out.iter_mut().enumerate().take(n) {
            *v = convert(params.add(i).read_unaligned());
        }
    }
    (out, n)
}

#[no_mangle]
pub extern "C" fn glTexParameteri(target: u32, pname: u32, param: i32) {
    record_parameter(target, pname, [param as f64, 0.0, 0.0, 0.0], 1);
}

#[no_mangle]
pub extern "C" fn glTexParameterf(target: u32, pname: u32, param: f32) {
    record_parameter(target, pname, [param as f64, 0.0, 0.0, 0.0], 1);
}

#[no_mangle]
pub unsafe extern "C" fn glTexParameteriv(target: u32, pname: u32, params: *const i32) {
    let (values, n) = values_of(pname, params, |v| from_int(pname, v));
    record_parameter(target, pname, values, n);
}

#[no_mangle]
pub unsafe extern "C" fn glTexParameterfv(target: u32, pname: u32, params: *const f32) {
    let (values, n) = values_of(pname, params, f64::from);
    record_parameter(target, pname, values, n);
}

#[no_mangle]
pub unsafe extern "C" fn glTexParameterIiv(target: u32, pname: u32, params: *const i32) {
    let (values, n) = values_of(pname, params, f64::from);
    record_parameter(target, pname, values, n);
}

#[no_mangle]
pub unsafe extern "C" fn glTexParameterIuiv(target: u32, pname: u32, params: *const u32) {
    let (values, n) = values_of(pname, params, f64::from);
    record_parameter(target, pname, values, n);
}

fn query(c: &mut Context, s: &mut Shared, target: u32, pname: u32) -> Option<[f64; 4]> {
    let name = transfer::bound_texture(c, target)?;
    let tex = s.textures.get(name)?;
    let one = |v: f64| Some([v, 0.0, 0.0, 0.0]);
    let v = match pname {
        gl::TEXTURE_BASE_LEVEL => one(tex.base_level.into()),
        gl::TEXTURE_MAX_LEVEL => one(tex.max_level.into()),
        gl::TEXTURE_SWIZZLE_R => one(tex.swizzle[0].into()),
        gl::TEXTURE_SWIZZLE_G => one(tex.swizzle[1].into()),
        gl::TEXTURE_SWIZZLE_B => one(tex.swizzle[2].into()),
        gl::TEXTURE_SWIZZLE_A => one(tex.swizzle[3].into()),
        gl::TEXTURE_SWIZZLE_RGBA => Some(tex.swizzle.map(f64::from)),
        gl::TEXTURE_IMMUTABLE_FORMAT => one(0.0),
        gl::DEPTH_STENCIL_TEXTURE_MODE => one(tex.depth_stencil_mode.into()),
        gl::GENERATE_MIPMAP => one(tex.auto_mipmap as u32 as f64),
        _ => tex.params.get(pname),
    };
    if v.is_none() {
        c.set_error(gl::INVALID_ENUM);
    }
    v
}

unsafe fn store_parameter<T>(pname: u32, params: *mut T, value: Option<[f64; 4]>, convert: impl Fn(f64) -> T) {
    if let (Some(v), false) = (value, params.is_null()) {
        for (i, x) in v.iter().take(vector_length(pname)).enumerate() {
            write(params.add(i), convert(*x));
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn glGetTexParameteriv(target: u32, pname: u32, params: *mut i32) {
    with(|c, s| {
        let v = query(c, s, target, pname);
        store_parameter(pname, params, v, |x| {
            if pname == gl::TEXTURE_BORDER_COLOR {
                (x * i32::MAX as f64) as i32
            } else {
                x.round() as i32
            }
        });
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetTexParameterfv(target: u32, pname: u32, params: *mut f32) {
    with(|c, s| {
        let v = query(c, s, target, pname);
        store_parameter(pname, params, v, |x| x as f32);
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetTexParameterIiv(target: u32, pname: u32, params: *mut i32) {
    with(|c, s| {
        let v = query(c, s, target, pname);
        store_parameter(pname, params, v, |x| x as i32);
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetTexParameterIuiv(target: u32, pname: u32, params: *mut u32) {
    with(|c, s| {
        let v = query(c, s, target, pname);
        store_parameter(pname, params, v, |x| x as u32);
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetTexLevelParameteriv(target: u32, level: i32, pname: u32, params: *mut i32) {
    with(|c, s| {
        if let Some(v) = transfer::level_parameter(c, s, target, level, pname) {
            write(params, v as i32);
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetTexLevelParameterfv(target: u32, level: i32, pname: u32, params: *mut f32) {
    with(|c, s| {
        if let Some(v) = transfer::level_parameter(c, s, target, level, pname) {
            write(params, v as f32);
        }
    });
}

// ---- images -----------------------------------------------------------------------------------

#[no_mangle]
pub unsafe extern "C" fn glTexImage1D(
    target: u32,
    level: i32,
    internal: i32,
    width: i32,
    border: i32,
    format: u32,
    ty: u32,
    pixels: *const c_void,
) {
    with(|c, s| {
        transfer::tex_image(c, s, target, level, internal as u32, (width, 1, 1), border, (format, ty), pixels.cast(), 1)
    });
}

#[no_mangle]
pub unsafe extern "C" fn glTexImage2D(
    target: u32,
    level: i32,
    internal: i32,
    width: i32,
    height: i32,
    border: i32,
    format: u32,
    ty: u32,
    pixels: *const c_void,
) {
    with(|c, s| {
        let size = (width, height, 1);
        transfer::tex_image(c, s, target, level, internal as u32, size, border, (format, ty), pixels.cast(), 2)
    });
}

#[no_mangle]
pub unsafe extern "C" fn glTexImage3D(
    target: u32,
    level: i32,
    internal: i32,
    width: i32,
    height: i32,
    depth: i32,
    border: i32,
    format: u32,
    ty: u32,
    pixels: *const c_void,
) {
    with(|c, s| {
        let size = (width, height, depth);
        transfer::tex_image(c, s, target, level, internal as u32, size, border, (format, ty), pixels.cast(), 3)
    });
}

#[no_mangle]
pub unsafe extern "C" fn glTexSubImage1D(
    target: u32,
    level: i32,
    xoffset: i32,
    width: i32,
    format: u32,
    ty: u32,
    pixels: *const c_void,
) {
    with(|c, s| {
        transfer::tex_sub_image(c, s, target, level, (xoffset, 0, 0), (width, 1, 1), (format, ty), pixels.cast(), 1)
    });
}

#[no_mangle]
pub unsafe extern "C" fn glTexSubImage2D(
    target: u32,
    level: i32,
    xoffset: i32,
    yoffset: i32,
    width: i32,
    height: i32,
    format: u32,
    ty: u32,
    pixels: *const c_void,
) {
    with(|c, s| {
        let offset = (xoffset, yoffset, 0);
        transfer::tex_sub_image(c, s, target, level, offset, (width, height, 1), (format, ty), pixels.cast(), 2)
    });
}

#[no_mangle]
pub unsafe extern "C" fn glTexSubImage3D(
    target: u32,
    level: i32,
    xoffset: i32,
    yoffset: i32,
    zoffset: i32,
    width: i32,
    height: i32,
    depth: i32,
    format: u32,
    ty: u32,
    pixels: *const c_void,
) {
    with(|c, s| {
        let offset = (xoffset, yoffset, zoffset);
        transfer::tex_sub_image(c, s, target, level, offset, (width, height, depth), (format, ty), pixels.cast(), 3)
    });
}

#[no_mangle]
pub unsafe extern "C" fn glCompressedTexImage1D(
    _target: u32,
    _level: i32,
    _internal: u32,
    _width: i32,
    _border: i32,
    _image_size: i32,
    _data: *const c_void,
) {
    with(|c, _| c.set_error(gl::INVALID_ENUM));
}

#[no_mangle]
pub unsafe extern "C" fn glCompressedTexImage2D(
    target: u32,
    level: i32,
    internal: u32,
    width: i32,
    height: i32,
    _border: i32,
    image_size: i32,
    data: *const c_void,
) {
    with(|c, s| {
        transfer::compressed_tex_image(c, s, target, level, internal, (width, height, 1), image_size, data.cast())
    });
}

#[no_mangle]
pub unsafe extern "C" fn glCompressedTexImage3D(
    target: u32,
    level: i32,
    internal: u32,
    width: i32,
    height: i32,
    depth: i32,
    _border: i32,
    image_size: i32,
    data: *const c_void,
) {
    with(|c, s| {
        transfer::compressed_tex_image(c, s, target, level, internal, (width, height, depth), image_size, data.cast())
    });
}

#[no_mangle]
pub unsafe extern "C" fn glCompressedTexSubImage1D(
    _target: u32,
    _level: i32,
    _xoffset: i32,
    _width: i32,
    _format: u32,
    _image_size: i32,
    _data: *const c_void,
) {
    with(|c, _| c.set_error(gl::INVALID_ENUM));
}

#[no_mangle]
pub unsafe extern "C" fn glCompressedTexSubImage2D(
    target: u32,
    level: i32,
    xoffset: i32,
    yoffset: i32,
    width: i32,
    height: i32,
    _format: u32,
    image_size: i32,
    data: *const c_void,
) {
    with(|c, s| {
        let offset = (xoffset, yoffset, 0);
        transfer::compressed_tex_sub_image(c, s, target, level, offset, (width, height, 1), image_size, data.cast())
    });
}

#[no_mangle]
pub unsafe extern "C" fn glCompressedTexSubImage3D(
    target: u32,
    level: i32,
    xoffset: i32,
    yoffset: i32,
    zoffset: i32,
    width: i32,
    height: i32,
    depth: i32,
    _format: u32,
    image_size: i32,
    data: *const c_void,
) {
    with(|c, s| {
        let offset = (xoffset, yoffset, zoffset);
        transfer::compressed_tex_sub_image(c, s, target, level, offset, (width, height, depth), image_size, data.cast())
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetCompressedTexImage(_target: u32, _level: i32, _img: *mut c_void) {
    with(|c, _| c.set_error(gl::INVALID_OPERATION));
}

#[no_mangle]
pub extern "C" fn glCopyTexImage1D(target: u32, level: i32, internal: u32, x: i32, y: i32, width: i32, border: i32) {
    recordable(move |c, s| transfer::copy_tex_image(c, s, target, level, internal, (x, y, width, 1), border));
}

#[no_mangle]
pub extern "C" fn glCopyTexImage2D(target: u32, level: i32, internal: u32, x: i32, y: i32, width: i32, height: i32, border: i32) {
    recordable(move |c, s| transfer::copy_tex_image(c, s, target, level, internal, (x, y, width, height), border));
}

#[no_mangle]
pub extern "C" fn glCopyTexSubImage1D(target: u32, level: i32, xoffset: i32, x: i32, y: i32, width: i32) {
    recordable(move |c, s| transfer::copy_tex_sub_image(c, s, target, level, (xoffset, 0, 0), (x, y, width, 1)));
}

#[no_mangle]
pub extern "C" fn glCopyTexSubImage2D(
    target: u32,
    level: i32,
    xoffset: i32,
    yoffset: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    recordable(move |c, s| {
        transfer::copy_tex_sub_image(c, s, target, level, (xoffset, yoffset, 0), (x, y, width, height))
    });
}

#[no_mangle]
pub extern "C" fn glCopyTexSubImage3D(
    target: u32,
    level: i32,
    xoffset: i32,
    yoffset: i32,
    zoffset: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    recordable(move |c, s| {
        transfer::copy_tex_sub_image(c, s, target, level, (xoffset, yoffset, zoffset), (x, y, width, height))
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetTexImage(target: u32, level: i32, format: u32, ty: u32, pixels: *mut c_void) {
    with(|c, s| transfer::get_tex_image(c, s, target, level, (format, ty), pixels.cast()));
}

#[no_mangle]
pub extern "C" fn glGenerateMipmap(target: u32) {
    recordable(move |c, s| transfer::generate_mipmap(c, s, target));
}

#[no_mangle]
pub extern "C" fn glTexBuffer(target: u32, internal: u32, buffer: u32) {
    with(|c, s| {
        if target != gl::TEXTURE_BUFFER {
            return c.set_error(gl::INVALID_ENUM);
        }
        transfer::tex_buffer(c, s, internal, buffer);
    });
}

#[no_mangle]
pub extern "C" fn glTexStorage1D(target: u32, levels: i32, internal: u32, width: i32) {
    with(|c, s| transfer::tex_storage(c, s, target, levels, internal, (width, 1, 1), 1));
}

#[no_mangle]
pub extern "C" fn glTexStorage2D(target: u32, levels: i32, internal: u32, width: i32, height: i32) {
    with(|c, s| transfer::tex_storage(c, s, target, levels, internal, (width, height, 1), 1));
}

#[no_mangle]
pub extern "C" fn glTexStorage3D(target: u32, levels: i32, internal: u32, width: i32, height: i32, depth: i32) {
    with(|c, s| transfer::tex_storage(c, s, target, levels, internal, (width, height, depth), 1));
}

#[no_mangle]
pub extern "C" fn glTexImage2DMultisample(target: u32, samples: i32, internal: u32, width: i32, height: i32, _fixed: u8) {
    with(|c, s| transfer::tex_storage(c, s, target, 1, internal, (width, height, 1), samples.max(2)));
}

#[no_mangle]
pub extern "C" fn glTexImage3DMultisample(
    target: u32,
    samples: i32,
    internal: u32,
    width: i32,
    height: i32,
    depth: i32,
    _fixed: u8,
) {
    with(|c, s| transfer::tex_storage(c, s, target, 1, internal, (width, height, depth), samples.max(2)));
}

// ---- samplers ---------------------------------------------------------------------------------

#[no_mangle]
pub unsafe extern "C" fn glGenSamplers(count: i32, samplers: *mut u32) {
    with(|_, s| {
        s.samplers.gen_into(count, samplers);
        for name in read_names(count, samplers) {
            s.samplers.insert(name, SamplerObject::default());
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glDeleteSamplers(count: i32, samplers: *const u32) {
    let names = read_names(count, samplers);
    with(|c, s| {
        for name in names.into_iter().filter(|&n| n != 0) {
            s.samplers.remove(name);
            c.state.samplers.iter_mut().filter(|x| **x == name).for_each(|x| *x = 0);
        }
    });
}

#[no_mangle]
pub extern "C" fn glIsSampler(sampler: u32) -> u8 {
    context::with(0, |_, s| s.samplers.contains(sampler) as u8)
}

#[no_mangle]
pub extern "C" fn glBindSampler(unit: u32, sampler: u32) {
    recordable(move |c, s| {
        if unit as usize >= MAX_TEXTURE_UNITS {
            return c.set_error(gl::INVALID_VALUE);
        }
        if sampler != 0 && !s.samplers.contains(sampler) {
            return c.set_error(gl::INVALID_OPERATION);
        }
        c.state.samplers[unit as usize] = sampler;
    });
}

fn sampler_parameter(sampler: u32, pname: u32, values: [f64; 4], n: usize) {
    with(|c, s| {
        let Some(object) = s.samplers.get_mut(sampler) else {
            return c.set_error(gl::INVALID_OPERATION);
        };
        if !object.params.set(pname, &values[..n]) {
            c.set_error(gl::INVALID_ENUM);
        }
    });
}

#[no_mangle]
pub extern "C" fn glSamplerParameteri(sampler: u32, pname: u32, param: i32) {
    sampler_parameter(sampler, pname, [param as f64, 0.0, 0.0, 0.0], 1);
}

#[no_mangle]
pub extern "C" fn glSamplerParameterf(sampler: u32, pname: u32, param: f32) {
    sampler_parameter(sampler, pname, [param as f64, 0.0, 0.0, 0.0], 1);
}

#[no_mangle]
pub unsafe extern "C" fn glSamplerParameteriv(sampler: u32, pname: u32, params: *const i32) {
    let (values, n) = values_of(pname, params, |v| from_int(pname, v));
    sampler_parameter(sampler, pname, values, n);
}

#[no_mangle]
pub unsafe extern "C" fn glSamplerParameterfv(sampler: u32, pname: u32, params: *const f32) {
    let (values, n) = values_of(pname, params, f64::from);
    sampler_parameter(sampler, pname, values, n);
}

#[no_mangle]
pub unsafe extern "C" fn glSamplerParameterIiv(sampler: u32, pname: u32, params: *const i32) {
    let (values, n) = values_of(pname, params, f64::from);
    sampler_parameter(sampler, pname, values, n);
}

#[no_mangle]
pub unsafe extern "C" fn glSamplerParameterIuiv(sampler: u32, pname: u32, params: *const u32) {
    let (values, n) = values_of(pname, params, f64::from);
    sampler_parameter(sampler, pname, values, n);
}

fn sampler_query(c: &mut Context, s: &Shared, sampler: u32, pname: u32) -> Option<[f64; 4]> {
    let Some(params): Option<&SamplerParams> = s.samplers.get(sampler).map(|o| &o.params) else {
        c.set_error(gl::INVALID_OPERATION);
        return None;
    };
    let v = params.get(pname);
    if v.is_none() {
        c.set_error(gl::INVALID_ENUM);
    }
    v
}

#[no_mangle]
pub unsafe extern "C" fn glGetSamplerParameteriv(sampler: u32, pname: u32, params: *mut i32) {
    with(|c, s| {
        let v = sampler_query(c, s, sampler, pname);
        store_parameter(pname, params, v, |x| x.round() as i32);
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetSamplerParameterfv(sampler: u32, pname: u32, params: *mut f32) {
    with(|c, s| {
        let v = sampler_query(c, s, sampler, pname);
        store_parameter(pname, params, v, |x| x as f32);
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetSamplerParameterIiv(sampler: u32, pname: u32, params: *mut i32) {
    glGetSamplerParameteriv(sampler, pname, params);
}

#[no_mangle]
pub unsafe extern "C" fn glGetSamplerParameterIuiv(sampler: u32, pname: u32, params: *mut u32) {
    with(|c, s| {
        let v = sampler_query(c, s, sampler, pname);
        store_parameter(pname, params, v, |x| x as u32);
    });
}

#[no_mangle]
pub unsafe extern "C" fn glPrioritizeTextures(_n: i32, _textures: *const u32, _priorities: *const f32) {}

#[no_mangle]
pub unsafe extern "C" fn glAreTexturesResident(n: i32, _textures: *const u32, residences: *mut u8) -> u8 {
    for i in 0..n.max(0) as usize {
        if !residences.is_null() {
            write(residences.add(i), 1);
        }
    }
    1
}
