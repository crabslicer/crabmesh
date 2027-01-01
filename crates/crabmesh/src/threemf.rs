//! 3MF: a ZIP with XML inside, as 3D printing programs write it.
//!
//! Reads every object that the file places on the build plate, with its colours. Lengths become millimetres.
//! Projects from Bambu Studio and OrcaSlicer get the colours of their filaments, also where they are painted on.
//! Colours can change within a triangle, and PNG and JPEG images can cover it. Slices are ignored.

use std::collections::{HashMap, HashSet};
use std::io::Read;

use quick_xml::events::{BytesStart, Event};

use crate::{
    Facts, Material, Model, Part, Result, Simplify, Texture, Wrap,
    blocks::Blocks,
    err,
    model::{Vertex, packed, srgb_to_linear, usable},
    lattice::{Ball, Beam, Cap, Detail, Lattice},
    paint::Painted,
    solid::Solid,
    texture::MOST_IN_ALL,
    zip::Archive,
};

/// One object can be placed many times, and those can be placed again: a tiny file can ask for billions.
const MOST_TRIANGLES: usize = 20_000_000;
const DEEPEST: usize = 32;
/// Scans can have a colour for each triangle. Every material is a part of its own, so beyond this they become colours of
/// the corners instead.
const MOST_MATERIALS: usize = 256;
/// Bytes in one image, and all of them.
const LARGEST_IMAGE: u64 = 64 << 20;
const MOST_IMAGES: usize = 256 << 20;
/// Pixels of images that are made here, by putting something behind one with holes.
const MOST_BACKED: usize = 1 << 26;

/// Rows of a 4×3 matrix, for points written as rows.
type Transform = [[f64; 3]; 4];

const STAY: Transform = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];

pub fn parse(bytes: &[u8]) -> Result<Model> {
    Project::read(bytes)?.build(Blocks::new(Simplify::None))
}

/// All that the file holds. The file itself is no longer needed.
pub(crate) struct Project {
    package: Package,
    settings: Settings,
}

impl Project {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let archive = Archive::new(bytes)?;
        let root = root_path(&archive)?;
        let mut package = Package { materials: vec![Material::default()], props: vec![Prop::default()], ..Package::default() };
        package.read(&archive, &root)?;

        // Large projects keep each object in a file of its own, and those may refer to others.
        while let Some(path) = package.wanted.pop() {
            if !package.files.contains_key(&path) {
                package.read(&archive, &path)?;
            }
        }

        let settings = Settings::read(&archive, &mut package);

        Ok(Self { package, settings })
    }

    pub fn build(self, blocks: Blocks) -> Result<Model> {
        let Self { package, settings } = self;

        let mut scene = Scene {
            package: &package,
            settings: &settings,
            paints: Paints::new(&package),
            blocks,
            part_of: HashMap::new(),
            detail: Detail::of(package.rods),
            solids: HashMap::new(),
            triangles: 0,
            visits: 0,
        };

        let unit = package.unit;
        let scale = [[unit, 0.0, 0.0], [0.0, unit, 0.0], [0.0, 0.0, unit], [0.0; 3]];

        for item in &package.items {
            scene.place(item, &scale, 0, 0)?;
        }

        let mut model = scene.blocks.finish(scene.paints.materials);
        model.textures = scene.paints.textures;
        model.facts = Facts { unit: Some("mm"), ..model.facts };

        Ok(model)
    }
}

/// The package says which of its files is the model.
fn root_path(archive: &Archive) -> Result<String> {
    let mut root = None;

    if archive.contains("_rels/.rels") {
        read_xml(archive, "_rels/.rels", |event| {
            if let Tag::Open(tag, _) = event
                && tag.local_name().as_ref() == "Relationship"
                && attribute(tag, "Type")?.is_some_and(|t| t.ends_with("/3dmodel"))
            {
                root = attribute(tag, "Target")?;
            }

            Ok(())
        })?;
    }

    Ok(file_key(root.as_deref().unwrap_or("3D/3dmodel.model")))
}

/// Something placed somewhere: an item on the build plate, or a component of an object.
struct Placed {
    path: String,
    object: u32,
    transform: Transform,
}

#[derive(Default)]
struct Object {
    /// Not part of what is printed: slicers store the shapes that change settings like this.
    helper: bool,
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,

    /// For each triangle; empty while all have `material`. With [`VARIED`] it is a number in `varied` instead.
    materials: Vec<u32>,
    material: u32,

    /// What triangles pick their colours from when they don't say.
    group: Option<u32>,

    /// The properties of the corners of triangles that aren't the same all over.
    varied: Vec<[u32; 3]>,

    /// Triangles that are painted in a slicer, and how; see [`Painted`].
    paint: Vec<(u32, String)>,

    /// The most pieces that this can make.
    paint_size: usize,
    lattice: Option<Box<Lattice>>,
    components: Vec<Placed>,
}

const VARIED: u32 = 1 << 31;

/// What a corner can have: a colour, and a place on an image.
#[derive(Clone, Copy, Default)]
struct Prop {
    /// Its colour, or the one behind the image.
    material: u32,
    image: Option<(u32, Blend)>,
    uv: [f32; 2],
}

/// How an image goes with the colour of its corners.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Blend {
    Alone,
    Over,
    Multiply,
}

/// The properties that share a number, which triangles pick from.
struct Group {
    first: u32,
    count: u32,

    /// Base materials are what a printer has, and it can't make something in between.
    solid: bool,
}

#[derive(Default)]
struct Groups(HashMap<u32, Group>);

impl Groups {
    fn start(&mut self, id: u32, solid: bool, first: usize) {
        self.0.insert(id, Group { first: first as u32, count: 0, solid });
    }

    /// The number of a property, or of the one without a colour.
    fn pick(&self, group: u32, index: u32) -> u32 {
        self.0.get(&group).filter(|g| index < g.count).map_or(0, |g| g.first + index)
    }
}

#[derive(Default)]
struct Package {
    files: HashMap<String, HashMap<u32, Object>>,
    wanted: Vec<String>,
    items: Vec<Placed>,

    /// In millimetres.
    unit: f64,
    materials: Vec<Material>,
    material_of: HashMap<(String, [u32; 4]), u32>,

    /// All that corners can pick; the first is for what has none.
    props: Vec<Prop>,
    textures: Vec<Texture>,

    /// Images on top of others.
    layered: HashMap<(u32, u32), u32>,

    /// Pixels in all images, and in those made here.
    pixels: usize,
    backed: usize,

    /// Rods and balls of all lattices.
    rods: usize,
}

impl Package {
    fn read(&mut self, archive: &Archive, path: &str) -> Result<()> {
        let is_root = self.files.is_empty();
        let mut objects: HashMap<u32, Object> = HashMap::new();

        // The colours that triangles pick from, by the number of their group.
        let mut groups = Groups::default();
        let mut group = 0;

        // The images by number, and the one of the current group.
        let mut images: HashMap<u32, u32> = HashMap::new();
        let mut image = None;

        // What the current group mixes: base materials, or whole groups on top of each other.
        let mut mixed: Vec<u32> = Vec::new();
        let mut multiply: Vec<bool> = Vec::new();
        let mut current: Option<(u32, Object)> = None;
        let mut complete = false;
        let mut defaults = Defaults::default();

        read_xml(archive, path, |event| {
            let (tag, empty) = match event {
                Tag::Open(tag, empty) => (tag, empty),
                Tag::Close("beamlattice") => {
                    if let Some((_, object)) = &mut current {
                        defaults.finish(object);
                        self.rods += object.lattice.as_ref().map_or(0, |l| l.beams.len() + l.balls.len());
                    }

                    return Ok(());
                }

                Tag::Close("object") => {
                    objects.extend(current.take());
                    return Ok(());
                }

                Tag::Close(name) => {
                    complete |= name == "model";
                    return Ok(());
                }
            };

            match tag.local_name().as_ref() {
                "vertex" => {
                    if let Some((_, object)) = &mut current {
                        object.positions.push(vertex(tag)?);
                    }
                }

                "triangle" => {
                    if let Some((_, object)) = &mut current {
                        triangle(tag, object, &groups, &self.props)?;
                    }
                }

                "model" if is_root => {
                    let unit = attribute(tag, "unit")?;

                    self.unit = match unit.as_deref().unwrap_or("millimeter") {
                        "micron" => 0.001,
                        "millimeter" => 1.0,
                        "centimeter" => 10.0,
                        "inch" => 25.4,
                        "foot" => 304.8,
                        "meter" => 1000.0,
                        other => return err(format!("the 3MF has the unknown unit '{other}'")),
                    };
                }

                name @ ("basematerials" | "colorgroup") => {
                    group = required(tag, "id")?;
                    groups.start(group, name == "basematerials", self.props.len());
                }

                "texture2d" => {
                    if let Some(texture) = self.image(archive, tag)? {
                        images.insert(required(tag, "id")?, texture);
                    }
                }

                "texture2dgroup" => {
                    group = required(tag, "id")?;
                    image = optional(tag, "texid")?.and_then(|id| images.get(&id)).map(|&i| (i, Blend::Alone));
                    groups.start(group, false, self.props.len());
                }

                "tex2coord" => {
                    let place = |name| {
                        let number = attribute(tag, name)?.and_then(|v| v.trim().parse::<f32>().ok());

                        number.filter(|v| v.is_finite()).map_or_else(|| err("the 3MF has an unreadable tex2coord"), Ok)
                    };

                    // 3MF counts from the bottom.
                    let uv = [place("u")?, 1.0 - place("v")?];
                    self.add(&mut groups, group, Prop { image, uv, ..Prop::default() });
                }

                name @ ("base" | "color") => {
                    let (key, label) = if name == "base" { ("displaycolor", "name") } else { ("color", "") };
                    let (color, label) = (attribute(tag, key)?, attribute(tag, label)?);
                    let material = self.material(label.unwrap_or_default(), color_of(&color.unwrap_or_default())?);
                    self.add(&mut groups, group, Prop { material, ..Prop::default() });
                }

                "compositematerials" => {
                    group = required(tag, "id")?;

                    let base = required(tag, "matid")?;
                    let indices: Vec<u32> = numbers(tag, "matindices")?;
                    mixed = indices.into_iter().map(|i| self.solid(groups.pick(base, i))).collect();
                    groups.start(group, false, self.props.len());
                }

                "composite" => {
                    let shares: Vec<f32> = numbers(tag, "values")?;
                    let color = self.mix(&mixed, &shares);
                    let material = color.map_or(0, |c| self.material(String::new(), c));
                    self.add(&mut groups, group, Prop { material, ..Prop::default() });
                }

                "multiproperties" => {
                    group = required(tag, "id")?;
                    mixed = numbers(tag, "pids")?;

                    let methods = attribute(tag, "blendmethods")?.unwrap_or_default();
                    multiply = methods.split_ascii_whitespace().map(|m| m == "multiply").collect();
                    groups.start(group, false, self.props.len());
                }

                "multi" => {
                    let picked: Vec<u32> = numbers(tag, "pindices")?;

                    let layers = mixed.iter().enumerate().map(|(layer, &group)| {
                        let prop = groups.pick(group, picked.get(layer).copied().unwrap_or(0));

                        (prop, layer > 0 && multiply.get(layer - 1).copied().unwrap_or(false))
                    });

                    let layers: Vec<_> = layers.collect();
                    let prop = self.stack(&layers);
                    self.add(&mut groups, group, prop);
                }

                "beamlattice" => {
                    if let Some((_, object)) = &mut current {
                        defaults = Defaults::read(tag, object, &groups, &self.props)?;
                    }
                }

                "beam" => {
                    if let Some((_, object)) = &mut current {
                        beam(tag, object, &defaults, &groups, &self.props)?;
                    }
                }

                "ball" => {
                    if let Some((_, object)) = &mut current {
                        ball(tag, object, &defaults, &groups, &self.props)?;
                    }
                }

                "object" => {
                    let mut object = Object {
                        helper: attribute(tag, "type")?.is_some_and(|t| t == "other"),
                        ..Object::default()
                    };

                    object.group = optional(tag, "pid")?;

                    if let Some(id) = object.group {
                        object.material = self.solid(groups.pick(id, optional(tag, "pindex")?.unwrap_or(0)));
                    }

                    let id = required(tag, "id")?;

                    if empty {
                        objects.insert(id, object);
                    } else {
                        current = Some((id, object));
                    }
                }

                name @ ("component" | "item") => {
                    let other = attribute(tag, "path")?;

                    let placed = Placed {
                        path: other.as_deref().map_or_else(|| path.to_owned(), file_key),
                        object: required(tag, "objectid")?,
                        transform: transform(attribute(tag, "transform")?.as_deref())?,
                    };

                    if other.is_some() {
                        self.wanted.push(placed.path.clone());
                    }

                    if name == "item" {
                        self.items.extend(is_root.then_some(placed));
                    } else if let Some((_, object)) = &mut current {
                        object.components.push(placed);
                    }
                }

                _ => {}
            }

            Ok(())
        })?;

        if !complete {
            return err("the 3MF is incomplete");
        }

        self.files.insert(path.to_owned(), objects);

        Ok(())
    }

    fn add(&mut self, groups: &mut Groups, group: u32, prop: Prop) {
        if let Some(group) = groups.0.get_mut(&group) {
            group.count += 1;
            self.props.push(prop);
        }
    }

    /// The material of a property, where only one colour will do.
    fn solid(&self, prop: u32) -> u32 {
        self.props[prop as usize].material
    }

    /// Reads an image. One that is missing or broken only costs the model its image.
    fn image(&mut self, archive: &Archive, tag: &BytesStart) -> Result<Option<u32>> {
        let Some(path) = attribute(tag, "path")? else { return Ok(None) };
        let mut data = Vec::new();
        let file = archive.read(&file_key(&path));

        if !file.is_ok_and(|f| f.take(LARGEST_IMAGE + 1).read_to_end(&mut data).is_ok()) {
            return Ok(None);
        }

        let used: usize = self.textures.iter().map(|t| t.data().len()).sum();

        if data.len() as u64 > LARGEST_IMAGE || used + data.len() > MOST_IMAGES {
            return err("the 3MF has too many or too large images");
        }

        let Some(texture) = Texture::new(data) else { return Ok(None) };
        self.pixels += texture.pixels;

        if self.pixels > MOST_IN_ALL {
            return err("the 3MF has too many or too large images");
        }

        let wrap = |style: Option<String>| match style.as_deref() {
            Some("mirror") => Wrap::Mirror,
            Some("clamp" | "none") => Wrap::Clamp,
            _ => Wrap::Repeat,
        };

        let wrap = [wrap(attribute(tag, "tilestyleu")?), wrap(attribute(tag, "tilestylev")?)];
        let nearest = attribute(tag, "filter")?.as_deref() == Some("nearest");
        self.textures.push(Texture { wrap, nearest, ..texture });

        Ok(Some(self.textures.len() as u32 - 1))
    }

    /// The number of the material with this name and linear colour.
    fn material(&mut self, name: String, color: [f32; 4]) -> u32 {
        *self.material_of.entry((name, color.map(f32::to_bits))).or_insert_with_key(|(name, _)| {
            self.materials.push(Material { name: name.clone(), color, ..Material::matte(None) });

            self.materials.len() as u32 - 1
        })
    }

    /// Some of each. Nothing if there is nothing to mix.
    fn mix(&self, materials: &[u32], shares: &[f32]) -> Option<[f32; 4]> {
        let shares = || materials.iter().zip(shares).map(|(&m, share)| (m, share.max(0.0)));
        let whole: f32 = shares().map(|(_, share)| share).sum();

        (whole > 0.0 && whole.is_finite()).then(|| {
            shares().fold([0.0; 4], |sum, (m, share)| {
                let color = self.materials[m as usize].color;

                std::array::from_fn(|i| sum[i] + color[i] * share / whole)
            })
        })
    }

    /// Each layer over the ones before it, or multiplied with them. Several images become one if they lie
    /// the same way. Otherwise only the last is kept, since GLB has no way to put one on top of another.
    fn stack(&mut self, layers: &[(u32, bool)]) -> Prop {
        let props: Vec<_> = layers.iter().map(|&(p, multiply)| (self.props[p as usize], multiply)).collect();

        let colors = |from: &[(Prop, bool)]| -> Vec<_> {
            from.iter().filter(|(p, _)| p.image.is_none()).map(|(p, multiply)| (p.material, *multiply)).collect()
        };

        let image = props.iter().rposition(|(p, _)| p.image.is_some());
        let above = image.map_or(&props[..], |i| &props[i + 1..]);

        let hides = |(p, multiply): &(Prop, bool)| {
            !multiply && p.material != 0 && self.materials[p.material as usize].color[3] >= 1.0
        };

        let (Some(at), false) = (image, above.iter().any(hides)) else {
            let from = above.iter().rposition(hides).map_or(0, |i| props.len() - above.len() + i);

            return Prop { material: self.stack_colors(colors(&props[from..]).into_iter()), ..Prop::default() };
        };

        let (prop, multiply) = props[at];
        let Some((mut texture, _)) = prop.image else { return prop };

        if let Some((lower, _)) = props[..at].iter().rfind(|(p, _)| p.image.is_some())
            && let (Some((lower_texture, _)), false) = (lower.image, multiply)
            && lower.uv == prop.uv
        {
            texture = self.layer(texture, lower_texture);
        }

        let below = self.stack_colors(colors(&props[..at]).into_iter());
        let tint = self.stack_colors(colors(above).into_iter().filter(|(_, multiply)| *multiply));

        let (material, blend) = match (below, tint) {
            (0, 0) => (0, Blend::Alone),
            (0, tint) => (tint, Blend::Multiply),
            (below, _) if multiply => (below, Blend::Multiply),
            (below, _) => (below, Blend::Over),
        };

        Prop { material, image: Some((texture, blend)), uv: prop.uv }
    }

    /// The number of an image with another behind it.
    fn layer(&mut self, top: u32, below: u32) -> u32 {
        if let Some(&done) = self.layered.get(&(top, below)) {
            return done;
        }

        let texture = &self.textures[top as usize];
        self.backed += texture.pixels;

        let wanted = texture.transparent && self.backed <= MOST_BACKED;
        let made = wanted.then(|| texture.over_image(&self.textures[below as usize])).flatten();

        let number = made.map_or(top, |made| {
            self.textures.push(made);

            self.textures.len() as u32 - 1
        });

        self.layered.insert((top, below), number);

        number
    }

    fn stack_colors(&mut self, layers: impl Iterator<Item = (u32, bool)>) -> u32 {
        let mut layers = layers.filter(|(material, _)| *material != 0);
        let Some((first, _)) = layers.next() else { return 0 };
        let mut color = self.materials[first as usize].color;
        let mut changed = false;

        for (material, multiply) in layers {
            let top = self.materials[material as usize].color;

            color = std::array::from_fn(|i| match (multiply, i) {
                (true, _) => color[i] * top[i],
                (false, 3) => color[3] + (1.0 - color[3]) * top[3],
                (false, _) => color[i] * (1.0 - top[3]) + top[i] * top[3],
            });

            changed = true;
        }

        if changed { self.material(String::new(), color) } else { first }
    }
}

/// Linear, from `#E2562C` or, with opacity, `#E2562CFF`.
fn color_of(text: &str) -> Result<[f32; 4]> {
    let digits = text.trim().strip_prefix('#').filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()));

    let rgba = match digits.map(|d| (d.len(), u32::from_str_radix(d, 16))) {
        Some((6, Ok(rgb))) => rgb << 8 | 0xFF,
        Some((8, Ok(rgba))) => rgba,
        _ => return err(format!("the 3MF has the unreadable colour '{text}'")),
    };

    let [r, g, b, a] = rgba.to_be_bytes().map(|c| c as f32 / 255.0);

    Ok([srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b), a])
}

fn vertex(tag: &BytesStart) -> Result<[f32; 3]> {
    let mut point = [f32::NAN; 3];

    for (key, value) in attributes(tag) {
        let key = key?;

        if let Some(axis) = ["x", "y", "z"].iter().position(|a| *a == key) {
            match value.trim().parse() {
                Ok(v) => point[axis] = v,
                Err(_) => return err("the 3MF has an unreadable vertex"),
            }
        }
    }

    if point.iter().any(|c| c.is_nan()) { err("the 3MF has an unreadable vertex") } else { Ok(point) }
}

fn triangle(tag: &BytesStart, object: &mut Object, groups: &Groups, props: &[Prop]) -> Result<()> {
    let mut corners = [u32::MAX; 3];
    let mut group = object.group;
    let mut picked = [None; 3];

    for (key, value) in attributes(tag) {
        let slot = match key? {
            "v1" => &mut corners[0],
            "v2" => &mut corners[1],
            "v3" => &mut corners[2],
            "pid" => group.insert(0),
            "p1" => picked[0].insert(0),
            "p2" => picked[1].insert(0),
            "p3" => picked[2].insert(0),
            "paint_color" if !value.is_empty() => {
                object.paint_size += value.len();
                object.paint.push((object.triangles.len() as u32, value.into_owned()));
                continue;
            }

            _ => continue,
        };

        let Ok(number) = value.trim().parse() else { return err("the 3MF has an unreadable triangle") };
        *slot = number;
    }

    if corners.iter().any(|&c| c as usize >= object.positions.len()) {
        return err("the 3MF has a triangle that refers to a missing vertex");
    }

    let material = match (group, picked[0]) {
        (Some(group), Some(first)) => {
            let picked = picked.map(|index| groups.pick(group, index.unwrap_or(first)));
            let [a, b, c] = picked.map(|p| props[p as usize]);
            let same = a.material == b.material && a.material == c.material;
            let solid = groups.0.get(&group).is_none_or(|g| g.solid);

            if a.image.is_none() && (same || solid) || object.varied.len() >= VARIED as usize {
                a.material
            } else {
                object.varied.push(picked);

                VARIED | (object.varied.len() as u32 - 1)
            }
        }

        _ => object.material,
    };

    if material != object.material && object.materials.is_empty() {
        object.materials = vec![object.material; object.triangles.len()];
    }

    if material != object.material || !object.materials.is_empty() {
        object.materials.push(material);
    }

    object.triangles.push(corners);

    Ok(())
}

/// What a lattice says for all of its rods and balls.
struct Defaults {
    radius: f32,
    shortest: f64,
    cap: Cap,
    group: Option<u32>,
    material: u32,

    /// Whether points get a ball: only those that are listed, or all.
    balls: bool,
    ball_everywhere: bool,
    ball_radius: Option<f32>,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            radius: 0.0,
            shortest: 0.0,
            cap: Cap::Round,
            group: None,
            material: 0,
            balls: false,
            ball_everywhere: false,
            ball_radius: None,
        }
    }
}

impl Defaults {
    fn read(tag: &BytesStart, object: &mut Object, groups: &Groups, props: &[Prop]) -> Result<Self> {
        // The first drafts of the extension had shorter names, which are still in use.
        let clipping = attribute(tag, "clippingmode")?.or(attribute(tag, "clipping")?);

        let clip = match clipping.as_deref() {
            Some(mode @ ("inside" | "outside")) => Some((required(tag, "clippingmesh")?, mode == "inside")),
            _ => None,
        };

        object.lattice = Some(Box::new(Lattice { clip, ..Lattice::default() }));

        let balls = attribute(tag, "ballmode")?.unwrap_or_default();
        let group = optional(tag, "pid")?;

        Ok(Self {
            radius: length(tag, "radius")?.map_or_else(|| err("the 3MF has a beam lattice without its radius"), Ok)?,
            shortest: length(tag, "minlength")?.unwrap_or(0.0).into(),
            cap: cap(tag, "cap")?.unwrap_or(Cap::Round),
            group,
            material: match group {
                Some(group) => props[groups.pick(group, optional(tag, "pindex")?.unwrap_or(0)) as usize].material,
                None => object.material,
            },
            balls: balls == "mixed" || balls == "all",
            ball_everywhere: balls == "all",
            ball_radius: length(tag, "ballradius")?,
        })
    }

    /// The colour of one rod or ball.
    fn pick(&self, tag: &BytesStart, index: &str, groups: &Groups, props: &[Prop]) -> Result<u32> {
        let group = optional(tag, "pid")?.or(self.group);

        Ok(match (group, optional(tag, index)?) {
            (Some(group), Some(index)) => props[groups.pick(group, index) as usize].material,
            _ => self.material,
        })
    }

    /// Adds the balls that aren't listed.
    fn finish(&self, object: &mut Object) {
        let (Some(lattice), Some(radius), true) = (&mut object.lattice, self.ball_radius, self.ball_everywhere) else {
            return;
        };

        let mut has_ball: HashSet<u32> = lattice.balls.iter().map(|b| b.center).collect();

        for center in lattice.beams.iter().flat_map(|b| b.ends) {
            if has_ball.insert(center) {
                lattice.balls.push(Ball { center, radius, material: self.material });
            }
        }
    }
}

fn beam(tag: &BytesStart, object: &mut Object, all: &Defaults, groups: &Groups, props: &[Prop]) -> Result<()> {
    let ends = [required(tag, "v1")?, required(tag, "v2")?];

    let [Some(a), Some(b)] = ends.map(|i| object.positions.get(i as usize)) else {
        return err("the 3MF has a beam that refers to a missing vertex");
    };

    let long: f64 = (0..3).map(|i| (a[i] as f64 - b[i] as f64).powi(2)).sum::<f64>().sqrt();

    if long == 0.0 || long < all.shortest {
        return Ok(());
    }

    let first = length(tag, "r1")?;
    let radii = [first.unwrap_or(all.radius), length(tag, "r2")?.or(first).unwrap_or(all.radius)];
    let caps = [cap(tag, "cap1")?.unwrap_or(all.cap), cap(tag, "cap2")?.unwrap_or(all.cap)];
    let material = all.pick(tag, "p1", groups, props)?;

    if let Some(lattice) = &mut object.lattice {
        lattice.beams.push(Beam { ends, radii, caps, material });
    }

    Ok(())
}

fn ball(tag: &BytesStart, object: &mut Object, all: &Defaults, groups: &Groups, props: &[Prop]) -> Result<()> {
    let center = required(tag, "vindex")?;

    if center as usize >= object.positions.len() {
        return err("the 3MF has a ball that refers to a missing vertex");
    }

    let Some(radius) = length(tag, "r")?.or(all.ball_radius).filter(|_| all.balls) else { return Ok(()) };
    let material = all.pick(tag, "p", groups, props)?;

    if let Some(lattice) = &mut object.lattice {
        lattice.balls.push(Ball { center, radius, material });
    }

    Ok(())
}

/// Spheres and half spheres are taken as the same. They only differ, by a little, where a rod gets thinner behind its
/// end.
fn cap(tag: &BytesStart, name: &str) -> Result<Option<Cap>> {
    Ok(attribute(tag, name)?.map(|cap| if cap == "butt" { Cap::Flat } else { Cap::Round }))
}

fn length(tag: &BytesStart, name: &str) -> Result<Option<f32>> {
    match attribute(tag, name)?.map(|v| v.trim().parse::<f32>()) {
        None => Ok(None),
        Some(Ok(length)) if (0.0..1e15).contains(&length) => Ok(Some(length)),
        _ => err(format!("the 3MF has an unreadable {name}")),
    }
}

/// What Bambu Studio and OrcaSlicer keep next to the model.
#[derive(Default)]
struct Settings {
    /// The material of each filament.
    filaments: Vec<u32>,

    /// By number, for objects on the build plate.
    objects: HashMap<u32, ObjectSettings>,
}

#[derive(Default)]
struct ObjectSettings {
    /// Counted from 1; 0 when it isn't told.
    filament: u32,
    parts: Vec<PartSettings>,
}

struct PartSettings {
    object: u32,
    filament: u32,

    /// Changes settings, supports or cuts something away.
    helper: bool,
}

impl Settings {
    /// The model is fine without these, so whatever can't be read is left out.
    fn read(archive: &Archive, package: &mut Package) -> Self {
        let mut settings = Self::default();
        let Ok(file) = archive.read("Metadata/project_settings.config") else { return settings };
        let project: serde_json::Value = serde_json::from_reader(file).unwrap_or_default();

        for (i, color) in project["filament_colour"].as_array().into_iter().flatten().enumerate() {
            let color = color.as_str().and_then(|c| color_of(c).ok());
            settings.filaments.push(color.map_or(0, |c| package.material(format!("Filament {}", i + 1), c)));
        }

        if !settings.filaments.is_empty() {
            settings.objects = read_objects(archive).unwrap_or_default();
        }

        settings
    }

    fn material(&self, filament: u32) -> Option<u32> {
        self.filaments.get((filament as usize).checked_sub(1)?).copied()
    }
}

fn read_objects(archive: &Archive) -> Result<HashMap<u32, ObjectSettings>> {
    let mut objects: HashMap<u32, ObjectSettings> = HashMap::new();
    let mut current: Option<u32> = None;
    let mut in_part = false;

    read_xml(archive, "Metadata/model_settings.config", |event| {
        let (tag, empty) = match event {
            Tag::Open(tag, empty) => (tag, empty),
            Tag::Close(name) => {
                in_part &= name != "part";
                current = current.filter(|_| name != "object");
                return Ok(());
            }
        };

        if tag.local_name().as_ref() == "object" && !empty {
            current = optional(tag, "id")?;
        }

        let Some(object) = current.map(|id| objects.entry(id).or_default()) else { return Ok(()) };

        match tag.local_name().as_ref() {
            "part" => {
                let kind = attribute(tag, "subtype")?;
                let helper = kind.is_some_and(|k| !k.is_empty() && k != "normal_part");
                object.parts.push(PartSettings { object: required(tag, "id")?, filament: 0, helper });
                in_part = !empty;
            }

            "metadata" if attribute(tag, "key")?.as_deref() == Some("extruder") => {
                let filament = optional(tag, "value")?.unwrap_or(0);

                match object.parts.last_mut().filter(|_| in_part) {
                    Some(part) => part.filament = filament,
                    None => object.filament = filament,
                }
            }

            _ => {}
        }

        Ok(())
    })?;

    Ok(objects)
}

/// The materials and images that end up in the model, which are only those that something uses.
struct Paints<'a> {
    package: &'a Package,
    materials: Vec<Material>,
    textures: Vec<Texture>,

    /// By number in the package, and the same for its images, along with the colour behind them.
    solid_of: HashMap<u32, usize>,
    image_of: HashMap<(u32, u32), usize>,

    /// White, for what has its colours at the corners.
    blank: Option<usize>,

    /// Too many colours for a material each.
    many: bool,
    backed: usize,
}

/// What a triangle or rod looks like: the material, and what its corners need.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Look {
    material: usize,
    colors: bool,
    uvs: bool,
}

impl<'a> Paints<'a> {
    fn new(package: &'a Package) -> Self {
        let mut used = vec![false; package.materials.len()];

        for object in package.files.values().flat_map(HashMap::values) {
            let lattice = object.lattice.iter().flat_map(|l| l.materials());
            let own = object.materials.iter().copied().filter(|m| m & VARIED == 0);
            own.chain(lattice).chain([object.material]).for_each(|m| used[m as usize] = true);
        }

        Self {
            package,
            materials: Vec::new(),
            textures: Vec::new(),
            solid_of: HashMap::new(),
            image_of: HashMap::new(),
            blank: None,
            many: used.iter().filter(|u| **u).count() > MOST_MATERIALS,
            backed: package.backed,
        }
    }

    fn color(&self, material: u32) -> [f32; 4] {
        self.package.materials[material as usize].color
    }

    fn solid(&mut self, material: u32) -> Look {
        if self.many && material != 0 {
            return Look { material: self.blank(), colors: true, uvs: false };
        }

        let material = *self.solid_of.entry(material).or_insert_with(|| {
            self.materials.push(self.package.materials[material as usize].clone());

            self.materials.len() - 1
        });

        Look { material, colors: false, uvs: false }
    }

    fn blank(&mut self) -> usize {
        *self.blank.get_or_insert_with(|| {
            self.materials.push(Material::matte(None));

            self.materials.len() - 1
        })
    }

    /// For a triangle with these at its corners.
    fn varied(&mut self, [a, b, c]: [Prop; 3]) -> Look {
        let Some((image, blend)) = a.image else {
            return Look { material: self.blank(), colors: true, uvs: false };
        };

        let texture = &self.package.textures[image as usize];

        // An image with holes needs what is behind it, and that has to be part of the image. Where the corners differ,
        // the first will do.
        let behind = if blend == Blend::Over && texture.transparent { a.material } else { 0 };
        let color = self.color(behind);

        let material = *self.image_of.entry((image, behind)).or_insert_with(|| {
            self.backed += if behind != 0 { texture.pixels } else { 0 };

            let wanted = behind != 0 && self.backed <= MOST_BACKED;
            let backed = wanted.then(|| texture.over(|_| color)).flatten();
            self.textures.push(backed.unwrap_or_else(|| texture.clone()));
            self.materials.push(Material::matte(Some(self.textures.len() - 1)));

            self.materials.len() - 1
        });

        let tinted = |p: &Prop| p.material != 0 && p.image.is_some_and(|(_, blend)| blend == Blend::Multiply);

        Look { material, colors: [a, b, c].iter().any(tinted), uvs: true }
    }
}

impl Look {
    fn part(self, normals: bool) -> Part {
        Part {
            material: self.material,
            normals: normals.then(Vec::new),
            colors: self.colors.then(Vec::new),
            uvs: self.uvs.then(Vec::new),
            ..Part::default()
        }
    }
}

/// Puts objects where they belong, with one part for each material.
struct Scene<'a> {
    package: &'a Package,
    paints: Paints<'a>,
    settings: &'a Settings,
    blocks: Blocks,
    part_of: HashMap<Look, usize>,
    detail: Detail,

    /// What lattices are cut off at, by file and object.
    solids: HashMap<(&'a str, u32), Solid>,

    /// Triangles placed so far, or as much work in vertices.
    triangles: usize,
    visits: usize,
}

impl<'a> Scene<'a> {
    /// `filament` is that of whatever it is part of.
    fn place(&mut self, placed: &'a Placed, outer: &Transform, filament: u32, depth: usize) -> Result<()> {
        let Some(object) = self.package.files.get(&placed.path).and_then(|f| f.get(&placed.object)) else {
            return err(format!("the 3MF places object {}, which isn't there", placed.object));
        };

        self.visits += 1;
        self.triangles += object.triangles.len().max(object.positions.len() / 3) + object.paint_size;

        let rods = object.lattice.as_ref().map_or(0, |l| l.beams.len() + l.balls.len());
        self.triangles = self.triangles.saturating_add(rods.saturating_mul(self.detail.triangles()));

        if depth > DEEPEST {
            return err("the 3MF nests objects too deeply");
        }

        if self.triangles > MOST_TRIANGLES || self.visits > 1_000_000 {
            return err("the 3MF places too many objects");
        }

        if object.helper {
            return Ok(());
        }

        let transform = combine(&placed.transform, outer);

        // Slicers know objects on the plate, and the parts right inside them.
        let settings = self.settings.objects.get(&placed.object).filter(|_| depth == 0);

        let filament = match settings {
            Some(settings) if self.settings.material(settings.filament).is_some() => settings.filament,
            _ => filament.max(1),
        };

        self.add(object, &transform, filament);

        if let Some(lattice) = &object.lattice {
            self.add_lattice(&placed.path, object, lattice, &transform, filament)?;
        }

        object.components.iter().enumerate().try_for_each(|(i, component)| {
            let same = |part: &&PartSettings| part.object == component.object;

            // Parts can share a shape, and then only their order tells them apart.
            let part = settings.and_then(|s| s.parts.get(i).filter(same).or_else(|| s.parts.iter().find(same)));

            if part.is_some_and(|p| p.helper) {
                return Ok(());
            }

            // An object with a single part has its filament for itself.
            let own = part.map(|p| p.filament).filter(|&f| self.settings.material(f).is_some());
            let own = own.filter(|_| object.components.len() > 1);

            self.place(component, &transform, own.unwrap_or(filament), depth + 1)
        })
    }

    fn add_lattice(
        &mut self,
        path: &'a str,
        object: &Object,
        lattice: &Lattice,
        transform: &Transform,
        filament: u32,
    ) -> Result<()> {
        let solid = match lattice.clip {
            None => None,
            Some((id, _)) => {
                let other = self.package.files.get(path).and_then(|f| f.get(&id));

                let Some(other) = other.filter(|o| !o.triangles.is_empty() && o.positions.iter().all(usable)) else {
                    return err("the 3MF cuts off a beam lattice at a shape that isn't there");
                };

                Some(&*self.solids.entry((path, id)).or_insert_with(|| Solid::new(&other.positions, &other.triangles)))
            }
        };

        // Directions stay square to a surface when it is stretched, if they are shrunk by as much.
        let [x, y, z, _] = transform;
        let facing = [cross(y, z), cross(z, x), cross(x, y)];
        let mirrored = dot(x, &facing[0]) < 0.0;
        let base = self.settings.material(filament).unwrap_or(0);
        self.blocks.measure.overlaps = true;

        lattice.build(&object.positions, solid, self.detail, |material, shape| {
            let points: Vec<_> = shape.points.iter().map(|p| apply(transform, p.map(|c| c as f32))).collect();

            if !points.iter().all(usable) {
                return;
            }

            let turned = |t: &[u32; 3]| if mirrored { [t[0], t[2], t[1]] } else { *t };
            shape.triangles.iter().for_each(|t| self.blocks.measure.triangle(turned(t).map(|i| points[i as usize])));

            if self.blocks.only_measures() {
                return;
            }

            let material = if material == 0 { base } else { material };
            let look = self.paints.solid(material);
            let part = self.blocks.lattice(look.part(true));
            let first = part.positions.len() as u32;
            part.indices.extend(shape.triangles.iter().flat_map(turned).map(|i| first + i));
            part.positions.extend(points);

            let color = packed(self.paints.color(material));
            part.colors.iter_mut().for_each(|c| c.resize(part.positions.len(), color));

            let sign = if mirrored { -1.0 } else { 1.0 };

            part.normals.get_or_insert_default().extend(shape.normals.iter().map(|n| {
                let n: [f64; 3] = std::array::from_fn(|i| sign * (0..3).map(|k| n[k] * facing[k][i]).sum::<f64>());
                let long = dot(&n, &n).sqrt();

                n.map(|c| if long > 0.0 { (c / long) as f32 } else { 0.0 })
            }));
        });

        if solid.is_some_and(Solid::gave_up) {
            return err("the 3MF cuts off a beam lattice at a shape that is too complex");
        }

        Ok(())
    }

    fn add(&mut self, object: &Object, transform: &Transform, filament: u32) {
        const NEW: u32 = u32::MAX;

        for corners in &object.triangles {
            let points = corners.map(|c| apply(transform, object.positions[c as usize]));

            if points.iter().all(usable) {
                self.blocks.measure.triangle(points);
            }
        }

        self.blocks.measure.end_body();

        if self.blocks.only_measures() {
            return;
        }

        // Paint cuts triangles into smaller ones.
        let painted = (!object.paint.is_empty() && self.settings.filaments.len() > 1)
            .then(|| Painted::new(&object.positions, &object.triangles, &object.paint));

        let (positions, count) = match &painted {
            Some(painted) => (&painted.positions, painted.pieces.len()),
            None => (&object.positions, object.triangles.len()),
        };

        let corners = |i: u32| match &painted {
            Some(painted) => painted.pieces[i as usize].corners,
            None => object.triangles[i as usize],
        };

        let base = self.settings.material(filament).unwrap_or(0);

        // What each corner has, for triangles that aren't the same all over.
        let varied = |i: u32| {
            let own = object.materials.get(i as usize).filter(|m| painted.is_none() && *m & VARIED != 0)?;

            Some(object.varied[(own & !VARIED) as usize])
        };

        let solid = |i: u32| {
            let piece = painted.as_ref().map(|p| p.pieces[i as usize]);
            let own = object.materials.get(piece.map_or(i, |p| p.source) as usize).copied().unwrap_or(object.material);

            let own = match own & VARIED {
                0 => own,
                _ => self.package.solid(object.varied[(own & !VARIED) as usize][0]),
            };

            let own = if own == 0 { base } else { own };

            piece.and_then(|p| self.settings.material(p.filament)).unwrap_or(own)
        };

        let props = &self.package.props;
        let paints = &mut self.paints;

        let mut look = |i: u32| match varied(i) {
            Some(corners) => paints.varied(corners.map(|p| props[p as usize])),
            None => paints.solid(solid(i)),
        };

        // By look, so that each needs one pass over the triangles that have it.
        let mut order: Vec<u32> = (0..count as u32).collect();
        let mut looks: Vec<Look> = Vec::new();

        if painted.is_some() || !object.materials.is_empty() {
            looks = order.iter().map(|&i| look(i)).collect();
            order.sort_by_key(|&i| looks[i as usize]);
        } else if count > 0 {
            looks.push(look(0));
        }

        let look = |i: u32| *looks.get(i as usize).unwrap_or(&looks[0]);
        let [x, y, z, _] = transform;
        let mirrored = dot(x, &cross(y, z)) < 0.0;
        let mut moved = vec![NEW; positions.len()];

        // The same for points that can have more than one colour or place on the image.
        let mut moved_as: HashMap<(u32, u32), u32> = HashMap::new();

        for run in order.chunk_by(|&a, &b| look(a) == look(b)) {
            let look = look(run[0]);

            let part =
                *self.part_of.entry(look).or_insert_with(|| self.blocks.add_part(look.part(false)));

            for &i in run {
                let mut corners = corners(i);

                // A property, or a material.
                let mut paints = varied(i).unwrap_or_else(|| [if look.colors { VARIED | solid(i) } else { 0 }; 3]);

                if mirrored {
                    corners.swap(1, 2);
                    paints.swap(1, 2);
                }

                let points = corners.map(|c| apply(transform, positions[c as usize]));

                if !points.iter().all(usable) {
                    continue;
                }

                let corners: [u32; 3] = std::array::from_fn(|k| {
                    let index = if look.colors || look.uvs {
                        moved_as.entry((corners[k], paints[k])).or_insert(NEW)
                    } else {
                        &mut moved[corners[k] as usize]
                    };

                    if *index == NEW {
                        let mut vertex = Vertex { position: points[k], ..Vertex::default() };

                        if look.colors || look.uvs {
                            let prop = match paints[k] & VARIED {
                                0 => props[paints[k] as usize],
                                _ => Prop { material: paints[k] & !VARIED, ..Prop::default() },
                            };

                            vertex.color = packed(self.package.materials[prop.material as usize].color);
                            vertex.uv = prop.uv;
                        }

                        *index = self.blocks.vertex(part, vertex);
                    }

                    *index
                });

                if self.blocks.triangle(part, corners) {
                    moved.fill(NEW);
                    moved_as.clear();
                }
            }

            moved_as.clear();

            if run.len() < order.len() {
                for corner in run.iter().flat_map(|&i| corners(i)) {
                    moved[corner as usize] = NEW;
                }
            }
        }
    }
}

fn apply(t: &Transform, p: [f32; 3]) -> [f32; 3] {
    let p = p.map(f64::from);

    std::array::from_fn(|i| (p[0] * t[0][i] + p[1] * t[1][i] + p[2] * t[2][i] + t[3][i]) as f32)
}

/// First `inner`, then `outer`.
fn combine(inner: &Transform, outer: &Transform) -> Transform {
    std::array::from_fn(|row| {
        std::array::from_fn(|i| {
            let sum: f64 = (0..3).map(|k| inner[row][k] * outer[k][i]).sum();

            sum + if row == 3 { outer[3][i] } else { 0.0 }
        })
    })
}

fn dot(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn cross(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[(i + 1) % 3] * b[(i + 2) % 3] - a[(i + 2) % 3] * b[(i + 1) % 3])
}

fn transform(text: Option<&str>) -> Result<Transform> {
    let Some(text) = text else { return Ok(STAY) };
    let numbers: Vec<f64> = text.split_ascii_whitespace().filter_map(|n| n.parse().ok()).collect();

    match numbers.as_chunks::<3>() {
        (rows, []) if rows.len() == 4 && numbers.iter().all(|n| n.is_finite()) => Ok([rows[0], rows[1], rows[2], rows[3]]),
        _ => err("the 3MF has an unreadable transform"),
    }
}

fn file_key(path: &str) -> String {
    path.trim_start_matches('/').to_lowercase()
}

enum Tag<'a, 'b> {
    /// And whether it closes itself, in which case no `Close` follows.
    Open(&'a BytesStart<'b>, bool),
    Close(&'a str),
}

fn read_xml(archive: &Archive, path: &str, mut each: impl FnMut(Tag) -> Result<()>) -> Result<()> {
    let mut reader = quick_xml::Reader::from_reader(archive.read(path)?);
    let mut buffer = Vec::new();

    loop {
        buffer.clear();

        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(tag)) => each(Tag::Open(&tag, false))?,
            Ok(Event::Empty(tag)) => each(Tag::Open(&tag, true))?,
            Ok(Event::End(tag)) => each(Tag::Close(tag.local_name().as_ref()))?,
            Ok(Event::Eof) => return Ok(()),
            Ok(_) => {}
            Err(e) => return err(format!("could not read the 3MF: {e}")),
        }
    }
}

/// Names without their namespace, and raw values. A name that can't be read is an error.
fn attributes<'a>(tag: &'a BytesStart) -> impl Iterator<Item = (Result<&'a str>, std::borrow::Cow<'a, str>)> {
    // Looking for duplicates takes time, for every one of millions of tags.
    let mut attributes = tag.attributes();
    attributes.with_checks(false);

    attributes.map(|a| match a {
        Ok(a) => (Ok(a.key.local_name().into_inner()), a.value),
        Err(e) => (err(format!("could not read the 3MF: {e}")), "".into()),
    })
}

fn attribute(tag: &BytesStart, name: &str) -> Result<Option<String>> {
    for (key, value) in attributes(tag) {
        if key? == name {
            return match quick_xml::escape::unescape(&value) {
                Ok(value) => Ok(Some(value.into_owned())),
                Err(e) => err(format!("could not read the 3MF: {e}")),
            };
        }
    }

    Ok(None)
}

/// A list with spaces between.
fn numbers<T: std::str::FromStr>(tag: &BytesStart, name: &str) -> Result<Vec<T>> {
    let list = attribute(tag, name)?.unwrap_or_default();
    let numbers = list.split_ascii_whitespace().map(|n| n.parse().ok()).collect::<Option<_>>();

    numbers.map_or_else(|| err(format!("the 3MF has unreadable {name}")), Ok)
}

fn optional(tag: &BytesStart, name: &str) -> Result<Option<u32>> {
    match attribute(tag, name)?.map(|v| v.trim().parse()) {
        Some(Err(_)) => err(format!("the 3MF has an unreadable {name}")),
        value => Ok(value.and_then(|v| v.ok())),
    }
}

fn required(tag: &BytesStart, name: &str) -> Result<u32> {
    optional(tag, name)?.map_or_else(|| err(format!("the 3MF has something without its {name}")), Ok)
}
