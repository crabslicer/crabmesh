use crate::Facts;

#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    pub name: String,
    /// Linear RGBA.
    pub color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
}

impl Default for Material {
    /// A white, slightly metallic look, for files that name no material.
    fn default() -> Self {
        Self { name: String::new(), color: [1.0; 4], metallic: 0.4, roughness: 0.4 }
    }
}

impl Material {
    /// Plain white without a name is how files without materials arrive. Pictures may give it another colour.
    pub fn is_plain(&self) -> bool {
        self.name.is_empty() && self.color == [1.0; 4]
    }
}

/// Triangles that share one material.
#[derive(Debug, Clone, Default)]
pub struct Part {
    pub positions: Vec<[f32; 3]>,
    /// Absent means faceted: whoever draws it computes flat normals.
    pub normals: Option<Vec<[f32; 3]>>,
    pub indices: Vec<u32>,
    pub material: usize,
    /// Built from the rods of a beam lattice, with as few triangles as will do. Only [`Simplify::To`] takes any away.
    ///
    /// [`Simplify::To`]: crate::Simplify::To
    pub lattice: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Model {
    pub parts: Vec<Part>,
    pub materials: Vec<Material>,
    /// What the file held. Simplifying the model doesn't change these.
    pub facts: Facts,
}

impl Model {
    pub fn triangle_count(&self) -> usize {
        self.parts.iter().map(|p| p.indices.len() / 3).sum()
    }

    pub fn vertex_count(&self) -> usize {
        self.parts.iter().map(|p| p.positions.len()).sum()
    }

    /// Whether any of it lacks a colour of its own, so that `RenderOptions::color` makes a difference.
    pub fn takes_color(&self) -> bool {
        self.parts.iter().any(|p| self.materials[p.material].is_plain())
    }

    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        bounds(self.parts.iter().flat_map(|p| &p.positions))
    }

    pub fn center(&mut self) {
        let (min, max) = self.bounds();
        let c: [f32; 3] = std::array::from_fn(|i| min[i] * 0.5 + max[i] * 0.5);
        for p in self.parts.iter_mut().flat_map(|p| &mut p.positions) {
            *p = std::array::from_fn(|i| p[i] - c[i]);
        }
    }

    /// Turn a Z-up model (CAD, 3D printing) into glTF's Y-up.
    pub fn z_up_to_y_up(&mut self) {
        self.facts.size.swap(1, 2);
        for part in &mut self.parts {
            for v in part.positions.iter_mut().chain(part.normals.iter_mut().flatten()) {
                *v = [v[0], v[2], -v[1]];
            }
        }
    }
}

pub(crate) fn bounds<'a>(points: impl Iterator<Item = &'a [f32; 3]>) -> ([f32; 3], [f32; 3]) {
    points.fold(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]), |(lo, hi), p| {
        (std::array::from_fn(|i| lo[i].min(p[i])), std::array::from_fn(|i| hi[i].max(p[i])))
    })
}

/// Coordinates beyond this overflow f32 once squared in the simplifier and the renderer.
pub(crate) fn usable(p: &[f32; 3]) -> bool {
    p.iter().all(|c| c.abs() < 1e15)
}

pub(crate) fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
