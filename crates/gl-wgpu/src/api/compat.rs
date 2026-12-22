//! Fixed function, immediate mode, client arrays, display lists and attribute stacks.

use std::ffi::c_void;

use super::{read_array, recordable, with, write};
use crate::compat::{self, TEXTURE_UNITS};
use crate::consts as gl;
use crate::context::{self, Context};
use crate::math::Mat4;

/// Current-value calls are recorded outside glBegin/glEnd and baked into vertices inside.
fn current(f: impl Fn(&mut Context) + Clone + Send + Sync + 'static) {
    with(|c, _| {
        if !compat::in_begin(c) && compat::compiling(c) {
            let recorded = f.clone();
            if compat::record(c, move |c, _| recorded(c)) {
                return;
            }
        }
        f(c)
    });
}

// ---- matrices ---------------------------------------------------------------------------------

fn matrix(f: impl Fn(&mut Context) + Clone + Send + Sync + 'static) {
    recordable(move |c, _| f(c));
}

#[no_mangle]
pub extern "C" fn glMatrixMode(mode: u32) {
    matrix(move |c| match mode {
        gl::MODELVIEW | gl::PROJECTION | gl::TEXTURE => c.compat.fixed.matrix_mode = mode,
        _ => c.set_error(gl::INVALID_ENUM),
    });
}

#[no_mangle]
pub extern "C" fn glLoadIdentity() {
    matrix(|c| compat::load_matrix(c, Mat4::IDENTITY));
}

#[no_mangle]
pub extern "C" fn glPushMatrix() {
    matrix(compat::push_matrix);
}

#[no_mangle]
pub extern "C" fn glPopMatrix() {
    matrix(compat::pop_matrix);
}

fn load(m: Mat4) {
    matrix(move |c| compat::load_matrix(c, m));
}

fn mult(m: Mat4) {
    matrix(move |c| compat::mult_matrix(c, m));
}

unsafe fn matrix_f(p: *const f32) -> Mat4 {
    Mat4(read_array::<f32, 16>(p))
}

unsafe fn matrix_d(p: *const f64) -> Mat4 {
    Mat4(read_array::<f64, 16>(p).map(|v| v as f32))
}

#[no_mangle]
pub unsafe extern "C" fn glLoadMatrixf(m: *const f32) {
    load(matrix_f(m));
}

#[no_mangle]
pub unsafe extern "C" fn glLoadMatrixd(m: *const f64) {
    load(matrix_d(m));
}

#[no_mangle]
pub unsafe extern "C" fn glMultMatrixf(m: *const f32) {
    mult(matrix_f(m));
}

#[no_mangle]
pub unsafe extern "C" fn glMultMatrixd(m: *const f64) {
    mult(matrix_d(m));
}

#[no_mangle]
pub unsafe extern "C" fn glLoadTransposeMatrixf(m: *const f32) {
    load(matrix_f(m).transpose());
}

#[no_mangle]
pub unsafe extern "C" fn glLoadTransposeMatrixd(m: *const f64) {
    load(matrix_d(m).transpose());
}

#[no_mangle]
pub unsafe extern "C" fn glMultTransposeMatrixf(m: *const f32) {
    mult(matrix_f(m).transpose());
}

#[no_mangle]
pub unsafe extern "C" fn glMultTransposeMatrixd(m: *const f64) {
    mult(matrix_d(m).transpose());
}

#[no_mangle]
pub extern "C" fn glTranslatef(x: f32, y: f32, z: f32) {
    mult(Mat4::translation(x, y, z));
}

#[no_mangle]
pub extern "C" fn glTranslated(x: f64, y: f64, z: f64) {
    mult(Mat4::translation(x as f32, y as f32, z as f32));
}

#[no_mangle]
pub extern "C" fn glScalef(x: f32, y: f32, z: f32) {
    mult(Mat4::scaling(x, y, z));
}

#[no_mangle]
pub extern "C" fn glScaled(x: f64, y: f64, z: f64) {
    mult(Mat4::scaling(x as f32, y as f32, z as f32));
}

#[no_mangle]
pub extern "C" fn glRotatef(angle: f32, x: f32, y: f32, z: f32) {
    mult(Mat4::rotation(angle, x, y, z));
}

#[no_mangle]
pub extern "C" fn glRotated(angle: f64, x: f64, y: f64, z: f64) {
    mult(Mat4::rotation(angle as f32, x as f32, y as f32, z as f32));
}

#[no_mangle]
pub extern "C" fn glOrtho(left: f64, right: f64, bottom: f64, top: f64, near: f64, far: f64) {
    with(|c, _| {
        if left == right || bottom == top || near == far {
            c.set_error(gl::INVALID_VALUE);
        }
    });
    if left != right && bottom != top && near != far {
        mult(Mat4::ortho(left, right, bottom, top, near, far));
    }
}

#[no_mangle]
pub extern "C" fn glFrustum(left: f64, right: f64, bottom: f64, top: f64, near: f64, far: f64) {
    if near <= 0.0 || far <= 0.0 || left == right || bottom == top || near == far {
        return with(|c, _| c.set_error(gl::INVALID_VALUE));
    }
    mult(Mat4::frustum(left, right, bottom, top, near, far));
}

// ---- immediate mode ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn glBegin(mode: u32) {
    with(|c, _| compat::begin(c, mode));
}

#[no_mangle]
pub extern "C" fn glEnd() {
    with(compat::end);
}

fn emit(v: &[f32]) {
    let mut position = [0.0, 0.0, 0.0, 1.0];
    position[..v.len()].copy_from_slice(v);
    with(|c, _| compat::vertex(c, position));
}

fn color(v: &[f32]) {
    let mut value = [0.0, 0.0, 0.0, 1.0];
    value[..v.len()].copy_from_slice(v);
    current(move |c| compat::set_color(c, value));
}

fn secondary(v: [f32; 3]) {
    current(move |c| c.compat.fixed.secondary = [v[0], v[1], v[2], 1.0]);
}

fn normal(v: [f32; 3]) {
    current(move |c| compat::set_normal(c, v));
}

fn texcoord(unit: usize, v: &[f32]) {
    let mut value = [0.0, 0.0, 0.0, 1.0];
    value[..v.len()].copy_from_slice(v);
    current(move |c| compat::set_texcoord(c, unit, value));
}

fn multi_texcoord(target: u32, v: &[f32]) {
    let unit = target.wrapping_sub(gl::TEXTURE0) as usize;
    if unit < TEXTURE_UNITS {
        texcoord(unit, v);
    }
}

fn fog_coord(v: f32) {
    current(move |c| c.compat.fixed.fog_coord = v);
}

// Integer to float conversions for colors and normals.
fn cub(v: u8) -> f32 {
    v as f32 / 255.0
}
fn cb(v: i8) -> f32 {
    (2.0 * v as f32 + 1.0) / 255.0
}
fn cus(v: u16) -> f32 {
    v as f32 / 65535.0
}
fn cs(v: i16) -> f32 {
    (2.0 * v as f32 + 1.0) / 65535.0
}
fn cui(v: u32) -> f32 {
    (v as f64 / u32::MAX as f64) as f32
}
fn ci(v: i32) -> f32 {
    ((2.0 * v as f64 + 1.0) / u32::MAX as f64) as f32
}
fn cf(v: f32) -> f32 {
    v
}
fn cd(v: f64) -> f32 {
    v as f32
}

macro_rules! scalar {
    ($name:ident, $target:ident, $ty:ty, $convert:path, $($a:ident),+) => {
        #[no_mangle]
        pub extern "C" fn $name($($a: $ty),+) {
            $target(&[$($convert($a)),+]);
        }
    };
}

macro_rules! vector {
    ($name:ident, $target:ident, $ty:ty, $n:literal, $convert:expr) => {
        #[no_mangle]
        pub unsafe extern "C" fn $name(v: *const $ty) {
            $target(&read_array::<$ty, $n>(v).map($convert));
        }
    };
}

macro_rules! triple {
    ($name:ident, $target:ident, $ty:ty, $convert:path) => {
        #[no_mangle]
        pub extern "C" fn $name(x: $ty, y: $ty, z: $ty) {
            $target([$convert(x), $convert(y), $convert(z)]);
        }
    };
}

macro_rules! triple_vector {
    ($name:ident, $target:ident, $ty:ty, $convert:path) => {
        #[no_mangle]
        pub unsafe extern "C" fn $name(v: *const $ty) {
            $target(read_array::<$ty, 3>(v).map($convert));
        }
    };
}

fn d(v: f64) -> f32 {
    v as f32
}
fn i(v: i32) -> f32 {
    v as f32
}
fn s(v: i16) -> f32 {
    v as f32
}

scalar!(glVertex2f, emit, f32, cf, x, y);
scalar!(glVertex3f, emit, f32, cf, x, y, z);
scalar!(glVertex4f, emit, f32, cf, x, y, z, w);
scalar!(glVertex2d, emit, f64, d, x, y);
scalar!(glVertex3d, emit, f64, d, x, y, z);
scalar!(glVertex4d, emit, f64, d, x, y, z, w);
scalar!(glVertex2i, emit, i32, i, x, y);
scalar!(glVertex3i, emit, i32, i, x, y, z);
scalar!(glVertex4i, emit, i32, i, x, y, z, w);
scalar!(glVertex2s, emit, i16, s, x, y);
scalar!(glVertex3s, emit, i16, s, x, y, z);
scalar!(glVertex4s, emit, i16, s, x, y, z, w);
vector!(glVertex2fv, emit, f32, 2, cf);
vector!(glVertex3fv, emit, f32, 3, cf);
vector!(glVertex4fv, emit, f32, 4, cf);
vector!(glVertex2dv, emit, f64, 2, d);
vector!(glVertex3dv, emit, f64, 3, d);
vector!(glVertex4dv, emit, f64, 4, d);
vector!(glVertex2iv, emit, i32, 2, i);
vector!(glVertex3iv, emit, i32, 3, i);
vector!(glVertex4iv, emit, i32, 4, i);
vector!(glVertex2sv, emit, i16, 2, s);
vector!(glVertex3sv, emit, i16, 3, s);
vector!(glVertex4sv, emit, i16, 4, s);

scalar!(glColor3f, color, f32, cf, r, g, b);
scalar!(glColor4f, color, f32, cf, r, g, b, a);
scalar!(glColor3d, color, f64, cd, r, g, b);
scalar!(glColor4d, color, f64, cd, r, g, b, a);
scalar!(glColor3ub, color, u8, cub, r, g, b);
scalar!(glColor4ub, color, u8, cub, r, g, b, a);
scalar!(glColor3b, color, i8, cb, r, g, b);
scalar!(glColor4b, color, i8, cb, r, g, b, a);
scalar!(glColor3us, color, u16, cus, r, g, b);
scalar!(glColor4us, color, u16, cus, r, g, b, a);
scalar!(glColor3s, color, i16, cs, r, g, b);
scalar!(glColor4s, color, i16, cs, r, g, b, a);
scalar!(glColor3ui, color, u32, cui, r, g, b);
scalar!(glColor4ui, color, u32, cui, r, g, b, a);
scalar!(glColor3i, color, i32, ci, r, g, b);
scalar!(glColor4i, color, i32, ci, r, g, b, a);
vector!(glColor3fv, color, f32, 3, cf);
vector!(glColor4fv, color, f32, 4, cf);
vector!(glColor3dv, color, f64, 3, cd);
vector!(glColor4dv, color, f64, 4, cd);
vector!(glColor3ubv, color, u8, 3, cub);
vector!(glColor4ubv, color, u8, 4, cub);
vector!(glColor3bv, color, i8, 3, cb);
vector!(glColor4bv, color, i8, 4, cb);
vector!(glColor3usv, color, u16, 3, cus);
vector!(glColor4usv, color, u16, 4, cus);
vector!(glColor3sv, color, i16, 3, cs);
vector!(glColor4sv, color, i16, 4, cs);
vector!(glColor3uiv, color, u32, 3, cui);
vector!(glColor4uiv, color, u32, 4, cui);
vector!(glColor3iv, color, i32, 3, ci);
vector!(glColor4iv, color, i32, 4, ci);

triple!(glSecondaryColor3f, secondary, f32, cf);
triple!(glSecondaryColor3d, secondary, f64, cd);
triple!(glSecondaryColor3ub, secondary, u8, cub);
triple!(glSecondaryColor3b, secondary, i8, cb);
triple!(glSecondaryColor3us, secondary, u16, cus);
triple!(glSecondaryColor3s, secondary, i16, cs);
triple!(glSecondaryColor3ui, secondary, u32, cui);
triple!(glSecondaryColor3i, secondary, i32, ci);
triple_vector!(glSecondaryColor3fv, secondary, f32, cf);
triple_vector!(glSecondaryColor3dv, secondary, f64, cd);
triple_vector!(glSecondaryColor3ubv, secondary, u8, cub);
triple_vector!(glSecondaryColor3bv, secondary, i8, cb);
triple_vector!(glSecondaryColor3usv, secondary, u16, cus);
triple_vector!(glSecondaryColor3sv, secondary, i16, cs);
triple_vector!(glSecondaryColor3uiv, secondary, u32, cui);
triple_vector!(glSecondaryColor3iv, secondary, i32, ci);

triple!(glNormal3f, normal, f32, cf);
triple!(glNormal3d, normal, f64, cd);
triple!(glNormal3b, normal, i8, cb);
triple!(glNormal3s, normal, i16, cs);
triple!(glNormal3i, normal, i32, ci);
triple_vector!(glNormal3fv, normal, f32, cf);
triple_vector!(glNormal3dv, normal, f64, cd);
triple_vector!(glNormal3bv, normal, i8, cb);
triple_vector!(glNormal3sv, normal, i16, cs);
triple_vector!(glNormal3iv, normal, i32, ci);

fn texcoord0(v: &[f32]) {
    texcoord(0, v);
}

scalar!(glTexCoord1f, texcoord0, f32, cf, s);
scalar!(glTexCoord2f, texcoord0, f32, cf, s, t);
scalar!(glTexCoord3f, texcoord0, f32, cf, s, t, r);
scalar!(glTexCoord4f, texcoord0, f32, cf, s, t, r, q);
scalar!(glTexCoord1d, texcoord0, f64, d, s);
scalar!(glTexCoord2d, texcoord0, f64, d, s, t);
scalar!(glTexCoord3d, texcoord0, f64, d, s, t, r);
scalar!(glTexCoord4d, texcoord0, f64, d, s, t, r, q);
scalar!(glTexCoord1i, texcoord0, i32, i, s);
scalar!(glTexCoord2i, texcoord0, i32, i, s, t);
scalar!(glTexCoord3i, texcoord0, i32, i, s, t, r);
scalar!(glTexCoord4i, texcoord0, i32, i, s, t, r, q);
scalar!(glTexCoord1s, texcoord0, i16, s, x);
scalar!(glTexCoord2s, texcoord0, i16, s, x, y);
scalar!(glTexCoord3s, texcoord0, i16, s, x, y, z);
scalar!(glTexCoord4s, texcoord0, i16, s, x, y, z, w);
vector!(glTexCoord1fv, texcoord0, f32, 1, cf);
vector!(glTexCoord2fv, texcoord0, f32, 2, cf);
vector!(glTexCoord3fv, texcoord0, f32, 3, cf);
vector!(glTexCoord4fv, texcoord0, f32, 4, cf);
vector!(glTexCoord1dv, texcoord0, f64, 1, d);
vector!(glTexCoord2dv, texcoord0, f64, 2, d);
vector!(glTexCoord3dv, texcoord0, f64, 3, d);
vector!(glTexCoord4dv, texcoord0, f64, 4, d);
vector!(glTexCoord1iv, texcoord0, i32, 1, i);
vector!(glTexCoord2iv, texcoord0, i32, 2, i);
vector!(glTexCoord3iv, texcoord0, i32, 3, i);
vector!(glTexCoord4iv, texcoord0, i32, 4, i);
vector!(glTexCoord1sv, texcoord0, i16, 1, s);
vector!(glTexCoord2sv, texcoord0, i16, 2, s);
vector!(glTexCoord3sv, texcoord0, i16, 3, s);
vector!(glTexCoord4sv, texcoord0, i16, 4, s);

macro_rules! multi {
    ($name:ident, $ty:ty, $convert:path, $($a:ident),+) => {
        #[no_mangle]
        pub extern "C" fn $name(target: u32, $($a: $ty),+) {
            multi_texcoord(target, &[$($convert($a)),+]);
        }
    };
}

macro_rules! multi_vector {
    ($name:ident, $ty:ty, $n:literal, $convert:path) => {
        #[no_mangle]
        pub unsafe extern "C" fn $name(target: u32, v: *const $ty) {
            multi_texcoord(target, &read_array::<$ty, $n>(v).map($convert));
        }
    };
}

multi!(glMultiTexCoord1f, f32, cf, x);
multi!(glMultiTexCoord2f, f32, cf, x, y);
multi!(glMultiTexCoord3f, f32, cf, x, y, z);
multi!(glMultiTexCoord4f, f32, cf, x, y, z, w);
multi!(glMultiTexCoord1d, f64, d, x);
multi!(glMultiTexCoord2d, f64, d, x, y);
multi!(glMultiTexCoord3d, f64, d, x, y, z);
multi!(glMultiTexCoord4d, f64, d, x, y, z, w);
multi!(glMultiTexCoord1i, i32, i, x);
multi!(glMultiTexCoord2i, i32, i, x, y);
multi!(glMultiTexCoord3i, i32, i, x, y, z);
multi!(glMultiTexCoord4i, i32, i, x, y, z, w);
multi!(glMultiTexCoord1s, i16, s, x);
multi!(glMultiTexCoord2s, i16, s, x, y);
multi!(glMultiTexCoord3s, i16, s, x, y, z);
multi!(glMultiTexCoord4s, i16, s, x, y, z, w);
multi_vector!(glMultiTexCoord1fv, f32, 1, cf);
multi_vector!(glMultiTexCoord2fv, f32, 2, cf);
multi_vector!(glMultiTexCoord3fv, f32, 3, cf);
multi_vector!(glMultiTexCoord4fv, f32, 4, cf);
multi_vector!(glMultiTexCoord1dv, f64, 1, d);
multi_vector!(glMultiTexCoord2dv, f64, 2, d);
multi_vector!(glMultiTexCoord3dv, f64, 3, d);
multi_vector!(glMultiTexCoord4dv, f64, 4, d);
multi_vector!(glMultiTexCoord1iv, i32, 1, i);
multi_vector!(glMultiTexCoord2iv, i32, 2, i);
multi_vector!(glMultiTexCoord3iv, i32, 3, i);
multi_vector!(glMultiTexCoord4iv, i32, 4, i);
multi_vector!(glMultiTexCoord1sv, i16, 1, s);
multi_vector!(glMultiTexCoord2sv, i16, 2, s);
multi_vector!(glMultiTexCoord3sv, i16, 3, s);
multi_vector!(glMultiTexCoord4sv, i16, 4, s);

#[no_mangle]
pub extern "C" fn glFogCoordf(coord: f32) {
    fog_coord(coord);
}

#[no_mangle]
pub extern "C" fn glFogCoordd(coord: f64) {
    fog_coord(coord as f32);
}

#[no_mangle]
pub unsafe extern "C" fn glFogCoordfv(coord: *const f32) {
    let [v] = read_array::<f32, 1>(coord);
    fog_coord(v);
}

#[no_mangle]
pub unsafe extern "C" fn glFogCoorddv(coord: *const f64) {
    let [v] = read_array::<f64, 1>(coord);
    fog_coord(v as f32);
}

fn rect([x1, y1, x2, y2]: [f32; 4]) {
    glBegin(gl::POLYGON);
    for (x, y) in [(x1, y1), (x2, y1), (x2, y2), (x1, y2)] {
        emit(&[x, y]);
    }
    glEnd();
}

#[no_mangle]
pub extern "C" fn glRectf(x1: f32, y1: f32, x2: f32, y2: f32) {
    rect([x1, y1, x2, y2]);
}

#[no_mangle]
pub extern "C" fn glRectd(x1: f64, y1: f64, x2: f64, y2: f64) {
    rect([x1, y1, x2, y2].map(|v| v as f32));
}

#[no_mangle]
pub extern "C" fn glRecti(x1: i32, y1: i32, x2: i32, y2: i32) {
    rect([x1, y1, x2, y2].map(|v| v as f32));
}

#[no_mangle]
pub extern "C" fn glRects(x1: i16, y1: i16, x2: i16, y2: i16) {
    rect([x1, y1, x2, y2].map(|v| v as f32));
}

// ---- client arrays ----------------------------------------------------------------------------

fn client_state(array: u32, on: bool) {
    with(|c, _| match compat::client_array(c, array) {
        Some(index) => c.vao_mut().set_enabled(index, on),
        None if matches!(array, gl::INDEX_ARRAY | gl::EDGE_FLAG_ARRAY) => {}
        None => c.set_error(gl::INVALID_ENUM),
    });
}

#[no_mangle]
pub extern "C" fn glEnableClientState(array: u32) {
    client_state(array, true);
}

#[no_mangle]
pub extern "C" fn glDisableClientState(array: u32) {
    client_state(array, false);
}

#[no_mangle]
pub extern "C" fn glClientActiveTexture(texture: u32) {
    with(|c, _| {
        let unit = texture.wrapping_sub(gl::TEXTURE0) as usize;
        if unit >= TEXTURE_UNITS {
            return c.set_error(gl::INVALID_ENUM);
        }
        c.compat.client_texture = unit;
    });
}

fn client_pointer(array: u32, size: i32, ty: u32, normalized: bool, stride: i32, pointer: *const c_void) {
    with(|c, _| {
        let Some(index) = compat::client_array(c, array) else {
            return;
        };
        if stride < 0 {
            return c.set_error(gl::INVALID_VALUE);
        }
        // Bytes and packed colors and normals are normalized, other types are not.
        let normalized = normalized && !matches!(ty, gl::FLOAT | gl::DOUBLE | gl::HALF_FLOAT);
        let buffer = c.state.array_buffer;
        if !c.vao_mut().set_pointer(index, size, ty, normalized, false, stride, pointer as usize, buffer) {
            c.set_error(gl::INVALID_VALUE);
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glVertexPointer(size: i32, ty: u32, stride: i32, pointer: *const c_void) {
    client_pointer(gl::VERTEX_ARRAY, size, ty, false, stride, pointer);
}

#[no_mangle]
pub unsafe extern "C" fn glColorPointer(size: i32, ty: u32, stride: i32, pointer: *const c_void) {
    client_pointer(gl::COLOR_ARRAY, size, ty, true, stride, pointer);
}

#[no_mangle]
pub unsafe extern "C" fn glSecondaryColorPointer(size: i32, ty: u32, stride: i32, pointer: *const c_void) {
    client_pointer(gl::SECONDARY_COLOR_ARRAY, size, ty, true, stride, pointer);
}

#[no_mangle]
pub unsafe extern "C" fn glNormalPointer(ty: u32, stride: i32, pointer: *const c_void) {
    client_pointer(gl::NORMAL_ARRAY, 3, ty, true, stride, pointer);
}

#[no_mangle]
pub unsafe extern "C" fn glTexCoordPointer(size: i32, ty: u32, stride: i32, pointer: *const c_void) {
    client_pointer(gl::TEXTURE_COORD_ARRAY, size, ty, false, stride, pointer);
}

#[no_mangle]
pub unsafe extern "C" fn glFogCoordPointer(ty: u32, stride: i32, pointer: *const c_void) {
    client_pointer(gl::FOG_COORD_ARRAY, 1, ty, false, stride, pointer);
}

#[no_mangle]
pub unsafe extern "C" fn glIndexPointer(_ty: u32, _stride: i32, _pointer: *const c_void) {}

#[no_mangle]
pub unsafe extern "C" fn glEdgeFlagPointer(_stride: i32, _pointer: *const c_void) {}

#[no_mangle]
pub extern "C" fn glArrayElement(index: i32) {
    with(|c, s| compat::array_element(c, s, index));
}

// ---- display lists ----------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn glGenLists(range: i32) -> u32 {
    context::with(0, |c, s| {
        if range < 0 {
            c.set_error(gl::INVALID_VALUE);
            return 0;
        }
        compat::gen_lists(s, range)
    })
}

#[no_mangle]
pub extern "C" fn glDeleteLists(list: u32, range: i32) {
    with(|_, s| compat::delete_lists(s, list, range));
}

#[no_mangle]
pub extern "C" fn glIsList(list: u32) -> u8 {
    context::with(0, |_, s| s.lists.contains_key(&list) as u8)
}

#[no_mangle]
pub extern "C" fn glNewList(list: u32, mode: u32) {
    with(|c, _| compat::new_list(c, list, mode));
}

#[no_mangle]
pub extern "C" fn glEndList() {
    with(compat::end_list);
}

#[no_mangle]
pub extern "C" fn glCallList(list: u32) {
    recordable(move |c, s| compat::call_list(c, s, list));
}

#[no_mangle]
pub unsafe extern "C" fn glCallLists(n: i32, ty: u32, lists: *const c_void) {
    let offsets = compat::list_offsets(n, ty, lists.cast());
    recordable(move |c, s| {
        let base = c.compat.list_base;
        for &offset in &offsets {
            compat::call_list(c, s, base.wrapping_add(offset));
        }
    });
}

#[no_mangle]
pub extern "C" fn glListBase(base: u32) {
    recordable(move |c, _| c.compat.list_base = base);
}

// ---- lighting ---------------------------------------------------------------------------------

fn light_parameter(light: u32, pname: u32, v: [f32; 4]) {
    recordable(move |c, _| {
        let i = light.wrapping_sub(gl::LIGHT0) as usize;
        if i >= compat::MAX_LIGHTS {
            return c.set_error(gl::INVALID_ENUM);
        }
        let mv = c.compat.modelview.last().copied().unwrap_or_default();
        let l = &mut c.compat.fixed.lights[i];
        match pname {
            gl::AMBIENT => l.ambient = v,
            gl::DIFFUSE => l.diffuse = v,
            gl::SPECULAR => l.specular = v,
            gl::POSITION => l.position = mv.transform(v),
            gl::SPOT_DIRECTION => {
                let d = mv.transform([v[0], v[1], v[2], 0.0]);
                l.spot_direction = [d[0], d[1], d[2]];
            }
            gl::SPOT_EXPONENT => l.spot_exponent = v[0],
            gl::SPOT_CUTOFF => l.spot_cutoff = v[0],
            gl::CONSTANT_ATTENUATION => l.attenuation[0] = v[0],
            gl::LINEAR_ATTENUATION => l.attenuation[1] = v[0],
            gl::QUADRATIC_ATTENUATION => l.attenuation[2] = v[0],
            _ => c.set_error(gl::INVALID_ENUM),
        }
    });
}

/// Number of values a light, material or fog parameter takes.
fn parameter_length(pname: u32) -> usize {
    match pname {
        gl::AMBIENT
        | gl::DIFFUSE
        | gl::SPECULAR
        | gl::EMISSION
        | gl::AMBIENT_AND_DIFFUSE
        | gl::POSITION
        | gl::LIGHT_MODEL_AMBIENT
        | gl::FOG_COLOR
        | gl::TEXTURE_ENV_COLOR
        | gl::OBJECT_PLANE
        | gl::EYE_PLANE => 4,
        gl::SPOT_DIRECTION | gl::COLOR_INDEXES => 3,
        _ => 1,
    }
}

fn is_color(pname: u32) -> bool {
    matches!(
        pname,
        gl::AMBIENT | gl::DIFFUSE | gl::SPECULAR | gl::EMISSION | gl::AMBIENT_AND_DIFFUSE | gl::LIGHT_MODEL_AMBIENT | gl::FOG_COLOR | gl::TEXTURE_ENV_COLOR
    )
}

unsafe fn float_params(pname: u32, p: *const f32) -> [f32; 4] {
    let mut v = [0.0; 4];
    if !p.is_null() {
        for (i, x) in v.iter_mut().enumerate().take(parameter_length(pname)) {
            *x = p.add(i).read_unaligned();
        }
    }
    v
}

/// Integer colors are normalized; other integer parameters convert directly.
unsafe fn int_params(pname: u32, p: *const i32) -> [f32; 4] {
    let mut v = [0.0; 4];
    if !p.is_null() {
        for (i, x) in v.iter_mut().enumerate().take(parameter_length(pname)) {
            let raw = p.add(i).read_unaligned();
            *x = if is_color(pname) { ci(raw) } else { raw as f32 };
        }
    }
    v
}

#[no_mangle]
pub extern "C" fn glLightf(light: u32, pname: u32, param: f32) {
    light_parameter(light, pname, [param, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub extern "C" fn glLighti(light: u32, pname: u32, param: i32) {
    light_parameter(light, pname, [param as f32, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub unsafe extern "C" fn glLightfv(light: u32, pname: u32, params: *const f32) {
    light_parameter(light, pname, float_params(pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glLightiv(light: u32, pname: u32, params: *const i32) {
    light_parameter(light, pname, int_params(pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glGetLightfv(light: u32, pname: u32, params: *mut f32) {
    with(|c, _| {
        let i = light.wrapping_sub(gl::LIGHT0) as usize;
        let Some(l) = c.compat.fixed.lights.get(i) else {
            return c.set_error(gl::INVALID_ENUM);
        };
        let v: &[f32] = match pname {
            gl::AMBIENT => &l.ambient,
            gl::DIFFUSE => &l.diffuse,
            gl::SPECULAR => &l.specular,
            gl::POSITION => &l.position,
            gl::SPOT_DIRECTION => &l.spot_direction,
            gl::SPOT_EXPONENT => std::slice::from_ref(&l.spot_exponent),
            gl::SPOT_CUTOFF => std::slice::from_ref(&l.spot_cutoff),
            gl::CONSTANT_ATTENUATION => &l.attenuation[0..1],
            gl::LINEAR_ATTENUATION => &l.attenuation[1..2],
            gl::QUADRATIC_ATTENUATION => &l.attenuation[2..3],
            _ => return c.set_error(gl::INVALID_ENUM),
        };
        if !params.is_null() {
            std::ptr::copy_nonoverlapping(v.as_ptr(), params, v.len());
        }
    });
}

fn light_model(pname: u32, v: [f32; 4]) {
    recordable(move |c, _| match pname {
        gl::LIGHT_MODEL_AMBIENT => c.compat.fixed.light_model_ambient = v,
        gl::LIGHT_MODEL_TWO_SIDE | gl::LIGHT_MODEL_LOCAL_VIEWER | gl::LIGHT_MODEL_COLOR_CONTROL => {}
        _ => c.set_error(gl::INVALID_ENUM),
    });
}

#[no_mangle]
pub extern "C" fn glLightModelf(pname: u32, param: f32) {
    light_model(pname, [param, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub extern "C" fn glLightModeli(pname: u32, param: i32) {
    light_model(pname, [param as f32, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub unsafe extern "C" fn glLightModelfv(pname: u32, params: *const f32) {
    light_model(pname, float_params(pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glLightModeliv(pname: u32, params: *const i32) {
    light_model(pname, int_params(pname, params));
}

fn material(pname: u32, v: [f32; 4]) {
    current(move |c| {
        let m = &mut c.compat.fixed.material;
        match pname {
            gl::AMBIENT => m.ambient = v,
            gl::DIFFUSE => m.diffuse = v,
            gl::SPECULAR => m.specular = v,
            gl::EMISSION => m.emission = v,
            gl::AMBIENT_AND_DIFFUSE => {
                m.ambient = v;
                m.diffuse = v;
            }
            gl::SHININESS => m.shininess = v[0].clamp(0.0, 128.0),
            gl::COLOR_INDEXES => {}
            _ => c.set_error(gl::INVALID_ENUM),
        }
    });
}

#[no_mangle]
pub extern "C" fn glMaterialf(_face: u32, pname: u32, param: f32) {
    material(pname, [param, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub extern "C" fn glMateriali(_face: u32, pname: u32, param: i32) {
    material(pname, [param as f32, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub unsafe extern "C" fn glMaterialfv(_face: u32, pname: u32, params: *const f32) {
    material(pname, float_params(pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glMaterialiv(_face: u32, pname: u32, params: *const i32) {
    material(pname, int_params(pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glGetMaterialfv(_face: u32, pname: u32, params: *mut f32) {
    with(|c, _| {
        let m = &c.compat.fixed.material;
        let v: &[f32] = match pname {
            gl::AMBIENT => &m.ambient,
            gl::DIFFUSE => &m.diffuse,
            gl::SPECULAR => &m.specular,
            gl::EMISSION => &m.emission,
            gl::SHININESS => std::slice::from_ref(&m.shininess),
            _ => return c.set_error(gl::INVALID_ENUM),
        };
        if !params.is_null() {
            std::ptr::copy_nonoverlapping(v.as_ptr(), params, v.len());
        }
    });
}

#[no_mangle]
pub extern "C" fn glColorMaterial(_face: u32, mode: u32) {
    recordable(move |c, _| c.compat.fixed.color_material_mode = mode);
}

#[no_mangle]
pub extern "C" fn glShadeModel(mode: u32) {
    recordable(move |c, _| c.compat.fixed.shade_model = mode);
}

// ---- fog and alpha test -----------------------------------------------------------------------

fn fog(pname: u32, v: [f32; 4]) {
    recordable(move |c, _| {
        let f = &mut c.compat.fixed.fog;
        match pname {
            gl::FOG_MODE => f.mode = v[0] as u32,
            gl::FOG_DENSITY if v[0] >= 0.0 => f.density = v[0],
            gl::FOG_DENSITY => c.set_error(gl::INVALID_VALUE),
            gl::FOG_START => f.start = v[0],
            gl::FOG_END => f.end = v[0],
            gl::FOG_COLOR => f.color = v,
            gl::FOG_COORD_SRC => f.coord_src = v[0] as u32,
            gl::FOG_DISTANCE_MODE_NV => f.distance_mode = v[0] as u32,
            gl::FOG_INDEX => {}
            _ => c.set_error(gl::INVALID_ENUM),
        }
    });
}

#[no_mangle]
pub extern "C" fn glFogf(pname: u32, param: f32) {
    fog(pname, [param, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub extern "C" fn glFogi(pname: u32, param: i32) {
    fog(pname, [param as f32, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub unsafe extern "C" fn glFogfv(pname: u32, params: *const f32) {
    fog(pname, float_params(pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glFogiv(pname: u32, params: *const i32) {
    fog(pname, int_params(pname, params));
}

#[no_mangle]
pub extern "C" fn glAlphaFunc(func: u32, reference: f32) {
    recordable(move |c, _| {
        c.compat.fixed.alpha_func = func;
        c.compat.fixed.alpha_ref = reference.clamp(0.0, 1.0);
    });
}

// ---- texture environment and coordinate generation --------------------------------------------

fn tex_env(target: u32, pname: u32, v: [f32; 4]) {
    recordable(move |c, _| {
        if target != gl::TEXTURE_ENV {
            // LOD bias and point sprite replacement have no effect here.
            return;
        }
        let unit = c.state.active_texture.min(TEXTURE_UNITS - 1);
        let env = &mut c.compat.fixed.tex_env[unit];
        let e = v[0] as u32;
        match pname {
            gl::TEXTURE_ENV_MODE => env.mode = e,
            gl::TEXTURE_ENV_COLOR => env.color = v,
            gl::COMBINE_RGB => env.combine_rgb = e,
            gl::COMBINE_ALPHA => env.combine_alpha = e,
            gl::SRC0_RGB | gl::SRC1_RGB | gl::SRC2_RGB => env.src_rgb[(pname - gl::SRC0_RGB) as usize] = e,
            gl::SRC0_ALPHA | gl::SRC1_ALPHA | gl::SRC2_ALPHA => env.src_alpha[(pname - gl::SRC0_ALPHA) as usize] = e,
            gl::OPERAND0_RGB | gl::OPERAND1_RGB | gl::OPERAND2_RGB => {
                env.op_rgb[(pname - gl::OPERAND0_RGB) as usize] = e
            }
            gl::OPERAND0_ALPHA | gl::OPERAND1_ALPHA | gl::OPERAND2_ALPHA => {
                env.op_alpha[(pname - gl::OPERAND0_ALPHA) as usize] = e
            }
            gl::RGB_SCALE => env.rgb_scale = v[0],
            gl::ALPHA_SCALE => env.alpha_scale = v[0],
            _ => c.set_error(gl::INVALID_ENUM),
        }
    });
}

#[no_mangle]
pub extern "C" fn glTexEnvf(target: u32, pname: u32, param: f32) {
    tex_env(target, pname, [param, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub extern "C" fn glTexEnvi(target: u32, pname: u32, param: i32) {
    tex_env(target, pname, [param as f32, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub unsafe extern "C" fn glTexEnvfv(target: u32, pname: u32, params: *const f32) {
    tex_env(target, pname, float_params(pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glTexEnviv(target: u32, pname: u32, params: *const i32) {
    tex_env(target, pname, int_params(pname, params));
}

fn tex_env_query(c: &mut Context, pname: u32) -> Option<[f32; 4]> {
    let env = &c.compat.fixed.tex_env[c.state.active_texture.min(TEXTURE_UNITS - 1)];
    let one = |v: u32| Some([v as f32, 0.0, 0.0, 0.0]);
    let v = match pname {
        gl::TEXTURE_ENV_MODE => one(env.mode),
        gl::TEXTURE_ENV_COLOR => Some(env.color),
        gl::COMBINE_RGB => one(env.combine_rgb),
        gl::COMBINE_ALPHA => one(env.combine_alpha),
        gl::SRC0_RGB | gl::SRC1_RGB | gl::SRC2_RGB => one(env.src_rgb[(pname - gl::SRC0_RGB) as usize]),
        gl::SRC0_ALPHA | gl::SRC1_ALPHA | gl::SRC2_ALPHA => one(env.src_alpha[(pname - gl::SRC0_ALPHA) as usize]),
        gl::OPERAND0_RGB | gl::OPERAND1_RGB | gl::OPERAND2_RGB => one(env.op_rgb[(pname - gl::OPERAND0_RGB) as usize]),
        gl::OPERAND0_ALPHA | gl::OPERAND1_ALPHA | gl::OPERAND2_ALPHA => {
            one(env.op_alpha[(pname - gl::OPERAND0_ALPHA) as usize])
        }
        gl::RGB_SCALE => Some([env.rgb_scale, 0.0, 0.0, 0.0]),
        gl::ALPHA_SCALE => Some([env.alpha_scale, 0.0, 0.0, 0.0]),
        _ => None,
    };
    if v.is_none() {
        c.set_error(gl::INVALID_ENUM);
    }
    v
}

#[no_mangle]
pub unsafe extern "C" fn glGetTexEnvfv(_target: u32, pname: u32, params: *mut f32) {
    with(|c, _| {
        if let Some(v) = tex_env_query(c, pname) {
            if !params.is_null() {
                for (i, x) in v.iter().take(parameter_length(pname)).enumerate() {
                    write(params.add(i), *x);
                }
            }
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetTexEnviv(_target: u32, pname: u32, params: *mut i32) {
    with(|c, _| {
        if let Some(v) = tex_env_query(c, pname) {
            if !params.is_null() {
                for (i, x) in v.iter().take(parameter_length(pname)).enumerate() {
                    write(params.add(i), *x as i32);
                }
            }
        }
    });
}

fn tex_gen(coord: u32, pname: u32, v: [f32; 4]) {
    recordable(move |c, _| {
        let index = coord.wrapping_sub(gl::S) as usize;
        if index > 3 {
            return c.set_error(gl::INVALID_ENUM);
        }
        let inverse = c.compat.modelview.last().copied().unwrap_or_default().inverse();
        let unit = c.state.active_texture.min(TEXTURE_UNITS - 1);
        let gen = &mut c.compat.fixed.tex_gen[unit];
        match pname {
            gl::TEXTURE_GEN_MODE => gen.mode[index] = v[0] as u32,
            gl::OBJECT_PLANE => gen.object_plane[index] = v,
            gl::EYE_PLANE => gen.eye_plane[index] = inverse.transpose().transform(v),
            _ => c.set_error(gl::INVALID_ENUM),
        }
    });
}

#[no_mangle]
pub extern "C" fn glTexGeni(coord: u32, pname: u32, param: i32) {
    tex_gen(coord, pname, [param as f32, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub extern "C" fn glTexGenf(coord: u32, pname: u32, param: f32) {
    tex_gen(coord, pname, [param, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub extern "C" fn glTexGend(coord: u32, pname: u32, param: f64) {
    tex_gen(coord, pname, [param as f32, 0.0, 0.0, 0.0]);
}

#[no_mangle]
pub unsafe extern "C" fn glTexGenfv(coord: u32, pname: u32, params: *const f32) {
    tex_gen(coord, pname, float_params(pname, params));
}

#[no_mangle]
pub unsafe extern "C" fn glTexGeniv(coord: u32, pname: u32, params: *const i32) {
    let mut v = [0.0; 4];
    for (i, x) in v.iter_mut().enumerate().take(parameter_length(pname)) {
        if !params.is_null() {
            *x = params.add(i).read_unaligned() as f32;
        }
    }
    tex_gen(coord, pname, v);
}

#[no_mangle]
pub unsafe extern "C" fn glTexGendv(coord: u32, pname: u32, params: *const f64) {
    let mut v = [0.0; 4];
    for (i, x) in v.iter_mut().enumerate().take(parameter_length(pname)) {
        if !params.is_null() {
            *x = params.add(i).read_unaligned() as f32;
        }
    }
    tex_gen(coord, pname, v);
}

// ---- stacks, clip planes and unsupported raster operations ------------------------------------

#[no_mangle]
pub extern "C" fn glPushAttrib(mask: u32) {
    recordable(move |c, _| compat::push_attrib(c, mask));
}

#[no_mangle]
pub extern "C" fn glPopAttrib() {
    recordable(|c, _| compat::pop_attrib(c));
}

#[no_mangle]
pub extern "C" fn glPushClientAttrib(mask: u32) {
    with(|c, _| compat::push_client_attrib(c, mask));
}

#[no_mangle]
pub extern "C" fn glPopClientAttrib() {
    with(|c, _| compat::pop_client_attrib(c));
}

#[no_mangle]
pub unsafe extern "C" fn glClipPlane(plane: u32, equation: *const f64) {
    let eq = read_array::<f64, 4>(equation).map(|v| v as f32);
    recordable(move |c, _| {
        let i = plane.wrapping_sub(gl::CLIP_PLANE0) as usize;
        let inverse = c.compat.modelview.last().copied().unwrap_or_default().inverse();
        match c.compat.fixed.clip_planes.get_mut(i) {
            Some(p) => *p = inverse.transpose().transform(eq),
            None => c.set_error(gl::INVALID_ENUM),
        }
    });
}

#[no_mangle]
pub unsafe extern "C" fn glGetClipPlane(plane: u32, equation: *mut f64) {
    with(|c, _| {
        let i = plane.wrapping_sub(gl::CLIP_PLANE0) as usize;
        let Some(p) = c.compat.fixed.clip_planes.get(i) else {
            return c.set_error(gl::INVALID_ENUM);
        };
        if !equation.is_null() {
            for (k, v) in p.iter().enumerate() {
                write(equation.add(k), *v as f64);
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn glRenderMode(mode: u32) -> i32 {
    context::with(0, |c, _| {
        if mode != gl::RENDER {
            c.set_error(gl::INVALID_OPERATION);
        }
        0
    })
}

#[no_mangle]
pub unsafe extern "C" fn glPolygonStipple(_mask: *const u8) {}

#[no_mangle]
pub extern "C" fn glLineStipple(_factor: i32, _pattern: u16) {}

#[no_mangle]
pub unsafe extern "C" fn glSelectBuffer(_size: i32, _buffer: *mut u32) {}

#[no_mangle]
pub extern "C" fn glInitNames() {}

#[no_mangle]
pub extern "C" fn glLoadName(_name: u32) {}

#[no_mangle]
pub extern "C" fn glPushName(_name: u32) {}

#[no_mangle]
pub extern "C" fn glPopName() {}

#[no_mangle]
pub extern "C" fn glTexCoordP2ui(ty: u32, coords: u32) {
    let v = super::vertex::unpack_packed(ty, false, coords);
    texcoord(0, &v[..2]);
}

#[no_mangle]
pub extern "C" fn glVertexP3ui(ty: u32, value: u32) {
    let v = super::vertex::unpack_packed(ty, false, value);
    emit(&v[..3]);
}

#[no_mangle]
pub extern "C" fn glColorP4ui(ty: u32, value: u32) {
    let v = super::vertex::unpack_packed(ty, true, value);
    color(&v);
}

#[no_mangle]
pub extern "C" fn glNormalP3ui(ty: u32, value: u32) {
    let v = super::vertex::unpack_packed(ty, true, value);
    normal([v[0], v[1], v[2]]);
}
