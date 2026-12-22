//! Pixel transfers: texture uploads, readback, mipmaps, clears and framebuffer blits.

use std::borrow::Cow;

use crate::blit::{source_kind, Blit, ClearRect, SourceKind};
use crate::consts as gl;
use crate::context::{Context, Shared};
use crate::formats::{self, FormatInfo};
use crate::framebuffer::{self, Surface};
use crate::pass::ClearValues;
use crate::state::PixelStore;
use crate::texture::{self, Texture};

/// Name of the texture bound to `target` on the active unit.
pub fn bound_texture(c: &mut Context, target: u32) -> Option<u32> {
    let Some(slot) = texture::target_index(target) else {
        c.set_error(gl::INVALID_ENUM);
        return None;
    };
    let name = c.state.textures[c.state.active_texture][slot];
    if name == 0 {
        c.set_error(gl::INVALID_OPERATION);
        return None;
    }
    Some(name)
}

/// The binding target an image target belongs to.
fn base_target(target: u32) -> u32 {
    if (gl::TEXTURE_CUBE_MAP_POSITIVE_X..=gl::TEXTURE_CUBE_MAP_NEGATIVE_Z).contains(&target) {
        gl::TEXTURE_CUBE_MAP
    } else {
        target
    }
}

fn is_proxy(target: u32) -> bool {
    matches!(
        target,
        gl::PROXY_TEXTURE_1D
            | gl::PROXY_TEXTURE_2D
            | gl::PROXY_TEXTURE_3D
            | gl::PROXY_TEXTURE_CUBE_MAP
            | gl::PROXY_TEXTURE_RECTANGLE
            | gl::PROXY_TEXTURE_1D_ARRAY
            | gl::PROXY_TEXTURE_2D_ARRAY
    )
}

/// Client memory or pixel unpack buffer contents.
fn unpack_source<'a>(c: &mut Context, s: &'a Shared, pointer: *const u8, length: usize) -> Option<Cow<'a, [u8]>> {
    let pbo = c.state.pixel_unpack_buffer;
    if pbo != 0 {
        let offset = pointer as usize;
        match s.buffers.get(pbo).and_then(|b| b.data.get(offset..offset.checked_add(length)?)) {
            Some(d) => Some(Cow::Borrowed(d)),
            None => {
                c.set_error(gl::INVALID_OPERATION);
                None
            }
        }
    } else if pointer.is_null() {
        None
    } else {
        // SAFETY: GL requires the client image to be `length` bytes.
        Some(Cow::Borrowed(unsafe { std::slice::from_raw_parts(pointer, length) }))
    }
}

/// Converts a client image of `size` texels for `info`.
fn client_image(
    c: &mut Context,
    s: &Shared,
    pointer: *const u8,
    (format, ty): (u32, u32),
    size: (usize, usize, usize),
    info: FormatInfo,
    dims: u32,
) -> Option<Vec<u8>> {
    c.frame.flush_if_large();
    let store = c.state.unpack;
    let Some(layout) = formats::layout(format, ty, &store, size.0, size.1, size.2, dims == 3) else {
        c.set_error(gl::INVALID_ENUM);
        return None;
    };
    let source = unpack_source(c, s, pointer, layout.end)?;
    formats::unpack(&source, format, ty, &store, size, info, dims == 3)
}

/// Storage size of a level for an image specified on `target`.
fn level_extent(target: u32, w: i32, h: i32, d: i32) -> (u32, u32, u32) {
    let (w, h, d) = (w as u32, h as u32, d as u32);
    match base_target(target) {
        gl::TEXTURE_1D => (w, 1, 1),
        gl::TEXTURE_1D_ARRAY => (w, 1, h),
        gl::TEXTURE_CUBE_MAP => (w, h, 6),
        gl::TEXTURE_3D | gl::TEXTURE_2D_ARRAY | gl::TEXTURE_CUBE_MAP_ARRAY => (w, h, d),
        _ => (w, h, 1),
    }
}

/// Texel region (origin, size) of a sub-image specified with GL coordinates.
fn region(target: u32, (x, y, z): (i32, i32, i32), (w, h, d): (i32, i32, i32)) -> ((u32, u32, u32), (u32, u32, u32)) {
    let (x, y, z, w, h, d) = (x as u32, y as u32, z as u32, w as u32, h as u32, d as u32);
    match base_target(target) {
        gl::TEXTURE_1D => ((x, 0, 0), (w, 1, 1)),
        gl::TEXTURE_1D_ARRAY => ((x, 0, y), (w, 1, h)),
        gl::TEXTURE_CUBE_MAP => ((x, y, texture::cube_face(target)), (w, h, 1)),
        gl::TEXTURE_3D | gl::TEXTURE_2D_ARRAY | gl::TEXTURE_CUBE_MAP_ARRAY => ((x, y, z), (w, h, d)),
        _ => ((x, y, 0), (w, h, 1)),
    }
}

pub fn tex_image(
    c: &mut Context,
    s: &mut Shared,
    target: u32,
    level: i32,
    internal: u32,
    (w, h, d): (i32, i32, i32),
    border: i32,
    (format, ty): (u32, u32),
    pixels: *const u8,
    dims: u32,
) {
    if level < 0 || w < 0 || h < 0 || d < 0 || border != 0 {
        return c.set_error(gl::INVALID_VALUE);
    }
    let info = formats::internal_format(internal, ty, c.gpu.features);
    if is_proxy(target) {
        let max = c.gpu.limits.max_texture_dimension_2d as i32;
        c.proxy_image = if info.is_some() && w <= max && h <= max {
            (w, h, d, internal)
        } else {
            (0, 0, 0, 0)
        };
        return;
    }
    let Some(name) = bound_texture(c, target) else {
        return;
    };
    let Some(info) = info else {
        log::warn!("unsupported texture internal format {internal:#x}");
        return c.set_error(gl::INVALID_ENUM);
    };
    let size = level_extent(target, w, h, d);
    let Some(tex) = s.textures.get_mut(name) else {
        return;
    };
    if tex.target == 0 {
        tex.target = base_target(target);
    }
    tex.internal_format = internal;
    if size.0 == 0 || size.1 == 0 || size.2 == 0 {
        return;
    }
    let level = level as u32;
    if !tex.ensure_level(&mut c.frame, level, size, info) {
        return c.set_error(gl::INVALID_VALUE);
    }
    if pixels.is_null() && c.state.pixel_unpack_buffer == 0 {
        return;
    }
    let (origin, upload) = region(target, (0, 0, 0), (w, h, d));
    let image = (w.max(0) as usize, h.max(1) as usize, if dims == 3 { d as usize } else { 1 });
    let image = if dims == 1 { (image.0, 1, 1) } else { image };
    let Some(data) = client_image(c, s, pixels, (format, ty), image, info, dims) else {
        return;
    };
    let auto = {
        let Some(tex) = s.textures.get_mut(name) else {
            return;
        };
        tex.write(&mut c.frame, level, origin, upload, &data);
        tex.auto_mipmap && level == 0
    };
    if auto {
        generate_mipmap_of(c, s, name);
    }
}

pub fn tex_sub_image(
    c: &mut Context,
    s: &mut Shared,
    target: u32,
    level: i32,
    offset: (i32, i32, i32),
    size: (i32, i32, i32),
    (format, ty): (u32, u32),
    pixels: *const u8,
    dims: u32,
) {
    let negative = [offset.0, offset.1, offset.2, size.0, size.1, size.2, level].iter().any(|&v| v < 0);
    if negative {
        return c.set_error(gl::INVALID_VALUE);
    }
    let Some(name) = bound_texture(c, target) else {
        return;
    };
    let level = level as u32;
    let Some(info) = s.textures.get(name).filter(|t| t.has_level(level)).and_then(|t| t.info) else {
        return c.set_error(gl::INVALID_OPERATION);
    };
    let (origin, extent) = region(target, offset, size);
    let (lw, lh, ld) = s.textures.get(name).map(|t| t.level_size(level)).unwrap_or_default();
    if origin.0 + extent.0 > lw || origin.1 + extent.1 > lh || origin.2 + extent.2 > ld {
        return c.set_error(gl::INVALID_VALUE);
    }
    if extent.0 == 0 || extent.1 == 0 || extent.2 == 0 {
        return;
    }
    let image = match dims {
        1 => (size.0 as usize, 1, 1),
        2 => (size.0 as usize, size.1 as usize, 1),
        _ => (size.0 as usize, size.1 as usize, size.2 as usize),
    };
    let Some(data) = client_image(c, s, pixels, (format, ty), image, info, dims) else {
        return;
    };
    let auto = {
        let Some(tex) = s.textures.get_mut(name) else {
            return;
        };
        tex.write(&mut c.frame, level, origin, extent, &data);
        tex.auto_mipmap && level == 0
    };
    if auto {
        generate_mipmap_of(c, s, name);
    }
}

pub fn compressed_tex_image(
    c: &mut Context,
    s: &mut Shared,
    target: u32,
    level: i32,
    internal: u32,
    (w, h, d): (i32, i32, i32),
    image_size: i32,
    data: *const u8,
) {
    if level < 0 || w < 0 || h < 0 || d < 0 || image_size < 0 {
        return c.set_error(gl::INVALID_VALUE);
    }
    let Some(info) = formats::internal_format(internal, gl::UNSIGNED_BYTE, c.gpu.features)
        .filter(|i| i.format.block_dimensions() != (1, 1))
    else {
        return c.set_error(gl::INVALID_ENUM);
    };
    let Some(name) = bound_texture(c, target) else {
        return;
    };
    let size = level_extent(target, w, h, d);
    let Some(tex) = s.textures.get_mut(name) else {
        return;
    };
    if tex.target == 0 {
        tex.target = base_target(target);
    }
    tex.internal_format = internal;
    if size.0 == 0 || size.1 == 0 {
        return;
    }
    if !tex.ensure_level(&mut c.frame, level as u32, size, info) {
        return c.set_error(gl::INVALID_VALUE);
    }
    let Some(bytes) = unpack_source(c, s, data, image_size as usize).map(Cow::into_owned) else {
        return;
    };
    let (origin, extent) = region(target, (0, 0, 0), (w, h, d));
    if let Some(tex) = s.textures.get_mut(name) {
        tex.write(&mut c.frame, level as u32, origin, extent, &bytes);
    }
}

pub fn compressed_tex_sub_image(
    c: &mut Context,
    s: &mut Shared,
    target: u32,
    level: i32,
    offset: (i32, i32, i32),
    size: (i32, i32, i32),
    image_size: i32,
    data: *const u8,
) {
    let Some(name) = bound_texture(c, target) else {
        return;
    };
    let level = level.max(0) as u32;
    if !s.textures.get(name).is_some_and(|t| t.has_level(level)) {
        return c.set_error(gl::INVALID_OPERATION);
    }
    let Some(bytes) = unpack_source(c, s, data, image_size.max(0) as usize).map(Cow::into_owned) else {
        return;
    };
    let (origin, extent) = region(target, offset, size);
    if let Some(tex) = s.textures.get_mut(name) {
        tex.write(&mut c.frame, level, origin, extent, &bytes);
    }
}

pub fn tex_storage(
    c: &mut Context,
    s: &mut Shared,
    target: u32,
    levels: i32,
    internal: u32,
    (w, h, d): (i32, i32, i32),
    samples: i32,
) {
    if levels < 1 || w < 1 || h < 1 || d < 1 {
        return c.set_error(gl::INVALID_VALUE);
    }
    let Some(info) = formats::internal_format(internal, gl::UNSIGNED_BYTE, c.gpu.features) else {
        return c.set_error(gl::INVALID_ENUM);
    };
    let Some(name) = bound_texture(c, target) else {
        return;
    };
    let size = level_extent(target, w, h, d);
    let samples = if samples > 1 { 4 } else { 1 };
    let gpu = c.gpu.clone();
    let Some(tex) = s.textures.get_mut(name) else {
        return;
    };
    if tex.target == 0 {
        tex.target = base_target(target);
    }
    tex.internal_format = internal;
    if !tex.storage(&gpu, levels as u32, size, info, samples) {
        c.set_error(gl::INVALID_VALUE);
    }
}

pub fn renderbuffer_storage(c: &mut Context, s: &mut Shared, samples: i32, internal: u32, width: i32, height: i32) {
    let max = c.gpu.limits.max_texture_dimension_2d as i32;
    if width < 0 || height < 0 || width > max || height > max || samples < 0 {
        return c.set_error(gl::INVALID_VALUE);
    }
    let Some(info) = formats::internal_format(internal, gl::UNSIGNED_BYTE, c.gpu.features) else {
        return c.set_error(gl::INVALID_ENUM);
    };
    let name = c.state.renderbuffer;
    let gpu = c.gpu.clone();
    let Some(rb) = s.renderbuffers.get_mut(name) else {
        return c.set_error(gl::INVALID_OPERATION);
    };
    if !texture::renderable(&gpu, info.format) {
        log::warn!("renderbuffer format {:?} is not renderable", info.format);
        return c.set_error(gl::INVALID_ENUM);
    }
    let samples = if samples > 1 { 4 } else { 1 };
    rb.width = width as u32;
    rb.height = height as u32;
    rb.samples = samples;
    rb.internal_format = internal;
    rb.info = Some(info);
    rb.view = None;
    rb.tex = (width > 0 && height > 0).then(|| {
        let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        if samples == 1 {
            usage |= wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
        }
        usage |= texture::features_of(&gpu, info.format).allowed_usages & wgpu::TextureUsages::TEXTURE_BINDING;
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("renderbuffer"),
            size: wgpu::Extent3d {
                width: width as u32,
                height: height as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: info.format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    });
}

pub fn tex_buffer(c: &mut Context, s: &mut Shared, internal: u32, buffer: u32) {
    let Some(name) = bound_texture(c, gl::TEXTURE_BUFFER) else {
        return;
    };
    if let Some(tex) = s.textures.get_mut(name) {
        tex.target = gl::TEXTURE_BUFFER;
        tex.buffer = buffer;
        tex.buffer_format = internal;
        tex.buffer_version = 0;
    }
}

// ---------------------------------------------------------------------------------------------
// Views and copies

fn view_of(texture: &wgpu::Texture, level: u32, layer: u32, aspect: wgpu::TextureAspect, sampled: bool) -> wgpu::TextureView {
    let usage = if sampled {
        wgpu::TextureUsages::TEXTURE_BINDING
    } else {
        wgpu::TextureUsages::RENDER_ATTACHMENT
    };
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2),
        usage: Some(usage),
        aspect,
        base_mip_level: level,
        mip_level_count: Some(1),
        base_array_layer: layer,
        array_layer_count: Some(1),
        ..Default::default()
    })
}

fn source_view(surface: &Surface) -> Option<wgpu::TextureView> {
    if surface.is_3d || !surface.texture.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING) {
        return None;
    }
    let aspect = if surface.info.format.has_depth_aspect() {
        wgpu::TextureAspect::DepthOnly
    } else {
        wgpu::TextureAspect::All
    };
    Some(view_of(&surface.texture, surface.level, surface.layer, aspect, true))
}

fn copy_info(surface: &Surface, x: u32, y: u32) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        texture: &surface.texture,
        mip_level: surface.level,
        origin: wgpu::Origin3d {
            x,
            y,
            z: surface.layer,
        },
        aspect: wgpu::TextureAspect::All,
    }
}

/// A single-sample copy of a multisampled surface.
fn resolve(c: &mut Context, surface: &Surface) -> Option<Surface> {
    let format = surface.info.format;
    if format.has_depth_aspect() {
        return None;
    }
    let texture = c.gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("resolve"),
        size: wgpu::Extent3d {
            width: surface.width,
            height: surface.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let source = surface.texture.create_view(&Default::default());
    let target = texture.create_view(&Default::default());
    c.frame.encoder().begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("resolve"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &source,
            depth_slice: None,
            resolve_target: Some(&target),
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    Some(Surface {
        texture,
        info: surface.info,
        level: 0,
        layer: 0,
        width: surface.width,
        height: surface.height,
        samples: 1,
        name: 0,
        is_3d: false,
    })
}

/// A temporary copy of one level and layer, for reading a surface that is also written.
fn temporary_copy(c: &mut Context, surface: &Surface) -> Surface {
    let texture = c.gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("copy"),
        size: wgpu::Extent3d {
            width: surface.width,
            height: surface.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: surface.info.format,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let destination = Surface {
        texture: texture.clone(),
        info: surface.info,
        level: 0,
        layer: 0,
        width: surface.width,
        height: surface.height,
        samples: 1,
        name: 0,
        is_3d: false,
    };
    c.frame.encoder().copy_texture_to_texture(
        copy_info(surface, 0, 0),
        copy_info(&destination, 0, 0),
        wgpu::Extent3d {
            width: surface.width,
            height: surface.height,
            depth_or_array_layers: 1,
        },
    );
    destination
}

fn same_storage(a: wgpu::TextureFormat, b: wgpu::TextureFormat) -> bool {
    a.remove_srgb_suffix() == b.remove_srgb_suffix()
}

/// Copies `src` rectangle of `from` into the `dst` rectangle of `to`, scaling and mirroring as
/// the coordinates say. Both are (x0, y0, x1, y1).
fn transfer_surface(
    c: &mut Context,
    from: Surface,
    to: &Surface,
    src: [i32; 4],
    dst: [i32; 4],
    linear: bool,
    scissor: Option<(u32, u32, u32, u32)>,
) {
    let mut from = from;
    if from.samples > 1 {
        match resolve(c, &from) {
            Some(r) => from = r,
            None => {
                log::warn!("multisample depth resolve is not supported");
                return;
            }
        }
    }
    let depth = from.info.format.has_depth_aspect() || from.info.format.has_stencil_aspect();
    let identical = src[2] - src[0] == dst[2] - dst[0] && src[3] - src[1] == dst[3] - dst[1] && src[2] > src[0] && src[3] > src[1];
    let inside = |r: [i32; 4], s: &Surface| r[0] >= 0 && r[1] >= 0 && r[2] <= s.width as i32 && r[3] <= s.height as i32;
    let covers_dst = scissor.is_none_or(|(x, y, w, h)| {
        x as i32 <= dst[0] && y as i32 <= dst[1] && (x + w) as i32 >= dst[2] && (y + h) as i32 >= dst[3]
    });
    let full = src == [0, 0, from.width as i32, from.height as i32] && dst == [0, 0, to.width as i32, to.height as i32];
    let distinct = from.texture != to.texture || from.level != to.level || from.layer != to.layer;
    if identical
        && covers_dst
        && inside(src, &from)
        && inside(dst, to)
        && same_storage(from.info.format, to.info.format)
        && to.samples == 1
        && distinct
        && (!depth || full)
    {
        let mut destination = copy_info(to, dst[0] as u32, dst[1] as u32);
        if to.is_3d {
            destination.origin.z = to.layer;
        }
        c.frame.encoder().copy_texture_to_texture(
            copy_info(&from, src[0] as u32, src[1] as u32),
            destination,
            wgpu::Extent3d {
                width: (src[2] - src[0]) as u32,
                height: (src[3] - src[1]) as u32,
                depth_or_array_layers: 1,
            },
        );
        return;
    }
    if !distinct {
        from = temporary_copy(c, &from);
    }
    let Some(source) = source_view(&from) else {
        log::warn!("cannot sample blit source {:?}", from.info.format);
        return;
    };
    if to.samples > 1 || !to.texture.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT) {
        log::warn!("cannot blit into {:?}", to.info.format);
        return;
    }
    let kind = source_kind(from.info.format, c.gpu.features);
    let to_kind = source_kind(to.info.format, c.gpu.features);
    let numeric_class = |k: SourceKind| match k {
        SourceKind::Int => 1,
        SourceKind::Uint => 2,
        SourceKind::Depth => 3,
        _ => 0,
    };
    if numeric_class(kind) != numeric_class(to_kind) {
        return c.set_error(gl::INVALID_OPERATION);
    }
    let aspect = wgpu::TextureAspect::All;
    let target = if to.is_3d {
        to.texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            usage: Some(wgpu::TextureUsages::RENDER_ATTACHMENT),
            base_mip_level: to.level,
            mip_level_count: Some(1),
            ..Default::default()
        })
    } else {
        view_of(&to.texture, to.level, to.layer, aspect, false)
    };
    let Context { blitter, frame, .. } = c;
    blitter.blit(
        frame,
        Blit {
            source: &source,
            kind,
            target: &target,
            target_format: to.info.format,
            depth_slice: to.is_3d.then_some(to.layer),
            target_size: (to.width, to.height),
            src: src.map(|v| v as f32),
            dst: dst.map(|v| v as f32),
            linear,
            scissor,
        },
    );
}

fn scissor_of(c: &Context, width: u32, height: u32) -> Option<Option<(u32, u32, u32, u32)>> {
    if !c.state.enables.scissor_test {
        return Some(None);
    }
    let [x, y, w, h] = c.state.scissor.map(i64::from);
    let (x0, y0) = (x.max(0), y.max(0));
    let (x1, y1) = ((x + w).min(width as i64), (y + h).min(height as i64));
    (x1 > x0 && y1 > y0).then(|| Some((x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32)))
}

pub fn blit_framebuffer(c: &mut Context, s: &mut Shared, src: [i32; 4], dst: [i32; 4], mask: u32, filter: u32) {
    if mask & !(gl::COLOR_BUFFER_BIT | gl::DEPTH_BUFFER_BIT | gl::STENCIL_BUFFER_BIT) != 0 {
        return c.set_error(gl::INVALID_VALUE);
    }
    if filter != gl::NEAREST && filter != gl::LINEAR {
        return c.set_error(gl::INVALID_ENUM);
    }
    for (bit, depth) in [
        (gl::COLOR_BUFFER_BIT, false),
        (gl::DEPTH_BUFFER_BIT | gl::STENCIL_BUFFER_BIT, true),
    ] {
        if mask & bit == 0 {
            continue;
        }
        if framebuffer::read_surface(c, s, depth).is_none() {
            continue;
        }
        for to in framebuffer::draw_surfaces(c, s, depth) {
            let Some(from) = framebuffer::read_surface(c, s, depth) else {
                break;
            };
            let Some(scissor) = scissor_of(c, to.width, to.height) else {
                continue;
            };
            transfer_surface(c, from, &to, src, dst, filter == gl::LINEAR && !depth, scissor);
        }
    }
}

pub fn copy_tex_sub_image(
    c: &mut Context,
    s: &mut Shared,
    target: u32,
    level: i32,
    offset: (i32, i32, i32),
    (x, y, w, h): (i32, i32, i32, i32),
) {
    if level < 0 || w < 0 || h < 0 {
        return c.set_error(gl::INVALID_VALUE);
    }
    let Some(name) = bound_texture(c, target) else {
        return;
    };
    let level = level as u32;
    let epoch = c.frame.epoch;
    let (origin, _) = region(target, offset, (w, h, 1));
    let Some(tex) = s.textures.get_mut(name).filter(|t| t.has_level(level)) else {
        return c.set_error(gl::INVALID_OPERATION);
    };
    let (Some(info), Some(texture)) = (tex.info, tex.tex.clone()) else {
        return c.set_error(gl::INVALID_OPERATION);
    };
    let (lw, lh, _) = tex.level_size(level);
    tex.used_epoch = epoch;
    let is_3d = tex.target == gl::TEXTURE_3D;
    let samples = tex.samples;
    let depth = info.format.has_depth_aspect();
    let Some(from) = framebuffer::read_surface(c, s, depth) else {
        return c.set_error(gl::INVALID_FRAMEBUFFER_OPERATION);
    };
    let to = Surface {
        texture,
        info,
        level,
        layer: origin.2,
        width: lw,
        height: lh,
        samples,
        name,
        is_3d,
    };
    // Clip to the source; pixels outside it are undefined.
    let (sx0, sy0) = (x.max(0), y.max(0));
    let (sx1, sy1) = ((x + w).min(from.width as i32), (y + h).min(from.height as i32));
    let (dx0, dy0) = (origin.0 as i32 + sx0 - x, origin.1 as i32 + sy0 - y);
    let (dx1, dy1) = ((dx0 + sx1 - sx0).min(lw as i32), (dy0 + sy1 - sy0).min(lh as i32));
    if dx1 <= dx0 || dy1 <= dy0 {
        return;
    }
    let src = [sx0, sy0, sx0 + dx1 - dx0, sy0 + dy1 - dy0];
    transfer_surface(c, from, &to, src, [dx0, dy0, dx1, dy1], false, None);
}

pub fn copy_tex_image(
    c: &mut Context,
    s: &mut Shared,
    target: u32,
    level: i32,
    internal: u32,
    rect: (i32, i32, i32, i32),
    border: i32,
) {
    let (x, y, w, h) = rect;
    let ty = if matches!(internal, gl::DEPTH_STENCIL | gl::DEPTH24_STENCIL8) {
        gl::UNSIGNED_INT_24_8
    } else {
        gl::UNSIGNED_BYTE
    };
    tex_image(c, s, target, level, internal, (w, h, 1), border, (gl::RGBA, ty), std::ptr::null(), 2);
    if c.error == gl::NO_ERROR && w > 0 && h > 0 {
        copy_tex_sub_image(c, s, target, level, (0, 0, 0), (x, y, w, h));
    }
}

// ---------------------------------------------------------------------------------------------
// Readback

/// Reads a region of a texture into tightly packed texels of `aspect`.
fn read_texture(
    c: &mut Context,
    texture: &wgpu::Texture,
    level: u32,
    origin: wgpu::Origin3d,
    (w, h, d): (u32, u32, u32),
    aspect: wgpu::TextureAspect,
    texel: u32,
) -> Option<Vec<u8>> {
    let row = w * texel;
    let aligned = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let size = (aligned as u64) * (h as u64) * (d as u64);
    if size == 0 {
        return Some(Vec::new());
    }
    let buffer = c.gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    c.frame.encoder().copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: level,
            origin,
            aspect,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(aligned),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: d,
        },
    );
    c.frame.submit();
    let slice = buffer.slice(..);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = sender.send(r);
    });
    // Bounded wait: an indefinite poll freezes the whole game if the driver
    // loses the device mid-readback (seen on Mali).
    let result = c.gpu.device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(std::time::Duration::from_secs(10)),
    });
    if matches!(result, Err(wgpu::PollError::Timeout)) {
        log::warn!("readback did not complete within 10s");
    }
    match receiver.recv_timeout(std::time::Duration::from_secs(10)) {
        Ok(Ok(())) => {}
        _ => {
            log::error!("readback mapping failed or timed out");
            return None;
        }
    }
    let mapped = slice.get_mapped_range().ok()?;
    let mut out = Vec::with_capacity((row * h * d) as usize);
    for image in 0..d {
        for y in 0..h {
            let at = ((image * h + y) * aligned) as usize;
            out.extend_from_slice(&mapped[at..at + row as usize]);
        }
    }
    drop(mapped);
    buffer.unmap();
    Some(out)
}

/// The aspect, texel size and format of the data a read of `format` needs.
fn read_aspect(info: FormatInfo, format: u32) -> Option<(wgpu::TextureAspect, u32, FormatInfo)> {
    let f = info.format;
    if format == gl::STENCIL_INDEX {
        return f.has_stencil_aspect().then_some((
            wgpu::TextureAspect::StencilOnly,
            1,
            FormatInfo {
                format: wgpu::TextureFormat::Stencil8,
                base: gl::STENCIL_INDEX,
            },
        ));
    }
    if matches!(format, gl::DEPTH_COMPONENT | gl::DEPTH_STENCIL) {
        if !f.has_depth_aspect() || f == wgpu::TextureFormat::Depth24PlusStencil8 {
            return None;
        }
        let depth = if f == wgpu::TextureFormat::Depth16Unorm {
            f
        } else {
            wgpu::TextureFormat::Depth32Float
        };
        let size = formats::texel_size(depth) as u32;
        return Some((
            wgpu::TextureAspect::DepthOnly,
            size,
            FormatInfo {
                format: depth,
                base: gl::DEPTH_COMPONENT,
            },
        ));
    }
    if f.has_depth_aspect() || f.block_dimensions() != (1, 1) {
        return None;
    }
    Some((wgpu::TextureAspect::All, f.block_copy_size(None)?, info))
}

/// Destination memory of a pack operation (client memory or the pack buffer).
fn with_pack_target(
    c: &mut Context,
    s: &mut Shared,
    pointer: *mut u8,
    length: usize,
    write: impl FnOnce(&mut [u8]) -> bool,
) {
    let pbo = c.state.pixel_pack_buffer;
    if pbo != 0 {
        let offset = pointer as usize;
        let Some(buffer) = s.buffers.get_mut(pbo) else {
            return c.set_error(gl::INVALID_OPERATION);
        };
        let end = offset.checked_add(length).filter(|&e| e <= buffer.data.len());
        let Some(end) = end else {
            return c.set_error(gl::INVALID_OPERATION);
        };
        if write(&mut buffer.data[offset..end]) {
            buffer.changed(offset, end);
        }
    } else if !pointer.is_null() {
        // SAFETY: GL requires room for the packed image at the client pointer.
        let out = unsafe { std::slice::from_raw_parts_mut(pointer, length) };
        write(out);
    }
}

pub fn read_pixels(
    c: &mut Context,
    s: &mut Shared,
    (x, y, w, h): (i32, i32, i32, i32),
    (format, ty): (u32, u32),
    pointer: *mut u8,
) {
    if w < 0 || h < 0 {
        return c.set_error(gl::INVALID_VALUE);
    }
    let depth = matches!(format, gl::DEPTH_COMPONENT | gl::DEPTH_STENCIL | gl::STENCIL_INDEX);
    if formats::pixel_size(format, ty).is_none() {
        return c.set_error(gl::INVALID_ENUM);
    }
    let Some(mut surface) = framebuffer::read_surface(c, s, depth) else {
        return c.set_error(gl::INVALID_FRAMEBUFFER_OPERATION);
    };
    if surface.samples > 1 {
        match resolve(c, &surface) {
            Some(r) => surface = r,
            None => return c.set_error(gl::INVALID_OPERATION),
        }
    }
    let Some((aspect, texel, source_format)) = read_aspect(surface.info, format) else {
        return c.set_error(gl::INVALID_OPERATION);
    };
    let (x0, y0) = (x.max(0), y.max(0));
    let (x1, y1) = ((x + w).min(surface.width as i32), (y + h).min(surface.height as i32));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (cw, ch) = ((x1 - x0) as u32, (y1 - y0) as u32);
    let origin = wgpu::Origin3d {
        x: x0 as u32,
        y: y0 as u32,
        z: surface.layer,
    };
    let texture = surface.texture.clone();
    let Some(data) = read_texture(c, &texture, surface.level, origin, (cw, ch, 1), aspect, texel) else {
        return;
    };
    // Only the pixels inside the framebuffer are written.
    let mut store: PixelStore = c.state.pack;
    if store.row_length == 0 {
        store.row_length = w;
    }
    store.skip_pixels += x0 - x;
    store.skip_rows += y0 - y;
    let size = (cw as usize, ch as usize, 1);
    let Some(layout) = formats::layout(format, ty, &store, size.0, size.1, 1, false) else {
        return;
    };
    with_pack_target(c, s, pointer, layout.end, |out| {
        formats::pack(&data, source_format, format, ty, &store, size, out, false)
    });
}

pub fn get_tex_image(c: &mut Context, s: &mut Shared, target: u32, level: i32, (format, ty): (u32, u32), pointer: *mut u8) {
    let Some(name) = bound_texture(c, target) else {
        return;
    };
    let level = level.max(0) as u32;
    let Some(tex) = s.textures.get(name).filter(|t| t.has_level(level)) else {
        return c.set_error(gl::INVALID_OPERATION);
    };
    let (Some(info), Some(texture)) = (tex.info, tex.tex.clone()) else {
        return;
    };
    let (w, h, layers) = tex.level_size(level);
    let (z, d) = if base_target(target) == gl::TEXTURE_CUBE_MAP {
        (texture::cube_face(target), 1)
    } else {
        (0, layers)
    };
    let Some((aspect, texel, source_format)) = read_aspect(info, format) else {
        return c.set_error(gl::INVALID_OPERATION);
    };
    let origin = wgpu::Origin3d { x: 0, y: 0, z };
    let Some(data) = read_texture(c, &texture, level, origin, (w, h, d), aspect, texel) else {
        return;
    };
    let store = c.state.pack;
    let use_image = d > 1;
    let size = (w as usize, h as usize, d as usize);
    let Some(layout) = formats::layout(format, ty, &store, size.0, size.1, size.2, use_image) else {
        return c.set_error(gl::INVALID_ENUM);
    };
    with_pack_target(c, s, pointer, layout.end, |out| {
        formats::pack(&data, source_format, format, ty, &store, size, out, use_image)
    });
}

// ---------------------------------------------------------------------------------------------
// Mipmaps

pub fn generate_mipmap(c: &mut Context, s: &mut Shared, target: u32) {
    let Some(name) = bound_texture(c, target) else {
        return;
    };
    generate_mipmap_of(c, s, name);
}

fn generate_mipmap_of(c: &mut Context, s: &mut Shared, name: u32) {
    let features = c.gpu.features;
    let Some(tex) = s.textures.get_mut(name) else {
        return;
    };
    let (Some(info), true) = (tex.info, tex.tex.is_some()) else {
        return;
    };
    if tex.target == gl::TEXTURE_3D {
        log::warn!("mipmap generation for 3D textures is not supported");
        return;
    }
    let largest = tex.width.max(tex.height);
    let mut full = 32 - largest.leading_zeros();
    if tex.max_level < 1000 {
        full = full.min(tex.max_level.max(0) as u32 + 1);
    }
    if full <= 1 {
        return;
    }
    let last = full - 1;
    let size = ((tex.width >> last).max(1), (tex.height >> last).max(1), tex.depth);
    if !tex.ensure_level(&mut c.frame, last, size, info) {
        return;
    }
    let kind = source_kind(info.format, features);
    let Some(texture) = tex.tex.clone() else {
        return;
    };
    if kind == SourceKind::Depth
        || !texture.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING)
    {
        log::warn!("cannot generate mipmaps for {:?}", info.format);
        return;
    }
    tex.used_epoch = c.frame.epoch;
    let layers = tex.depth;
    let base = tex.base_level.max(0) as u32;
    let (width, height) = (tex.width, tex.height);
    for level in base + 1..full {
        let size_of = |l: u32| ((width >> l).max(1), (height >> l).max(1));
        let (pw, ph) = size_of(level - 1);
        let (lw, lh) = size_of(level);
        for layer in 0..layers {
            let source = view_of(&texture, level - 1, layer, wgpu::TextureAspect::All, true);
            let target = view_of(&texture, level, layer, wgpu::TextureAspect::All, false);
            let Context { blitter, frame, .. } = c;
            blitter.blit(
                frame,
                Blit {
                    source: &source,
                    kind,
                    target: &target,
                    target_format: info.format,
                    depth_slice: None,
                    target_size: (lw, lh),
                    src: [0.0, 0.0, pw as f32, ph as f32],
                    dst: [0.0, 0.0, lw as f32, lh as f32],
                    linear: true,
                    scissor: None,
                },
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Clears

#[derive(Default)]
struct ClearRequest {
    color: [Option<[f64; 4]>; 8],
    depth: Option<f32>,
    stencil: Option<u32>,
}

fn perform_clear(c: &mut Context, s: &mut Shared, request: ClearRequest) {
    if c.state.enables.rasterizer_discard {
        return;
    }
    let Some(targets) = framebuffer::draw_targets(c, s) else {
        if framebuffer::status(c, s, gl::DRAW_FRAMEBUFFER) != gl::FRAMEBUFFER_COMPLETE {
            c.set_error(gl::INVALID_FRAMEBUFFER_OPERATION);
        }
        return;
    };
    let Some(scissor) = scissor_of(c, targets.width, targets.height) else {
        return;
    };
    let scissor = scissor.unwrap_or((0, 0, targets.width, targets.height));
    let full = scissor == (0, 0, targets.width, targets.height);
    let st = &c.state;
    let masks: [wgpu::ColorWrites; 8] = std::array::from_fn(|i| {
        let mut mask = wgpu::ColorWrites::empty();
        if request.color[i].is_some() && targets.colors[i].is_some() {
            let [r, g, b, a] = st.color_mask[i];
            mask.set(wgpu::ColorWrites::RED, r);
            mask.set(wgpu::ColorWrites::GREEN, g);
            mask.set(wgpu::ColorWrites::BLUE, b);
            mask.set(wgpu::ColorWrites::ALPHA, a);
        }
        mask
    });
    let depth_format = targets.depth.as_ref().map(|d| d.format);
    let depth = request
        .depth
        .filter(|_| st.depth_mask && depth_format.is_some_and(|f| f.has_depth_aspect()));
    let stencil_mask = st.stencil_front.write_mask & 0xFF;
    let stencil = request
        .stencil
        .filter(|_| stencil_mask != 0 && depth_format.is_some_and(|f| f.has_stencil_aspect()));
    let simple_masks = masks.iter().all(|m| m.is_empty() || m.is_all());
    if full && simple_masks && (stencil.is_none() || stencil_mask == 0xFF) {
        let values = ClearValues {
            color: std::array::from_fn(|i| {
                let color = request.color[i].filter(|_| masks[i].is_all())?;
                Some(wgpu::Color {
                    r: color[0],
                    g: color[1],
                    b: color[2],
                    a: color[3],
                })
            }),
            depth: depth.map(|d| d.clamp(0.0, 1.0)),
            stencil: stencil.map(|v| v & 0xFF),
        };
        if !values.is_empty() {
            c.frame.pass(&targets, Some(&values));
        }
        return;
    }
    // Masked or scissored clears are drawn. Each buffer may have its own value, so draw
    // once per distinct color.
    let mut done = [false; 8];
    for i in 0..8 {
        if done[i] {
            continue;
        }
        let color = request.color[i].unwrap_or([0.0; 4]);
        let mut these = [wgpu::ColorWrites::empty(); 8];
        for j in i..8 {
            if !done[j] && request.color[j] == request.color[i] {
                these[j] = masks[j];
                done[j] = true;
            }
        }
        let first = i == 0;
        let Context { blitter, frame, .. } = c;
        blitter.clear(
            frame,
            &targets,
            &ClearRect {
                color: color.map(|v| v as f32),
                icolor: color.map(|v| v as i64 as i32),
                depth: depth.filter(|_| first),
                stencil: stencil.filter(|_| first).map(|v| (v & 0xFF, stencil_mask)),
                masks: these,
                scissor,
            },
        );
    }
}

pub fn clear(c: &mut Context, s: &mut Shared, mask: u32) {
    if mask & !(gl::COLOR_BUFFER_BIT | gl::DEPTH_BUFFER_BIT | gl::STENCIL_BUFFER_BIT | gl::ACCUM_BUFFER_BIT) != 0 {
        return c.set_error(gl::INVALID_VALUE);
    }
    let mut request = ClearRequest::default();
    if mask & gl::COLOR_BUFFER_BIT != 0 {
        let color = c.state.clear_color.map(f64::from);
        request.color = [Some(color); 8];
    }
    if mask & gl::DEPTH_BUFFER_BIT != 0 {
        request.depth = Some(c.state.clear_depth);
    }
    if mask & gl::STENCIL_BUFFER_BIT != 0 {
        request.stencil = Some(c.state.clear_stencil as u32);
    }
    perform_clear(c, s, request);
}

/// `glClearBuffer*`; `values` holds the color, depth or stencil values.
pub fn clear_buffer(c: &mut Context, s: &mut Shared, buffer: u32, draw_buffer: i32, color: [f64; 4], depth: Option<f32>, stencil: Option<u32>) {
    let mut request = ClearRequest::default();
    match buffer {
        gl::COLOR => {
            if !(0..8).contains(&draw_buffer) {
                return c.set_error(gl::INVALID_VALUE);
            }
            // Draw buffer i is fragment output location i.
            request.color[draw_buffer as usize] = Some(color);
        }
        gl::DEPTH => request.depth = depth,
        gl::STENCIL => request.stencil = stencil,
        gl::DEPTH_STENCIL => {
            request.depth = depth;
            request.stencil = stencil;
        }
        _ => return c.set_error(gl::INVALID_ENUM),
    }
    perform_clear(c, s, request);
}

/// Texture parameters used by `glGetTexLevelParameter`.
pub fn level_parameter(c: &mut Context, s: &Shared, target: u32, level: i32, pname: u32) -> Option<i64> {
    if is_proxy(target) {
        let (w, h, d, internal) = c.proxy_image;
        return Some(match pname {
            gl::TEXTURE_WIDTH => (w >> level.max(0)).into(),
            gl::TEXTURE_HEIGHT => (h >> level.max(0)).into(),
            gl::TEXTURE_DEPTH => d.into(),
            gl::TEXTURE_INTERNAL_FORMAT => internal.into(),
            _ => 0,
        });
    }
    let name = bound_texture(c, target)?;
    let tex: &Texture = s.textures.get(name)?;
    let level = level.max(0) as u32;
    let present = tex.has_level(level);
    let (w, h, d) = if present { tex.level_size(level) } else { (0, 0, 0) };
    let format = tex.info.map(|i| i.format);
    let component = |bits: i64, channel: u8| match format {
        Some(f) if present && f.components() > channel => bits,
        _ => 0,
    };
    let bits = format.and_then(|f| f.block_copy_size(None).map(|b| b as i64 * 8 / f.components() as i64)).unwrap_or(8);
    Some(match pname {
        gl::TEXTURE_WIDTH => w.into(),
        gl::TEXTURE_HEIGHT => h.into(),
        gl::TEXTURE_DEPTH => d.into(),
        gl::TEXTURE_INTERNAL_FORMAT => tex.internal_format.into(),
        gl::TEXTURE_BORDER => 0,
        gl::TEXTURE_SAMPLES => if tex.samples > 1 { tex.samples.into() } else { 0 },
        gl::TEXTURE_RED_SIZE => component(bits, 0),
        gl::TEXTURE_GREEN_SIZE => component(bits, 1),
        gl::TEXTURE_BLUE_SIZE => component(bits, 2),
        gl::TEXTURE_ALPHA_SIZE => component(bits, 3),
        gl::TEXTURE_DEPTH_SIZE => if format.is_some_and(|f| f.has_depth_aspect()) { 24 } else { 0 },
        gl::TEXTURE_STENCIL_SIZE => if format.is_some_and(|f| f.has_stencil_aspect()) { 8 } else { 0 },
        gl::TEXTURE_COMPRESSED => format.is_some_and(|f| f.block_dimensions() != (1, 1)).into(),
        gl::TEXTURE_COMPRESSED_IMAGE_SIZE => format
            .map(|f| {
                let (bw, bh) = f.block_dimensions();
                (w.div_ceil(bw) * h.div_ceil(bh) * f.block_copy_size(None).unwrap_or(0)) as i64 * d as i64
            })
            .unwrap_or(0),
        _ => {
            c.set_error(gl::INVALID_ENUM);
            return None;
        }
    })
}
