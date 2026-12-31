//! OBJ, read as a stream. Only its points and normals stay in memory, since any later face may refer to them.
//!
//! Geometry, normals and MTL base colours. Texture coordinates and texture images are ignored.

use std::collections::HashMap;

use crate::{
    Facts, Material, Model, Result, Simplify,
    blocks::Blocks,
    err,
    model::{srgb_to_linear, usable},
    polygon::triangulate,
};

pub fn parse(bytes: &[u8], mtl: Option<&[u8]>) -> Result<Model> {
    let mut reader = Reader::new(Simplify::None, mtl);
    reader.push(bytes)?;
    reader.finish()
}

/// A point, and perhaps a normal.
type Corner = (u32, Option<u32>);

/// Feed it the file in pieces of any size, then call `finish`.
pub struct Reader {
    /// The start of a line whose end hasn't arrived yet.
    pending: Vec<u8>,
    /// Lines that end in a backslash, until the one that doesn't.
    joined: String,
    materials: Vec<Material>,
    by_name: HashMap<String, usize>,
    /// The current one.
    material: usize,
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    /// One part per (material, has normals), so a file that mixes both keeps the normals it has.
    part_of: HashMap<(usize, bool), usize>,
    /// For each part, how many corners it has and how many of those have a normal that leans over 35° away from
    /// their own triangle.
    leaning: Vec<(usize, usize)>,
    seen: HashMap<(u32, Corner), u32>,
    blocks: Blocks,
}

impl Reader {
    /// `simplify` must be what is later passed to [`Model::optimize`], which finishes the job.
    pub fn new(simplify: Simplify, mtl: Option<&[u8]>) -> Self {
        Self::with(Blocks::new(simplify), mtl)
    }

    /// Reads the facts and keeps no triangles. End with [`finish_facts`](Self::finish_facts).
    pub fn facts_only() -> Self {
        Self::with(Blocks::only_measure(), None)
    }

    fn with(blocks: Blocks, mtl: Option<&[u8]>) -> Self {
        let mut materials = vec![Material::default()];
        materials.extend(mtl.map(parse_mtl).unwrap_or_default());
        Self {
            pending: Vec::new(),
            joined: String::new(),
            by_name: materials.iter().enumerate().skip(1).map(|(i, m)| (m.name.clone(), i)).collect(),
            materials,
            material: 0,
            positions: Vec::new(),
            normals: Vec::new(),
            part_of: HashMap::new(),
            leaning: Vec::new(),
            seen: HashMap::new(),
            blocks,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<()> {
        // Large input is handled in slices, so `pending` stays small whatever the caller sends.
        for piece in bytes.chunks(1 << 16) {
            let end = piece.iter().rposition(|b| matches!(b, b'\n' | b'\r')).map_or(0, |i| i + 1);
            self.pending.extend_from_slice(&piece[..end]);
            if end > 0 {
                self.lines()?;
            }
            self.pending.extend_from_slice(&piece[end..]);
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<Model> {
        self.lines()?;
        if self.blocks.only_measures() {
            return err("this reader only measures, and has no model to give");
        }
        let mut model = self.blocks.finish(self.materials);
        // Many exporters write one averaged normal per vertex, which smears light across every sharp edge.
        // When over 2% of the normals disagree with the shape, drop them: faceted looks right, like an STL.
        for (part, (corners, leaning)) in model.parts.iter_mut().zip(self.leaning) {
            if leaning * 50 > corners {
                part.normals = None;
            }
        }
        Ok(model)
    }

    pub fn finish_facts(mut self) -> Result<Facts> {
        self.lines()?;
        if self.blocks.measure.triangles() == 0 {
            return err("the file contains no triangles");
        }
        Ok(self.blocks.facts())
    }

    /// Reads what is pending, which must be whole lines.
    fn lines(&mut self) -> Result<()> {
        let mut pending = std::mem::take(&mut self.pending);
        for raw in String::from_utf8_lossy(&pending).split(['\n', '\r']) {
            // A trailing backslash continues the statement on the next line.
            if let Some(head) = raw.strip_suffix('\\') {
                self.joined.push_str(head);
                self.joined.push(' ');
            } else if self.joined.is_empty() {
                self.line(raw)?;
            } else if !raw.is_empty() {
                // An empty one is the LF of a CRLF.
                let whole = std::mem::take(&mut self.joined) + raw;
                self.line(&whole)?;
            }
        }
        pending.clear();
        self.pending = pending;
        Ok(())
    }

    fn line(&mut self, line: &str) -> Result<()> {
        let mut words = line.split_ascii_whitespace();
        match words.next() {
            Some("v") => self.positions.push(vec3(&mut words)?),
            Some("vn") => self.normals.push(vec3(&mut words)?),
            Some("usemtl") => {
                let name = words.collect::<Vec<_>>().join(" ");
                self.material = self.by_name.get(&name).copied().unwrap_or(0);
            }
            Some("f") => {
                let corners = words.take_while(|w| !w.starts_with('#')).map(|word| {
                    let mut refs = word.split('/');
                    let v = resolve(refs.next().unwrap_or(""), self.positions.len())?;
                    let n = match refs.nth(1) {
                        Some(n) if !n.is_empty() => Some(resolve(n, self.normals.len())?),
                        _ => None,
                    };
                    Ok((v, n))
                });
                let face = corners.collect::<Result<Vec<Corner>>>()?;
                self.face(&face);
            }
            _ => {}
        }
        Ok(())
    }

    fn face(&mut self, face: &[Corner]) {
        if face.len() < 3 || !face.iter().all(|(v, _)| usable(&self.positions[*v as usize])) {
            return;
        }
        let has_normals = face.iter().all(|(_, n)| n.is_some());
        let part = if self.blocks.only_measures() {
            0
        } else {
            *self.part_of.entry((self.material, has_normals)).or_insert_with(|| {
                self.blocks.add_part(self.material, has_normals)
            })
        };
        let triangle = |reader: &mut Self, corners: [usize; 3]| {
            reader.triangle(part, corners.map(|i| (face[i].0, face[i].1.filter(|_| has_normals))));
        };
        if face.len() == 3 {
            return triangle(self, [0, 1, 2]);
        }
        let points: Vec<_> = face.iter().map(|(v, _)| self.positions[*v as usize]).collect();
        triangulate(&points).into_iter().for_each(|t| triangle(self, t));
    }

    fn triangle(&mut self, part: usize, corners: [Corner; 3]) {
        let points = corners.map(|(v, _)| self.positions[v as usize]);
        self.blocks.measure.triangle(points);
        if self.blocks.only_measures() {
            return;
        }
        let [a, b, c] = points;
        let face = unit(cross(sub(b, a), sub(c, a)));
        if self.leaning.len() <= part {
            self.leaning.resize(part + 1, (0, 0));
        }
        let (count, leaning) = &mut self.leaning[part];
        *count += 3;
        let corners = corners.map(|corner| {
            let normal = corner.1.map(|n| unit(self.normals[n as usize]));
            if let Some(n) = normal {
                let lean = n[0] * face[0] + n[1] * face[1] + n[2] * face[2];
                *leaning += (face != [0.0; 3] && lean.abs() < 0.819) as usize;
            }
            let add = || self.blocks.vertex(part, self.positions[corner.0 as usize], normal);
            *self.seen.entry((part as u32, corner)).or_insert_with(add)
        });
        if self.blocks.triangle(part, corners) {
            self.seen.clear();
        }
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[(i + 1) % 3] * b[(i + 2) % 3] - a[(i + 2) % 3] * b[(i + 1) % 3])
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let len = v.iter().map(|c| c * c).sum::<f32>().sqrt();
    if len > 0.0 && len.is_finite() { v.map(|c| c / len) } else { [0.0; 3] }
}

fn vec3<'a>(words: &mut impl Iterator<Item = &'a str>) -> Result<[f32; 3]> {
    let mut v = [0f32; 3];
    for c in &mut v {
        match words.next().and_then(|w| w.parse().ok()) {
            Some(x) => *c = x,
            None => return err("the OBJ has an unreadable vertex"),
        }
    }
    Ok(v)
}

/// OBJ counts from 1; negative numbers count back from the latest entry.
fn resolve(word: &str, len: usize) -> Result<u32> {
    let index = match word.parse::<i64>() {
        Ok(i) if i > 0 => i - 1,
        Ok(i) if i < 0 => len as i64 + i,
        _ => return err("the OBJ has an unreadable face"),
    };
    if index < 0 || index >= len as i64 || index > u32::MAX as i64 {
        return err("the OBJ has a face that refers to a missing vertex or normal");
    }
    Ok(index as u32)
}

fn parse_mtl(bytes: &[u8]) -> Vec<Material> {
    let mut out: Vec<Material> = Vec::new();
    for line in String::from_utf8_lossy(bytes).split(['\n', '\r']) {
        let mut words = line.split_ascii_whitespace();
        let key = words.next().unwrap_or("");
        if key == "newmtl" {
            let name = words.collect::<Vec<_>>().join(" ");
            out.push(Material { name, color: [0.8, 0.8, 0.8, 1.0], metallic: 0.0, roughness: 0.6 });
            continue;
        }
        let Some(m) = out.last_mut() else { continue };
        let mut unit = || words.next().and_then(|w| w.parse::<f32>().ok()).filter(|x| x.is_finite());
        match key {
            "Kd" => {
                if let (Some(r), Some(g), Some(b)) = (unit(), unit(), unit()) {
                    // MTL doesn't define a colour space; exporters write what the user picked, so sRGB.
                    let linear = [r, g, b].map(|c| srgb_to_linear(c.clamp(0.0, 1.0)));
                    m.color[..3].copy_from_slice(&linear);
                }
            }
            "d" => m.color[3] = unit().unwrap_or(1.0).clamp(0.0, 1.0),
            "Tr" => m.color[3] = 1.0 - unit().unwrap_or(0.0).clamp(0.0, 1.0),
            "Pm" => m.metallic = unit().unwrap_or(0.0).clamp(0.0, 1.0),
            "Pr" => m.roughness = unit().unwrap_or(0.6).clamp(0.0, 1.0),
            _ => {}
        }
    }
    out
}
