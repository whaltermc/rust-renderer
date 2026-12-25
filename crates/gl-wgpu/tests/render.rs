//! End-to-end rendering through the exported EGL and GL entry points on a pbuffer.
//!
//! Needs a Vulkan or GLES adapter. A software one works, e.g.
//! `VK_ICD_FILENAMES=/path/vk_swiftshader_icd.json cargo test -p rustgl-wgpu`.

#![allow(clippy::too_many_arguments)]

use std::ffi::{c_void, CStr, CString};
use std::ptr::{null, null_mut};

use rust_gl_wgpu::api::*;
use rust_gl_wgpu::consts as gl;
use rust_gl_wgpu::egl::*;

const W: i32 = 64;
const H: i32 = 64;

/// Creates a pbuffer context and makes it current on this thread.
fn context() {
    unsafe {
        let dpy = eglGetDisplay(null());
        assert_eq!(eglInitialize(dpy, null_mut(), null_mut()), 1, "no EGL (is a GPU adapter available?)");
        let attribs = [0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3025, 24, 0x3038];
        let mut config = null();
        let mut count = 0;
        eglChooseConfig(dpy, attribs.as_ptr(), &mut config, 1, &mut count);
        assert_eq!(count, 1);
        let ctx = eglCreateContext(dpy, config, null(), null());
        let size = [0x3057, W, 0x3056, H, 0x3038];
        let surface = eglCreatePbufferSurface(dpy, config, size.as_ptr());
        assert_eq!(eglMakeCurrent(dpy, surface, surface, ctx), 1);
    }
}

fn read(x: i32, y: i32) -> [u8; 4] {
    let mut p = [0u8; 4];
    unsafe { glReadPixels(x, y, 1, 1, gl::RGBA, gl::UNSIGNED_BYTE, p.as_mut_ptr().cast()) };
    p
}

#[track_caller]
fn assert_color(x: i32, y: i32, expected: [u8; 4]) {
    let got = read(x, y);
    let close = got.iter().zip(expected).all(|(a, b)| (*a as i32 - b as i32).abs() <= 2);
    assert!(close, "pixel ({x}, {y}): expected {expected:?}, got {got:?}");
}

#[track_caller]
fn assert_no_error() {
    assert_eq!(glGetError(), gl::NO_ERROR);
}

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

fn clear(r: f32, g: f32, b: f32) {
    glClearColor(r, g, b, 1.0);
    glClear(gl::COLOR_BUFFER_BIT | gl::DEPTH_BUFFER_BIT);
}

fn shader(kind: u32, source: &str) -> u32 {
    let s = glCreateShader(kind);
    let c = CString::new(source).unwrap();
    let ptr = c.as_ptr();
    unsafe { glShaderSource(s, 1, &ptr, null()) };
    glCompileShader(s);
    let mut ok = 0;
    unsafe { glGetShaderiv(s, gl::COMPILE_STATUS, &mut ok) };
    if ok == 0 {
        let mut log = vec![0i8; 4096];
        unsafe {
            glGetShaderInfoLog(s, 4096, null_mut(), log.as_mut_ptr().cast());
            panic!("compile failed: {:?}", CStr::from_ptr(log.as_ptr().cast()));
        }
    }
    s
}

fn program(vs: &str, fs: &str) -> u32 {
    let p = glCreateProgram();
    glAttachShader(p, shader(gl::VERTEX_SHADER, vs));
    glAttachShader(p, shader(gl::FRAGMENT_SHADER, fs));
    glLinkProgram(p);
    let mut ok = 0;
    unsafe { glGetProgramiv(p, gl::LINK_STATUS, &mut ok) };
    if ok == 0 {
        let mut log = vec![0i8; 4096];
        unsafe {
            glGetProgramInfoLog(p, 4096, null_mut(), log.as_mut_ptr().cast());
            panic!("link failed: {:?}", CStr::from_ptr(log.as_ptr().cast()));
        }
    }
    p
}

fn location(p: u32, name: &str) -> i32 {
    let c = CString::new(name).unwrap();
    unsafe { glGetUniformLocation(p, c.as_ptr()) }
}

fn buffer(target: u32, data: &[u8]) -> u32 {
    let mut b = 0;
    unsafe {
        glGenBuffers(1, &mut b);
        glBindBuffer(target, b);
        glBufferData(target, data.len() as isize, data.as_ptr().cast(), gl::STATIC_DRAW);
    }
    b
}

fn bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// A VAO over interleaved (x, y, u, v) floats.
fn quad_vao(vertices: &[f32]) -> u32 {
    let mut vao = 0;
    unsafe {
        glGenVertexArrays(1, &mut vao);
        glBindVertexArray(vao);
        buffer(gl::ARRAY_BUFFER, &bytes(vertices));
        glVertexAttribPointer(0, 2, gl::FLOAT, 0, 16, null());
        glVertexAttribPointer(1, 2, gl::FLOAT, 0, 16, 8 as *const c_void);
    }
    glEnableVertexAttribArray(0);
    glEnableVertexAttribArray(1);
    vao
}

/// Triangle strip corners of a rectangle in NDC with 0..1 texture coordinates.
fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> [f32; 16] {
    [x0, y0, 0., 0., x1, y0, 1., 0., x0, y1, 0., 1., x1, y1, 1., 1.]
}

const TEXTURED_VS: &str = "#version 150
in vec2 pos;
in vec2 uv;
out vec2 v_uv;
void main() { v_uv = uv; gl_Position = vec4(pos, 0.0, 1.0); }
";

const TEXTURED_FS: &str = "#version 150
in vec2 v_uv;
out vec4 color;
uniform sampler2D tex;
void main() { color = texture(tex, v_uv); }
";

fn textured_program() -> u32 {
    let p = glCreateProgram();
    let pos = CString::new("pos").unwrap();
    let uv = CString::new("uv").unwrap();
    unsafe {
        glBindAttribLocation(p, 0, pos.as_ptr());
        glBindAttribLocation(p, 1, uv.as_ptr());
    }
    glAttachShader(p, shader(gl::VERTEX_SHADER, TEXTURED_VS));
    glAttachShader(p, shader(gl::FRAGMENT_SHADER, TEXTURED_FS));
    glLinkProgram(p);
    let mut ok = 0;
    unsafe { glGetProgramiv(p, gl::LINK_STATUS, &mut ok) };
    assert_eq!(ok, 1);
    p
}

fn texture_2x2(texels: [[u8; 4]; 4]) -> u32 {
    let mut t = 0;
    let data: Vec<u8> = texels.concat();
    unsafe {
        glGenTextures(1, &mut t);
        glBindTexture(gl::TEXTURE_2D, t);
        glTexImage2D(gl::TEXTURE_2D, 0, gl::RGBA8 as i32, 2, 2, 0, gl::RGBA, gl::UNSIGNED_BYTE, data.as_ptr().cast());
    }
    glTexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::NEAREST as i32);
    glTexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::NEAREST as i32);
    t
}

#[test]
fn version_strings_and_clear() {
    context();
    let version = unsafe { CStr::from_ptr(glGetString(gl::VERSION).cast()) };
    assert!(version.to_str().unwrap().starts_with("4.6"), "{version:?}");
    let mut major = 0;
    unsafe { glGetIntegerv(gl::MAJOR_VERSION, &mut major) };
    assert_eq!(major, 4);
    clear(0.25, 0.5, 0.75);
    assert_color(5, 5, [64, 128, 191, 255]);
    // Scissored clear only touches the box (GL coordinates, origin bottom-left).
    glEnable(gl::SCISSOR_TEST);
    glScissor(0, 0, 8, 8);
    clear(1.0, 0.0, 0.0);
    glDisable(gl::SCISSOR_TEST);
    assert_color(3, 3, RED);
    assert_color(3, H - 3, [64, 128, 191, 255]);
    assert_no_error();
}

#[test]
fn core_profile_triangle_with_uniforms_and_block() {
    context();
    let vs = "#version 330 core
layout(location = 0) in vec2 pos;
layout(location = 1) in vec4 color;
uniform mat4 model;
out vec4 v_color;
void main() { v_color = color; gl_Position = model * vec4(pos, 0.0, 1.0); }
";
    let fs = "#version 330 core
in vec4 v_color;
uniform vec4 tint;
layout(std140) uniform Extra { vec4 add; };
out vec4 color;
void main() { color = v_color * tint + add; }
";
    let p = program(vs, fs);
    glUseProgram(p);
    let identity: [f32; 16] = std::array::from_fn(|i| if i % 5 == 0 { 1.0 } else { 0.0 });
    unsafe { glUniformMatrix4fv(location(p, "model"), 1, 0, identity.as_ptr()) };
    glUniform4f(location(p, "tint"), 1.0, 1.0, 1.0, 1.0);

    let block = CString::new("Extra").unwrap();
    let index = unsafe { glGetUniformBlockIndex(p, block.as_ptr()) };
    assert_ne!(index, gl::INVALID_INDEX);
    glUniformBlockBinding(p, index, 3);
    let ubo = buffer(gl::UNIFORM_BUFFER, &bytes(&[0.0, 0.0, 1.0, 0.0]));
    glBindBufferBase(gl::UNIFORM_BUFFER, 3, ubo);

    // Lower-left half of the screen, red from a normalized byte attribute.
    let mut data = Vec::new();
    for (x, y) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0)] {
        data.extend_from_slice(&x.to_le_bytes());
        data.extend_from_slice(&y.to_le_bytes());
        data.extend_from_slice(&[255, 0, 0, 255]);
    }
    let mut vao = 0;
    unsafe {
        glGenVertexArrays(1, &mut vao);
        glBindVertexArray(vao);
        buffer(gl::ARRAY_BUFFER, &data);
        glVertexAttribPointer(0, 2, gl::FLOAT, 0, 12, null());
        glVertexAttribPointer(1, 4, gl::UNSIGNED_BYTE, 1, 12, 8 as *const c_void);
    }
    glEnableVertexAttribArray(0);
    glEnableVertexAttribArray(1);
    clear(0.0, 0.0, 0.0);
    glDrawArrays(gl::TRIANGLES, 0, 3);
    assert_no_error();
    assert_color(4, 4, [255, 0, 255, 255]);
    assert_color(W - 4, H - 4, BLACK);

    // Uniform changes between draws apply only to later draws.
    glUniform4f(location(p, "tint"), 0.0, 1.0, 1.0, 1.0);
    glViewport(0, 0, W / 2, H / 2);
    glDrawArrays(gl::TRIANGLES, 0, 3);
    assert_color(2, 2, BLUE);
    assert_color(2, H - 8, [255, 0, 255, 255]);
    assert_no_error();
}

#[test]
fn textures_keep_gl_orientation_through_framebuffers() {
    context();
    let p = textured_program();
    glUseProgram(p);
    // Texel (0,0) is the bottom-left one.
    let source = texture_2x2([RED, GREEN, BLUE, WHITE]);
    let vao = quad_vao(&rect(-1.0, -1.0, 1.0, 1.0));

    // Render into a texture, then draw that texture to the screen.
    let (mut fbo, mut target) = (0, 0);
    unsafe {
        glGenTextures(1, &mut target);
        glBindTexture(gl::TEXTURE_2D, target);
        glTexImage2D(gl::TEXTURE_2D, 0, gl::RGBA8 as i32, W, H, 0, gl::RGBA, gl::UNSIGNED_BYTE, null());
        glGenFramebuffers(1, &mut fbo);
    }
    glTexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::NEAREST as i32);
    glBindFramebuffer(gl::FRAMEBUFFER, fbo);
    glFramebufferTexture2D(gl::FRAMEBUFFER, gl::COLOR_ATTACHMENT0, gl::TEXTURE_2D, target, 0);
    assert_eq!(glCheckFramebufferStatus(gl::FRAMEBUFFER), gl::FRAMEBUFFER_COMPLETE);
    glBindTexture(gl::TEXTURE_2D, source);
    glBindVertexArray(vao);
    glDrawArrays(gl::TRIANGLE_STRIP, 0, 4);
    assert_color(8, 8, RED);
    assert_color(W - 8, 8, GREEN);
    assert_color(8, H - 8, BLUE);
    assert_color(W - 8, H - 8, WHITE);

    glBindFramebuffer(gl::FRAMEBUFFER, 0);
    glBindTexture(gl::TEXTURE_2D, target);
    clear(0.0, 0.0, 0.0);
    glDrawArrays(gl::TRIANGLE_STRIP, 0, 4);
    assert_color(8, 8, RED);
    assert_color(8, H - 8, BLUE);

    // Blit the offscreen image mirrored horizontally.
    glBindFramebuffer(gl::READ_FRAMEBUFFER, fbo);
    glBlitFramebuffer(0, 0, W, H, W, 0, 0, H, gl::COLOR_BUFFER_BIT, gl::NEAREST);
    glBindFramebuffer(gl::READ_FRAMEBUFFER, 0);
    assert_color(8, 8, GREEN);
    assert_color(W - 8, H - 8, BLUE);
    assert_no_error();
}

#[test]
fn texture_updates_are_ordered_and_mipmaps_generate() {
    context();
    glUseProgram(textured_program());
    let t = texture_2x2([RED; 4]);
    let left = quad_vao(&rect(-1.0, -1.0, 0.0, 1.0));
    let right = quad_vao(&rect(0.0, -1.0, 1.0, 1.0));
    clear(0.0, 0.0, 0.0);
    glBindVertexArray(left);
    glDrawArrays(gl::TRIANGLE_STRIP, 0, 4);
    let green: Vec<u8> = [GREEN; 4].concat();
    unsafe { glTexSubImage2D(gl::TEXTURE_2D, 0, 0, 0, 2, 2, gl::RGBA, gl::UNSIGNED_BYTE, green.as_ptr().cast()) };
    glBindVertexArray(right);
    glDrawArrays(gl::TRIANGLE_STRIP, 0, 4);
    assert_color(8, 8, RED);
    assert_color(W - 8, 8, GREEN);

    // Black and white checkerboard averages to grey in the 1x1 mip level.
    let checker: Vec<u8> = [BLACK, WHITE, WHITE, BLACK].concat();
    unsafe { glTexSubImage2D(gl::TEXTURE_2D, 0, 0, 0, 2, 2, gl::RGBA, gl::UNSIGNED_BYTE, checker.as_ptr().cast()) };
    glBindTexture(gl::TEXTURE_2D, t);
    glGenerateMipmap(gl::TEXTURE_2D);
    glTexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::NEAREST_MIPMAP_NEAREST as i32);
    glTexParameteri(gl::TEXTURE_2D, gl::TEXTURE_BASE_LEVEL, 1);
    let mut level = [0u8; 4];
    unsafe { glGetTexImage(gl::TEXTURE_2D, 1, gl::RGBA, gl::UNSIGNED_BYTE, level.as_mut_ptr().cast()) };
    assert!((level[0] as i32 - 128).abs() <= 2, "{level:?}");
    glDrawArrays(gl::TRIANGLE_STRIP, 0, 4);
    assert_color(W - 8, 8, [128, 128, 128, 255]);
    assert_no_error();
}

#[test]
fn depth_test_blending_and_indexed_primitives() {
    context();
    let vs = "#version 150
in vec3 pos;
void main() { gl_Position = vec4(pos, 1.0); }
";
    let fs = "#version 150
uniform vec4 c;
out vec4 color;
void main() { color = c; }
";
    let p = program(vs, fs);
    glUseProgram(p);
    let c = location(p, "c");
    let mut vao = 0;
    unsafe {
        glGenVertexArrays(1, &mut vao);
        glBindVertexArray(vao);
        #[rustfmt::skip]
        buffer(gl::ARRAY_BUFFER, &bytes(&[
            // near fan (z = -0.5) then far quad (z = 0.5)
            -1., -1., -0.5,  1., -1., -0.5,  1., 1., -0.5,  -1., 1., -0.5,
            -1., -1., 0.5,   1., -1., 0.5,   1., 1., 0.5,   -1., 1., 0.5,
        ]));
        glVertexAttribPointer(0, 3, gl::FLOAT, 0, 12, null());
    }
    glEnableVertexAttribArray(0);
    buffer(gl::ELEMENT_ARRAY_BUFFER, &[0u8, 1, 2, 3, 0xff, 4, 5, 6, 7]);
    glEnable(gl::PRIMITIVE_RESTART);
    glPrimitiveRestartIndex(0xff);
    clear(0.0, 0.0, 0.0);
    glEnable(gl::DEPTH_TEST);
    glUniform4f(c, 1.0, 0.0, 0.0, 1.0);
    unsafe { glDrawElements(gl::TRIANGLE_FAN, 4, gl::UNSIGNED_BYTE, null()) };
    glUniform4f(c, 0.0, 0.0, 1.0, 1.0);
    unsafe { glDrawElements(gl::TRIANGLE_FAN, 4, gl::UNSIGNED_BYTE, 5 as *const c_void) };
    assert_color(W / 2, H / 2, RED);
    glDisable(gl::DEPTH_TEST);
    glEnable(gl::BLEND);
    glBlendFunc(gl::SRC_ALPHA, gl::ONE_MINUS_SRC_ALPHA);
    glUniform4f(c, 0.0, 1.0, 0.0, 0.5);
    unsafe { glDrawElements(gl::TRIANGLE_FAN, 4, gl::UNSIGNED_BYTE, 5 as *const c_void) };
    assert_color(W / 2, H / 2, [128, 128, 0, 191]);
    // Back faces (clockwise on screen) are culled.
    glDisable(gl::BLEND);
    glEnable(gl::CULL_FACE);
    glUniform4f(c, 1.0, 1.0, 1.0, 1.0);
    glCullFace(gl::FRONT);
    unsafe { glDrawElements(gl::TRIANGLE_FAN, 4, gl::UNSIGNED_BYTE, null()) };
    assert_color(W / 2, H / 2, [128, 128, 0, 191]);
    glCullFace(gl::BACK);
    unsafe { glDrawElements(gl::TRIANGLE_FAN, 4, gl::UNSIGNED_BYTE, null()) };
    assert_color(W / 2, H / 2, WHITE);
    assert_no_error();
}

#[test]
fn fixed_function_immediate_mode_lists_and_client_arrays() {
    context();
    glMatrixMode(gl::PROJECTION);
    glLoadIdentity();
    glOrtho(0.0, W as f64, 0.0, H as f64, -1.0, 1.0);
    glMatrixMode(gl::MODELVIEW);
    glLoadIdentity();
    clear(0.0, 0.0, 0.0);

    // Immediate mode with a matrix transform.
    glPushMatrix();
    glTranslatef(8.0, 8.0, 0.0);
    glColor4f(1.0, 0.0, 0.0, 1.0);
    glBegin(gl::QUADS);
    glVertex2f(0.0, 0.0);
    glVertex2f(8.0, 0.0);
    glVertex2f(8.0, 8.0);
    glVertex2f(0.0, 8.0);
    glEnd();
    glPopMatrix();
    assert_color(12, 12, RED);
    assert_color(4, 4, BLACK);

    // A display list with a textured, modulated quad.
    texture_2x2([WHITE; 4]);
    glEnable(gl::TEXTURE_2D);
    let list = glGenLists(1);
    glNewList(list, gl::COMPILE);
    glColor3ub(0, 255, 0);
    glBegin(gl::TRIANGLE_STRIP);
    for (x, y, u, v) in [(32., 8., 0., 0.), (40., 8., 1., 0.), (32., 16., 0., 1.), (40., 16., 1., 1.)] {
        glTexCoord2f(u, v);
        glVertex2f(x, y);
    }
    glEnd();
    glEndList();
    assert_color(36, 12, BLACK);
    glCallList(list);
    assert_color(36, 12, GREEN);
    glDisable(gl::TEXTURE_2D);

    // Client vertex arrays drawn as quads (the Minecraft 1.16 path).
    #[repr(C)]
    struct V {
        pos: [f32; 3],
        color: [u8; 4],
    }
    let quad = [[48.0, 48.0], [56.0, 48.0], [56.0, 56.0], [48.0, 56.0]].map(|[x, y]| V {
        pos: [x, y, 0.0],
        color: [0, 0, 255, 255],
    });
    glEnableClientState(gl::VERTEX_ARRAY);
    glEnableClientState(gl::COLOR_ARRAY);
    unsafe {
        glVertexPointer(3, gl::FLOAT, 16, quad.as_ptr().cast());
        glColorPointer(4, gl::UNSIGNED_BYTE, 16, quad.as_ptr().cast::<u8>().add(12).cast());
    }
    glDrawArrays(gl::QUADS, 0, 4);
    assert_color(52, 52, BLUE);

    // Alpha test discards, fog blends toward its color.
    glDisableClientState(gl::COLOR_ARRAY);
    glEnable(gl::ALPHA_TEST);
    glAlphaFunc(gl::GREATER, 0.5);
    glColor4f(1.0, 1.0, 1.0, 0.25);
    glDrawArrays(gl::QUADS, 0, 4);
    assert_color(52, 52, BLUE);
    glDisable(gl::ALPHA_TEST);
    glEnable(gl::FOG);
    glFogi(gl::FOG_MODE, gl::LINEAR as i32);
    glFogf(gl::FOG_START, -1.0);
    glFogf(gl::FOG_END, 0.0);
    let fog = [0.0f32, 1.0, 0.0, 1.0];
    unsafe { glFogfv(gl::FOG_COLOR, fog.as_ptr()) };
    glColor4f(1.0, 0.0, 0.0, 1.0);
    glDrawArrays(gl::QUADS, 0, 4);
    assert_color(52, 52, GREEN);
    assert_no_error();
}

#[test]
fn geometry_shader_point_expansion() {
    context();
    glMatrixMode(gl::PROJECTION);
    glLoadIdentity();
    glOrtho(0.0, W as f64, 0.0, H as f64, -1.0, 1.0);
    glMatrixMode(gl::MODELVIEW);
    glLoadIdentity();
    clear(0.0, 0.0, 0.0);

    let vs = "#version 450\nvoid main() { gl_Position = vec4(0.0); }\n";
    let gs = "#version 450
layout(points) in;
layout(triangle_strip, max_vertices = 4) out;
out vec4 g_color;
void main() {
    for (int i = 0; i < 4; i++) {
        vec2 off = vec2((i == 1 || i == 3) ? 16.0 : 0.0, (i >= 2) ? 16.0 : 0.0);
        // gl_Position is clip space: the test ortho maps (0..64) to (-1..1).
        vec2 pos = vec2(16.0, 16.0) + off;
        gl_Position = vec4(pos.x / 32.0 - 1.0, pos.y / 32.0 - 1.0, 0.0, 1.0);
        g_color = vec4(1.0, float(i) / 3.0, 0.0, 1.0);
        EmitVertex();
    }
    EndPrimitive();
}
";
    let fs = "#version 450\nin vec4 g_color;\nout vec4 frag;\nvoid main() { frag = g_color; }\n";
    let prog = glCreateProgram();
    glAttachShader(prog, shader(gl::VERTEX_SHADER, vs));
    glAttachShader(prog, shader(gl::GEOMETRY_SHADER, gs));
    glAttachShader(prog, shader(gl::FRAGMENT_SHADER, fs));
    glLinkProgram(prog);
    let mut ok = 0;
    unsafe { glGetProgramiv(prog, gl::LINK_STATUS, &mut ok) };
    assert_eq!(ok, 1, "geometry program failed to link");
    glUseProgram(prog);

    // One input point expands to a 16x16 quad at (16,16)..(32,32).
    let v: [f32; 3] = [0.0, 0.0, 0.0];
    unsafe {
        glEnableClientState(gl::VERTEX_ARRAY);
        glVertexPointer(3, gl::FLOAT, 12, v.as_ptr().cast());
    }
    glDrawArrays(gl::POINTS, 0, 1);
    // Center of the quad: red channel is 1, green interpolates, opaque.
    let p = read(24, 24);
    assert!(p[0] > 250 && p[3] > 250, "quad center: {p:?}");
    assert_ne!(p, [0, 0, 0, 255], "quad did not render");
    // Outside the quad stays background.
    assert_color(8, 24, BLACK);
    assert_no_error();
}

#[test]
fn geometry_shader_triangle_pass_through() {
    context();
    glMatrixMode(gl::PROJECTION);
    glLoadIdentity();
    glOrtho(0.0, W as f64, 0.0, H as f64, -1.0, 1.0);
    glMatrixMode(gl::MODELVIEW);
    glLoadIdentity();
    clear(0.0, 0.0, 0.0);

    let vs = "#version 450
layout(location = 0) in vec4 position;
void main() { gl_Position = position; }
";
    // Passes each input vertex through, tinting the primitive green.
    let gs = "#version 450
layout(triangles) in;
layout(triangle_strip, max_vertices = 3) out;
out vec4 g_color;
uniform vec4 tint;
void main() {
    for (int i = 0; i < 3; i++) {
        gl_Position = gl_in[i].gl_Position;
        g_color = tint;
        EmitVertex();
    }
    EndPrimitive();
}
";
    let fs = "#version 450\nin vec4 g_color;\nout vec4 frag;\nvoid main() { frag = g_color; }\n";
    let prog = glCreateProgram();
    glAttachShader(prog, shader(gl::VERTEX_SHADER, vs));
    glAttachShader(prog, shader(gl::GEOMETRY_SHADER, gs));
    glAttachShader(prog, shader(gl::FRAGMENT_SHADER, fs));
    glLinkProgram(prog);
    let mut ok = 0;
    unsafe { glGetProgramiv(prog, gl::LINK_STATUS, &mut ok) };
    assert_eq!(ok, 1, "geometry program failed to link");
    glUseProgram(prog);
    // Tint via the uniform.
    let loc = location(prog, "tint");
    glUniform4f(loc, 0.0, 1.0, 0.0, 1.0);

    // One full-screen-ish triangle in clip space.
    let tri: [[f32; 4]; 3] = [[-1.0, -1.0, 0.0, 1.0], [1.0, -1.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]];
    unsafe {
        glEnableClientState(gl::VERTEX_ARRAY);
        glVertexPointer(4, gl::FLOAT, 16, tri.as_ptr().cast());
    }
    glDrawArrays(gl::TRIANGLES, 0, 3);
    // Center of the triangle: tinted green.
    let p = read(32, 24);
    assert!(p[1] > 200 && p[0] < 50, "tint not applied: {p:?}");
    assert_no_error();
}

#[test]
fn fixed_function_lighting_and_texture_combine() {
    context();
    clear(0.0, 0.0, 0.0);
    // One directional light straight at the surface.
    glEnable(gl::LIGHTING);
    glEnable(gl::LIGHT0);
    let position = [0.0f32, 0.0, 1.0, 0.0];
    let diffuse = [0.0f32, 0.5, 0.0, 1.0];
    let black = [0.0f32, 0.0, 0.0, 1.0];
    unsafe {
        glLightfv(gl::LIGHT0, gl::POSITION, position.as_ptr());
        glLightfv(gl::LIGHT0, gl::DIFFUSE, diffuse.as_ptr());
        glLightfv(gl::LIGHT0, gl::SPECULAR, black.as_ptr());
        glLightModelfv(gl::LIGHT_MODEL_AMBIENT, black.as_ptr());
    }
    glEnable(gl::COLOR_MATERIAL);
    glColor3f(1.0, 1.0, 1.0);
    glNormal3f(0.0, 0.0, 1.0);
    glBegin(gl::TRIANGLES);
    glVertex2f(-1.0, -1.0);
    glVertex2f(3.0, -1.0);
    glVertex2f(-1.0, 3.0);
    glEnd();
    assert_color(W / 2, H / 2, [0, 128, 0, 255]);
    glDisable(gl::LIGHTING);

    // Entity hurt overlay style: interpolate toward a constant color.
    texture_2x2([WHITE; 4]);
    glEnable(gl::TEXTURE_2D);
    glTexEnvi(gl::TEXTURE_ENV, gl::TEXTURE_ENV_MODE, gl::COMBINE as i32);
    glTexEnvi(gl::TEXTURE_ENV, gl::COMBINE_RGB, gl::INTERPOLATE as i32);
    glTexEnvi(gl::TEXTURE_ENV, gl::SRC0_RGB, gl::CONSTANT as i32);
    glTexEnvi(gl::TEXTURE_ENV, gl::SRC1_RGB, gl::TEXTURE as i32);
    glTexEnvi(gl::TEXTURE_ENV, gl::SRC2_RGB, gl::CONSTANT as i32);
    let overlay = [1.0f32, 0.0, 0.0, 0.5];
    unsafe { glTexEnvfv(gl::TEXTURE_ENV, gl::TEXTURE_ENV_COLOR, overlay.as_ptr()) };
    glBegin(gl::TRIANGLES);
    glVertex2f(-1.0, -1.0);
    glVertex2f(3.0, -1.0);
    glVertex2f(-1.0, 3.0);
    glEnd();
    assert_color(W / 2, H / 2, [255, 128, 128, 255]);
    assert_no_error();
}

#[test]
fn compatibility_shader_reads_fixed_function_state() {
    context();
    let vs = "#version 120
varying vec4 tint;
void main() { gl_Position = ftransform(); tint = gl_Color; }
";
    let fs = "#version 120
varying vec4 tint;
void main() { gl_FragColor = tint * vec4(gl_Fog.color.rgb, 1.0); }
";
    glUseProgram(program(vs, fs));
    let fog = [1.0f32, 1.0, 0.0, 1.0];
    unsafe { glFogfv(gl::FOG_COLOR, fog.as_ptr()) };
    glMatrixMode(gl::PROJECTION);
    glScalef(0.5, 0.5, 1.0);
    clear(0.0, 0.0, 0.0);
    glColor3f(1.0, 0.0, 1.0);
    glBegin(gl::QUADS);
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        glVertex2f(x, y);
    }
    glEnd();
    assert_color(W / 2, H / 2, RED);
    assert_color(4, 4, BLACK);
    assert_no_error();
}

#[test]
fn compute_dispatch_without_prior_render_pass() {
    context();
    let cs = "#version 430 core
layout(local_size_x = 1, local_size_y = 1, local_size_z = 1) in;
void main() {}
";
    let shader = shader(gl::COMPUTE_SHADER, cs);
    let prog = glCreateProgram();
    glAttachShader(prog, shader);
    glLinkProgram(prog);
    let mut linked = 0;
    unsafe { glGetProgramiv(prog, gl::LINK_STATUS, &mut linked) };
    assert_eq!(linked, 1, "compute program failed to link");
    glUseProgram(prog);

    // Direct dispatch before any render pass creates an encoder.
    glDispatchCompute(1, 1, 1);

    // Indirect dispatch requires wgpu::BufferUsages::INDIRECT on the buffer.
    let mut buf = 0;
    let counts = [1u32, 1, 1];
    unsafe {
        glGenBuffers(1, &mut buf);
        glBindBuffer(gl::DISPATCH_INDIRECT_BUFFER, buf);
        glBufferData(
            gl::DISPATCH_INDIRECT_BUFFER,
            std::mem::size_of_val(&counts) as isize,
            counts.as_ptr().cast(),
            gl::STATIC_DRAW,
        );
    }
    glDispatchComputeIndirect(0);
    glFinish();
    assert_no_error();
}

#[test]
fn ssbo_indexed_bindings_round_trip() {
    context();
    let mut max_bindings = 0;
    unsafe { glGetIntegerv(gl::MAX_SHADER_STORAGE_BUFFER_BINDINGS, &mut max_bindings) };
    assert!(max_bindings >= 8, "unexpected MAX_SHADER_STORAGE_BUFFER_BINDINGS: {max_bindings}");

    let mut buf = 0;
    let data = [0u8; 256];
    unsafe {
        glGenBuffers(1, &mut buf);
        glBindBuffer(gl::SHADER_STORAGE_BUFFER, buf);
        glBufferData(gl::SHADER_STORAGE_BUFFER, data.len() as isize, data.as_ptr().cast(), gl::STATIC_DRAW);
    }
    glBindBufferRange(gl::SHADER_STORAGE_BUFFER, 2, buf, 64, 128);

    let mut bound = 0i32;
    let mut start = 0i64;
    let mut size = 0i64;
    unsafe {
        glGetIntegeri_v(gl::SHADER_STORAGE_BUFFER_BINDING, 2, &mut bound);
        glGetInteger64i_v(gl::SHADER_STORAGE_BUFFER_START, 2, &mut start);
        glGetInteger64i_v(gl::SHADER_STORAGE_BUFFER_SIZE, 2, &mut size);
    }
    assert_eq!(bound as u32, buf);
    assert_eq!(start, 64);
    assert_eq!(size, 128);

    // Deleting the buffer must clear its indexed SSBO slot.
    unsafe {
        glDeleteBuffers(1, &buf);
        glGetIntegeri_v(gl::SHADER_STORAGE_BUFFER_BINDING, 2, &mut bound);
    }
    assert_eq!(bound, 0);
    assert_no_error();
}

#[test]
fn compute_ssbo_write_and_readback() {
    context();
    let cs = "#version 430 core
layout(local_size_x = 4, local_size_y = 1, local_size_z = 1) in;
layout(std430, binding = 0) buffer OutBuf {
    uint data[];
};
void main() {
    uint i = gl_GlobalInvocationID.x;
    data[i] = data[i] * 10u + i;
}
";
    let s = shader(gl::COMPUTE_SHADER, cs);
    let prog = glCreateProgram();
    glAttachShader(prog, s);
    glLinkProgram(prog);
    let mut linked = 0;
    unsafe { glGetProgramiv(prog, gl::LINK_STATUS, &mut linked) };
    assert_eq!(linked, 1, "SSBO compute program failed to link");

    let mut ssbo = 0;
    let initial = [1u32, 2, 3, 4];
    unsafe {
        glGenBuffers(1, &mut ssbo);
        glBindBuffer(gl::SHADER_STORAGE_BUFFER, ssbo);
        glBufferData(
            gl::SHADER_STORAGE_BUFFER,
            std::mem::size_of_val(&initial) as isize,
            initial.as_ptr().cast(),
            gl::STATIC_DRAW,
        );
    }
    glBindBufferBase(gl::SHADER_STORAGE_BUFFER, 0, ssbo);

    glUseProgram(prog);
    glDispatchCompute(1, 1, 1);

    let mut out = [0u32; 4];
    unsafe {
        glGetBufferSubData(
            gl::SHADER_STORAGE_BUFFER,
            0,
            std::mem::size_of_val(&out) as isize,
            out.as_mut_ptr().cast(),
        );
    }
    assert_eq!(out, [10, 21, 32, 43], "compute shader SSBO output mismatch");
    assert_no_error();
}


