//! Internal pipelines: textured blits (framebuffer blits, mipmaps, presentation) and
//! scissored or masked clears.

use rustc_hash::FxHashMap;

use crate::framebuffer::Targets;
use crate::pass::Frame;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SourceKind {
    /// Filterable float, sampled (can be linear).
    Sampled,
    /// Unfilterable float, loaded.
    Load,
    Int,
    Uint,
    Depth,
}

pub fn source_kind(format: wgpu::TextureFormat, features: wgpu::Features) -> SourceKind {
    if format.has_depth_aspect() {
        return SourceKind::Depth;
    }
    match format.sample_type(None, Some(features)) {
        Some(wgpu::TextureSampleType::Float { filterable: true }) => SourceKind::Sampled,
        Some(wgpu::TextureSampleType::Sint) => SourceKind::Int,
        Some(wgpu::TextureSampleType::Uint) => SourceKind::Uint,
        Some(wgpu::TextureSampleType::Depth) => SourceKind::Depth,
        _ => SourceKind::Load,
    }
}

const BLIT_COMMON: &str = "
struct Params { src: vec4<f32>, dst: vec4<f32> }
@group(0) @binding(0) var<uniform> p: Params;
struct V { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs(@builtin(vertex_index) i: u32) -> V {
    let c = vec2<f32>(f32(i & 1u), f32(i >> 1u));
    let d = mix(p.dst.xy, p.dst.zw, c);
    var o: V;
    o.pos = vec4<f32>(d.x * 2.0 - 1.0, 1.0 - d.y * 2.0, 0.0, 1.0);
    o.uv = mix(p.src.xy, p.src.zw, c);
    return o;
}
";

fn blit_shader(kind: SourceKind) -> String {
    let fragment = match kind {
        SourceKind::Sampled => "
@group(0) @binding(1) var t: texture_2d<f32>;
@group(0) @binding(2) var s: sampler;
@fragment fn fs(v: V) -> @location(0) vec4<f32> {
    return textureSampleLevel(t, s, v.uv / vec2<f32>(textureDimensions(t)), 0.0);
}"
        .to_string(),
        SourceKind::Depth => "
@group(0) @binding(1) var t: texture_depth_2d;
@fragment fn fs(v: V) -> @builtin(frag_depth) f32 {
    let size = vec2<i32>(textureDimensions(t));
    return textureLoad(t, clamp(vec2<i32>(floor(v.uv)), vec2<i32>(0), size - 1), 0);
}"
        .to_string(),
        SourceKind::Load | SourceKind::Int | SourceKind::Uint => {
            let ty = match kind {
                SourceKind::Int => "i32",
                SourceKind::Uint => "u32",
                _ => "f32",
            };
            format!(
                "
@group(0) @binding(1) var t: texture_2d<{ty}>;
@fragment fn fs(v: V) -> @location(0) vec4<{ty}> {{
    let size = vec2<i32>(textureDimensions(t));
    return textureLoad(t, clamp(vec2<i32>(floor(v.uv)), vec2<i32>(0), size - 1), 0);
}}"
            )
        }
    };
    format!("{BLIT_COMMON}{fragment}")
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ClearKey {
    colors: Vec<Option<(wgpu::TextureFormat, wgpu::ColorWrites)>>,
    depth: Option<wgpu::TextureFormat>,
    write_depth: bool,
    stencil_mask: Option<u32>,
    samples: u32,
}

/// A blit of one 2D subresource onto another.
pub struct Blit<'a> {
    pub source: &'a wgpu::TextureView,
    pub kind: SourceKind,
    pub target: &'a wgpu::TextureView,
    pub target_format: wgpu::TextureFormat,
    /// Slice of a 3D target.
    pub depth_slice: Option<u32>,
    pub target_size: (u32, u32),
    /// Source rectangle in texels (x0, y0, x1, y1); reversed edges mirror.
    pub src: [f32; 4],
    /// Destination rectangle in texels.
    pub dst: [f32; 4],
    pub linear: bool,
    pub scissor: Option<(u32, u32, u32, u32)>,
}

pub struct ClearRect {
    pub color: [f32; 4],
    pub icolor: [i32; 4],
    pub depth: Option<f32>,
    /// (value, write mask)
    pub stencil: Option<(u32, u32)>,
    /// Color write mask per draw buffer; empty leaves the buffer alone.
    pub masks: [wgpu::ColorWrites; 8],
    pub scissor: (u32, u32, u32, u32),
}

#[derive(Default)]
pub struct Blitter {
    blits: FxHashMap<(SourceKind, wgpu::TextureFormat), wgpu::RenderPipeline>,
    clears: FxHashMap<ClearKey, wgpu::RenderPipeline>,
    nearest: Option<wgpu::Sampler>,
    linear: Option<wgpu::Sampler>,
}

impl Blitter {
    fn blit_pipeline(&mut self, device: &wgpu::Device, kind: SourceKind, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        self.blits
            .entry((kind, format))
            .or_insert_with(|| {
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("blit"),
                    source: wgpu::ShaderSource::Wgsl(blit_shader(kind).into()),
                });
                let depth = kind == SourceKind::Depth;
                let targets = [Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })];
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("blit"),
                    layout: None,
                    vertex: wgpu::VertexState {
                        module: &module,
                        entry_point: Some("vs"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleStrip,
                        ..Default::default()
                    },
                    depth_stencil: depth.then(|| wgpu::DepthStencilState {
                        format,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::Always),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &module,
                        entry_point: Some("fs"),
                        compilation_options: Default::default(),
                        targets: if depth { &[] } else { &targets },
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            })
            .clone()
    }

    fn sampler(&mut self, device: &wgpu::Device, linear: bool) -> wgpu::Sampler {
        let slot = if linear { &mut self.linear } else { &mut self.nearest };
        slot.get_or_insert_with(|| {
            let filter = if linear {
                wgpu::FilterMode::Linear
            } else {
                wgpu::FilterMode::Nearest
            };
            device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: filter,
                min_filter: filter,
                ..Default::default()
            })
        })
        .clone()
    }

    pub fn blit(&mut self, frame: &mut Frame, blit: Blit) {
        let device = frame.gpu.device.clone();
        let pipeline = self.blit_pipeline(&device, blit.kind, blit.target_format);
        let (tw, th) = (blit.target_size.0 as f32, blit.target_size.1 as f32);
        let [dx0, dy0, dx1, dy1] = blit.dst;
        let params = [
            blit.src[0], blit.src[1], blit.src[2], blit.src[3],
            dx0 / tw, dy0 / th, dx1 / tw, dy1 / th,
        ];
        let data: Vec<u8> = params.iter().flat_map(|v| v.to_le_bytes()).collect();
        let (uniform, offset) = frame.upload(&data);
        let sampler = (blit.kind == SourceKind::Sampled).then(|| self.sampler(&device, blit.linear));
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniform,
                    offset,
                    size: std::num::NonZeroU64::new(32),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(blit.source),
            },
        ];
        if let Some(s) = &sampler {
            entries.push(wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(s),
            });
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let depth = blit.kind == SourceKind::Depth;
        let colors = [Some(wgpu::RenderPassColorAttachment {
            view: blit.target,
            depth_slice: blit.depth_slice,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })];
        let stencil = blit.target_format.has_stencil_aspect();
        let mut pass = frame.encoder().begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("blit"),
            color_attachments: if depth { &[] } else { &colors },
            depth_stencil_attachment: depth.then(|| wgpu::RenderPassDepthStencilAttachment {
                view: blit.target,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: stencil.then_some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        if let Some((x, y, w, h)) = blit.scissor {
            pass.set_scissor_rect(x, y, w, h);
        }
        pass.draw(0..4, 0..1);
    }

    /// Clears part of the draw framebuffer, or with write masks, by drawing.
    pub fn clear(&mut self, frame: &mut Frame, targets: &Targets, clear: &ClearRect) {
        let device = frame.gpu.device.clone();
        let colors: Vec<Option<(wgpu::TextureFormat, wgpu::ColorWrites)>> = (0..targets.color_count())
            .map(|i| targets.colors[i].as_ref().map(|c| (c.format, clear.masks[i])))
            .collect();
        let depth = targets.depth.as_ref().map(|d| d.format);
        let write_depth = clear.depth.is_some() && depth.is_some_and(|f| f.has_depth_aspect());
        let stencil = clear.stencil.filter(|_| depth.is_some_and(|f| f.has_stencil_aspect()));
        if colors.iter().flatten().all(|c| c.1.is_empty()) && !write_depth && stencil.is_none() {
            return;
        }
        let key = ClearKey {
            colors,
            depth,
            write_depth,
            stencil_mask: stencil.map(|(_, mask)| mask),
            samples: targets.samples,
        };
        let pipeline = self
            .clears
            .entry(key)
            .or_insert_with_key(|key| clear_pipeline(&device, key))
            .clone();
        let mut data = Vec::with_capacity(48);
        clear.color.iter().for_each(|v| data.extend_from_slice(&v.to_le_bytes()));
        clear.icolor.iter().for_each(|v| data.extend_from_slice(&v.to_le_bytes()));
        data.extend_from_slice(&clear.depth.unwrap_or(0.0).clamp(0.0, 1.0).to_le_bytes());
        data.resize(48, 0);
        let (uniform, offset) = frame.upload(&data);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniform,
                    offset,
                    size: std::num::NonZeroU64::new(48),
                }),
            }],
        });
        let (x, y, w, h) = clear.scissor;
        let pass = frame.pass(targets, None);
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.set_viewport(0.0, 0.0, targets.width as f32, targets.height as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, w, h);
        pass.set_stencil_reference(stencil.map_or(0, |(value, _)| value));
        pass.draw(0..3, 0..1);
    }
}

fn clear_pipeline(device: &wgpu::Device, key: &ClearKey) -> wgpu::RenderPipeline {
    use std::fmt::Write;
    let mut source = String::from(
        "struct C { color: vec4<f32>, icolor: vec4<i32>, depth: f32 }
@group(0) @binding(0) var<uniform> c: C;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, c.depth, 1.0);
}
",
    );
    let outputs: Vec<(usize, &str, &str)> = key
        .colors
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let format = c.as_ref()?.0;
            Some(match format.sample_type(None, None) {
                Some(wgpu::TextureSampleType::Sint) => (i, "vec4<i32>", "c.icolor"),
                Some(wgpu::TextureSampleType::Uint) => (i, "vec4<u32>", "bitcast<vec4<u32>>(c.icolor)"),
                _ => (i, "vec4<f32>", "c.color"),
            })
        })
        .collect();
    if !outputs.is_empty() {
        source.push_str("struct O {\n");
        for (i, ty, _) in &outputs {
            let _ = writeln!(source, "    @location({i}) c{i}: {ty},");
        }
        source.push_str("}\n@fragment fn fs() -> O {\n    var o: O;\n");
        for (i, _, value) in &outputs {
            let _ = writeln!(source, "    o.c{i} = {value};");
        }
        source.push_str("    return o;\n}\n");
    }
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("clear"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let targets: Vec<Option<wgpu::ColorTargetState>> = key
        .colors
        .iter()
        .map(|c| {
            c.map(|(format, write_mask)| wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask,
            })
        })
        .collect();
    let stencil_face = wgpu::StencilFaceState {
        compare: wgpu::CompareFunction::Always,
        fail_op: wgpu::StencilOperation::Keep,
        depth_fail_op: wgpu::StencilOperation::Keep,
        pass_op: wgpu::StencilOperation::Replace,
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("clear"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: key.depth.map(|format| wgpu::DepthStencilState {
            format,
            depth_write_enabled: format.has_depth_aspect().then_some(key.write_depth),
            depth_compare: format.has_depth_aspect().then_some(wgpu::CompareFunction::Always),
            stencil: key.stencil_mask.map_or_else(Default::default, |mask| wgpu::StencilState {
                front: stencil_face,
                back: stencil_face,
                read_mask: 0xFF,
                write_mask: mask & 0xFF,
            }),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: key.samples,
            ..Default::default()
        },
        fragment: (!outputs.is_empty()).then(|| wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}
