//! RustGL: desktop OpenGL (4.0 core plus the compatibility features Minecraft needs) and EGL,
//! implemented on top of wgpu. Built as `librust_gl.so` for the Zalith / FCL renderer plugin.

#![allow(clippy::missing_safety_doc, clippy::too_many_arguments)]

pub mod api;
pub mod consts;
pub mod egl;
pub mod generated;

pub mod blit;
pub mod buffer;
pub mod compat;
pub mod context;
pub mod device;
mod geom;
pub mod draw;
pub mod formats;
pub mod framebuffer;
pub mod get;
pub mod indices;
pub mod logger;
pub mod math;
pub mod objects;
pub mod pass;
pub mod program;
pub mod query;
pub mod state;
pub mod texture;
pub mod transfer;
pub mod vertex;

pub use consts as gl;

use std::os::raw::c_void;

/// Address of a GL or EGL entry point exported by this library.
pub fn get_proc_address(name: &str) -> Option<*const c_void> {
    if name.starts_with("egl") {
        return egl::proc_address(name);
    }
    generated::TABLE
        .binary_search_by(|(n, _)| n.cmp(&name))
        .ok()
        .map(|i| generated::TABLE[i].1 as *const c_void)
}
