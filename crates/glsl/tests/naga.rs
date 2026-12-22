//! The renderer's non-Vulkan path feeds the linked SPIR-V to naga, which is stricter than
//! drivers. Every program here must parse and validate.

use naga::valid::{Capabilities, ValidationFlags, Validator};
use rustgl_glsl::{link, LinkOptions, Stage};

fn check(name: &str, vs: &str, fs: &str) {
    let options = LinkOptions {
        clip_fix: true,
        alpha_test: true,
        ..LinkOptions::default()
    };
    let linked = link(&[(Stage::Vertex, vs), (Stage::Fragment, fs)], &options)
        .unwrap_or_else(|e| panic!("{name}: link: {e}"));
    for (stage, words) in &linked.stages {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let module = naga::front::spv::parse_u8_slice(&bytes, &naga::front::spv::Options::default())
            .unwrap_or_else(|e| panic!("{name} {stage:?}: parse: {e:?}"));
        Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} {stage:?}: {}", e.emit_to_string("")));
    }
}

#[test]
fn minecraft_core_shaders() {
    check(
        "core",
        "#version 150
in vec3 Position;
in vec4 Color;
in vec2 UV0;
uniform mat4 ModelViewMat;
uniform mat4 ProjMat;
layout(std140) uniform Fog { vec4 FogColor; float FogStart; };
out vec4 vertexColor;
out vec2 texCoord0;
out float dist;
void main() {
    gl_Position = ProjMat * ModelViewMat * vec4(Position, 1.0);
    vertexColor = Color;
    texCoord0 = UV0;
    dist = length(Position) + FogStart;
}
",
        "#version 150
uniform sampler2D Sampler0;
uniform sampler2D Lights[2];
uniform isamplerBuffer Data;
in vec4 vertexColor;
in vec2 texCoord0;
in float dist;
out vec4 fragColor;
vec4 fetch(sampler2D s, vec2 uv) { return texture(s, uv); }
void main() {
    vec4 c = fetch(Sampler0, texCoord0) * vertexColor + texture(Lights[1], texCoord0);
    if (c.a < 0.1) discard;
    ivec4 d = texelFetch(Data, 3);
    fragColor = c * dist + vec4(d) + textureProj(Sampler0, vec3(texCoord0, 1.0));
}
",
    );
}

#[test]
fn compatibility_texture_coordinates_and_alpha_test() {
    check(
        "compat",
        "#version 120
void main() {
    gl_Position = ftransform();
    gl_FrontColor = gl_Color;
    gl_TexCoord[0] = gl_TextureMatrix[0] * gl_MultiTexCoord0;
    gl_FogFragCoord = length(gl_Vertex.xyz);
}
",
        "#version 120
uniform sampler2D tex;
uniform sampler2DShadow shadow;
void main() {
    vec4 c = texture2DProj(tex, gl_TexCoord[0]) * gl_Color;
    c.rgb = mix(gl_Fog.color.rgb, c.rgb, clamp(gl_FogFragCoord, 0.0, 1.0));
    c *= shadow2D(shadow, gl_TexCoord[0].xyz);
    gl_FragColor = c;
}
",
    );
}

#[test]
fn lighting_and_arrays() {
    check(
        "lighting",
        "#version 120
varying vec3 normal;
void main() {
    vec3 color = vec3(0.0);
    for (int i = 0; i < 2; i++) {
        color += gl_LightSource[i].diffuse.rgb * max(dot(gl_Normal, gl_LightSource[i].position.xyz), 0.0);
    }
    gl_FrontColor = vec4(color + gl_FrontMaterial.emission.rgb, gl_Color.a);
    normal = gl_NormalMatrix * gl_Normal;
    gl_TexCoord[1] = gl_MultiTexCoord1;
    gl_Position = gl_ModelViewProjectionMatrix * gl_Vertex;
}
",
        "#version 120
varying vec3 normal;
uniform float weights[4];
void main() {
    gl_FragData[0] = gl_Color * weights[int(abs(normal.x)) % 4];
    gl_FragData[1] = vec4(normal, gl_TexCoord[1].x);
}
",
    );
}

#[test]
fn samplers_passed_through_functions() {
    check(
        "functions",
        "#version 330 core
void main() { gl_Position = vec4(0.0); }
",
        "#version 330 core
uniform sampler2DShadow shadow;
uniform sampler2D colors[2];
uniform sampler2D plain;
out vec4 color;
float compare(sampler2DShadow s, vec3 p) { return texture(s, p); }
vec4 fetch(sampler2D s, vec2 uv) { return texture(s, uv); }
vec4 twice(sampler2D s, sampler2DShadow t, float k) { return fetch(s, vec2(k)) * compare(t, vec3(k)); }
void main() {
    color = twice(colors[1], shadow, 0.5) + twice(plain, shadow, 0.25) + fetch(colors[0], vec2(0.0));
}
",
    );
}

#[test]
fn unwritten_fragment_inputs() {
    check(
        "unwritten",
        "#version 150
out vec2 uv;
void main() { gl_Position = vec4(0.0); uv = vec2(0.0); }
",
        "#version 150
in vec2 uv;
in vec4 tint;
flat in int mode;
out vec4 color;
void main() { color = tint * float(mode) + vec4(uv, 0.0, 1.0); }
",
    );
}
