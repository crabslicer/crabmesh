//! Images and colours that change within a triangle, from OBJ and GLB files.

use crabmesh::{Format, Model, Reader, RenderOptions, Simplify, Texture, glb, parse, render::render_rgba};

/// Red and green above blue and yellow.
const JPEG: &[u8] = include_bytes!("four.jpg");
const COLORS: [[u8; 4]; 4] = [[220, 40, 40, 255], [40, 200, 40, 255], [40, 60, 220, 255], [230, 210, 40, 255]];

fn png(width: usize, height: usize, pixel: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);

    let pixels: Vec<_> = (0..width * height).flat_map(|i| pixel(i % width, i / width)).collect();
    encoder.write_header().unwrap().write_image_data(&pixels).unwrap();

    out
}

fn four() -> Vec<u8> {
    png(16, 16, |x, y| COLORS[y / 8 * 2 + x / 8])
}

/// A square that faces the front, with the whole image on it.
fn square(extra: &str) -> String {
    format!("{extra}v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nusemtl a\nf 1/1 2/2 3/3 4/4\n")
}

fn read(text: &str, mtl: &str, images: &[(&str, &[u8])]) -> Model {
    let mut reader = Reader::new(Format::Obj, Simplify::None, Some(mtl.as_bytes()));

    for (name, data) in images {
        reader.add_image(name, data.to_vec());
    }

    reader.push(text.as_bytes()).unwrap();

    reader.finish().unwrap()
}

/// The colours in the middle of each quarter: above left, above right, below left and below right.
fn quarters(model: &Model) -> [[u8; 4]; 4] {
    let options = RenderOptions { width: 200, height: 200, shadow: false, ..Default::default() }.with_orbit("front").unwrap();
    let pixels = render_rgba(model, &options).unwrap();

    [(75, 75), (125, 75), (75, 125), (125, 125)].map(|(x, y)| pixels[(y * 200 + x) * 4..][..4].try_into().unwrap())
}

/// Which channels stand out: light changes the rest.
fn hue([r, g, b, _]: [u8; 4]) -> [bool; 3] {
    let most = r.max(g).max(b) as u32;

    [r, g, b].map(|c| c as u32 * 10 > most * 7)
}

fn assert_shows_four(model: &Model) {
    assert_eq!(quarters(model).map(hue), COLORS.map(hue), "{:?}", quarters(model));
}

#[test]
fn obj_images_are_drawn_and_written() {
    let png = four();

    for image in [&png[..], JPEG] {
        let mut model = read(&square(""), "newmtl a\nKd 0 0 0\nmap_Kd wood.png\n", &[("wood.png", image)]);

        assert_shows_four(&model);
        assert!(!model.takes_color());

        model.optimize(Simplify::Auto);

        for compress in [true, false] {
            let file = glb::write(&model, compress);

            assert!(file.windows(image.len()).any(|w| w == image), "the image stays as it was");

            let back = parse(&file, Format::Glb, None).unwrap();

            assert_shows_four(&back);
            assert_eq!(back.textures[0].mime(), model.textures[0].mime());
        }
    }
}

#[test]
fn obj_images_are_found_by_name() {
    let text = "newmtl a\nmap_Kd -s 1 1 1 -clamp on -bm 0.5 C:\\My Files\\Wood Grain.PNG\nnewmtl b\nmap_Kd\n";
    let mut reader = Reader::new(Format::Obj, Simplify::None, Some(text.as_bytes()));

    assert_eq!(reader.images(), ["C:\\My Files\\Wood Grain.PNG"]);
    assert!(!reader.add_image("other.png", four()));
    assert!(!reader.add_image("wood grain.png", b"GIF89a".to_vec()));
    assert!(reader.add_image("somewhere/wood grain.png", four()));

    reader.push(square("").as_bytes()).unwrap();

    assert_shows_four(&reader.finish().unwrap());

    // Without its image, a model has the plain colour.
    let model = read(&square(""), "newmtl a\nKd 1 0 0\nmap_Kd wood.png\n", &[]);

    assert_eq!(quarters(&model).map(hue), [[true, false, false]; 4]);
    assert!(model.textures.is_empty() && model.parts[0].uvs.is_none());
}

#[test]
fn images_repeat_and_shift() {
    // Half of it across, shifted by a quarter: the seam between left and right is no longer in the middle.
    let model = read(&square(""), "newmtl a\nmap_Kd -s 2 2 -o 0.25 0.25 a.png\n", &[("a.png", &four())]);

    // A quarter of the square is a whole image, and its middle is at 0.75.
    let shown = quarters(&model).map(hue);

    assert_eq!(shown, [hue(COLORS[1]); 4], "{:?}", quarters(&model));

    let back = parse(&glb::write(&model, true), Format::Glb, None).unwrap();

    assert_eq!(quarters(&back).map(hue), shown);
}

#[test]
fn points_can_have_colours() {
    let text = "v 0 0 0 1 0 0\nv 1 0 0 1 0 0\nv 1 1 0 0 0 1\nv 0 1 0 0 0 1\nf 1 2 3 4\n";
    let model = parse(text.as_bytes(), Format::Obj, None).unwrap();

    assert!(!model.takes_color());

    let middle = |m: &Model| {
        let options = RenderOptions { width: 100, height: 100, shadow: false, ..Default::default() }.with_orbit("front");
        let pixels = render_rgba(m, &options.unwrap()).unwrap();

        <[u8; 4]>::try_from(&pixels[(50 * 100 + 50) * 4..][..4]).unwrap()
    };

    assert_eq!(quarters(&model).map(|[r, _, b, _]| r > b), [false, false, true, true], "from red at the bottom to blue");

    let [r, _, b, _] = middle(&model);

    assert!(r.abs_diff(b) < 12 && r > 100, "halfway it is purple");

    for compress in [true, false] {
        let back = parse(&glb::write(&model, compress), Format::Glb, None).unwrap();

        assert!(middle(&back).iter().zip(middle(&model)).all(|(a, b)| a.abs_diff(b) < 3));
    }

    // A fourth number alone is a weight.
    let plain = parse(b"v 0 0 0 1\nv 1 0 0 1\nv 1 1 0 1\nf 1 2 3\n", Format::Obj, None).unwrap();

    assert!(plain.takes_color() && plain.parts[0].colors.is_none());
}

#[test]
fn simplifying_keeps_colours_and_images_in_place() {
    // A flat grid that two triangles could replace, were it not for the red half.
    let n = 200;
    let mut text = String::new();

    for i in 0..(n + 1) * (n + 1) {
        let (x, y) = (i % (n + 1), i / (n + 1));
        text += &format!("v {x} {y} 0 {}\nvt {} {}\n", if x > n / 2 { "1 0 0" } else { "0 0 1" }, x as f32 / n as f32, y as f32 / n as f32);
    }

    let face = |a: usize| [a, a + 1, a + n + 2, a + n + 1].map(|i| format!(" {i}/{i}")).concat();
    let faces: String = (0..n * n).map(|i| format!("f{}\n", face(i / n * (n + 1) + i % n + 1))).collect();

    let mut colored = parse((text.clone() + &faces).as_bytes(), Format::Obj, None).unwrap();
    colored.optimize(Simplify::To { ratio: 0.01, error: 0.05 });

    assert!(colored.triangle_count() < 2 * n * n / 20, "{}", colored.triangle_count());

    let blue = [false, false, true];
    let red = [true, false, false];

    assert_eq!(quarters(&colored).map(hue), [blue, red, blue, red]);

    let mut covered = read(&(text + "usemtl a\n" + &faces), "newmtl a\nmap_Kd a.png\n", &[("a.png", &four())]);
    covered.optimize(Simplify::To { ratio: 0.01, error: 0.05 });

    assert!(covered.triangle_count() < 2 * n * n / 20, "{}", covered.triangle_count());
    assert_shows_four(&covered);
}

#[test]
fn far_away_images_blur_instead_of_flicker() {
    // Black and white pixels, far smaller than those of the picture.
    let checks = png(1024, 1024, |x, y| if (x + y) % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] });
    let model = read(&square(""), "newmtl a\nmap_Kd a.png\n", &[("a.png", &checks)]);
    let all = quarters(&model);

    assert!(all.iter().all(|c| c[0].abs_diff(all[0][0]) < 8 && (120..230).contains(&c[0])), "{all:?}");
}

#[test]
fn holes_in_images_show_what_is_behind() {
    // The hidden colour of a hole shouldn't bleed into its edge.
    let holes = png(16, 16, |x, _| if x < 8 { [0; 4] } else { [255; 4] });
    let model = read(&square(""), "newmtl a\nmap_Kd a.png\n", &[("a.png", &holes)]);

    assert!(model.textures[0].transparent);

    let shown = quarters(&model);

    assert_eq!([shown[0][3], shown[1][3]], [0, 255]);

    let back = parse(&glb::write(&model, true), Format::Glb, None).unwrap();

    assert_eq!(quarters(&back)[0][3], 0);
    assert!(!Texture::new(png(4, 4, |_, _| [9, 9, 9, 255])).unwrap().transparent, "it could be, but isn't");
}

#[test]
fn broken_images_never_panic() {
    let good = four();

    for file in [&good[..], JPEG] {
        for at in 0..file.len() {
            for value in [0, 0x39, 0xFF] {
                let mut bad = file.to_vec();
                bad[at] = value;

                // Large sizes are allowed, and slow to draw by the hundreds.
                if Texture::new(bad.clone()).is_some() && at % 5 == 0 {
                    quarters(&read(&square(""), "newmtl a\nmap_Kd a.png\n", &[("a.png", &bad)]));
                }
            }

            let _ = Texture::new(file[..at].to_vec());
        }
    }

    let mut huge = good.clone();
    huge[16..24].copy_from_slice(&[0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF]);

    assert!(Texture::new(huge).is_none());
}
