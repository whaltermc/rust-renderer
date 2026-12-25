//! Buffer objects.

use std::ffi::c_void;

use super::{slice, with, write};
use crate::buffer::{Buffer, Mapping};
use crate::consts as gl;
use crate::context::{self, Context, Shared};
use crate::objects::read_names;
use crate::state::IndexedBinding;

/// Current binding of a buffer target.
fn binding(c: &Context, target: u32) -> Option<u32> {
    let s = &c.state;
    Some(match target {
        gl::ARRAY_BUFFER => s.array_buffer,
        gl::ELEMENT_ARRAY_BUFFER => c.vao().element_buffer,
        gl::COPY_READ_BUFFER => s.copy_read_buffer,
        gl::COPY_WRITE_BUFFER => s.copy_write_buffer,
        gl::PIXEL_PACK_BUFFER => s.pixel_pack_buffer,
        gl::PIXEL_UNPACK_BUFFER => s.pixel_unpack_buffer,
        gl::UNIFORM_BUFFER => s.uniform_buffer,
        gl::TEXTURE_BUFFER => s.texture_buffer,
        gl::TRANSFORM_FEEDBACK_BUFFER
        | gl::DRAW_INDIRECT_BUFFER
        | gl::DISPATCH_INDIRECT_BUFFER
        | gl::ATOMIC_COUNTER_BUFFER
        | gl::SHADER_STORAGE_BUFFER
        | gl::QUERY_BUFFER => s.other_buffers.get(&target).copied().unwrap_or(0),
        _ => return None,
    })
}

fn set_binding(c: &mut Context, target: u32, name: u32) {
    match target {
        gl::ARRAY_BUFFER => c.state.array_buffer = name,
        gl::ELEMENT_ARRAY_BUFFER => c.vao_mut().element_buffer = name,
        gl::COPY_READ_BUFFER => c.state.copy_read_buffer = name,
        gl::COPY_WRITE_BUFFER => c.state.copy_write_buffer = name,
        gl::PIXEL_PACK_BUFFER => c.state.pixel_pack_buffer = name,
        gl::PIXEL_UNPACK_BUFFER => c.state.pixel_unpack_buffer = name,
        gl::UNIFORM_BUFFER => c.state.uniform_buffer = name,
        gl::TEXTURE_BUFFER => c.state.texture_buffer = name,
        _ => {
            c.state.other_buffers.insert(target, name);
        }
    }
}

fn bound<'a>(c: &mut Context, s: &'a mut Shared, target: u32) -> Option<&'a mut Buffer> {
    let Some(name) = binding(c, target) else {
        c.set_error(gl::INVALID_ENUM);
        return None;
    };
    let buffer = if name == 0 { None } else { s.buffers.get_mut(name) };
    if buffer.is_none() {
        c.set_error(gl::INVALID_OPERATION);
    }
    buffer
}

#[no_mangle]
pub unsafe extern "C" fn glGenBuffers(n: i32, buffers: *mut u32) {
    with(|_, s| s.buffers.gen_into(n, buffers));
}

#[no_mangle]
pub unsafe extern "C" fn glCreateBuffers(n: i32, buffers: *mut u32) {
    with(|_, s| {
        s.buffers.gen_into(n, buffers);
        for name in read_names(n, buffers) {
            s.buffers.insert(name, Buffer::default());
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glDeleteBuffers(n: i32, buffers: *const u32) {
    let names = read_names(n, buffers);
    with(|c, s| {
        for &name in names.iter().filter(|&&n| n != 0) {
            s.buffers.remove(name);
            let state = &mut c.state;
            for b in [
                &mut state.array_buffer,
                &mut state.copy_read_buffer,
                &mut state.copy_write_buffer,
                &mut state.pixel_pack_buffer,
                &mut state.pixel_unpack_buffer,
                &mut state.uniform_buffer,
                &mut state.texture_buffer,
            ] {
                if *b == name {
                    *b = 0;
                }
            }
            state.other_buffers.retain(|_, b| *b != name);
            for u in state
                .uniform_bindings
                .iter_mut()
                .chain(state.storage_bindings.iter_mut())
                .chain(state.atomic_bindings.iter_mut())
            {
                if u.buffer == name {
                    *u = IndexedBinding::default();
                }
            }
            let vao = c.vao_mut();
            if vao.element_buffer == name {
                vao.element_buffer = 0;
            }
            for b in vao.bindings.iter_mut() {
                if b.buffer == name {
                    b.buffer = 0;
                    b.offset = 0;
                }
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn glIsBuffer(buffer: u32) -> u8 {
    context::with(0, |_, s| s.buffers.contains(buffer) as u8)
}

#[no_mangle]
pub extern "C" fn glBindBuffer(target: u32, buffer: u32) {
    with(|c, s| {
        if binding(c, target).is_none() {
            return c.set_error(gl::INVALID_ENUM);
        }
        if buffer != 0 {
            s.buffers.get_or_create(buffer, Buffer::default);
        }
        set_binding(c, target, buffer);
    });
}

fn bind_indexed(target: u32, index: u32, buffer: u32, offset: isize, size: isize, ranged: bool) {
    with(|c, s| {
        if ranged && buffer != 0 && (offset < 0 || size <= 0) {
            return c.set_error(gl::INVALID_VALUE);
        }
        if buffer != 0 {
            s.buffers.get_or_create(buffer, Buffer::default);
        }
        let entry = IndexedBinding {
            buffer,
            offset: offset.max(0) as usize,
            size: if ranged { size.max(0) as usize } else { 0 },
        };
        let slot = match target {
            gl::UNIFORM_BUFFER => c.state.uniform_bindings.get_mut(index as usize),
            gl::SHADER_STORAGE_BUFFER => c.state.storage_bindings.get_mut(index as usize),
            gl::ATOMIC_COUNTER_BUFFER => c.state.atomic_bindings.get_mut(index as usize),
            gl::TRANSFORM_FEEDBACK_BUFFER => {
                set_binding(c, target, buffer);
                return;
            }
            _ => return c.set_error(gl::INVALID_ENUM),
        };
        match slot {
            Some(slot) => *slot = entry,
            None => return c.set_error(gl::INVALID_VALUE),
        }
        set_binding(c, target, buffer);
    });
}

#[no_mangle]
pub extern "C" fn glBindBufferBase(target: u32, index: u32, buffer: u32) {
    bind_indexed(target, index, buffer, 0, 0, false);
}

#[no_mangle]
pub extern "C" fn glBindBufferRange(target: u32, index: u32, buffer: u32, offset: isize, size: isize) {
    bind_indexed(target, index, buffer, offset, size, true);
}

#[no_mangle]
pub unsafe extern "C" fn glBufferData(target: u32, size: isize, data: *const c_void, usage: u32) {
    with(|c, s| {
        if size < 0 {
            return c.set_error(gl::INVALID_VALUE);
        }
        let Some(buffer) = bound(c, s, target) else {
            log::debug!("glBufferData target {target:#x}: no bound buffer");
            return;
        };
        if buffer.immutable {
            return c.set_error(gl::INVALID_OPERATION);
        }
        let data = (!data.is_null()).then(|| slice(data.cast::<u8>(), size as usize));
        if !buffer.allocate(size as usize, data, usage) {
            c.set_error(gl::OUT_OF_MEMORY);
        } else {
            log::debug!("glBufferData target {target:#x}: allocated {size} bytes");
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glBufferStorage(target: u32, size: isize, data: *const c_void, flags: u32) {
    with(|c, s| {
        if size <= 0 {
            return c.set_error(gl::INVALID_VALUE);
        }
        let Some(buffer) = bound(c, s, target) else {
            return;
        };
        if buffer.immutable {
            return c.set_error(gl::INVALID_OPERATION);
        }
        let data = (!data.is_null()).then(|| slice(data.cast::<u8>(), size as usize));
        if !buffer.allocate(size as usize, data, gl::DYNAMIC_DRAW) {
            return c.set_error(gl::OUT_OF_MEMORY);
        }
        buffer.immutable = true;
        buffer.storage_flags = flags;
    });
}

#[no_mangle]
pub unsafe extern "C" fn glBufferSubData(target: u32, offset: isize, size: isize, data: *const c_void) {
    with(|c, s| {
        let Some(buffer) = bound(c, s, target) else {
            return;
        };
        if offset < 0 || size < 0 || data.is_null() && size > 0 {
            return c.set_error(gl::INVALID_VALUE);
        }
        if !buffer.write(offset as usize, slice(data.cast::<u8>(), size as usize)) {
            c.set_error(gl::INVALID_VALUE);
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetBufferSubData(target: u32, offset: isize, size: isize, data: *mut c_void) {
    with(|c, s| {
        let Some(buffer) = bound(c, s, target) else {
            return;
        };
        if buffer.gpu_dirty {
            buffer.sync_from_gpu(&mut c.frame);
        }
        let range = usize::try_from(offset)
            .ok()
            .zip(usize::try_from(size).ok())
            .and_then(|(o, n)| buffer.data.get(o..o.checked_add(n)?));
        match range {
            Some(src) if !data.is_null() => std::ptr::copy_nonoverlapping(src.as_ptr(), data.cast(), src.len()),
            _ => c.set_error(gl::INVALID_VALUE),
        }
    });
}

#[no_mangle]
pub extern "C" fn glCopyBufferSubData(read_target: u32, write_target: u32, read_offset: isize, write_offset: isize, size: isize) {
    with(|c, s| {
        if read_offset < 0 || write_offset < 0 || size < 0 {
            return c.set_error(gl::INVALID_VALUE);
        }
        let data = match bound(c, s, read_target) {
            Some(b) => match b.data.get(read_offset as usize..(read_offset + size) as usize) {
                Some(d) => d.to_vec(),
                None => return c.set_error(gl::INVALID_VALUE),
            },
            None => return,
        };
        if let Some(b) = bound(c, s, write_target) {
            if !b.write(write_offset as usize, &data) {
                c.set_error(gl::INVALID_VALUE);
            }
        }
    });
}

fn map_range(c: &mut Context, s: &mut Shared, target: u32, offset: usize, length: usize, access: u32) -> *mut c_void {
    let Some(buffer) = bound(c, s, target) else {
        return std::ptr::null_mut();
    };
    if buffer.map.is_some() {
        c.set_error(gl::INVALID_OPERATION);
        return std::ptr::null_mut();
    }
    if offset.checked_add(length).is_none_or(|end| end > buffer.data.len()) {
        c.set_error(gl::INVALID_VALUE);
        return std::ptr::null_mut();
    }
    buffer.map = Some(Mapping {
        offset,
        len: length,
        access,
    });
    // SAFETY: the range was checked; the vector is not resized while mapped.
    let ptr = unsafe { buffer.data.as_mut_ptr().add(offset).cast() };
    log::debug!("glMapBuffer target {target:#x}: mapped {length} bytes at {ptr:p}");
    ptr
}

#[no_mangle]
pub extern "C" fn glMapBuffer(target: u32, access: u32) -> *mut c_void {
    context::with(std::ptr::null_mut(), |c, s| {
        let bits = match access {
            gl::READ_ONLY => gl::MAP_READ_BIT,
            gl::WRITE_ONLY => gl::MAP_WRITE_BIT,
            gl::READ_WRITE => gl::MAP_READ_BIT | gl::MAP_WRITE_BIT,
            _ => {
                c.set_error(gl::INVALID_ENUM);
                return std::ptr::null_mut();
            }
        };
        let length = bound(c, s, target).map(|b| b.data.len());
        match length {
            Some(length) => map_range(c, s, target, 0, length, bits),
            None => std::ptr::null_mut(),
        }
    })
}

#[no_mangle]
pub extern "C" fn glMapBufferRange(target: u32, offset: isize, length: isize, access: u32) -> *mut c_void {
    context::with(std::ptr::null_mut(), |c, s| {
        if offset < 0 || length <= 0 || access & (gl::MAP_READ_BIT | gl::MAP_WRITE_BIT) == 0 {
            c.set_error(gl::INVALID_VALUE);
            return std::ptr::null_mut();
        }
        map_range(c, s, target, offset as usize, length as usize, access)
    })
}

#[no_mangle]
pub extern "C" fn glFlushMappedBufferRange(target: u32, offset: isize, length: isize) {
    with(|c, s| {
        let Some(buffer) = bound(c, s, target) else {
            return;
        };
        let Some(map) = buffer.map.filter(|m| m.access & gl::MAP_FLUSH_EXPLICIT_BIT != 0) else {
            return c.set_error(gl::INVALID_OPERATION);
        };
        if offset < 0 || length < 0 || (offset + length) as usize > map.len {
            return c.set_error(gl::INVALID_VALUE);
        }
        let start = map.offset + offset as usize;
        buffer.changed(start, start + length as usize);
    });
}

#[no_mangle]
pub extern "C" fn glUnmapBuffer(target: u32) -> u8 {
    context::with(0, |c, s| {
        let Some(buffer) = bound(c, s, target) else {
            return 0;
        };
        let Some(map) = buffer.map.take() else {
            c.set_error(gl::INVALID_OPERATION);
            return 0;
        };
        if map.access & gl::MAP_WRITE_BIT != 0 && map.access & gl::MAP_FLUSH_EXPLICIT_BIT == 0 {
            buffer.changed(map.offset, map.offset + map.len);
        }
        1
    })
}

fn parameter(buffer: &Buffer, pname: u32) -> Option<i64> {
    Some(match pname {
        gl::BUFFER_SIZE => buffer.data.len() as i64,
        gl::BUFFER_USAGE => buffer.usage.into(),
        gl::BUFFER_ACCESS => match buffer.map.map(|m| m.access & (gl::MAP_READ_BIT | gl::MAP_WRITE_BIT)) {
            Some(gl::MAP_READ_BIT) => gl::READ_ONLY,
            Some(gl::MAP_WRITE_BIT) => gl::WRITE_ONLY,
            _ => gl::READ_WRITE,
        }
        .into(),
        gl::BUFFER_ACCESS_FLAGS => buffer.map.map_or(0, |m| m.access.into()),
        gl::BUFFER_MAPPED => buffer.map.is_some().into(),
        gl::BUFFER_MAP_LENGTH => buffer.map.map_or(0, |m| m.len as i64),
        gl::BUFFER_MAP_OFFSET => buffer.map.map_or(0, |m| m.offset as i64),
        gl::BUFFER_IMMUTABLE_STORAGE => buffer.immutable.into(),
        gl::BUFFER_STORAGE_FLAGS => buffer.storage_flags.into(),
        _ => return None,
    })
}

#[no_mangle]
pub unsafe extern "C" fn glGetBufferParameteriv(target: u32, pname: u32, params: *mut i32) {
    with(|c, s| {
        let value = bound(c, s, target).map(|b| parameter(b, pname));
        match value {
            Some(Some(v)) => {
                write(params, v as i32);
                log::debug!("glGetBufferParameteriv target {target:#x} pname {pname:#x} -> {v}");
            }
            Some(None) => c.set_error(gl::INVALID_ENUM),
            None => {}
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetBufferParameteri64v(target: u32, pname: u32, params: *mut i64) {
    with(|c, s| {
        let value = bound(c, s, target).map(|b| parameter(b, pname));
        match value {
            Some(Some(v)) => write(params, v),
            Some(None) => c.set_error(gl::INVALID_ENUM),
            None => {}
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetBufferPointerv(target: u32, _pname: u32, params: *mut *mut c_void) {
    with(|c, s| {
        let pointer = bound(c, s, target)
            .and_then(|b| b.map.map(|m| b.data.as_mut_ptr().add(m.offset).cast::<c_void>()))
            .unwrap_or(std::ptr::null_mut());
        write(params, pointer);
    });
}

#[no_mangle]
pub extern "C" fn glInvalidateBufferData(_buffer: u32) {}

#[no_mangle]
pub extern "C" fn glInvalidateBufferSubData(_buffer: u32, _offset: isize, _length: isize) {}
