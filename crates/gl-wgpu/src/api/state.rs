//! Capabilities, fixed pipeline state, pixel store, queries of state and strings.

use std::ffi::{c_char, c_void};

use super::{recordable, with, write};
use crate::compat;
use crate::consts as gl;
use crate::context::{self, Context};
use crate::get::{self, Value};
use crate::program::ShaderProgramObject;

fn set_cap(c: &mut Context, cap: u32, on: bool) {
    if compat::set_cap(c, cap, on) {
        return;
    }
    let e = &mut c.state.enables;
    let flag = match cap {
        gl::BLEND => {
            c.state.blend_enabled = if on { 0xFF } else { 0 };
            return;
        }
        gl::CULL_FACE => &mut e.cull_face,
        gl::DEPTH_TEST => &mut e.depth_test,
        gl::STENCIL_TEST => &mut e.stencil_test,
        gl::SCISSOR_TEST => &mut e.scissor_test,
        gl::POLYGON_OFFSET_FILL => &mut e.polygon_offset_fill,
        gl::POLYGON_OFFSET_LINE => &mut e.polygon_offset_line,
        gl::POLYGON_OFFSET_POINT => &mut e.polygon_offset_point,
        gl::MULTISAMPLE => &mut e.multisample,
        gl::SAMPLE_ALPHA_TO_COVERAGE => &mut e.sample_alpha_to_coverage,
        gl::SAMPLE_COVERAGE => &mut e.sample_coverage,
        gl::SAMPLE_MASK => &mut e.sample_mask,
        gl::DEPTH_CLAMP => &mut e.depth_clamp,
        gl::FRAMEBUFFER_SRGB => &mut e.framebuffer_srgb,
        gl::PRIMITIVE_RESTART => &mut e.primitive_restart,
        gl::PRIMITIVE_RESTART_FIXED_INDEX => &mut e.primitive_restart_fixed,
        gl::PROGRAM_POINT_SIZE => &mut e.program_point_size,
        gl::COLOR_LOGIC_OP => &mut e.color_logic_op,
        gl::RASTERIZER_DISCARD => &mut e.rasterizer_discard,
        _ => {
            if on {
                e.other.insert(cap);
            } else {
                e.other.remove(&cap);
            }
            return;
        }
    };
    *flag = on;
}

pub(crate) fn is_enabled_cap(c: &Context, cap: u32) -> Option<bool> {
    if let Some(v) = compat::is_enabled(c, cap) {
        return Some(v);
    }
    let e = &c.state.enables;
    Some(match cap {
        gl::BLEND => c.state.blend_enabled & 1 != 0,
        gl::CULL_FACE => e.cull_face,
        gl::DEPTH_TEST => e.depth_test,
        gl::STENCIL_TEST => e.stencil_test,
        gl::SCISSOR_TEST => e.scissor_test,
        gl::POLYGON_OFFSET_FILL => e.polygon_offset_fill,
        gl::POLYGON_OFFSET_LINE => e.polygon_offset_line,
        gl::POLYGON_OFFSET_POINT => e.polygon_offset_point,
        gl::MULTISAMPLE => e.multisample,
        gl::SAMPLE_ALPHA_TO_COVERAGE => e.sample_alpha_to_coverage,
        gl::SAMPLE_COVERAGE => e.sample_coverage,
        gl::SAMPLE_MASK => e.sample_mask,
        gl::DEPTH_CLAMP => e.depth_clamp,
        gl::FRAMEBUFFER_SRGB => e.framebuffer_srgb,
        gl::PRIMITIVE_RESTART => e.primitive_restart,
        gl::PRIMITIVE_RESTART_FIXED_INDEX => e.primitive_restart_fixed,
        gl::PROGRAM_POINT_SIZE => e.program_point_size,
        gl::COLOR_LOGIC_OP => e.color_logic_op,
        gl::RASTERIZER_DISCARD => e.rasterizer_discard,
        gl::DITHER => e.other.contains(&cap),
        gl::LINE_SMOOTH | gl::POLYGON_SMOOTH | gl::TEXTURE_CUBE_MAP_SEAMLESS | gl::DEBUG_OUTPUT => e.other.contains(&cap),
        _ if (gl::CLIP_DISTANCE0..gl::CLIP_DISTANCE0 + 8).contains(&cap) => e.other.contains(&cap),
        _ => return None,
    })
}

#[no_mangle]
pub extern "C" fn glEnable(cap: u32) {
    recordable(move |c, _| set_cap(c, cap, true));
}

#[no_mangle]
pub extern "C" fn glDisable(cap: u32) {
    recordable(move |c, _| set_cap(c, cap, false));
}

#[no_mangle]
pub extern "C" fn glIsEnabled(cap: u32) -> u8 {
    context::with(0, |c, _| {
        is_enabled_cap(c, cap).unwrap_or_else(|| c.state.enables.other.contains(&cap)) as u8
    })
}

fn set_cap_indexed(c: &mut Context, cap: u32, index: u32, on: bool) {
    match cap {
        gl::BLEND if index < 8 => {
            if on {
                c.state.blend_enabled |= 1 << index;
            } else {
                c.state.blend_enabled &= !(1 << index);
            }
        }
        _ if index == 0 => set_cap(c, cap, on),
        _ => c.set_error(gl::INVALID_VALUE),
    }
}

#[no_mangle]
pub extern "C" fn glEnablei(cap: u32, index: u32) {
    recordable(move |c, _| set_cap_indexed(c, cap, index, true));
}

#[no_mangle]
pub extern "C" fn glDisablei(cap: u32, index: u32) {
    recordable(move |c, _| set_cap_indexed(c, cap, index, false));
}

#[no_mangle]
pub extern "C" fn glIsEnabledi(cap: u32, index: u32) -> u8 {
    context::with(0, |c, _| match cap {
        gl::BLEND => (index < 8 && c.state.blend_enabled & (1 << index) != 0) as u8,
        _ => is_enabled_cap(c, cap).unwrap_or(false) as u8,
    })
}

// ---- blending -------------------------------------------------------------------------------

fn for_buffers(c: &mut Context, index: Option<u32>, f: impl Fn(&mut crate::state::Blend)) {
    match index {
        None => c.state.blend.iter_mut().for_each(f),
        Some(i) => match c.state.blend.get_mut(i as usize) {
            Some(b) => f(b),
            None => c.set_error(gl::INVALID_VALUE),
        },
    }
}

fn blend_func(index: Option<u32>, [src_rgb, dst_rgb, src_alpha, dst_alpha]: [u32; 4]) {
    recordable(move |c, _| {
        for_buffers(c, index, |b| {
            b.src_rgb = src_rgb;
            b.dst_rgb = dst_rgb;
            b.src_alpha = src_alpha;
            b.dst_alpha = dst_alpha;
        })
    });
}

fn blend_equation(index: Option<u32>, eq_rgb: u32, eq_alpha: u32) {
    recordable(move |c, _| {
        for_buffers(c, index, |b| {
            b.eq_rgb = eq_rgb;
            b.eq_alpha = eq_alpha;
        })
    });
}

#[no_mangle]
pub extern "C" fn glBlendFunc(src: u32, dst: u32) {
    blend_func(None, [src, dst, src, dst]);
}

#[no_mangle]
pub extern "C" fn glBlendFuncSeparate(src_rgb: u32, dst_rgb: u32, src_alpha: u32, dst_alpha: u32) {
    blend_func(None, [src_rgb, dst_rgb, src_alpha, dst_alpha]);
}

#[no_mangle]
pub extern "C" fn glBlendFunci(buf: u32, src: u32, dst: u32) {
    blend_func(Some(buf), [src, dst, src, dst]);
}

#[no_mangle]
pub extern "C" fn glBlendFuncSeparatei(buf: u32, src_rgb: u32, dst_rgb: u32, src_alpha: u32, dst_alpha: u32) {
    blend_func(Some(buf), [src_rgb, dst_rgb, src_alpha, dst_alpha]);
}

#[no_mangle]
pub extern "C" fn glBlendEquation(mode: u32) {
    blend_equation(None, mode, mode);
}

#[no_mangle]
pub extern "C" fn glBlendEquationSeparate(mode_rgb: u32, mode_alpha: u32) {
    blend_equation(None, mode_rgb, mode_alpha);
}

#[no_mangle]
pub extern "C" fn glBlendEquationi(buf: u32, mode: u32) {
    blend_equation(Some(buf), mode, mode);
}

#[no_mangle]
pub extern "C" fn glBlendEquationSeparatei(buf: u32, mode_rgb: u32, mode_alpha: u32) {
    blend_equation(Some(buf), mode_rgb, mode_alpha);
}

#[no_mangle]
pub extern "C" fn glBlendColor(r: f32, g: f32, b: f32, a: f32) {
    recordable(move |c, _| c.state.blend_color = [r, g, b, a]);
}

#[no_mangle]
pub extern "C" fn glColorMask(r: u8, g: u8, b: u8, a: u8) {
    recordable(move |c, _| c.state.color_mask = [[r != 0, g != 0, b != 0, a != 0]; 8]);
}

#[no_mangle]
pub extern "C" fn glColorMaski(index: u32, r: u8, g: u8, b: u8, a: u8) {
    recordable(move |c, _| match c.state.color_mask.get_mut(index as usize) {
        Some(m) => *m = [r != 0, g != 0, b != 0, a != 0],
        None => c.set_error(gl::INVALID_VALUE),
    });
}

// ---- depth, stencil, scissor, viewport -------------------------------------------------------

#[no_mangle]
pub extern "C" fn glDepthFunc(func: u32) {
    recordable(move |c, _| c.state.depth_func = func);
}

#[no_mangle]
pub extern "C" fn glDepthMask(flag: u8) {
    recordable(move |c, _| c.state.depth_mask = flag != 0);
}

#[no_mangle]
pub extern "C" fn glDepthRange(near: f64, far: f64) {
    recordable(move |c, _| c.state.depth_range = [near.clamp(0.0, 1.0) as f32, far.clamp(0.0, 1.0) as f32]);
}

#[no_mangle]
pub extern "C" fn glDepthRangef(near: f32, far: f32) {
    recordable(move |c, _| c.state.depth_range = [near.clamp(0.0, 1.0), far.clamp(0.0, 1.0)]);
}

#[no_mangle]
pub extern "C" fn glClearColor(r: f32, g: f32, b: f32, a: f32) {
    recordable(move |c, _| c.state.clear_color = [r, g, b, a]);
}

#[no_mangle]
pub extern "C" fn glClearDepth(depth: f64) {
    recordable(move |c, _| c.state.clear_depth = depth.clamp(0.0, 1.0) as f32);
}

#[no_mangle]
pub extern "C" fn glClearDepthf(depth: f32) {
    recordable(move |c, _| c.state.clear_depth = depth.clamp(0.0, 1.0));
}

#[no_mangle]
pub extern "C" fn glClearStencil(value: i32) {
    recordable(move |c, _| c.state.clear_stencil = value);
}

fn stencil_faces(c: &mut Context, face: u32, f: impl Fn(&mut crate::state::Stencil)) {
    match face {
        gl::FRONT => f(&mut c.state.stencil_front),
        gl::BACK => f(&mut c.state.stencil_back),
        gl::FRONT_AND_BACK => {
            f(&mut c.state.stencil_front);
            f(&mut c.state.stencil_back);
        }
        _ => c.set_error(gl::INVALID_ENUM),
    }
}

#[no_mangle]
pub extern "C" fn glStencilFunc(func: u32, reference: i32, mask: u32) {
    glStencilFuncSeparate(gl::FRONT_AND_BACK, func, reference, mask);
}

#[no_mangle]
pub extern "C" fn glStencilFuncSeparate(face: u32, func: u32, reference: i32, mask: u32) {
    recordable(move |c, _| {
        stencil_faces(c, face, |s| {
            s.func = func;
            s.reference = reference;
            s.value_mask = mask;
        })
    });
}

#[no_mangle]
pub extern "C" fn glStencilMask(mask: u32) {
    glStencilMaskSeparate(gl::FRONT_AND_BACK, mask);
}

#[no_mangle]
pub extern "C" fn glStencilMaskSeparate(face: u32, mask: u32) {
    recordable(move |c, _| stencil_faces(c, face, |s| s.write_mask = mask));
}

#[no_mangle]
pub extern "C" fn glStencilOp(fail: u32, depth_fail: u32, pass: u32) {
    glStencilOpSeparate(gl::FRONT_AND_BACK, fail, depth_fail, pass);
}

#[no_mangle]
pub extern "C" fn glStencilOpSeparate(face: u32, fail: u32, depth_fail: u32, pass: u32) {
    recordable(move |c, _| {
        stencil_faces(c, face, |s| {
            s.fail = fail;
            s.depth_fail = depth_fail;
            s.pass = pass;
        })
    });
}

#[no_mangle]
pub extern "C" fn glScissor(x: i32, y: i32, width: i32, height: i32) {
    recordable(move |c, _| {
        if width < 0 || height < 0 {
            return c.set_error(gl::INVALID_VALUE);
        }
        c.state.scissor = [x, y, width, height];
    });
}

#[no_mangle]
pub extern "C" fn glViewport(x: i32, y: i32, width: i32, height: i32) {
    recordable(move |c, _| {
        if width < 0 || height < 0 {
            return c.set_error(gl::INVALID_VALUE);
        }
        c.state.viewport = [x, y, width, height];
    });
}

// ---- rasterization ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn glCullFace(mode: u32) {
    recordable(move |c, _| c.state.cull_face = mode);
}

#[no_mangle]
pub extern "C" fn glFrontFace(mode: u32) {
    recordable(move |c, _| c.state.front_face = mode);
}

#[no_mangle]
pub extern "C" fn glPolygonMode(_face: u32, mode: u32) {
    recordable(move |c, _| c.state.polygon_mode = mode);
}

#[no_mangle]
pub extern "C" fn glPolygonOffset(factor: f32, units: f32) {
    recordable(move |c, _| {
        c.state.polygon_offset_factor = factor;
        c.state.polygon_offset_units = units;
    });
}

#[no_mangle]
pub extern "C" fn glLineWidth(width: f32) {
    recordable(move |c, _| c.state.line_width = width);
}

#[no_mangle]
pub extern "C" fn glPointSize(size: f32) {
    recordable(move |c, _| c.state.point_size = size);
}

#[no_mangle]
pub extern "C" fn glLogicOp(op: u32) {
    recordable(move |c, _| c.state.logic_op = op);
}

#[no_mangle]
pub extern "C" fn glSampleMaski(index: u32, mask: u32) {
    recordable(move |c, _| {
        if index == 0 {
            c.state.sample_mask_value = mask;
        }
    });
}

#[no_mangle]
pub extern "C" fn glSampleCoverage(_value: f32, _invert: u8) {}

#[no_mangle]
pub extern "C" fn glMinSampleShading(_value: f32) {}

#[no_mangle]
pub extern "C" fn glProvokingVertex(_mode: u32) {}

#[no_mangle]
pub extern "C" fn glPrimitiveRestartIndex(index: u32) {
    recordable(move |c, _| c.state.restart_index = index);
}

#[no_mangle]
pub extern "C" fn glHint(_target: u32, _mode: u32) {}

#[no_mangle]
pub extern "C" fn glClampColor(_target: u32, _clamp: u32) {}

#[no_mangle]
pub extern "C" fn glPointParameterf(_pname: u32, _param: f32) {}

#[no_mangle]
pub extern "C" fn glPointParameteri(_pname: u32, _param: i32) {}

#[no_mangle]
pub unsafe extern "C" fn glPointParameterfv(_pname: u32, _params: *const f32) {}

#[no_mangle]
pub unsafe extern "C" fn glPointParameteriv(_pname: u32, _params: *const i32) {}

// ---- pixel store -----------------------------------------------------------------------------

fn pixel_store(c: &mut Context, pname: u32, value: i32) {
    let bool_value = value != 0;
    if matches!(pname, gl::UNPACK_ALIGNMENT | gl::PACK_ALIGNMENT) && !matches!(value, 1 | 2 | 4 | 8) {
        return c.set_error(gl::INVALID_VALUE);
    }
    if value < 0 {
        return c.set_error(gl::INVALID_VALUE);
    }
    let (unpack, pack) = (&mut c.state.unpack, &mut c.state.pack);
    match pname {
        gl::UNPACK_ALIGNMENT => unpack.alignment = value,
        gl::UNPACK_ROW_LENGTH => unpack.row_length = value,
        gl::UNPACK_IMAGE_HEIGHT => unpack.image_height = value,
        gl::UNPACK_SKIP_PIXELS => unpack.skip_pixels = value,
        gl::UNPACK_SKIP_ROWS => unpack.skip_rows = value,
        gl::UNPACK_SKIP_IMAGES => unpack.skip_images = value,
        gl::UNPACK_SWAP_BYTES => unpack.swap_bytes = bool_value,
        gl::PACK_ALIGNMENT => pack.alignment = value,
        gl::PACK_ROW_LENGTH => pack.row_length = value,
        gl::PACK_IMAGE_HEIGHT => pack.image_height = value,
        gl::PACK_SKIP_PIXELS => pack.skip_pixels = value,
        gl::PACK_SKIP_ROWS => pack.skip_rows = value,
        gl::PACK_SKIP_IMAGES => pack.skip_images = value,
        gl::PACK_SWAP_BYTES => pack.swap_bytes = bool_value,
        gl::UNPACK_LSB_FIRST | gl::PACK_LSB_FIRST => {}
        _ => c.set_error(gl::INVALID_ENUM),
    }
}

#[no_mangle]
pub extern "C" fn glPixelStorei(pname: u32, param: i32) {
    with(|c, _| pixel_store(c, pname, param));
}

#[no_mangle]
pub extern "C" fn glPixelStoref(pname: u32, param: f32) {
    with(|c, _| pixel_store(c, pname, param.round() as i32));
}

// ---- synchronization and errors --------------------------------------------------------------

#[no_mangle]
pub extern "C" fn glFlush() {
    with(|c, _| c.frame.submit());
}

#[no_mangle]
pub extern "C" fn glFinish() {
    with(|c, _| c.frame.finish());
}

// ---- compute ---------------------------------------------------------------------------------

/// Dispatches the current program's compute shader. `num_groups` are in workgroups; the
/// per-workgroup size comes from the shader's `local_size_*` layout qualifier.
#[no_mangle]
pub extern "C" fn glDispatchCompute(num_groups_x: u32, num_groups_y: u32, num_groups_z: u32) {
    with(|c, s| {
        let Some(pipeline) = compute_pipeline(c, s) else {
            return c.set_error(gl::INVALID_OPERATION);
        };
        c.frame.dispatch_compute(&pipeline, num_groups_x, num_groups_y, num_groups_z);
    });
}

/// Builds (or fetches from the program's cache) the compute pipeline for the current
/// program's compute shader. Returns `None` when no program / no compute shader exists.
fn compute_pipeline(c: &mut Context, s: &mut crate::context::Shared) -> Option<wgpu::ComputePipeline> {
    let program = c.state.program;
    if program == 0 {
        return None;
    }
    let gpu = c.gpu.clone();
    let Some(ShaderProgramObject::Program(p)) = s.programs.get_mut(program) else {
        return None;
    };
    let Some(exe) = p.exe.as_deref_mut() else {
        return None;
    };
    if exe.cs.is_none() {
        return None;
    }
    // One compute pipeline per program: the workgroup size lives in the shader source.
    if let Some(cached) = exe.compute_pipelines.get(&(0, 0, 0)) {
        return cached.clone();
    }
    let built = crate::draw::create_compute_pipeline(&gpu, exe);
    exe.compute_pipelines.insert((0, 0, 0), built.clone());
    built
}

#[no_mangle]
pub extern "C" fn glDispatchComputeIndirect(indirect: isize) {
    with(|c, s| {
        let Some(pipeline) = compute_pipeline(c, s) else {
            return c.set_error(gl::INVALID_OPERATION);
        };
        // `indirect` is a byte offset into the buffer bound to DISPATCH_INDIRECT_BUFFER;
        // the three u32 words there are the workgroup counts.
        let name = c.state.other_buffers.get(&gl::DISPATCH_INDIRECT_BUFFER).copied().unwrap_or(0);
        let Some(buffer) = s.buffers.get_mut(name) else {
            return c.set_error(gl::INVALID_OPERATION);
        };
        if indirect < 0 || indirect as usize + 12 > buffer.data.len() {
            return c.set_error(gl::INVALID_VALUE);
        }
        let (gpu_buffer, base) = buffer.realize(&mut c.frame);
        c.frame
            .dispatch_compute_indirect(&pipeline, &gpu_buffer, base + indirect as u64);
    });
}

#[no_mangle]
pub extern "C" fn glGetError() -> u32 {
    context::with(gl::NO_ERROR, |c, _| std::mem::replace(&mut c.error, gl::NO_ERROR))
}

#[no_mangle]
pub extern "C" fn glGetString(name: u32) -> *const u8 {
    context::with(std::ptr::null(), |c, _| get::string(c, name))
}

#[no_mangle]
pub extern "C" fn glGetStringi(name: u32, index: u32) -> *const u8 {
    context::with(std::ptr::null(), |c, _| get::string_i(c, name, index))
}

/// GL's conversion of a floating-point state value to an integer.
fn to_int(v: f64, normalized: bool) -> i64 {
    if normalized {
        ((v.clamp(-1.0, 1.0) * u32::MAX as f64 - 1.0) / 2.0).round() as i64
    } else {
        v.round() as i64
    }
}

unsafe fn get_values<T>(pname: u32, out: *mut T, convert: fn(f64, bool) -> T) {
    if out.is_null() {
        return;
    }
    with(|c, s| match get::get(c, s, pname) {
        Some(value) => store(value, out, convert),
        None => c.set_error(gl::INVALID_ENUM),
    });
}

unsafe fn get_indexed<T>(pname: u32, index: u32, out: *mut T, convert: fn(f64, bool) -> T) {
    if out.is_null() {
        return;
    }
    with(|c, s| {
        if let Some(value) = get::get_indexed(c, s, pname, index) {
            store(value, out, convert);
        }
    });
}

unsafe fn store<T>(value: Value, out: *mut T, convert: fn(f64, bool) -> T) {
    for (i, v) in value.values.iter().enumerate() {
        write(out.add(i), convert(*v, value.normalized));
    }
}

#[no_mangle]
pub unsafe extern "C" fn glGetBooleanv(pname: u32, data: *mut u8) {
    get_values(pname, data, |v, _| (v != 0.0) as u8);
}

#[no_mangle]
pub unsafe extern "C" fn glGetIntegerv(pname: u32, data: *mut i32) {
    get_values(pname, data, |v, n| to_int(v, n) as i32);
}

#[no_mangle]
pub unsafe extern "C" fn glGetFloatv(pname: u32, data: *mut f32) {
    get_values(pname, data, |v, _| v as f32);
}

#[no_mangle]
pub unsafe extern "C" fn glGetDoublev(pname: u32, data: *mut f64) {
    get_values(pname, data, |v, _| v);
}

#[no_mangle]
pub unsafe extern "C" fn glGetInteger64v(pname: u32, data: *mut i64) {
    get_values(pname, data, to_int);
}

#[no_mangle]
pub unsafe extern "C" fn glGetBooleani_v(target: u32, index: u32, data: *mut u8) {
    get_indexed(target, index, data, |v, _| (v != 0.0) as u8);
}

#[no_mangle]
pub unsafe extern "C" fn glGetIntegeri_v(target: u32, index: u32, data: *mut i32) {
    get_indexed(target, index, data, |v, n| to_int(v, n) as i32);
}

#[no_mangle]
pub unsafe extern "C" fn glGetInteger64i_v(target: u32, index: u32, data: *mut i64) {
    get_indexed(target, index, data, to_int);
}

#[no_mangle]
pub unsafe extern "C" fn glGetPointerv(_pname: u32, params: *mut *const c_void) {
    write(params, std::ptr::null());
}

#[no_mangle]
pub unsafe extern "C" fn glGetMultisamplefv(_pname: u32, _index: u32, value: *mut f32) {
    write(value, 0.5);
    if !value.is_null() {
        write(value.add(1), 0.5);
    }
}

// ---- debug output (accepted, not reported) ---------------------------------------------------

#[no_mangle]
pub extern "C" fn glDebugMessageCallback(_callback: *const c_void, _user: *const c_void) {}

#[no_mangle]
pub unsafe extern "C" fn glDebugMessageControl(
    _source: u32,
    _kind: u32,
    _severity: u32,
    _count: i32,
    _ids: *const u32,
    _enabled: u8,
) {
}

#[no_mangle]
pub unsafe extern "C" fn glDebugMessageInsert(_source: u32, _kind: u32, _id: u32, _severity: u32, _length: i32, _buf: *const c_char) {}

#[no_mangle]
pub unsafe extern "C" fn glGetDebugMessageLog(
    _count: u32,
    _bufsize: i32,
    _sources: *mut u32,
    _types: *mut u32,
    _ids: *mut u32,
    _severities: *mut u32,
    _lengths: *mut i32,
    _log: *mut c_char,
) -> u32 {
    0
}

#[no_mangle]
pub unsafe extern "C" fn glObjectLabel(_identifier: u32, _name: u32, _length: i32, _label: *const c_char) {}

#[no_mangle]
pub unsafe extern "C" fn glObjectPtrLabel(_ptr: *const c_void, _length: i32, _label: *const c_char) {}

#[no_mangle]
pub unsafe extern "C" fn glPushDebugGroup(_source: u32, _id: u32, _length: i32, _message: *const c_char) {}

#[no_mangle]
pub extern "C" fn glPopDebugGroup() {}
