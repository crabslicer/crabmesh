use serde_json::{Value, json};

use crate::{
    Facts, Material, Model, Part, Result, Texture, Wrap, err, meshopt,
    model::{bounds, packed, usable},
    texture::MOST_IN_ALL,
};

const MAGIC: u32 = 0x4654_6C67;
const JSON_CHUNK: u32 = 0x4E4F_534A;
const BIN_CHUNK: u32 = 0x004E_4942;

const BYTE: u64 = 5120;
const UNSIGNED_BYTE: u64 = 5121;
const SHORT: u64 = 5122;
const UNSIGNED_SHORT: u64 = 5123;
const UNSIGNED_INT: u64 = 5125;
const FLOAT: u64 = 5126;

const NEAREST: u64 = 9728;

/// 14 bits per axis, as gltf-transform does: 0.006% of the model's size.
const POSITION_STEPS: f32 = 16383.0;

// ---------------------------------------------------------------------------------------------- write

/// Write a GLB. `compress` uses KHR_mesh_quantization + EXT_meshopt_compression, which three.js and
/// model-viewer read; without it the file is plain core glTF that anything reads.
pub fn write(model: &Model, compress: bool) -> Vec<u8> {
    let mut w = Writer::default();
    let mut primitives = Vec::new();

    let (min, max) = model.bounds();
    let extent = (0..3).map(|i| max[i] - min[i]).fold(0.0, f32::max);
    let scale = if extent > 0.0 { extent / POSITION_STEPS } else { 1.0 };

    for part in &model.parts {
        let mut attributes = json!({});

        if compress {
            let quantized: Vec<[u16; 3]> = part
                .positions
                .iter()
                .map(|p| std::array::from_fn(|i| ((p[i] - min[i]) / scale).round().clamp(0.0, POSITION_STEPS) as u16))
                .collect();

            let rows: Vec<[u8; 8]> = quantized.iter().map(|p| row([p[0], p[1], p[2], 0].map(u16::to_le_bytes))).collect();
            let lo: [u16; 3] = std::array::from_fn(|i| quantized.iter().map(|p| p[i]).min().unwrap_or(0));
            let hi: [u16; 3] = std::array::from_fn(|i| quantized.iter().map(|p| p[i]).max().unwrap_or(0));
            let view = w.meshopt_view(meshopt::encode_vertices(&rows), rows.len(), 8, "ATTRIBUTES");

            attributes["POSITION"] = w.accessor(json!({
                "bufferView": view, "componentType": UNSIGNED_SHORT, "count": rows.len(), "type": "VEC3",
                "min": lo, "max": hi,
            }));

            if let Some(normals) = &part.normals {
                // 10 bits spread over 16: smooth enough to shade, and the repeated low bits compress away.
                let q = |c: f32| ((c * 511.0).round() * (32767.0 / 511.0)) as i16;

                let rows: Vec<[u8; 8]> = normals
                    .iter()
                    .map(|n| unit(*n))
                    .map(|n| row([q(n[0]), q(n[1]), q(n[2]), 0].map(i16::to_le_bytes)))
                    .collect();

                let view = w.meshopt_view(meshopt::encode_vertices(&rows), rows.len(), 8, "ATTRIBUTES");

                attributes["NORMAL"] = w.accessor(json!({
                    "bufferView": view, "componentType": SHORT, "normalized": true, "count": rows.len(), "type": "VEC3",
                }));
            }
        } else {
            let (lo, hi) = bounds(part.positions.iter());
            let view = w.view(part.positions.as_flattened().iter().flat_map(|c| c.to_le_bytes()), 34962);

            attributes["POSITION"] = w.accessor(json!({
                "bufferView": view, "componentType": FLOAT, "count": part.positions.len(), "type": "VEC3",
                "min": lo, "max": hi,
            }));

            if let Some(normals) = &part.normals {
                let view = w.view(normals.iter().flat_map(|n| unit(*n)).flat_map(f32::to_le_bytes), 34962);

                attributes["NORMAL"] = w.accessor(json!({
                    "bufferView": view, "componentType": FLOAT, "count": normals.len(), "type": "VEC3",
                }));
            }
        }

        if let Some(colors) = &part.colors {
            attributes["COLOR_0"] = w.vertices(colors, compress, u16::to_le_bytes, json!({
                "componentType": UNSIGNED_SHORT, "normalized": true, "type": "VEC4",
            }));
        }

        if let Some(uvs) = &part.uvs {
            // Repeated images go beyond the range that whole numbers can have.
            let inside = uvs.as_flattened().iter().all(|c| (0.0..=1.0).contains(c));

            attributes["TEXCOORD_0"] = if inside {
                let whole: Vec<_> = uvs.iter().map(|uv| uv.map(|c| (c * 65535.0 + 0.5) as u16)).collect();

                w.vertices(&whole, compress, u16::to_le_bytes, json!({
                    "componentType": UNSIGNED_SHORT, "normalized": true, "type": "VEC2",
                }))
            } else {
                w.vertices(uvs, compress, f32::to_le_bytes, json!({ "componentType": FLOAT, "type": "VEC2" }))
            };
        }

        // 65535 itself is reserved for primitive restart.
        let (component, size) = if part.positions.len() <= 65535 { (UNSIGNED_SHORT, 2) } else { (UNSIGNED_INT, 4) };

        let view = if compress {
            let data = meshopt::encode_indices(&part.indices, part.positions.len());

            w.meshopt_view(data, part.indices.len(), size, "TRIANGLES")
        } else {
            w.view(part.indices.iter().flat_map(|i| i.to_le_bytes().into_iter().take(size)), 34963)
        };

        let indices = w.accessor(json!({
            "bufferView": view, "componentType": component, "count": part.indices.len(), "type": "SCALAR",
        }));

        primitives.push(json!({ "attributes": attributes, "indices": indices, "material": part.material }));
    }

    let materials: Vec<Value> = model
        .materials
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut out = json!({ "pbrMetallicRoughness": {
                "baseColorFactor": m.color, "metallicFactor": m.metallic, "roughnessFactor": m.roughness,
            }});

            if !m.name.is_empty() {
                out["name"] = json!(m.name);
            }

            let texture = m.texture.map(|t| &model.textures[t]);

            if let Some(texture) = m.texture {
                out["pbrMetallicRoughness"]["baseColorTexture"] = json!({ "index": texture });
            }

            let fades = |p: &Part| p.colors.as_ref().is_some_and(|c| c.iter().any(|c| c[3] < u16::MAX));

            if m.color[3] < 1.0
                || texture.is_some_and(|t| t.transparent)
                || model.parts.iter().any(|p| p.material == i && fades(p))
            {
                out["alphaMode"] = json!("BLEND");
            }

            out
        })
        .collect();

    // The same image can cover surfaces in different ways.
    let mut seen: Vec<(&[u8], usize)> = Vec::new();
    let (mut images, mut samplers, mut textures) = (Vec::new(), Vec::new(), Vec::new());

    for texture in &model.textures {
        let data = texture.data();

        let source = seen.iter().find(|(other, _)| std::ptr::eq(*other, data)).map(|(_, i)| *i).unwrap_or_else(|| {
            let (offset, len) = w.append(data.iter().copied());
            w.views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": len }));
            images.push(json!({ "bufferView": w.views.len() - 1, "mimeType": texture.mime() }));
            seen.push((data, images.len() - 1));

            images.len() - 1
        });

        let [s, t] = texture.wrap.map(|wrap| match wrap {
            Wrap::Repeat => 10497,
            Wrap::Mirror => 33648,
            Wrap::Clamp => 33071,
        });

        let sampler = json!({
            "wrapS": s, "wrapT": t, "minFilter": 9987, "magFilter": if texture.nearest { NEAREST } else { 9729 },
        });

        let sampler = samplers.iter().position(|other| *other == sampler).unwrap_or_else(|| {
            samplers.push(sampler);

            samplers.len() - 1
        });

        textures.push(json!({ "source": source, "sampler": sampler }));
    }

    let mut node = json!({ "mesh": 0 });
    let mut buffers = vec![json!({ "byteLength": w.bin.len() })];

    let mut doc = json!({
        "asset": { "version": "2.0", "generator": concat!("crabmesh ", env!("CARGO_PKG_VERSION")) },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "meshes": [{ "primitives": primitives }],
        "materials": materials,
        "accessors": w.accessors,
        "bufferViews": w.views,
    });

    if !textures.is_empty() {
        doc["textures"] = json!(textures);
        doc["images"] = json!(images);
        doc["samplers"] = json!(samplers);
    }

    if compress {
        node["translation"] = json!(min);
        node["scale"] = json!([scale, scale, scale]);

        // The spec wants uncompressed views to live in a buffer; marked as a fallback, it needs no data.
        buffers.push(json!({
            "byteLength": w.fallback_len, "extensions": { "EXT_meshopt_compression": { "fallback": true } },
        }));

        let extensions = json!(["KHR_mesh_quantization", "EXT_meshopt_compression"]);
        doc["extensionsUsed"] = extensions.clone();
        doc["extensionsRequired"] = extensions;
    }

    doc["nodes"] = json!([node]);
    doc["buffers"] = json!(buffers);

    let mut text = doc.to_string().into_bytes();
    text.resize(text.len().next_multiple_of(4), b' ');

    let total = 12 + 8 + text.len() + 8 + w.bin.len();
    let mut out = Vec::with_capacity(total);

    for word in [MAGIC, 2, total as u32, text.len() as u32, JSON_CHUNK] {
        out.extend(word.to_le_bytes());
    }

    out.extend(text);

    for word in [w.bin.len() as u32, BIN_CHUNK] {
        out.extend(word.to_le_bytes());
    }

    out.extend(w.bin);

    out
}

fn row(parts: [[u8; 2]; 4]) -> [u8; 8] {
    std::array::from_fn(|i| parts[i / 2][i % 2])
}

fn unit(n: [f32; 3]) -> [f32; 3] {
    let len = n.iter().map(|c| c * c).sum::<f32>().sqrt();

    if len > 0.0 && len.is_finite() { n.map(|c| c / len) } else { [0.0, 1.0, 0.0] }
}

#[derive(Default)]
struct Writer {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
    fallback_len: usize,
}

impl Writer {
    fn accessor(&mut self, accessor: Value) -> Value {
        self.accessors.push(accessor);

        json!(self.accessors.len() - 1)
    }

    fn append(&mut self, data: impl IntoIterator<Item = u8>) -> (usize, usize) {
        let offset = self.bin.len();
        self.bin.extend(data);

        let len = self.bin.len() - offset;
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);

        (offset, len)
    }

    fn view(&mut self, data: impl IntoIterator<Item = u8>, target: u32) -> usize {
        let (offset, len) = self.append(data);
        self.views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": len, "target": target }));

        self.views.len() - 1
    }

    /// Anything whose bytes per vertex add up to a multiple of four.
    fn vertices<T: Copy, const N: usize, const B: usize>(
        &mut self,
        rows: &[[T; N]],
        compress: bool,
        bytes: impl Fn(T) -> [u8; B],
        mut accessor: Value,
    ) -> Value {
        // The compressor wants to know the size of a row when it is built.
        let row = |at: usize, i: usize| bytes(rows[at][i / B])[i % B];
        accessor["count"] = json!(rows.len());

        accessor["bufferView"] = json!(match N * B {
            size if !compress => self.view((0..rows.len()).flat_map(|r| (0..size).map(move |i| (r, i))).map(|(r, i)| row(r, i)), 34962),
            4 => {
                let rows: Vec<[u8; 4]> = (0..rows.len()).map(|r| std::array::from_fn(|i| row(r, i))).collect();

                self.meshopt_view(meshopt::encode_vertices(&rows), rows.len(), 4, "ATTRIBUTES")
            }

            _ => {
                let rows: Vec<[u8; 8]> = (0..rows.len()).map(|r| std::array::from_fn(|i| row(r, i))).collect();

                self.meshopt_view(meshopt::encode_vertices(&rows), rows.len(), 8, "ATTRIBUTES")
            }
        });

        self.accessor(accessor)
    }

    fn meshopt_view(&mut self, data: Vec<u8>, count: usize, stride: usize, mode: &str) -> usize {
        let (offset, len) = self.append(data);
        let attributes = mode == "ATTRIBUTES";

        let mut view = json!({
            "buffer": 1, "byteOffset": self.fallback_len, "byteLength": count * stride,
            "target": if attributes { 34962 } else { 34963 },
            "extensions": { "EXT_meshopt_compression": {
                "buffer": 0, "byteOffset": offset, "byteLength": len, "byteStride": stride, "count": count, "mode": mode,
            }},
        });

        if attributes {
            view["byteStride"] = json!(stride);
        }

        self.fallback_len += (count * stride).next_multiple_of(4);
        self.views.push(view);

        self.views.len() - 1
    }
}

// ----------------------------------------------------------------------------------------------- read

/// Read the triangles of a GLB, compressed or not, with their colours and the PNG and JPEG images that give them.
/// Other textures, skins and animation are ignored: this exists to draw thumbnails.
pub fn read(bytes: &[u8]) -> Result<Model> {
    let word = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));

    if word(0) != Some(MAGIC) || word(4) != Some(2) {
        return err("not a GLB file (glTF 2.0)");
    }

    let (mut doc, mut bin) = (None, &[][..]);
    let mut at = 12;

    while let (Some(len), Some(kind)) = (word(at), word(at + 4)) {
        let Some(chunk) = bytes.get(at + 8..).and_then(|b| b.get(..len as usize)) else {
            return err("the GLB is truncated");
        };

        match kind {
            JSON_CHUNK => doc = serde_json::from_slice::<Value>(chunk).ok(),
            BIN_CHUNK => bin = chunk,
            _ => {}
        }

        at += 8 + len as usize;
    }

    let Some(doc) = doc else { return err("the GLB has no readable JSON") };

    let mut reader = Reader { doc: &doc, bin, views: Default::default(), parts: Vec::new(), visited: 0 };
    let scene = &doc["scenes"][index(&doc["scene"]).unwrap_or(0)];

    for node in scene["nodes"].as_array().into_iter().flatten().filter_map(index) {
        reader.node(node, &IDENTITY, 0)?;
    }

    let mut textures = Vec::new();
    let mut pixels = 0;
    let mut seen = std::collections::HashMap::new();
    let mut materials: Vec<Material> = Vec::new();

    for m in doc["materials"].as_array().into_iter().flatten() {
        let opaque = m["alphaMode"].as_str().unwrap_or("OPAQUE") == "OPAQUE";

        let texture = index(&m["pbrMetallicRoughness"]["baseColorTexture"]["index"]).and_then(|id| {
            *seen.entry((id, opaque)).or_insert_with(|| {
                let texture = reader.texture(id)?;
                pixels += texture.pixels;

                if pixels > MOST_IN_ALL {
                    return None;
                }

                textures.push(Texture { transparent: texture.transparent && !opaque, ..texture });

                Some(textures.len() - 1)
            })
        });

        materials.push(Material { texture, ..material(m) });
    }

    let fallback = materials.len();
    materials.push(Material { metallic: 1.0, roughness: 1.0, ..Material::default() }); // glTF's defaults
    for part in &mut reader.parts {
        part.material = part.material.min(fallback);
    }

    let mut model = Model { parts: reader.parts, materials, textures, facts: Facts::default() };
    model.facts = Facts::of(&model);

    Ok(model)
}

fn index(v: &Value) -> Option<usize> {
    v.as_u64().map(|v| v as usize)
}

fn floats<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let list = v.as_array().filter(|a| a.len() == N)?;

    Some(std::array::from_fn(|i| list[i].as_f64().unwrap_or(0.0)))
}

fn material(m: &Value) -> Material {
    let pbr = &m["pbrMetallicRoughness"];
    let mut color = floats::<4>(&pbr["baseColorFactor"]).unwrap_or([1.0; 4]).map(|c| c as f32);

    if m["alphaMode"].as_str().unwrap_or("OPAQUE") == "OPAQUE" {
        color[3] = 1.0;
    }

    Material {
        name: m["name"].as_str().unwrap_or("").to_owned(),
        color,
        metallic: pbr["metallicFactor"].as_f64().unwrap_or(1.0) as f32,
        roughness: pbr["roughnessFactor"].as_f64().unwrap_or(1.0) as f32,
        texture: None,
    }
}

/// Column-major, like glTF.
type Mat4 = [f64; 16];
const IDENTITY: Mat4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

fn multiply(a: &Mat4, b: &Mat4) -> Mat4 {
    std::array::from_fn(|i| (0..4).map(|k| a[k * 4 + i % 4] * b[i / 4 * 4 + k]).sum())
}

fn local_matrix(node: &Value) -> Mat4 {
    if let Some(m) = floats::<16>(&node["matrix"]) {
        return m;
    }

    let t = floats::<3>(&node["translation"]).unwrap_or([0.0; 3]);
    let s = floats::<3>(&node["scale"]).unwrap_or([1.0; 3]);
    let [x, y, z, w] = floats::<4>(&node["rotation"]).unwrap_or([0.0, 0.0, 0.0, 1.0]);

    [
        s[0] * (1. - 2. * (y * y + z * z)), s[0] * 2. * (x * y + z * w), s[0] * 2. * (x * z - y * w), 0.,
        s[1] * 2. * (x * y - z * w), s[1] * (1. - 2. * (x * x + z * z)), s[1] * 2. * (y * z + x * w), 0.,
        s[2] * 2. * (x * z + y * w), s[2] * 2. * (y * z - x * w), s[2] * (1. - 2. * (x * x + y * y)), 0.,
        t[0], t[1], t[2], 1.,
    ]
}

/// Normals need the inverse transpose, which is the cofactor matrix up to scale.
fn transform_normal(m: &Mat4, n: [f32; 3]) -> [f32; 3] {
    let c = |col: usize, row: usize| {
        let at = |c: usize, r: usize| m[(c % 3) * 4 + r % 3];

        at(col + 1, row + 1) * at(col + 2, row + 2) - at(col + 1, row + 2) * at(col + 2, row + 1)
    };

    let v: [f64; 3] = std::array::from_fn(|row| (0..3).map(|col| c(col, row) * n[col] as f64).sum());
    let len = v.iter().map(|c| c * c).sum::<f64>().sqrt();

    if len > 0.0 { v.map(|c| (c / len) as f32) } else { [0.0, 1.0, 0.0] }
}

struct Reader<'a> {
    doc: &'a Value,
    bin: &'a [u8],

    /// Decompressed buffer views, which several accessors may share.
    views: std::collections::HashMap<usize, Vec<u8>>,
    parts: Vec<Part>,
    visited: usize,
}

impl Reader<'_> {
    fn node(&mut self, id: usize, parent: &Mat4, depth: usize) -> Result<()> {
        self.visited += 1;

        // Guards against node cycles, and against a small file that instances itself into gigabytes.
        if depth > 64 || self.visited > 100_000 {
            return err("the GLB's node tree is too deep or too large");
        }

        let doc = self.doc;
        let node = &doc["nodes"][id];
        let world = multiply(parent, &local_matrix(node));

        if let Some(mesh) = index(&node["mesh"]) {
            for primitive in doc["meshes"][mesh]["primitives"].as_array().into_iter().flatten() {
                self.primitive(primitive, &world)?;
            }
        }

        for child in node["children"].as_array().into_iter().flatten().filter_map(index) {
            self.node(child, &world, depth + 1)?;
        }

        Ok(())
    }

    fn primitive(&mut self, primitive: &Value, world: &Mat4) -> Result<()> {
        if primitive["mode"].as_u64().unwrap_or(4) != 4 {
            return Ok(()); // points, lines and strips
        }

        if !primitive["extensions"]["KHR_draco_mesh_compression"].is_null() {
            return err("Draco-compressed GLB files are not supported");
        }

        let Some(position) = index(&primitive["attributes"]["POSITION"]) else { return Ok(()) };

        let positions: Vec<[f32; 3]> = self
            .vectors::<3>(position, "VEC3")?
            .into_iter()
            .map(|p| {
                let p = p.map(f64::from);

                std::array::from_fn(|r| (world[r] * p[0] + world[4 + r] * p[1] + world[8 + r] * p[2] + world[12 + r]) as f32)
            })
            .collect();

        let normals = match index(&primitive["attributes"]["NORMAL"]) {
            Some(n) => Some(self.vectors::<3>(n, "VEC3")?.into_iter().map(|n| transform_normal(world, n)).collect::<Vec<_>>())
                .filter(|n| n.len() == positions.len()),
            None => None,
        };

        let colors = match index(&primitive["attributes"]["COLOR_0"]) {
            // The fourth is how opaque it is, and optional.
            Some(c) if self.doc["accessors"][c]["type"] == "VEC3" => {
                Some(self.vectors::<3>(c, "VEC3")?.into_iter().map(|[r, g, b]| packed([r, g, b, 1.0])).collect())
            }

            Some(c) => Some(self.vectors::<4>(c, "VEC4")?.into_iter().map(packed).collect()),
            None => None,
        }
        .filter(|c: &Vec<_>| c.len() == positions.len());

        let raw = match index(&primitive["indices"]) {
            Some(i) => self.indices(i)?,
            None => (0..positions.len() as u32).collect(),
        };

        if raw.iter().any(|&i| i as usize >= positions.len()) {
            return err("the GLB has an index that points outside its vertices");
        }

        let indices = raw
            .chunks_exact(3)
            .filter(|t| t.iter().all(|&i| usable(&positions[i as usize])))
            .flatten()
            .copied()
            .collect();

        let material = index(&primitive["material"]).unwrap_or(usize::MAX);
        let uvs = self.uvs(primitive, material)?.filter(|u| u.len() == positions.len());
        self.parts.push(Part { positions, normals, colors, uvs, indices, material, lattice: false });

        if self.parts.iter().map(|p| p.indices.len()).sum::<usize>() > 600_000_000 {
            return err("the GLB has too many triangles");
        }

        Ok(())
    }

    /// Where the vertices are on the image of the material.
    fn uvs(&mut self, primitive: &Value, material: usize) -> Result<Option<Vec<[f32; 2]>>> {
        let texture = &self.doc["materials"][material]["pbrMetallicRoughness"]["baseColorTexture"];
        let transform = &texture["extensions"]["KHR_texture_transform"];
        let set = index(&transform["texCoord"]).or(index(&texture["texCoord"])).unwrap_or(0);
        let accessor = &primitive["attributes"][format!("TEXCOORD_{set}")];
        let Some(accessor) = index(accessor).filter(|_| !texture.is_null()) else { return Ok(None) };
        let mut uvs = self.vectors::<2>(accessor, "VEC2")?;

        if !transform.is_null() {
            let offset = floats::<2>(&transform["offset"]).unwrap_or([0.0; 2]).map(|c| c as f32);
            let scale = floats::<2>(&transform["scale"]).unwrap_or([1.0; 2]).map(|c| c as f32);
            let (sin, cos) = (transform["rotation"].as_f64().unwrap_or(0.0) as f32).sin_cos();

            for uv in &mut uvs {
                let [u, v] = [uv[0] * scale[0], uv[1] * scale[1]];
                *uv = [u * cos + v * sin + offset[0], v * cos - u * sin + offset[1]];
            }
        }

        Ok(Some(uvs))
    }

    /// Only images inside the file, of the kinds that all glTF viewers read.
    fn texture(&self, id: usize) -> Option<Texture> {
        let doc = self.doc;
        let image = &doc["images"][index(&doc["textures"][id]["source"])?];
        let view = &doc["bufferViews"][index(&image["bufferView"])?];
        let texture = Texture::new(self.slice(view).ok()?.to_vec())?;
        let sampler = index(&doc["textures"][id]["sampler"]).map_or(&Value::Null, |s| &doc["samplers"][s]);

        let wrap = ["wrapS", "wrapT"].map(|key| match sampler[key].as_u64() {
            Some(33071) => Wrap::Clamp,
            Some(33648) => Wrap::Mirror,
            _ => Wrap::Repeat,
        });

        Some(Texture { wrap, nearest: sampler["magFilter"].as_u64() == Some(NEAREST), ..texture })
    }

    /// The bytes that a buffer view stands for, as they are in the file.
    fn slice(&self, v: &Value) -> Result<&[u8]> {
        let number = |v: &Value| index(v).unwrap_or(0);
        let ours = index(&v["buffer"]) == Some(0) && self.doc["buffers"][0]["uri"].is_null();
        let data = self.bin.get(number(&v["byteOffset"])..).and_then(|b| b.get(..number(&v["byteLength"])));

        data.filter(|_| ours).ok_or_else(|| crate::Error("the GLB refers to data outside the file".into()))
    }

    fn vectors<const N: usize>(&mut self, id: usize, kind: &str) -> Result<Vec<[f32; N]>> {
        let accessor = &self.doc["accessors"][id];
        let component = accessor["componentType"].as_u64().unwrap_or(0);
        let normalized = accessor["normalized"].as_bool().unwrap_or(false);

        let (size, max) = match component {
            BYTE => (1, 127.0),
            UNSIGNED_BYTE => (1, 255.0),
            SHORT => (2, 32767.0),
            UNSIGNED_SHORT => (2, 65535.0),
            FLOAT => (4, 1.0),
            _ => return err("the GLB has an unsupported vertex format"),
        };

        if accessor["type"] != kind {
            return err("the GLB has an unsupported vertex format");
        }

        let scale = if normalized { 1.0 / max } else { 1.0 };

        self.elements(id, size * N, |b| {
            std::array::from_fn(|i| {
                let c = &b[i * size..];

                let v = match component {
                    BYTE => c[0] as i8 as f32,
                    UNSIGNED_BYTE => c[0] as f32,
                    SHORT => i16::from_le_bytes([c[0], c[1]]) as f32,
                    UNSIGNED_SHORT => u16::from_le_bytes([c[0], c[1]]) as f32,
                    _ => f32::from_le_bytes([c[0], c[1], c[2], c[3]]),
                };

                (v * scale).max(if normalized { -1.0 } else { f32::MIN })
            })
        })
    }

    fn indices(&mut self, id: usize) -> Result<Vec<u32>> {
        let size = match self.doc["accessors"][id]["componentType"].as_u64() {
            Some(UNSIGNED_BYTE) => 1,
            Some(UNSIGNED_SHORT) => 2,
            Some(UNSIGNED_INT) => 4,
            _ => return err("the GLB has an unsupported index format"),
        };

        self.elements(id, size, |b| b.iter().rev().fold(0, |v, &b| v << 8 | b as u32))
    }

    /// Read an accessor element by element, with every range checked against the real data.
    fn elements<T>(&mut self, id: usize, size: usize, read: impl Fn(&[u8]) -> T) -> Result<Vec<T>> {
        let doc = self.doc;
        let accessor = &doc["accessors"][id];

        let Some(view_id) = index(&accessor["bufferView"]).filter(|_| accessor["sparse"].is_null()) else {
            return err("the GLB uses sparse or empty accessors, which are not supported");
        };

        let view = &doc["bufferViews"][view_id];

        let compressed = ["EXT_meshopt_compression", "KHR_meshopt_compression"]
            .iter()
            .map(|name| &view["extensions"][name])
            .find(|ext| !ext.is_null());

        let number = |v: &Value| index(v).unwrap_or(0);

        let data: &[u8] = match compressed {
            Some(ext) => {
                if !self.views.contains_key(&view_id) {
                    let decoded = meshopt::decode(
                        self.slice(ext)?,
                        number(&ext["count"]),
                        number(&ext["byteStride"]),
                        ext["mode"].as_str().unwrap_or(""),
                        ext["filter"].as_str().unwrap_or("NONE"),
                    )?;

                    self.views.insert(view_id, decoded);
                }

                &self.views[&view_id]
            }

            None => self.slice(view)?,
        };

        let stride = index(&view["byteStride"]).unwrap_or(size).max(size);
        let count = number(&accessor["count"]);
        let offset = number(&accessor["byteOffset"]);
        let end = count.saturating_sub(1).checked_mul(stride).and_then(|n| n.checked_add(offset)?.checked_add(size));

        if count == 0 || end.is_none_or(|end| end > data.len()) {
            return err("the GLB has an accessor that is empty or outside its buffer");
        }

        Ok((0..count).map(|i| read(&data[offset + i * stride..][..size])).collect())
    }
}
