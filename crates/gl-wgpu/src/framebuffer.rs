//! Framebuffer and renderbuffer objects, the default framebuffer, and attachment resolution.

use crate::consts as gl;
use crate::context::{Context, Shared};
use crate::formats::FormatInfo;
use crate::texture::{ViewKey, NO_SWIZZLE};

pub const MAX_COLOR_ATTACHMENTS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Attachment {
    #[default]
    None,
    Texture {
        name: u32,
        level: u32,
        /// Array layer, cube face or 3D slice.
        layer: u32,
        /// Attached with `glFramebufferTexture` (all layers; only layer 0 is rendered).
        layered: bool,
    },
    Renderbuffer(u32),
}

pub struct Framebuffer {
    pub color: [Attachment; MAX_COLOR_ATTACHMENTS],
    pub depth: Attachment,
    pub stencil: Attachment,
    pub draw_buffers: [u32; MAX_COLOR_ATTACHMENTS],
    pub read_buffer: u32,
}

impl Default for Framebuffer {
    fn default() -> Self {
        let mut draw_buffers = [gl::NONE; MAX_COLOR_ATTACHMENTS];
        draw_buffers[0] = gl::COLOR_ATTACHMENT0;
        Self {
            color: Default::default(),
            depth: Attachment::None,
            stencil: Attachment::None,
            draw_buffers,
            read_buffer: gl::COLOR_ATTACHMENT0,
        }
    }
}

#[derive(Default)]
pub struct Renderbuffer {
    pub tex: Option<wgpu::Texture>,
    pub view: Option<wgpu::TextureView>,
    pub width: u32,
    pub height: u32,
    pub samples: u32,
    pub internal_format: u32,
    pub info: Option<FormatInfo>,
}

/// Color and depth buffers of the surface bound to the context.
#[derive(Clone)]
pub struct DefaultFramebuffer {
    pub width: u32,
    pub height: u32,
    pub color: Option<(wgpu::Texture, wgpu::TextureView)>,
    pub depth: Option<(wgpu::Texture, wgpu::TextureView)>,
    pub draw_buffer: u32,
    pub read_buffer: u32,
}

impl Default for DefaultFramebuffer {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            color: None,
            depth: None,
            draw_buffer: gl::BACK,
            read_buffer: gl::BACK,
        }
    }
}

impl DefaultFramebuffer {
    pub fn new(device: &wgpu::Device, width: u32, height: u32, depth: Option<wgpu::TextureFormat>) -> Self {
        let make = |format, usage| {
            let t = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("default framebuffer"),
                size: wgpu::Extent3d {
                    width: width.max(1),
                    height: height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let v = t.create_view(&Default::default());
            (t, v)
        };
        use wgpu::TextureUsages as U;
        Self {
            width: width.max(1),
            height: height.max(1),
            color: Some(make(
                wgpu::TextureFormat::Rgba8Unorm,
                U::RENDER_ATTACHMENT | U::COPY_SRC | U::COPY_DST | U::TEXTURE_BINDING,
            )),
            depth: depth.map(|f| make(f, U::RENDER_ATTACHMENT | U::COPY_SRC | U::TEXTURE_BINDING)),
            draw_buffer: gl::BACK,
            read_buffer: gl::BACK,
        }
    }
}

#[derive(Clone)]
pub struct ColorTarget {
    pub view: wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub depth_slice: Option<u32>,
    /// Texture object name, 0 for renderbuffers and the default framebuffer.
    pub texture: u32,
}

#[derive(Clone)]
pub struct DepthTarget {
    pub view: wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub texture: u32,
}

/// Attachments of the draw framebuffer, colors indexed by fragment output location.
pub struct Targets {
    pub colors: [Option<ColorTarget>; MAX_COLOR_ATTACHMENTS],
    pub depth: Option<DepthTarget>,
    pub width: u32,
    pub height: u32,
    pub samples: u32,
}

impl Targets {
    pub fn color_count(&self) -> usize {
        self.colors.iter().rposition(Option::is_some).map_or(0, |i| i + 1)
    }
}

/// One attachment as a copy source or render target.
pub struct Surface {
    pub texture: wgpu::Texture,
    pub info: FormatInfo,
    pub level: u32,
    pub layer: u32,
    pub width: u32,
    pub height: u32,
    pub samples: u32,
    pub name: u32,
    pub is_3d: bool,
}

/// Looks up the texture behind an attachment, marking it used by the current submission.
pub fn surface(c: &mut Context, s: &mut Shared, attachment: Attachment) -> Option<Surface> {
    let epoch = c.frame.epoch;
    match attachment {
        Attachment::None => None,
        Attachment::Texture { name, level, layer, .. } => {
            let t = s.textures.get_mut(name)?;
            let info = t.info?;
            if !t.has_level(level) {
                return None;
            }
            t.used_epoch = epoch;
            let (width, height, _) = t.level_size(level);
            Some(Surface {
                texture: t.tex.clone()?,
                info,
                level,
                layer,
                width,
                height,
                samples: t.samples,
                name,
                is_3d: t.target == gl::TEXTURE_3D,
            })
        }
        Attachment::Renderbuffer(name) => {
            let rb = s.renderbuffers.get(name)?;
            Some(Surface {
                texture: rb.tex.clone()?,
                info: rb.info?,
                level: 0,
                layer: 0,
                width: rb.width,
                height: rb.height,
                samples: rb.samples.max(1),
                name: 0,
                is_3d: false,
            })
        }
    }
}

fn attachment_view(c: &mut Context, s: &mut Shared, attachment: Attachment, linear: bool) -> Option<(wgpu::TextureView, Option<u32>, Surface)> {
    let surf = surface(c, s, attachment)?;
    match attachment {
        Attachment::Texture { name, level, layer, .. } => {
            let t = s.textures.get_mut(name)?;
            let is_3d = surf.is_3d;
            let key = ViewKey {
                dimension: if is_3d {
                    wgpu::TextureViewDimension::D3
                } else {
                    wgpu::TextureViewDimension::D2
                },
                base_level: level,
                level_count: 1,
                base_layer: if is_3d { 0 } else { layer },
                layer_count: 1,
                stencil: false,
                attachment: true,
                linear: linear && surf.info.format != surf.info.format.remove_srgb_suffix(),
                swizzle: NO_SWIZZLE,
            };
            // Cached, so consecutive draws stay in one render pass.
            let view = t.view(key, false)?;
            Some((view, is_3d.then_some(layer), surf))
        }
        Attachment::Renderbuffer(name) => {
            let rb = s.renderbuffers.get_mut(name)?;
            if rb.view.is_none() {
                rb.view = rb.tex.as_ref().map(|t| t.create_view(&Default::default()));
            }
            Some((rb.view.clone()?, None, surf))
        }
        Attachment::None => None,
    }
}

/// Attachments draws and clears go to. `None` if nothing can be rendered.
pub fn draw_targets(c: &mut Context, s: &mut Shared) -> Option<Targets> {
    let mut targets = Targets {
        colors: Default::default(),
        depth: None,
        width: 0,
        height: 0,
        samples: 1,
    };
    let name = c.state.draw_fbo;
    if name == 0 {
        let fb = &c.default_fb;
        if fb.draw_buffer != gl::NONE {
            if let Some((t, v)) = &fb.color {
                targets.colors[0] = Some(ColorTarget {
                    view: v.clone(),
                    format: t.format(),
                    depth_slice: None,
                    texture: 0,
                });
            }
        }
        if let Some((t, v)) = &fb.depth {
            targets.depth = Some(DepthTarget {
                view: v.clone(),
                format: t.format(),
                texture: 0,
            });
        }
        targets.width = fb.width;
        targets.height = fb.height;
        return (targets.width > 0).then_some(targets);
    }

    let fbo = c.fbos.get(name)?;
    let color = fbo.color;
    let draw_buffers = fbo.draw_buffers;
    let depth = match (fbo.depth, fbo.stencil) {
        (Attachment::None, stencil) => stencil,
        (depth, _) => depth,
    };
    let linear = !c.state.enables.framebuffer_srgb;
    let mut size: Option<(u32, u32, u32)> = None;
    for (location, &buffer) in draw_buffers.iter().enumerate() {
        let index = buffer.wrapping_sub(gl::COLOR_ATTACHMENT0) as usize;
        if buffer == gl::NONE || index >= MAX_COLOR_ATTACHMENTS {
            continue;
        }
        let Some((view, depth_slice, surf)) = attachment_view(c, s, color[index], linear) else {
            continue;
        };
        let this = (surf.width, surf.height, surf.samples);
        if size.is_some_and(|sz| sz != this) {
            log::warn!("framebuffer {name}: attachment sizes differ; dropping draw buffer {location}");
            continue;
        }
        size = Some(this);
        let format = if linear { surf.info.format.remove_srgb_suffix() } else { surf.info.format };
        targets.colors[location] = Some(ColorTarget {
            view,
            format,
            depth_slice,
            texture: surf.name,
        });
    }
    if let Some((view, _, surf)) = attachment_view(c, s, depth, false) {
        let this = (surf.width, surf.height, surf.samples);
        if size.is_some_and(|sz| sz != this) {
            log::warn!("framebuffer {name}: depth size differs from color size; depth ignored");
        } else if surf.info.format.has_depth_aspect() || surf.info.format.has_stencil_aspect() {
            size = Some(this);
            targets.depth = Some(DepthTarget {
                view,
                format: surf.info.format,
                texture: surf.name,
            });
        }
    }
    let (w, h, samples) = size?;
    targets.width = w;
    targets.height = h;
    targets.samples = samples;
    Some(targets)
}

/// The default framebuffer's color or depth as a surface.
fn default_surface(c: &Context, depth: bool) -> Option<Surface> {
    let fb = &c.default_fb;
    let (t, _) = if depth { fb.depth.as_ref()? } else { fb.color.as_ref()? };
    Some(Surface {
        texture: t.clone(),
        info: FormatInfo {
            format: t.format(),
            base: if depth { gl::DEPTH_COMPONENT } else { gl::RGBA },
        },
        level: 0,
        layer: 0,
        width: fb.width,
        height: fb.height,
        samples: 1,
        name: 0,
        is_3d: false,
    })
}

/// Read buffer of the read framebuffer (color), or its depth/stencil attachment.
pub fn read_surface(c: &mut Context, s: &mut Shared, depth: bool) -> Option<Surface> {
    let name = c.state.read_fbo;
    if name == 0 {
        return default_surface(c, depth);
    }
    let fbo = c.fbos.get(name)?;
    let attachment = if depth {
        match fbo.depth {
            Attachment::None => fbo.stencil,
            d => d,
        }
    } else {
        let index = fbo.read_buffer.wrapping_sub(gl::COLOR_ATTACHMENT0) as usize;
        *fbo.color.get(index)?
    };
    surface(c, s, attachment)
}

/// Color attachments that `glBlitFramebuffer` writes, or the depth attachment.
pub fn draw_surfaces(c: &mut Context, s: &mut Shared, depth: bool) -> Vec<Surface> {
    let name = c.state.draw_fbo;
    if name == 0 {
        if !depth && c.default_fb.draw_buffer == gl::NONE {
            return Vec::new();
        }
        return default_surface(c, depth).into_iter().collect();
    }
    let Some(fbo) = c.fbos.get(name) else {
        return Vec::new();
    };
    let list: Vec<Attachment> = if depth {
        vec![match fbo.depth {
            Attachment::None => fbo.stencil,
            d => d,
        }]
    } else {
        fbo.draw_buffers
            .iter()
            .filter_map(|&b| fbo.color.get(b.wrapping_sub(gl::COLOR_ATTACHMENT0) as usize).copied())
            .collect()
    };
    list.into_iter().filter_map(|a| surface(c, s, a)).collect()
}

pub fn status(c: &mut Context, s: &mut Shared, target: u32) -> u32 {
    let name = if target == gl::READ_FRAMEBUFFER {
        c.state.read_fbo
    } else {
        c.state.draw_fbo
    };
    if name == 0 {
        return gl::FRAMEBUFFER_COMPLETE;
    }
    let Some(fbo) = c.fbos.get(name) else {
        return gl::FRAMEBUFFER_UNDEFINED;
    };
    let all: Vec<Attachment> = fbo
        .color
        .iter()
        .copied()
        .chain([fbo.depth, fbo.stencil])
        .filter(|a| *a != Attachment::None)
        .collect();
    if all.is_empty() {
        return gl::FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT;
    }
    if all.into_iter().any(|a| surface(c, s, a).is_none()) {
        return gl::FRAMEBUFFER_INCOMPLETE_ATTACHMENT;
    }
    gl::FRAMEBUFFER_COMPLETE
}
