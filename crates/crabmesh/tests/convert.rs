use crabmesh::{Format, Model, Reader, RenderOptions, Simplify, glb, parse, render::render_rgba, render_png, stl};

/// A wavy grid: `n`×`n` quads, big enough to simplify.
fn grid(n: usize) -> Vec<[[f32; 3]; 3]> {
    let p = |x: usize, y: usize| {
        let (x, y) = (x as f32 / n as f32, y as f32 / n as f32);

        [x * 100.0, (x * 6.0).sin() * (y * 5.0).cos() * 10.0, y * 100.0]
    };

    (0..n * n)
        .flat_map(|i| {
            let (x, y) = (i % n, i / n);
            let (a, b, c, d) = (p(x, y), p(x, y + 1), p(x + 1, y + 1), p(x + 1, y));

            [[a, b, c], [a, c, d]]
        })
        .collect()
}

fn binary_stl(triangles: &[[[f32; 3]; 3]], header: &[u8]) -> Vec<u8> {
    let mut out = header.to_vec();
    out.resize(80, 0);
    out.extend((triangles.len() as u32).to_le_bytes());

    for t in triangles {
        out.extend([0; 12]);
        out.extend(t.as_flattened().iter().flat_map(|c| c.to_le_bytes()));
        out.extend([0; 2]);
    }

    out
}

fn ascii_stl(triangles: &[[[f32; 3]; 3]], eol: &str) -> Vec<u8> {
    let mut out = format!("solid čřš{eol}");

    for t in triangles {
        out += &format!("facet normal 0 0 0{eol}  outer loop{eol}");

        for [x, y, z] in t {
            out += &format!("    vertex {x} {y} {z}{eol}");
        }

        out += &format!("  endloop{eol}endfacet{eol}");
    }

    (out + "endsolid" + eol).into_bytes()
}

fn size(m: &Model) -> [f32; 3] {
    let (min, max) = m.bounds();

    std::array::from_fn(|i| max[i] - min[i])
}

fn assert_close(a: [f32; 3], b: [f32; 3], tolerance: f32) {
    assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() <= tolerance), "{a:?} is not close to {b:?}");
}

#[test]
fn every_stl_flavour_reads_the_same() {
    let t = grid(12);
    let expected = parse(&binary_stl(&t, b""), Format::Stl, None).unwrap();

    assert_eq!(expected.triangle_count(), t.len());
    assert_eq!(expected.vertex_count(), 13 * 13, "shared vertices are welded");

    let mut trailing = binary_stl(&t, b"");
    trailing.extend(b"extra");

    for file in [
        binary_stl(&t, b"solid but binary"),
        ascii_stl(&t, "\n"),
        ascii_stl(&t, "\r\n"),
        ascii_stl(&t, "\r"),
        trailing,
    ] {
        let m = parse(&file, Format::Stl, None).unwrap();

        assert_eq!(m.parts[0].indices, expected.parts[0].indices);
        assert_eq!(m.parts[0].positions, expected.parts[0].positions);
    }
}

#[test]
fn stl_pieces_can_be_any_size() {
    let t = grid(12);

    for file in [binary_stl(&t, b""), ascii_stl(&t, "\r\n")] {
        let whole = stl::parse(&file).unwrap();

        for piece in [1, 7, 49, 1000] {
            let mut reader = stl::Reader::new(Simplify::None);
            file.chunks(piece).for_each(|p| reader.push(p).unwrap());

            assert_eq!(reader.finish().unwrap().parts[0].positions, whole.parts[0].positions);
        }
    }
}

#[test]
fn large_stl_is_simplified_in_blocks_without_opening_seams() {
    let t = grid(900); // 1.6M triangles, so several blocks
    let mut reader = stl::Reader::new(Simplify::Auto);
    reader.push(&binary_stl(&t, b"")).unwrap();

    let mut m = reader.finish().unwrap();

    assert!(m.triangle_count() < t.len() / 3, "blocks were simplified on the way in");
    assert_eq!(m.facts.triangles, t.len());

    m.optimize(Simplify::Auto);

    assert!(m.triangle_count() <= t.len() / 5);
    assert_close(size(&m), [100.0, 20.0, 100.0], 0.5);

    // An edge used by one triangle must lie on the outer border: anywhere else it is a crack.
    let part = &m.parts[0];
    let mut edges = std::collections::HashMap::new();

    for t in part.indices.chunks_exact(3) {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
        }
    }

    let (min, max) = m.bounds();
    let on_border = |p: [f32; 3]| [0, 2].iter().any(|&i| p[i] - min[i] < 0.5 || max[i] - p[i] < 0.5);

    for ((a, b), _) in edges.iter().filter(|(_, n)| **n == 1) {
        assert!(on_border(part.positions[*a as usize]) && on_border(part.positions[*b as usize]), "crack");
    }
}

#[test]
fn nan_triangles_are_dropped() {
    let mut t = grid(4);
    t[3][1][0] = f32::NAN;

    assert_eq!(parse(&binary_stl(&t, b""), Format::Stl, None).unwrap().triangle_count(), t.len() - 1);
}

const CUBE: &str = "mtllib c.mtl
v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nv 0 0 1\nv 1 0 1\nv 1 1 1\nv 0 1 1
usemtl red paint\nf 1 4 3 2\nf 5 6 7 8\nf 1 2 6 5
usemtl blue\nf -6 -5 -1 -2\nf 1 5 8 \\\n4\nf 2 3 7 6\n";
const MTL: &[u8] = b"newmtl red paint\nKd 1 0 0\nnewmtl blue\nKd 0 0 1\nd 0.5\n";

#[test]
fn obj_quads_relative_indices_and_materials() {
    let m = parse(CUBE.as_bytes(), Format::Obj, Some(MTL)).unwrap();

    assert_eq!(m.triangle_count(), 12);
    assert_eq!(size(&m), [1.0; 3]);

    let colors: Vec<_> = m.parts.iter().map(|p| m.materials[p.material].color).collect();

    assert_eq!(colors, [[1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 0.5]]);

    // Without the MTL it still converts, in the default white.
    assert_eq!(parse(CUBE.as_bytes(), Format::Obj, None).unwrap().parts.len(), 1);
}

#[test]
fn obj_normals_are_kept_only_when_they_fit_the_shape() {
    let flat = "v 0 0 0\nv 1 0 0\nv 0 1 0\nvn 0 0 1\nvn 1 0 0\n";
    let curved = format!("{flat}vn 0.3 0 1\nf 1//1 2//3 3//1\n");
    let good = parse(curved.as_bytes(), Format::Obj, None).unwrap();

    assert!(good.parts[0].normals.is_some());

    let needless = parse(format!("{flat}f 1//1 2//1 3//1\n").as_bytes(), Format::Obj, None).unwrap();

    assert!(needless.parts[0].normals.is_none(), "it looks flat without them too");

    let bad = parse(format!("{flat}vn 1 0.1 0\nf 1//2 2//3 3//2\n").as_bytes(), Format::Obj, None).unwrap();

    assert!(bad.parts[0].normals.is_none());
}

#[test]
fn glb_round_trips_both_ways() {
    let text = "v 0 0 0\nv 2 0 0\nv 0 1 0\nv 0 0 1\nvn 0 0 1\nf 1//1 2//1 3//1\n";

    for mut m in [
        parse(&binary_stl(&grid(40), b""), Format::Stl, None).unwrap(),
        parse(&binary_stl(&grid(300), b""), Format::Stl, None).unwrap(), // over 65535 vertices: 32-bit indices
        parse(CUBE.as_bytes(), Format::Obj, Some(MTL)).unwrap(),
        parse(text.as_bytes(), Format::Obj, None).unwrap(),
    ] {
        m.optimize(Simplify::None);

        for compress in [true, false] {
            let back = parse(&glb::write(&m, compress), Format::Glb, None).unwrap();

            assert_eq!(back.triangle_count(), m.triangle_count());
            assert_close(size(&back), size(&m), 0.02);

            for (a, b) in m.parts.iter().zip(&back.parts) {
                assert_eq!(m.materials[a.material].color, back.materials[b.material].color);
                assert_eq!(a.normals.is_some(), b.normals.is_some());

                // Encoding may rotate a triangle's corners, so compare corner sums.
                for (s, t) in a.indices.chunks_exact(3).zip(b.indices.chunks_exact(3)) {
                    let sum = |p: &crabmesh::Part, t: &[u32]| -> [f32; 3] {
                        std::array::from_fn(|i| t.iter().map(|&v| p.positions[v as usize][i]).sum())
                    };

                    assert_close(sum(a, s), sum(b, t), 0.03);
                }
            }
        }
    }
}

#[test]
fn broken_files_are_errors_not_crashes() {
    let good = binary_stl(&grid(4), b"");

    for (bytes, format) in [
        (&b""[..], Format::Stl),
        (b"hello", Format::Stl),
        (b"solid x\nendsolid\n", Format::Stl),
        (b"solid x\nvertex 1 2\n", Format::Stl),
        (&good[..good.len() - 10], Format::Stl),
        (b"", Format::Obj),
        (b"v 0 0 0\nf 1 2 3\n", Format::Obj),
        (b"v 0 0 0\nf 0 0 0\n", Format::Obj),
        (b"glTF", Format::Glb),
    ] {
        assert!(parse(bytes, format, None).is_err(), "{:?}", String::from_utf8_lossy(bytes));
    }
}

#[test]
fn damaged_glb_never_panics() {
    let mut m = parse(CUBE.as_bytes(), Format::Obj, Some(MTL)).unwrap();
    m.optimize(Simplify::None);

    for compress in [true, false] {
        let good = glb::write(&m, compress);

        for at in 0..good.len() {
            for value in [0, 0x39, 0xFF] {
                let mut bad = good.clone();
                bad[at] = value;

                let _ = parse(&bad, Format::Glb, None);
            }

            let _ = parse(&good[..at], Format::Glb, None);
        }
    }
}

#[test]
fn renders_the_model_on_a_transparent_background() {
    let m = parse(CUBE.as_bytes(), Format::Obj, Some(MTL)).unwrap();
    let options = RenderOptions { width: 80, height: 60, ..Default::default() }.with_orbit("0deg 90deg auto").unwrap();
    let pixels = render_rgba(&m, &options).unwrap();
    let at = |x: usize, y: usize| &pixels[(y * 80 + x) * 4..][..4];

    assert_eq!(at(1, 1)[3], 0);

    let front = at(40, 30);

    assert!(front[3] == 255 && front[0] > 100 && front[0] > front[2] * 2, "red front face, got {front:?}");
    assert!(render_png(&m, &options).unwrap().starts_with(b"\x89PNG"));
}

#[test]
fn orbit_follows_model_viewer() {
    let o = RenderOptions::default();
    let parsed = o.clone().with_orbit("0.5rad 70deg 120%").unwrap();

    assert!((parsed.theta - 28.65).abs() < 0.01 && parsed.phi == 70.0 && parsed.distance == 1.2);
    assert_eq!(o.clone().with_orbit("auto auto auto").unwrap(), o);

    for bad in ["", "30 70", "30deg", "30deg 70deg 2m", "NaNdeg 1deg"] {
        assert!(o.clone().with_orbit(bad).is_err(), "{bad}");
    }
}

/// Reads in pieces that end anywhere, and simplifies.
fn simplified(file: &[u8], format: Format, mtl: Option<&[u8]>) -> Model {
    let mut reader = Reader::new(format, Simplify::Auto, mtl);
    file.chunks(99_991).for_each(|p| reader.push(p).unwrap());

    let m = reader.finish().unwrap();

    assert!(m.triangle_count() < m.facts.triangles / 3, "simplified on the way in");

    m
}

/// A closed ring with a wavy surface, 1.2 million triangles, as the lines of an OBJ.
fn ring(face: impl Fn(usize, [usize; 3]) -> String) -> String {
    const W: usize = 1000;
    const H: usize = 600;

    let turn = std::f32::consts::TAU;
    let mut text = String::new();

    for (i, j) in (0..W * H).map(|k| (k / H, k % H)) {
        let (u, v) = (i as f32 / W as f32 * turn, j as f32 / H as f32 * turn);
        let r = 12.0 + 0.5 * (9.0 * u).sin() * (5.0 * v).cos();
        let c = 40.0 + r * v.cos();
        text += &format!("v {} {} {}\n", c * u.cos(), c * u.sin(), r * v.sin());
    }

    for (i, j) in (0..W * H).map(|k| (k / H, k % H)) {
        let at = |i: usize, j: usize| i % W * H + j % H + 1;
        let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
        text += &face(i * 3 / W, [a, b, c]);
        text += &face(i * 3 / W, [a, c, d]);
    }

    text
}

/// Still closed after it went through a GLB, whose reader measures the simplified model.
fn assert_closed(m: &mut Model) {
    let before = m.facts;
    m.optimize(Simplify::Auto);

    assert!(m.triangle_count() <= before.triangles / 5 + 3);

    let after = parse(&glb::write(m, false), Format::Glb, None).unwrap().facts;

    assert!(before.watertight && after.watertight, "no cracks between blocks or parts");

    let ratio = after.volume.unwrap() / before.volume.unwrap();

    assert!((ratio - 1.0).abs() < 0.002, "{ratio}");
}

#[test]
fn large_obj_is_simplified_in_blocks() {
    let text = ring(|third, [a, b, c]| format!("usemtl m{third}\nf {a} {b} {c}\n"));
    let mtl = b"newmtl m0\nKd 1 0 0\nnewmtl m1\nKd 0 1 0\nnewmtl m2\nKd 0 0 1\n";
    let mut m = simplified(text.as_bytes(), Format::Obj, Some(mtl));

    assert_eq!(m.facts, parse(text.as_bytes(), Format::Obj, None).unwrap().facts);
    assert_eq!(m.parts.len(), 3);
    assert_closed(&mut m);

    let mut facts = Reader::facts_only(Format::Obj);
    facts.push(text.as_bytes()).unwrap();

    assert_eq!(facts.finish_facts().unwrap(), m.facts);
}

#[test]
fn large_obj_keeps_smooth_normals_and_drops_flat_ones() {
    // A normal for each point, straight out of the ring's core; the waves are too low to matter.
    let text = ring(|_, [a, b, c]| format!("f {a}//{a} {b}//{b} {c}//{c}\n"));

    let normals: String = (0..600_000)
        .map(|k| {
            let turn = std::f32::consts::TAU;
            let (u, v) = ((k / 600) as f32 / 1000.0 * turn, (k % 600) as f32 / 600.0 * turn);

            format!("vn {} {} {}\n", v.cos() * u.cos(), v.cos() * u.sin(), v.sin())
        })
        .collect();

    let mut m = simplified((normals + &text).as_bytes(), Format::Obj, None);

    assert_closed(&mut m);

    let part = &m.parts[0];

    for (p, n) in part.positions.iter().zip(part.normals.as_ref().unwrap()) {
        let len = p[0].hypot(p[1]);
        let core = [p[0] / len * 40.0, p[1] / len * 40.0, 0.0];
        let out: f32 = (0..3).map(|i| (p[i] - core[i]) * n[i]).sum();

        assert!(out > 11.0, "normals stay with their points");
    }

    // The same normal at all corners of a triangle is what it looks like anyway.
    let flat = ring(|_, [a, b, c]| format!("vn 0 0 1\nf {a}//-1 {b}//-1 {c}//-1\n"));
    let mut m = simplified(flat.as_bytes(), Format::Obj, None);

    assert!(m.parts.iter().all(|p| p.normals.is_none()));
    assert_closed(&mut m);
}

#[test]
fn obj_pieces_can_be_any_size() {
    let text = CUBE.replace('\n', "\r\n") + "f 1 \\\r\n2 \\\n3\r\n# \u{e9}\nf 1 2 4";

    let read = |piece: usize| {
        let mut reader = Reader::new(Format::Obj, Simplify::None, Some(MTL));
        text.as_bytes().chunks(piece).for_each(|p| reader.push(p).unwrap());

        glb::write(&reader.finish().unwrap(), false)
    };

    let whole = read(usize::MAX);

    assert_eq!(whole, glb::write(&parse(text.as_bytes(), Format::Obj, Some(MTL)).unwrap(), false));

    for piece in [1, 2, 3, 7, 50] {
        assert_eq!(read(piece), whole, "{piece}");
    }
}

#[test]
fn readers_need_triangles() {
    for (format, file) in [(Format::Obj, "v 0 0 0\n"), (Format::Stl, ""), (Format::ThreeMf, ""), (Format::Glb, "")] {
        for piece in ["", file] {
            let mut reader = Reader::new(format, Simplify::Auto, None);
            let _ = reader.push(piece.as_bytes());

            assert!(reader.finish().is_err());

            let mut reader = Reader::facts_only(format);
            let _ = reader.push(piece.as_bytes());

            assert!(reader.finish_facts().is_err());
        }
    }
}

#[test]
fn concave_obj_faces_stay_inside_their_outline() {
    // An L-shaped block whose top and bottom are single faces, once for each corner that they can start at.
    let l = [[0, 0], [6, 0], [6, 2], [2, 2], [2, 6], [0, 6]];

    for start in 0..6 {
        let mut text: String = l.iter().flat_map(|[x, y]| [0, 1].map(|z| format!("v {x} {y} {z}\n"))).collect();
        let (low, high) = (|i: usize| i % 6 * 2 + 1, |i: usize| i % 6 * 2 + 2);
        let list = |corners: Vec<usize>| corners.iter().map(|c| format!(" {c}")).collect::<String>();
        text += &format!("f{}\n", list((start..start + 6).map(high).collect()));
        text += &format!("f{}\n", list((start..start + 6).rev().map(low).collect()));
        text += &(0..6).map(|i| format!("f{}\n", list(vec![low(i), low(i + 1), high(i + 1), high(i)]))).collect::<String>();

        let facts = parse(text.as_bytes(), Format::Obj, None).unwrap().facts;

        assert!(facts.watertight);
        assert_eq!((facts.triangles, facts.volume, facts.area), (20, Some(20.0), Some(64.0)), "{start}");
    }
}
