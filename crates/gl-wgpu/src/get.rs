//! `glGet*` state and limits, and the version/extension strings.

use std::ffi::CString;
use std::sync::OnceLock;

use crate::compat;
use crate::consts as gl;
use crate::context::{Context, Shared};
use crate::state::{AttribValue, IndexedBinding};
use crate::texture::target_index;

pub const MAJOR: u32 = 4;
pub const MINOR: u32 = 6;
pub const VERSION: &str = concat!("4.6.0 RustGL ", env!("CARGO_PKG_VERSION"));
pub const SHADING_LANGUAGE_VERSION: &str = "4.60";

/// Extensions whose functions are all implemented. `GL_ARB_shader_objects` is deliberately
/// absent: GL 2.0 names cover it, and apitrace shares one handle map between shaders and
/// programs when it is listed, which breaks captures that numbered them separately.
pub const EXTENSIONS: &[&str] = &[
    "GL_ARB_arrays_of_arrays",
    "GL_ARB_compatibility",
    "GL_ARB_compute_shader",
    "GL_ARB_copy_buffer",
    "GL_ARB_depth_texture",
    "GL_ARB_draw_buffers",
    "GL_ARB_draw_elements_base_vertex",
    "GL_ARB_explicit_attrib_location",
    "GL_ARB_fragment_shader",
    "GL_ARB_fragment_shader_interlock",
    "GL_ARB_framebuffer_object",
    "GL_ARB_framebuffer_sRGB",
    "GL_ARB_gpu_shader_int64",
    "GL_ARB_half_float_pixel",
    "GL_ARB_indirect_parameters",
    "GL_ARB_map_buffer_range",
    "GL_ARB_multi_bind",
    "GL_ARB_multitexture",
    "GL_ARB_occlusion_query",
    "GL_ARB_pixel_buffer_object",
    "GL_ARB_sampler_objects",
    "GL_ARB_seamless_cube_map",
    "GL_ARB_shader_draw_parameters",
    "GL_ARB_shadow",
    "GL_ARB_shading_language_100",
    "GL_ARB_shader_storage_buffer_object",
    "GL_ARB_spirv",
    "GL_ARB_sync",
    "GL_ARB_texture_border_clamp",
    "GL_ARB_texture_buffer_object",
    "GL_ARB_texture_buffer_object_rgb32",
    "GL_ARB_texture_compression",
    "GL_ARB_texture_cube_map",
    "GL_ARB_texture_env_combine",
    "GL_ARB_texture_float",
    "GL_ARB_texture_non_power_of_two",
    "GL_ARB_texture_rg",
    "GL_ARB_uniform_buffer_object",
    "GL_ARB_vertex_array_bgra",
    "GL_ARB_vertex_array_object",
    "GL_ARB_vertex_buffer_object",
    "GL_ARB_vertex_shader",
    "GL_EXT_bgra",
    "GL_EXT_blend_color",
    "GL_EXT_blend_equation_separate",
    "GL_EXT_blend_func_separate",
    "GL_EXT_blend_minmax",
    "GL_EXT_blend_subtract",
    "GL_EXT_copy_texture",
    "GL_EXT_draw_buffers2",
    "GL_EXT_framebuffer_blit",
    "GL_EXT_framebuffer_multisample",
    "GL_EXT_framebuffer_object",
    "GL_EXT_packed_depth_stencil",
    "GL_EXT_texture",
    "GL_EXT_texture_filter_anisotropic",
    "GL_EXT_texture_sRGB",
    "GL_NV_fog_distance",
    "GL_SGIS_generate_mipmap",
];

fn advertised() -> impl Iterator<Item = &'static str> {
    EXTENSIONS.iter().copied()
}

fn static_string(s: &str) -> *const u8 {
    static CACHE: OnceLock<parking_lot::Mutex<Vec<CString>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mut cache = cache.lock();
    if let Some(found) = cache.iter().find(|c| c.as_bytes() == s.as_bytes()) {
        return found.as_ptr().cast();
    }
    let owned = CString::new(s).unwrap_or_default();
    let ptr = owned.as_ptr().cast();
    cache.push(owned);
    ptr
}

pub fn string(c: &mut Context, name: u32) -> *const u8 {
    match name {
        gl::VENDOR => static_string("RustGL"),
        gl::RENDERER => {
            let info = &c.gpu.info;
            static_string(&format!("{} ({:?}, wgpu)", info.name, info.backend))
        }
        gl::VERSION => static_string(VERSION),
        gl::SHADING_LANGUAGE_VERSION => static_string(SHADING_LANGUAGE_VERSION),
        gl::EXTENSIONS => static_string(&advertised().collect::<Vec<_>>().join(" ")),
        _ => {
            c.set_error(gl::INVALID_ENUM);
            std::ptr::null()
        }
    }
}

pub fn string_i(c: &mut Context, name: u32, index: u32) -> *const u8 {
    if name != gl::EXTENSIONS {
        c.set_error(gl::INVALID_ENUM);
        return std::ptr::null();
    }
    match advertised().nth(index as usize) {
        Some(e) => static_string(e),
        None => {
            c.set_error(gl::INVALID_VALUE);
            std::ptr::null()
        }
    }
}

/// A queried value before conversion to the caller's type.
pub struct Value {
    pub values: Vec<f64>,
    /// Colors and normals map [-1, 1] onto the full integer range.
    pub normalized: bool,
}

fn ints<const N: usize>(v: [i64; N]) -> Option<Value> {
    Some(Value {
        values: v.iter().map(|&x| x as f64).collect(),
        normalized: false,
    })
}

fn int(v: i64) -> Option<Value> {
    ints([v])
}

fn boolean(v: bool) -> Option<Value> {
    int(v.into())
}

fn floats(v: &[f32]) -> Option<Value> {
    Some(Value {
        values: v.iter().map(|&x| x as f64).collect(),
        normalized: false,
    })
}

fn colors(v: &[f32]) -> Option<Value> {
    Some(Value {
        values: v.iter().map(|&x| x as f64).collect(),
        normalized: true,
    })
}

fn indexed(c: &Context, pname: u32, index: u32) -> Option<Value> {
    let i = index as usize;
    let binding = |list: &[IndexedBinding]| list.get(i).copied();
    match pname {
        gl::UNIFORM_BUFFER_BINDING => int(binding(c.state.uniform_bindings.as_slice())?.buffer.into()),
        gl::UNIFORM_BUFFER_START => int(binding(c.state.uniform_bindings.as_slice())?.offset as i64),
        gl::UNIFORM_BUFFER_SIZE => int(binding(c.state.uniform_bindings.as_slice())?.size as i64),
        gl::SHADER_STORAGE_BUFFER_BINDING => int(binding(c.state.storage_bindings.as_slice())?.buffer.into()),
        gl::SHADER_STORAGE_BUFFER_START => int(binding(c.state.storage_bindings.as_slice())?.offset as i64),
        gl::SHADER_STORAGE_BUFFER_SIZE => int(binding(c.state.storage_bindings.as_slice())?.size as i64),
        gl::COLOR_WRITEMASK => {
            let m = c.state.color_mask.get(i)?;
            ints(m.map(i64::from))
        }
        gl::BLEND => boolean(i < 8 && c.state.blend_enabled & (1 << i) != 0),
        gl::BLEND_SRC_RGB => int(c.state.blend.get(i)?.src_rgb.into()),
        gl::BLEND_DST_RGB => int(c.state.blend.get(i)?.dst_rgb.into()),
        gl::BLEND_SRC_ALPHA => int(c.state.blend.get(i)?.src_alpha.into()),
        gl::BLEND_DST_ALPHA => int(c.state.blend.get(i)?.dst_alpha.into()),
        gl::BLEND_EQUATION_RGB => int(c.state.blend.get(i)?.eq_rgb.into()),
        gl::BLEND_EQUATION_ALPHA => int(c.state.blend.get(i)?.eq_alpha.into()),
        gl::SAMPLE_MASK_VALUE if i == 0 => int(c.state.sample_mask_value.into()),
        gl::VIEWPORT if i == 0 => ints(c.state.viewport.map(i64::from)),
        gl::SCISSOR_BOX if i == 0 => ints(c.state.scissor.map(i64::from)),
        _ => None,
    }
}

pub fn get(c: &mut Context, s: &Shared, pname: u32) -> Option<Value> {
    let limits = c.gpu.limits.clone();
    let max_tex = limits.max_texture_dimension_2d as i64;
    let units = limits.max_sampled_textures_per_shader_stage.min(32) as i64;
    let st = &c.state;
    let f = &c.compat.fixed;
    let unit = st.active_texture;
    let texture_binding = |target: u32| -> Option<Value> {
        int(st.textures[unit][target_index(target)?].into())
    };
    let draw_fbo_samples = || -> i64 {
        if st.draw_fbo == 0 {
            1
        } else {
            c.fbos
                .get(st.draw_fbo)
                .and_then(|fbo| {
                    fbo.color.iter().find_map(|a| match a {
                        crate::framebuffer::Attachment::Renderbuffer(n) => s.renderbuffers.get(*n).map(|r| r.samples.max(1) as i64),
                        crate::framebuffer::Attachment::Texture { name, .. } => s.textures.get(*name).map(|t| t.samples as i64),
                        _ => None,
                    })
                })
                .unwrap_or(1)
        }
    };
    let v = match pname {
        gl::MAJOR_VERSION => int(MAJOR.into()),
        gl::MINOR_VERSION => int(MINOR.into()),
        gl::CONTEXT_PROFILE_MASK => int(gl::CONTEXT_COMPATIBILITY_PROFILE_BIT.into()),
        gl::CONTEXT_FLAGS => int(0),
        gl::NUM_EXTENSIONS => int(advertised().count() as i64),
        gl::NUM_SHADING_LANGUAGE_VERSIONS => int(1),
        gl::MAX_TEXTURE_SIZE | gl::MAX_RECTANGLE_TEXTURE_SIZE | gl::MAX_RENDERBUFFER_SIZE | gl::MAX_CUBE_MAP_TEXTURE_SIZE => {
            int(max_tex)
        }
        gl::MAX_3D_TEXTURE_SIZE => int(limits.max_texture_dimension_3d.into()),
        gl::MAX_ARRAY_TEXTURE_LAYERS => int(limits.max_texture_array_layers.into()),
        gl::MAX_VIEWPORT_DIMS => ints([max_tex, max_tex]),
        gl::MAX_TEXTURE_IMAGE_UNITS | gl::MAX_VERTEX_TEXTURE_IMAGE_UNITS | gl::MAX_GEOMETRY_TEXTURE_IMAGE_UNITS => int(units),
        gl::MAX_COMBINED_TEXTURE_IMAGE_UNITS => int((units * 3).min(96)),
        gl::MAX_TEXTURE_UNITS | gl::MAX_TEXTURE_COORDS => int(compat::TEXTURE_UNITS as i64),
        gl::MAX_VERTEX_ATTRIBS => int(limits.max_vertex_attributes.min(16).into()),
        gl::MAX_DRAW_BUFFERS | gl::MAX_COLOR_ATTACHMENTS => int(limits.max_color_attachments.min(8).into()),
        gl::MAX_DUAL_SOURCE_DRAW_BUFFERS => int(1),
        gl::MAX_SAMPLES | gl::MAX_COLOR_TEXTURE_SAMPLES | gl::MAX_DEPTH_TEXTURE_SAMPLES => int(4),
        gl::MAX_INTEGER_SAMPLES => int(1),
        gl::MAX_SAMPLE_MASK_WORDS => int(1),
        gl::MAX_UNIFORM_BUFFER_BINDINGS => int(crate::state::MAX_UNIFORM_BINDINGS as i64),
        gl::MAX_SHADER_STORAGE_BUFFER_BINDINGS => int(crate::state::MAX_STORAGE_BINDINGS as i64),
        gl::MAX_UNIFORM_BLOCK_SIZE => int(limits.max_uniform_buffer_binding_size as i64),
        gl::MAX_VERTEX_UNIFORM_BLOCKS | gl::MAX_FRAGMENT_UNIFORM_BLOCKS | gl::MAX_GEOMETRY_UNIFORM_BLOCKS => int(12),
        gl::MAX_COMBINED_UNIFORM_BLOCKS => int(36),
        gl::MAX_VERTEX_UNIFORM_COMPONENTS
        | gl::MAX_FRAGMENT_UNIFORM_COMPONENTS
        | gl::MAX_GEOMETRY_UNIFORM_COMPONENTS => int(4096),
        gl::MAX_VERTEX_UNIFORM_VECTORS | gl::MAX_FRAGMENT_UNIFORM_VECTORS => int(1024),
        gl::MAX_COMBINED_VERTEX_UNIFORM_COMPONENTS | gl::MAX_COMBINED_FRAGMENT_UNIFORM_COMPONENTS => {
            int(4096 + 12 * limits.max_uniform_buffer_binding_size as i64 / 4)
        }
        gl::MAX_VARYING_COMPONENTS | gl::MAX_VERTEX_OUTPUT_COMPONENTS | gl::MAX_FRAGMENT_INPUT_COMPONENTS => {
            int((limits.max_inter_stage_shader_variables as i64 * 4).min(128))
        }
        gl::MAX_VARYING_VECTORS => int((limits.max_inter_stage_shader_variables as i64).min(32)),
        gl::UNIFORM_BUFFER_OFFSET_ALIGNMENT | gl::TEXTURE_BUFFER_OFFSET_ALIGNMENT => {
            int(limits.min_uniform_buffer_offset_alignment.into())
        }
        gl::MAX_TEXTURE_BUFFER_SIZE => int(4096 * max_tex),
        gl::MAX_ELEMENTS_VERTICES | gl::MAX_ELEMENTS_INDICES => int(1 << 20),
        gl::MAX_ELEMENT_INDEX => int(u32::MAX.into()),
        gl::MAX_SERVER_WAIT_TIMEOUT => int(1_000_000_000),
        gl::MAX_PROGRAM_TEXEL_OFFSET => int(7),
        gl::MIN_PROGRAM_TEXEL_OFFSET => int(-8),
        gl::MAX_TEXTURE_LOD_BIAS => floats(&[16.0]),
        gl::MAX_TEXTURE_MAX_ANISOTROPY => floats(&[16.0]),
        gl::MAX_CLIP_DISTANCES => int(8),
        gl::MAX_TRANSFORM_FEEDBACK_INTERLEAVED_COMPONENTS => int(64),
        gl::MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS | gl::MAX_TRANSFORM_FEEDBACK_SEPARATE_COMPONENTS => int(4),
        gl::ALIASED_LINE_WIDTH_RANGE | gl::SMOOTH_LINE_WIDTH_RANGE | gl::ALIASED_POINT_SIZE_RANGE => floats(&[1.0, 1.0]),
        gl::POINT_SIZE_RANGE => floats(&[1.0, 64.0]),
        gl::SMOOTH_LINE_WIDTH_GRANULARITY | gl::POINT_SIZE_GRANULARITY => floats(&[1.0]),
        gl::SUBPIXEL_BITS => int(4),
        gl::NUM_COMPRESSED_TEXTURE_FORMATS | gl::NUM_PROGRAM_BINARY_FORMATS => int(0),
        gl::COMPRESSED_TEXTURE_FORMATS | gl::PROGRAM_BINARY_FORMATS => Some(Value {
            values: Vec::new(),
            normalized: false,
        }),
        gl::DOUBLEBUFFER => boolean(true),
        gl::STEREO => boolean(false),
        gl::SAMPLE_BUFFERS => boolean(draw_fbo_samples() > 1),
        gl::SAMPLES => int(draw_fbo_samples().max(1)),
        gl::RED_BITS | gl::GREEN_BITS | gl::BLUE_BITS | gl::ALPHA_BITS => int(8),
        gl::DEPTH_BITS => int(24),
        gl::STENCIL_BITS => int(8),
        gl::INDEX_BITS => int(0),
        gl::MIN_MAP_BUFFER_ALIGNMENT => int(64),
        gl::IMPLEMENTATION_COLOR_READ_FORMAT => int(gl::RGBA.into()),
        gl::IMPLEMENTATION_COLOR_READ_TYPE => int(gl::UNSIGNED_BYTE.into()),
        gl::TIMESTAMP => int(0),
        gl::MAX_LIGHTS => int(compat::MAX_LIGHTS as i64),
        gl::MAX_MODELVIEW_STACK_DEPTH => int(64),
        gl::MAX_PROJECTION_STACK_DEPTH | gl::MAX_TEXTURE_STACK_DEPTH => int(16),
        gl::MAX_ATTRIB_STACK_DEPTH | gl::MAX_CLIENT_ATTRIB_STACK_DEPTH => int(16),
        gl::MAX_LIST_NESTING => int(64),
        gl::MAX_NAME_STACK_DEPTH => int(64),
        gl::MAX_EVAL_ORDER => int(8),
        gl::RENDER_MODE => int(gl::RENDER.into()),

        // Current state.
        gl::VIEWPORT => ints(st.viewport.map(i64::from)),
        gl::SCISSOR_BOX => ints(st.scissor.map(i64::from)),
        gl::COLOR_CLEAR_VALUE => colors(&st.clear_color),
        gl::DEPTH_CLEAR_VALUE => colors(&[st.clear_depth]),
        gl::STENCIL_CLEAR_VALUE => int(st.clear_stencil.into()),
        gl::DEPTH_RANGE => colors(&st.depth_range),
        gl::DEPTH_FUNC => int(st.depth_func.into()),
        gl::DEPTH_WRITEMASK => boolean(st.depth_mask),
        gl::COLOR_WRITEMASK => ints(st.color_mask[0].map(i64::from)),
        gl::BLEND_COLOR => colors(&st.blend_color),
        gl::BLEND_SRC | gl::BLEND_SRC_RGB => int(st.blend[0].src_rgb.into()),
        gl::BLEND_DST | gl::BLEND_DST_RGB => int(st.blend[0].dst_rgb.into()),
        gl::BLEND_SRC_ALPHA => int(st.blend[0].src_alpha.into()),
        gl::BLEND_DST_ALPHA => int(st.blend[0].dst_alpha.into()),
        gl::BLEND_EQUATION_RGB => int(st.blend[0].eq_rgb.into()),
        gl::BLEND_EQUATION_ALPHA => int(st.blend[0].eq_alpha.into()),
        gl::CULL_FACE_MODE => int(st.cull_face.into()),
        gl::FRONT_FACE => int(st.front_face.into()),
        gl::POLYGON_MODE => ints([st.polygon_mode.into(), st.polygon_mode.into()]),
        gl::POLYGON_OFFSET_FACTOR => floats(&[st.polygon_offset_factor]),
        gl::POLYGON_OFFSET_UNITS => floats(&[st.polygon_offset_units]),
        gl::LINE_WIDTH => floats(&[st.line_width]),
        gl::POINT_SIZE => floats(&[st.point_size]),
        gl::LOGIC_OP_MODE => int(st.logic_op.into()),
        gl::STENCIL_FUNC => int(st.stencil_front.func.into()),
        gl::STENCIL_REF => int(st.stencil_front.reference.into()),
        gl::STENCIL_VALUE_MASK => int(st.stencil_front.value_mask.into()),
        gl::STENCIL_WRITEMASK => int(st.stencil_front.write_mask.into()),
        gl::STENCIL_FAIL => int(st.stencil_front.fail.into()),
        gl::STENCIL_PASS_DEPTH_FAIL => int(st.stencil_front.depth_fail.into()),
        gl::STENCIL_PASS_DEPTH_PASS => int(st.stencil_front.pass.into()),
        gl::STENCIL_BACK_FUNC => int(st.stencil_back.func.into()),
        gl::STENCIL_BACK_REF => int(st.stencil_back.reference.into()),
        gl::STENCIL_BACK_VALUE_MASK => int(st.stencil_back.value_mask.into()),
        gl::STENCIL_BACK_WRITEMASK => int(st.stencil_back.write_mask.into()),
        gl::STENCIL_BACK_FAIL => int(st.stencil_back.fail.into()),
        gl::STENCIL_BACK_PASS_DEPTH_FAIL => int(st.stencil_back.depth_fail.into()),
        gl::STENCIL_BACK_PASS_DEPTH_PASS => int(st.stencil_back.pass.into()),
        gl::PRIMITIVE_RESTART_INDEX => int(st.restart_index.into()),
        gl::ACTIVE_TEXTURE => int(i64::from(gl::TEXTURE0) + unit as i64),
        gl::CLIENT_ACTIVE_TEXTURE => int(i64::from(gl::TEXTURE0) + c.compat.client_texture as i64),
        gl::TEXTURE_BINDING_1D => texture_binding(gl::TEXTURE_1D),
        gl::TEXTURE_BINDING_2D => texture_binding(gl::TEXTURE_2D),
        gl::TEXTURE_BINDING_3D => texture_binding(gl::TEXTURE_3D),
        gl::TEXTURE_BINDING_CUBE_MAP => texture_binding(gl::TEXTURE_CUBE_MAP),
        gl::TEXTURE_BINDING_1D_ARRAY => texture_binding(gl::TEXTURE_1D_ARRAY),
        gl::TEXTURE_BINDING_2D_ARRAY => texture_binding(gl::TEXTURE_2D_ARRAY),
        gl::TEXTURE_BINDING_RECTANGLE => texture_binding(gl::TEXTURE_RECTANGLE),
        gl::TEXTURE_BINDING_BUFFER => texture_binding(gl::TEXTURE_BUFFER),
        gl::TEXTURE_BINDING_CUBE_MAP_ARRAY => texture_binding(gl::TEXTURE_CUBE_MAP_ARRAY),
        gl::TEXTURE_BINDING_2D_MULTISAMPLE => texture_binding(gl::TEXTURE_2D_MULTISAMPLE),
        gl::SAMPLER_BINDING => int(st.samplers[unit].into()),
        gl::ARRAY_BUFFER_BINDING => int(st.array_buffer.into()),
        gl::ELEMENT_ARRAY_BUFFER_BINDING => int(c.vao().element_buffer.into()),
        gl::COPY_READ_BUFFER_BINDING => int(st.copy_read_buffer.into()),
        gl::COPY_WRITE_BUFFER_BINDING => int(st.copy_write_buffer.into()),
        gl::UNIFORM_BUFFER_BINDING => int(st.uniform_buffer.into()),
        gl::PIXEL_PACK_BUFFER_BINDING => int(st.pixel_pack_buffer.into()),
        gl::PIXEL_UNPACK_BUFFER_BINDING => int(st.pixel_unpack_buffer.into()),
        gl::CURRENT_PROGRAM => int(st.program.into()),
        gl::VERTEX_ARRAY_BINDING => int(st.vao.into()),
        gl::DRAW_FRAMEBUFFER_BINDING => int(st.draw_fbo.into()),
        gl::READ_FRAMEBUFFER_BINDING => int(st.read_fbo.into()),
        gl::RENDERBUFFER_BINDING => int(st.renderbuffer.into()),
        gl::DRAW_BUFFER => int(draw_buffer(c, 0).into()),
        _ if (gl::DRAW_BUFFER0..gl::DRAW_BUFFER0 + 8).contains(&pname) => int(draw_buffer(c, (pname - gl::DRAW_BUFFER0) as usize).into()),
        gl::READ_BUFFER => int(match st.read_fbo {
            0 => c.default_fb.read_buffer,
            n => c.fbos.get(n).map_or(gl::NONE, |f| f.read_buffer),
        }
        .into()),
        gl::UNPACK_ALIGNMENT => int(st.unpack.alignment.into()),
        gl::UNPACK_ROW_LENGTH => int(st.unpack.row_length.into()),
        gl::UNPACK_IMAGE_HEIGHT => int(st.unpack.image_height.into()),
        gl::UNPACK_SKIP_PIXELS => int(st.unpack.skip_pixels.into()),
        gl::UNPACK_SKIP_ROWS => int(st.unpack.skip_rows.into()),
        gl::UNPACK_SKIP_IMAGES => int(st.unpack.skip_images.into()),
        gl::UNPACK_SWAP_BYTES => boolean(st.unpack.swap_bytes),
        gl::PACK_ALIGNMENT => int(st.pack.alignment.into()),
        gl::PACK_ROW_LENGTH => int(st.pack.row_length.into()),
        gl::PACK_IMAGE_HEIGHT => int(st.pack.image_height.into()),
        gl::PACK_SKIP_PIXELS => int(st.pack.skip_pixels.into()),
        gl::PACK_SKIP_ROWS => int(st.pack.skip_rows.into()),
        gl::PACK_SKIP_IMAGES => int(st.pack.skip_images.into()),
        gl::MATRIX_MODE => int(f.matrix_mode.into()),
        gl::CURRENT_COLOR => colors(&f.color),
        gl::CURRENT_NORMAL => colors(&f.normal),
        gl::CURRENT_TEXTURE_COORDS => floats(&f.texcoord[unit.min(compat::TEXTURE_UNITS - 1)]),
        gl::FOG_MODE => int(f.fog.mode.into()),
        gl::FOG_DENSITY => floats(&[f.fog.density]),
        gl::FOG_START => floats(&[f.fog.start]),
        gl::FOG_END => floats(&[f.fog.end]),
        gl::FOG_COLOR => colors(&f.fog.color),
        gl::ALPHA_TEST_FUNC => int(f.alpha_func.into()),
        gl::ALPHA_TEST_REF => colors(&[f.alpha_ref]),
        gl::SHADE_MODEL => int(f.shade_model.into()),
        gl::LIGHT_MODEL_AMBIENT => colors(&f.light_model_ambient),
        gl::LIST_BASE => int(c.compat.list_base.into()),
        gl::MODELVIEW_MATRIX
        | gl::PROJECTION_MATRIX
        | gl::TEXTURE_MATRIX
        | gl::TRANSPOSE_MODELVIEW_MATRIX
        | gl::TRANSPOSE_PROJECTION_MATRIX => compat::matrix(c, pname).and_then(|m| floats(&m.0)),
        gl::MODELVIEW_STACK_DEPTH | gl::PROJECTION_STACK_DEPTH | gl::TEXTURE_STACK_DEPTH => {
            compat::stack_depth(c, pname).and_then(|d| int(d as i64))
        }
        _ => None,
    };
    if v.is_some() {
        return v;
    }
    if let Some(cap) = crate::api::state::is_enabled_cap(c, pname) {
        return boolean(cap);
    }
    None
}

fn draw_buffer(c: &Context, index: usize) -> u32 {
    match c.state.draw_fbo {
        0 => {
            if index == 0 {
                c.default_fb.draw_buffer
            } else {
                gl::NONE
            }
        }
        n => c.fbos.get(n).map_or(gl::NONE, |f| f.draw_buffers.get(index).copied().unwrap_or(gl::NONE)),
    }
}

pub fn get_indexed(c: &mut Context, s: &Shared, pname: u32, index: u32) -> Option<Value> {
    match indexed(c, pname, index) {
        Some(v) => Some(v),
        None => {
            let v = get(c, s, pname);
            if v.is_none() || index != 0 {
                c.set_error(gl::INVALID_ENUM);
            }
            v.filter(|_| index == 0)
        }
    }
}

/// Current value of a generic vertex attribute.
pub fn attrib_value(v: AttribValue) -> [f64; 4] {
    match v {
        AttribValue::Float(v) => v.map(f64::from),
        AttribValue::Int(v) => v.map(f64::from),
        AttribValue::Uint(v) => v.map(f64::from),
    }
}
