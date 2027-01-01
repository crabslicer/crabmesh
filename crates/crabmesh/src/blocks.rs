//! Simplifies a model while it is read, so that all of its triangles are never in memory at once.

use meshopt_rs::simplify::SimplificationOptions;

use crate::{
    Facts, Material, Model, Part, Simplify,
    facts::Measure,
    model::Vertex,
    optimize::{simplified, weld},
};

/// Triangles collected before they are simplified. Bounds the peak: the simplifier needs roughly
/// 100 bytes per triangle it works on.
const BLOCK: usize = 500_000;
/// How far that first pass may move the surface, relative to the model. Small, since only the final
/// pass sees the whole model and can judge where detail matters.
const BLOCK_ERROR: f32 = 0.001;

pub(crate) struct Blocks {
    pub measure: Measure,

    /// Share of triangles to keep per block; `None` keeps everything.
    ratio: Option<f32>,
    only_measure: bool,

    /// What is being collected, and what is left of earlier blocks. Both have the same parts in the same order.
    block: Vec<Part>,
    done: Vec<Part>,

    /// One for each kind that lattices need.
    lattices: Vec<Part>,
    triangles: usize,
    flushed: bool,
}

impl Blocks {
    /// `simplify` must be what is later passed to [`Model::optimize`], which finishes the job.
    pub fn new(simplify: Simplify) -> Self {
        // Leave the final pass some triangles to choose from.
        let ratio = match simplify {
            Simplify::None => None,
            // Anything that fills a block is in the largest tier, which keeps 20%.
            Simplify::Auto => Some(0.25),
            Simplify::To { ratio, .. } => Some(ratio * 1.25).filter(|r| *r < 1.0),
        };

        Self {
            measure: Measure::default(),
            ratio,
            only_measure: false,
            block: Vec::new(),
            done: Vec::new(),
            lattices: Vec::new(),
            triangles: 0,
            flushed: false,
        }
    }

    /// Keeps no geometry.
    pub fn only_measure() -> Self {
        Self { only_measure: true, ..Self::new(Simplify::None) }
    }

    pub fn only_measures(&self) -> bool {
        self.only_measure
    }

    /// The number of a new part, for vertices like those of `part`.
    pub fn add_part(&mut self, part: Part) -> usize {
        self.block.push(part.clone());
        self.done.push(part);

        self.block.len() - 1
    }

    /// Returns the number of the vertex, which is valid until the next flush.
    pub fn vertex(&mut self, part: usize, vertex: Vertex) -> u32 {
        self.block[part].push(vertex)
    }

    /// When this returns true the vertices are gone, and have to be added again for the next triangles.
    pub fn triangle(&mut self, part: usize, corners: [u32; 3]) -> bool {
        self.block[part].indices.extend(corners);
        self.triangles += 1;

        let full = self.ratio.is_some() && self.triangles >= BLOCK;

        if full {
            self.flush();
        }

        full
    }

    /// Where a lattice like this goes. It isn't simplified, so there is no need for blocks.
    pub fn lattice(&mut self, part: Part) -> &mut Part {
        let at = self.lattices.iter().position(|p| p.is_like(&part)).unwrap_or_else(|| {
            self.lattices.push(Part { lattice: true, ..part });

            self.lattices.len() - 1
        });

        &mut self.lattices[at]
    }

    pub fn finish(mut self, materials: Vec<Material>) -> Model {
        if self.flushed {
            self.flush();
        } else {
            self.block.iter_mut().for_each(drop_flat_normals);
            self.done = self.block;
        }

        self.done.append(&mut self.lattices);

        Model { parts: self.done, materials, textures: Vec::new(), facts: self.measure.finish() }
    }

    pub fn facts(&self) -> Facts {
        self.measure.finish()
    }

    /// Simplify the block and move what is left of it to `done`.
    fn flush(&mut self) {
        let extent = self.measure.extent().into_iter().fold(0.0, f32::max);

        for i in 0..self.block.len() {
            let empty = self.block[i].emptied();
            let mut part = std::mem::replace(&mut self.block[i], empty);

            if part.indices.is_empty() {
                continue;
            }

            let had_normals = part.normals.is_some();
            drop_flat_normals(&mut part);

            let to = if had_normals && part.normals.is_none() { self.flat_part(&part) } else { i };
            self.simplify(&part, to, extent);
        }

        self.triangles = 0;
        self.flushed = true;
    }

    fn flat_part(&mut self, part: &Part) -> usize {
        let found = self.done.iter().position(|p| p.is_like(part));

        found.unwrap_or_else(|| self.add_part(part.emptied()))
    }

    fn simplify(&mut self, part: &Part, to: usize, extent: f32) {
        // The border is where it meets other blocks and other parts, so it has to stay exactly as it is.
        let options = SimplificationOptions::SimplifyLockBorder | SimplificationOptions::SimplifyErrorAbsolute;
        let goal = (part.indices.len() as f32 / 3.0 * self.ratio.unwrap_or(1.0)) as usize * 3;
        let kept = simplified(part, goal, extent * BLOCK_ERROR, options, true);

        // Something tiny can collapse entirely; better to keep it as it was.
        let kept = if kept.is_empty() { &part.indices } else { &kept };

        let done = &mut self.done[to];
        let mut remap = vec![u32::MAX; part.positions.len()];

        for &i in kept {
            let to = &mut remap[i as usize];

            if *to == u32::MAX {
                *to = done.push(part.vertex(i as usize));
            }

            done.indices.push(*to);
        }
    }
}

/// When all corners of each triangle have the same normal, that is how the model looks without them too. They would
/// keep it from being simplified, since they set every triangle apart from its neighbours.
fn drop_flat_normals(part: &mut Part) {
    let Some(normals) = &part.normals else { return };

    let flat = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| normals[i as usize]);

        a == b && b == c
    };

    if part.indices.as_chunks::<3>().0.iter().all(flat) {
        part.normals = None;
        weld(part);
    }
}
