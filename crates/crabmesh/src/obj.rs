//! OBJ, read as a stream. Only its points and normals stay in memory, since any later face may refer to them.
//!
//! Geometry, normals, the colours that some programs add to points, and base colours and images from an MTL.

use std::collections::HashMap;

use crate::{
    Facts, Material, Model, Part, Result, Simplify, Texture, Wrap,
    blocks::Blocks,
    err,
    model::{Vertex, packed, srgb_to_linear, usable},
    polygon::triangulate,
};

pub fn parse(bytes: &[u8], mtl: Option<&[u8]>) -> Result<Model> {
    let mut reader = Reader::new(Simplify::None, mtl);
    reader.push(bytes)?;

    reader.finish()
}

/// A point, a normal and a place on the texture; [`NONE`] for what it lacks.
type Corner = [u32; 3];

const NONE: u32 = u32::MAX;

/// An image that a material wants.
struct Wanted {
    material: usize,
    path: String,
    scale: [f32; 2],
    offset: [f32; 2],
    clamp: bool,
    image: Option<Texture>,
}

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

    /// Empty unless the file gives points a colour.
    colors: Vec<[u16; 4]>,

    /// Empty unless a material has an image.
    uvs: Vec<[f32; 2]>,
    wanted: Vec<Wanted>,

    /// One part per (material, has normals, has a place on the texture), so a file that mixes keeps what it has.
    part_of: HashMap<(usize, bool, bool), usize>,

    /// The material of what has its colour from the points.
    painted: Option<usize>,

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
        let (named, wanted) = mtl.map(parse_mtl).unwrap_or_default();
        materials.extend(named);

        Self {
            pending: Vec::new(),
            joined: String::new(),
            by_name: materials.iter().enumerate().skip(1).map(|(i, m)| (m.name.clone(), i)).collect(),
            materials,
            material: 0,
            positions: Vec::new(),
            normals: Vec::new(),
            colors: Vec::new(),
            uvs: Vec::new(),
            wanted,
            painted: None,
            part_of: HashMap::new(),
            leaning: Vec::new(),
            seen: HashMap::new(),
            blocks,
        }
    }

    /// The files that the MTL names as images, as it writes them.
    pub fn images(&self) -> Vec<String> {
        self.wanted.iter().map(|w| w.path.clone()).collect()
    }

    /// Gives it one of those, at any time before `finish`. Without a match for the whole name, that of the file will do.
    /// Returns whether it was wanted, and is a PNG or JPEG.
    pub fn add_image(&mut self, name: &str, data: Vec<u8>) -> bool {
        let file = |path: &str| path.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
        let exact = self.wanted.iter().any(|w| w.path == name);
        let fits = |w: &&mut Wanted| if exact { w.path == name } else { file(&w.path) == file(name) };
        let mut wanted = self.wanted.iter_mut().filter(fits).peekable();
        let Some(image) = wanted.peek().and_then(|_| Texture::new(data)) else { return false };
        wanted.for_each(|w| w.image = Some(image.clone()));

        true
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

        for wanted in self.wanted {
            let Some(image) = wanted.image else { continue };
            let material = &mut model.materials[wanted.material];

            // Programs differ in whether this colour tints the image. Most write it without meaning to.
            material.color = [1.0, 1.0, 1.0, material.color[3]];
            material.texture = Some(model.textures.len());

            let wrap = if wanted.clamp { Wrap::Clamp } else { Wrap::Repeat };
            model.textures.push(Texture { wrap: [wrap; 2], ..image });

            // OBJ counts from the bottom.
            let place = |uv: [f32; 2]| [0, 1].map(|i| uv[i] * wanted.scale[i] + wanted.offset[i]);
            let parts = model.parts.iter_mut().filter(|p| p.material == wanted.material);

            for uv in parts.flat_map(|p| p.uvs.iter_mut().flatten()) {
                let [u, v] = place(*uv);
                *uv = [u, 1.0 - v];
            }
        }

        for part in &mut model.parts {
            if model.materials[part.material].texture.is_none() {
                part.uvs = None;
            }
        }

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
            Some("v") => {
                self.positions.push(vec3(&mut words)?);

                // Three more numbers are a colour. A single one is a weight, for curves.
                let color: Vec<f32> = words.map_while(|w| w.parse().ok()).take(4).collect();

                if let [r, g, b, ..] = color[..] {
                    let color = [r, g, b].map(|c: f32| srgb_to_linear(c.clamp(0.0, 1.0)));
                    self.colors.resize(self.positions.len() - 1, [u16::MAX; 4]);
                    self.colors.push(packed([color[0], color[1], color[2], 1.0]));
                }
            }

            Some("vt") if !self.wanted.is_empty() => {
                let mut next = || words.next().and_then(|w| w.parse::<f32>().ok()).filter(|c| c.is_finite());
                self.uvs.push([next().unwrap_or(0.0), next().unwrap_or(0.0)]);
            }

            Some("vn") => self.normals.push(vec3(&mut words)?),
            Some("usemtl") => {
                let name = words.collect::<Vec<_>>().join(" ");
                self.material = self.by_name.get(&name).copied().unwrap_or(0);
            }

            Some("f") => {
                let corners = words.take_while(|w| !w.starts_with('#')).map(|word| {
                    let mut refs = word.split('/');
                    let v = resolve(refs.next().unwrap_or(""), self.positions.len())?;

                    // The model is fine without its image.
                    let t = resolve(refs.next().unwrap_or(""), self.uvs.len()).unwrap_or(NONE);

                    let n = match refs.next() {
                        Some(n) if !n.is_empty() => resolve(n, self.normals.len())?,
                        _ => NONE,
                    };

                    Ok([v, n, t])
                });

                let face = corners.collect::<Result<Vec<Corner>>>()?;
                self.face(&face);
            }

            _ => {}
        }

        Ok(())
    }

    fn face(&mut self, face: &[Corner]) {
        if face.len() < 3 || !face.iter().all(|c| usable(&self.positions[c[0] as usize])) {
            return;
        }

        let has_normals = face.iter().all(|c| c[1] != NONE);
        let has_uvs = face.iter().all(|c| c[2] != NONE) && self.wanted.iter().any(|w| w.material == self.material);

        let part = if self.blocks.only_measures() {
            0
        } else {
            let colored = self.material == 0 && !self.colors.is_empty();
            let material = if colored { self.painted() } else { self.material };

            *self.part_of.entry((material, has_normals, has_uvs)).or_insert_with(|| {
                self.blocks.add_part(Part {
                    material,
                    normals: has_normals.then(Vec::new),
                    colors: colored.then(Vec::new),
                    uvs: has_uvs.then(Vec::new),
                    ..Part::default()
                })
            })
        };

        let triangle = |reader: &mut Self, corners: [usize; 3]| {
            let or_none = |has, i| if has { i } else { NONE };
            let corners = corners.map(|i| face[i]).map(|[v, n, t]| [v, or_none(has_normals, n), or_none(has_uvs, t)]);
            reader.triangle(part, corners);
        };

        if face.len() == 3 {
            return triangle(self, [0, 1, 2]);
        }

        let points: Vec<_> = face.iter().map(|c| self.positions[c[0] as usize]).collect();
        triangulate(&points).into_iter().for_each(|t| triangle(self, t));
    }

    fn painted(&mut self) -> usize {
        *self.painted.get_or_insert_with(|| {
            self.materials.push(Material::matte(None));

            self.materials.len() - 1
        })
    }

    fn triangle(&mut self, part: usize, corners: [Corner; 3]) {
        let points = corners.map(|c| self.positions[c[0] as usize]);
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
            let [v, n, t] = corner.map(|i| i as usize);
            let normal = self.normals.get(n).copied().map(unit);

            if let Some(n) = normal {
                let lean = n[0] * face[0] + n[1] * face[1] + n[2] * face[2];
                *leaning += (face != [0.0; 3] && lean.abs() < 0.819) as usize;
            }

            let blank = Vertex::default();

            let add = || {
                self.blocks.vertex(part, Vertex {
                    position: self.positions[v],
                    normal: normal.unwrap_or_default(),
                    color: self.colors.get(v).copied().unwrap_or(blank.color),
                    uv: self.uvs.get(t).copied().unwrap_or(blank.uv),
                })
            };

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
        return err("the OBJ has a face that refers to something missing");
    }

    Ok(index as u32)
}

/// Materials are counted from 1 in what they want, after the default one.
fn parse_mtl(bytes: &[u8]) -> (Vec<Material>, Vec<Wanted>) {
    let mut out: Vec<Material> = Vec::new();
    let mut wanted: Vec<Wanted> = Vec::new();

    for line in String::from_utf8_lossy(bytes).split(['\n', '\r']) {
        let mut words = line.split_ascii_whitespace();
        let key = words.next().unwrap_or("");

        if key == "newmtl" {
            let name = words.collect::<Vec<_>>().join(" ");
            out.push(Material { name, color: [0.8, 0.8, 0.8, 1.0], ..Material::matte(None) });
            continue;
        }

        let material = out.len();
        let Some(m) = out.last_mut() else { continue };

        if key == "map_Kd" {
            wanted.retain(|w| w.material != material);
            wanted.extend(image(line, material));
            continue;
        }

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

    (out, wanted)
}

/// `map_Kd -s 2 2 -clamp on wood grain.png`
fn image(line: &str, material: usize) -> Option<Wanted> {
    fn word(text: &str) -> (&str, &str) {
        let text = text.trim();

        text.split_at(text.find(|c: char| c.is_ascii_whitespace()).unwrap_or(text.len()))
    }

    let mut out =
        Wanted { material, path: String::new(), scale: [1.0; 2], offset: [0.0; 2], clamp: false, image: None };

    let (_, mut rest) = word(line);

    loop {
        let (option, after) = word(rest);

        // How many values each has. Vectors may leave out their last ones.
        let most = match option {
            "-s" | "-o" | "-t" => 3,
            "-mm" => 2,
            "-blendu" | "-blendv" | "-cc" | "-clamp" | "-texres" | "-boost" | "-bm" | "-imfchan" | "-type" => 1,
            _ => break,
        };

        rest = after;

        for i in 0..most {
            let (value, after) = word(rest);
            let number = value.parse::<f32>().ok().filter(|n| n.is_finite());

            if number.is_none() && (most == 3 || after.is_empty()) {
                break;
            }

            match (option, i, number) {
                ("-s", 0..2, Some(n)) => out.scale[i] = n,
                ("-o", 0..2, Some(n)) => out.offset[i] = n,
                ("-clamp", ..) => out.clamp = value == "on",
                _ => {}
            }

            rest = after;
        }
    }

    out.path = rest.trim().to_owned();

    (!out.path.is_empty()).then_some(out)
}
