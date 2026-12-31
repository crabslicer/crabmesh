use std::collections::HashMap;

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
                let mut out = vec![0; part.indices.len()];
                let len = match &part.normals {
                    None => simplify(&mut out, &part.indices, &part.positions, goal, error, options, None),
                    Some(normals) => {
                        let vertices: Vec<_> = part.positions.iter().zip(normals).map(|(p, n)| Shaded(*p, *n)).collect();
                        simplify_with_attributes(
                            &mut out, &part.indices, &vertices, &[0.5; 3], None, goal, error, options, None,
                        )
                    }
                };
                out.truncate(len);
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
    // Adding zero turns -0.0 into 0.0, which are equal but have different bits.
    let bits = |v: [f32; 3]| v.map(|c| (c + 0.0).to_bits());
    let mut seen = HashMap::with_capacity(part.positions.len() / 4);
    let mut remap = Vec::with_capacity(part.positions.len());
    let mut kept = 0;
    for i in 0..part.positions.len() {
        let key = (bits(part.positions[i]), part.normals.as_ref().map(|n| bits(n[i])));
        let index = *seen.entry(key).or_insert(kept);
        if index == kept {
            part.positions[kept as usize] = part.positions[i];
            if let Some(n) = &mut part.normals {
                n[kept as usize] = n[i];
            }
            kept += 1;
        }
        remap.push(index);
    }
    part.positions.truncate(kept as usize);
    if let Some(n) = &mut part.normals {
        n.truncate(kept as usize);
    }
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
    let apply = |old: &[[f32; 3]]| {
        let mut new = vec![[0.0; 3]; used];
        for (v, &to) in old.iter().zip(&remap) {
            if to != u32::MAX {
                new[to as usize] = *v;
            }
        }
        new
    };
    part.positions = apply(&part.positions);
    part.normals = part.normals.as_deref().map(apply);
    part.indices = ordered.iter().map(|&i| remap[i as usize]).collect();
}
