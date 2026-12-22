//! Lowering GL primitive modes, primitive restart and provoking-vertex rules to what wgpu has.

use wgpu::PrimitiveTopology as Topology;

use crate::consts as gl;

/// The wgpu topology a mode is drawn with once lowered.
pub fn topology(mode: u32, flat: bool) -> Option<Topology> {
    Some(match mode {
        gl::POINTS => Topology::PointList,
        gl::LINES | gl::LINE_LOOP => Topology::LineList,
        gl::LINE_STRIP => {
            if flat {
                Topology::LineList
            } else {
                Topology::LineStrip
            }
        }
        gl::TRIANGLE_STRIP => {
            if flat {
                Topology::TriangleList
            } else {
                Topology::TriangleStrip
            }
        }
        gl::TRIANGLES | gl::TRIANGLE_FAN | gl::QUADS | gl::QUAD_STRIP | gl::POLYGON => Topology::TriangleList,
        _ => return None,
    })
}

/// Whether indices can be used as they are (no rewriting needed).
pub fn is_native(mode: u32, flat: bool) -> bool {
    match mode {
        gl::POINTS => true,
        gl::LINES | gl::TRIANGLES | gl::LINE_STRIP | gl::TRIANGLE_STRIP => !flat,
        _ => false,
    }
}

/// Rewrites one restart-free run of vertices. With `flat`, triangles are rotated so GL's
/// provoking vertex (the last one) comes first, which is what Vulkan and WebGPU use.
pub fn lower(mode: u32, v: &[u32], flat: bool, out: &mut Vec<u32>) {
    let n = v.len();
    let tri = |a: u32, b: u32, c: u32, out: &mut Vec<u32>| {
        // `c` is GL's provoking vertex.
        if flat {
            out.extend_from_slice(&[c, a, b]);
        } else {
            out.extend_from_slice(&[a, b, c]);
        }
    };
    let line = |a: u32, b: u32, out: &mut Vec<u32>| {
        if flat {
            out.extend_from_slice(&[b, a]);
        } else {
            out.extend_from_slice(&[a, b]);
        }
    };
    match mode {
        gl::POINTS => out.extend_from_slice(v),
        gl::LINES => v.chunks_exact(2).for_each(|p| line(p[0], p[1], out)),
        gl::LINE_STRIP => {
            if flat {
                v.windows(2).for_each(|p| line(p[0], p[1], out));
            } else {
                out.extend_from_slice(v);
            }
        }
        gl::LINE_LOOP => {
            if n >= 2 {
                v.windows(2).for_each(|p| line(p[0], p[1], out));
                line(v[n - 1], v[0], out);
            }
        }
        gl::TRIANGLES => v.chunks_exact(3).for_each(|t| tri(t[0], t[1], t[2], out)),
        gl::TRIANGLE_STRIP => {
            if flat {
                for i in 0..n.saturating_sub(2) {
                    if i % 2 == 0 {
                        tri(v[i], v[i + 1], v[i + 2], out);
                    } else {
                        tri(v[i + 1], v[i], v[i + 2], out);
                    }
                }
            } else {
                out.extend_from_slice(v);
            }
        }
        gl::TRIANGLE_FAN => {
            for i in 1..n.saturating_sub(1) {
                tri(v[0], v[i], v[i + 1], out);
            }
        }
        gl::POLYGON => {
            // Polygons take their flat color from the first vertex, which already leads.
            for i in 1..n.saturating_sub(1) {
                out.extend_from_slice(&[v[0], v[i], v[i + 1]]);
            }
        }
        gl::QUADS => {
            for q in v.chunks_exact(4) {
                if flat {
                    tri(q[0], q[1], q[3], out);
                    tri(q[1], q[2], q[3], out);
                } else {
                    out.extend_from_slice(&[q[0], q[1], q[2], q[0], q[2], q[3]]);
                }
            }
        }
        gl::QUAD_STRIP => {
            for i in (0..n.saturating_sub(3)).step_by(2) {
                let (a, b, c, d) = (v[i], v[i + 1], v[i + 3], v[i + 2]);
                tri(a, b, c, out);
                if flat {
                    out.extend_from_slice(&[c, d, a]);
                } else {
                    out.extend_from_slice(&[a, c, d]);
                }
            }
        }
        _ => {}
    }
}

/// Splits at `restart` and lowers each run.
pub fn lower_segments(mode: u32, indices: &[u32], restart: Option<u32>, flat: bool) -> Vec<u32> {
    let mut out = Vec::with_capacity(indices.len() * 3 / 2);
    match restart {
        Some(r) => {
            for run in indices.split(|&i| i == r) {
                lower(mode, run, flat, &mut out);
            }
        }
        None => lower(mode, indices, flat, &mut out),
    }
    out
}

pub fn index_size(ty: u32) -> Option<usize> {
    Some(match ty {
        gl::UNSIGNED_BYTE => 1,
        gl::UNSIGNED_SHORT => 2,
        gl::UNSIGNED_INT => 4,
        _ => return None,
    })
}

pub fn read_indices(data: &[u8], ty: u32) -> Vec<u32> {
    match ty {
        gl::UNSIGNED_BYTE => data.iter().map(|&b| b as u32).collect(),
        gl::UNSIGNED_SHORT => data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]) as u32).collect(),
        _ => data.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
    }
}

/// Packs indices into the narrowest wgpu index format.
pub fn pack(indices: &[u32]) -> (Vec<u8>, wgpu::IndexFormat) {
    let narrow = indices.iter().all(|&i| i < 0xFFFF);
    if narrow {
        let data = indices.iter().flat_map(|&i| (i as u16).to_le_bytes()).collect();
        (data, wgpu::IndexFormat::Uint16)
    } else {
        let data = indices.iter().flat_map(|&i| i.to_le_bytes()).collect();
        (data, wgpu::IndexFormat::Uint32)
    }
}

/// Largest index, ignoring the restart value.
pub fn max_index(indices: &[u32], restart: Option<u32>) -> Option<u32> {
    indices.iter().copied().filter(|&i| Some(i) != restart).max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quads_and_fans() {
        let mut out = Vec::new();
        lower(gl::QUADS, &[0, 1, 2, 3, 4, 5, 6, 7], false, &mut out);
        assert_eq!(out, [0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7]);
        assert_eq!(lower_segments(gl::TRIANGLE_FAN, &[0, 1, 2, 3], None, false), [0, 1, 2, 0, 2, 3]);
    }

    #[test]
    fn restart_splits_runs() {
        assert_eq!(lower_segments(gl::LINE_LOOP, &[0, 1, 2, 99, 3, 4], Some(99), false), [0, 1, 1, 2, 2, 0, 3, 4, 4, 3]);
    }

    #[test]
    fn flat_rotates_last_vertex_first() {
        assert_eq!(lower_segments(gl::TRIANGLE_STRIP, &[0, 1, 2, 3], None, true), [2, 0, 1, 3, 2, 1]);
        assert_eq!(lower_segments(gl::QUADS, &[0, 1, 2, 3], None, true), [3, 0, 1, 3, 1, 2]);
    }
}
