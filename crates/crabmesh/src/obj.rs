use std::collections::HashMap;

use crate::{Material, Model, Part, Result, err, model::usable};

/// Geometry, normals and MTL base colours. Texture coordinates and texture images are ignored.
pub fn parse(bytes: &[u8], mtl: Option<&[u8]>) -> Result<Model> {
    let mut materials = vec![Material::default()];
    materials.extend(mtl.map(parse_mtl).unwrap_or_default());
    let by_name: HashMap<String, usize> =
        materials.iter().enumerate().skip(1).map(|(i, m)| (m.name.clone(), i)).collect();

    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    // One builder per (material, has normals), so a file that mixes both keeps the normals it has.
    let mut parts: Vec<Builder> = Vec::new();
    let mut part_of: HashMap<(usize, bool), usize> = HashMap::new();
    let mut material = 0;
    let mut face: Vec<(usize, Option<usize>)> = Vec::new();

    let text = String::from_utf8_lossy(bytes);
    let mut joined = String::new();
    for raw in text.split(['\n', '\r']) {
        // A trailing backslash continues the statement on the next line.
        if let Some(head) = raw.strip_suffix('\\') {
            joined.push_str(head);
            joined.push(' ');
            continue;
        }
        let whole;
        let line = if joined.is_empty() {
            raw
        } else if raw.is_empty() {
            continue; // the LF of a CRLF
        } else {
            joined.push_str(raw);
            whole = std::mem::take(&mut joined);
            &whole
        };

        let mut words = line.split_ascii_whitespace();
        match words.next() {
            Some("v") => positions.push(vec3(&mut words)?),
            Some("vn") => normals.push(vec3(&mut words)?),
            Some("usemtl") => {
                let name = words.collect::<Vec<_>>().join(" ");
                material = by_name.get(&name).copied().unwrap_or(0);
            }
            Some("f") => {
                face.clear();
                for word in words.take_while(|w| !w.starts_with('#')) {
                    let mut refs = word.split('/');
                    let v = resolve(refs.next().unwrap_or(""), positions.len())?;
                    let n = match refs.nth(1) {
                        Some(n) if !n.is_empty() => Some(resolve(n, normals.len())?),
                        _ => None,
                    };
                    face.push((v, n));
                }
                if face.len() < 3 || !face.iter().all(|(v, _)| usable(&positions[*v])) {
                    continue;
                }
                let has_normals = face.iter().all(|(_, n)| n.is_some());
                let part = *part_of.entry((material, has_normals)).or_insert_with(|| {
                    parts.push(Builder::new(material, has_normals));
                    parts.len() - 1
                });
                for i in 1..face.len() - 1 {
                    parts[part].triangle([face[0], face[i], face[i + 1]], &positions, &normals);
                }
            }
            _ => {}
        }
    }
    let parts: Vec<Part> = parts.into_iter().map(Builder::finish).collect();
    let source_triangles = parts.iter().map(|p| p.indices.len() / 3).sum();
    Ok(Model { parts, materials, source_triangles })
}

struct Builder {
    part: Part,
    seen: HashMap<(usize, Option<usize>), u32>,
    /// Corners whose normal leans over 35° away from their own triangle.
    leaning: usize,
}

impl Builder {
    fn new(material: usize, normals: bool) -> Self {
        Self { part: Part { material, normals: normals.then(Vec::new), ..Part::default() }, seen: HashMap::new(), leaning: 0 }
    }

    fn triangle(&mut self, corners: [(usize, Option<usize>); 3], positions: &[[f32; 3]], normals: &[[f32; 3]]) {
        let [a, b, c] = corners.map(|(v, _)| positions[v]);
        let face = unit(cross(sub(b, a), sub(c, a)));
        for (v, n) in corners {
            let part = &mut self.part;
            let n = n.filter(|_| part.normals.is_some());
            if let Some(n) = n.map(|n| unit(normals[n])) {
                let lean = n[0] * face[0] + n[1] * face[1] + n[2] * face[2];
                self.leaning += (face != [0.0; 3] && lean.abs() < 0.819) as usize;
            }
            let index = *self.seen.entry((v, n)).or_insert_with(|| {
                part.positions.push(positions[v]);
                if let (Some(out), Some(n)) = (&mut part.normals, n) {
                    out.push(unit(normals[n]));
                }
                part.positions.len() as u32 - 1
            });
            part.indices.push(index);
        }
    }

    /// Many exporters write one averaged normal per vertex, which smears light across every sharp edge.
    /// When over 2% of the normals disagree with the shape, drop them: faceted looks right, like an STL.
    fn finish(mut self) -> Part {
        if self.leaning * 50 > self.part.indices.len() {
            self.part.normals = None;
        }
        self.part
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
fn resolve(word: &str, len: usize) -> Result<usize> {
    let index = match word.parse::<i64>() {
        Ok(i) if i > 0 => i - 1,
        Ok(i) if i < 0 => len as i64 + i,
        _ => return err("the OBJ has an unreadable face"),
    };
    if index < 0 || index >= len as i64 {
        return err("the OBJ has a face that refers to a missing vertex or normal");
    }
    Ok(index as usize)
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

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
