//! Framebuffers, renderbuffers, clears, blits and pixel reads.

use std::ffi::c_void;

use super::{read_array, recordable, slice, with, write};
use crate::consts as gl;
use crate::context::{self, Context, Shared};
use crate::framebuffer::{self, Attachment, Framebuffer, Renderbuffer, MAX_COLOR_ATTACHMENTS};
use crate::objects::read_names;
use crate::texture;
use crate::transfer;

#[no_mangle]
pub unsafe extern "C" fn glGenFramebuffers(n: i32, framebuffers: *mut u32) {
    with(|c, _| c.fbos.gen_into(n, framebuffers));
}

#[no_mangle]
pub unsafe extern "C" fn glCreateFramebuffers(n: i32, framebuffers: *mut u32) {
    with(|c, _| {
        c.fbos.gen_into(n, framebuffers);
        for name in read_names(n, framebuffers) {
            c.fbos.insert(name, Framebuffer::default());
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glDeleteFramebuffers(n: i32, framebuffers: *const u32) {
    let names = read_names(n, framebuffers);
    with(|c, _| {
        for name in names.into_iter().filter(|&n| n != 0) {
            c.fbos.remove(name);
            if c.state.draw_fbo == name {
                c.state.draw_fbo = 0;
            }
            if c.state.read_fbo == name {
                c.state.read_fbo = 0;
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn glIsFramebuffer(framebuffer: u32) -> u8 {
    context::with(0, |c, _| c.fbos.contains(framebuffer) as u8)
}

#[no_mangle]
pub extern "C" fn glBindFramebuffer(target: u32, framebuffer: u32) {
    recordable(move |c, _| {
        let (draw, read) = match target {
            gl::FRAMEBUFFER => (true, true),
            gl::DRAW_FRAMEBUFFER => (true, false),
            gl::READ_FRAMEBUFFER => (false, true),
            _ => return c.set_error(gl::INVALID_ENUM),
        };
        if framebuffer != 0 {
            c.fbos.get_or_create(framebuffer, Framebuffer::default);
        }
        if draw {
            c.state.draw_fbo = framebuffer;
        }
        if read {
            c.state.read_fbo = framebuffer;
        }
    });
}

fn bound_name(c: &mut Context, target: u32) -> Option<u32> {
    match target {
        gl::FRAMEBUFFER | gl::DRAW_FRAMEBUFFER => Some(c.state.draw_fbo),
        gl::READ_FRAMEBUFFER => Some(c.state.read_fbo),
        _ => {
            c.set_error(gl::INVALID_ENUM);
            None
        }
    }
}

fn attach(c: &mut Context, target: u32, point: u32, attachment: Attachment) {
    let Some(name) = bound_name(c, target) else {
        return;
    };
    // Rendering into the old attachments must end before they can be sampled.
    c.frame.end_pass();
    let Some(fbo) = c.fbos.get_mut(name) else {
        return c.set_error(gl::INVALID_OPERATION);
    };
    match point {
        gl::DEPTH_ATTACHMENT => fbo.depth = attachment,
        gl::STENCIL_ATTACHMENT => fbo.stencil = attachment,
        gl::DEPTH_STENCIL_ATTACHMENT => {
            fbo.depth = attachment;
            fbo.stencil = attachment;
        }
        _ => {
            let index = point.wrapping_sub(gl::COLOR_ATTACHMENT0) as usize;
            match fbo.color.get_mut(index) {
                Some(slot) => *slot = attachment,
                None => c.set_error(gl::INVALID_ENUM),
            }
        }
    }
}

fn attach_texture(c: &mut Context, s: &mut Shared, target: u32, point: u32, texture: u32, level: i32, layer: u32, layered: bool) {
    if texture == 0 {
        return attach(c, target, point, Attachment::None);
    }
    if level < 0 {
        return c.set_error(gl::INVALID_VALUE);
    }
    if !s.textures.contains(texture) {
        return c.set_error(gl::INVALID_OPERATION);
    }
    attach(
        c,
        target,
        point,
        Attachment::Texture {
            name: texture,
            level: level as u32,
            layer,
            layered,
        },
    );
}

#[no_mangle]
pub extern "C" fn glFramebufferTexture(target: u32, attachment: u32, texture: u32, level: i32) {
    with(|c, s| attach_texture(c, s, target, attachment, texture, level, 0, true));
}

#[no_mangle]
pub extern "C" fn glFramebufferTexture1D(target: u32, attachment: u32, _textarget: u32, texture: u32, level: i32) {
    with(|c, s| attach_texture(c, s, target, attachment, texture, level, 0, false));
}

#[no_mangle]
pub extern "C" fn glFramebufferTexture2D(target: u32, attachment: u32, textarget: u32, texture: u32, level: i32) {
    with(|c, s| attach_texture(c, s, target, attachment, texture, level, texture::cube_face(textarget), false));
}

#[no_mangle]
pub extern "C" fn glFramebufferTexture3D(target: u32, attachment: u32, _textarget: u32, texture: u32, level: i32, zoffset: i32) {
    with(|c, s| attach_texture(c, s, target, attachment, texture, level, zoffset.max(0) as u32, false));
}

#[no_mangle]
pub extern "C" fn glFramebufferTextureLayer(target: u32, attachment: u32, texture: u32, level: i32, layer: i32) {
    with(|c, s| attach_texture(c, s, target, attachment, texture, level, layer.max(0) as u32, false));
}

#[no_mangle]
pub extern "C" fn glFramebufferRenderbuffer(target: u32, attachment: u32, _renderbuffer_target: u32, renderbuffer: u32) {
    with(|c, s| {
        let a = if renderbuffer == 0 {
            Attachment::None
        } else if s.renderbuffers.contains(renderbuffer) {
            Attachment::Renderbuffer(renderbuffer)
        } else {
            return c.set_error(gl::INVALID_OPERATION);
        };
        attach(c, target, attachment, a);
    });
}

#[no_mangle]
pub extern "C" fn glCheckFramebufferStatus(target: u32) -> u32 {
    context::with(0, |c, s| {
        if bound_name(c, target).is_none() {
            return 0;
        }
        framebuffer::status(c, s, target)
    })
}

#[no_mangle]
pub unsafe extern "C" fn glGetFramebufferAttachmentParameteriv(target: u32, attachment: u32, pname: u32, params: *mut i32) {
    with(|c, s| {
        let Some(name) = bound_name(c, target) else {
            return;
        };
        let found = if name == 0 {
            Attachment::None
        } else {
            let Some(fbo) = c.fbos.get(name) else {
                return c.set_error(gl::INVALID_OPERATION);
            };
            match attachment {
                gl::DEPTH_ATTACHMENT | gl::DEPTH_STENCIL_ATTACHMENT => fbo.depth,
                gl::STENCIL_ATTACHMENT => fbo.stencil,
                _ => {
                    let index = attachment.wrapping_sub(gl::COLOR_ATTACHMENT0) as usize;
                    match fbo.color.get(index) {
                        Some(a) => *a,
                        None => return c.set_error(gl::INVALID_ENUM),
                    }
                }
            }
        };
        let kind = match found {
            _ if name == 0 => gl::FRAMEBUFFER_DEFAULT,
            Attachment::None => gl::NONE,
            Attachment::Texture { .. } => gl::TEXTURE,
            Attachment::Renderbuffer(_) => gl::RENDERBUFFER,
        };
        let surface = framebuffer::surface(c, s, found);
        let format = surface.as_ref().map(|s| s.info.format);
        let bits = |channel: u8| {
            format.map_or(8, |f| {
                if f.components() > channel {
                    f.block_copy_size(None).map_or(8, |b| b as i32 * 8 / f.components() as i32)
                } else {
                    0
                }
            })
        };
        let v = match pname {
            gl::FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE => kind as i32,
            gl::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME => match found {
                Attachment::Texture { name, .. } => name as i32,
                Attachment::Renderbuffer(name) => name as i32,
                Attachment::None => 0,
            },
            gl::FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL => match found {
                Attachment::Texture { level, .. } => level as i32,
                _ => 0,
            },
            gl::FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE => match found {
                Attachment::Texture { name, layer, .. }
                    if s.textures.get(name).is_some_and(|t| t.target == gl::TEXTURE_CUBE_MAP) =>
                {
                    (gl::TEXTURE_CUBE_MAP_POSITIVE_X + layer) as i32
                }
                _ => 0,
            },
            gl::FRAMEBUFFER_ATTACHMENT_TEXTURE_LAYER => match found {
                Attachment::Texture { layer, .. } => layer as i32,
                _ => 0,
            },
            gl::FRAMEBUFFER_ATTACHMENT_LAYERED => matches!(found, Attachment::Texture { layered: true, .. }) as i32,
            gl::FRAMEBUFFER_ATTACHMENT_RED_SIZE => bits(0),
            gl::FRAMEBUFFER_ATTACHMENT_GREEN_SIZE => bits(1),
            gl::FRAMEBUFFER_ATTACHMENT_BLUE_SIZE => bits(2),
            gl::FRAMEBUFFER_ATTACHMENT_ALPHA_SIZE => bits(3),
            gl::FRAMEBUFFER_ATTACHMENT_DEPTH_SIZE => format.map_or(24, |f| if f.has_depth_aspect() { 24 } else { 0 }),
            gl::FRAMEBUFFER_ATTACHMENT_STENCIL_SIZE => format.map_or(8, |f| if f.has_stencil_aspect() { 8 } else { 0 }),
            gl::FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE => match format.and_then(|f| f.sample_type(None, None)) {
                Some(wgpu::TextureSampleType::Sint) => gl::INT as i32,
                Some(wgpu::TextureSampleType::Uint) => gl::UNSIGNED_INT as i32,
                Some(wgpu::TextureSampleType::Depth) => gl::FLOAT as i32,
                _ => gl::UNSIGNED_NORMALIZED as i32,
            },
            gl::FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING => {
                if format.is_some_and(|f| f != f.remove_srgb_suffix()) {
                    gl::SRGB as i32
                } else {
                    gl::LINEAR as i32
                }
            }
            _ => return c.set_error(gl::INVALID_ENUM),
        };
        write(params, v);
    });
}

// ---- renderbuffers ----------------------------------------------------------------------------

#[no_mangle]
pub unsafe extern "C" fn glGenRenderbuffers(n: i32, renderbuffers: *mut u32) {
    with(|_, s| s.renderbuffers.gen_into(n, renderbuffers));
}

#[no_mangle]
pub unsafe extern "C" fn glCreateRenderbuffers(n: i32, renderbuffers: *mut u32) {
    with(|_, s| {
        s.renderbuffers.gen_into(n, renderbuffers);
        for name in read_names(n, renderbuffers) {
            s.renderbuffers.insert(name, Renderbuffer::default());
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glDeleteRenderbuffers(n: i32, renderbuffers: *const u32) {
    let names = read_names(n, renderbuffers);
    with(|c, s| {
        for name in names.into_iter().filter(|&n| n != 0) {
            s.renderbuffers.remove(name);
            if c.state.renderbuffer == name {
                c.state.renderbuffer = 0;
            }
            for fbo_name in [c.state.draw_fbo, c.state.read_fbo] {
                if let Some(fbo) = c.fbos.get_mut(fbo_name) {
                    for a in fbo.color.iter_mut().chain([&mut fbo.depth, &mut fbo.stencil]) {
                        if *a == Attachment::Renderbuffer(name) {
                            *a = Attachment::None;
                        }
                    }
                }
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn glIsRenderbuffer(renderbuffer: u32) -> u8 {
    context::with(0, |_, s| s.renderbuffers.contains(renderbuffer) as u8)
}

#[no_mangle]
pub extern "C" fn glBindRenderbuffer(target: u32, renderbuffer: u32) {
    with(|c, s| {
        if target != gl::RENDERBUFFER {
            return c.set_error(gl::INVALID_ENUM);
        }
        if renderbuffer != 0 {
            s.renderbuffers.get_or_create(renderbuffer, Renderbuffer::default);
        }
        c.state.renderbuffer = renderbuffer;
    });
}

#[no_mangle]
pub extern "C" fn glRenderbufferStorage(_target: u32, internal: u32, width: i32, height: i32) {
    with(|c, s| transfer::renderbuffer_storage(c, s, 0, internal, width, height));
}

#[no_mangle]
pub extern "C" fn glRenderbufferStorageMultisample(_target: u32, samples: i32, internal: u32, width: i32, height: i32) {
    with(|c, s| transfer::renderbuffer_storage(c, s, samples, internal, width, height));
}

#[no_mangle]
pub unsafe extern "C" fn glGetRenderbufferParameteriv(_target: u32, pname: u32, params: *mut i32) {
    with(|c, s| {
        let Some(rb) = s.renderbuffers.get(c.state.renderbuffer) else {
            return c.set_error(gl::INVALID_OPERATION);
        };
        let format = rb.info.map(|i| i.format);
        let bits = |channel: u8| {
            format.map_or(0, |f| {
                if !f.has_depth_aspect() && f.components() > channel {
                    f.block_copy_size(None).map_or(8, |b| b as i32 * 8 / f.components() as i32)
                } else {
                    0
                }
            })
        };
        let v = match pname {
            gl::RENDERBUFFER_WIDTH => rb.width as i32,
            gl::RENDERBUFFER_HEIGHT => rb.height as i32,
            gl::RENDERBUFFER_INTERNAL_FORMAT => {
                if rb.internal_format == 0 {
                    gl::RGBA as i32
                } else {
                    rb.internal_format as i32
                }
            }
            gl::RENDERBUFFER_SAMPLES => if rb.samples > 1 { rb.samples as i32 } else { 0 },
            gl::RENDERBUFFER_RED_SIZE => bits(0),
            gl::RENDERBUFFER_GREEN_SIZE => bits(1),
            gl::RENDERBUFFER_BLUE_SIZE => bits(2),
            gl::RENDERBUFFER_ALPHA_SIZE => bits(3),
            gl::RENDERBUFFER_DEPTH_SIZE => format.map_or(0, |f| if f.has_depth_aspect() { 24 } else { 0 }),
            gl::RENDERBUFFER_STENCIL_SIZE => format.map_or(0, |f| if f.has_stencil_aspect() { 8 } else { 0 }),
            _ => return c.set_error(gl::INVALID_ENUM),
        };
        write(params, v);
    });
}

// ---- draw and read buffers ---------------------------------------------------------------------

fn set_draw_buffers(c: &mut Context, buffers: &[u32]) {
    if buffers.len() > MAX_COLOR_ATTACHMENTS {
        return c.set_error(gl::INVALID_VALUE);
    }
    c.frame.end_pass();
    if c.state.draw_fbo == 0 {
        c.default_fb.draw_buffer = buffers.first().copied().unwrap_or(gl::NONE);
        return;
    }
    let mut list = [gl::NONE; MAX_COLOR_ATTACHMENTS];
    for (slot, &b) in list.iter_mut().zip(buffers) {
        if b != gl::NONE && !(gl::COLOR_ATTACHMENT0..gl::COLOR_ATTACHMENT0 + 8).contains(&b) {
            return c.set_error(gl::INVALID_ENUM);
        }
        *slot = b;
    }
    if let Some(fbo) = c.fbos.get_mut(c.state.draw_fbo) {
        fbo.draw_buffers = list;
    }
}

#[no_mangle]
pub extern "C" fn glDrawBuffer(buffer: u32) {
    recordable(move |c, _| set_draw_buffers(c, &[buffer]));
}

#[no_mangle]
pub unsafe extern "C" fn glDrawBuffers(n: i32, buffers: *const u32) {
    let list = slice(buffers, n.max(0) as usize).to_vec();
    recordable(move |c, _| set_draw_buffers(c, &list));
}

#[no_mangle]
pub extern "C" fn glReadBuffer(buffer: u32) {
    recordable(move |c, _| {
        if c.state.read_fbo == 0 {
            c.default_fb.read_buffer = buffer;
        } else if let Some(fbo) = c.fbos.get_mut(c.state.read_fbo) {
            fbo.read_buffer = buffer;
        }
    });
}

// ---- clears, blits and reads --------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn glClear(mask: u32) {
    recordable(move |c, s| transfer::clear(c, s, mask));
}

#[no_mangle]
pub unsafe extern "C" fn glClearBufferfv(buffer: u32, draw_buffer: i32, value: *const f32) {
    if buffer == gl::DEPTH {
        let [d] = read_array::<f32, 1>(value);
        recordable(move |c, s| transfer::clear_buffer(c, s, buffer, draw_buffer, [0.0; 4], Some(d), None));
    } else {
        let color = read_array::<f32, 4>(value).map(f64::from);
        recordable(move |c, s| transfer::clear_buffer(c, s, buffer, draw_buffer, color, None, None));
    }
}

#[no_mangle]
pub unsafe extern "C" fn glClearBufferiv(buffer: u32, draw_buffer: i32, value: *const i32) {
    if buffer == gl::STENCIL {
        let [v] = read_array::<i32, 1>(value);
        recordable(move |c, s| transfer::clear_buffer(c, s, buffer, draw_buffer, [0.0; 4], None, Some(v as u32)));
    } else {
        let color = read_array::<i32, 4>(value).map(f64::from);
        recordable(move |c, s| transfer::clear_buffer(c, s, buffer, draw_buffer, color, None, None));
    }
}

#[no_mangle]
pub unsafe extern "C" fn glClearBufferuiv(buffer: u32, draw_buffer: i32, value: *const u32) {
    let color = read_array::<u32, 4>(value).map(f64::from);
    recordable(move |c, s| transfer::clear_buffer(c, s, buffer, draw_buffer, color, None, None));
}

#[no_mangle]
pub extern "C" fn glClearBufferfi(buffer: u32, draw_buffer: i32, depth: f32, stencil: i32) {
    recordable(move |c, s| {
        transfer::clear_buffer(c, s, buffer, draw_buffer, [0.0; 4], Some(depth), Some(stencil as u32))
    });
}

#[no_mangle]
pub extern "C" fn glBlitFramebuffer(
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
    recordable(move |c, s| {
        transfer::blit_framebuffer(
            c,
            s,
            [src_x0, src_y0, src_x1, src_y1],
            [dst_x0, dst_y0, dst_x1, dst_y1],
            mask,
            filter,
        )
    });
}

#[no_mangle]
pub unsafe extern "C" fn glReadPixels(x: i32, y: i32, width: i32, height: i32, format: u32, ty: u32, pixels: *mut c_void) {
    with(|c, s| transfer::read_pixels(c, s, (x, y, width, height), (format, ty), pixels.cast()));
}

#[no_mangle]
pub unsafe extern "C" fn glReadnPixels(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    format: u32,
    ty: u32,
    _bufsize: i32,
    data: *mut c_void,
) {
    glReadPixels(x, y, width, height, format, ty, data);
}

#[no_mangle]
pub unsafe extern "C" fn glInvalidateFramebuffer(_target: u32, _n: i32, _attachments: *const u32) {}

#[no_mangle]
pub unsafe extern "C" fn glInvalidateSubFramebuffer(
    _target: u32,
    _n: i32,
    _attachments: *const u32,
    _x: i32,
    _y: i32,
    _width: i32,
    _height: i32,
) {
}
