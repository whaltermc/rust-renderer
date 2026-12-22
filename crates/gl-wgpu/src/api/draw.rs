//! Draw calls, queries, syncs and conditional rendering.

use std::ffi::c_void;

use super::{with, write};
use crate::compat;
use crate::consts as gl;
use crate::context::{self, Context, Shared};
use crate::draw::{self, DrawCall, Indices};
use crate::objects::read_names;
use crate::query;

fn dispatch(c: &mut Context, s: &mut Shared, call: DrawCall) {
    if compat::in_begin(c) {
        return c.set_error(gl::INVALID_OPERATION);
    }
    if compat::compiling(c) && compat::capture_draw(c, s, call) {
        return;
    }
    draw::draw(c, s, call);
}

fn arrays(mode: u32, first: i32, count: i32, instances: i32) {
    with(|c, s| {
        if first < 0 || count < 0 || instances < 0 {
            return c.set_error(gl::INVALID_VALUE);
        }
        dispatch(
            c,
            s,
            DrawCall {
                mode,
                count: count as u32,
                indices: Indices::Arrays { first: first as u32 },
                base_vertex: 0,
                instances: instances as u32,
            },
        );
    });
}

fn index_source(c: &Context, ty: u32, indices: *const c_void) -> Indices {
    if c.vao().element_buffer != 0 {
        Indices::Elements {
            ty,
            offset: indices as usize,
        }
    } else {
        Indices::Client {
            ty,
            ptr: indices.cast(),
        }
    }
}

fn elements(mode: u32, count: i32, ty: u32, indices: *const c_void, instances: i32, base_vertex: i32) {
    with(|c, s| {
        if count < 0 || instances < 0 {
            return c.set_error(gl::INVALID_VALUE);
        }
        if crate::indices::index_size(ty).is_none() {
            return c.set_error(gl::INVALID_ENUM);
        }
        let source = index_source(c, ty, indices);
        dispatch(
            c,
            s,
            DrawCall {
                mode,
                count: count as u32,
                indices: source,
                base_vertex,
                instances: instances as u32,
            },
        );
    });
}

#[no_mangle]
pub extern "C" fn glDrawArrays(mode: u32, first: i32, count: i32) {
    arrays(mode, first, count, 1);
}

#[no_mangle]
pub extern "C" fn glDrawArraysInstanced(mode: u32, first: i32, count: i32, instances: i32) {
    arrays(mode, first, count, instances);
}

#[no_mangle]
pub unsafe extern "C" fn glDrawElements(mode: u32, count: i32, ty: u32, indices: *const c_void) {
    elements(mode, count, ty, indices, 1, 0);
}

#[no_mangle]
pub unsafe extern "C" fn glDrawRangeElements(mode: u32, _start: u32, _end: u32, count: i32, ty: u32, indices: *const c_void) {
    elements(mode, count, ty, indices, 1, 0);
}

#[no_mangle]
pub unsafe extern "C" fn glDrawElementsBaseVertex(mode: u32, count: i32, ty: u32, indices: *const c_void, base_vertex: i32) {
    elements(mode, count, ty, indices, 1, base_vertex);
}

#[no_mangle]
pub unsafe extern "C" fn glDrawRangeElementsBaseVertex(
    mode: u32,
    _start: u32,
    _end: u32,
    count: i32,
    ty: u32,
    indices: *const c_void,
    base_vertex: i32,
) {
    elements(mode, count, ty, indices, 1, base_vertex);
}

#[no_mangle]
pub unsafe extern "C" fn glDrawElementsInstanced(mode: u32, count: i32, ty: u32, indices: *const c_void, instances: i32) {
    elements(mode, count, ty, indices, instances, 0);
}

#[no_mangle]
pub unsafe extern "C" fn glDrawElementsInstancedBaseVertex(
    mode: u32,
    count: i32,
    ty: u32,
    indices: *const c_void,
    instances: i32,
    base_vertex: i32,
) {
    elements(mode, count, ty, indices, instances, base_vertex);
}

#[no_mangle]
pub unsafe extern "C" fn glMultiDrawArrays(mode: u32, first: *const i32, count: *const i32, draws: i32) {
    for i in 0..draws.max(0) as usize {
        arrays(mode, *first.add(i), *count.add(i), 1);
    }
}

#[no_mangle]
pub unsafe extern "C" fn glMultiDrawElements(
    mode: u32,
    count: *const i32,
    ty: u32,
    indices: *const *const c_void,
    draws: i32,
) {
    for i in 0..draws.max(0) as usize {
        elements(mode, *count.add(i), ty, *indices.add(i), 1, 0);
    }
}

#[no_mangle]
pub unsafe extern "C" fn glMultiDrawElementsBaseVertex(
    mode: u32,
    count: *const i32,
    ty: u32,
    indices: *const *const c_void,
    draws: i32,
    base_vertex: *const i32,
) {
    for i in 0..draws.max(0) as usize {
        elements(mode, *count.add(i), ty, *indices.add(i), 1, *base_vertex.add(i));
    }
}

/// Reads an indirect command from the draw indirect buffer or client memory.
unsafe fn indirect<const N: usize>(c: &mut Context, s: &Shared, pointer: *const c_void) -> Option<[u32; N]> {
    let buffer = c.state.other_buffers.get(&gl::DRAW_INDIRECT_BUFFER).copied().unwrap_or(0);
    let mut out = [0u32; N];
    if buffer == 0 {
        if pointer.is_null() {
            c.set_error(gl::INVALID_OPERATION);
            return None;
        }
        for (i, v) in out.iter_mut().enumerate() {
            *v = pointer.cast::<u32>().add(i).read_unaligned();
        }
    } else {
        let offset = pointer as usize;
        let Some(data) = s.buffers.get(buffer).and_then(|b| b.data.get(offset..offset + N * 4)) else {
            c.set_error(gl::INVALID_OPERATION);
            return None;
        };
        for (i, v) in out.iter_mut().enumerate() {
            *v = u32::from_le_bytes([data[i * 4], data[i * 4 + 1], data[i * 4 + 2], data[i * 4 + 3]]);
        }
    }
    Some(out)
}

#[no_mangle]
pub unsafe extern "C" fn glDrawArraysIndirect(mode: u32, pointer: *const c_void) {
    with(|c, s| {
        if let Some([count, instances, first, _base_instance]) = indirect::<4>(c, s, pointer) {
            dispatch(
                c,
                s,
                DrawCall {
                    mode,
                    count,
                    indices: Indices::Arrays { first },
                    base_vertex: 0,
                    instances,
                },
            );
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glDrawElementsIndirect(mode: u32, ty: u32, pointer: *const c_void) {
    with(|c, s| {
        let Some(size) = crate::indices::index_size(ty) else {
            return c.set_error(gl::INVALID_ENUM);
        };
        if let Some([count, instances, first_index, base_vertex, _base_instance]) = indirect::<5>(c, s, pointer) {
            dispatch(
                c,
                s,
                DrawCall {
                    mode,
                    count,
                    indices: Indices::Elements {
                        ty,
                        offset: first_index as usize * size,
                    },
                    base_vertex: base_vertex as i32,
                    instances,
                },
            );
        }
    });
}

// ---- queries ----------------------------------------------------------------------------------

#[no_mangle]
pub unsafe extern "C" fn glGenQueries(n: i32, ids: *mut u32) {
    with(|c, _| c.queries.gen_into(n, ids));
}

#[no_mangle]
pub unsafe extern "C" fn glCreateQueries(target: u32, n: i32, ids: *mut u32) {
    with(|c, _| {
        c.queries.gen_into(n, ids);
        for name in read_names(n, ids) {
            c.queries.insert(name, query::Query::new(target));
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glDeleteQueries(n: i32, ids: *const u32) {
    let names = read_names(n, ids);
    with(|c, _| {
        for name in names {
            c.queries.remove(name);
            c.state.active_queries.retain(|_, q| *q != name);
        }
    });
}

#[no_mangle]
pub extern "C" fn glIsQuery(id: u32) -> u8 {
    context::with(0, |c, _| c.queries.contains(id) as u8)
}

#[no_mangle]
pub extern "C" fn glBeginQuery(target: u32, id: u32) {
    with(|c, _| query::begin(c, target, id));
}

#[no_mangle]
pub extern "C" fn glEndQuery(target: u32) {
    with(|c, _| query::end(c, target));
}

#[no_mangle]
pub extern "C" fn glBeginQueryIndexed(target: u32, _index: u32, id: u32) {
    with(|c, _| query::begin(c, target, id));
}

#[no_mangle]
pub extern "C" fn glEndQueryIndexed(target: u32, _index: u32) {
    with(|c, _| query::end(c, target));
}

#[no_mangle]
pub extern "C" fn glQueryCounter(id: u32, target: u32) {
    with(|c, _| query::counter(c, id, target));
}

#[no_mangle]
pub unsafe extern "C" fn glGetQueryiv(target: u32, pname: u32, params: *mut i32) {
    with(|c, _| {
        let v = match pname {
            gl::CURRENT_QUERY => c.state.active_queries.get(&target).copied().unwrap_or(0) as i32,
            gl::QUERY_COUNTER_BITS => match target {
                gl::ANY_SAMPLES_PASSED | gl::ANY_SAMPLES_PASSED_CONSERVATIVE => 1,
                gl::TIME_ELAPSED | gl::TIMESTAMP => 64,
                _ => 32,
            },
            _ => return c.set_error(gl::INVALID_ENUM),
        };
        write(params, v);
    });
}

unsafe fn query_object<T>(id: u32, pname: u32, params: *mut T, convert: fn(u64) -> T) {
    with(|c, s| {
        if let Some(v) = query::object(c, id, pname) {
            // With a query buffer bound, `params` is an offset into it.
            let buffer = c.state.other_buffers.get(&gl::QUERY_BUFFER).copied().unwrap_or(0);
            if buffer != 0 {
                if let Some(b) = s.buffers.get_mut(buffer) {
                    b.write(params as usize, &(v as u32).to_le_bytes());
                }
            } else {
                write(params, convert(v));
            }
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetQueryObjectiv(id: u32, pname: u32, params: *mut i32) {
    query_object(id, pname, params, |v| v.min(i32::MAX as u64) as i32);
}

#[no_mangle]
pub unsafe extern "C" fn glGetQueryObjectuiv(id: u32, pname: u32, params: *mut u32) {
    query_object(id, pname, params, |v| v.min(u32::MAX as u64) as u32);
}

#[no_mangle]
pub unsafe extern "C" fn glGetQueryObjecti64v(id: u32, pname: u32, params: *mut i64) {
    query_object(id, pname, params, |v| v as i64);
}

#[no_mangle]
pub unsafe extern "C" fn glGetQueryObjectui64v(id: u32, pname: u32, params: *mut u64) {
    query_object(id, pname, params, |v| v);
}

/// Occlusion results are always "visible", so conditional rendering never skips.
#[no_mangle]
pub extern "C" fn glBeginConditionalRender(_id: u32, _mode: u32) {}

#[no_mangle]
pub extern "C" fn glEndConditionalRender() {}

// ---- syncs ------------------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn glFenceSync(condition: u32, flags: u32) -> *const c_void {
    context::with(std::ptr::null(), |c, s| query::fence(c, s, condition, flags) as *const c_void)
}

#[no_mangle]
pub extern "C" fn glIsSync(sync: *const c_void) -> u8 {
    context::with(0, |_, s| s.syncs.contains_key(&(sync as usize)) as u8)
}

#[no_mangle]
pub extern "C" fn glDeleteSync(sync: *const c_void) {
    with(|c, s| {
        if !sync.is_null() && s.syncs.remove(&(sync as usize)).is_none() {
            c.set_error(gl::INVALID_VALUE);
        }
    });
}

#[no_mangle]
pub extern "C" fn glClientWaitSync(sync: *const c_void, flags: u32, timeout: u64) -> u32 {
    context::with(gl::WAIT_FAILED, |c, s| query::client_wait(c, s, sync as usize, flags, timeout))
}

#[no_mangle]
pub extern "C" fn glWaitSync(_sync: *const c_void, _flags: u32, _timeout: u64) {}

#[no_mangle]
pub unsafe extern "C" fn glGetSynciv(sync: *const c_void, pname: u32, count: i32, length: *mut i32, values: *mut i32) {
    with(|c, s| {
        let Some(status) = query::status(c, s, sync as usize) else {
            return c.set_error(gl::INVALID_VALUE);
        };
        let v = match pname {
            gl::OBJECT_TYPE => gl::SYNC_FENCE,
            gl::SYNC_STATUS => status,
            gl::SYNC_CONDITION => gl::SYNC_GPU_COMMANDS_COMPLETE,
            gl::SYNC_FLAGS => 0,
            _ => return c.set_error(gl::INVALID_ENUM),
        };
        if count > 0 {
            write(values, v as i32);
        }
        write(length, count.min(1));
    });
}
