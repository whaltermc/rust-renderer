//! Source-level GLSL preparation before glslang (which targets Vulkan SPIR-V).
//!
//! * Shaders below GLSL 1.40 or using the compatibility profile are upgraded to 4.60 and the
//!   removed names (`attribute`, `varying`, `texture2D`, `gl_FragColor`, fixed-function
//!   built-ins, ...) are rewritten to ordinary declarations that the renderer feeds.
//! * The last vertex-processing stage gets an epilogue that converts GL clip space to
//!   WebGPU clip space (y flipped so render targets keep GL row order, z mapped to 0..1).

use crate::Stage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ident,
    Number,
    Punct,
    Space,
}

#[derive(Clone, Debug)]
pub struct Tok {
    pub kind: Kind,
    pub text: String,
}

pub fn tokenize(src: &str) -> Vec<Tok> {
    let b = src.as_bytes();
    let n = b.len();
    let mut i = 0;
    let mut out = Vec::new();
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    while i < n {
        let c = b[i];
        let start = i;
        let kind;
        if c == b'/' && i + 1 < n && b[i + 1] == b'/' {
            while i < n && b[i] != b'\n' {
                i += 1;
            }
            kind = Kind::Space;
        } else if c == b'/' && i + 1 < n && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < n && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(n);
            kind = Kind::Space;
        } else if c == b'\\' && i + 1 < n && (b[i + 1] == b'\n' || b[i + 1] == b'\r') {
            i += 2;
            kind = Kind::Space;
        } else if c.is_ascii_whitespace() {
            // Keep newlines as their own tokens so directives can be found.
            if c == b'\n' {
                i += 1;
            } else {
                while i < n && b[i].is_ascii_whitespace() && b[i] != b'\n' {
                    i += 1;
                }
            }
            kind = Kind::Space;
        } else if c.is_ascii_digit() || (c == b'.' && i + 1 < n && b[i + 1].is_ascii_digit()) {
            i += 1;
            while i < n {
                let d = b[i];
                if is_ident(d) || d == b'.' {
                    i += 1;
                } else if (d == b'+' || d == b'-') && matches!(b[i - 1], b'e' | b'E') {
                    i += 1;
                } else {
                    break;
                }
            }
            kind = Kind::Number;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < n && is_ident(b[i]) {
                i += 1;
            }
            kind = Kind::Ident;
        } else {
            // One UTF-8 character.
            i += 1;
            while i < n && (b[i] & 0xC0) == 0x80 {
                i += 1;
            }
            kind = Kind::Punct;
        }
        out.push(Tok {
            kind,
            text: src[start..i].to_string(),
        });
    }
    out
}

fn next_code(toks: &[Tok], mut i: usize) -> Option<usize> {
    while i < toks.len() {
        if toks[i].kind != Kind::Space {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Index of the first token of the line containing `i`.
fn at_line_start(toks: &[Tok], i: usize) -> bool {
    let mut j = i;
    while j > 0 {
        let t = &toks[j - 1];
        if t.kind != Kind::Space {
            return false;
        }
        if t.text.contains('\n') {
            return true;
        }
        j -= 1;
    }
    true
}

fn line_end(toks: &[Tok], mut i: usize) -> usize {
    while i < toks.len() {
        if toks[i].kind == Kind::Space && toks[i].text == "\n" {
            return i;
        }
        i += 1;
    }
    toks.len()
}

#[derive(Debug, Clone, Default)]
pub struct Version {
    pub number: u32,
    pub profile: String,
}

struct Directive {
    start: usize,
    name: String,
    end: usize,
}

fn directives(toks: &[Tok]) -> Vec<Directive> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        if toks[i].text == "#" && at_line_start(toks, i) {
            let end = line_end(toks, i);
            let name = next_code(toks, i + 1)
                .filter(|&j| j < end)
                .map(|j| toks[j].text.clone())
                .unwrap_or_default();
            out.push(Directive { start: i, name, end });
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

pub fn version_of(toks: &[Tok]) -> Version {
    for d in directives(toks) {
        if d.name == "version" {
            let words: Vec<&str> = toks[d.start..d.end]
                .iter()
                .filter(|t| t.kind != Kind::Space && t.text != "#" && t.text != "version")
                .map(|t| t.text.as_str())
                .collect();
            return Version {
                number: words.first().and_then(|w| w.parse().ok()).unwrap_or(110),
                profile: words.get(1).unwrap_or(&"").to_string(),
            };
        }
    }
    Version {
        number: 110,
        profile: String::new(),
    }
}

/// Facts about one stage needed to build consistent declarations across stages.
#[derive(Debug, Clone, Default)]
pub struct Scan {
    pub compat: bool,
    pub texcoords: u32,
    pub frag_data: u32,
}

pub fn scan(src: &str) -> Scan {
    let toks = tokenize(src);
    let v = version_of(&toks);
    let mut s = Scan {
        compat: needs_upgrade(&v),
        ..Scan::default()
    };
    for (i, t) in toks.iter().enumerate() {
        if t.kind != Kind::Ident {
            continue;
        }
        match t.text.as_str() {
            "gl_TexCoord" => s.texcoords = s.texcoords.max(index_after(&toks, i).map_or(8, |n| n + 1)),
            "gl_FragData" => s.frag_data = s.frag_data.max(index_after(&toks, i).map_or(8, |n| n + 1)),
            "gl_FragColor" => s.frag_data = s.frag_data.max(1),
            _ => {}
        }
    }
    s
}

fn index_after(toks: &[Tok], i: usize) -> Option<u32> {
    let a = next_code(toks, i + 1)?;
    if toks[a].text != "[" {
        return None;
    }
    let b = next_code(toks, a + 1)?;
    let c = next_code(toks, b + 1)?;
    if toks[c].text != "]" {
        return None;
    }
    toks[b].text.parse().ok()
}

pub fn needs_upgrade(v: &Version) -> bool {
    v.number < 140 || v.profile == "compatibility"
}

pub struct Options {
    pub stage: Stage,
    /// This stage is the last one before rasterization: add the clip-space epilogue.
    pub last_vertex_stage: bool,
    /// Number of `gl_TexCoord` elements shared by all stages.
    pub texcoords: u32,
    /// Number of `gl_FragData` elements.
    pub frag_data: u32,
    /// Append the fixed-function alpha test (compatibility fragment shaders only).
    pub alpha_test: bool,
}

pub struct Prepared {
    pub source: String,
    /// (name in the generated source, name the application used).
    pub renames: Vec<(String, String)>,
    pub compat: bool,
}

/// Identifiers that are reserved or built-in after GLSL 1.20 but were legal names before.
const NEWER_WORDS: &[&str] = &[
    "texture", "sample", "patch", "buffer", "shared", "coherent", "volatile", "restrict",
    "readonly", "writeonly", "filter", "input", "output", "precise", "subroutine", "common",
    "partition", "active", "resource", "noperspective", "smooth", "centroid", "uint",
    "attribute_", "layout", "atomic_uint",
];

/// Old texture functions and their modern spelling.
const TEXTURE_RENAMES: &[(&str, &str)] = &[
    ("texture1D", "texture"),
    ("texture2D", "texture"),
    ("texture3D", "texture"),
    ("textureCube", "texture"),
    ("texture1DArray", "texture"),
    ("texture2DArray", "texture"),
    ("texture1DProj", "textureProj"),
    ("texture2DProj", "textureProj"),
    ("texture3DProj", "textureProj"),
    ("texture1DLod", "textureLod"),
    ("texture2DLod", "textureLod"),
    ("texture3DLod", "textureLod"),
    ("textureCubeLod", "textureLod"),
    ("texture1DProjLod", "textureProjLod"),
    ("texture2DProjLod", "textureProjLod"),
    ("texture3DProjLod", "textureProjLod"),
    ("texture2DLodARB", "textureLod"),
    ("texture2DLodEXT", "textureLod"),
    ("texture2DGradARB", "textureGrad"),
    ("texture2DGradEXT", "textureGrad"),
    ("texture3DGradARB", "textureGrad"),
    ("textureCubeGradARB", "textureGrad"),
    ("texture2DProjGradARB", "textureProjGrad"),
    ("texture2DGrad", "textureGrad"),
    ("texelFetch2D", "texelFetch"),
    ("texelFetch3D", "texelFetch"),
    ("textureSize2D", "textureSize"),
    ("shadow1D", "rr_shadow1D"),
    ("shadow2D", "rr_shadow2D"),
    ("shadow2DProj", "rr_shadow2DProj"),
    ("shadow2DLod", "rr_shadow2DLod"),
    ("texture2DRect", "rr_textureRect"),
    ("sampler2DRect", "sampler2D"),
];

/// Type keywords of Vulkan GLSL (separate textures and samplers) that desktop GLSL allows as
/// ordinary identifiers, or as legacy texture function names.
const VULKAN_KEYWORDS: &[&str] = &[
    "sampler", "samplerShadow", "texture1D", "texture2D", "texture3D", "textureCube", "texture1DArray",
    "texture2DArray", "textureCubeArray", "texture2DMS", "texture2DMSArray", "texture2DRect", "textureBuffer",
    "itexture1D", "itexture2D", "itexture3D", "itextureCube", "itexture2DArray", "utexture1D", "utexture2D",
    "utexture3D", "utextureCube", "utexture2DArray", "subpassInput", "isubpassInput", "usubpassInput",
];

fn rewrite_vulkan_keywords(toks: &mut [Tok], renames: &mut Vec<(String, String)>) {
    for i in 0..toks.len() {
        if toks[i].kind != Kind::Ident || !VULKAN_KEYWORDS.contains(&toks[i].text.as_str()) {
            continue;
        }
        let name = toks[i].text.clone();
        if next_code(toks, i + 1).is_some_and(|j| toks[j].text == "(") {
            if let Some((_, new)) = TEXTURE_RENAMES.iter().find(|(old, _)| *old == name) {
                toks[i].text = new.to_string();
                continue;
            }
        }
        let new = format!("rr_id_{name}");
        if !renames.iter().any(|(n, _)| *n == new) {
            renames.push((new.clone(), name));
        }
        toks[i].text = new;
    }
}

const COMPAT_UNIFORMS: &[(&str, &str, &str)] = &[
    ("gl_ModelViewMatrix", "rr_ModelViewMatrix", "uniform mat4 rr_ModelViewMatrix;"),
    ("gl_ProjectionMatrix", "rr_ProjectionMatrix", "uniform mat4 rr_ProjectionMatrix;"),
    ("gl_ModelViewProjectionMatrix", "rr_ModelViewProjectionMatrix", "uniform mat4 rr_ModelViewProjectionMatrix;"),
    ("gl_NormalMatrix", "rr_NormalMatrix", "uniform mat3 rr_NormalMatrix;"),
    ("gl_TextureMatrix", "rr_TextureMatrix", "uniform mat4 rr_TextureMatrix[8];"),
    ("gl_ModelViewMatrixInverse", "rr_ModelViewMatrixInverse", "uniform mat4 rr_ModelViewMatrixInverse;"),
    ("gl_ProjectionMatrixInverse", "rr_ProjectionMatrixInverse", "uniform mat4 rr_ProjectionMatrixInverse;"),
    ("gl_ModelViewProjectionMatrixInverse", "rr_ModelViewProjectionMatrixInverse", "uniform mat4 rr_ModelViewProjectionMatrixInverse;"),
    ("gl_ModelViewMatrixTranspose", "rr_ModelViewMatrixTranspose", "uniform mat4 rr_ModelViewMatrixTranspose;"),
    ("gl_ProjectionMatrixTranspose", "rr_ProjectionMatrixTranspose", "uniform mat4 rr_ProjectionMatrixTranspose;"),
    ("gl_NormalScale", "rr_NormalScale", "uniform float rr_NormalScale;"),
    ("gl_Fog", "rr_Fog", "struct rr_FogParameters { vec4 color; float density; float start; float end; float scale; };\nuniform rr_FogParameters rr_Fog;"),
    ("gl_DepthRange", "rr_DepthRange", "struct rr_DepthRangeParameters { float near; float far; float diff; };\nuniform rr_DepthRangeParameters rr_DepthRange;"),
    ("gl_LightSource", "rr_LightSource", "struct rr_LightSourceParameters { vec4 ambient; vec4 diffuse; vec4 specular; vec4 position; vec4 halfVector; vec3 spotDirection; float spotExponent; float spotCutoff; float spotCosCutoff; float constantAttenuation; float linearAttenuation; float quadraticAttenuation; };\nuniform rr_LightSourceParameters rr_LightSource[8];"),
    ("gl_LightModel", "rr_LightModel", "struct rr_LightModelParameters { vec4 ambient; };\nuniform rr_LightModelParameters rr_LightModel;"),
    ("gl_FrontMaterial", "rr_FrontMaterial", "struct rr_MaterialParameters { vec4 emission; vec4 ambient; vec4 diffuse; vec4 specular; float shininess; };\nuniform rr_MaterialParameters rr_FrontMaterial;"),
    ("gl_ClipPlane", "rr_ClipPlane", "uniform vec4 rr_ClipPlane[6];"),
];

pub fn prepare(src: &str, opts: &Options) -> Prepared {
    let mut toks = tokenize(src);
    let version = version_of(&toks);
    let compat = needs_upgrade(&version);
    let mut renames = Vec::new();
    let mut decls: Vec<String> = Vec::new();

    // Strip the version directive (re-emitted below); strip extensions when upgrading and
    // Mojang include directives always.
    for d in directives(&toks) {
        let drop = d.name == "version"
            || d.name == "moj_import"
            || d.name == "moj_version"
            || (compat && d.name == "extension");
        if drop {
            for t in &mut toks[d.start..d.end] {
                t.kind = Kind::Space;
                t.text = String::new();
            }
        }
    }

    let used: std::collections::HashSet<String> = toks
        .iter()
        .filter(|t| t.kind == Kind::Ident)
        .map(|t| t.text.clone())
        .collect();

    if compat {
        rewrite_compat(&mut toks, &version, opts, &used, &mut decls, &mut renames);
    } else if used.contains("gl_FragColor") || used.contains("gl_FragData") {
        rewrite_frag_outputs(&mut toks, opts, &used, &mut decls);
    }
    rewrite_vulkan_keywords(&mut toks, &mut renames);

    // Rename `void main(` so an epilogue can wrap it.
    let vertex_wrap = opts.last_vertex_stage && matches!(opts.stage, Stage::Vertex | Stage::TessEval);
    let alpha_wrap = opts.alpha_test && compat && opts.stage == Stage::Fragment && opts.frag_data > 0;
    let mut wrapped = false;
    if vertex_wrap || alpha_wrap {
        let mains: Vec<usize> = (0..toks.len())
            .filter(|&i| toks[i].text == "main")
            .filter(|&i| {
                let prev = (0..i).rev().find(|&j| toks[j].kind != Kind::Space);
                let next = next_code(&toks, i + 1);
                prev.is_some_and(|p| toks[p].text == "void") && next.is_some_and(|n| toks[n].text == "(")
            })
            .collect();
        for i in mains {
            toks[i].text = "rr_user_main".into();
            wrapped = true;
        }
    }

    let mut body: String = toks.iter().map(|t| t.text.as_str()).collect();
    let header_version = if compat {
        "#version 460\n".to_string()
    } else {
        // Keep the profile word; `core` is the default anyway.
        format!("#version {} {}\n", version.number, version.profile)
    };

    if wrapped {
        body.push_str("\nvoid main() {\n    rr_user_main();\n");
        if vertex_wrap {
            if !used.contains("gl_PointSize") {
                body.push_str("    gl_PointSize = 1.0;\n");
            }
            body.push_str(
                "    gl_Position.y = -gl_Position.y;\n    gl_Position.z = (gl_Position.z + gl_Position.w) * 0.5;\n",
            );
        }
        if alpha_wrap {
            let color = if used.contains("gl_FragData") {
                "rr_FragData[0]"
            } else {
                "rr_FragColor"
            };
            decls.push("uniform int rr_AlphaFunc;\nuniform float rr_AlphaRef;".into());
            body.push_str(&format!(
                "    float rr_a = {color}.a;\n    int f = rr_AlphaFunc;\n    bool pass = f == 0x207 || (f == 0x201 && rr_a < rr_AlphaRef) || (f == 0x202 && rr_a == rr_AlphaRef)\n        || (f == 0x203 && rr_a <= rr_AlphaRef) || (f == 0x204 && rr_a > rr_AlphaRef) || (f == 0x205 && rr_a != rr_AlphaRef)\n        || (f == 0x206 && rr_a >= rr_AlphaRef);\n    if (!pass) discard;\n"
            ));
        }
        body.push_str("}\n");
    }

    let mut source = header_version;
    for d in &decls {
        source.push_str(d);
        source.push('\n');
    }
    // Keep error line numbers close to the application's source.
    source.push_str("#line 1\n");
    source.push_str(&body);
    Prepared {
        source,
        renames,
        compat,
    }
}

fn rewrite_frag_outputs(
    toks: &mut [Tok],
    opts: &Options,
    used: &std::collections::HashSet<String>,
    decls: &mut Vec<String>,
) {
    if opts.stage != Stage::Fragment {
        return;
    }
    for t in toks.iter_mut() {
        if t.kind != Kind::Ident {
            continue;
        }
        match t.text.as_str() {
            "gl_FragColor" => {
                t.text = if used.contains("gl_FragData") {
                    "rr_FragData[0]".into()
                } else {
                    "rr_FragColor".into()
                }
            }
            "gl_FragData" => t.text = "rr_FragData".into(),
            _ => {}
        }
    }
    if used.contains("gl_FragData") {
        decls.push(format!(
            "layout(location = 0) out vec4 rr_FragData[{}];",
            opts.frag_data.clamp(1, 8)
        ));
    } else if used.contains("gl_FragColor") {
        decls.push("layout(location = 0) out vec4 rr_FragColor;".into());
    }
}

fn rewrite_compat(
    toks: &mut [Tok],
    version: &Version,
    opts: &Options,
    used: &std::collections::HashSet<String>,
    decls: &mut Vec<String>,
    renames: &mut Vec<(String, String)>,
) {
    let vertex = opts.stage == Stage::Vertex;
    let fragment = opts.stage == Stage::Fragment;
    // Built-in helpers that may be needed.
    let mut helpers: Vec<&str> = Vec::new();

    for i in 0..toks.len() {
        if toks[i].kind != Kind::Ident {
            continue;
        }
        let name = toks[i].text.clone();
        let called = next_code(toks, i + 1).is_some_and(|j| toks[j].text == "(");
        if version.number < 130 && !called && NEWER_WORDS.contains(&name.as_str()) {
            let new = format!("rr_id_{name}");
            if !renames.iter().any(|(n, _)| n == &new) {
                renames.push((new.clone(), name));
            }
            toks[i].text = new;
            continue;
        }
        // A sampler named `texture` in 1.30 / 1.40 compatibility shaders.
        if name == "texture" && !called && version.number < 330 {
            let new = "rr_id_texture".to_string();
            if !renames.iter().any(|(n, _)| n == &new) {
                renames.push((new.clone(), name));
            }
            toks[i].text = new;
            continue;
        }
        let replacement: Option<&str> = match name.as_str() {
            "attribute" => Some("in"),
            "varying" => Some(if fragment { "in" } else { "out" }),
            "gl_Color" if vertex => Some("rr_Color"),
            "gl_Color" if fragment => Some("rr_vColor"),
            "gl_SecondaryColor" if vertex => Some("rr_SecondaryColor"),
            "gl_SecondaryColor" if fragment => Some("rr_vSecondaryColor"),
            "gl_Vertex" => Some("rr_Vertex"),
            "gl_Normal" => Some("rr_Normal"),
            "gl_MultiTexCoord0" => Some("rr_MultiTexCoord0"),
            "gl_MultiTexCoord1" => Some("rr_MultiTexCoord1"),
            "gl_MultiTexCoord2" => Some("rr_MultiTexCoord2"),
            "gl_MultiTexCoord3" => Some("rr_MultiTexCoord3"),
            "gl_FogCoord" => Some("rr_FogCoord"),
            "gl_FrontColor" => Some("rr_vColor"),
            "gl_BackColor" => Some("rr_vBackColor"),
            "gl_FrontSecondaryColor" => Some("rr_vSecondaryColor"),
            "gl_BackSecondaryColor" => Some("rr_vBackSecondaryColor"),
            "gl_TexCoord" => Some("rr_TexCoord"),
            "gl_FogFragCoord" => Some("rr_FogFragCoord"),
            "gl_ClipVertex" => Some("rr_ClipVertex"),
            "gl_FragColor" => Some(if used.contains("gl_FragData") {
                "rr_FragData[0]"
            } else {
                "rr_FragColor"
            }),
            "gl_FragData" => Some("rr_FragData"),
            "ftransform" if called => Some("rr_ftransform"),
            _ => None,
        };
        if let Some(r) = replacement {
            toks[i].text = r.to_string();
            continue;
        }
        if let Some((_, new, _)) = COMPAT_UNIFORMS.iter().find(|(old, _, _)| *old == name) {
            toks[i].text = new.to_string();
            continue;
        }
        if let Some((_, new)) = TEXTURE_RENAMES.iter().find(|(old, _)| *old == name) {
            if *new == "sampler2D" || called {
                toks[i].text = new.to_string();
                match *new {
                    "rr_shadow1D" | "rr_shadow2D" | "rr_shadow2DProj" | "rr_shadow2DLod" | "rr_textureRect" => {
                        if !helpers.contains(new) {
                            helpers.push(new);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // Declarations for everything that was referenced.
    let u = |n: &str| used.contains(n);
    for (old, _, decl) in COMPAT_UNIFORMS {
        if u(old) {
            decls.push(decl.to_string());
        }
    }
    if vertex {
        if u("gl_Vertex") || u("ftransform") {
            decls.push("in vec4 rr_Vertex;".into());
        }
        if u("ftransform") {
            if !u("gl_ModelViewProjectionMatrix") {
                decls.push("uniform mat4 rr_ModelViewProjectionMatrix;".into());
            }
            decls.push("vec4 rr_ftransform() { return rr_ModelViewProjectionMatrix * rr_Vertex; }".into());
        }
        if u("gl_Color") {
            decls.push("in vec4 rr_Color;".into());
        }
        if u("gl_SecondaryColor") {
            decls.push("in vec4 rr_SecondaryColor;".into());
        }
        if u("gl_Normal") {
            decls.push("in vec3 rr_Normal;".into());
        }
        for i in 0..4 {
            if u(&format!("gl_MultiTexCoord{i}")) {
                decls.push(format!("in vec4 rr_MultiTexCoord{i};"));
            }
        }
        if u("gl_FogCoord") {
            decls.push("in float rr_FogCoord;".into());
        }
        if u("gl_ClipVertex") {
            decls.push("vec4 rr_ClipVertex;".into());
        }
    }
    let io = if fragment { "in" } else { "out" };
    if opts.texcoords > 0 && (vertex || fragment) && u("gl_TexCoord") {
        decls.push(format!("{io} vec4 rr_TexCoord[{}];", opts.texcoords.clamp(1, 8)));
    }
    if (vertex && (u("gl_FrontColor") || u("gl_BackColor"))) || (fragment && u("gl_Color")) {
        decls.push(format!("{io} vec4 rr_vColor;"));
    }
    if vertex && u("gl_BackColor") {
        decls.push("out vec4 rr_vBackColor;".into());
    }
    if (vertex && u("gl_FrontSecondaryColor")) || (fragment && u("gl_SecondaryColor")) {
        decls.push(format!("{io} vec4 rr_vSecondaryColor;"));
    }
    if u("gl_FogFragCoord") {
        decls.push(format!("{io} float rr_FogFragCoord;"));
    }
    if fragment {
        if u("gl_FragData") {
            decls.push(format!(
                "layout(location = 0) out vec4 rr_FragData[{}];",
                opts.frag_data.clamp(1, 8)
            ));
        } else if u("gl_FragColor") {
            decls.push("layout(location = 0) out vec4 rr_FragColor;".into());
        }
    }
    for h in helpers {
        decls.push(
            match h {
                "rr_shadow1D" => "vec4 rr_shadow1D(sampler1DShadow s, vec3 c) { return vec4(texture(s, c)); }",
                "rr_shadow2D" => "vec4 rr_shadow2D(sampler2DShadow s, vec3 c) { return vec4(texture(s, c)); }",
                "rr_shadow2DProj" => "vec4 rr_shadow2DProj(sampler2DShadow s, vec4 c) { return vec4(textureProj(s, c)); }",
                "rr_shadow2DLod" => "vec4 rr_shadow2DLod(sampler2DShadow s, vec3 c, float l) { return vec4(textureLod(s, c, l)); }",
                _ => "vec4 rr_textureRect(sampler2D s, vec2 c) { return texture(s, c / vec2(textureSize(s, 0))); }",
            }
            .into(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(stage: Stage) -> Options {
        Options {
            stage,
            last_vertex_stage: stage == Stage::Vertex,
            texcoords: 1,
            frag_data: 1,
            alpha_test: false,
        }
    }

    #[test]
    fn renames_vulkan_keywords() {
        let src = "#version 150\nuniform sampler2D sampler; in vec2 uv; out vec4 c;\n\
                   vec4 f(sampler2D texture2D) { return texture(texture2D, uv); }\n\
                   void main() { c = f(sampler) + texture2D(sampler, uv); }\n";
        let p = prepare(src, &opts(Stage::Fragment));
        assert!(p.source.contains("uniform sampler2D rr_id_sampler;"), "{}", p.source);
        assert!(p.source.contains("vec4 f(sampler2D rr_id_texture2D)"), "{}", p.source);
        assert!(p.source.contains("+ texture(rr_id_sampler, uv)"), "{}", p.source);
    }

    #[test]
    fn upgrades_glsl_120() {
        let src = "#version 120\nattribute vec4 pos; varying vec2 uv; uniform sampler2D texture;\n\
                   void main() { gl_FragColor = texture2D(texture, uv); }\n";
        let p = prepare(src, &opts(Stage::Fragment));
        assert!(p.source.starts_with("#version 460"));
        assert!(p.source.contains("uniform sampler2D rr_id_texture;"), "{}", p.source);
        assert!(p.source.contains("rr_FragColor = texture(rr_id_texture, uv)"), "{}", p.source);
        assert_eq!(p.renames, vec![("rr_id_texture".to_string(), "texture".to_string())]);
    }

    #[test]
    fn wraps_vertex_main_and_keeps_core_version() {
        let src = "#version 150\nin vec3 Position;\n// void main() in a comment\nvoid main(){ gl_Position = vec4(Position,1); }\n";
        let p = prepare(src, &opts(Stage::Vertex));
        assert!(p.source.starts_with("#version 150"));
        assert!(p.source.contains("void rr_user_main()"));
        assert!(p.source.contains("// void main() in a comment"));
        assert!(p.source.contains("gl_Position.y = -gl_Position.y;"));
    }

    #[test]
    fn version_defaults_to_110() {
        assert_eq!(version_of(&tokenize("void main(){}")).number, 110);
        assert_eq!(version_of(&tokenize("/* #version 300 */\n#version 330 core\n")).number, 330);
    }
}
