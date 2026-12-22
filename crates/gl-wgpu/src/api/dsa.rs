//! ARB_direct_state_access (GL 4.5). Not advertised at GL 4.0, but captures and some mods call
//! it anyway. Each function binds the named object, reuses the bound-object entry point and
//! restores the previous binding.

use std::ffi::c_void;

use super::{buffers, framebuffers, textures, vertex};
use crate::consts as gl;
use crate::context::{self, Context, Shared};
use crate::texture::target_index;

/// Runs `f` with `slot` temporarily set to `name` if `exists`.
fn rebind<R>(
    name: u32,
    exists: impl FnOnce(&Context, &Shared) -> bool,
    slot: fn(&mut Context) -> &mut u32,
    default: R,
    f: impl FnOnce() -> R,
) -> R {
    let saved = context::with(None, |c, s| {
        if !exists(c, s) {
            c.set_error(gl::INVALID_OPERATION);
            return None;
        }
        Some(std::mem::replace(slot(c), name))
    });
    let Some(saved) = saved else {
        return default;
    };
    let result = f();
    context::with((), |c, _| *slot(c) = saved);
    result
}

fn on_buffer<R>(name: u32, default: R, f: impl FnOnce() -> R) -> R {
    rebind(name, |_, s| s.buffers.contains(name), |c| &mut c.state.copy_write_buffer, default, f)
}

fn on_draw_fbo<R>(name: u32, default: R, f: impl FnOnce() -> R) -> R {
    rebind(name, |c, _| name == 0 || c.fbos.contains(name), |c| &mut c.state.draw_fbo, default, f)
}

fn on_read_fbo<R>(name: u32, default: R, f: impl FnOnce() -> R) -> R {
    rebind(name, |c, _| name == 0 || c.fbos.contains(name), |c| &mut c.state.read_fbo, default, f)
}

fn on_vao(name: u32, f: impl FnOnce()) {
    rebind(name, |c, _| c.vaos.contains(name), |c| &mut c.state.vao, (), f)
}

fn on_renderbuffer(name: u32, f: impl FnOnce()) {
    rebind(name, |_, s| s.renderbuffers.contains(name), |c| &mut c.state.renderbuffer, (), f)
}

/// Binds a texture to its own target (or `as_target`) on the active unit around `f`.
fn on_texture(name: u32, as_target: Option<u32>, f: impl FnOnce(u32)) {
    let saved = context::with(None, |c, s| {
        let target = s.textures.get(name).map(|t| t.target).filter(|&t| t != 0);
        let Some(target) = target else {
            c.set_error(gl::INVALID_OPERATION);
            return None;
        };
        let target = match as_target {
            Some(t) if matches!(target, gl::TEXTURE_CUBE_MAP | gl::TEXTURE_CUBE_MAP_ARRAY) => t,
            _ => target,
        };
        let slot = target_index(target)?;
        let unit = c.state.active_texture;
        let previous = std::mem::replace(&mut c.state.textures[unit][slot], name);
        Some((target, unit, slot, previous))
    });
    let Some((target, unit, slot, previous)) = saved else {
        return;
    };
    f(target);
    context::with((), |c, _| c.state.textures[unit][slot] = previous);
}

// ---- buffers ----------------------------------------------------------------------------------

#[no_mangle]
pub unsafe extern "C" fn glNamedBufferStorage(buffer: u32, size: isize, data: *const c_void, flags: u32) {
    on_buffer(buffer, (), || buffers::glBufferStorage(gl::COPY_WRITE_BUFFER, size, data, flags));
}

#[no_mangle]
pub unsafe extern "C" fn glNamedBufferData(buffer: u32, size: isize, data: *const c_void, usage: u32) {
    on_buffer(buffer, (), || buffers::glBufferData(gl::COPY_WRITE_BUFFER, size, data, usage));
}

#[no_mangle]
pub unsafe extern "C" fn glNamedBufferSubData(buffer: u32, offset: isize, size: isize, data: *const c_void) {
    on_buffer(buffer, (), || buffers::glBufferSubData(gl::COPY_WRITE_BUFFER, offset, size, data));
}

#[no_mangle]
pub unsafe extern "C" fn glGetNamedBufferSubData(buffer: u32, offset: isize, size: isize, data: *mut c_void) {
    on_buffer(buffer, (), || buffers::glGetBufferSubData(gl::COPY_WRITE_BUFFER, offset, size, data));
}

#[no_mangle]
pub extern "C" fn glCopyNamedBufferSubData(read: u32, write: u32, read_offset: isize, write_offset: isize, size: isize) {
    rebind(read, |_, s| s.buffers.contains(read), |c| &mut c.state.copy_read_buffer, (), || {
        on_buffer(write, (), || {
            buffers::glCopyBufferSubData(gl::COPY_READ_BUFFER, gl::COPY_WRITE_BUFFER, read_offset, write_offset, size)
        })
    });
}

#[no_mangle]
pub extern "C" fn glMapNamedBuffer(buffer: u32, access: u32) -> *mut c_void {
    on_buffer(buffer, std::ptr::null_mut(), || buffers::glMapBuffer(gl::COPY_WRITE_BUFFER, access))
}

#[no_mangle]
pub extern "C" fn glMapNamedBufferRange(buffer: u32, offset: isize, length: isize, access: u32) -> *mut c_void {
    on_buffer(buffer, std::ptr::null_mut(), || {
        buffers::glMapBufferRange(gl::COPY_WRITE_BUFFER, offset, length, access)
    })
}

#[no_mangle]
pub extern "C" fn glUnmapNamedBuffer(buffer: u32) -> u8 {
    on_buffer(buffer, 0, || buffers::glUnmapBuffer(gl::COPY_WRITE_BUFFER))
}

#[no_mangle]
pub extern "C" fn glFlushMappedNamedBufferRange(buffer: u32, offset: isize, length: isize) {
    on_buffer(buffer, (), || buffers::glFlushMappedBufferRange(gl::COPY_WRITE_BUFFER, offset, length));
}

#[no_mangle]
pub unsafe extern "C" fn glGetNamedBufferParameteriv(buffer: u32, pname: u32, params: *mut i32) {
    on_buffer(buffer, (), || buffers::glGetBufferParameteriv(gl::COPY_WRITE_BUFFER, pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glGetNamedBufferParameteri64v(buffer: u32, pname: u32, params: *mut i64) {
    on_buffer(buffer, (), || buffers::glGetBufferParameteri64v(gl::COPY_WRITE_BUFFER, pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glGetNamedBufferPointerv(buffer: u32, pname: u32, params: *mut *mut c_void) {
    on_buffer(buffer, (), || buffers::glGetBufferPointerv(gl::COPY_WRITE_BUFFER, pname, params));
}

// ---- framebuffers and renderbuffers -----------------------------------------------------------

#[no_mangle]
pub extern "C" fn glNamedFramebufferTexture(framebuffer: u32, attachment: u32, texture: u32, level: i32) {
    on_draw_fbo(framebuffer, (), || {
        framebuffers::glFramebufferTexture(gl::DRAW_FRAMEBUFFER, attachment, texture, level)
    });
}

#[no_mangle]
pub extern "C" fn glNamedFramebufferTextureLayer(framebuffer: u32, attachment: u32, texture: u32, level: i32, layer: i32) {
    on_draw_fbo(framebuffer, (), || {
        framebuffers::glFramebufferTextureLayer(gl::DRAW_FRAMEBUFFER, attachment, texture, level, layer)
    });
}

#[no_mangle]
pub extern "C" fn glNamedFramebufferRenderbuffer(framebuffer: u32, attachment: u32, target: u32, renderbuffer: u32) {
    on_draw_fbo(framebuffer, (), || {
        framebuffers::glFramebufferRenderbuffer(gl::DRAW_FRAMEBUFFER, attachment, target, renderbuffer)
    });
}

#[no_mangle]
pub extern "C" fn glNamedFramebufferDrawBuffer(framebuffer: u32, buffer: u32) {
    on_draw_fbo(framebuffer, (), || framebuffers::glDrawBuffer(buffer));
}

#[no_mangle]
pub unsafe extern "C" fn glNamedFramebufferDrawBuffers(framebuffer: u32, n: i32, buffers: *const u32) {
    on_draw_fbo(framebuffer, (), || framebuffers::glDrawBuffers(n, buffers));
}

#[no_mangle]
pub extern "C" fn glNamedFramebufferReadBuffer(framebuffer: u32, buffer: u32) {
    on_read_fbo(framebuffer, (), || framebuffers::glReadBuffer(buffer));
}

#[no_mangle]
pub extern "C" fn glNamedFramebufferParameteri(_framebuffer: u32, _pname: u32, _param: i32) {}

#[no_mangle]
pub unsafe extern "C" fn glGetNamedFramebufferParameteriv(_framebuffer: u32, _pname: u32, params: *mut i32) {
    super::write(params, 0);
}

#[no_mangle]
pub extern "C" fn glCheckNamedFramebufferStatus(framebuffer: u32, _target: u32) -> u32 {
    on_draw_fbo(framebuffer, 0, || framebuffers::glCheckFramebufferStatus(gl::DRAW_FRAMEBUFFER))
}

#[no_mangle]
pub unsafe extern "C" fn glGetNamedFramebufferAttachmentParameteriv(
    framebuffer: u32,
    attachment: u32,
    pname: u32,
    params: *mut i32,
) {
    on_draw_fbo(framebuffer, (), || {
        framebuffers::glGetFramebufferAttachmentParameteriv(gl::DRAW_FRAMEBUFFER, attachment, pname, params)
    });
}

#[no_mangle]
pub extern "C" fn glBlitNamedFramebuffer(
    read: u32,
    draw: u32,
    src_x0: i32,
    src_y0: i32,
    src_x1: i32,
    src_y1: i32,
    dst_x0: i32,
    dst_y0: i32,
    dst_x1: i32,
    dst_y1: i32,
    mask: u32,
    filter: u32,
) {
    on_read_fbo(read, (), || {
        on_draw_fbo(draw, (), || {
            framebuffers::glBlitFramebuffer(
                src_x0, src_y0, src_x1, src_y1, dst_x0, dst_y0, dst_x1, dst_y1, mask, filter,
            )
        })
    });
}

#[no_mangle]
pub unsafe extern "C" fn glClearNamedFramebufferfv(framebuffer: u32, buffer: u32, draw_buffer: i32, value: *const f32) {
    on_draw_fbo(framebuffer, (), || framebuffers::glClearBufferfv(buffer, draw_buffer, value));
}

#[no_mangle]
pub unsafe extern "C" fn glClearNamedFramebufferiv(framebuffer: u32, buffer: u32, draw_buffer: i32, value: *const i32) {
    on_draw_fbo(framebuffer, (), || framebuffers::glClearBufferiv(buffer, draw_buffer, value));
}

#[no_mangle]
pub unsafe extern "C" fn glClearNamedFramebufferuiv(framebuffer: u32, buffer: u32, draw_buffer: i32, value: *const u32) {
    on_draw_fbo(framebuffer, (), || framebuffers::glClearBufferuiv(buffer, draw_buffer, value));
}

#[no_mangle]
pub extern "C" fn glClearNamedFramebufferfi(framebuffer: u32, buffer: u32, draw_buffer: i32, depth: f32, stencil: i32) {
    on_draw_fbo(framebuffer, (), || framebuffers::glClearBufferfi(buffer, draw_buffer, depth, stencil));
}

#[no_mangle]
pub unsafe extern "C" fn glInvalidateNamedFramebufferData(_framebuffer: u32, _n: i32, _attachments: *const u32) {}

#[no_mangle]
pub unsafe extern "C" fn glInvalidateNamedFramebufferSubData(
    _framebuffer: u32,
    _n: i32,
    _attachments: *const u32,
    _x: i32,
    _y: i32,
    _width: i32,
    _height: i32,
) {
}

#[no_mangle]
pub extern "C" fn glNamedRenderbufferStorage(renderbuffer: u32, internal: u32, width: i32, height: i32) {
    on_renderbuffer(renderbuffer, || framebuffers::glRenderbufferStorage(gl::RENDERBUFFER, internal, width, height));
}

#[no_mangle]
pub extern "C" fn glNamedRenderbufferStorageMultisample(renderbuffer: u32, samples: i32, internal: u32, width: i32, height: i32) {
    on_renderbuffer(renderbuffer, || {
        framebuffers::glRenderbufferStorageMultisample(gl::RENDERBUFFER, samples, internal, width, height)
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetNamedRenderbufferParameteriv(renderbuffer: u32, pname: u32, params: *mut i32) {
    on_renderbuffer(renderbuffer, || {
        framebuffers::glGetRenderbufferParameteriv(gl::RENDERBUFFER, pname, params)
    });
}

// ---- vertex arrays ----------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn glEnableVertexArrayAttrib(vao: u32, index: u32) {
    on_vao(vao, || vertex::glEnableVertexAttribArray(index));
}

#[no_mangle]
pub extern "C" fn glDisableVertexArrayAttrib(vao: u32, index: u32) {
    on_vao(vao, || vertex::glDisableVertexAttribArray(index));
}

#[no_mangle]
pub extern "C" fn glVertexArrayElementBuffer(vao: u32, buffer: u32) {
    on_vao(vao, || buffers::glBindBuffer(gl::ELEMENT_ARRAY_BUFFER, buffer));
}

#[no_mangle]
pub extern "C" fn glVertexArrayVertexBuffer(vao: u32, binding: u32, buffer: u32, offset: isize, stride: i32) {
    on_vao(vao, || vertex::glBindVertexBuffer(binding, buffer, offset, stride));
}

#[no_mangle]
pub unsafe extern "C" fn glVertexArrayVertexBuffers(
    vao: u32,
    first: u32,
    count: i32,
    buffers: *const u32,
    offsets: *const isize,
    strides: *const i32,
) {
    on_vao(vao, || {
        for i in 0..count.max(0) as usize {
            let binding = first + i as u32;
            if buffers.is_null() {
                vertex::glBindVertexBuffer(binding, 0, 0, 16);
            } else {
                vertex::glBindVertexBuffer(binding, *buffers.add(i), *offsets.add(i), *strides.add(i));
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn glVertexArrayAttribFormat(vao: u32, attrib: u32, size: i32, ty: u32, normalized: u8, offset: u32) {
    on_vao(vao, || vertex::glVertexAttribFormat(attrib, size, ty, normalized, offset));
}

#[no_mangle]
pub extern "C" fn glVertexArrayAttribIFormat(vao: u32, attrib: u32, size: i32, ty: u32, offset: u32) {
    on_vao(vao, || vertex::glVertexAttribIFormat(attrib, size, ty, offset));
}

#[no_mangle]
pub extern "C" fn glVertexArrayAttribBinding(vao: u32, attrib: u32, binding: u32) {
    on_vao(vao, || vertex::glVertexAttribBinding(attrib, binding));
}

#[no_mangle]
pub extern "C" fn glVertexArrayBindingDivisor(vao: u32, binding: u32, divisor: u32) {
    on_vao(vao, || vertex::glVertexBindingDivisor(binding, divisor));
}

// ---- textures and samplers --------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn glTextureStorage1D(texture: u32, levels: i32, internal: u32, width: i32) {
    on_texture(texture, None, |target| textures::glTexStorage1D(target, levels, internal, width));
}

#[no_mangle]
pub extern "C" fn glTextureStorage2D(texture: u32, levels: i32, internal: u32, width: i32, height: i32) {
    on_texture(texture, None, |target| textures::glTexStorage2D(target, levels, internal, width, height));
}

#[no_mangle]
pub extern "C" fn glTextureStorage3D(texture: u32, levels: i32, internal: u32, width: i32, height: i32, depth: i32) {
    on_texture(texture, None, |target| textures::glTexStorage3D(target, levels, internal, width, height, depth));
}

#[no_mangle]
pub extern "C" fn glTextureStorage2DMultisample(texture: u32, samples: i32, internal: u32, width: i32, height: i32, fixed: u8) {
    on_texture(texture, None, |target| {
        textures::glTexImage2DMultisample(target, samples, internal, width, height, fixed)
    });
}

#[no_mangle]
pub extern "C" fn glTextureStorage3DMultisample(
    texture: u32,
    samples: i32,
    internal: u32,
    width: i32,
    height: i32,
    depth: i32,
    fixed: u8,
) {
    on_texture(texture, None, |target| {
        textures::glTexImage3DMultisample(target, samples, internal, width, height, depth, fixed)
    });
}

#[no_mangle]
pub unsafe extern "C" fn glTextureSubImage1D(
    texture: u32,
    level: i32,
    xoffset: i32,
    width: i32,
    format: u32,
    ty: u32,
    pixels: *const c_void,
) {
    on_texture(texture, None, |target| textures::glTexSubImage1D(target, level, xoffset, width, format, ty, pixels));
}

#[no_mangle]
pub unsafe extern "C" fn glTextureSubImage2D(
    texture: u32,
    level: i32,
    xoffset: i32,
    yoffset: i32,
    width: i32,
    height: i32,
    format: u32,
    ty: u32,
    pixels: *const c_void,
) {
    on_texture(texture, None, |target| {
        textures::glTexSubImage2D(target, level, xoffset, yoffset, width, height, format, ty, pixels)
    });
}

/// Cube map faces are addressed as layers.
#[no_mangle]
pub unsafe extern "C" fn glTextureSubImage3D(
    texture: u32,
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
    on_texture(texture, Some(gl::TEXTURE_2D_ARRAY), |target| {
        textures::glTexSubImage3D(target, level, xoffset, yoffset, zoffset, width, height, depth, format, ty, pixels)
    });
}

#[no_mangle]
pub unsafe extern "C" fn glCompressedTextureSubImage2D(
    texture: u32,
    level: i32,
    xoffset: i32,
    yoffset: i32,
    width: i32,
    height: i32,
    format: u32,
    size: i32,
    data: *const c_void,
) {
    on_texture(texture, None, |target| {
        textures::glCompressedTexSubImage2D(target, level, xoffset, yoffset, width, height, format, size, data)
    });
}

#[no_mangle]
pub unsafe extern "C" fn glCompressedTextureSubImage3D(
    texture: u32,
    level: i32,
    xoffset: i32,
    yoffset: i32,
    zoffset: i32,
    width: i32,
    height: i32,
    depth: i32,
    format: u32,
    size: i32,
    data: *const c_void,
) {
    on_texture(texture, Some(gl::TEXTURE_2D_ARRAY), |target| {
        textures::glCompressedTexSubImage3D(
            target, level, xoffset, yoffset, zoffset, width, height, depth, format, size, data,
        )
    });
}

#[no_mangle]
pub extern "C" fn glCopyTextureSubImage1D(texture: u32, level: i32, xoffset: i32, x: i32, y: i32, width: i32) {
    on_texture(texture, None, |target| textures::glCopyTexSubImage1D(target, level, xoffset, x, y, width));
}

#[no_mangle]
pub extern "C" fn glCopyTextureSubImage2D(
    texture: u32,
    level: i32,
    xoffset: i32,
    yoffset: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    on_texture(texture, None, |target| {
        textures::glCopyTexSubImage2D(target, level, xoffset, yoffset, x, y, width, height)
    });
}

#[no_mangle]
pub extern "C" fn glCopyTextureSubImage3D(
    texture: u32,
    level: i32,
    xoffset: i32,
    yoffset: i32,
    zoffset: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    on_texture(texture, Some(gl::TEXTURE_2D_ARRAY), |target| {
        textures::glCopyTexSubImage3D(target, level, xoffset, yoffset, zoffset, x, y, width, height)
    });
}

#[no_mangle]
pub extern "C" fn glTextureParameteri(texture: u32, pname: u32, param: i32) {
    on_texture(texture, None, |target| textures::glTexParameteri(target, pname, param));
}

#[no_mangle]
pub extern "C" fn glTextureParameterf(texture: u32, pname: u32, param: f32) {
    on_texture(texture, None, |target| textures::glTexParameterf(target, pname, param));
}

#[no_mangle]
pub unsafe extern "C" fn glTextureParameteriv(texture: u32, pname: u32, params: *const i32) {
    on_texture(texture, None, |target| textures::glTexParameteriv(target, pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glTextureParameterfv(texture: u32, pname: u32, params: *const f32) {
    on_texture(texture, None, |target| textures::glTexParameterfv(target, pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glTextureParameterIiv(texture: u32, pname: u32, params: *const i32) {
    on_texture(texture, None, |target| textures::glTexParameterIiv(target, pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glTextureParameterIuiv(texture: u32, pname: u32, params: *const u32) {
    on_texture(texture, None, |target| textures::glTexParameterIuiv(target, pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glGetTextureParameteriv(texture: u32, pname: u32, params: *mut i32) {
    on_texture(texture, None, |target| textures::glGetTexParameteriv(target, pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glGetTextureParameterfv(texture: u32, pname: u32, params: *mut f32) {
    on_texture(texture, None, |target| textures::glGetTexParameterfv(target, pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glGetTextureLevelParameteriv(texture: u32, level: i32, pname: u32, params: *mut i32) {
    on_texture(texture, None, |target| textures::glGetTexLevelParameteriv(target, level, pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glGetTextureLevelParameterfv(texture: u32, level: i32, pname: u32, params: *mut f32) {
    on_texture(texture, None, |target| textures::glGetTexLevelParameterfv(target, level, pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glGetTextureImage(texture: u32, level: i32, format: u32, ty: u32, _size: i32, pixels: *mut c_void) {
    on_texture(texture, None, |target| textures::glGetTexImage(target, level, format, ty, pixels));
}

#[no_mangle]
pub extern "C" fn glGenerateTextureMipmap(texture: u32) {
    on_texture(texture, None, |target| textures::glGenerateMipmap(target));
}

#[no_mangle]
pub extern "C" fn glTextureBuffer(texture: u32, internal: u32, buffer: u32) {
    on_texture(texture, None, |target| textures::glTexBuffer(target, internal, buffer));
}

#[no_mangle]
pub unsafe extern "C" fn glCreateSamplers(count: i32, samplers: *mut u32) {
    textures::glGenSamplers(count, samplers);
}
