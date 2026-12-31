//! Materials, GLB files from elsewhere, simplification levels and the camera.

use crabmesh::{Format, Model, RenderOptions, Simplify, glb, parse, render::render_rgba};
use serde_json::{Value, json};

/// A box of the given size with one corner at the origin, wound outwards.
fn cuboid([x, y, z]: [f32; 3]) -> String {
    format!(
        "v 0 0 0\nv {x} 0 0\nv {x} {y} 0\nv 0 {y} 0\nv 0 0 {z}\nv {x} 0 {z}\nv {x} {y} {z}\nv 0 {y} {z}\n\
         f 1 4 3 2\nf 5 6 7 8\nf 1 2 6 5\nf 4 8 7 3\nf 1 5 8 4\nf 2 3 7 6\n"
    )
}

fn obj(text: &str) -> Model {
    parse(text.as_bytes(), Format::Obj, None).unwrap()
}

fn size(m: &Model) -> [f32; 3] {
    let (min, max) = m.bounds();
    std::array::from_fn(|i| ((max[i] - min[i]) * 1000.0).round() / 1000.0)
}

/// Change the JSON of a GLB.
fn edit(file: &[u8], change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let len = u32::from_le_bytes(file[12..16].try_into().unwrap()) as usize;
    let mut doc: Value = serde_json::from_slice(&file[20..20 + len]).unwrap();
    change(&mut doc);
    let mut text = doc.to_string().into_bytes();
    text.resize(text.len().next_multiple_of(4), b' ');
    let rest = &file[20 + len..];
    let mut out = file[..8].to_vec();
    out.extend(((20 + text.len() + rest.len()) as u32).to_le_bytes());
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(&file[16..20]);
    out.extend(text);
    out.extend(rest);
    out
}

#[test]
fn models_are_centred_and_can_be_turned_upright() {
    let mut m = obj(&cuboid([1.0, 2.0, 3.0]));
    assert_eq!(m.bounds(), ([-0.5, -1.0, -1.5], [0.5, 1.0, 1.5]));
    m.z_up_to_y_up();
    assert_eq!(size(&m), [1.0, 3.0, 2.0]);
}

#[test]
fn turning_upright_does_not_turn_faces_inside_out() {
    // Six times the enclosed volume: positive only while faces point outwards.
    let volume = |m: &Model| -> f32 {
        let p = &m.parts[0];
        let corner = |i: &u32| p.positions[*i as usize];
        p.indices
            .chunks_exact(3)
            .map(|t| {
                let [a, b, c] = [corner(&t[0]), corner(&t[1]), corner(&t[2])];
                a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])
            })
            .sum()
    };
    let mut m = obj(&cuboid([1.0, 2.0, 3.0]));
    assert!((volume(&m) - 36.0).abs() < 1e-3);
    m.z_up_to_y_up();
    assert!((volume(&m) - 36.0).abs() < 1e-3);
}

#[test]
fn mtl_settings_are_read_and_clamped() {
    let mtl = b"newmtl a\r\nKd 0.5 2 -1\r\nTr 0.25\r\nPm 0.9\r\nPr 0.1\r\nmap_Kd wood.png\r\nnewmtl b\r\nKd oops\r\n";
    let text = cuboid([1.0; 3]).replacen("f ", "usemtl a\nf ", 1);
    let m = parse(text.as_bytes(), Format::Obj, Some(mtl)).unwrap();
    let a = &m.materials[1];
    assert!((a.color[0] - 0.214).abs() < 0.001, "sRGB 0.5 is about 0.214 in linear light");
    assert_eq!((a.color[1], a.color[2], a.color[3]), (1.0, 0.0, 0.75));
    assert_eq!((a.metallic, a.roughness), (0.9, 0.1));
    assert_eq!(m.materials[2].color, [0.8, 0.8, 0.8, 1.0], "an unreadable colour leaves the default");
}

#[test]
fn small_models_are_not_simplified_unless_asked() {
    // A flat 20×20 grid: 800 triangles that two could replace.
    let mut text = String::new();
    for i in 0..21 * 21 {
        text += &format!("v {} 0 {}\n", i % 21, i / 21);
    }
    for i in 0..400 {
        let a = i / 20 * 21 + i % 20 + 1;
        text += &format!("f {a} {} {} {}\n", a + 21, a + 22, a + 1);
    }
    let after = |level| {
        let mut m = obj(&text);
        m.optimize(level);
        assert_eq!(size(&m), [20.0, 0.0, 20.0]);
        m.triangle_count()
    };
    assert_eq!(after(Simplify::Auto), 800);
    assert_eq!(after(Simplify::None), 800);
    assert!(after(Simplify::To { ratio: 0.1, error: 0.01 }) <= 80);
}

#[test]
fn glb_node_transforms_are_applied() {
    let file = glb::write(&obj(&cuboid([1.0, 2.0, 3.0])), false);
    // A parent that doubles, and a child turned 90° about Z: x and y swap.
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let turned = edit(&file, |doc| {
        doc["nodes"] = json!([
            { "children": [1], "scale": [2, 2, 2], "translation": [100, 0, 0] },
            { "mesh": 0, "rotation": [0, 0, half, half] },
        ]);
    });
    assert_eq!(size(&parse(&turned, Format::Glb, None).unwrap()), [4.0, 2.0, 6.0]);

    let by_matrix = edit(&file, |doc| {
        doc["nodes"][0]["matrix"] = json!([3, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 7, 7, 7, 1]);
    });
    assert_eq!(size(&parse(&by_matrix, Format::Glb, None).unwrap()), [3.0, 2.0, 3.0]);
}

#[test]
fn a_mesh_used_twice_is_drawn_twice() {
    let file = edit(&glb::write(&obj(&cuboid([1.0; 3])), true), |doc| {
        let mut second = doc["nodes"][0].clone();
        second["translation"] = json!([10, 0, 0]);
        doc["nodes"].as_array_mut().unwrap().push(second);
        doc["scenes"][0]["nodes"] = json!([0, 1]);
    });
    assert_eq!(parse(&file, Format::Glb, None).unwrap().triangle_count(), 24);
}

#[test]
fn hostile_glb_files_are_errors() {
    let file = glb::write(&obj(&cuboid([1.0; 3])), false);
    let fails = |change: fn(&mut Value)| parse(&edit(&file, change), Format::Glb, None).unwrap_err().0;
    // A node that is its own child would recurse for ever.
    assert!(fails(|d| d["nodes"][0]["children"] = json!([0])).contains("too deep"));
    assert!(fails(|d| d["accessors"][0]["count"] = json!(4_000_000_000u64)).contains("outside"));
    assert!(fails(|d| d["bufferViews"][0]["byteOffset"] = json!(u64::MAX)).contains("outside"));
    assert!(fails(|d| d["buffers"][0]["uri"] = json!("https://example.com/x.bin")).contains("outside"));
    assert!(fails(|d| d["scenes"][0]["nodes"] = json!([])).contains("no triangles"));
}

#[test]
fn every_camera_gives_a_picture() {
    let m = obj(&cuboid([1.0, 2.0, 3.0]));
    for (width, height) in [(64, 48), (48, 64), (1, 1)] {
        for orbit in ["0deg 0deg auto", "0deg 180deg auto", "-400deg 90deg auto", "45deg 45deg 0%", "0deg 90deg 300%"] {
            let options = RenderOptions { width, height, ..Default::default() }.with_orbit(orbit).unwrap();
            let pixels = render_rgba(&m, &options).unwrap();
            assert_eq!(pixels.len(), (width * height * 4) as usize);
            let middle = ((height / 2 * width + width / 2) * 4) as usize;
            // A single pixel is only partly covered.
            let least = if width == 1 { 1 } else { 255 };
            assert!(pixels[middle + 3] >= least, "{width}x{height} {orbit}: the model is in the middle");
        }
    }
}

#[test]
fn the_whole_model_fits_in_the_picture() {
    for shape in [[1.0, 1.0, 1.0], [50.0, 1.0, 1.0], [1.0, 50.0, 1.0], [1.0, 1.0, 50.0]] {
        let m = obj(&cuboid(shape));
        for theta in [0, 30, 90, 200] {
            let options = RenderOptions { width: 80, height: 60, shadow: false, ..Default::default() };
            let options = options.with_orbit(&format!("{theta}deg 75deg auto")).unwrap();
            let pixels = render_rgba(&m, &options).unwrap();
            let edge = |i: usize| i % 80 == 0 || i % 80 == 79 || i / 80 == 0 || i / 80 == 59;
            assert!(pixels.chunks(4).enumerate().all(|(i, p)| !edge(i) || p[3] == 0), "{shape:?} at {theta}");
        }
    }
}

#[test]
fn inside_out_triangles_look_the_same() {
    let right = obj(&cuboid([1.0; 3]));
    let mut flipped = right.clone();
    flipped.parts[0].indices.chunks_exact_mut(3).for_each(|t| t.swap(0, 1));
    let options = RenderOptions { width: 60, height: 60, ..Default::default() };
    let (a, b) = (render_rgba(&right, &options).unwrap(), render_rgba(&flipped, &options).unwrap());
    assert!(a.iter().zip(&b).all(|(a, b)| a.abs_diff(*b) <= 2));
}

#[test]
fn the_shadow_can_be_left_out() {
    let m = obj(&cuboid([1.0; 3]));
    let covered = |shadow| {
        let options = RenderOptions { width: 80, height: 60, shadow, ..Default::default() };
        render_rgba(&m, &options).unwrap().chunks(4).filter(|p| p[3] > 0).count()
    };
    assert!(covered(true) > covered(false));
}

#[test]
fn picture_sizes_have_limits() {
    let m = obj(&cuboid([1.0; 3]));
    for (width, height, supersample) in [(0, 10, 1), (10, 0, 1), (4097, 10, 1), (10, 10, 0), (10, 10, 5)] {
        assert!(render_rgba(&m, &RenderOptions { width, height, supersample, ..Default::default() }).is_err());
    }
}
