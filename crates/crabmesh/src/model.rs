use crate::{Facts, Texture};

#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    pub name: String,

    /// Linear RGBA.
    pub color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,

    /// One of [`Model::textures`], which `color` tints.
    pub texture: Option<usize>,
}

impl Default for Material {
    /// A white, slightly metallic look, for files that name no material.
    fn default() -> Self {
        Self { name: String::new(), color: [1.0; 4], metallic: 0.4, roughness: 0.4, texture: None }
    }
}

impl Material {
    /// For surfaces that get their colours in another way.
    pub(crate) fn matte(texture: Option<usize>) -> Self {
        Self { metallic: 0.0, roughness: 0.6, texture, ..Self::default() }
    }

    /// Plain white without a name is how files without materials arrive. Pictures may give it another colour.
    pub fn is_plain(&self) -> bool {
        self.name.is_empty() && self.color == [1.0; 4] && self.texture.is_none()
    }
}

/// Triangles that share one material.
#[derive(Debug, Clone, Default)]
pub struct Part {
    pub positions: Vec<[f32; 3]>,

    /// Absent means faceted: whoever draws it computes flat normals.
    pub normals: Option<Vec<[f32; 3]>>,

    /// Linear RGBA, which tints the material. 65535 is all of it.
    pub colors: Option<Vec<[u16; 4]>>,

    /// Where each vertex is on the texture, from its top left corner.
    pub uvs: Option<Vec<[f32; 2]>>,
    pub indices: Vec<u32>,
    pub material: usize,

    /// Built from the rods of a beam lattice, with as few triangles as will do. Only [`Simplify::To`] takes any away.
    ///
    /// [`Simplify::To`]: crate::Simplify::To
    pub lattice: bool,
}

/// All there is to a vertex. What its part doesn't hold is ignored.
#[derive(Clone, Copy)]
pub(crate) struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color: [u16; 4],
    pub uv: [f32; 2],
}

impl Default for Vertex {
    fn default() -> Self {
        Self { position: [0.0; 3], normal: [0.0; 3], color: [u16::MAX; 4], uv: [0.0; 2] }
    }
}

impl Part {
    /// One without vertices that holds the same about them.
    pub(crate) fn emptied(&self) -> Self {
        Self {
            normals: self.normals.as_ref().map(|_| Vec::new()),
            colors: self.colors.as_ref().map(|_| Vec::new()),
            uvs: self.uvs.as_ref().map(|_| Vec::new()),
            material: self.material,
            lattice: self.lattice,
            ..Self::default()
        }
    }

    /// Whether vertices of the other can go here.
    pub(crate) fn is_like(&self, other: &Self) -> bool {
        self.material == other.material
            && self.normals.is_some() == other.normals.is_some()
            && self.colors.is_some() == other.colors.is_some()
            && self.uvs.is_some() == other.uvs.is_some()
    }

    pub(crate) fn vertex(&self, i: usize) -> Vertex {
        let blank = Vertex::default();

        Vertex {
            position: self.positions[i],
            normal: self.normals.as_ref().map_or(blank.normal, |n| n[i]),
            color: self.colors.as_ref().map_or(blank.color, |c| c[i]),
            uv: self.uvs.as_ref().map_or(blank.uv, |u| u[i]),
        }
    }

    /// Returns its number.
    pub(crate) fn push(&mut self, vertex: Vertex) -> u32 {
        self.positions.push(vertex.position);
        self.normals.iter_mut().for_each(|n| n.push(vertex.normal));
        self.colors.iter_mut().for_each(|c| c.push(vertex.color));
        self.uvs.iter_mut().for_each(|u| u.push(vertex.uv));

        self.positions.len() as u32 - 1
    }

    /// Whether nothing in it has a colour of its own.
    pub(crate) fn is_plain(&self, materials: &[Material]) -> bool {
        self.colors.is_none() && materials[self.material].is_plain()
    }
}

/// For [`Part::colors`].
pub(crate) fn packed(color: [f32; 4]) -> [u16; 4] {
    color.map(|c| (c.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16)
}

#[derive(Debug, Clone, Default)]
pub struct Model {
    pub parts: Vec<Part>,
    pub materials: Vec<Material>,
    pub textures: Vec<Texture>,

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
        self.parts.iter().any(|p| p.is_plain(&self.materials))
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
