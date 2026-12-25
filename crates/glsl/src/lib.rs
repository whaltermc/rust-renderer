//! Desktop GLSL (1.10 – 4.60, core and compatibility) to Vulkan SPIR-V for the wgpu renderer.
//!
//! glslang does the parsing and code generation (Vulkan "relaxed" rules gather loose
//! uniforms into one block). [`link`] then rewrites the SPIR-V into the shape WebGPU accepts
//! (separate textures and samplers, deterministic locations and bindings) and reflects the
//! OpenGL program interface from it.

pub mod link;
pub mod preprocess;
pub mod spirv;

pub use link::{
    link, BlockInfo, DefaultBlock, IoVar, LinkOptions, Linked, SamplerDim, SamplerInfo, Slot,
    StorageBlockInfo, Uniform,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    Vertex = 0,
    TessControl = 1,
    TessEval = 2,
    Geometry = 3,
    Fragment = 4,
    Compute = 5,
}

mod ffi {
    use std::os::raw::{c_char, c_int, c_void};
    extern "C" {
        pub fn rr_glsl_check(stage: c_int, source: *const c_char, log: *mut c_char, cap: c_int) -> c_int;
        pub fn rr_glsl_link(stages: *const c_int, sources: *const *const c_char, count: c_int) -> *mut c_void;
        pub fn rr_glsl_ok(r: *const c_void) -> c_int;
        pub fn rr_glsl_log(r: *const c_void) -> *const c_char;
        pub fn rr_glsl_info(r: *const c_void) -> *const c_char;
        pub fn rr_glsl_spirv(r: *const c_void, stage: c_int, words: *mut usize) -> *const u32;
        pub fn rr_glsl_free(r: *mut c_void);
    }
}

/// Compile one shader on its own, for `glCompileShader` status and info log.
pub fn check(stage: Stage, source: &str) -> (bool, String) {
    let prepared = preprocess::prepare(
        source,
        &preprocess::Options {
            stage,
            last_vertex_stage: false,
            texcoords: preprocess::scan(source).texcoords,
            frag_data: preprocess::scan(source).frag_data,
            alpha_test: false,
        },
    );
    let Ok(src) = std::ffi::CString::new(prepared.source.replace('\0', " ")) else {
        return (false, "shader source contains NUL".into());
    };
    let mut log = vec![0u8; 16 * 1024];
    let ok = unsafe {
        ffi::rr_glsl_check(
            stage as i32,
            src.as_ptr(),
            log.as_mut_ptr().cast(),
            log.len() as i32,
        )
    };
    let end = log.iter().position(|&b| b == 0).unwrap_or(0);
    (ok != 0, String::from_utf8_lossy(&log[..end]).into_owned())
}
