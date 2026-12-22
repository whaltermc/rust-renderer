//! The exported OpenGL entry points.

#![allow(non_snake_case, clippy::missing_safety_doc)]

pub mod buffers;
pub mod compat;
pub mod draw;
pub mod dsa;
pub mod framebuffers;
pub mod shaders;
pub mod state;
pub mod textures;
pub mod vertex;

pub use buffers::*;
pub use compat::*;
pub use draw::*;
pub use dsa::*;
pub use framebuffers::*;
pub use shaders::*;
pub use state::*;
pub use textures::*;
pub use vertex::*;

use std::ffi::{c_char, c_void, CStr};

use crate::context::{self, Context, Shared};

/// Runs a call on the current context (ignored without one).
pub(crate) fn with(f: impl FnOnce(&mut Context, &mut Shared)) {
    context::with((), f)
}

/// A state change that display lists capture.
pub(crate) fn recordable(f: impl Fn(&mut Context, &mut Shared) + Clone + Send + Sync + 'static) {
    context::with((), |c, s| {
        if crate::compat::compiling(c) && crate::compat::record(c, f.clone()) {
            return;
        }
        f(c, s)
    })
}

/// Reads `N` values from a pointer argument (zeros if null).
pub(crate) unsafe fn read_array<T: Copy + Default, const N: usize>(p: *const T) -> [T; N] {
    let mut out = [T::default(); N];
    if !p.is_null() {
        for (i, v) in out.iter_mut().enumerate() {
            *v = p.add(i).read_unaligned();
        }
    }
    out
}

pub(crate) unsafe fn slice<'a, T>(p: *const T, n: usize) -> &'a [T] {
    if p.is_null() || n == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(p, n)
    }
}

pub(crate) unsafe fn write<T>(p: *mut T, v: T) {
    if !p.is_null() {
        p.write_unaligned(v);
    }
}

/// Writes a string into a caller buffer of `capacity` bytes, as GL info-log getters do.
pub(crate) unsafe fn write_string(s: &str, capacity: i32, length: *mut i32, out: *mut c_char) {
    let mut written = 0;
    if !out.is_null() && capacity > 0 {
        written = s.len().min(capacity as usize - 1);
        std::ptr::copy_nonoverlapping(s.as_ptr().cast::<c_char>(), out, written);
        out.add(written).write(0);
    }
    write(length, written as i32);
}

pub(crate) unsafe fn c_str<'a>(p: *const c_char) -> &'a str {
    if p.is_null() {
        ""
    } else {
        CStr::from_ptr(p).to_str().unwrap_or("")
    }
}

#[no_mangle]
pub unsafe extern "C" fn glXGetProcAddress(name: *const c_char) -> *const c_void {
    crate::get_proc_address(c_str(name)).unwrap_or(std::ptr::null())
}

#[no_mangle]
pub unsafe extern "C" fn glXGetProcAddressARB(name: *const c_char) -> *const c_void {
    glXGetProcAddress(name)
}

#[no_mangle]
pub unsafe extern "C" fn glGetProcAddress(name: *const c_char) -> *const c_void {
    glXGetProcAddress(name)
}

/// Some LWJGL / GLFW paths probe the WGL name even on other platforms.
#[no_mangle]
pub unsafe extern "C" fn wglGetProcAddress(name: *const c_char) -> *const c_void {
    glXGetProcAddress(name)
}
