//! Size, area, volume and watertightness, and the pictures with more than one view.

use crabmesh::{Facts, Format, Model, RenderOptions, Renderer, Simplify, Turntable, parse, stl};

type Triangle = [[f32; 3]; 3];

/// A box with one corner at `at`, wound outwards.
fn cuboid(at: [f32; 3], [x, y, z]: [f32; 3]) -> Vec<Triangle> {
    let p = |i: usize| {
        let corner = [[0., 0., 0.], [x, 0., 0.], [x, y, 0.], [0., y, 0.], [0., 0., z], [x, 0., z], [x, y, z], [0., y, z]][i];

        std::array::from_fn(|k| at[k] + corner[k])
    };

    [[0, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4], [3, 7, 6, 2], [0, 4, 7, 3], [1, 2, 6, 5]]
        .iter()
        .flat_map(|&[a, b, c, d]| [[p(a), p(b), p(c)], [p(a), p(c), p(d)]])
        .collect()
}

fn write_stl(triangles: &[Triangle]) -> Vec<u8> {
    let mut out = vec![0; 80];
    out.extend((triangles.len() as u32).to_le_bytes());

    for t in triangles {
        out.extend([0; 12]);
        out.extend(t.as_flattened().iter().flat_map(|c| c.to_le_bytes()));
        out.extend([0; 2]);
    }

    out
}

fn facts(triangles: &[Triangle]) -> Facts {
    let mut reader = stl::Reader::facts_only();
    reader.push(&write_stl(triangles)).unwrap();

    reader.finish_facts().unwrap()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= b.abs() * 1e-4
}

#[test]
fn a_box_is_measured() {
    // Far from the origin, where careless sums lose precision.
    for at in [[0.0; 3], [5000.0, -3000.0, 800.0]] {
        let f = facts(&cuboid(at, [2.0, 3.0, 4.0]));

        assert_eq!((f.triangles, f.size, f.watertight), (12, [2.0, 3.0, 4.0], true));
        assert!(close(f.area.unwrap(), 52.0) && close(f.volume.unwrap(), 24.0), "{f:?}");
    }
}

#[test]
fn holes_and_flipped_faces_are_not_watertight() {
    let whole = cuboid([0.0; 3], [1.0; 3]);

    for i in 0..whole.len() {
        let mut open = whole.clone();
        open.remove(i);

        assert!(!facts(&open).watertight);

        let mut flipped = whole.clone();
        flipped[i].swap(0, 1);

        let f = facts(&flipped);

        assert_eq!((f.watertight, f.volume), (false, None));
    }
}

#[test]
fn inside_out_in_any_order_and_in_two_pieces_is_fine() {
    let mut t = cuboid([0.0; 3], [1.0, 2.0, 3.0]);
    t.reverse();
    t.iter_mut().for_each(|t| t.swap(0, 1));

    assert!(close(facts(&t).volume.unwrap(), 6.0));

    let mut two = cuboid([0.0; 3], [1.0; 3]);
    two.extend(cuboid([5.0, 0.0, 0.0], [2.0; 3]));

    assert!(close(facts(&two).volume.unwrap(), 9.0));

    // Minus zero is the same place as zero.
    let mut signed = cuboid([0.0; 3], [1.0; 3]);
    signed[0].as_flattened_mut().iter_mut().filter(|c| **c == 0.0).for_each(|c| *c = -0.0);

    assert!(facts(&signed).watertight);
}

#[test]
fn facts_are_the_same_however_the_file_is_read() {
    let triangles = cuboid([1.0; 3], [2.0, 3.0, 4.0]);
    let expected = facts(&triangles);
    let mut reader = stl::Reader::new(Simplify::Auto);
    reader.push(&write_stl(&triangles)).unwrap();

    let mut m = reader.finish().unwrap();

    assert_eq!(m.facts, expected);

    m.center();
    m.optimize(Simplify::Auto);

    assert_eq!(m.facts, expected, "changing the model leaves the facts alone");

    m.z_up_to_y_up();

    assert_eq!(m.facts.size, [2.0, 4.0, 3.0]);

    let text: String = triangles
        .iter()
        .flatten()
        .map(|[x, y, z]| format!("v {x} {y} {z}\n"))
        .chain((0..triangles.len()).map(|i| format!("f {} {} {}\n", i * 3 + 1, i * 3 + 2, i * 3 + 3)))
        .collect();

    assert_eq!(parse(text.as_bytes(), Format::Obj, None).unwrap().facts, expected);
}

#[test]
fn a_measuring_reader_has_no_model() {
    let mut reader = stl::Reader::facts_only();
    reader.push(&write_stl(&cuboid([0.0; 3], [1.0; 3]))).unwrap();

    assert!(reader.finish().is_err());
    assert!(stl::Reader::facts_only().finish_facts().is_err(), "an empty file");
}

/// Wide, less high, hardly deep: every side looks different.
fn plank() -> Model {
    let mut m = parse(&write_stl(&cuboid([0.0; 3], [4.0, 2.0, 0.5])), Format::Stl, None).unwrap();
    m.center();

    m
}

fn small() -> RenderOptions {
    RenderOptions { width: 60, height: 40, shadow: false, ..Default::default() }
}

fn decode(file: &[u8]) -> (u32, u32, Vec<Vec<u8>>) {
    let mut reader = png::Decoder::new(std::io::Cursor::new(file)).read_info().unwrap();
    let count = reader.info().animation_control().map_or(1, |a| a.num_frames);
    let (width, height) = (reader.info().width, reader.info().height);

    let frames = (0..count).map(|_| {
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut pixels).unwrap();

        pixels
    });

    (width, height, frames.collect())
}

#[test]
fn named_views_show_the_right_side() {
    let m = plank();

    let covered = |view: &str| {
        let pixels = Renderer::new(&m).rgba(&small().with_orbit(view).unwrap()).unwrap();
        let hit: Vec<_> = (0..60 * 40).filter(|i| pixels[i * 4 + 3] > 128).map(|i| (i % 60, i / 60)).collect();
        let span = |v: Vec<usize>| v.iter().max().unwrap() - v.iter().min().unwrap() + 1;

        (span(hit.iter().map(|p| p.0).collect()), span(hit.iter().map(|p| p.1).collect()))
    };

    let (front, side, top) = (covered("front"), covered("right"), covered("top"));

    assert_eq!((front, side, top), (covered("back"), covered("left"), covered("bottom")));
    assert!(front.0 > front.1 && front.1 > top.1, "front {front:?}, top {top:?}");
    assert!(side.0 < side.1 && side.0 < front.0, "side {side:?}");
}

#[test]
fn a_sheet_puts_each_view_in_its_own_cell() {
    let m = plank();
    let renderer = Renderer::new(&m);
    let views = ["iso", "front", "right", "top", "30deg 60deg auto"];

    for (count, columns, rows) in [(1, 1, 1), (2, 2, 1), (3, 3, 1), (4, 2, 2), (5, 3, 2)] {
        let (w, h, frames) = decode(&renderer.sheet_png(&small(), &views[..count]).unwrap());

        assert_eq!((w, h), (60 * columns, 40 * rows), "{count} views");

        for (i, view) in views[..count].iter().enumerate() {
            let alone = renderer.rgba(&small().with_orbit(view).unwrap()).unwrap();
            let (left, above) = (i as u32 % columns * 60, i as u32 / columns * 40);

            let cell: Vec<u8> = (0..40)
                .flat_map(|y| {
                    let at = (((above + y) * w + left) * 4) as usize;

                    frames[0][at..at + 240].to_vec()
                })
                .collect();

            assert!(cell == alone, "view {i} of {count}");
        }
    }

    assert!(renderer.sheet_png(&small(), &[]).is_err());
    assert!(renderer.sheet_png(&small(), &["top"; 17]).is_err());
    assert!(renderer.sheet_png(&small(), &["sideways"]).is_err());
    assert!(renderer.sheet_png(&RenderOptions { width: u32::MAX, ..small() }, &["top"]).is_err());
}

#[test]
fn a_turntable_goes_round_once() {
    let m = plank();
    let renderer = Renderer::new(&m);
    let file = renderer.turntable_png(&small(), Turntable { frames: 4, seconds: 2.0 }).unwrap();
    let (w, h, frames) = decode(&file);

    assert_eq!((w, h, frames.len()), (60, 40, 4));

    for (i, frame) in frames.iter().enumerate() {
        let orbit = format!("{}deg 75deg auto", i * 90);

        assert!(*frame == renderer.rgba(&small().with_orbit(&orbit).unwrap()).unwrap(), "frame {i}");
    }

    let info = png::Decoder::new(std::io::Cursor::new(&file[..])).read_info().unwrap();
    let frame = info.info().frame_control().unwrap();

    assert_eq!((frame.delay_num, frame.delay_den), (500, 1000));

    for (frames, seconds) in [(1, 2.0), (361, 2.0), (8, 0.0), (8, f32::NAN)] {
        assert!(renderer.turntable_png(&small(), Turntable { frames, seconds }).is_err());
    }
}
