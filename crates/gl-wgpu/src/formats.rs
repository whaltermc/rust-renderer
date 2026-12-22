//! GL internal formats mapped to wgpu formats, and CPU pixel conversion.

use wgpu::TextureFormat as Tf;

use crate::consts as gl;
use crate::state::PixelStore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatInfo {
    pub format: Tf,
    /// GL base internal format, which decides channel replication on upload.
    pub base: u32,
}

pub fn is_depth(format: Tf) -> bool {
    format.has_depth_aspect()
}

pub fn is_integer(format: Tf) -> bool {
    matches!(
        format.sample_type(None, None),
        Some(wgpu::TextureSampleType::Sint | wgpu::TextureSampleType::Uint)
    )
}

/// Maps a GL internal format to the wgpu format used to store it.
pub fn internal_format(internal: u32, ty: u32, features: wgpu::Features) -> Option<FormatInfo> {
    let norm16 = features.contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM);
    let bc = features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
    let d32s8 = features.contains(wgpu::Features::DEPTH32FLOAT_STENCIL8);
    let depth_stencil = if d32s8 { Tf::Depth32FloatStencil8 } else { Tf::Depth24PlusStencil8 };
    let (format, base) = match internal {
        1 | gl::LUMINANCE | gl::LUMINANCE4 | gl::LUMINANCE8 | gl::LUMINANCE12 | gl::LUMINANCE16 => {
            (Tf::Rgba8Unorm, gl::LUMINANCE)
        }
        2 | gl::LUMINANCE_ALPHA | gl::LUMINANCE4_ALPHA4 | gl::LUMINANCE8_ALPHA8 => (Tf::Rgba8Unorm, gl::LUMINANCE_ALPHA),
        gl::ALPHA | gl::ALPHA4 | gl::ALPHA8 | gl::ALPHA12 | gl::ALPHA16 => (Tf::Rgba8Unorm, gl::ALPHA),
        gl::INTENSITY | gl::INTENSITY4 | gl::INTENSITY8 => (Tf::Rgba8Unorm, gl::INTENSITY),

        gl::RED | gl::R8 => (Tf::R8Unorm, gl::RED),
        gl::R8_SNORM => (Tf::R8Snorm, gl::RED),
        gl::R16 => (if norm16 { Tf::R16Unorm } else { Tf::R16Float }, gl::RED),
        gl::R16_SNORM => (if norm16 { Tf::R16Snorm } else { Tf::R16Float }, gl::RED),
        gl::R16F => (Tf::R16Float, gl::RED),
        gl::R32F => (Tf::R32Float, gl::RED),
        gl::R8I => (Tf::R8Sint, gl::RED),
        gl::R8UI => (Tf::R8Uint, gl::RED),
        gl::R16I => (Tf::R16Sint, gl::RED),
        gl::R16UI => (Tf::R16Uint, gl::RED),
        gl::R32I => (Tf::R32Sint, gl::RED),
        gl::R32UI => (Tf::R32Uint, gl::RED),

        gl::RG | gl::RG8 => (Tf::Rg8Unorm, gl::RG),
        gl::RG8_SNORM => (Tf::Rg8Snorm, gl::RG),
        gl::RG16 => (if norm16 { Tf::Rg16Unorm } else { Tf::Rg16Float }, gl::RG),
        gl::RG16_SNORM => (if norm16 { Tf::Rg16Snorm } else { Tf::Rg16Float }, gl::RG),
        gl::RG16F => (Tf::Rg16Float, gl::RG),
        gl::RG32F => (Tf::Rg32Float, gl::RG),
        gl::RG8I => (Tf::Rg8Sint, gl::RG),
        gl::RG8UI => (Tf::Rg8Uint, gl::RG),
        gl::RG16I => (Tf::Rg16Sint, gl::RG),
        gl::RG16UI => (Tf::Rg16Uint, gl::RG),
        gl::RG32I => (Tf::Rg32Sint, gl::RG),
        gl::RG32UI => (Tf::Rg32Uint, gl::RG),

        3 | gl::RGB | gl::R3_G3_B2 | gl::RGB4 | gl::RGB5 | gl::RGB565 | gl::RGB8 | gl::COMPRESSED_RGB => {
            (Tf::Rgba8Unorm, gl::RGB)
        }
        gl::RGB8_SNORM => (Tf::Rgba8Snorm, gl::RGB),
        gl::RGB10 | gl::RGB12 | gl::RGB16 => (if norm16 { Tf::Rgba16Unorm } else { Tf::Rgba16Float }, gl::RGB),
        gl::RGB16F => (Tf::Rgba16Float, gl::RGB),
        gl::RGB32F => (Tf::Rgba32Float, gl::RGB),
        gl::R11F_G11F_B10F => (Tf::Rg11b10Ufloat, gl::RGB),
        gl::RGB9_E5 => (Tf::Rgb9e5Ufloat, gl::RGB),
        gl::SRGB | gl::SRGB8 => (Tf::Rgba8UnormSrgb, gl::RGB),
        gl::RGB8I => (Tf::Rgba8Sint, gl::RGB),
        gl::RGB8UI => (Tf::Rgba8Uint, gl::RGB),
        gl::RGB16I => (Tf::Rgba16Sint, gl::RGB),
        gl::RGB16UI => (Tf::Rgba16Uint, gl::RGB),
        gl::RGB32I => (Tf::Rgba32Sint, gl::RGB),
        gl::RGB32UI => (Tf::Rgba32Uint, gl::RGB),

        4 | gl::RGBA | gl::BGRA | gl::RGBA2 | gl::RGBA4 | gl::RGB5_A1 | gl::RGBA8 | gl::COMPRESSED_RGBA => {
            (Tf::Rgba8Unorm, gl::RGBA)
        }
        gl::RGBA8_SNORM => (Tf::Rgba8Snorm, gl::RGBA),
        gl::RGB10_A2 => (Tf::Rgb10a2Unorm, gl::RGBA),
        gl::RGB10_A2UI => (Tf::Rgb10a2Uint, gl::RGBA),
        gl::RGBA12 | gl::RGBA16 => (if norm16 { Tf::Rgba16Unorm } else { Tf::Rgba16Float }, gl::RGBA),
        gl::RGBA16_SNORM => (if norm16 { Tf::Rgba16Snorm } else { Tf::Rgba16Float }, gl::RGBA),
        gl::RGBA16F => (Tf::Rgba16Float, gl::RGBA),
        gl::RGBA32F => (Tf::Rgba32Float, gl::RGBA),
        gl::SRGB_ALPHA | gl::SRGB8_ALPHA8 => (Tf::Rgba8UnormSrgb, gl::RGBA),
        gl::RGBA8I => (Tf::Rgba8Sint, gl::RGBA),
        gl::RGBA8UI => (Tf::Rgba8Uint, gl::RGBA),
        gl::RGBA16I => (Tf::Rgba16Sint, gl::RGBA),
        gl::RGBA16UI => (Tf::Rgba16Uint, gl::RGBA),
        gl::RGBA32I => (Tf::Rgba32Sint, gl::RGBA),
        gl::RGBA32UI => (Tf::Rgba32Uint, gl::RGBA),

        gl::DEPTH_COMPONENT => {
            if ty == gl::UNSIGNED_INT_24_8 {
                (depth_stencil, gl::DEPTH_STENCIL)
            } else {
                (Tf::Depth32Float, gl::DEPTH_COMPONENT)
            }
        }
        gl::DEPTH_COMPONENT16 | gl::DEPTH_COMPONENT24 | gl::DEPTH_COMPONENT32 | gl::DEPTH_COMPONENT32F => {
            (Tf::Depth32Float, gl::DEPTH_COMPONENT)
        }
        gl::DEPTH_STENCIL | gl::DEPTH24_STENCIL8 | gl::DEPTH32F_STENCIL8 => (depth_stencil, gl::DEPTH_STENCIL),
        gl::STENCIL_INDEX | gl::STENCIL_INDEX8 => (Tf::Stencil8, gl::STENCIL_INDEX),

        gl::COMPRESSED_RGB_S3TC_DXT1_EXT | gl::COMPRESSED_RGBA_S3TC_DXT1_EXT if bc => (Tf::Bc1RgbaUnorm, gl::RGBA),
        gl::COMPRESSED_SRGB_S3TC_DXT1_EXT | gl::COMPRESSED_SRGB_ALPHA_S3TC_DXT1_EXT if bc => (Tf::Bc1RgbaUnormSrgb, gl::RGBA),
        gl::COMPRESSED_RGBA_S3TC_DXT3_EXT if bc => (Tf::Bc2RgbaUnorm, gl::RGBA),
        gl::COMPRESSED_SRGB_ALPHA_S3TC_DXT3_EXT if bc => (Tf::Bc2RgbaUnormSrgb, gl::RGBA),
        gl::COMPRESSED_RGBA_S3TC_DXT5_EXT if bc => (Tf::Bc3RgbaUnorm, gl::RGBA),
        gl::COMPRESSED_SRGB_ALPHA_S3TC_DXT5_EXT if bc => (Tf::Bc3RgbaUnormSrgb, gl::RGBA),
        gl::COMPRESSED_RED_RGTC1 if bc => (Tf::Bc4RUnorm, gl::RED),
        gl::COMPRESSED_SIGNED_RED_RGTC1 if bc => (Tf::Bc4RSnorm, gl::RED),
        gl::COMPRESSED_RG_RGTC2 if bc => (Tf::Bc5RgUnorm, gl::RG),
        gl::COMPRESSED_SIGNED_RG_RGTC2 if bc => (Tf::Bc5RgSnorm, gl::RG),
        gl::COMPRESSED_RGBA_BPTC_UNORM if bc => (Tf::Bc7RgbaUnorm, gl::RGBA),
        gl::COMPRESSED_SRGB_ALPHA_BPTC_UNORM if bc => (Tf::Bc7RgbaUnormSrgb, gl::RGBA),
        _ => return None,
    };
    Some(FormatInfo { format, base })
}

/// Number of components of a client pixel format.
fn components(format: u32) -> Option<usize> {
    Some(match format {
        gl::RED | gl::GREEN | gl::BLUE | gl::ALPHA | gl::LUMINANCE | gl::DEPTH_COMPONENT | gl::STENCIL_INDEX | gl::RED_INTEGER
        | gl::GREEN_INTEGER | gl::BLUE_INTEGER => 1,
        gl::RG | gl::RG_INTEGER | gl::LUMINANCE_ALPHA | gl::DEPTH_STENCIL => 2,
        gl::RGB | gl::BGR | gl::RGB_INTEGER | gl::BGR_INTEGER => 3,
        gl::RGBA | gl::BGRA | gl::RGBA_INTEGER | gl::BGRA_INTEGER => 4,
        _ => return None,
    })
}

fn is_integer_format(format: u32) -> bool {
    matches!(
        format,
        gl::RED_INTEGER
            | gl::GREEN_INTEGER
            | gl::BLUE_INTEGER
            | gl::RG_INTEGER
            | gl::RGB_INTEGER
            | gl::BGR_INTEGER
            | gl::RGBA_INTEGER
            | gl::BGRA_INTEGER
            | gl::STENCIL_INDEX
    )
}

fn type_size(ty: u32) -> Option<(usize, bool)> {
    // (bytes, packed: one element holds a whole pixel)
    Some(match ty {
        gl::UNSIGNED_BYTE | gl::BYTE => (1, false),
        gl::UNSIGNED_SHORT | gl::SHORT | gl::HALF_FLOAT | gl::HALF_FLOAT_OES => (2, false),
        gl::UNSIGNED_INT | gl::INT | gl::FLOAT => (4, false),
        gl::UNSIGNED_BYTE_3_3_2 | gl::UNSIGNED_BYTE_2_3_3_REV => (1, true),
        gl::UNSIGNED_SHORT_5_6_5
        | gl::UNSIGNED_SHORT_5_6_5_REV
        | gl::UNSIGNED_SHORT_4_4_4_4
        | gl::UNSIGNED_SHORT_4_4_4_4_REV
        | gl::UNSIGNED_SHORT_5_5_5_1
        | gl::UNSIGNED_SHORT_1_5_5_5_REV => (2, true),
        gl::UNSIGNED_INT_8_8_8_8
        | gl::UNSIGNED_INT_8_8_8_8_REV
        | gl::UNSIGNED_INT_10_10_10_2
        | gl::UNSIGNED_INT_2_10_10_10_REV
        | gl::UNSIGNED_INT_24_8
        | gl::UNSIGNED_INT_10F_11F_11F_REV
        | gl::UNSIGNED_INT_5_9_9_9_REV => (4, true),
        gl::FLOAT_32_UNSIGNED_INT_24_8_REV => (8, true),
        _ => return None,
    })
}

pub fn pixel_size(format: u32, ty: u32) -> Option<usize> {
    let (size, packed) = type_size(ty)?;
    let n = components(format)?;
    Some(if packed { size } else { size * n })
}

/// Row stride, image stride and start offset of a client image.
pub struct Layout {
    pub pixel: usize,
    pub row: usize,
    pub image: usize,
    pub start: usize,
    /// Bytes from the pointer to one past the last pixel.
    pub end: usize,
}

pub fn layout(format: u32, ty: u32, store: &PixelStore, w: usize, h: usize, d: usize, use_image: bool) -> Option<Layout> {
    let pixel = pixel_size(format, ty)?;
    let row_pixels = if store.row_length > 0 { store.row_length as usize } else { w };
    let align = store.alignment.max(1) as usize;
    let row = (row_pixels * pixel).div_ceil(align) * align;
    let image_rows = if use_image && store.image_height > 0 { store.image_height as usize } else { h };
    let image = row * image_rows;
    let skip_images = if use_image { store.skip_images.max(0) as usize } else { 0 };
    let start = skip_images * image + store.skip_rows.max(0) as usize * row + store.skip_pixels.max(0) as usize * pixel;
    let end = if w == 0 || h == 0 || d == 0 {
        start
    } else {
        start + (d - 1) * image + (h - 1) * row + w * pixel
    };
    Some(Layout {
        pixel,
        row,
        image,
        start,
        end,
    })
}

pub fn half_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = (h >> 10) & 0x1f;
    let man = (h & 0x3ff) as f32;
    sign * match exp {
        0 => man * 2f32.powi(-24),
        31 => {
            if man == 0.0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => (1.0 + man / 1024.0) * 2f32.powi(exp as i32 - 15),
    }
}

pub fn f32_to_half(f: f32) -> u16 {
    let bits = f.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let man = bits & 0x7f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if man != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = (man | 0x80_0000) >> (14 - e);
        return sign | m as u16;
    }
    sign | ((e as u16) << 10) | (man >> 13) as u16
}

/// Unsigned float with `exp_bits` exponent and `man_bits` mantissa (R11F_G11F_B10F channels).
fn small_float_to_f32(v: u32, man_bits: u32) -> f32 {
    let exp = v >> man_bits;
    let man = (v & ((1 << man_bits) - 1)) as f32 / (1 << man_bits) as f32;
    match exp {
        0 => man * 2f32.powi(-14),
        31 => f32::INFINITY,
        _ => (1.0 + man) * 2f32.powi(exp as i32 - 15),
    }
}

fn f32_to_small_float(f: f32, man_bits: u32) -> u32 {
    if f <= 0.0 || f.is_nan() {
        return 0;
    }
    let max = (30u32 << man_bits) | ((1 << man_bits) - 1);
    let h = f32_to_half(f) as u32;
    let exp = h >> 10;
    let man = (h & 0x3ff) >> (10 - man_bits);
    ((exp << man_bits) | man).min(max)
}

fn rgb9e5_to_rgb(v: u32) -> [f64; 4] {
    let scale = 2f64.powi((v >> 27) as i32 - 24);
    [
        (v & 0x1ff) as f64 * scale,
        ((v >> 9) & 0x1ff) as f64 * scale,
        ((v >> 18) & 0x1ff) as f64 * scale,
        1.0,
    ]
}

fn rgb_to_rgb9e5(c: [f64; 4]) -> u32 {
    let clamp = |x: f64| x.clamp(0.0, 65408.0);
    let (r, g, b) = (clamp(c[0]), clamp(c[1]), clamp(c[2]));
    let max = r.max(g).max(b);
    let mut exp = if max > 0.0 { (max.log2().floor() as i32 + 16).max(0) } else { 0 };
    let mut scale = 2f64.powi(exp - 24);
    if (max / scale).round() >= 512.0 {
        exp += 1;
        scale *= 2.0;
    }
    let q = |x: f64| (x / scale).round() as u32 & 0x1ff;
    q(r) | (q(g) << 9) | (q(b) << 18) | ((exp as u32) << 27)
}

fn rd16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn rd32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn rdf32(b: &[u8]) -> f32 {
    f32::from_bits(rd32(b))
}

/// Decodes one client pixel into component values in format order.
fn decode_components(p: &[u8], format: u32, ty: u32, out: &mut [f64; 4]) {
    let integer = is_integer_format(format);
    let norm = |v: f64, max: f64| if integer { v } else { v / max };
    let snorm = |v: f64, max: f64| if integer { v } else { (v / max).max(-1.0) };
    let n = components(format).unwrap_or(4);
    let bits = |v: u32, shift: u32, width: u32| {
        let max = (1u32 << width) - 1;
        let c = (v >> shift) & max;
        if integer {
            c as f64
        } else {
            c as f64 / max as f64
        }
    };
    let packed = |v: u32, fields: &[(u32, u32)], out: &mut [f64; 4]| {
        for (i, &(shift, width)) in fields.iter().enumerate() {
            out[i] = bits(v, shift, width);
        }
    };
    match ty {
        gl::UNSIGNED_BYTE => (0..n).for_each(|i| out[i] = norm(p[i] as f64, 255.0)),
        gl::BYTE => (0..n).for_each(|i| out[i] = snorm(p[i] as i8 as f64, 127.0)),
        gl::UNSIGNED_SHORT => (0..n).for_each(|i| out[i] = norm(rd16(&p[i * 2..]) as f64, 65535.0)),
        gl::SHORT => (0..n).for_each(|i| out[i] = snorm(rd16(&p[i * 2..]) as i16 as f64, 32767.0)),
        gl::UNSIGNED_INT => (0..n).for_each(|i| out[i] = norm(rd32(&p[i * 4..]) as f64, u32::MAX as f64)),
        gl::INT => (0..n).for_each(|i| out[i] = snorm(rd32(&p[i * 4..]) as i32 as f64, i32::MAX as f64)),
        gl::FLOAT => (0..n).for_each(|i| out[i] = rdf32(&p[i * 4..]) as f64),
        gl::HALF_FLOAT | gl::HALF_FLOAT_OES => (0..n).for_each(|i| out[i] = half_to_f32(rd16(&p[i * 2..])) as f64),
        gl::UNSIGNED_BYTE_3_3_2 => packed(p[0] as u32, &[(5, 3), (2, 3), (0, 2)], out),
        gl::UNSIGNED_BYTE_2_3_3_REV => packed(p[0] as u32, &[(0, 3), (3, 3), (6, 2)], out),
        gl::UNSIGNED_SHORT_5_6_5 => packed(rd16(p) as u32, &[(11, 5), (5, 6), (0, 5)], out),
        gl::UNSIGNED_SHORT_5_6_5_REV => packed(rd16(p) as u32, &[(0, 5), (5, 6), (11, 5)], out),
        gl::UNSIGNED_SHORT_4_4_4_4 => packed(rd16(p) as u32, &[(12, 4), (8, 4), (4, 4), (0, 4)], out),
        gl::UNSIGNED_SHORT_4_4_4_4_REV => packed(rd16(p) as u32, &[(0, 4), (4, 4), (8, 4), (12, 4)], out),
        gl::UNSIGNED_SHORT_5_5_5_1 => packed(rd16(p) as u32, &[(11, 5), (6, 5), (1, 5), (0, 1)], out),
        gl::UNSIGNED_SHORT_1_5_5_5_REV => packed(rd16(p) as u32, &[(0, 5), (5, 5), (10, 5), (15, 1)], out),
        gl::UNSIGNED_INT_8_8_8_8 => packed(rd32(p), &[(24, 8), (16, 8), (8, 8), (0, 8)], out),
        gl::UNSIGNED_INT_8_8_8_8_REV => packed(rd32(p), &[(0, 8), (8, 8), (16, 8), (24, 8)], out),
        gl::UNSIGNED_INT_10_10_10_2 => packed(rd32(p), &[(22, 10), (12, 10), (2, 10), (0, 2)], out),
        gl::UNSIGNED_INT_2_10_10_10_REV => packed(rd32(p), &[(0, 10), (10, 10), (20, 10), (30, 2)], out),
        gl::UNSIGNED_INT_24_8 => {
            let v = rd32(p);
            out[0] = (v >> 8) as f64 / 0xff_ffff as f64;
            out[1] = (v & 0xff) as f64;
        }
        gl::FLOAT_32_UNSIGNED_INT_24_8_REV => {
            out[0] = rdf32(p) as f64;
            out[1] = (rd32(&p[4..]) & 0xff) as f64;
        }
        gl::UNSIGNED_INT_10F_11F_11F_REV => {
            let v = rd32(p);
            out[0] = small_float_to_f32(v & 0x7ff, 6) as f64;
            out[1] = small_float_to_f32((v >> 11) & 0x7ff, 6) as f64;
            out[2] = small_float_to_f32(v >> 22, 5) as f64;
        }
        gl::UNSIGNED_INT_5_9_9_9_REV => *out = rgb9e5_to_rgb(rd32(p)),
        _ => {}
    }
}

/// Client pixel to RGBA.
fn to_rgba(p: &[u8], format: u32, ty: u32) -> [f64; 4] {
    let mut c = [0.0; 4];
    decode_components(p, format, ty, &mut c);
    let one = 1.0;
    match format {
        gl::RED | gl::RED_INTEGER | gl::DEPTH_COMPONENT => [c[0], 0.0, 0.0, one],
        gl::GREEN | gl::GREEN_INTEGER => [0.0, c[0], 0.0, one],
        gl::BLUE | gl::BLUE_INTEGER => [0.0, 0.0, c[0], one],
        gl::ALPHA => [0.0, 0.0, 0.0, c[0]],
        gl::LUMINANCE => [c[0], c[0], c[0], one],
        gl::LUMINANCE_ALPHA => [c[0], c[0], c[0], c[1]],
        gl::STENCIL_INDEX => [0.0, c[0], 0.0, one],
        gl::DEPTH_STENCIL => [c[0], c[1], 0.0, one],
        gl::RG | gl::RG_INTEGER => [c[0], c[1], 0.0, one],
        gl::RGB | gl::RGB_INTEGER => [c[0], c[1], c[2], one],
        gl::BGR | gl::BGR_INTEGER => [c[2], c[1], c[0], one],
        gl::BGRA | gl::BGRA_INTEGER => [c[2], c[1], c[0], c[3]],
        _ => c,
    }
}

/// Applies the base internal format (e.g. ALPHA textures sample as (0, 0, 0, a)).
fn apply_base(c: [f64; 4], base: u32) -> [f64; 4] {
    match base {
        gl::ALPHA => [0.0, 0.0, 0.0, c[3]],
        gl::LUMINANCE => [c[0], c[0], c[0], 1.0],
        gl::LUMINANCE_ALPHA => [c[0], c[0], c[0], c[3]],
        gl::INTENSITY => [c[0], c[0], c[0], c[0]],
        gl::RGB => [c[0], c[1], c[2], 1.0],
        _ => c,
    }
}

/// Bytes per texel of an uncompressed format as laid out in buffers.
pub fn texel_size(format: Tf) -> usize {
    let aspect = format.has_depth_aspect().then_some(wgpu::TextureAspect::DepthOnly);
    format.block_copy_size(aspect).unwrap_or(4) as usize
}

/// Writes an RGBA value in `format`'s texel layout.
pub fn encode_texel(c: [f64; 4], format: Tf, out: &mut [u8]) {
    let un8 = |v: f64| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let sn8 = |v: f64| (v.clamp(-1.0, 1.0) * 127.0).round() as i8 as u8;
    let un16 = |v: f64| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
    let sn16 = |v: f64| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16;
    fn put16(out: &mut [u8], values: impl Iterator<Item = u16>) {
        for (i, v) in values.enumerate() {
            out[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
        }
    }
    fn put32(out: &mut [u8], values: impl Iterator<Item = u32>) {
        for (i, v) in values.enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    let n = format.components() as usize;
    match format {
        Tf::R8Unorm | Tf::Rg8Unorm | Tf::Rgba8Unorm | Tf::Rgba8UnormSrgb => (0..n).for_each(|i| out[i] = un8(c[i])),
        Tf::Bgra8Unorm | Tf::Bgra8UnormSrgb => out[..4].copy_from_slice(&[un8(c[2]), un8(c[1]), un8(c[0]), un8(c[3])]),
        Tf::R8Snorm | Tf::Rg8Snorm | Tf::Rgba8Snorm => (0..n).for_each(|i| out[i] = sn8(c[i])),
        Tf::R8Uint | Tf::Rg8Uint | Tf::Rgba8Uint => (0..n).for_each(|i| out[i] = c[i] as u64 as u8),
        // Stencil values travel in the green channel.
        Tf::Stencil8 => out[0] = c[1] as u64 as u8,
        Tf::R8Sint | Tf::Rg8Sint | Tf::Rgba8Sint => (0..n).for_each(|i| out[i] = c[i] as i64 as u8),
        Tf::R16Unorm | Tf::Rg16Unorm | Tf::Rgba16Unorm | Tf::Depth16Unorm => put16(out, (0..n).map(|i| un16(c[i]))),
        Tf::R16Snorm | Tf::Rg16Snorm | Tf::Rgba16Snorm => put16(out, (0..n).map(|i| sn16(c[i]))),
        Tf::R16Float | Tf::Rg16Float | Tf::Rgba16Float => put16(out, (0..n).map(|i| f32_to_half(c[i] as f32))),
        Tf::R16Uint | Tf::Rg16Uint | Tf::Rgba16Uint => put16(out, (0..n).map(|i| c[i] as u64 as u16)),
        Tf::R16Sint | Tf::Rg16Sint | Tf::Rgba16Sint => put16(out, (0..n).map(|i| c[i] as i64 as u16)),
        Tf::R32Float | Tf::Rg32Float | Tf::Rgba32Float => put32(out, (0..n).map(|i| (c[i] as f32).to_bits())),
        Tf::Depth32Float | Tf::Depth32FloatStencil8 => put32(out, std::iter::once((c[0] as f32).to_bits())),
        Tf::R32Uint | Tf::Rg32Uint | Tf::Rgba32Uint => put32(out, (0..n).map(|i| c[i] as u64 as u32)),
        Tf::R32Sint | Tf::Rg32Sint | Tf::Rgba32Sint => put32(out, (0..n).map(|i| c[i] as i64 as u32)),
        Tf::Rgb10a2Unorm => {
            let q = |v: f64, max: f64| (v.clamp(0.0, 1.0) * max + 0.5) as u32;
            let v = q(c[0], 1023.0) | q(c[1], 1023.0) << 10 | q(c[2], 1023.0) << 20 | q(c[3], 3.0) << 30;
            put32(out, std::iter::once(v));
        }
        Tf::Rgb10a2Uint => {
            let v = (c[0] as u32 & 0x3ff) | (c[1] as u32 & 0x3ff) << 10 | (c[2] as u32 & 0x3ff) << 20 | (c[3] as u32 & 3) << 30;
            put32(out, std::iter::once(v));
        }
        Tf::Rg11b10Ufloat => {
            let v = f32_to_small_float(c[0] as f32, 6)
                | f32_to_small_float(c[1] as f32, 6) << 11
                | f32_to_small_float(c[2] as f32, 5) << 22;
            put32(out, std::iter::once(v));
        }
        Tf::Rgb9e5Ufloat => put32(out, std::iter::once(rgb_to_rgb9e5(c))),
        _ => {}
    }
}

/// Reads a texel of `format` as RGBA.
pub fn decode_texel(t: &[u8], format: Tf) -> [f64; 4] {
    let mut c = [0.0, 0.0, 0.0, 1.0];
    let n = format.components() as usize;
    let un = |v: u32, max: u32| v as f64 / max as f64;
    match format {
        Tf::R8Unorm | Tf::Rg8Unorm | Tf::Rgba8Unorm | Tf::Rgba8UnormSrgb => (0..n).for_each(|i| c[i] = un(t[i] as u32, 255)),
        Tf::Bgra8Unorm | Tf::Bgra8UnormSrgb => {
            c = [un(t[2] as u32, 255), un(t[1] as u32, 255), un(t[0] as u32, 255), un(t[3] as u32, 255)]
        }
        Tf::R8Snorm | Tf::Rg8Snorm | Tf::Rgba8Snorm => (0..n).for_each(|i| c[i] = (t[i] as i8 as f64 / 127.0).max(-1.0)),
        Tf::R8Uint | Tf::Rg8Uint | Tf::Rgba8Uint => (0..n).for_each(|i| c[i] = t[i] as f64),
        Tf::Stencil8 => c[1] = t[0] as f64,
        Tf::R8Sint | Tf::Rg8Sint | Tf::Rgba8Sint => (0..n).for_each(|i| c[i] = t[i] as i8 as f64),
        Tf::R16Unorm | Tf::Rg16Unorm | Tf::Rgba16Unorm | Tf::Depth16Unorm => {
            (0..n).for_each(|i| c[i] = un(rd16(&t[i * 2..]) as u32, 65535))
        }
        Tf::R16Snorm | Tf::Rg16Snorm | Tf::Rgba16Snorm => {
            (0..n).for_each(|i| c[i] = (rd16(&t[i * 2..]) as i16 as f64 / 32767.0).max(-1.0))
        }
        Tf::R16Float | Tf::Rg16Float | Tf::Rgba16Float => (0..n).for_each(|i| c[i] = half_to_f32(rd16(&t[i * 2..])) as f64),
        Tf::R16Uint | Tf::Rg16Uint | Tf::Rgba16Uint => (0..n).for_each(|i| c[i] = rd16(&t[i * 2..]) as f64),
        Tf::R16Sint | Tf::Rg16Sint | Tf::Rgba16Sint => (0..n).for_each(|i| c[i] = rd16(&t[i * 2..]) as i16 as f64),
        Tf::R32Float | Tf::Rg32Float | Tf::Rgba32Float => (0..n).for_each(|i| c[i] = rdf32(&t[i * 4..]) as f64),
        Tf::Depth32Float | Tf::Depth32FloatStencil8 => c[0] = rdf32(t) as f64,
        Tf::R32Uint | Tf::Rg32Uint | Tf::Rgba32Uint => (0..n).for_each(|i| c[i] = rd32(&t[i * 4..]) as f64),
        Tf::R32Sint | Tf::Rg32Sint | Tf::Rgba32Sint => (0..n).for_each(|i| c[i] = rd32(&t[i * 4..]) as i32 as f64),
        Tf::Rgb10a2Unorm => {
            let v = rd32(t);
            c = [un(v & 0x3ff, 1023), un((v >> 10) & 0x3ff, 1023), un((v >> 20) & 0x3ff, 1023), un(v >> 30, 3)];
        }
        Tf::Rgb10a2Uint => {
            let v = rd32(t);
            c = [(v & 0x3ff) as f64, ((v >> 10) & 0x3ff) as f64, ((v >> 20) & 0x3ff) as f64, (v >> 30) as f64];
        }
        Tf::Rg11b10Ufloat => {
            let v = rd32(t);
            c = [
                small_float_to_f32(v & 0x7ff, 6) as f64,
                small_float_to_f32((v >> 11) & 0x7ff, 6) as f64,
                small_float_to_f32(v >> 22, 5) as f64,
                1.0,
            ];
        }
        Tf::Rgb9e5Ufloat => c = rgb9e5_to_rgb(rd32(t)),
        _ => {}
    }
    c
}

/// Converts a client image to tightly packed texels of `dst`.
/// `src` must cover `layout(..).end` bytes.
pub fn unpack(
    src: &[u8],
    format: u32,
    ty: u32,
    store: &PixelStore,
    (w, h, d): (usize, usize, usize),
    dst: FormatInfo,
    use_image: bool,
) -> Option<Vec<u8>> {
    let l = layout(format, ty, store, w, h, d, use_image)?;
    let out_texel = texel_size(dst.format);
    let mut out = vec![0u8; w * h * d * out_texel];
    if w == 0 || h == 0 || d == 0 {
        return Some(out);
    }
    if src.len() < l.end {
        return None;
    }
    let rgba8 = matches!(dst.format, Tf::Rgba8Unorm | Tf::Rgba8UnormSrgb) && matches!(dst.base, gl::RGBA | gl::RGB);
    let byte_type = ty == gl::UNSIGNED_BYTE || ty == gl::UNSIGNED_INT_8_8_8_8_REV;
    for z in 0..d {
        for y in 0..h {
            let row = &src[l.start + z * l.image + y * l.row..][..w * l.pixel];
            let o = &mut out[(z * h + y) * w * out_texel..][..w * out_texel];
            if rgba8 && byte_type && format == gl::RGBA && dst.base == gl::RGBA {
                o.copy_from_slice(row);
            } else if rgba8 && byte_type && format == gl::BGRA {
                for (s, t) in row.chunks_exact(4).zip(o.chunks_exact_mut(4)) {
                    let a = if dst.base == gl::RGB { 255 } else { s[3] };
                    t.copy_from_slice(&[s[2], s[1], s[0], a]);
                }
            } else if dst.format == Tf::R8Unorm && ty == gl::UNSIGNED_BYTE && format == gl::RED {
                o.copy_from_slice(row);
            } else {
                for (s, t) in row.chunks_exact(l.pixel).zip(o.chunks_exact_mut(out_texel)) {
                    encode_texel(apply_base(to_rgba(s, format, ty), dst.base), dst.format, t);
                }
            }
        }
    }
    Some(out)
}

/// Encodes RGBA as one client pixel.
fn encode_client(c: [f64; 4], format: u32, ty: u32, out: &mut [u8]) {
    let ordered: [f64; 4] = match format {
        gl::RED | gl::RED_INTEGER | gl::DEPTH_COMPONENT | gl::LUMINANCE => [c[0], 0.0, 0.0, 0.0],
        gl::GREEN | gl::GREEN_INTEGER => [c[1], 0.0, 0.0, 0.0],
        gl::BLUE | gl::BLUE_INTEGER => [c[2], 0.0, 0.0, 0.0],
        gl::ALPHA => [c[3], 0.0, 0.0, 0.0],
        gl::LUMINANCE_ALPHA => [c[0], c[3], 0.0, 0.0],
        gl::STENCIL_INDEX => [c[1], 0.0, 0.0, 0.0],
        gl::BGR | gl::BGR_INTEGER => [c[2], c[1], c[0], 0.0],
        gl::BGRA | gl::BGRA_INTEGER => [c[2], c[1], c[0], c[3]],
        _ => c,
    };
    let integer = is_integer_format(format);
    let un = |v: f64, max: f64| if integer { v.clamp(0.0, max) as u64 } else { (v.clamp(0.0, 1.0) * max + 0.5) as u64 };
    let sn = |v: f64, max: f64| {
        if integer {
            v.clamp(-max - 1.0, max) as i64
        } else {
            (v.clamp(-1.0, 1.0) * max).round() as i64
        }
    };
    let n = components(format).unwrap_or(4);
    let pack = |fields: &[(u32, u32)]| {
        fields
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, &(shift, width))| acc | (un(ordered[i], ((1u32 << width) - 1) as f64) as u32) << shift)
    };
    match ty {
        gl::UNSIGNED_BYTE => (0..n).for_each(|i| out[i] = un(ordered[i], 255.0) as u8),
        gl::BYTE => (0..n).for_each(|i| out[i] = sn(ordered[i], 127.0) as u8),
        gl::UNSIGNED_SHORT => (0..n).for_each(|i| out[i * 2..i * 2 + 2].copy_from_slice(&(un(ordered[i], 65535.0) as u16).to_le_bytes())),
        gl::SHORT => (0..n).for_each(|i| out[i * 2..i * 2 + 2].copy_from_slice(&(sn(ordered[i], 32767.0) as i16).to_le_bytes())),
        gl::UNSIGNED_INT => (0..n).for_each(|i| out[i * 4..i * 4 + 4].copy_from_slice(&(un(ordered[i], u32::MAX as f64) as u32).to_le_bytes())),
        gl::INT => (0..n).for_each(|i| out[i * 4..i * 4 + 4].copy_from_slice(&(sn(ordered[i], i32::MAX as f64) as i32).to_le_bytes())),
        gl::FLOAT => (0..n).for_each(|i| out[i * 4..i * 4 + 4].copy_from_slice(&(ordered[i] as f32).to_le_bytes())),
        gl::HALF_FLOAT | gl::HALF_FLOAT_OES => {
            (0..n).for_each(|i| out[i * 2..i * 2 + 2].copy_from_slice(&f32_to_half(ordered[i] as f32).to_le_bytes()))
        }
        gl::UNSIGNED_SHORT_5_6_5 => out.copy_from_slice(&(pack(&[(11, 5), (5, 6), (0, 5)]) as u16).to_le_bytes()),
        gl::UNSIGNED_SHORT_4_4_4_4 => out.copy_from_slice(&(pack(&[(12, 4), (8, 4), (4, 4), (0, 4)]) as u16).to_le_bytes()),
        gl::UNSIGNED_SHORT_5_5_5_1 => out.copy_from_slice(&(pack(&[(11, 5), (6, 5), (1, 5), (0, 1)]) as u16).to_le_bytes()),
        gl::UNSIGNED_INT_8_8_8_8 => out.copy_from_slice(&pack(&[(24, 8), (16, 8), (8, 8), (0, 8)]).to_le_bytes()),
        gl::UNSIGNED_INT_8_8_8_8_REV => out.copy_from_slice(&pack(&[(0, 8), (8, 8), (16, 8), (24, 8)]).to_le_bytes()),
        gl::UNSIGNED_INT_2_10_10_10_REV => out.copy_from_slice(&pack(&[(0, 10), (10, 10), (20, 10), (30, 2)]).to_le_bytes()),
        gl::UNSIGNED_INT_24_8 => {
            let v = ((c[0].clamp(0.0, 1.0) * 0xff_ffff as f64) as u32) << 8 | (c[1] as u32 & 0xff);
            out.copy_from_slice(&v.to_le_bytes());
        }
        gl::FLOAT_32_UNSIGNED_INT_24_8_REV => {
            out[..4].copy_from_slice(&(c[0] as f32).to_le_bytes());
            out[4..8].copy_from_slice(&(c[1] as u32 & 0xff).to_le_bytes());
        }
        gl::UNSIGNED_INT_10F_11F_11F_REV => {
            let v = f32_to_small_float(c[0] as f32, 6)
                | f32_to_small_float(c[1] as f32, 6) << 11
                | f32_to_small_float(c[2] as f32, 5) << 22;
            out.copy_from_slice(&v.to_le_bytes());
        }
        gl::UNSIGNED_INT_5_9_9_9_REV => out.copy_from_slice(&rgb_to_rgb9e5(c).to_le_bytes()),
        _ => {}
    }
}

/// Converts tightly packed texels of `src_format` into the client layout of `dst`.
/// `dst` must cover `layout(..).end` bytes.
pub fn pack(
    src: &[u8],
    src_format: FormatInfo,
    format: u32,
    ty: u32,
    store: &PixelStore,
    (w, h, d): (usize, usize, usize),
    dst: &mut [u8],
    use_image: bool,
) -> bool {
    let Some(l) = layout(format, ty, store, w, h, d, use_image) else {
        return false;
    };
    if w == 0 || h == 0 || d == 0 {
        return true;
    }
    let in_texel = texel_size(src_format.format);
    if dst.len() < l.end || src.len() < w * h * d * in_texel {
        return false;
    }
    let rgba8 = matches!(src_format.format, Tf::Rgba8Unorm | Tf::Rgba8UnormSrgb);
    for z in 0..d {
        for y in 0..h {
            let row = &src[(z * h + y) * w * in_texel..][..w * in_texel];
            let o = &mut dst[l.start + z * l.image + y * l.row..][..w * l.pixel];
            if rgba8 && format == gl::RGBA && (ty == gl::UNSIGNED_BYTE || ty == gl::UNSIGNED_INT_8_8_8_8_REV) {
                o.copy_from_slice(row);
            } else {
                for (s, t) in row.chunks_exact(in_texel).zip(o.chunks_exact_mut(l.pixel)) {
                    encode_client(decode_texel(s, src_format.format), format, ty, t);
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_round_trip() {
        for v in [0.0f32, 1.0, -2.5, 0.1, 65504.0] {
            assert!((half_to_f32(f32_to_half(v)) - v).abs() <= v.abs() / 1000.0);
        }
    }

    #[test]
    fn bgra_unpack_respects_row_length() {
        let store = PixelStore {
            row_length: 3,
            ..Default::default()
        };
        let src: Vec<u8> = (0..24).collect();
        let dst = FormatInfo {
            format: Tf::Rgba8Unorm,
            base: gl::RGBA,
        };
        let out = unpack(&src, gl::BGRA, gl::UNSIGNED_BYTE, &store, (2, 2, 1), dst, false).unwrap();
        assert_eq!(out, vec![2, 1, 0, 3, 6, 5, 4, 7, 14, 13, 12, 15, 18, 17, 16, 19]);
    }

    #[test]
    fn luminance_replicates() {
        let dst = internal_format(gl::LUMINANCE, gl::UNSIGNED_BYTE, wgpu::Features::empty()).unwrap();
        let out = unpack(&[9], gl::LUMINANCE, gl::UNSIGNED_BYTE, &PixelStore::default(), (1, 1, 1), dst, false).unwrap();
        assert_eq!(out, vec![9, 9, 9, 255]);
    }
}
