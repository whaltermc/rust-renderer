//! Context state set by the `glEnable` / `glBlendFunc` / `glBind*` family.

use crate::consts as gl;

pub const MAX_TEXTURE_UNITS: usize = 96;
pub const TEXTURE_TARGETS: usize = 11;
pub const MAX_DRAW_BUFFERS: usize = 8;
pub const MAX_VERTEX_ATTRIBS: usize = 16;
pub const MAX_UNIFORM_BINDINGS: usize = 84;
pub const MAX_STORAGE_BINDINGS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Blend {
    pub src_rgb: u32,
    pub dst_rgb: u32,
    pub src_alpha: u32,
    pub dst_alpha: u32,
    pub eq_rgb: u32,
    pub eq_alpha: u32,
}

impl Default for Blend {
    fn default() -> Self {
        Self {
            src_rgb: gl::ONE,
            dst_rgb: gl::ZERO,
            src_alpha: gl::ONE,
            dst_alpha: gl::ZERO,
            eq_rgb: gl::FUNC_ADD,
            eq_alpha: gl::FUNC_ADD,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Stencil {
    pub func: u32,
    pub reference: i32,
    pub value_mask: u32,
    pub write_mask: u32,
    pub fail: u32,
    pub depth_fail: u32,
    pub pass: u32,
}

impl Default for Stencil {
    fn default() -> Self {
        Self {
            func: gl::ALWAYS,
            reference: 0,
            value_mask: !0,
            write_mask: !0,
            fail: gl::KEEP,
            depth_fail: gl::KEEP,
            pass: gl::KEEP,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PixelStore {
    pub alignment: i32,
    pub row_length: i32,
    pub image_height: i32,
    pub skip_pixels: i32,
    pub skip_rows: i32,
    pub skip_images: i32,
    pub swap_bytes: bool,
}

impl Default for PixelStore {
    fn default() -> Self {
        Self {
            alignment: 4,
            row_length: 0,
            image_height: 0,
            skip_pixels: 0,
            skip_rows: 0,
            skip_images: 0,
            swap_bytes: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct IndexedBinding {
    pub buffer: u32,
    pub offset: usize,
    /// 0 means the whole buffer (`glBindBufferBase`).
    pub size: usize,
}

#[derive(Clone, Copy, Debug)]
pub enum AttribValue {
    Float([f32; 4]),
    Int([i32; 4]),
    Uint([u32; 4]),
}

impl Default for AttribValue {
    fn default() -> Self {
        AttribValue::Float([0.0, 0.0, 0.0, 1.0])
    }
}

#[derive(Clone, Debug)]
pub struct Enables {
    pub cull_face: bool,
    pub depth_test: bool,
    pub stencil_test: bool,
    pub scissor_test: bool,
    pub polygon_offset_fill: bool,
    pub polygon_offset_line: bool,
    pub polygon_offset_point: bool,
    pub multisample: bool,
    pub sample_alpha_to_coverage: bool,
    pub sample_coverage: bool,
    pub sample_mask: bool,
    pub depth_clamp: bool,
    pub framebuffer_srgb: bool,
    pub primitive_restart: bool,
    pub primitive_restart_fixed: bool,
    pub program_point_size: bool,
    pub color_logic_op: bool,
    pub rasterizer_discard: bool,
    /// Everything else, only so `glIsEnabled` can answer.
    pub other: rustc_hash::FxHashSet<u32>,
}

impl Default for Enables {
    fn default() -> Self {
        Self {
            cull_face: false,
            depth_test: false,
            stencil_test: false,
            scissor_test: false,
            polygon_offset_fill: false,
            polygon_offset_line: false,
            polygon_offset_point: false,
            multisample: true,
            sample_alpha_to_coverage: false,
            sample_coverage: false,
            sample_mask: false,
            depth_clamp: false,
            framebuffer_srgb: false,
            primitive_restart: false,
            primitive_restart_fixed: false,
            program_point_size: false,
            color_logic_op: false,
            rasterizer_discard: false,
            other: Default::default(),
        }
    }
}

#[derive(Clone)]
pub struct State {
    pub enables: Enables,
    /// Bit `i` enables blending on draw buffer `i`.
    pub blend_enabled: u8,
    pub blend: [Blend; MAX_DRAW_BUFFERS],
    pub blend_color: [f32; 4],
    pub color_mask: [[bool; 4]; MAX_DRAW_BUFFERS],
    pub depth_func: u32,
    pub depth_mask: bool,
    pub depth_range: [f32; 2],
    pub stencil_front: Stencil,
    pub stencil_back: Stencil,
    pub cull_face: u32,
    pub front_face: u32,
    pub polygon_mode: u32,
    pub polygon_offset_factor: f32,
    pub polygon_offset_units: f32,
    pub line_width: f32,
    pub point_size: f32,
    pub logic_op: u32,
    pub sample_mask_value: u32,
    pub viewport: [i32; 4],
    pub scissor: [i32; 4],
    pub clear_color: [f32; 4],
    pub clear_depth: f32,
    pub clear_stencil: i32,
    pub unpack: PixelStore,
    pub pack: PixelStore,
    pub restart_index: u32,

    pub active_texture: usize,
    pub textures: Box<[[u32; TEXTURE_TARGETS]; MAX_TEXTURE_UNITS]>,
    pub samplers: Box<[u32; MAX_TEXTURE_UNITS]>,

    pub array_buffer: u32,
    pub copy_read_buffer: u32,
    pub copy_write_buffer: u32,
    pub pixel_pack_buffer: u32,
    pub pixel_unpack_buffer: u32,
    pub uniform_buffer: u32,
    pub texture_buffer: u32,
    /// Bindings for targets with no behaviour here (transform feedback, indirect, ...).
    pub other_buffers: rustc_hash::FxHashMap<u32, u32>,
    pub uniform_bindings: Box<[IndexedBinding; MAX_UNIFORM_BINDINGS]>,
    pub storage_bindings: [IndexedBinding; MAX_STORAGE_BINDINGS],
    pub atomic_bindings: [IndexedBinding; 8],

    pub program: u32,
    pub vao: u32,
    pub draw_fbo: u32,
    pub read_fbo: u32,
    pub renderbuffer: u32,
    pub attribs: [AttribValue; MAX_VERTEX_ATTRIBS],
    pub active_queries: rustc_hash::FxHashMap<u32, u32>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            enables: Enables::default(),
            blend_enabled: 0,
            blend: [Blend::default(); MAX_DRAW_BUFFERS],
            blend_color: [0.0; 4],
            color_mask: [[true; 4]; MAX_DRAW_BUFFERS],
            depth_func: gl::LESS,
            depth_mask: true,
            depth_range: [0.0, 1.0],
            stencil_front: Stencil::default(),
            stencil_back: Stencil::default(),
            cull_face: gl::BACK,
            front_face: gl::CCW,
            polygon_mode: gl::FILL,
            polygon_offset_factor: 0.0,
            polygon_offset_units: 0.0,
            line_width: 1.0,
            point_size: 1.0,
            logic_op: gl::COPY,
            sample_mask_value: !0,
            viewport: [0; 4],
            scissor: [0; 4],
            clear_color: [0.0; 4],
            clear_depth: 1.0,
            clear_stencil: 0,
            unpack: PixelStore::default(),
            pack: PixelStore::default(),
            restart_index: 0,
            active_texture: 0,
            textures: Box::new([[0; TEXTURE_TARGETS]; MAX_TEXTURE_UNITS]),
            samplers: Box::new([0; MAX_TEXTURE_UNITS]),
            array_buffer: 0,
            copy_read_buffer: 0,
            copy_write_buffer: 0,
            pixel_pack_buffer: 0,
            pixel_unpack_buffer: 0,
            uniform_buffer: 0,
            texture_buffer: 0,
            other_buffers: Default::default(),
            uniform_bindings: Box::new([IndexedBinding::default(); MAX_UNIFORM_BINDINGS]),
            storage_bindings: [IndexedBinding::default(); MAX_STORAGE_BINDINGS],
            atomic_bindings: [IndexedBinding::default(); 8],
            program: 0,
            vao: 0,
            draw_fbo: 0,
            read_fbo: 0,
            renderbuffer: 0,
            attribs: [AttribValue::default(); MAX_VERTEX_ATTRIBS],
            active_queries: Default::default(),
        }
    }
}
