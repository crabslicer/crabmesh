//! Images on a surface: PNG and JPEG, kept as they came until something has to be drawn.

use std::io::Cursor;
use std::sync::Arc;

use jpeg_decoder::{Decoder as JpegDecoder, PixelFormat};

use crate::model::srgb_to_linear;

/// Pixels in one image. A file of a few kilobytes can unpack to gigabytes.
const MOST_PIXELS: usize = 8192 * 8192;
/// The same for all images of a model.
pub(crate) const MOST_IN_ALL: usize = 2 * MOST_PIXELS;

/// What lies beyond the edge of an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Wrap {
    #[default]
    Repeat,
    Mirror,
    Clamp,
}

/// An image, and how it covers a surface.
#[derive(Debug, Clone, PartialEq)]
pub struct Texture {
    pub(crate) data: Arc<[u8]>,
    pub(crate) jpeg: bool,
    pub(crate) pixels: usize,

    /// Whether anything shows through it.
    pub transparent: bool,

    /// Sideways, and up and down.
    pub wrap: [Wrap; 2],

    /// Hard pixels when seen up close.
    pub nearest: bool,
}

impl Texture {
    /// From a PNG or JPEG file, or nothing if it is something else, or broken.
    pub fn new(data: Vec<u8>) -> Option<Self> {
        let jpeg = data.starts_with(b"\xFF\xD8");

        let (transparent, pixels) = if jpeg {
            let mut decoder = JpegDecoder::new(&data[..]);
            decoder.read_info().ok()?;

            let info = decoder.info()?;
            let pixels = info.width as usize * info.height as usize;

            if !(1..=MOST_PIXELS).contains(&pixels) {
                return None;
            }

            (false, pixels)
        } else {
            let mut image = png_reader(&data)?;
            let see_through = image.info().color_type.samples() % 2 == 0 || image.info().trns.is_some();
            let pixels = image.info().width as usize * image.info().height as usize;

            // Many images could be transparent, but aren't. Viewers draw those that say so with less care.
            let transparent = see_through && loop {
                match image.next_row().ok()? {
                    Some(row) if row.data().as_chunks::<4>().0.iter().any(|p| p[3] < 255) => break true,
                    Some(_) => {}
                    None => break false,
                }
            };

            (transparent, pixels)
        };

        Some(Self { data: data.into(), jpeg, pixels, transparent, wrap: Default::default(), nearest: false })
    }

    /// The PNG or JPEG file.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn mime(&self) -> &'static str {
        if self.jpeg { "image/jpeg" } else { "image/png" }
    }

    /// Width, height and pixels.
    fn decode(&self) -> Option<(usize, usize, Vec<[u8; 4]>)> {
        if self.jpeg {
            let mut decoder = JpegDecoder::new(&self.data[..]);
            let bytes = decoder.decode().ok()?;
            let info = decoder.info()?;

            let pixels: Vec<_> = match info.pixel_format {
                PixelFormat::RGB24 => bytes.as_chunks::<3>().0.iter().map(|&[r, g, b]| [r, g, b, 255]).collect(),
                PixelFormat::L8 => bytes.iter().map(|&v| [v, v, v, 255]).collect(),
                PixelFormat::L16 => bytes.as_chunks::<2>().0.iter().map(|v| [v[1], v[1], v[1], 255]).collect(),
                PixelFormat::CMYK32 => {
                    let ink = |c: u8, k: u8| ((255 - c as u32) * (255 - k as u32) / 255) as u8;
                    let cmyk = bytes.as_chunks::<4>().0.iter();

                    cmyk.map(|&[c, m, y, k]| [ink(c, k), ink(m, k), ink(y, k), 255]).collect()
                }
            };

            let (w, h) = (info.width as usize, info.height as usize);

            return (pixels.len() == w * h).then_some((w, h, pixels));
        }

        let mut image = png_reader(&self.data)?;
        let (w, h) = (image.info().width as usize, image.info().height as usize);
        let mut pixels = vec![[0; 4]; w * h];
        image.next_frame(pixels.as_flattened_mut()).ok()?;

        Some((w, h, pixels))
    }

    /// The same with another image behind it, which covers the surface in the same way.
    pub(crate) fn over_image(&self, other: &Self) -> Option<Self> {
        let image = Image::new(other)?;

        self.over(|uv| image.at(uv, 1.0))
    }

    /// The same with something behind it: a colour in linear light for each place.
    pub(crate) fn over(&self, behind: impl Fn([f32; 2]) -> [f32; 4]) -> Option<Self> {
        let (w, h, mut pixels) = self.decode()?;
        let table = linear_table();

        for (i, p) in pixels.iter_mut().enumerate() {
            let [r, g, b, a] = linear(*p, &table);
            let color = behind([((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32]);
            let whole = a + color[3] * (1.0 - a);

            let mix = |top: f32, below: f32| {
                let sum = top * a + below * color[3] * (1.0 - a);

                if whole > 0.0 { srgb(sum / whole) } else { 0 }
            };

            *p = [mix(r, color[0]), mix(g, color[1]), mix(b, color[2]), (whole * 255.0 + 0.5) as u8];
        }

        let mut data = Vec::new();
        let mut encoder = png::Encoder::new(&mut data, w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.write_header().ok()?.write_image_data(pixels.as_flattened()).ok()?;

        let transparent = pixels.iter().any(|p| p[3] < 255);

        Some(Self { data: data.into(), jpeg: false, transparent, ..self.clone() })
    }
}

/// Gives four bytes per pixel, whatever is in the file.
fn png_reader(data: &[u8]) -> Option<png::Reader<Cursor<&[u8]>>> {
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);

    let info = decoder.read_header_info().ok()?;

    if info.width as usize * info.height as usize > MOST_PIXELS {
        return None;
    }

    decoder.read_info().ok()
}

fn linear_table() -> [f32; 256] {
    std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0))
}

fn linear([r, g, b, a]: [u8; 4], table: &[f32; 256]) -> [f32; 4] {
    [table[r as usize], table[g as usize], table[b as usize], a as f32 / 255.0]
}

fn srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let v = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };

    (v * 255.0 + 0.5) as u8
}

struct Level {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 4]>,
}

/// An image ready to be drawn, along with smaller and smaller copies for when it is far away.
pub(crate) struct Image {
    levels: Vec<Level>,
    wrap: [Wrap; 2],
    nearest: bool,
    transparent: bool,
    table: [f32; 256],
}

impl Image {
    /// Those that would take too much memory are left out.
    pub fn all(textures: &[Texture]) -> Vec<Option<Self>> {
        let mut left = MOST_IN_ALL;
        let mut fits = |t: &Texture| left.checked_sub(t.pixels).inspect(|l| left = *l).is_some();

        textures.iter().map(|t| if fits(t) { Self::new(t) } else { None }).collect()
    }

    pub fn new(texture: &Texture) -> Option<Self> {
        let (width, height, pixels) = texture.decode()?;
        let table = linear_table();

        // Finding the byte for a colour by table too: there are millions of them.
        let bytes: Vec<u8> = (0..=4096).map(|i| srgb((i as f32 / 4096.0).powi(2))).collect();
        let mut levels = vec![Level { width, height, pixels }];

        while let Some(last) = levels.last().filter(|l| l.width > 1 || l.height > 1) {
            let (width, height) = ((last.width / 2).max(1), (last.height / 2).max(1));

            let pixels = (0..width * height)
                .map(|i| {
                    let (x, y) = (i % width * 2, i / width * 2);

                    let four = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| {
                        let at = (y + dy).min(last.height - 1) * last.width + (x + dx).min(last.width - 1);

                        (linear(last.pixels[at], &table), 0.25)
                    });

                    let [r, g, b, a] = blend(&four);
                    let byte = |v: f32| bytes[(v.sqrt() * 4096.0 + 0.5) as usize];

                    [byte(r), byte(g), byte(b), (a * 255.0 + 0.5) as u8]
                })
                .collect();

            levels.push(Level { width, height, pixels });
        }

        Some(Self { levels, wrap: texture.wrap, nearest: texture.nearest, transparent: texture.transparent, table })
    }

    /// Pixels in the whole image.
    pub fn size(&self) -> f32 {
        (self.levels[0].width * self.levels[0].height) as f32
    }

    /// Linear, with `spread` as how many of its pixels go into one of the picture, along each axis.
    pub fn at(&self, uv: [f32; 2], spread: f32) -> [f32; 4] {
        let far = spread.max(1.0).log2().min((self.levels.len() - 1) as f32);
        let level = far as usize;
        let near = self.level(level, uv, self.nearest && far == 0.0);
        let part = far - level as f32;
        let mut color = near;

        if part > 0.0 {
            color = blend(&[(near, 1.0 - part), (self.level(level + 1, uv, false), part)]);
        }

        if !self.transparent {
            color[3] = 1.0;
        }

        color
    }

    fn level(&self, level: usize, [u, v]: [f32; 2], nearest: bool) -> [f32; 4] {
        let Level { width, height, pixels } = &self.levels[level];

        let pixel = |x: i64, y: i64| {
            let at = wrapped(y, *height, self.wrap[1]) * width + wrapped(x, *width, self.wrap[0]);

            linear(pixels[at], &self.table)
        };

        // Far enough for any real surface, and keeps the sums below from overflowing.
        let place = |v: f32, size: usize| (v.clamp(-1e6, 1e6) as f64) * size as f64;
        let (x, y) = (place(u, *width), place(v, *height));

        if nearest {
            return pixel(x.floor() as i64, y.floor() as i64);
        }

        let (x, y) = (x - 0.5, y - 0.5);
        let (fx, fy) = ((x - x.floor()) as f32, (y - y.floor()) as f32);
        let (x, y) = (x.floor() as i64, y.floor() as i64);

        blend(&[
            (pixel(x, y), (1.0 - fx) * (1.0 - fy)),
            (pixel(x + 1, y), fx * (1.0 - fy)),
            (pixel(x, y + 1), (1.0 - fx) * fy),
            (pixel(x + 1, y + 1), fx * fy),
        ])
    }
}

fn wrapped(i: i64, size: usize, wrap: Wrap) -> usize {
    let size = size as i64;

    let i = match wrap {
        Wrap::Repeat => i.rem_euclid(size),
        Wrap::Clamp => i.clamp(0, size - 1),
        Wrap::Mirror => {
            let i = i.rem_euclid(size * 2);

            i.min(size * 2 - 1 - i)
        }
    };

    i as usize
}

/// The more transparent, the less a colour counts: what is hidden is often black.
fn blend(colors: &[([f32; 4], f32)]) -> [f32; 4] {
    let alpha: f32 = colors.iter().map(|(c, share)| c[3] * share).sum();
    let channel = |i: usize| colors.iter().map(|(c, share)| c[i] * c[3] * share).sum::<f32>() / alpha;

    if alpha > 0.0 { [channel(0).min(1.0), channel(1).min(1.0), channel(2).min(1.0), alpha.min(1.0)] } else { [0.0; 4] }
}
