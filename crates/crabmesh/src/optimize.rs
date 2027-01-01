use std::collections::HashMap;
use std::hash::Hash;

use meshopt_rs::simplify::{SimplificationOptions, simplify, simplify_with_attributes};
use meshopt_rs::vertex::Vertex;
use meshopt_rs::vertex::{cache::optimize_vertex_cache_strip, fetch::optimize_vertex_fetch_remap};

use crate::{Model, Part};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Simplify {
    /// By size: untouched below 1k triangles, 50% up to 50k, then 20%.
    Auto,
    None,

    /// Keep about `ratio` of the triangles, moving the surface at most `error` × the model's size.
    To { ratio: f32, error: f32 },
}

/// Lets the simplifier keep shading intact as well as shape.
struct Shaded([f32; 3], [f32; 3]);

impl Vertex<3> for Shaded {
    fn pos(&self) -> [f32; 3] {
        self.0
    }

    fn attrs(&self) -> [f32; 3] {
        self.1
    }
}

/// Normal, colour roughly as the eye sees it, and place on the texture.
struct Detailed([f32; 3], [f32; 8]);

impl Vertex<8> for Detailed {
    fn pos(&self) -> [f32; 3] {
        self.0
    }

    fn attrs(&self) -> [f32; 8] {
        self.1
    }
}

/// How much the surface counts for: that a texture moves by 1% of its size is as bad as that a colour changes by 10%.
const SHADING: f32 = 0.5;
const COLOR: f32 = 0.5;
const TEXTURE: f32 = 5.0;

/// The triangles that are left. `rough` is for the first pass over a part of the model, which hardly moves the surface:
/// it leaves normals to the last pass, and is no stricter about colours than that one is.
pub(crate) fn simplified(
    part: &Part,
    goal: usize,
    error: f32,
    options: SimplificationOptions,
    rough: bool,
) -> Vec<u32> {
    let mut out = vec![0; part.indices.len()];
    let normals = part.normals.as_ref().filter(|_| !rough);

    let len = if part.colors.is_some() || part.uvs.is_some() {
        let vertices: Vec<_> = (0..part.positions.len())
            .map(|i| {
                let v = part.vertex(i);
                let [r, g, b, _] = v.color.map(|c| (c as f32 / 65535.0).sqrt());
                let [x, y, z] = v.normal;

                Detailed(v.position, [x, y, z, r, g, b, v.uv[0], v.uv[1]])
            })
            .collect();

        let less = if rough { 0.05 } else { 1.0 };
        let [n, c, t] = [if rough { 0.0 } else { SHADING }, COLOR * less, TEXTURE * less];
        let weights = [n, n, n, c, c, c, t, t];

        simplify_with_attributes(&mut out, &part.indices, &vertices, &weights, None, goal, error, options, None)
    } else if let Some(normals) = normals {
        let vertices: Vec<_> = part.positions.iter().zip(normals).map(|(p, n)| Shaded(*p, *n)).collect();

        simplify_with_attributes(&mut out, &part.indices, &vertices, &[SHADING; 3], None, goal, error, options, None)
    } else {
        simplify(&mut out, &part.indices, &part.positions, goal, error, options, None)
    };

    out.truncate(len);

    out
}

impl Model {
    /// Weld, simplify and reorder for compression.
    pub fn optimize(&mut self, level: Simplify) {
        for part in &mut self.parts {
            weld(part);
        }

        // Lattices are left out of the reckoning: they are never simplified on the way in.
        let lattices: usize = self.parts.iter().filter(|p| p.lattice).map(|p| p.indices.len() / 3).sum();
        let triangles = self.facts.triangles.saturating_sub(lattices);

        let target = match (level, triangles) {
            (Simplify::None, _) | (Simplify::Auto, ..1000) => None,
            (Simplify::Auto, ..=50_000) => Some((0.5, 0.01)),
            (Simplify::Auto, _) => Some((0.2, 0.05)),
            (Simplify::To { ratio, error }, _) => Some((ratio.clamp(0.0, 1.0), error.max(0.0))),
        };

        // Parts meet along their borders, and moving those independently would open cracks.
        let options = if self.parts.len() > 1 {
            SimplificationOptions::SimplifyLockBorder
        } else {
            SimplificationOptions::empty()
        };

        // An STL may already be partly simplified; the ratio is of what the file held.
        let left = triangles as f32 / self.triangle_count().saturating_sub(lattices).max(1) as f32;

        for part in &mut self.parts {
            let left = if part.lattice { 1.0 } else { left };

            if let Some((ratio, error)) = target.filter(|_| !part.lattice || matches!(level, Simplify::To { .. })) {
                let goal = ((part.indices.len() as f32 / 3.0 * ratio * left) as usize * 3).min(part.indices.len());
                let out = simplified(part, goal, error, options, false);

                // A tiny part can collapse entirely; better to keep it as it was.
                if !out.is_empty() {
                    part.indices = out;
                }
            }

            reorder(part);
        }

        self.parts.retain(|p| !p.indices.is_empty());
    }
}

/// Merge identical vertices, and drop the triangles that collapses.
pub(crate) fn weld(part: &mut Part) {
    // Most have few of these, and there can be millions: the table should hold no more than it must.
    if part.colors.is_some() || part.uvs.is_some() {
        weld_by(part, |v| (bits(v.position), bits(v.normal), v.color, bits(v.uv)));
    } else if part.normals.is_some() {
        weld_by(part, |v| (bits(v.position), bits(v.normal)));
    } else {
        weld_by(part, |v| bits(v.position));
    }
}

/// Adding zero turns -0.0 into 0.0, which are equal but have different bits.
fn bits<const N: usize>(v: [f32; N]) -> [u32; N] {
    v.map(|c| (c + 0.0).to_bits())
}

fn weld_by<K: Hash + Eq>(part: &mut Part, key: impl Fn(crate::model::Vertex) -> K) {
    let mut seen = HashMap::with_capacity(part.positions.len() / 4);
    let mut remap = Vec::with_capacity(part.positions.len());
    let mut kept = 0;

    for i in 0..part.positions.len() {
        let index = *seen.entry(key(part.vertex(i))).or_insert(kept);

        if index == kept {
            let to = kept as usize;
            part.positions[to] = part.positions[i];
            part.normals.iter_mut().for_each(|n| n[to] = n[i]);
            part.colors.iter_mut().for_each(|c| c[to] = c[i]);
            part.uvs.iter_mut().for_each(|u| u[to] = u[i]);
            kept += 1;
        }

        remap.push(index);
    }

    let kept = kept as usize;
    part.positions.truncate(kept);
    part.normals.iter_mut().for_each(|n| n.truncate(kept));
    part.colors.iter_mut().for_each(|c| c.truncate(kept));
    part.uvs.iter_mut().for_each(|u| u.truncate(kept));

    let p = &part.positions;

    part.indices = part
        .indices
        .chunks_exact(3)
        .map(|t| [remap[t[0] as usize], remap[t[1] as usize], remap[t[2] as usize]])
        .filter(|&[a, b, c]| {
            let [a, b, c] = [p[a as usize], p[b as usize], p[c as usize]];

            a != b && b != c && a != c
        })
        .flatten()
        .collect();
}

/// Order triangles and vertices so neighbours sit together, and drop unused vertices.
fn reorder(part: &mut Part) {
    let mut ordered = vec![0; part.indices.len()];
    optimize_vertex_cache_strip(&mut ordered, &part.indices, part.positions.len());

    let mut remap = vec![u32::MAX; part.positions.len()];
    let used = optimize_vertex_fetch_remap(&mut remap, &ordered);
    part.positions = moved(&part.positions, &remap, used);
    part.normals = part.normals.as_ref().map(|n| moved(n, &remap, used));
    part.colors = part.colors.as_ref().map(|c| moved(c, &remap, used));
    part.uvs = part.uvs.as_ref().map(|u| moved(u, &remap, used));
    part.indices = ordered.iter().map(|&i| remap[i as usize]).collect();
}

fn moved<T: Copy + Default>(old: &[T], remap: &[u32], used: usize) -> Vec<T> {
    let mut new = vec![T::default(); used];

    for (v, &to) in old.iter().zip(remap) {
        if to != u32::MAX {
            new[to as usize] = *v;
        }
    }

    new
}
