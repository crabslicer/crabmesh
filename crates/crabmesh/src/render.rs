//! A small software renderer: one lit object on a transparent background with a soft floor shadow.
//!
//! The camera follows model-viewer's conventions (orbit, 30° field of view, automatic framing), so the
//! same orbit string gives the same view.

use std::borrow::Cow;
use std::sync::OnceLock;

use crate::surface::{self, Edge};
use crate::texture::Image;
use crate::{Error, Material, Model, Result, err, model::srgb_to_linear};

pub(crate) type V3 = [f32; 3];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Style {
    #[default]
    Solid,

    /// Solid, with lines along corners and open borders.
    Edges,

    /// Solid, with every triangle outlined.
    Mesh,
}

impl std::str::FromStr for Style {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self> {
        match name {
            "solid" => Ok(Self::Solid),
            "edges" => Ok(Self::Edges),
            "mesh" => Ok(Self::Mesh),
            _ => err(format!("unknown style '{name}': expected solid, edges or mesh")),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderOptions {
    pub width: u32,
    pub height: u32,

    /// Degrees around the vertical axis; 0 looks at the front (+Z).
    pub theta: f32,

    /// Degrees from straight above.
    pub phi: f32,

    /// 1 frames the whole model; smaller moves closer.
    pub distance: f32,
    pub shadow: bool,
    pub style: Style,

    /// Linear RGB for what has no colour of its own, such as an STL.
    pub color: Option<[f32; 3]>,

    /// Shade curved surfaces as curved, where the file gives no normals. Corners stay sharp.
    pub smooth: bool,

    /// Samples per pixel along each axis.
    pub supersample: u32,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            width: 800,
            height: 600,
            theta: 0.0,
            phi: 75.0,
            distance: 1.05,
            shadow: true,
            style: Style::Solid,
            color: None,
            smooth: false,
            supersample: 3,
        }
    }
}

impl RenderOptions {
    /// Set the colour from CSS notation: `#e2562c` or `#fff`.
    pub fn with_color(mut self, hex: &str) -> Result<Self> {
        let digits = hex.strip_prefix('#').unwrap_or(hex);
        let value = u32::from_str_radix(digits, 16).ok().filter(|_| digits.bytes().all(|b| b.is_ascii_hexdigit()));

        let rgb = match (value, digits.len()) {
            (Some(v), 6) => [v >> 16, v >> 8 & 0xFF, v & 0xFF],
            (Some(v), 3) => [v >> 8, v >> 4 & 0xF, v & 0xF].map(|c| c * 17),
            _ => return err(format!("unreadable colour '{hex}': expected e.g. '#e2562c'")),
        };

        self.color = Some(rgb.map(|c| srgb_to_linear(c as f32 / 255.0)));

        Ok(self)
    }

    /// Point the camera with the name of a view, or with an orbit as model-viewer writes it, such as
    /// `30deg 70deg auto` or `0.5rad 70deg 120%`.
    pub fn with_orbit(mut self, orbit: &str) -> Result<Self> {
        if let Some((_, theta, phi)) = VIEWS.iter().find(|v| v.0 == orbit) {
            (self.theta, self.phi) = (*theta, *phi);
            return Ok(self);
        }

        let bad = || crate::Error(format!("unreadable camera orbit '{orbit}': expected e.g. 'top' or '30deg 70deg auto'"));
        let number = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite()).ok_or_else(bad);
        let words: Vec<&str> = orbit.split_ascii_whitespace().collect();
        let (2 | 3, [theta, phi, ..]) = (words.len(), &words[..]) else { return Err(bad()) };

        let angle = |s: &str, auto: f32| match (s, s.strip_suffix("deg"), s.strip_suffix("rad")) {
            ("auto", ..) => Ok(auto),
            (_, Some(deg), _) => number(deg),
            (_, _, Some(rad)) => number(rad).map(f32::to_degrees),
            _ => Err(bad()),
        };

        self.theta = angle(theta, self.theta)?;
        self.phi = angle(phi, self.phi)?;

        match words.get(2) {
            None | Some(&"auto") => {}
            Some(radius) => self.distance = number(radius.strip_suffix('%').ok_or_else(bad)?)? / 100.0,
        }

        Ok(self)
    }
}

/// Name, degrees around, degrees from above.
const VIEWS: [(&str, f32, f32); 7] = [
    ("front", 0.0, 90.0),
    ("back", 180.0, 90.0),
    ("right", 90.0, 90.0),
    ("left", -90.0, 90.0),
    ("top", 0.0, 0.0),
    ("bottom", 0.0, 180.0),
    ("iso", 45.0, 54.7356),
];

/// One full turn around the model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turntable {
    pub frames: u32,
    pub seconds: f32,
}

impl Default for Turntable {
    fn default() -> Self {
        Self { frames: 48, seconds: 4.0 }
    }
}

const FOV_DEGREES: f32 = 30.0;
const EMPTY: u32 = u32::MAX;

pub fn render_png(model: &Model, options: &RenderOptions) -> Result<Vec<u8>> {
    Renderer::new(model).png(options)
}

/// Straight-alpha sRGB, four bytes per pixel.
pub fn render_rgba(model: &Model, options: &RenderOptions) -> Result<Vec<u8>> {
    Renderer::new(model).rgba(options)
}

/// Draws one model many times. What doesn't depend on the camera is worked out once, when first needed.
pub struct Renderer<'m> {
    model: Cow<'m, Model>,
    shadow: OnceLock<Shadow>,
    edges: OnceLock<Vec<Edge>>,
    normals: OnceLock<Vec<[V3; 3]>>,

    /// One for each texture, or nothing where it can't be read after all.
    images: OnceLock<Vec<Option<Image>>>,
}

impl Renderer<'static> {
    pub fn owned(model: Model) -> Self {
        Self::with(Cow::Owned(model))
    }
}

impl<'m> Renderer<'m> {
    pub fn new(model: &'m Model) -> Self {
        Self::with(Cow::Borrowed(model))
    }

    fn with(model: Cow<'m, Model>) -> Self {
        Self {
            model,
            shadow: OnceLock::new(),
            edges: OnceLock::new(),
            normals: OnceLock::new(),
            images: OnceLock::new(),
        }
    }

    pub fn model(&self) -> &Model {
        &self.model
    }

    pub fn png(&self, options: &RenderOptions) -> Result<Vec<u8>> {
        let pixels = self.rgba(options)?;

        encode(options.width, options.height, None, std::iter::once(Ok(pixels)))
    }

    /// Several views side by side in one PNG, all at the same scale. `options` gives the size of each, and each of
    /// `orbits` is what [`RenderOptions::with_orbit`] takes. Up to three share a row; more form a square.
    pub fn sheet_png(&self, options: &RenderOptions, orbits: &[&str]) -> Result<Vec<u8>> {
        if !(1..=16).contains(&orbits.len()) {
            return err("a sheet holds 1 to 16 views");
        }

        let columns = if orbits.len() <= 3 { orbits.len() } else { (orbits.len() - 1).isqrt() + 1 };
        let rows = orbits.len().div_ceil(columns);
        let line = options.width as usize * 4;

        // Checked here too, since the sheet is allocated before the first view is drawn.
        if options.width > 4096 || options.height > 4096 {
            return err("image size must be 1 to 4096 pixels, with 1 to 4 samples per axis");
        }

        let mut sheet = vec![0; line * columns * options.height as usize * rows];

        for (i, orbit) in orbits.iter().enumerate() {
            let view = self.rgba(&options.clone().with_orbit(orbit)?)?;

            for (y, row) in view.chunks_exact(line).enumerate() {
                let at = ((i / columns * options.height as usize + y) * columns + i % columns) * line;
                sheet[at..at + line].copy_from_slice(row);
            }
        }

        let (width, height) = (options.width * columns as u32, options.height * rows as u32);

        encode(width, height, None, std::iter::once(Ok(sheet)))
    }

    /// An animated PNG that turns the model once and repeats. It starts at the camera in `options`.
    pub fn turntable_png(&self, options: &RenderOptions, turn: Turntable) -> Result<Vec<u8>> {
        if !(2..=360).contains(&turn.frames) || !(0.1..=60.0).contains(&turn.seconds) {
            return err("a turntable takes 2 to 360 frames and 0.1 to 60 seconds");
        }

        let frames = (0..turn.frames).map(|i| {
            let theta = options.theta + 360.0 * i as f32 / turn.frames as f32;

            self.rgba(&RenderOptions { theta, ..options.clone() })
        });

        encode(options.width, options.height, Some(turn), frames)
    }

    /// Straight-alpha sRGB, four bytes per pixel.
    pub fn rgba(&self, o: &RenderOptions) -> Result<Vec<u8>> {
        let model = &*self.model;

        if !(1..=4096).contains(&o.width) || !(1..=4096).contains(&o.height) || !(1..=4).contains(&o.supersample) {
            return err("image size must be 1 to 4096 pixels, with 1 to 4 samples per axis");
        }

        if model.triangle_count() == 0 {
            return err("the model contains no triangles");
        }

        let camera = Camera::new(model, o);
        let samples = o.supersample as usize;
        let (w, h) = (o.width as usize * samples, o.height as usize * samples);
        let visible = rasterize(model, &camera, w, h);
        let shadow = o.shadow.then(|| self.shadow.get_or_init(|| Shadow::new(model, camera.radius)));

        let paint = Paint {
            model,
            ends: model
                .parts
                .iter()
                .scan(0, |end, p| {
                    *end += p.indices.len() as u32 / 3;

                    Some(*end)
                })
                .collect(),
            camera: &camera,
            looks: model
                .parts
                .iter()
                .map(|p| Look::new(&model.materials[p.material], o.color.filter(|_| p.is_plain(&model.materials))))
                .collect(),
            images: self.images.get_or_init(|| Image::all(&model.textures)),
            normals: o.smooth.then(|| &self.normals.get_or_init(|| surface::smooth_normals(model))[..]),
            display: Display::new(),
        };

        let lines = (o.style != Style::Solid).then(|| {
            let edges = self.edges.get_or_init(|| surface::edges(model));

            Lines::new(edges, o, &camera, &visible, w, h, &paint.looks)
        });

        let count = (samples * samples) as f32;
        let mut out = Vec::with_capacity((o.width * o.height * 4) as usize);

        for y in 0..o.height as usize {
            for x in 0..o.width as usize {
                // Coverage is per sample, but light is worked out once per triangle in the pixel, as graphics
                // cards do. It barely changes within a pixel, and it is the expensive part.
                let mut lit: (u32, V3, f32) = (EMPTY, [0.0; 3], 0.0);

                // Premultiplied sum, in display space like a browser's own antialiasing.
                let mut sum = [0f32; 4];

                for sy in y * samples..(y + 1) * samples {
                    for sx in x * samples..(x + 1) * samples {
                        let hit = visible[sy * w + sx].1;

                        if hit != lit.0 {
                            lit = (EMPTY, [0.0; 3], 0.0);

                            if hit != EMPTY {
                                let (rgb, alpha) = paint.shade(hit, camera.ray(sx as f32 + 0.5, sy as f32 + 0.5));
                                lit = (hit, rgb, alpha);
                            }
                        }

                        let (mut rgb, mut alpha) = (scale(lit.1, lit.2), lit.2);

                        if let Some(lines) = lines.as_ref().filter(|l| l.mask[sy * w + sx]) {
                            rgb = add(scale(rgb, 1.0 - lines.opacity), scale(lines.color, lines.opacity));
                            alpha += (1.0 - alpha) * lines.opacity;
                        }

                        for i in 0..3 {
                            sum[i] += rgb[i];
                        }

                        sum[3] += alpha;
                    }
                }

                // The blurred shadow is even smoother: once per pixel, and only where something lets it through.
                if let Some(shadow) = shadow.filter(|_| sum[3] < count) {
                    let middle = |v: usize| (v * samples) as f32 + samples as f32 / 2.0;
                    sum[3] += (count - sum[3]) * shadow.at(&camera, camera.ray(middle(x), middle(y)));
                }

                let scale = if sum[3] > 0.0 { 255.0 / sum[3] } else { 0.0 };
                out.extend([sum[0], sum[1], sum[2]].map(|c| (c * scale + 0.5) as u8));
                out.push((sum[3] / count * 255.0 + 0.5) as u8);
            }
        }

        Ok(out)
    }
}

fn encode(
    width: u32,
    height: u32,
    turn: Option<Turntable>,
    frames: impl Iterator<Item = Result<Vec<u8>>>,
) -> Result<Vec<u8>> {
    let failed = |e: png::EncodingError| Error(format!("could not encode the PNG: {e}"));
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);

    if let Some(turn) = turn {
        encoder.set_animated(turn.frames, 0).map_err(failed)?;

        let delay = (turn.seconds * 1000.0 / turn.frames as f32).round().max(1.0) as u16;
        encoder.set_frame_delay(delay, 1000).map_err(failed)?;
    }

    let mut writer = encoder.write_header().map_err(failed)?;

    for frame in frames {
        writer.write_image_data(&frame?).map_err(failed)?;
    }

    writer.finish().map_err(failed)?;

    Ok(out)
}

/// What light needs to know of a surface.
#[derive(Clone, Copy)]
struct Look {
    color: [f32; 4],
    metallic: f32,
    roughness: f32,
    texture: Option<usize>,
}

impl Look {
    fn new(m: &Material, color: Option<V3>) -> Self {
        let color = color.map_or(m.color, |[r, g, b]| [r, g, b, 1.0]);

        Self { color, metallic: m.metallic, roughness: m.roughness, texture: m.texture }
    }

    fn times(self, by: [f32; 4]) -> Self {
        Self { color: std::array::from_fn(|i| self.color[i] * by[i]), ..self }
    }
}

/// The samples that a line covers.
struct Lines {
    mask: Vec<bool>,
    color: V3,
    opacity: f32,
}

impl Lines {
    fn new(
        edges: &[Edge],
        o: &RenderOptions,
        camera: &Camera,
        visible: &[(f32, u32)],
        w: usize,
        h: usize,
        looks: &[Look],
    ) -> Self {
        let drawn = || edges.iter().filter(|e| e.sharp || o.style == Style::Mesh);

        // Lines keep their weight whatever the size of the picture.
        let pixel = o.supersample as f32;
        let weight = if o.style == Style::Mesh { 0.8 } else { 1.5 };
        let half = (o.width.min(o.height) as f32 / 600.0 * weight).max(0.8) * pixel / 2.0;

        // A line lies in the surface it belongs to, so bring it slightly closer or it would lose half its samples.
        let lift = camera.radius * 0.004;

        let mut mask = vec![false; w * h];
        let (mut length, mut count) = (0f64, 0usize);

        for edge in drawn() {
            let [a, b] = edge.ends.map(|p| camera.project(p, lift));
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let long = (dx * dx + dy * dy).sqrt();
            length += long as f64;
            count += 1;

            // Out to the side by half the width, and as far past the ends, so that corners close.
            let (ux, uy) = if long > 1e-3 { (dx / long * half, dy / long * half) } else { (half, 0.0) };

            let corner = |p: V3, along: f32, side: f32| {
                [p[0] + ux * along - uy * side, p[1] + uy * along + ux * side, p[2]]
            };

            let quad = [corner(a, -1.0, -1.0), corner(b, 1.0, -1.0), corner(b, 1.0, 1.0), corner(a, -1.0, 1.0)];

            for t in [[quad[0], quad[1], quad[2]], [quad[0], quad[2], quad[3]]] {
                fill(t, w, h, |x, y, bary| {
                    let inv = t[0][2] * bary[0] + t[1][2] * bary[1] + t[2][2] * bary[2];

                    if inv >= visible[y * w + x].0 {
                        mask[y * w + x] = true;
                    }
                });
            }
        }

        // Where triangles are only a few pixels wide, full lines would turn the model black.
        let opacity = match o.style {
            Style::Mesh => ((length / count.max(1) as f64) as f32 / pixel / 14.0).clamp(0.12, 0.75),
            _ => 0.9,
        };

        let light = looks.iter().map(|m| m.color[0] * 0.2 + m.color[1] * 0.7 + m.color[2] * 0.1);
        let dark_model = light.fold(0.0, f32::max) < 0.06;

        Self { mask, color: if dark_model { [0.85; 3] } else { [0.10, 0.13, 0.12] }, opacity }
    }
}

struct Camera {
    eye: V3,
    right: V3,
    up: V3,
    forward: V3,

    /// Pixels per unit at distance 1.
    focal: f32,

    /// How wide one pixel of the picture is at distance 1.
    pixel: f32,
    center: [f32; 2],
    radius: f32,
}

impl Camera {
    fn new(model: &Model, o: &RenderOptions) -> Self {
        let (min, max) = model.bounds();
        let target = scale(add(min, max), 0.5);
        let points = model.parts.iter().flat_map(|p| &p.positions);
        let radius = points.map(|p| dot(sub(*p, target), sub(*p, target))).fold(0.0, f32::max).sqrt().max(1e-12);

        // Portrait images are limited by their width, so fit the narrower side.
        let half = (FOV_DEGREES / 2.0).to_radians();
        let (w, h) = ((o.width * o.supersample) as f32, (o.height * o.supersample) as f32);
        let focal = w.min(h) / 2.0 / half.tan();

        // Always outside the bounding sphere, so nothing ever needs clipping.
        let distance = (radius / half.sin() * o.distance).max(radius * 1.05);

        // Not quite vertical, where "up" would be undefined.
        let (theta, phi) = (o.theta.to_radians(), o.phi.clamp(0.1, 179.9).to_radians());
        let back = [phi.sin() * theta.sin(), phi.cos(), phi.sin() * theta.cos()];
        let right = [theta.cos(), 0.0, -theta.sin()];

        Self {
            eye: add(target, scale(back, distance)),
            right,
            up: cross(back, right),
            forward: scale(back, -1.0),
            focal,
            pixel: o.supersample as f32 / focal,
            center: [w / 2.0, h / 2.0],
            radius,
        }
    }

    /// Screen x and y, and 1/depth, which interpolates linearly on screen.
    /// `lift` brings the depth closer by that much.
    fn project(&self, p: V3, lift: f32) -> V3 {
        let d = sub(p, self.eye);
        let depth = dot(d, self.forward);
        let k = self.focal / depth;

        [self.center[0] + dot(d, self.right) * k, self.center[1] - dot(d, self.up) * k, 1.0 / (depth - lift)]
    }

    fn ray(&self, x: f32, y: f32) -> V3 {
        let (x, y) = ((x - self.center[0]) / self.focal, (self.center[1] - y) / self.focal);

        normalize(add(self.forward, add(scale(self.right, x), scale(self.up, y))))
    }
}

/// The nearest triangle per sample, as (1/depth, triangle number counted across all parts).
fn rasterize(model: &Model, camera: &Camera, w: usize, h: usize) -> Vec<(f32, u32)> {
    let mut buffer = vec![(0f32, EMPTY); w * h];
    let mut id = 0;

    for part in &model.parts {
        let screen: Vec<V3> = part.positions.iter().map(|p| camera.project(*p, 0.0)).collect();

        for t in part.indices.chunks_exact(3) {
            let [a, b, c] = [screen[t[0] as usize], screen[t[1] as usize], screen[t[2] as usize]];

            fill([a, b, c], w, h, |x, y, bary| {
                let inv = a[2] * bary[0] + b[2] * bary[1] + c[2] * bary[2];
                let sample = &mut buffer[y * w + x];

                if inv > sample.0 {
                    *sample = (inv, id);
                }
            });

            id += 1;
        }
    }

    buffer
}

/// Visit every sample centre inside a 2D triangle, of either winding, with its barycentrics.
fn fill(t: [V3; 3], w: usize, h: usize, mut visit: impl FnMut(usize, usize, V3)) {
    let p = t.map(|v| [v[0] as f64, v[1] as f64]);
    let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);

    if area == 0.0 || !area.is_finite() {
        return;
    }

    // Samples sit at pixel centres; casting to usize clamps negatives to zero.
    let low = |i: usize| (p[0][i].min(p[1][i]).min(p[2][i]) - 0.5).ceil() as usize;
    let high = |i: usize, size: usize| ((p[0][i].max(p[1][i]).max(p[2][i]) + 0.5).floor().max(0.0) as usize).min(size);
    let (x0, x1, y0, y1) = (low(0), high(0, w), low(1), high(1, h));

    // Weight i is zero on the edge opposite corner i, and linear in x and y.
    let edges: [[f64; 3]; 3] = std::array::from_fn(|i| {
        let (a, b) = (p[(i + 1) % 3], p[(i + 2) % 3]);
        let (dx, dy) = (-(b[1] - a[1]) / area, (b[0] - a[0]) / area);

        [dx, dy, -(dx * a[0] + dy * a[1])]
    });

    for y in y0..y1 {
        // Where this row crosses the triangle, a sample wider on each side; the test below has the last word.
        // Long thin triangles fill very little of the box around them.
        let (mut from, mut to) = (x0 as f64, x1 as f64);

        for [dx, dy, c] in edges {
            let crossing = -(dy * (y as f64 + 0.5) + c) / dx - 0.5;

            if dx > 0.0 {
                from = from.max(crossing - 1.0);
            } else if dx < 0.0 {
                to = to.min(crossing + 2.0);
            }
        }

        for x in from as usize..to.max(0.0) as usize {
            let b = edges.map(|e| e[0] * (x as f64 + 0.5) + e[1] * (y as f64 + 0.5) + e[2]);

            if b[0] >= 0.0 && b[1] >= 0.0 && b[2] >= 0.0 {
                visit(x, y, b.map(|v| v as f32));
            }
        }
    }
}

/// Everything that decides the colour of a triangle.
struct Paint<'a> {
    model: &'a Model,

    /// How many triangles there are up to the end of each part.
    ends: Vec<u32>,
    camera: &'a Camera,

    /// One for each part.
    looks: Vec<Look>,
    images: &'a [Option<Image>],

    /// For all triangles across parts, when shading smoothly.
    normals: Option<&'a [[V3; 3]]>,
    display: Display,
}

impl Paint<'_> {
    fn shade(&self, id: u32, ray: V3) -> (V3, f32) {
        let which = self.ends.partition_point(|&end| end <= id);
        let part = &self.model.parts[which];
        let at = (id - which.checked_sub(1).map_or(0, |i| self.ends[i])) as usize * 3;
        let corners: [usize; 3] = std::array::from_fn(|i| part.indices[at + i] as usize);
        let [a, b, c] = corners.map(|i| part.positions[i]);
        let face = cross(sub(b, a), sub(c, a));

        // Both sides are drawn: meshes with flipped triangles are common and shouldn't show holes.
        let side = if dot(face, ray) > 0.0 { -1.0 } else { 1.0 };
        let mut normal = scale(normalize(face), side);

        // The file's own normals know better than ours.
        let given = part.normals.as_ref().map(|n| corners.map(|i| n[i]));
        let normals = given.or_else(|| self.normals.map(|n| n[id as usize]));
        let mut look = self.looks[which];
        let image = look.texture.and_then(|t| self.images[t].as_ref()).zip(part.uvs.as_ref());

        if normals.is_some() || part.colors.is_some() || image.is_some() {
            // Where the ray meets the triangle's plane, as barycentrics.
            let t = dot(sub(a, self.camera.eye), face) / dot(ray, face);
            let hit = add(self.camera.eye, scale(ray, t));
            let area = dot(face, face);
            let u = dot(cross(sub(c, b), sub(hit, b)), face) / area;
            let v = dot(cross(sub(a, c), sub(hit, c)), face) / area;
            let shares = [u, v, 1.0 - u - v];

            if let Some([na, nb, nc]) = normals {
                let smooth = add(add(scale(na, u), scale(nb, v)), scale(nc, shares[2]));

                if dot(smooth, smooth) > 1e-6 {
                    normal = scale(normalize(smooth), side);
                }
            }

            if let Some(colors) = &part.colors {
                let sum = |i: usize| (0..3).map(|k| colors[corners[k]][i] as f32 / 65535.0 * shares[k]).sum::<f32>();
                look = look.times([0, 1, 2, 3].map(|i| sum(i).clamp(0.0, 1.0)));
            }

            if let Some((image, uvs)) = image {
                let [p, q, r] = corners.map(|i| uvs[i]);
                let at = [0, 1].map(|i| p[i] * shares[0] + q[i] * shares[1] + r[i] * shares[2]);

                // How much of the image one pixel covers. More of it when seen at an angle, though only one way:
                // halfway is a fair compromise between blur and noise.
                let covers = (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
                let facing = (dot(face, ray).abs() / area.sqrt()).max(0.05);
                let spread = (covers.abs() * image.size() / area.sqrt() / facing).sqrt() * t.abs() * self.camera.pixel;
                look = look.times(image.at(at, spread));
            }
        }

        (tone_map(light(&look, normal, ray), &self.display), look.color[3])
    }
}

/// A virtual photo studio, fixed in the world like model-viewer's: a bright ceiling, a grey floor and
/// four softboxes. `spread` blurs it, from a mirror (0) to fully diffuse (1).
fn studio(d: V3, spread: f32) -> f32 {
    // Direction, brightness.
    const BOXES: [(V3, f32); 4] =
        [([0.48, 0.64, 0.60], 0.85), ([-0.80, 0.36, 0.48], 0.35), ([0.0, 0.50, -0.866], 0.5), ([0.28, 0.0, 0.96], 0.45)];

    let sharpness = 1.0 / (0.04 + 0.9 * spread);
    let sky = 0.13 + 0.24 * smoothstep(-0.25 - spread, 0.25 + spread, d[1]);

    // Widening a lobe has to dim it by as much, or rough surfaces would gain light.
    let lobe = |(dir, power): &(V3, f32)| {
        let energy = (0.30 * sharpness).min(1.6);

        power * energy * falloff((dot(d, *dir) - 1.0) * sharpness)
    };

    sky + BOXES.iter().map(lobe).sum::<f32>()
}

/// Close to `exp` for negative numbers, and several times faster in WebAssembly, which has no such instruction.
fn falloff(x: f32) -> f32 {
    (0..8).fold(1.0 + x / 256.0, |v, _| v * v)
}

fn light(m: &Look, n: V3, ray: V3) -> V3 {
    let facing = (-dot(n, ray)).clamp(0.0, 1.0);
    let mirror = sub(ray, scale(n, 2.0 * dot(ray, n)));
    let diffuse = studio(n, 1.0);
    let specular = studio(mirror, m.roughness * m.roughness);

    std::array::from_fn(|i| {
        let base = m.color[i];
        let f0 = 0.04 + (base - 0.04) * m.metallic;
        let fresnel = f0 + ((1.0 - m.roughness).max(f0) - f0) * (1.0 - facing).powi(5);

        base * (1.0 - m.metallic) * diffuse + fresnel * specular
    })
}

/// Khronos PBR Neutral, model-viewer's default, then sRGB.
fn tone_map(c: V3, display: &Display) -> V3 {
    const START: f32 = 0.8 - 0.04;
    const DESATURATION: f32 = 0.15;

    let low = c[0].min(c[1]).min(c[2]);
    let offset = if low < 0.08 { low - 6.25 * low * low } else { 0.04 };
    let mut c = c.map(|v| v - offset);
    let peak = c[0].max(c[1]).max(c[2]);

    if peak >= START {
        let d = 1.0 - START;
        let new_peak = 1.0 - d * d / (peak + d - START);
        let g = 1.0 - 1.0 / (DESATURATION * (peak - new_peak) + 1.0);
        c = c.map(|v| v * new_peak / peak * (1.0 - g) + new_peak * g);
    }

    c.map(|v| display.encode(v))
}

/// Linear light to sRGB by table: `powf` for every pixel is slow in WebAssembly.
struct Display([f32; Display::STEPS + 2]);

impl Display {
    const STEPS: usize = 2048;

    fn new() -> Self {
        Self(std::array::from_fn(|i| {
            let v = i as f32 / Self::STEPS as f32;

            if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
        }))
    }

    fn encode(&self, v: f32) -> f32 {
        let at = v.clamp(0.0, 1.0) * Self::STEPS as f32;
        let i = at as usize;

        self.0[i] + (self.0[i + 1] - self.0[i]) * (at - i as f32)
    }
}

/// The model's outline seen from above, blurred, lying on the floor beneath it.
struct Shadow {
    floor: f32,
    origin: [f32; 2],
    cell: f32,
    map: Vec<f32>,
}

impl Shadow {
    const SIZE: usize = 256;
    const STRENGTH: f32 = 0.42;

    fn new(model: &Model, radius: f32) -> Self {
        let (min, max) = model.bounds();
        let span = (max[0] - min[0]).max(max[2] - min[2]) + radius * 0.9;
        let cell = span / Self::SIZE as f32;
        let origin = [(min[0] + max[0] - span) / 2.0, (min[2] + max[2] - span) / 2.0];
        let mut map = vec![0f32; Self::SIZE * Self::SIZE];

        for part in &model.parts {
            let flat = |i: u32| {
                let p = part.positions[i as usize];

                [(p[0] - origin[0]) / cell, (p[2] - origin[1]) / cell, 0.0]
            };

            for t in part.indices.chunks_exact(3) {
                fill([flat(t[0]), flat(t[1]), flat(t[2])], Self::SIZE, Self::SIZE, |x, y, _| map[y * Self::SIZE + x] = 1.0);
            }
        }

        // Three box blurs are close to a Gaussian. Each pass blurs rows and transposes.
        let reach = (radius * 0.12 / cell).round().max(1.0) as usize;

        for _ in 0..6 {
            map = blur_and_transpose(&map, Self::SIZE, reach);
        }

        // Just below the model, so its underside wins.
        Self { floor: min[1] - radius * 1e-3, origin, cell, map }
    }

    fn at(&self, camera: &Camera, ray: V3) -> f32 {
        let t = (self.floor - camera.eye[1]) / ray[1];

        if ray[1] >= 0.0 || t <= 0.0 {
            return 0.0; // seen from below, the floor is invisible
        }

        let place = |axis: usize, o: f32| (camera.eye[axis] + ray[axis] * t - o) / self.cell - 0.5;
        let (x, y) = (place(0, self.origin[0]), place(2, self.origin[1]));
        let last = (Self::SIZE - 1) as f32;

        if !(0.0..last).contains(&x) || !(0.0..last).contains(&y) {
            return 0.0;
        }

        let at = |dx: usize, dy: usize| self.map[(y as usize + dy) * Self::SIZE + x as usize + dx];
        let (fx, fy) = (x.fract(), y.fract());
        let top = at(0, 0) * (1.0 - fx) + at(1, 0) * fx;
        let bottom = at(0, 1) * (1.0 - fx) + at(1, 1) * fx;

        (top * (1.0 - fy) + bottom * fy) * Self::STRENGTH
    }
}

fn blur_and_transpose(map: &[f32], size: usize, reach: usize) -> Vec<f32> {
    let mut out = vec![0f32; size * size];
    let window = (reach * 2 + 1) as f32;

    for (y, line) in map.chunks_exact(size).enumerate() {
        let mut sum: f32 = line[..reach.min(size)].iter().sum();

        for x in 0..size {
            sum += line.get(x + reach).unwrap_or(&0.0);
            out[x * size + y] = sum / window;
            sum -= if x >= reach { line[x - reach] } else { 0.0 };
        }
    }

    out
}

fn smoothstep(a: f32, b: f32, v: f32) -> f32 {
    let t = ((v - a) / (b - a)).clamp(0.0, 1.0);

    t * t * (3.0 - 2.0 * t)
}
pub(crate) fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub(crate) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn scale(a: V3, k: f32) -> V3 {
    a.map(|v| v * k)
}
pub(crate) fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub(crate) fn normalize(a: V3) -> V3 {
    let len = dot(a, a).sqrt();

    if len > 0.0 { scale(a, 1.0 / len) } else { a }
}
