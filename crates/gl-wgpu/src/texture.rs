//! Texture and sampler objects.

use std::hash::{Hash, Hasher};

use rustc_hash::FxHashMap;

use crate::buffer::{next_version, Buffer};
use crate::consts as gl;
use crate::device::Gpu;
use crate::formats::{self, FormatInfo};
use crate::pass::Frame;

pub const TARGET_1D: usize = 0;
pub const TARGET_2D: usize = 1;
pub const TARGET_3D: usize = 2;
pub const TARGET_CUBE: usize = 3;
pub const TARGET_1D_ARRAY: usize = 4;
pub const TARGET_2D_ARRAY: usize = 5;
pub const TARGET_RECT: usize = 6;
pub const TARGET_CUBE_ARRAY: usize = 7;
pub const TARGET_BUFFER: usize = 8;
pub const TARGET_2D_MS: usize = 9;
pub const TARGET_2D_MS_ARRAY: usize = 10;

/// Binding slot of a texture target.
pub fn target_index(target: u32) -> Option<usize> {
    Some(match target {
        gl::TEXTURE_1D => TARGET_1D,
        gl::TEXTURE_2D => TARGET_2D,
        gl::TEXTURE_3D => TARGET_3D,
        gl::TEXTURE_CUBE_MAP => TARGET_CUBE,
        gl::TEXTURE_CUBE_MAP_POSITIVE_X..=gl::TEXTURE_CUBE_MAP_NEGATIVE_Z => TARGET_CUBE,
        gl::TEXTURE_1D_ARRAY => TARGET_1D_ARRAY,
        gl::TEXTURE_2D_ARRAY => TARGET_2D_ARRAY,
        gl::TEXTURE_RECTANGLE => TARGET_RECT,
        gl::TEXTURE_CUBE_MAP_ARRAY => TARGET_CUBE_ARRAY,
        gl::TEXTURE_BUFFER => TARGET_BUFFER,
        gl::TEXTURE_2D_MULTISAMPLE => TARGET_2D_MS,
        gl::TEXTURE_2D_MULTISAMPLE_ARRAY => TARGET_2D_MS_ARRAY,
        _ => return None,
    })
}

pub fn cube_face(target: u32) -> u32 {
    if (gl::TEXTURE_CUBE_MAP_POSITIVE_X..=gl::TEXTURE_CUBE_MAP_NEGATIVE_Z).contains(&target) {
        target - gl::TEXTURE_CUBE_MAP_POSITIVE_X
    } else {
        0
    }
}

#[derive(Clone, Debug)]
pub struct SamplerParams {
    pub min_filter: u32,
    pub mag_filter: u32,
    pub wrap: [u32; 3],
    pub min_lod: f32,
    pub max_lod: f32,
    pub lod_bias: f32,
    pub max_anisotropy: f32,
    pub compare_mode: u32,
    pub compare_func: u32,
    pub border: [f32; 4],
}

impl Default for SamplerParams {
    fn default() -> Self {
        Self {
            min_filter: gl::NEAREST_MIPMAP_LINEAR,
            mag_filter: gl::LINEAR,
            wrap: [gl::REPEAT; 3],
            min_lod: -1000.0,
            max_lod: 1000.0,
            lod_bias: 0.0,
            max_anisotropy: 1.0,
            compare_mode: gl::NONE,
            compare_func: gl::LEQUAL,
            border: [0.0; 4],
        }
    }
}

impl PartialEq for SamplerParams {
    fn eq(&self, o: &Self) -> bool {
        self.key() == o.key()
    }
}
impl Eq for SamplerParams {}
impl Hash for SamplerParams {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.key().hash(h)
    }
}

impl SamplerParams {
    fn key(&self) -> ([u32; 7], [u32; 8]) {
        let b = self.border.map(f32::to_bits);
        (
            [
                self.min_filter,
                self.mag_filter,
                self.wrap[0],
                self.wrap[1],
                self.wrap[2],
                self.compare_mode,
                self.compare_func,
            ],
            [
                self.min_lod.to_bits(),
                self.max_lod.to_bits(),
                self.max_anisotropy.to_bits(),
                self.lod_bias.to_bits(),
                b[0],
                b[1],
                b[2],
                b[3],
            ],
        )
    }

    pub fn uses_mipmaps(&self) -> bool {
        !matches!(self.min_filter, gl::NEAREST | gl::LINEAR)
    }

    /// Applies `glTexParameter` / `glSamplerParameter`. Returns false for unknown names.
    pub fn set(&mut self, pname: u32, values: &[f64]) -> bool {
        let v = values[0];
        let e = v as u32;
        match pname {
            gl::TEXTURE_MIN_FILTER => self.min_filter = e,
            gl::TEXTURE_MAG_FILTER => self.mag_filter = e,
            gl::TEXTURE_WRAP_S => self.wrap[0] = e,
            gl::TEXTURE_WRAP_T => self.wrap[1] = e,
            gl::TEXTURE_WRAP_R => self.wrap[2] = e,
            gl::TEXTURE_MIN_LOD => self.min_lod = v as f32,
            gl::TEXTURE_MAX_LOD => self.max_lod = v as f32,
            gl::TEXTURE_LOD_BIAS => self.lod_bias = v as f32,
            gl::TEXTURE_MAX_ANISOTROPY => self.max_anisotropy = v as f32,
            gl::TEXTURE_COMPARE_MODE => self.compare_mode = e,
            gl::TEXTURE_COMPARE_FUNC => self.compare_func = e,
            gl::TEXTURE_BORDER_COLOR => {
                for (i, c) in values.iter().take(4).enumerate() {
                    self.border[i] = *c as f32;
                }
            }
            _ => return false,
        }
        true
    }

    pub fn get(&self, pname: u32) -> Option<[f64; 4]> {
        let one = |v: f64| Some([v, 0.0, 0.0, 0.0]);
        match pname {
            gl::TEXTURE_MIN_FILTER => one(self.min_filter as f64),
            gl::TEXTURE_MAG_FILTER => one(self.mag_filter as f64),
            gl::TEXTURE_WRAP_S => one(self.wrap[0] as f64),
            gl::TEXTURE_WRAP_T => one(self.wrap[1] as f64),
            gl::TEXTURE_WRAP_R => one(self.wrap[2] as f64),
            gl::TEXTURE_MIN_LOD => one(self.min_lod as f64),
            gl::TEXTURE_MAX_LOD => one(self.max_lod as f64),
            gl::TEXTURE_LOD_BIAS => one(self.lod_bias as f64),
            gl::TEXTURE_MAX_ANISOTROPY => one(self.max_anisotropy as f64),
            gl::TEXTURE_COMPARE_MODE => one(self.compare_mode as f64),
            gl::TEXTURE_COMPARE_FUNC => one(self.compare_func as f64),
            gl::TEXTURE_BORDER_COLOR => Some(self.border.map(f64::from)),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct SamplerObject {
    pub params: SamplerParams,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ViewKey {
    pub dimension: wgpu::TextureViewDimension,
    pub base_level: u32,
    pub level_count: u32,
    pub base_layer: u32,
    pub layer_count: u32,
    pub stencil: bool,
    /// Used as a render attachment (depth-stencil views keep both aspects).
    pub attachment: bool,
    /// Reinterpret an sRGB texture as linear (GL_FRAMEBUFFER_SRGB disabled).
    pub linear: bool,
    pub swizzle: [u32; 4],
}

pub const NO_SWIZZLE: [u32; 4] = [gl::RED, gl::GREEN, gl::BLUE, gl::ALPHA];

pub struct Texture {
    pub target: u32,
    pub params: SamplerParams,
    pub base_level: i32,
    pub max_level: i32,
    pub swizzle: [u32; 4],
    pub depth_stencil_mode: u32,
    pub internal_format: u32,
    pub info: Option<FormatInfo>,
    pub tex: Option<wgpu::Texture>,
    /// Size of level 0; `depth` is layers for arrays and cube maps.
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub mips: u32,
    pub samples: u32,
    pub used_epoch: u64,
    /// Changes whenever the wgpu texture is replaced.
    pub generation: u64,
    views: FxHashMap<ViewKey, wgpu::TextureView>,
    /// Source of a buffer texture.
    pub buffer: u32,
    pub buffer_format: u32,
    pub buffer_version: u64,
    /// Legacy `GL_GENERATE_MIPMAP`.
    pub auto_mipmap: bool,
}

impl Default for Texture {
    fn default() -> Self {
        Self {
            target: 0,
            params: SamplerParams::default(),
            base_level: 0,
            max_level: 1000,
            swizzle: NO_SWIZZLE,
            depth_stencil_mode: gl::DEPTH_COMPONENT,
            internal_format: gl::RGBA,
            info: None,
            tex: None,
            width: 0,
            height: 0,
            depth: 0,
            mips: 0,
            samples: 1,
            used_epoch: 0,
            generation: next_version(),
            views: FxHashMap::default(),
            buffer: 0,
            buffer_format: 0,
            buffer_version: 0,
            auto_mipmap: false,
        }
    }
}

impl Texture {
    /// A texture object for `target` without storage.
    pub fn new(target: u32) -> Self {
        Self {
            target,
            ..Self::default()
        }
    }
}

pub fn renderable(gpu: &Gpu, format: wgpu::TextureFormat) -> bool {
    features_of(gpu, format)
        .allowed_usages
        .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
}

pub fn features_of(gpu: &Gpu, format: wgpu::TextureFormat) -> wgpu::TextureFormatFeatures {
    if gpu.has(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES) {
        gpu.adapter.get_texture_format_features(format)
    } else {
        format.guaranteed_format_features(gpu.features)
    }
}

impl Texture {
    pub fn is_array_or_cube(&self) -> bool {
        matches!(
            self.target,
            gl::TEXTURE_CUBE_MAP
                | gl::TEXTURE_CUBE_MAP_ARRAY
                | gl::TEXTURE_2D_ARRAY
                | gl::TEXTURE_1D_ARRAY
                | gl::TEXTURE_2D_MULTISAMPLE_ARRAY
        )
    }

    fn wgpu_dimension(&self) -> wgpu::TextureDimension {
        match self.target {
            gl::TEXTURE_1D => wgpu::TextureDimension::D1,
            gl::TEXTURE_3D => wgpu::TextureDimension::D3,
            _ => wgpu::TextureDimension::D2,
        }
    }

    /// Size of a mip level (depth is the layer count for arrays).
    pub fn level_size(&self, level: u32) -> (u32, u32, u32) {
        let shrink = |v: u32| (v >> level).max(1);
        let depth = if self.target == gl::TEXTURE_3D { shrink(self.depth) } else { self.depth };
        (shrink(self.width), shrink(self.height), depth)
    }

    pub fn has_level(&self, level: u32) -> bool {
        self.tex.is_some() && level < self.mips
    }

    fn create(
        &self,
        gpu: &Gpu,
        format: wgpu::TextureFormat,
        (w, h, d): (u32, u32, u32),
        mips: u32,
        samples: u32,
    ) -> wgpu::Texture {
        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING;
        let allowed = features_of(gpu, format).allowed_usages;
        if samples == 1 {
            usage |= wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
        }
        if renderable(gpu, format) && self.wgpu_dimension() != wgpu::TextureDimension::D1 {
            usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
        }
        let usage = usage & allowed;
        let view_formats: &[wgpu::TextureFormat] = match format {
            wgpu::TextureFormat::Rgba8UnormSrgb => &[wgpu::TextureFormat::Rgba8Unorm],
            wgpu::TextureFormat::Bgra8UnormSrgb => &[wgpu::TextureFormat::Bgra8Unorm],
            _ => &[],
        };
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: d,
            },
            mip_level_count: mips,
            sample_count: samples,
            dimension: self.wgpu_dimension(),
            format,
            usage,
            view_formats,
            texture_binding_view_dimension: None,
        })
    }

    /// Makes sure level `level` exists with the given size and format, keeping other levels.
    pub fn ensure_level(
        &mut self,
        frame: &mut Frame,
        level: u32,
        (w, h, d): (u32, u32, u32),
        info: FormatInfo,
    ) -> bool {
        if w == 0 || h == 0 || d == 0 {
            return false;
        }
        let max = frame.gpu.limits.max_texture_dimension_2d;
        if w > max || h > max {
            return false;
        }
        let same_format = self.info.is_some_and(|i| i.format == info.format);
        self.info = Some(info);
        if same_format && self.has_level(level) && self.level_size(level) == (w, h, d) && self.samples == 1 {
            return true;
        }
        let grow_only = same_format && self.tex.is_some() && level > 0 && self.level_size(level) == (w, h, d);
        let (bw, bh, bd) = if level == 0 {
            (w, h, d)
        } else if grow_only {
            (self.width, self.height, self.depth)
        } else {
            let depth = if self.target == gl::TEXTURE_3D { d << level } else { d };
            let height = if h == 1 && self.target == gl::TEXTURE_1D { 1 } else { h << level };
            (w << level, height, depth)
        };
        let largest = if self.target == gl::TEXTURE_3D {
            bw.max(bh).max(bd)
        } else {
            bw.max(bh)
        };
        let full_chain = 32 - largest.leading_zeros();
        let hinted = if self.max_level < 1000 {
            self.max_level.max(0) as u32 + 1
        } else if level > 0 {
            full_chain
        } else {
            1
        };
        let mips = hinted.max(level + 1).min(full_chain).max(1);
        if w > 1 && level >= full_chain {
            return false;
        }
        let new = self.create(&frame.gpu, info.format, (bw, bh, bd), mips.max(level + 1), 1);
        // Keep the contents of levels whose size is unchanged.
        let mut copied = false;
        if same_format && self.samples == 1 {
            if let Some(old) = self.tex.take() {
                let copy_levels = self.mips.min(new.mip_level_count());
                for l in 0..copy_levels {
                    let os = self.level_size(l);
                    let shrink = |v: u32| (v >> l).max(1);
                    let ns = (shrink(bw), shrink(bh), if self.target == gl::TEXTURE_3D { shrink(bd) } else { bd });
                    if os != ns || l == level || formats::is_depth(info.format) && info.format.has_stencil_aspect() {
                        continue;
                    }
                    frame.encoder().copy_texture_to_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &old,
                            mip_level: l,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyTextureInfo {
                            texture: &new,
                            mip_level: l,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::Extent3d {
                            width: os.0,
                            height: os.1,
                            depth_or_array_layers: os.2,
                        },
                    );
                    copied = true;
                }
                frame.end_pass();
            }
        }
        self.tex = Some(new);
        self.width = bw;
        self.height = bh;
        self.depth = bd;
        self.mips = mips.max(level + 1);
        self.samples = 1;
        if copied {
            // Queue writes would run before the recorded copy and be overwritten by it.
            self.used_epoch = frame.epoch;
        }
        self.invalidate();
        true
    }

    /// Immutable storage (`glTexStorage*`) or multisample storage.
    pub fn storage(
        &mut self,
        gpu: &Gpu,
        levels: u32,
        (w, h, d): (u32, u32, u32),
        info: FormatInfo,
        samples: u32,
    ) -> bool {
        if w == 0 || h == 0 || d == 0 {
            return false;
        }
        let max = gpu.limits.max_texture_dimension_2d;
        if w > max || h > max {
            return false;
        }
        let largest = if self.target == gl::TEXTURE_3D { w.max(h).max(d) } else { w.max(h) };
        let mips = levels.clamp(1, 32 - largest.leading_zeros());
        self.info = Some(info);
        self.tex = Some(self.create(gpu, info.format, (w, h, d), mips, samples));
        self.width = w;
        self.height = h;
        self.depth = d;
        self.mips = mips;
        self.samples = samples;
        self.invalidate();
        true
    }

    /// A copy of the current contents, for sampling a texture that is also being rendered to.
    pub fn snapshot(&self, frame: &mut Frame) -> Option<Texture> {
        let (tex, info) = (self.tex.as_ref()?, self.info?);
        if self.samples > 1 {
            return None;
        }
        let copy = self.create(&frame.gpu, info.format, (self.width, self.height, self.depth), self.mips, 1);
        for level in 0..self.mips {
            let (w, h, d) = self.level_size(level);
            frame.encoder().copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: tex,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &copy,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: d,
                },
            );
        }
        Some(Texture {
            target: self.target,
            params: self.params.clone(),
            base_level: self.base_level,
            max_level: self.max_level,
            swizzle: self.swizzle,
            depth_stencil_mode: self.depth_stencil_mode,
            internal_format: self.internal_format,
            info: self.info,
            tex: Some(copy),
            width: self.width,
            height: self.height,
            depth: self.depth,
            mips: self.mips,
            used_epoch: frame.epoch,
            ..Texture::default()
        })
    }

    fn invalidate(&mut self) {
        self.views.clear();
        self.generation = next_version();
    }

    /// Writes tightly packed texels (or compressed blocks) into a region of a level.
    pub fn write(
        &mut self,
        frame: &mut Frame,
        level: u32,
        (x, y, z): (u32, u32, u32),
        (w, h, d): (u32, u32, u32),
        data: &[u8],
    ) {
        let (Some(tex), Some(info)) = (&self.tex, self.info) else {
            return;
        };
        if w == 0 || h == 0 || d == 0 || level >= self.mips {
            return;
        }
        let format = info.format;
        if format.has_depth_aspect() || format.has_stencil_aspect() && format != wgpu::TextureFormat::Stencil8 {
            if format != wgpu::TextureFormat::Depth16Unorm {
                log::warn!("uploading depth data into {format:?} is not supported");
                return;
            }
        }
        let (bw, bh) = format.block_dimensions();
        let block = format.block_copy_size(None).unwrap_or(4);
        let blocks_x = w.div_ceil(bw);
        let blocks_y = h.div_ceil(bh);
        let row = blocks_x * block;
        if data.len() < (row * blocks_y * d) as usize {
            return;
        }
        let (lw, lh, ld) = self.level_size(level);
        // Block-compressed copies must cover whole blocks (the physical level size).
        let (pw, ph) = (lw.div_ceil(bw) * bw, lh.div_ceil(bh) * bh);
        if x + w > pw || y + h > ph || z + d > ld {
            return;
        }
        let size = wgpu::Extent3d {
            width: (w.div_ceil(bw) * bw).min(pw - x),
            height: (h.div_ceil(bh) * bh).min(ph - y),
            depth_or_array_layers: d,
        };
        let destination = wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: level,
            origin: wgpu::Origin3d { x, y, z },
            aspect: wgpu::TextureAspect::All,
        };
        if self.used_epoch == frame.epoch {
            // Already referenced by recorded commands: copy in order through a staging buffer.
            let aligned = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
            let mut staged = vec![0u8; (aligned * blocks_y * d) as usize];
            for i in 0..(blocks_y * d) as usize {
                staged[i * aligned as usize..][..row as usize].copy_from_slice(&data[i * row as usize..][..row as usize]);
            }
            let (buffer, offset) = frame.upload(&staged);
            frame.encoder().copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset,
                        bytes_per_row: Some(aligned),
                        rows_per_image: Some(blocks_y),
                    },
                },
                destination,
                size,
            );
        } else {
            frame.gpu.queue.write_texture(
                destination,
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(blocks_y),
                },
                size,
            );
            frame.note_upload(data.len() as u64);
        }
    }

    pub fn view(&mut self, key: ViewKey, swizzle_supported: bool) -> Option<wgpu::TextureView> {
        let tex = self.tex.as_ref()?;
        let info = self.info?;
        if let Some(v) = self.views.get(&key) {
            return Some(v.clone());
        }
        let aspect = if info.format.has_depth_aspect() && info.format.has_stencil_aspect() && !key.attachment {
            if key.stencil {
                wgpu::TextureAspect::StencilOnly
            } else {
                wgpu::TextureAspect::DepthOnly
            }
        } else {
            wgpu::TextureAspect::All
        };
        let format = if key.linear {
            Some(info.format.remove_srgb_suffix())
        } else {
            None
        };
        let swizzle = if swizzle_supported && key.swizzle != NO_SWIZZLE {
            let c = |v: u32| match v {
                gl::RED => wgpu::ComponentSwizzle::R,
                gl::GREEN => wgpu::ComponentSwizzle::G,
                gl::BLUE => wgpu::ComponentSwizzle::B,
                gl::ALPHA => wgpu::ComponentSwizzle::A,
                gl::ONE => wgpu::ComponentSwizzle::One,
                _ => wgpu::ComponentSwizzle::Zero,
            };
            wgpu::TextureComponentSwizzle {
                r: c(key.swizzle[0]),
                g: c(key.swizzle[1]),
                b: c(key.swizzle[2]),
                a: c(key.swizzle[3]),
            }
        } else {
            Default::default()
        };
        let view = tex.create_view(&wgpu::TextureViewDescriptor {
            label: None,
            format,
            dimension: Some(key.dimension),
            usage: if key.attachment {
                None
            } else {
                Some(wgpu::TextureUsages::TEXTURE_BINDING & tex.usage())
            },
            aspect,
            base_mip_level: key.base_level,
            mip_level_count: Some(key.level_count),
            base_array_layer: key.base_layer,
            array_layer_count: if key.dimension == wgpu::TextureViewDimension::D3 {
                None
            } else {
                Some(key.layer_count)
            },
            swizzle,
        });
        self.views.insert(key, view.clone());
        Some(view)
    }

    /// View used for sampling with `params`; `None` if the texture is incomplete.
    pub fn sample_view(&mut self, params: &SamplerParams, stencil: bool, swizzle: bool) -> Option<wgpu::TextureView> {
        self.tex.as_ref()?;
        let base = (self.base_level.max(0) as u32).min(self.mips.saturating_sub(1));
        let count = if params.uses_mipmaps() {
            (self.max_level.max(0) as u32).min(self.mips - 1).saturating_sub(base) + 1
        } else {
            1
        };
        let dimension = match self.target {
            gl::TEXTURE_1D => wgpu::TextureViewDimension::D1,
            gl::TEXTURE_3D => wgpu::TextureViewDimension::D3,
            gl::TEXTURE_CUBE_MAP => wgpu::TextureViewDimension::Cube,
            gl::TEXTURE_CUBE_MAP_ARRAY => wgpu::TextureViewDimension::CubeArray,
            gl::TEXTURE_2D_ARRAY | gl::TEXTURE_1D_ARRAY | gl::TEXTURE_2D_MULTISAMPLE_ARRAY => wgpu::TextureViewDimension::D2Array,
            _ => wgpu::TextureViewDimension::D2,
        };
        let layers = if dimension == wgpu::TextureViewDimension::D3 {
            1
        } else {
            self.depth
        };
        let key = ViewKey {
            dimension,
            base_level: base,
            level_count: count,
            base_layer: 0,
            layer_count: layers,
            stencil,
            attachment: false,
            linear: false,
            swizzle: self.swizzle,
        };
        self.view(key, swizzle)
    }

    /// Fills the 2D emulation of a buffer texture (4096 texels wide, see the SPIR-V lowering).
    pub fn update_from_buffer(&mut self, gpu: &Gpu, buffer: &Buffer) -> bool {
        if self.buffer_version == buffer.version && self.tex.is_some() {
            return true;
        }
        let Some(mut info) = formats::internal_format(self.buffer_format, gl::UNSIGNED_BYTE, gpu.features) else {
            return false;
        };
        let rgb32 = matches!(self.buffer_format, gl::RGB32F | gl::RGB32I | gl::RGB32UI);
        let source_texel = if rgb32 { 12 } else { formats::texel_size(info.format) };
        if rgb32 {
            info.format = match self.buffer_format {
                gl::RGB32F => wgpu::TextureFormat::Rgba32Float,
                gl::RGB32I => wgpu::TextureFormat::Rgba32Sint,
                _ => wgpu::TextureFormat::Rgba32Uint,
            };
        }
        let texel = formats::texel_size(info.format);
        const WIDTH: u32 = 4096;
        let count = buffer.data.len() / source_texel;
        let height = (count as u32).div_ceil(WIDTH).max(1);
        if height > gpu.limits.max_texture_dimension_2d {
            log::warn!("buffer texture with {count} texels is too large");
            return false;
        }
        let mut data = vec![0u8; (WIDTH * height) as usize * texel];
        for i in 0..count {
            data[i * texel..i * texel + source_texel].copy_from_slice(&buffer.data[i * source_texel..(i + 1) * source_texel]);
            if rgb32 && self.buffer_format == gl::RGB32F {
                data[i * texel + 12..i * texel + 16].copy_from_slice(&1f32.to_le_bytes());
            }
        }
        // A new texture per version keeps earlier draws intact.
        let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("texel buffer"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: info.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        gpu.queue.write_texture(
            tex.as_image_copy(),
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(WIDTH * texel as u32),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width: WIDTH,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.tex = Some(tex);
        self.info = Some(info);
        self.width = WIDTH;
        self.height = height;
        self.depth = 1;
        self.mips = 1;
        self.samples = 1;
        self.target = gl::TEXTURE_BUFFER;
        self.buffer_version = buffer.version;
        self.invalidate();
        true
    }
}
