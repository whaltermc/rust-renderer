use rustgl_glsl::{link, LinkOptions, Stage};

fn opts() -> LinkOptions {
    LinkOptions {
        clip_fix: true,
        ..LinkOptions::default()
    }
}

/// Shape of Minecraft 1.17+ core shaders.
const VS: &str = "#version 150
in vec3 Position;
in vec4 Color;
in vec2 UV0;
uniform mat4 ModelViewMat;
uniform mat4 ProjMat;
uniform vec3 ChunkOffset;
out vec4 vertexColor;
out vec2 texCoord0;
void main() {
    gl_Position = ProjMat * ModelViewMat * vec4(Position + ChunkOffset, 1.0);
    vertexColor = Color;
    texCoord0 = UV0;
}
";

const FS: &str = "#version 150
uniform sampler2D Sampler0;
uniform vec4 ColorModulator;
in vec4 vertexColor;
in vec2 texCoord0;
out vec4 fragColor;
vec4 fetch(sampler2D s, vec2 uv) { return texture(s, uv); }
void main() {
    fragColor = fetch(Sampler0, texCoord0) * vertexColor * ColorModulator;
}
";

#[test]
fn links_minecraft_style_program() {
    let p = link(
        &[(Stage::Vertex, VS), (Stage::Fragment, FS)],
        &LinkOptions {
            attrib_bindings: vec![("Color".into(), 1), ("Position".into(), 0)],
            ..opts()
        },
    )
    .expect("link");
    let names: Vec<_> = p.uniforms.iter().map(|u| u.name.as_str()).collect();
    for n in ["ModelViewMat", "ProjMat", "ChunkOffset", "ColorModulator", "Sampler0"] {
        assert!(names.contains(&n), "{names:?}");
    }
    let loc = |n: &str| p.inputs.iter().find(|i| i.name == n).map(|i| i.location);
    assert_eq!(loc("Position"), Some(0));
    assert_eq!(loc("Color"), Some(1));
    assert_eq!(loc("UV0"), Some(2));
    assert_eq!(p.samplers.len(), 1);
    assert_eq!(p.samplers[0].gl_type, 0x8B5E);
    assert_eq!(p.outputs.len(), 1);
    assert_eq!(p.stages.len(), 2);
}

#[test]
fn compatibility_shaders_and_blocks() {
    let vs = "#version 120
varying vec2 uv;
void main() { gl_Position = ftransform(); uv = gl_MultiTexCoord0.xy; gl_FrontColor = gl_Color; }
";
    let fs = "#version 120
uniform sampler2D texture;
varying vec2 uv;
void main() { gl_FragData[0] = texture2D(texture, uv) * gl_Color; }
";
    let p = link(&[(Stage::Vertex, vs), (Stage::Fragment, fs)], &opts()).expect("link");
    assert!(p.uniforms.iter().any(|u| u.name == "texture"));
    assert!(p.builtins.iter().any(|u| u.name == "rr_ModelViewProjectionMatrix"));
    assert!(p.inputs.iter().any(|i| i.name == "rr_Vertex" && i.location == 0));
    assert!(p.inputs.iter().any(|i| i.name == "rr_Color" && i.location == 3));
}

#[test]
fn uniform_blocks_and_texel_buffers() {
    let vs = "#version 330
layout(std140) uniform Matrices { mat4 mvp; vec4 tint[2]; };
uniform samplerBuffer Offsets;
in vec3 Position;
flat out vec4 c;
void main() {
    vec3 o = texelFetch(Offsets, gl_InstanceID).xyz;
    gl_Position = mvp * vec4(Position + o, 1.0);
    c = tint[gl_VertexID & 1] * float(textureSize(Offsets));
}
";
    let fs = "#version 330
flat in vec4 c;
layout(location = 0) out vec4 color;
void main() { color = c; }
";
    let p = link(&[(Stage::Vertex, vs), (Stage::Fragment, fs)], &opts()).expect("link");
    assert_eq!(p.blocks.len(), 1);
    assert_eq!(p.blocks[0].name, "Matrices");
    assert_eq!(p.blocks[0].size, 96);
    let tint = p.uniforms.iter().find(|u| u.name == "tint").expect("tint");
    assert_eq!((tint.offset, tint.array_size, tint.array_stride), (64, 2, 16));
    assert_eq!(p.samplers[0].gl_type, 0x8DC2);
    assert!(p.flat_inputs);
}

#[test]
fn reports_compile_errors() {
    let (ok, log) = rustgl_glsl::check(Stage::Fragment, "#version 330\nvoid main() { undefined_thing(); }\n");
    assert!(!ok);
    assert!(log.contains("undefined_thing"), "{log}");
    let err = link(&[(Stage::Vertex, "#version 330\nvoid main() { x = 1; }")], &opts()).unwrap_err();
    assert!(err.contains("x"), "{err}");
}

#[test]
fn sampler_arrays_expand_with_dense_bindings() {
    let vs = "#version 330 core\nuniform mat4 m;\nlayout(location = 0) in vec3 p;\nvoid main() { gl_Position = m * vec4(p, 1.0); }\n";
    let fs = "#version 330 core\nuniform sampler2D tex[3];\nuniform sampler2D other;\nout vec4 c;\nvoid main() { c = texture(tex[0], vec2(0)) + texture(tex[2], vec2(1)) + texture(other, vec2(0)); }\n";
    let p = link(&[(Stage::Vertex, vs), (Stage::Fragment, fs)], &opts()).expect("link");
    let tex = p.samplers.iter().find(|s| s.name == "tex").expect("tex");
    let other = p.samplers.iter().find(|s| s.name == "other").expect("other");
    assert_eq!((tex.count, tex.is_array), (3, true));
    let mut bindings: Vec<u32> = p
        .samplers
        .iter()
        .flat_map(|s| (0..2 * s.count).map(move |i| s.vk_binding + i))
        .collect();
    bindings.sort();
    assert_eq!(bindings, (0..8).collect::<Vec<_>>());
    assert_ne!(tex.vk_binding, other.vk_binding);
}

#[test]
fn unwritten_fragment_inputs_link_like_desktop_gl() {
    let vs = "#version 330 core\nin vec3 p;\nout vec2 uv;\nvoid main() { gl_Position = vec4(p, 1.0); uv = p.xy; }\n";
    let fs = "#version 330 core\nin vec2 uv;\nin vec4 tint;\nuniform sampler2D sampler;\nout vec4 c;\nvoid main() { c = texture(sampler, uv) * tint; }\n";
    let p = link(&[(Stage::Vertex, vs), (Stage::Fragment, fs)], &opts()).expect("link");
    assert!(p.uniforms.iter().any(|u| u.name == "sampler"), "{:?}", p.uniforms);
}
