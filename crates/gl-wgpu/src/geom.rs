//! Geometry-shader conversion.
//!
//! wgpu (and naga) cannot represent geometry or tessellation stages, so shader packs
//! that ship a geometry shader are folded into the vertex stage at link time and the
//! vertex stream is expanded at draw time:
//!
//! - The geometry shader's emit loop runs once per OUTPUT slot; a `rustgl_corner`
//!   attribute (0..emits) selects which slot this vertex is, and `gl_in[i]` reads the
//!   vertex shader outputs of *this* vertex (the index expansion maps each output slot
//!   back to its input vertex).
//! - The expanded index buffer and corner stream are generated per draw (cached).
//!
//! Only statically-shaped shaders are converted: a single emit loop with an
//! unconditional `EmitVertex()` that only reads `gl_in[loop_var]`. Anything else is
//! rejected with a precise message (the pack then renders without the stage, as with
//! drivers that lack the extension, instead of mis-rendering).

/// Geometry shader input primitive mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InMode {
    Triangles,
    Points,
}

/// Geometry shader output primitive mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutMode {
    Points,
    TriangleStrip,
}

#[derive(Debug, Clone)]
pub struct GeometryInfo {
    pub in_mode: InMode,
    pub out_mode: OutMode,
    /// Vertices emitted per input primitive (static).
    pub emits: u32,
    /// Attribute locations assigned after linking.
    pub corner_attrib: u32,
    pub prim_attrib: Option<u32>,
}

pub const CORNER_VAR: &str = "rustgl_corner";
pub const PRIM_VAR: &str = "rustgl_prim";

fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let bytes: Vec<char> = src.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == '/' && i + 1 < bytes.len() && bytes[i + 1] == '*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == '*' && bytes[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push(' ');
        } else if bytes[i] == '/' && i + 1 < bytes.len() && bytes[i + 1] == '/' {
            while i < bytes.len() && bytes[i] != '\n' {
                i += 1;
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// Locates `layout(...) in;` / `layout(...) out;` and returns the layout argument text.
fn layout_decl(src: &str, which: &str) -> Option<String> {
    let mut rest = src;
    while let Some(at) = rest.find("layout") {
        let after = &rest[at + 6..];
        let open = after.find('(')?;
        let close = after[open..].find(')')? + open;
        let args = &after[open + 1..close];
        // The statement ends with the qualifier keyword; ensure no code in between.
        let tail = after[close + 1..].trim_start();
        if tail.starts_with(which) && tail[which.len()..].trim_start().starts_with(';') {
            return Some(args.to_string());
        }
        rest = &after[1..];
    }
    None
}

fn layout_arg(args: &str, key: &str) -> Option<u32> {
    let at = args.find(key)?;
    let tail = &args[at + key.len()..];
    let eq = tail.find('=')?;
    let tail = tail[eq + 1..].trim_start();
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// Result of analyzing the geometry shader body.
struct Analysis {
    /// Full `for` loop text found in main (the emit loop).
    loop_var: String,
    emits: u32,
    /// Byte offset in the body where the slot guard goes: right after the loop header.
    guard_at: usize,
}

/// Finds the single emit loop: `for (int i = 0; i < K; i++) { ... EmitVertex(); ... }`.
/// Rejects any nested control flow around `EmitVertex` (conditional emits would
/// desynchronize the static expansion).
fn analyze_body(body: &str) -> Result<Analysis, String> {
    if body.matches("EmitVertex").count() != 1 {
        return Err(format!(
            "geometry shader must emit vertices in a single loop; found {} EmitVertex calls",
            body.matches("EmitVertex").count()
        ));
    }
    let emit_at = body.find("EmitVertex").ok_or("no EmitVertex")?;
    let head = &body[..emit_at];
    let for_at = head.rfind("for").ok_or("EmitVertex outside a loop is not supported")?;
    let open = body[for_at..].find('(').ok_or("malformed for loop")?;
    let close = body[for_at + open..].find(')').ok_or("malformed for loop")? + for_at + open;
    let header = &body[for_at + open + 1..close];

    // Reject control flow between the loop header and the emit: conditional emits.
    let between = &body[close + 1..emit_at];
    let opens = between.matches('{').count();
    if opens > 1 || between.matches("if").count() > 0 {
        return Err("conditional EmitVertex is not supported".into());
    }

    // Parse `int i = 0; i < K; i++` (spacing tolerant).
    let parts: Vec<&str> = header.split(';').collect();
    if parts.len() != 3 {
        return Err(format!("unsupported emit loop header `for ({header})`"));
    }
    let init = parts[0].split('=').next_back().unwrap_or("").trim();
    if init != "0" {
        return Err("emit loop must start at 0".into());
    }
    let cond = parts[1].trim();
    let Some(lt) = cond.find('<') else {
        return Err("emit loop condition must be `i < K`".into());
    };
    let var = cond[..lt].trim().to_string();
    let bound: u32 = cond[lt + 1..]
        .trim()
        .trim_end_matches("u")
        .trim()
        .parse()
        .map_err(|_| format!("emit loop bound `{}` must be a constant", &cond[lt + 1..]))?;
    if !parts[2].replace(' ', "").contains(&format!("{var}++")) {
        return Err("emit loop must increment its variable".into());
    }

    // The loop body may only read gl_in[var] — any other subscript is cross-vertex.
    let body_start = body[close + 1..].find('{').map(|b| close + 1 + b).unwrap_or(close + 1);
    let loop_body = &body[body_start..emit_at];
    let mut search = loop_body;
    while let Some(at) = search.find("gl_in") {
        let tail = &search[at + 5..];
        let Some(ob) = tail.find('[') else { break };
        let sub = tail[ob + 1..].find(']').map(|c| tail[ob + 1..ob + 1 + c].trim());
        match sub {
            Some(s) if s == var => {}
            _ => {
                return Err(format!(
                    "geometry shader reads `gl_in[{}]`; only the loop variable `{var}` is supported",
                    sub.unwrap_or("?")
                )
                )
            }
        }
        search = &tail[ob + 1..];
    }
    Ok(Analysis { loop_var: var, emits: bound, guard_at: close + 1 })
}

fn in_mode_of(args: &str) -> Result<InMode, String> {
    for (word, mode) in [("triangles", InMode::Triangles), ("points", InMode::Points)] {
        if args.contains(word) {
            return Ok(mode);
        }
    }
    Err("only `triangles` and `points` geometry inputs are supported".into())
}

fn out_mode_of(args: &str) -> Result<OutMode, String> {
    for (word, mode) in [("triangle_strip", OutMode::TriangleStrip), ("points", OutMode::Points)] {
        if args.contains(word) {
            return Ok(mode);
        }
    }
    Err("only `points` and `triangle_strip` geometry outputs are supported".into())
}

/// Whole-word rename of `from` to `to` in `src`.
fn rename_word(src: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(at) = rest.find(from) {
        let before = rest[..at].chars().next_back();
        let after = rest[at + from.len()..].chars().next();
        let word = |c: Option<char>| !c.map(|c| c.is_alphanumeric() || c == '_').unwrap_or(false);
        if word(before) && word(after) {
            out.push_str(&rest[..at]);
            out.push_str(to);
            rest = &rest[at + from.len()..];
        } else {
            let keep = at + from.len();
            out.push_str(&rest[..keep]);
            rest = &rest[keep..];
        }
    }
    out.push_str(rest);
    out
}

/// Extracts `void main() { ... }` — returns the body and the source with main removed.
fn split_main(src: &str) -> Result<(String, String), String> {
    let mut rest = src;
    while let Some(at) = rest.find("main") {
        // Only the real definition: "void main ( ) {"
        let before = rest[..at].trim_end();
        if !before.ends_with("void") {
            rest = &rest[at + 4..];
            continue;
        }
        let after = &rest[at + 4..];
        let Some(ob) = after.find('{') else { return Err("main has no body".into()) };
        // Brace matching (no strings/braces in GLSL code).
        let mut depth = 0usize;
        let mut end = None;
        for (off, ch) in after[ob..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(ob + off);
                        break;
                    }
                }
                _ => {}
            }
        }
        let end = end.ok_or("unbalanced braces in main")?;
        let body = after[ob + 1..end].to_string();
        // Drop the leading "void" left by splitting the definition.
        let prefix = rest[..at].trim_end();
        let prefix = prefix.strip_suffix("void").unwrap_or(prefix);
        let mut without = String::new();
        without.push_str(prefix);
        without.push('\n');
        without.push_str(&after[end + 1..]);
        return Ok((body, without));
    }
    Err("no `void main()` found".into())
}

/// Converts a vertex shader + geometry shader into a combined vertex shader.
///
/// Returns the combined GLSL and the geometry metadata. `attribs_of` names the
/// `in` variables the vertex shader declares (used to leave them untouched).
pub fn convert(vs_source: &str, gs_source: &str) -> Result<(String, GeometryInfo), String> {
    let gs = strip_comments(gs_source);
    let in_args = layout_decl(&gs, "in").ok_or("geometry shader has no `layout(...) in;`")?;
    let out_args = layout_decl(&gs, "out").ok_or("geometry shader has no `layout(...) out;`")?;
    let in_mode = in_mode_of(&in_args)?;
    let out_mode = out_mode_of(&out_args)?;
    let max_vertices = layout_arg(&out_args, "max_vertices").unwrap_or(0);

    let (gs_body, gs_globals) = split_main(&gs)?;
    let analysis = analyze_body(&gs_body)?;

    // The loop count is the emit count; `max_vertices` is only a compiler cap.
    let emits = analysis.emits;
    if max_vertices != 0 && max_vertices < emits {
        return Err(format!("emit loop of {emits} exceeds max_vertices={max_vertices}"));
    }
    if in_mode == InMode::Triangles && emits > 3 {
        return Err("triangles-in geometry shaders emitting more than 3 vertices are not supported".into());
    }

    // Global declarations kept from the geometry shader: uniforms and its `out`
    // declarations (they become the combined vertex shader's outputs). The `in[]`
    // declarations are absorbed by the slot mechanism. `#version` stays with the
    // vertex shader's copy.
    let mut gs_uniforms = String::new();
    for line in gs_globals.lines() {
        let t = line.trim();
        if t.starts_with("#version") || t.is_empty() {
            continue;
        }
        // The GS stage-qualifier statements and its `in[]` declarations do not
        // exist in the combined vertex shader.
        if t.starts_with("in ") || t.starts_with("layout") {
            continue;
        }
        gs_uniforms.push_str(line);
        gs_uniforms.push('\n');
    }

    // Rename the vertex shader's own outputs out of the way of the geometry outs.
    let mut vs = vs_source.to_string();
    let mut renames: Vec<(String, String)> = Vec::new();
    for line in vs_source.lines() {
        let t = line.trim();
        let decl = t
            .strip_prefix("flat ")
            .or_else(|| t.strip_prefix("noperspective "))
            .or_else(|| t.strip_prefix("smooth "))
            .unwrap_or(t);
        if let Some(rest) = decl.strip_prefix("out ") {
            if let Some(name) = rest.split_whitespace().next_back() {
                let name = name.trim_end_matches(';').trim();
                if name != "gl_Position" {
                    renames.push((name.to_string(), format!("rustgl_vs_{name}")));
                }
            }
        }
    }
    for (from, to) in &renames {
        vs = rename_word(&vs, from, to);
    }
    // Drop the VS `out` declarations and move main aside; its body is re-emitted below.
    let (vs_body, vs_globals) = split_main(&vs)?;
    let mut vs_globals_kept = String::new();
    for line in vs_globals.lines() {
        let t = line.trim();
        if t.starts_with("out ") || (t.starts_with("flat ") && t.contains(" out ")) {
            continue;
        }
        vs_globals_kept.push_str(line);
        vs_globals_kept.push('\n');
    }

    // Transform the geometry body: guard the emit loop with the corner attribute and
    // redirect gl_in[loop_var] to this vertex's own vertex-stage outputs.
    let mut gs_transformed = gs_body.clone();
    let var = &analysis.loop_var;
    // Inject the slot guard right after the loop header, before any other rewrite
    // shifts positions.
    gs_transformed.insert_str(analysis.guard_at, &format!("if ({var} == int({CORNER_VAR})) "));
    // gl_in[var].gl_Position -> gl_Position (this vertex's), gl_in[var].<name> -> rustgl_vs_<name>
    let needle = format!("gl_in[{var}]");
    while let Some(at) = gs_transformed.find(&needle) {
        let tail = &gs_transformed[at + needle.len()..];
        let after = tail.find('.').map(|d| &tail[d + 1..]).unwrap_or("");
        let member: String = after.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        let member_len = if after.is_empty() { 0 } else { 1 + member.len() };
        let (replacement, consumed) = if member == "gl_Position" {
            ("gl_Position".to_string(), needle.len() + member_len)
        } else {
            (format!("rustgl_vs_{member}"), needle.len() + member_len)
        };
        gs_transformed.replace_range(at..at + consumed, &replacement);
    }
    // Guard every iteration except the one matching this vertex's slot.
    gs_transformed = rename_word(&gs_transformed, "EmitVertex()", " ");
    gs_transformed = rename_word(&gs_transformed, "EndPrimitive()", " ");
    gs_transformed = rename_word(&gs_transformed, "gl_PrimitiveIDIn", &format!("int({PRIM_VAR})"));

    let prim_index = (emits, matches!(out_mode, OutMode::TriangleStrip));
    let indices_per_prim = match prim_index {
        (_, true) => 3 * emits.saturating_sub(2).max(0),
        (_, false) => emits,
    };

    // The combined vertex shader runs once per OUTPUT slot: gl_VertexID no longer
    // identifies the input vertex, so route it through an attribute.
    let vs_body = rename_word(&vs_body, "gl_VertexID", "int(rustgl_vertex)");

    let combined = format!(
        "{vs_globals_kept}\n{gs_uniforms}\n\
        // Geometry conversion: the vertex shader runs once per output slot.\n\
        in uint {CORNER_VAR};\n\
        in uint {PRIM_VAR};\n\
        in uint rustgl_vertex;\n\
        void rustgl_vs_main() {{\n{vs_body}\n}}\n\
        void main() {{\n\
            rustgl_vs_main();\n\
{gs_transformed}\
        }}\n"
    );

    let info = GeometryInfo {
        in_mode,
        out_mode,
        emits,
        corner_attrib: 0,
        prim_attrib: None,
    };
    let _ = indices_per_prim; // recomputed at draw time from the same rule
    Ok((combined, info))
}

/// Indices-per-input-primitive the draw expansion produces.
pub fn indices_per_prim(info: &GeometryInfo) -> u32 {
    match info.out_mode {
        OutMode::Points => info.emits,
        OutMode::TriangleStrip => 3 * info.emits.saturating_sub(2).max(0),
    }
}


