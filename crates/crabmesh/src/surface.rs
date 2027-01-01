//! What a mesh doesn't say outright: which edges are sharp, and how curved surfaces would be shaded.

use std::collections::HashMap;

use crate::Model;
use crate::render::{V3, add, cross, dot, normalize, scale, sub};

/// Faces that meet at more than 35° form a corner; at less, they approximate a curve.
const SMOOTH: f32 = 0.819;

pub(crate) struct Edge {
    pub ends: [V3; 2],

    /// A corner, the border of an open surface, or where more than two faces meet.
    pub sharp: bool,
}

/// All triangles as numbers into one list of distinct points, across parts and split vertices alike.
struct Topology {
    points: Vec<V3>,
    triangles: Vec<[u32; 3]>,

    /// Unit length, or zero for a triangle without area.
    normals: Vec<V3>,
}

impl Topology {
    fn new(model: &Model) -> Self {
        let mut points = Vec::new();
        let mut triangles = Vec::with_capacity(model.triangle_count());
        let mut seen: HashMap<[u32; 3], u32> = HashMap::new();

        for part in &model.parts {
            let ids: Vec<u32> = part
                .positions
                .iter()
                .map(|p| {
                    *seen.entry(p.map(|c| (c + 0.0).to_bits())).or_insert_with(|| {
                        points.push(*p);

                        points.len() as u32 - 1
                    })
                })
                .collect();

            triangles.extend(part.indices.as_chunks::<3>().0.iter().map(|t| t.map(|i| ids[i as usize])));
        }

        let normals = triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| points[i as usize]);

                normalize(cross(normalize(sub(b, a)), normalize(sub(c, a))))
            })
            .collect();

        Self { points, triangles, normals }
    }
}

/// Every edge once.
pub(crate) fn edges(model: &Model) -> Vec<Edge> {
    let mesh = Topology::new(model);
    let mut sides: Vec<(u32, u32, u32)> = Vec::with_capacity(mesh.triangles.len() * 3);

    for (id, &[a, b, c]) in mesh.triangles.iter().enumerate() {
        let sides_of = [(a, b), (b, c), (c, a)].into_iter().filter(|(a, b)| a != b);
        sides.extend(sides_of.map(|(a, b)| (a.min(b), a.max(b), id as u32)));
    }

    sides.sort_unstable();

    sides
        .chunk_by(|x, y| (x.0, x.1) == (y.0, y.1))
        .map(|group| {
            let normal = |i: usize| mesh.normals[group[i].2 as usize];

            // Not the sign: neighbours wound in opposite directions can still lie flat.
            let flat = || normal(0) == [0.0; 3] || normal(1) == [0.0; 3] || dot(normal(0), normal(1)).abs() >= SMOOTH;

            Edge {
                ends: [mesh.points[group[0].0 as usize], mesh.points[group[0].1 as usize]],
                sharp: group.len() != 2 || !flat(),
            }
        })
        .collect()
}

/// A normal for each corner of each triangle, averaged over the neighbours that continue the same surface.
pub(crate) fn smooth_normals(model: &Model) -> Vec<[V3; 3]> {
    /// Enough for any real surface, and keeps a point shared by a million triangles from taking for ever.
    const NEIGHBOURS: usize = 64;

    let mesh = Topology::new(model);

    // The triangles around each point, one after the other, and where each point's begin.
    let mut starts = vec![0u32; mesh.points.len() + 1];

    for &i in mesh.triangles.as_flattened() {
        starts[i as usize + 1] += 1;
    }

    for i in 1..starts.len() {
        starts[i] += starts[i - 1];
    }

    let mut next = starts.clone();
    let mut around = vec![0u32; mesh.triangles.len() * 3];

    for (id, t) in mesh.triangles.iter().enumerate() {
        for &i in t {
            around[next[i as usize] as usize] = id as u32;
            next[i as usize] += 1;
        }
    }

    // Weighing by the angle at the corner makes the result independent of how a surface is cut up.
    let angle = |id: u32, point: u32| {
        let t = mesh.triangles[id as usize];
        let at = t.iter().position(|&i| i == point).unwrap_or(0);
        let [p, a, b] = [0, 1, 2].map(|i| mesh.points[t[(at + i) % 3] as usize]);

        dot(normalize(sub(a, p)), normalize(sub(b, p))).clamp(-1.0, 1.0).acos()
    };

    mesh.triangles
        .iter()
        .zip(&mesh.normals)
        .map(|(t, &own)| {
            t.map(|point| {
                let near = &around[starts[point as usize] as usize..starts[point as usize + 1] as usize];

                let sum = near
                    .iter()
                    .take(NEIGHBOURS)
                    .map(|&id| (id, mesh.normals[id as usize]))
                    .filter(|(_, n)| dot(*n, own) >= SMOOTH)
                    .fold([0.0; 3], |sum, (id, n)| add(sum, scale(n, angle(id, point))));

                if dot(sum, sum) > 1e-12 { normalize(sum) } else { own }
            })
        })
        .collect()
}
