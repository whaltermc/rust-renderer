//! Shaders, programs, uniforms and program introspection.

use std::ffi::{c_char, c_void};
use std::sync::Arc;

use super::{c_str, recordable, slice, with, write, write_string};
use crate::consts as gl;
use crate::context::{self, Context, Shared};
use crate::program::{self, Executable, Program, Shader, ShaderProgramObject, Source};

fn shader_of<'a>(c: &mut Context, s: &'a mut Shared, name: u32) -> Option<&'a mut Shader> {
    match s.programs.get_mut(name) {
        Some(ShaderProgramObject::Shader(sh)) => Some(sh),
        Some(_) => {
            c.set_error(gl::INVALID_OPERATION);
            None
        }
        None => {
            c.set_error(gl::INVALID_VALUE);
            None
        }
    }
}

fn program_of<'a>(c: &mut Context, s: &'a mut Shared, name: u32) -> Option<&'a mut Program> {
    match s.programs.get_mut(name) {
        Some(ShaderProgramObject::Program(p)) => Some(p),
        Some(_) => {
            c.set_error(gl::INVALID_OPERATION);
            None
        }
        None => {
            c.set_error(gl::INVALID_VALUE);
            None
        }
    }
}

/// The executable of a successfully linked program.
fn executable<'a>(c: &mut Context, s: &'a mut Shared, name: u32) -> Option<&'a mut Executable> {
    let exe = program_of(c, s, name)?.exe.as_deref_mut();
    if exe.is_none() {
        c.set_error(gl::INVALID_OPERATION);
    }
    exe
}

#[no_mangle]
pub extern "C" fn glCreateShader(kind: u32) -> u32 {
    context::with(0, |c, s| {
        if program::shader_stage(kind).is_none() {
            c.set_error(gl::INVALID_ENUM);
            return 0;
        }
        s.programs.create(ShaderProgramObject::Shader(Shader {
            kind,
            ..Shader::default()
        }))
    })
}

#[no_mangle]
pub extern "C" fn glCreateProgram() -> u32 {
    context::with(0, |_, s| s.programs.create(ShaderProgramObject::Program(Program::default())))
}

unsafe fn join_sources(count: i32, strings: *const *const c_char, lengths: *const i32) -> String {
    let mut out = Vec::new();
    for i in 0..count.max(0) as usize {
        let p = *strings.add(i);
        if p.is_null() {
            continue;
        }
        let length = if lengths.is_null() { -1 } else { *lengths.add(i) };
        let bytes = if length < 0 {
            std::ffi::CStr::from_ptr(p).to_bytes()
        } else {
            std::slice::from_raw_parts(p.cast::<u8>(), length as usize)
        };
        out.extend_from_slice(bytes);
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[no_mangle]
pub unsafe extern "C" fn glShaderSource(shader: u32, count: i32, strings: *const *const c_char, lengths: *const i32) {
    if count < 0 || strings.is_null() {
        return with(|c, _| c.set_error(gl::INVALID_VALUE));
    }
    let source = join_sources(count, strings, lengths);
    with(|c, s| {
        if let Some(sh) = shader_of(c, s, shader) {
            sh.source = source;
        }
    });
}

#[no_mangle]
pub extern "C" fn glCompileShader(shader: u32) {
    with(|c, s| {
        if let Some(sh) = shader_of(c, s, shader) {
            let gpu = c.gpu.clone();
            program::compile(&gpu, sh);
        }
    });
}

#[no_mangle]
pub extern "C" fn glReleaseShaderCompiler() {}

/// Removes a shader once nothing is attached to it.
fn release_shader(s: &mut Shared, name: u32) {
    let delete = match s.programs.get_mut(name) {
        Some(ShaderProgramObject::Shader(sh)) => {
            sh.attach_count = sh.attach_count.saturating_sub(1);
            sh.attach_count == 0 && sh.delete_pending
        }
        _ => false,
    };
    if delete {
        s.programs.remove(name);
    }
}

pub(crate) fn destroy_program(s: &mut Shared, name: u32) {
    let Some(ShaderProgramObject::Program(p)) = s.programs.remove(name) else {
        return;
    };
    for shader in p.shaders {
        release_shader(s, shader);
    }
}

#[no_mangle]
pub extern "C" fn glDeleteShader(shader: u32) {
    with(|c, s| {
        if shader == 0 {
            return;
        }
        let Some(sh) = shader_of(c, s, shader) else {
            return;
        };
        if sh.attach_count == 0 {
            s.programs.remove(shader);
        } else {
            sh.delete_pending = true;
        }
    });
}

#[no_mangle]
pub extern "C" fn glDeleteProgram(program: u32) {
    with(|c, s| {
        if program == 0 {
            return;
        }
        let Some(p) = program_of(c, s, program) else {
            return;
        };
        if c.state.program == program {
            p.delete_pending = true;
        } else {
            destroy_program(s, program);
        }
    });
}

#[no_mangle]
pub extern "C" fn glAttachShader(program: u32, shader: u32) {
    with(|c, s| {
        if shader_of(c, s, shader).is_none() {
            return;
        }
        let Some(p) = program_of(c, s, program) else {
            return;
        };
        if p.shaders.contains(&shader) {
            return c.set_error(gl::INVALID_OPERATION);
        }
        p.shaders.push(shader);
        if let Some(ShaderProgramObject::Shader(sh)) = s.programs.get_mut(shader) {
            sh.attach_count += 1;
        }
    });
}

#[no_mangle]
pub extern "C" fn glDetachShader(program: u32, shader: u32) {
    with(|c, s| {
        let Some(p) = program_of(c, s, program) else {
            return;
        };
        let Some(at) = p.shaders.iter().position(|&x| x == shader) else {
            return c.set_error(gl::INVALID_OPERATION);
        };
        p.shaders.remove(at);
        release_shader(s, shader);
    });
}

#[no_mangle]
pub extern "C" fn glLinkProgram(program: u32) {
    with(|c, s| {
        if program_of(c, s, program).is_none() {
            return;
        }
        let gpu = c.gpu.clone();
        program::link_program(&gpu, s, program);
    });
}

#[no_mangle]
pub extern "C" fn glUseProgram(program: u32) {
    recordable(move |c, s| {
        let previous = c.state.program;
        if program != 0 {
            let Some(p) = program_of(c, s, program) else {
                return;
            };
            if !p.link_status {
                return c.set_error(gl::INVALID_OPERATION);
            }
        }
        c.state.program = program;
        if previous != program
            && matches!(s.programs.get(previous), Some(ShaderProgramObject::Program(p)) if p.delete_pending)
        {
            destroy_program(s, previous);
        }
    });
}

#[no_mangle]
pub extern "C" fn glValidateProgram(program: u32) {
    with(|c, s| {
        if let Some(p) = program_of(c, s, program) {
            p.validate_status = p.link_status;
        }
    });
}

#[no_mangle]
pub extern "C" fn glIsShader(name: u32) -> u8 {
    context::with(0, |_, s| matches!(s.programs.get(name), Some(ShaderProgramObject::Shader(_))) as u8)
}

#[no_mangle]
pub extern "C" fn glIsProgram(name: u32) -> u8 {
    context::with(0, |_, s| matches!(s.programs.get(name), Some(ShaderProgramObject::Program(_))) as u8)
}

fn log_length(log: &str) -> i32 {
    if log.is_empty() {
        0
    } else {
        log.len() as i32 + 1
    }
}

#[no_mangle]
pub unsafe extern "C" fn glGetShaderiv(shader: u32, pname: u32, params: *mut i32) {
    with(|c, s| {
        let Some(sh) = shader_of(c, s, shader) else {
            return;
        };
        let v = match pname {
            gl::SHADER_TYPE => sh.kind as i32,
            gl::DELETE_STATUS => sh.delete_pending as i32,
            gl::COMPILE_STATUS => sh.compiled as i32,
            gl::INFO_LOG_LENGTH => log_length(&sh.log),
            gl::SHADER_SOURCE_LENGTH => log_length(&sh.source),
            gl::COMPLETION_STATUS_ARB => 1,
            _ => return c.set_error(gl::INVALID_ENUM),
        };
        write(params, v);
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetShaderInfoLog(shader: u32, capacity: i32, length: *mut i32, log: *mut c_char) {
    with(|c, s| {
        if let Some(sh) = shader_of(c, s, shader) {
            write_string(&sh.log, capacity, length, log);
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetShaderSource(shader: u32, capacity: i32, length: *mut i32, source: *mut c_char) {
    with(|c, s| {
        if let Some(sh) = shader_of(c, s, shader) {
            write_string(&sh.source, capacity, length, source);
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetShaderPrecisionFormat(_kind: u32, precision: u32, range: *mut i32, precision_out: *mut i32) {
    let (r, p) = match precision {
        gl::LOW_INT | gl::MEDIUM_INT | gl::HIGH_INT => ([31, 30], 0),
        _ => ([127, 127], 23),
    };
    if !range.is_null() {
        write(range, r[0]);
        write(range.add(1), r[1]);
    }
    write(precision_out, p);
}

/// Attribute names the application can see.
fn visible(name: &str) -> bool {
    !name.starts_with("rr_") || name.starts_with("rr_id_")
}

fn attributes(exe: &Executable) -> impl Iterator<Item = &rustgl_glsl::IoVar> {
    exe.linked.inputs.iter().filter(|v| visible(&v.name))
}

fn uniform_name(u: &rustgl_glsl::Uniform) -> String {
    if u.is_array {
        format!("{}[0]", u.name)
    } else {
        u.name.clone()
    }
}

#[no_mangle]
pub unsafe extern "C" fn glGetProgramiv(program: u32, pname: u32, params: *mut i32) {
    with(|c, s| {
        let Some(p) = program_of(c, s, program) else {
            return;
        };
        let exe = p.exe.as_deref();
        let max_length = |names: &mut dyn Iterator<Item = usize>| names.max().map_or(0, |n| n as i32 + 1);
        let v = match pname {
            gl::DELETE_STATUS => p.delete_pending as i32,
            gl::LINK_STATUS => p.link_status as i32,
            gl::VALIDATE_STATUS => p.validate_status as i32,
            gl::INFO_LOG_LENGTH => log_length(&p.log),
            gl::ATTACHED_SHADERS => p.shaders.len() as i32,
            gl::ACTIVE_ATTRIBUTES => exe.map_or(0, |e| attributes(e).count() as i32),
            gl::ACTIVE_ATTRIBUTE_MAX_LENGTH => {
                exe.map_or(0, |e| max_length(&mut attributes(e).map(|a| a.name.len())))
            }
            gl::ACTIVE_UNIFORMS => exe.map_or(0, |e| e.linked.uniforms.len() as i32),
            gl::ACTIVE_UNIFORM_MAX_LENGTH => {
                exe.map_or(0, |e| max_length(&mut e.linked.uniforms.iter().map(|u| uniform_name(u).len())))
            }
            gl::ACTIVE_UNIFORM_BLOCKS => exe.map_or(0, |e| e.linked.blocks.len() as i32),
            gl::ACTIVE_UNIFORM_BLOCK_MAX_NAME_LENGTH => {
                exe.map_or(0, |e| max_length(&mut e.linked.blocks.iter().map(|b| b.name.len())))
            }
            gl::TRANSFORM_FEEDBACK_VARYINGS => p.varyings.len() as i32,
            gl::TRANSFORM_FEEDBACK_VARYING_MAX_LENGTH => max_length(&mut p.varyings.iter().map(|v| v.len())),
            gl::TRANSFORM_FEEDBACK_BUFFER_MODE => gl::INTERLEAVED_ATTRIBS as i32,
            gl::PROGRAM_BINARY_LENGTH | gl::PROGRAM_BINARY_RETRIEVABLE_HINT => 0,
            gl::PROGRAM_SEPARABLE => 0,
            gl::COMPLETION_STATUS_ARB => 1,
            _ => return c.set_error(gl::INVALID_ENUM),
        };
        write(params, v);
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetProgramInfoLog(program: u32, capacity: i32, length: *mut i32, log: *mut c_char) {
    with(|c, s| {
        if let Some(p) = program_of(c, s, program) {
            write_string(&p.log, capacity, length, log);
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetAttachedShaders(program: u32, max: i32, count: *mut i32, shaders: *mut u32) {
    with(|c, s| {
        let Some(p) = program_of(c, s, program) else {
            return;
        };
        let n = p.shaders.len().min(max.max(0) as usize);
        for (i, shader) in p.shaders.iter().take(n).enumerate() {
            if !shaders.is_null() {
                write(shaders.add(i), *shader);
            }
        }
        write(count, n as i32);
    });
}

#[no_mangle]
pub extern "C" fn glProgramParameteri(_program: u32, _pname: u32, _value: i32) {}

#[no_mangle]
pub unsafe extern "C" fn glGetProgramBinary(_program: u32, _size: i32, length: *mut i32, _format: *mut u32, _binary: *mut c_void) {
    write(length, 0);
    with(|c, _| c.set_error(gl::INVALID_OPERATION));
}

#[no_mangle]
pub unsafe extern "C" fn glProgramBinary(_program: u32, _format: u32, _binary: *const c_void, _length: i32) {
    with(|c, _| c.set_error(gl::INVALID_ENUM));
}

// ---- locations --------------------------------------------------------------------------------

#[no_mangle]
pub unsafe extern "C" fn glBindAttribLocation(program: u32, index: u32, name: *const c_char) {
    let name = c_str(name).to_string();
    with(|c, s| {
        if index as usize >= crate::state::MAX_VERTEX_ATTRIBS {
            return c.set_error(gl::INVALID_VALUE);
        }
        if name.starts_with("gl_") {
            return c.set_error(gl::INVALID_OPERATION);
        }
        if let Some(p) = program_of(c, s, program) {
            p.attrib_bindings.retain(|(n, _)| *n != name);
            p.attrib_bindings.push((name, index));
        }
    });
}

fn bind_frag_data(program: u32, color: u32, index: u32, name: String) {
    with(|c, s| {
        if color >= 8 || index > 1 {
            return c.set_error(gl::INVALID_VALUE);
        }
        if let Some(p) = program_of(c, s, program) {
            p.frag_bindings.retain(|(n, _, _)| *n != name);
            p.frag_bindings.push((name, color, index));
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glBindFragDataLocation(program: u32, color: u32, name: *const c_char) {
    bind_frag_data(program, color, 0, c_str(name).to_string());
}

#[no_mangle]
pub unsafe extern "C" fn glBindFragDataLocationIndexed(program: u32, color: u32, index: u32, name: *const c_char) {
    bind_frag_data(program, color, index, c_str(name).to_string());
}

#[no_mangle]
pub unsafe extern "C" fn glGetAttribLocation(program: u32, name: *const c_char) -> i32 {
    let name = c_str(name);
    context::with(-1, |c, s| match executable(c, s, program) {
        Some(e) if visible(name) => program::attrib_location(e, name),
        _ => -1,
    })
}

#[no_mangle]
pub unsafe extern "C" fn glGetFragDataLocation(program: u32, name: *const c_char) -> i32 {
    let name = c_str(name);
    context::with(-1, |c, s| executable(c, s, program).map_or(-1, |e| program::frag_data_location(e, name)))
}

#[no_mangle]
pub unsafe extern "C" fn glGetFragDataIndex(program: u32, name: *const c_char) -> i32 {
    let name = c_str(name);
    context::with(-1, |c, s| {
        executable(c, s, program)
            .and_then(|e| e.linked.outputs.iter().find(|o| o.name == name).map(|o| o.index as i32))
            .unwrap_or(-1)
    })
}

#[no_mangle]
pub unsafe extern "C" fn glGetUniformLocation(program: u32, name: *const c_char) -> i32 {
    let name = c_str(name);
    context::with(-1, |c, s| match executable(c, s, program) {
        Some(e) if visible(name) => program::uniform_location(e, name),
        _ => -1,
    })
}

// ---- introspection ----------------------------------------------------------------------------

unsafe fn write_variable(
    (name, size, ty): (String, u32, u32),
    capacity: i32,
    length: *mut i32,
    size_out: *mut i32,
    type_out: *mut u32,
    name_out: *mut c_char,
) {
    write_string(&name, capacity, length, name_out);
    write(size_out, size as i32);
    write(type_out, ty);
}

#[no_mangle]
pub unsafe extern "C" fn glGetActiveAttrib(
    program: u32,
    index: u32,
    capacity: i32,
    length: *mut i32,
    size: *mut i32,
    ty: *mut u32,
    name: *mut c_char,
) {
    with(|c, s| {
        let Some(e) = executable(c, s, program) else {
            return;
        };
        let Some(a) = attributes(e).nth(index as usize) else {
            return c.set_error(gl::INVALID_VALUE);
        };
        let shown = if a.array_size > 1 { format!("{}[0]", a.name) } else { a.name.clone() };
        write_variable((shown, a.array_size, a.gl_type), capacity, length, size, ty, name);
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetActiveUniform(
    program: u32,
    index: u32,
    capacity: i32,
    length: *mut i32,
    size: *mut i32,
    ty: *mut u32,
    name: *mut c_char,
) {
    with(|c, s| {
        let Some(e) = executable(c, s, program) else {
            return;
        };
        let Some(u) = e.linked.uniforms.get(index as usize) else {
            return c.set_error(gl::INVALID_VALUE);
        };
        write_variable((uniform_name(u), u.array_size, u.gl_type), capacity, length, size, ty, name);
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetActiveUniformName(program: u32, index: u32, capacity: i32, length: *mut i32, name: *mut c_char) {
    with(|c, s| {
        let Some(e) = executable(c, s, program) else {
            return;
        };
        let Some(u) = e.linked.uniforms.get(index as usize) else {
            return c.set_error(gl::INVALID_VALUE);
        };
        write_string(&uniform_name(u), capacity, length, name);
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetUniformIndices(program: u32, count: i32, names: *const *const c_char, indices: *mut u32) {
    if names.is_null() || indices.is_null() {
        return;
    }
    with(|c, s| {
        let Some(e) = executable(c, s, program) else {
            return;
        };
        for i in 0..count.max(0) as usize {
            let name = c_str(*names.add(i));
            let base = name.strip_suffix("[0]").unwrap_or(name);
            let index = e
                .linked
                .uniforms
                .iter()
                .position(|u| u.name == name || u.name == base && u.is_array)
                .map_or(gl::INVALID_INDEX, |x| x as u32);
            write(indices.add(i), index);
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetActiveUniformsiv(program: u32, count: i32, indices: *const u32, pname: u32, params: *mut i32) {
    with(|c, s| {
        let Some(e) = executable(c, s, program) else {
            return;
        };
        for (i, &index) in slice(indices, count.max(0) as usize).iter().enumerate() {
            let Some(u) = e.linked.uniforms.get(index as usize) else {
                return c.set_error(gl::INVALID_VALUE);
            };
            let block = |v: u32| if u.block.is_some() { v as i32 } else { -1 };
            let v = match pname {
                gl::UNIFORM_TYPE => u.gl_type as i32,
                gl::UNIFORM_SIZE => u.array_size as i32,
                gl::UNIFORM_NAME_LENGTH => uniform_name(u).len() as i32 + 1,
                gl::UNIFORM_BLOCK_INDEX => u.block.map_or(-1, |b| b as i32),
                gl::UNIFORM_OFFSET => block(u.offset),
                gl::UNIFORM_ARRAY_STRIDE => block(u.array_stride),
                gl::UNIFORM_MATRIX_STRIDE => block(u.matrix_stride),
                gl::UNIFORM_IS_ROW_MAJOR => (u.block.is_some() && u.row_major) as i32,
                gl::UNIFORM_ATOMIC_COUNTER_BUFFER_INDEX => -1,
                _ => return c.set_error(gl::INVALID_ENUM),
            };
            if !params.is_null() {
                write(params.add(i), v);
            }
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetUniformBlockIndex(program: u32, name: *const c_char) -> u32 {
    let name = c_str(name);
    context::with(gl::INVALID_INDEX, |c, s| {
        executable(c, s, program)
            .and_then(|e| {
                let base = name.strip_suffix("[0]").unwrap_or(name);
                e.linked.blocks.iter().position(|b| b.name == name || b.name == base)
            })
            .map_or(gl::INVALID_INDEX, |i| i as u32)
    })
}

#[no_mangle]
pub extern "C" fn glUniformBlockBinding(program: u32, index: u32, binding: u32) {
    with(|c, s| {
        if binding as usize >= crate::state::MAX_UNIFORM_BINDINGS {
            return c.set_error(gl::INVALID_VALUE);
        }
        let Some(e) = executable(c, s, program) else {
            return;
        };
        match e.block_bindings.get_mut(index as usize) {
            Some(b) => *b = binding,
            None => c.set_error(gl::INVALID_VALUE),
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetActiveUniformBlockiv(program: u32, index: u32, pname: u32, params: *mut i32) {
    with(|c, s| {
        let Some(e) = executable(c, s, program) else {
            return;
        };
        let Some(b) = e.linked.blocks.get(index as usize) else {
            return c.set_error(gl::INVALID_VALUE);
        };
        let v = match pname {
            gl::UNIFORM_BLOCK_BINDING => e.block_bindings[index as usize] as i32,
            gl::UNIFORM_BLOCK_DATA_SIZE => b.size as i32,
            gl::UNIFORM_BLOCK_NAME_LENGTH => b.name.len() as i32 + 1,
            gl::UNIFORM_BLOCK_ACTIVE_UNIFORMS => b.uniforms.len() as i32,
            gl::UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES => {
                if !params.is_null() {
                    for (i, &u) in b.uniforms.iter().enumerate() {
                        write(params.add(i), u as i32);
                    }
                }
                return;
            }
            gl::UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER => (b.stage_mask & 1 != 0) as i32,
            gl::UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER => (b.stage_mask & (1 << 4) != 0) as i32,
            gl::UNIFORM_BLOCK_REFERENCED_BY_GEOMETRY_SHADER => (b.stage_mask & (1 << 3) != 0) as i32,
            _ => return c.set_error(gl::INVALID_ENUM),
        };
        write(params, v);
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetActiveUniformBlockName(program: u32, index: u32, capacity: i32, length: *mut i32, name: *mut c_char) {
    with(|c, s| {
        let Some(e) = executable(c, s, program) else {
            return;
        };
        match e.linked.blocks.get(index as usize) {
            Some(b) => write_string(&b.name, capacity, length, name),
            None => c.set_error(gl::INVALID_VALUE),
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glTransformFeedbackVaryings(program: u32, count: i32, varyings: *const *const c_char, _mode: u32) {
    if varyings.is_null() {
        return;
    }
    let names: Vec<String> = (0..count.max(0) as usize)
        .map(|i| c_str(*varyings.add(i)).to_string())
        .collect();
    with(|c, s| {
        if let Some(p) = program_of(c, s, program) {
            p.varyings = names;
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetTransformFeedbackVarying(
    _program: u32,
    _index: u32,
    capacity: i32,
    length: *mut i32,
    size: *mut i32,
    ty: *mut u32,
    name: *mut c_char,
) {
    write_variable((String::new(), 0, gl::FLOAT), capacity, length, size, ty, name);
}

// ---- uniform values ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Upload {
    location: i32,
    count: i32,
    source: Source,
    shape: (u32, u32),
    transpose: bool,
}

impl Upload {
    fn bytes(&self) -> usize {
        let scalar = if self.source == Source::F64 { 8 } else { 4 };
        self.count.max(0) as usize * (self.shape.0 * self.shape.1) as usize * scalar
    }
}

unsafe fn apply(c: &mut Context, s: &mut Shared, upload: Upload, data: *const u8) {
    let program = c.state.program;
    let exe = match s.programs.get_mut(program) {
        Some(ShaderProgramObject::Program(p)) => p.exe.as_deref_mut(),
        _ => None,
    };
    let Some(exe) = exe else {
        return c.set_error(gl::INVALID_OPERATION);
    };
    if data.is_null() && upload.count > 0 && upload.location != -1 {
        return c.set_error(gl::INVALID_VALUE);
    }
    let result = program::set_uniform(
        exe,
        upload.location,
        upload.count,
        upload.source,
        upload.shape,
        upload.transpose,
        data,
    );
    if let Err(e) = result {
        c.set_error(e);
    }
}

unsafe fn uniform(upload: Upload, data: *const u8) {
    context::with((), |c, s| {
        if crate::compat::compiling(c) {
            let copy = Arc::new(slice(data, upload.bytes()).to_vec());
            if crate::compat::record(c, move |c, s| apply(c, s, upload, copy.as_ptr())) {
                return;
            }
        }
        apply(c, s, upload, data);
    });
}

macro_rules! uniform_scalar {
    ($name:ident, $ty:ty, $source:ident, $n:literal, $($a:ident),+) => {
        #[no_mangle]
        pub extern "C" fn $name(location: i32, $($a: $ty),+) {
            let values: [$ty; $n] = [$($a),+];
            let upload = Upload { location, count: 1, source: Source::$source, shape: ($n, 1), transpose: false };
            // SAFETY: `values` holds exactly one element.
            unsafe { uniform(upload, values.as_ptr().cast()) }
        }
    };
}

macro_rules! uniform_vector {
    ($name:ident, $ty:ty, $source:ident, $n:literal) => {
        #[no_mangle]
        pub unsafe extern "C" fn $name(location: i32, count: i32, value: *const $ty) {
            let upload = Upload { location, count, source: Source::$source, shape: ($n, 1), transpose: false };
            uniform(upload, value.cast());
        }
    };
}

macro_rules! uniform_matrix {
    ($name:ident, $ty:ty, $source:ident, $columns:literal, $rows:literal) => {
        #[no_mangle]
        pub unsafe extern "C" fn $name(location: i32, count: i32, transpose: u8, value: *const $ty) {
            let upload = Upload {
                location,
                count,
                source: Source::$source,
                shape: ($rows, $columns),
                transpose: transpose != 0,
            };
            uniform(upload, value.cast());
        }
    };
}

uniform_scalar!(glUniform1f, f32, F32, 1, x);
uniform_scalar!(glUniform2f, f32, F32, 2, x, y);
uniform_scalar!(glUniform3f, f32, F32, 3, x, y, z);
uniform_scalar!(glUniform4f, f32, F32, 4, x, y, z, w);
uniform_scalar!(glUniform1i, i32, I32, 1, x);
uniform_scalar!(glUniform2i, i32, I32, 2, x, y);
uniform_scalar!(glUniform3i, i32, I32, 3, x, y, z);
uniform_scalar!(glUniform4i, i32, I32, 4, x, y, z, w);
uniform_scalar!(glUniform1ui, u32, U32, 1, x);
uniform_scalar!(glUniform2ui, u32, U32, 2, x, y);
uniform_scalar!(glUniform3ui, u32, U32, 3, x, y, z);
uniform_scalar!(glUniform4ui, u32, U32, 4, x, y, z, w);
uniform_scalar!(glUniform1d, f64, F64, 1, x);
uniform_scalar!(glUniform2d, f64, F64, 2, x, y);
uniform_scalar!(glUniform3d, f64, F64, 3, x, y, z);
uniform_scalar!(glUniform4d, f64, F64, 4, x, y, z, w);
uniform_vector!(glUniform1fv, f32, F32, 1);
uniform_vector!(glUniform2fv, f32, F32, 2);
uniform_vector!(glUniform3fv, f32, F32, 3);
uniform_vector!(glUniform4fv, f32, F32, 4);
uniform_vector!(glUniform1iv, i32, I32, 1);
uniform_vector!(glUniform2iv, i32, I32, 2);
uniform_vector!(glUniform3iv, i32, I32, 3);
uniform_vector!(glUniform4iv, i32, I32, 4);
uniform_vector!(glUniform1uiv, u32, U32, 1);
uniform_vector!(glUniform2uiv, u32, U32, 2);
uniform_vector!(glUniform3uiv, u32, U32, 3);
uniform_vector!(glUniform4uiv, u32, U32, 4);
uniform_vector!(glUniform1dv, f64, F64, 1);
uniform_vector!(glUniform2dv, f64, F64, 2);
uniform_vector!(glUniform3dv, f64, F64, 3);
uniform_vector!(glUniform4dv, f64, F64, 4);
// Matrix names are columns x rows.
uniform_matrix!(glUniformMatrix2fv, f32, F32, 2, 2);
uniform_matrix!(glUniformMatrix3fv, f32, F32, 3, 3);
uniform_matrix!(glUniformMatrix4fv, f32, F32, 4, 4);
uniform_matrix!(glUniformMatrix2x3fv, f32, F32, 2, 3);
uniform_matrix!(glUniformMatrix3x2fv, f32, F32, 3, 2);
uniform_matrix!(glUniformMatrix2x4fv, f32, F32, 2, 4);
uniform_matrix!(glUniformMatrix4x2fv, f32, F32, 4, 2);
uniform_matrix!(glUniformMatrix3x4fv, f32, F32, 3, 4);
uniform_matrix!(glUniformMatrix4x3fv, f32, F32, 4, 3);
uniform_matrix!(glUniformMatrix2dv, f64, F64, 2, 2);
uniform_matrix!(glUniformMatrix3dv, f64, F64, 3, 3);
uniform_matrix!(glUniformMatrix4dv, f64, F64, 4, 4);
uniform_matrix!(glUniformMatrix2x3dv, f64, F64, 2, 3);
uniform_matrix!(glUniformMatrix3x2dv, f64, F64, 3, 2);
uniform_matrix!(glUniformMatrix2x4dv, f64, F64, 2, 4);
uniform_matrix!(glUniformMatrix4x2dv, f64, F64, 4, 2);
uniform_matrix!(glUniformMatrix3x4dv, f64, F64, 3, 4);
uniform_matrix!(glUniformMatrix4x3dv, f64, F64, 4, 3);

unsafe fn get_uniform<T>(program: u32, location: i32, params: *mut T, convert: fn(f64) -> T) {
    if params.is_null() {
        return;
    }
    with(|c, s| {
        let Some(e) = executable(c, s, program) else {
            return;
        };
        match program::get_uniform(e, location) {
            Some(values) => {
                for (i, v) in values.into_iter().enumerate() {
                    write(params.add(i), convert(v));
                }
            }
            None => c.set_error(gl::INVALID_OPERATION),
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetUniformfv(program: u32, location: i32, params: *mut f32) {
    get_uniform(program, location, params, |v| v as f32);
}

#[no_mangle]
pub unsafe extern "C" fn glGetUniformdv(program: u32, location: i32, params: *mut f64) {
    get_uniform(program, location, params, |v| v);
}

#[no_mangle]
pub unsafe extern "C" fn glGetUniformiv(program: u32, location: i32, params: *mut i32) {
    get_uniform(program, location, params, |v| v as i32);
}

#[no_mangle]
pub unsafe extern "C" fn glGetUniformuiv(program: u32, location: i32, params: *mut u32) {
    get_uniform(program, location, params, |v| v as u32);
}

#[no_mangle]
pub unsafe extern "C" fn glGetProgramStageiv(_program: u32, _kind: u32, _pname: u32, values: *mut i32) {
    write(values, 0);
}
