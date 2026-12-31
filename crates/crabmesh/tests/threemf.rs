//! 3MF files laid out as slicers and CAD programs write them, and broken ones.

use std::io::Write;

use crabmesh::{Format, Model, Result, Simplify, glb, parse};
use flate2::{Compression, Crc, write::DeflateEncoder};

const RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
 <Relationship Target="/Metadata/plate_1.png" Id="rel-2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail"/>
 <Relationship Target="/3D/3dmodel.model" Id="rel-1" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>"#;

#[derive(Clone, Copy, PartialEq)]
enum Pack {
    Store,
    Deflate,
    /// All sizes and offsets in 64 bits, as lib3mf does.
    Wide,
}

fn zip(files: &[(&str, &str)], pack: Pack) -> Vec<u8> {
    let (mut out, mut directory) = (Vec::new(), Vec::new());
    for (name, content) in files {
        let mut crc = Crc::new();
        crc.update(content.as_bytes());
        let mut deflate = DeflateEncoder::new(Vec::new(), Compression::default());
        deflate.write_all(content.as_bytes()).unwrap();
        let (method, data) =
            if pack == Pack::Store { (0u16, content.as_bytes().to_vec()) } else { (8, deflate.finish().unwrap()) };
        let sizes = [content.len() as u64, data.len() as u64, out.len() as u64];
        let narrow = |v: u64| if pack == Pack::Wide { u32::MAX } else { v as u32 }.to_le_bytes();

        // Flag 8: sizes come after the data, so the local header says 0, as writers of streams do.
        out.extend(b"PK\x03\x04\x14\0\x08\0");
        out.extend(method.to_le_bytes());
        out.extend([0; 16]);
        out.extend((name.len() as u16).to_le_bytes());
        out.extend([4, 0]);
        out.extend(name.as_bytes());
        out.extend([0xFE, 0xCA, 0, 0]);
        out.extend(&data);

        directory.extend(b"PK\x01\x02\x14\0\x14\0\x08\0");
        directory.extend(method.to_le_bytes());
        directory.extend([0; 4]);
        directory.extend(crc.sum().to_le_bytes());
        directory.extend(narrow(sizes[1]));
        directory.extend(narrow(sizes[0]));
        directory.extend((name.len() as u16).to_le_bytes());
        directory.extend(if pack == Pack::Wide { 28u16 } else { 0 }.to_le_bytes());
        directory.extend([0; 10]);
        directory.extend(narrow(sizes[2]));
        directory.extend(name.as_bytes());
        if pack == Pack::Wide {
            directory.extend([1, 0, 24, 0]);
            directory.extend(sizes.iter().flat_map(|s| s.to_le_bytes()));
        }
    }
    let (start, count) = (out.len() as u64, files.len() as u64);
    out.extend(&directory);
    if pack == Pack::Wide {
        let record = out.len() as u64;
        out.extend(b"PK\x06\x06");
        out.extend([0; 20]);
        out.extend([count, count, directory.len() as u64, start].iter().flat_map(|v| v.to_le_bytes()));
        out.extend(b"PK\x06\x07\0\0\0\0");
        out.extend(record.to_le_bytes());
        out.extend([1, 0, 0, 0]);
    }
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend([(count as u16).to_le_bytes(); 2].as_flattened());
    out.extend((directory.len() as u32).to_le_bytes());
    out.extend(if pack == Pack::Wide { u32::MAX } else { start as u32 }.to_le_bytes());
    out.extend([0; 2]);
    out
}

const CORNERS: [[f32; 3]; 8] =
    [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.], [0., 0., 1.], [1., 0., 1.], [1., 1., 1.], [0., 1., 1.]];
const SIDES: [[usize; 3]; 12] = [
    [0, 3, 2], [0, 2, 1], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4],
    [3, 7, 6], [3, 6, 2], [0, 4, 7], [0, 7, 3], [1, 2, 6], [1, 6, 5],
];

/// A box from the origin, wound outwards. `extra` gives more attributes for each triangle.
fn mesh([x, y, z]: [f32; 3], extra: impl Fn(usize) -> String) -> String {
    let vertices: String =
        CORNERS.iter().map(|p| format!("<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>\n", p[0] * x, p[1] * y, p[2] * z)).collect();
    let triangles: String = (SIDES.iter().enumerate())
        .map(|(i, [a, b, c])| format!("<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"{}/>\n", extra(i)))
        .collect();
    format!("<mesh><vertices>{vertices}</vertices><triangles>{triangles}</triangles></mesh>")
}

fn cuboid(size: [f32; 3]) -> String {
    mesh(size, |_| String::new())
}

fn model(attributes: &str, resources: &str, build: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <model {attributes} xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\" \
         xmlns:m=\"http://schemas.microsoft.com/3dmanufacturing/material/2015/02\" \
         xmlns:p=\"http://schemas.microsoft.com/3dmanufacturing/production/2015/06\">\n\
         <metadata name=\"Title\">Nuts &amp; bolts</metadata>\n\
         <resources>{resources}</resources><build>{build}</build></model>"
    )
}

fn read(text: &str) -> Result<Model> {
    parse(&zip(&[("_rels/.rels", RELS), ("3D/3dmodel.model", text)], Pack::Deflate), Format::ThreeMf, None)
}

fn fails(text: &str, message: &str) {
    let e = read(text).unwrap_err();
    assert!(e.0.contains(message), "{e}");
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= b.abs() * 1e-4
}

#[test]
fn units_become_millimetres() {
    let object = format!("<object id=\"1\">{}</object>", cuboid([1.0, 2.0, 3.0]));
    for (attributes, mm) in [
        ("", 1.0),
        ("unit=\"millimeter\"", 1.0),
        ("unit=\"micron\"", 0.001),
        ("unit=\"centimeter\"", 10.0),
        ("unit=\"inch\"", 25.4),
        ("unit=\"foot\"", 304.8),
        ("unit=\"meter\"", 1000.0),
    ] {
        let f = read(&model(attributes, &object, "<item objectid=\"1\"/>")).unwrap().facts;
        assert!((0..3).all(|i| close(f.size[i] as f64, mm * (i + 1) as f64)), "{attributes}: {:?}", f.size);
        assert!(close(f.volume.unwrap(), 6.0 * mm.powi(3)), "{attributes}");
        assert_eq!((f.triangles, f.unit, f.watertight), (12, Some("mm"), true));
    }
    fails(&model("unit=\"parsec\"", &object, ""), "unknown unit 'parsec'");
}

#[test]
fn every_way_to_pack_gives_the_same() {
    let text = model("", &format!("<object id=\"1\">{}</object>", cuboid([1.0; 3])), "<item objectid=\"1\"/>");
    let files = [("[Content_Types].xml", "<Types/>"), ("_rels/.rels", RELS), ("3D/3dmodel.model", &text)];
    let glb = |bytes: &[u8]| glb::write(&parse(bytes, Format::ThreeMf, None).unwrap(), true);
    let expected = glb(&zip(&files, Pack::Store));
    assert!(expected == glb(&zip(&files, Pack::Deflate)));
    assert!(expected == glb(&zip(&files, Pack::Wide)));

    let mut commented = zip(&files, Pack::Deflate);
    let at = commented.len() - 2;
    commented[at..].copy_from_slice(&[5, 0]);
    commented.extend(b"hello");
    assert!(expected == glb(&commented));

    // Without relationships, by the usual name; with them, by any name and in any case.
    assert!(expected == glb(&zip(&[("3D/3dmodel.model", &text)], Pack::Deflate)));
    let elsewhere = RELS.replace("/3D/3dmodel.model", "/Models/Part.model");
    assert!(expected == glb(&zip(&[("_rels/.rels", &elsewhere), ("models/part.MODEL", &text)], Pack::Deflate)));
}

#[test]
fn items_and_components_are_moved_and_turned() {
    // A unit box, twice as tall inside its assembly, which stands twice on the plate. The second is turned a
    // quarter around Z.
    let resources = format!(
        "<object id=\"1\">{}</object><object id=\"2\"><components>\
         <component objectid=\"1\"/>\
         <component objectid=\"1\" transform=\"1 0 0 0 1 0 0 0 2 10 0 0\"/></components></object>",
        cuboid([1.0; 3])
    );
    let build = "<item objectid=\"2\"/><item objectid=\"2\" transform=\"0 1 0 -1 0 0 0 0 1 0 20 5\"/>";
    let m = read(&model("", &resources, build)).unwrap();
    assert_eq!((m.facts.triangles, m.parts.len()), (48, 1));
    // The first spans x 0..11, y 0..1, z 0..2; the second x -1..0, y 20..31, z 5..7.
    assert_eq!(m.facts.size, [12.0, 31.0, 7.0]);
    assert!(close(m.facts.volume.unwrap(), 6.0));
}

#[test]
fn an_object_that_is_inside_out_still_adds_its_volume() {
    let outwards = cuboid([1.0, 2.0, 3.0]);
    let inwards = outwards.replace("v1", "v0").replace("v2", "v1").replace("v0", "v2");
    let objects = format!("<object id=\"1\">{outwards}</object><object id=\"2\">{inwards}</object>");
    let build = "<item objectid=\"1\"/><item objectid=\"2\" transform=\"1 0 0 0 1 0 0 0 1 9 0 0\"/>";
    assert!(close(read(&model("", &objects, build)).unwrap().facts.volume.unwrap(), 12.0));
}

#[test]
fn mirrored_objects_are_not_inside_out() {
    let object = format!("<object id=\"1\">{}</object>", cuboid([1.0, 2.0, 3.0]));
    // One plain and one mirrored: volumes with opposite signs would cancel out.
    let build = "<item objectid=\"1\"/><item objectid=\"1\" transform=\"-1 0 0 0 1 0 0 0 1 -5 0 0\"/>";
    assert!(close(read(&model("", &object, build)).unwrap().facts.volume.unwrap(), 12.0));
}

#[test]
fn colours_come_from_the_triangle_or_else_the_object() {
    let resources = format!(
        "<basematerials id=\"5\"><base name=\"Red PLA\" displaycolor=\"#FF0000\"/>\
         <base name=\"Glass\" displaycolor=\"#0000FF80\"/></basematerials>\
         <m:colorgroup id=\"6\"><m:color color=\"#00FF00FF\"/></m:colorgroup>\
         <object id=\"1\" pid=\"5\" pindex=\"0\">{}</object><object id=\"2\">{}</object>",
        mesh([1.0; 3], |i| match i {
            0..4 => String::new(),
            4..8 => " pid=\"5\" p1=\"1\"".into(),
            8..10 => " pid=\"6\" p1=\"0\" p2=\"0\" p3=\"0\"".into(),
            _ => " pid=\"77\" p1=\"0\"".into(), // a texture, or anything else that isn't read
        }),
        cuboid([1.0; 3]),
    );
    let build = "<item objectid=\"1\"/><item objectid=\"2\" transform=\"1 0 0 0 1 0 0 0 1 5 0 0\"/>";
    let m = read(&model("", &resources, build)).unwrap();
    let find = |color: [f32; 4]| {
        let part = m.parts.iter().find(|p| {
            m.materials[p.material].color.iter().zip(color).all(|(a, b)| (a - b).abs() < 0.01)
        });
        part.map(|p| (p.indices.len() / 3, m.materials[p.material].name.as_str()))
    };
    assert_eq!(find([1.0, 0.0, 0.0, 1.0]), Some((4, "Red PLA")));
    assert_eq!(find([0.0, 0.0, 1.0, 0.5]), Some((4, "Glass")));
    assert_eq!(find([0.0, 1.0, 0.0, 1.0]), Some((2, "")));
    assert_eq!(find([1.0; 4]), Some((14, "")), "two without a known colour, and the plain box");
    assert!(m.takes_color(), "the plain box does");
    let red = read(&model("", &resources, "<item objectid=\"1\"/>").replace(" pid=\"77\" p1=\"0\"", "")).unwrap();
    assert!(!red.takes_color());
    assert!(m.facts.watertight, "splitting by colour opens no seams");

    let bad = "<basematerials id=\"5\"><base name=\"x\" displaycolor=\"red\"/></basematerials>";
    fails(&model("", bad, ""), "unreadable colour 'red'");
}

/// The colours of the first `count` triangles, in groups by colour, as 0 to 255 in sRGB.
fn colours(resources: &str, extra: impl Fn(usize) -> String) -> Vec<([u8; 4], usize)> {
    let object = format!("{resources}<object id=\"99\">{}</object>", mesh([1.0; 3], extra));
    let m = read(&model("", &object, "<item objectid=\"99\"/>")).unwrap();
    let srgb = |c: f32| if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    let byte = |c: f32| (c * 255.0).round() as u8;
    let mut out: Vec<_> = (m.parts.iter())
        .map(|p| (m.materials[p.material].color, p.indices.len() / 3))
        .map(|([r, g, b, a], n)| ([byte(srgb(r)), byte(srgb(g)), byte(srgb(b)), byte(a)], n))
        .collect();
    out.sort();
    out
}

#[test]
fn mixed_and_layered_colours() {
    let resources = "<basematerials id=\"1\"><base name=\"Black\" displaycolor=\"#000000\"/>\
        <base name=\"Red\" displaycolor=\"#FF0000\"/></basematerials>\
        <m:compositematerials id=\"2\" matid=\"1\" matindices=\"0 1\">\
        <m:composite values=\"0 1\"/><m:composite values=\"0.5 0.5\"/><m:composite values=\"0 0\"/></m:compositematerials>\
        <m:colorgroup id=\"3\"><m:color color=\"#00FF00\"/><m:color color=\"#0000FF00\"/><m:color color=\"#FFFF00\"/></m:colorgroup>\
        <m:multiproperties id=\"4\" pids=\"1 77 3\"><m:multi pindices=\"1 5 0\"/><m:multi pindices=\"1 0 1\"/></m:multiproperties>\
        <m:multiproperties id=\"5\" pids=\"77 1\"><m:multi pindices=\"0 1\"/><m:multi/></m:multiproperties>\
        <m:multiproperties id=\"6\" pids=\"3 3\" blendmethods=\"multiply\"><m:multi pindices=\"0 2\"/></m:multiproperties>";
    let one = |pid: usize, index: usize| {
        let all = colours(resources, |_| format!(" pid=\"{pid}\" p1=\"{index}\""));
        assert_eq!((all.len(), all[0].1), (1, 12));
        all[0].0
    };
    assert_eq!(one(2, 0), [255, 0, 0, 255]);
    assert_eq!(one(2, 1), [188, 0, 0, 255], "half the light");
    assert_eq!(one(2, 2), [255; 4], "nothing mixed is no colour");
    assert_eq!(one(4, 0), [0, 255, 0, 255], "the top layer covers the others");
    assert_eq!(one(4, 1), [255, 0, 0, 255], "unless it is transparent");
    assert_eq!(one(5, 0), [255, 0, 0, 255], "a texture is skipped");
    assert_eq!(one(5, 1), [0, 0, 0, 255], "without numbers, the first of each");
    assert_eq!(one(6, 0), [0, 255, 0, 255]);

    let bad = resources.replace("0.5 0.5", "half half");
    fails(&model("", &bad, ""), "unreadable values");
}

#[test]
fn thousands_of_colours_become_a_palette() {
    let shades: String = (0..5000).map(|i| format!("<m:color color=\"#{:02X}{:02X}00\"/>", i % 250, i / 250 * 12)).collect();
    let resources = format!("<m:colorgroup id=\"1\">{shades}</m:colorgroup>");
    let wanted = [0, 4999, 2600, 1234];
    let got = colours(&resources, |i| match wanted.get(i) {
        Some(color) => format!(" pid=\"1\" p1=\"{color}\""),
        None => String::new(),
    });
    assert!(got.contains(&([255; 4], 8)), "what has no colour stays without: {got:?}");
    for i in wanted {
        let close = |c: &[u8; 4]| c[0].abs_diff((i % 250) as u8) <= 25 && c[1].abs_diff((i / 250 * 12) as u8) <= 25;
        assert!(got.iter().any(|(c, _)| close(c) && c[2] == 0), "{i}: {got:?}");
    }

    let object = format!("{resources}<object id=\"9\" pid=\"1\">{}</object>", cuboid([1.0; 3]));
    assert!(read(&model("", &object, "<item objectid=\"9\"/>")).unwrap().materials.len() <= 256);
}

#[test]
fn lattices_are_named_as_the_problem() {
    let beams = "<object id=\"1\"><mesh><vertices><vertex x=\"0\" y=\"0\" z=\"0\"/><vertex x=\"1\" y=\"0\" z=\"0\"/></vertices>\
        <b:beamlattice radius=\"1\"><b:beams><b:beam v1=\"0\" v2=\"1\"/></b:beams></b:beamlattice></mesh></object>";
    fails(&model("xmlns:b=\"b\"", beams, "<item objectid=\"1\"/>"), "beam lattice");
    // Often with a mesh that only clips the beams, and isn't placed.
    let clipped = format!("{beams}<object id=\"2\">{}</object>", cuboid([1.0; 3]));
    fails(&model("xmlns:b=\"b\"", &clipped, "<item objectid=\"1\"/>"), "beam lattice");
}

/// Bambu Studio and OrcaSlicer keep each object in its own file, with the shapes that change settings as `other`.
#[test]
fn projects_with_a_file_for_each_object() {
    let root = model(
        "requiredextensions=\"p\"",
        "<object id=\"2\" p:UUID=\"1\" type=\"model\"><components>\
         <component p:path=\"/3D/Objects/part_1.model\" objectid=\"1\" p:UUID=\"2\" transform=\"1 0 0 0 1 0 0 0 1 0 0 0\"/>\
         <component p:path=\"/3D/Objects/part_1.model\" objectid=\"2\" p:UUID=\"3\" transform=\"1 0 0 0 1 0 0 0 1 0 0 0\"/>\
         </components></object>",
        "<item objectid=\"2\" p:UUID=\"4\" transform=\"1 0 0 0 1 0 0 0 1 128 128 1\" printable=\"1\"/>",
    );
    let part = model(
        "",
        &format!(
            "<object id=\"1\" type=\"model\">{}</object><object id=\"2\" type=\"other\">{}</object>",
            mesh([20.0, 10.0, 2.0], |i| if i == 0 { " paint_color=\"8\"".into() } else { String::new() }),
            cuboid([100.0; 3])
        ),
        "",
    );
    let files = [("_rels/.rels", RELS), ("3D/3dmodel.model", &root), ("3D/Objects/part_1.model", &part)];
    let m = parse(&zip(&files, Pack::Deflate), Format::ThreeMf, None).unwrap();
    assert_eq!((m.facts.size, m.facts.triangles), ([20.0, 10.0, 2.0], 12));

    let e = parse(&zip(&files[..2], Pack::Deflate), Format::ThreeMf, None).unwrap_err();
    assert!(e.0.contains("lacks the file '3d/objects/part_1.model'"), "{e}");
}

#[test]
fn only_what_is_placed_counts() {
    let objects = format!("<object id=\"1\">{0}</object><object id=\"2\">{0}</object>", cuboid([1.0; 3]));
    assert_eq!(read(&model("", &objects, "<item objectid=\"2\"/>")).unwrap().facts.triangles, 12);
    fails(&model("", &objects, ""), "no triangles");
}

#[test]
fn broken_models_are_refused() {
    let object = format!("<object id=\"1\">{}</object>", cuboid([1.0; 3]));
    let item = "<item objectid=\"1\"/>";
    let good = model("", &object, item);
    assert!(read(&good).is_ok());
    fails(&model("", &object, "<item objectid=\"9\"/>"), "places object 9");
    fails(&model("", &object, "<item/>"), "without its objectid");
    fails(&model("", &object, "<item objectid=\"1\" transform=\"1 0 0\"/>"), "unreadable transform");
    fails(&model("", &object, "<item objectid=\"1\" transform=\"1 0 0 0 1 0 0 0 1 0 0 inf\"/>"), "unreadable transform");
    fails(&good.replacen("v1=\"0\"", "v1=\"8\"", 1), "missing vertex");
    fails(&good.replacen("v1=\"0\"", "", 1), "missing vertex");
    fails(&good.replacen("v1=\"0\"", "v1=\"-1\"", 1), "unreadable triangle");
    fails(&good.replacen("x=\"0\"", "x=\"wide\"", 1), "unreadable vertex");
    fails(&good.replacen("x=\"0\"", "", 1), "unreadable vertex");
    fails(&good[..good.len() - 8], "incomplete");
    fails(&good.replacen("</mesh>", "</mash>", 1), "could not read the 3MF");
}

#[test]
fn files_that_ask_for_too_much_are_refused() {
    let around = "<object id=\"1\"><components><component objectid=\"1\"/></components></object>";
    fails(&model("", around, "<item objectid=\"1\"/>"), "too deeply");

    // Each object holds the one before ten times, which makes 12 billion triangles.
    let mut objects = format!("<object id=\"0\">{}</object>", cuboid([1.0; 3]));
    for i in 1..10 {
        let ten = format!("<component objectid=\"{}\"/>", i - 1).repeat(10);
        objects += &format!("<object id=\"{i}\"><components>{ten}</components></object>");
    }
    fails(&model("", &objects, "<item objectid=\"9\"/>"), "too many objects");
    fails(&" ".repeat(200_000_000), "far too much");
}

#[test]
fn damaged_files_give_errors_and_never_crash() {
    assert!(parse(b"", Format::ThreeMf, None).is_err());
    assert!(parse(b"solid not a zip", Format::ThreeMf, None).is_err());

    let text = model("", &format!("<object id=\"1\">{}</object>", cuboid([1.0; 3])), "<item objectid=\"1\"/>");
    let files = [("_rels/.rels", RELS), ("3D/3dmodel.model", text.as_str())];
    for pack in [Pack::Store, Pack::Deflate, Pack::Wide] {
        let file = zip(&files, pack);
        let expected = parse(&file, Format::ThreeMf, None).unwrap().facts;
        for i in 0..file.len() {
            assert!(parse(&file[..i], Format::ThreeMf, None).is_err(), "cut at {i}");
            for bits in [0x01, 0x80, 0xFF] {
                let mut bad = file.clone();
                bad[i] ^= bits;
                // Harmless where nobody looks. Otherwise the sum of the content gives it away.
                if let Ok(m) = parse(&bad, Format::ThreeMf, None) {
                    assert_eq!(m.facts, expected, "byte {i}");
                }
            }
        }
    }
}

#[test]
fn z_is_up() {
    assert!(Format::from_name("Plate.3MF").unwrap().is_z_up());
    assert!(!Format::Stl.is_z_up() && !Format::Obj.is_z_up() && !Format::Glb.is_z_up());
}

#[test]
fn large_objects_can_be_simplified() {
    // A wavy sheet of 200,000 triangles.
    let side = 317;
    let mut text = String::from("<object id=\"1\"><mesh><vertices>");
    for i in 0..side * side {
        let (x, y) = ((i % side) as f32 / 10.0, (i / side) as f32 / 10.0);
        text += &format!("<vertex x=\"{x}\" y=\"{y}\" z=\"{}\"/>", (x.sin() + y.cos()) / 2.0);
    }
    text += "</vertices><triangles>";
    for i in (0..side * (side - 1)).filter(|i| i % side != side - 1) {
        let (a, b, c, d) = (i, i + 1, i + side + 1, i + side);
        text += &format!("<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"/><triangle v1=\"{a}\" v2=\"{c}\" v3=\"{d}\"/>");
    }
    text += "</triangles></mesh></object>";
    let mut m = read(&model("", &text, "<item objectid=\"1\"/>")).unwrap();
    m.optimize(Simplify::Auto);
    assert_eq!(m.facts.triangles, 199_712);
    assert!(m.triangle_count() < 100_000, "{}", m.triangle_count());
}
