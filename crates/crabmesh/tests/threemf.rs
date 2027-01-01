//! 3MF files laid out as slicers and CAD programs write them, and broken ones.

use std::io::Write;

use crabmesh::{Format, Model, Reader, Result, Simplify, glb, parse};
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

fn zip<C: AsRef<[u8]>>(files: &[(&str, C)], pack: Pack) -> Vec<u8> {
    let (mut out, mut directory) = (Vec::new(), Vec::new());

    for (name, content) in files {
        let content = content.as_ref();
        let mut crc = Crc::new();
        crc.update(content);

        let mut deflate = DeflateEncoder::new(Vec::new(), Compression::default());
        deflate.write_all(content).unwrap();

        let (method, data) =
            if pack == Pack::Store { (0u16, content.to_vec()) } else { (8, deflate.finish().unwrap()) };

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
fn colours_within_a_triangle() {
    let resources = "<basematerials id=\"1\"><base name=\"A\" displaycolor=\"#FF0000\"/>\
        <base name=\"B\" displaycolor=\"#0000FF\"/></basematerials>\
        <m:colorgroup id=\"2\"><m:color color=\"#FF0000\"/><m:color color=\"#0000FF80\"/></m:colorgroup>";

    let object = |extra: &str| {
        let mesh = mesh([1.0; 3], |i| if i == 0 { extra.to_owned() } else { String::new() });

        format!("{resources}<object id=\"9\">{mesh}</object>")
    };

    let blended = |extra: &str| {
        let m = read(&model("", &object(extra), "<item objectid=\"9\"/>")).unwrap();

        assert!(m.facts.watertight);

        m.parts.iter().find_map(|p| p.colors.clone())
    };

    let full = u16::MAX;

    assert_eq!(
        blended(" pid=\"2\" p1=\"0\" p2=\"1\" p3=\"0\""),
        Some(vec![[full, 0, 0, full], [0, 0, full, 32896], [full, 0, 0, full]])
    );

    assert_eq!(blended(" pid=\"2\" p1=\"1\""), None, "the same all over");
    assert_eq!(blended(" pid=\"1\" p1=\"0\" p2=\"1\" p3=\"0\""), None, "printers can't blend materials");
}

const IMAGES: &str = "<m:texture2d id=\"1\" path=\"/3D/a.png\" contenttype=\"image/png\" tilestyleu=\"mirror\" tilestylev=\"clamp\"/>\
    <m:texture2d id=\"2\" path=\"/3D/b.png\" contenttype=\"image/png\" filter=\"nearest\"/>\
    <m:texture2d id=\"3\" path=\"/3D/missing.png\" contenttype=\"image/png\"/>\
    <m:texture2dgroup id=\"11\" texid=\"1\"><m:tex2coord u=\"0\" v=\"0\"/><m:tex2coord u=\"1\" v=\"0.25\"/></m:texture2dgroup>\
    <m:texture2dgroup id=\"12\" texid=\"2\"><m:tex2coord u=\"0\" v=\"0\"/><m:tex2coord u=\"1\" v=\"0.25\"/></m:texture2dgroup>\
    <m:texture2dgroup id=\"13\" texid=\"3\"><m:tex2coord u=\"0\" v=\"0\"/><m:tex2coord u=\"1\" v=\"0\"/></m:texture2dgroup>\
    <m:colorgroup id=\"20\"><m:color color=\"#0000FF\"/></m:colorgroup>";

/// A box covered by images: `a` is opaque green, and `b` has red at the left and nothing at the right.
fn covered(more: &str, group: u32) -> Model {
    let image = |pixel: fn(usize) -> [u8; 4]| {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, 4, 4);
        encoder.set_color(png::ColorType::Rgba);

        let pixels: Vec<u8> = (0..16).flat_map(|i| pixel(i % 4)).collect();
        encoder.write_header().unwrap().write_image_data(&pixels).unwrap();

        out
    };

    let (a, b) = (image(|_| [0, 255, 0, 255]), image(|x| if x < 2 { [255, 0, 0, 255] } else { [0; 4] }));
    let mesh = mesh([1.0; 3], |_| format!(" pid=\"{group}\" p1=\"0\" p2=\"1\" p3=\"1\""));
    let text = model("", &format!("{IMAGES}{more}<object id=\"9\">{mesh}</object>"), "<item objectid=\"9\"/>");
    let files = [("3D/3dmodel.model", text.as_bytes()), ("3D/a.png", &a[..]), ("3D/b.png", &b[..])];

    parse(&zip(&files, Pack::Deflate), Format::ThreeMf, None).unwrap()
}

/// The first row of the image that covers a model.
fn image(m: &Model) -> Vec<[u8; 4]> {
    let texture = &m.textures[m.materials[m.parts[0].material].texture.unwrap()];
    let mut reader = png::Decoder::new(std::io::Cursor::new(texture.data())).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut pixels).unwrap();

    pixels.as_chunks::<4>().0[..4].to_vec()
}

#[test]
fn images_cover_triangles() {
    use crabmesh::Wrap;

    let m = covered("", 11);

    assert_eq!((m.parts.len(), m.textures.len()), (1, 1), "only what is used");
    assert_eq!((m.textures[0].wrap, m.textures[0].nearest), ([Wrap::Mirror, Wrap::Clamp], false));

    let uvs = m.parts[0].uvs.as_ref().unwrap();

    assert!(uvs.contains(&[0.0, 1.0]) && uvs.contains(&[1.0, 0.75]), "3MF counts from the bottom: {uvs:?}");

    let m = covered("", 12);

    assert_eq!((m.textures[0].wrap, m.textures[0].nearest), ([Wrap::Repeat; 2], true));
    assert!(m.textures[0].transparent);

    let m = covered("", 13);

    assert!(m.textures.is_empty() && m.takes_color(), "a missing image only costs the image");
}

#[test]
fn images_lie_on_colours_and_each_other() {
    let layers = |pids: &str, first: &str, second: &str, more: &str| {
        covered(&format!("<m:multiproperties id=\"30\" pids=\"{pids}\"{more}><m:multi pindices=\"{first}\"/><m:multi pindices=\"{second}\"/></m:multiproperties>"), 30)
    };

    let (red, green, blue) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]);
    let m = layers("20 12", "0 0", "0 1", "");

    assert_eq!(image(&m), [red, red, blue, blue]);
    assert!(!m.textures[0].transparent);
    assert_eq!(image(&layers("20 11 12", "0 0 0", "0 1 1", "")), [red, red, green, green]);
    assert_eq!(image(&layers("20 11 12", "0 0 1", "0 1 0", "")), [red, red, blue, blue], "those that lie differently");

    let m = layers("20 11", "0 0", "0 1", " blendmethods=\"multiply\"");

    assert_eq!(image(&m), [green; 4]);
    assert!(m.parts[0].colors.as_ref().unwrap().iter().all(|c| *c == [0, 0, u16::MAX, u16::MAX]));

    let m = layers("11 20", "0 0", "1 0", "");

    assert!(m.textures.is_empty(), "a colour on top hides it");
}

#[test]
fn thousands_of_colours_stay_as_they_are() {
    // More than there can be materials: they end up in the corners.
    let many: String = (0..300).map(|i| {
        format!("<object id=\"{}\">{}</object>", 100 + i, mesh([1.0; 3], |t| format!(" pid=\"1\" p1=\"{}\"", i * 12 + t)))
    }).collect();

    let shades: String = (0..3600).map(|i| format!("<m:color color=\"#{:02X}{:02X}00\"/>", i % 250, i / 250 * 12)).collect();
    let items: String = (0..300).map(|i| format!("<item objectid=\"{}\"/>", 100 + i)).collect();
    let m = read(&model("", &format!("<m:colorgroup id=\"1\">{shades}</m:colorgroup>{many}"), &items)).unwrap();

    assert_eq!((m.parts.len(), m.materials.len()), (1, 1));

    let colors: std::collections::HashSet<_> = m.parts[0].colors.as_ref().unwrap().iter().collect();

    assert_eq!(colors.len(), 3600);
}

#[test]
fn a_few_of_many_colours_are_materials() {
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

/// An object with a beam lattice between points on the plate, 10 mm apart.
fn lattice(attributes: &str, content: &str, placed: &str) -> String {
    let points = "<vertex x=\"0\" y=\"0\" z=\"0\"/><vertex x=\"10\" y=\"0\" z=\"0\"/><vertex x=\"0\" y=\"10\" z=\"0\"/><vertex x=\"10\" y=\"7\" z=\"3\"/>";
    let colours = "<basematerials id=\"5\"><base name=\"r\" displaycolor=\"#FF0000\"/><base name=\"b\" displaycolor=\"#0000FF\"/></basematerials>";

    // To cut off at: everything between 2 and 6 along x.
    let corners: String = (0..8)
        .map(|i| format!("<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>", 2 + (i & 1) * 4, (i >> 1 & 1) * 20 - 5, (i >> 2) * 20 - 5))
        .collect();

    let sides: String = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]]
        .iter()
        .flat_map(|[a, b, c, d]| [[a, b, c], [a, c, d]])
        .map(|[a, b, c]| format!("<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"/>"))
        .collect();

    let cube = format!("<object id=\"9\"><mesh><vertices>{corners}</vertices><triangles>{sides}</triangles></mesh></object>");

    model(
        "xmlns:b=\"b\"",
        &format!(
            "{colours}{cube}<object id=\"1\"><mesh><vertices>{points}</vertices><triangles/>\
             <b:beamlattice radius=\"1\" minlength=\"0.01\" {attributes}>{content}</b:beamlattice></mesh></object>"
        ),
        &format!("<item objectid=\"1\" {placed}/>"),
    )
}

fn built(model: &str) -> Model {
    read(model).unwrap()
}

fn beams(list: &str) -> String {
    format!("<b:beams>{}</b:beams>", list.split(',').map(|b| format!("<b:beam {b}/>")).collect::<String>())
}

/// The signed volume of a model with a single rod or ball, and whether all normals point out of it.
fn solid(m: &Model) -> (f64, bool) {
    let part = &m.parts[0];
    let normals = part.normals.as_ref().unwrap();
    let (mut volume, mut out) = (0.0, true);

    for t in part.indices.chunks_exact(3) {
        let [a, b, c] = [0, 1, 2].map(|i| part.positions[t[i] as usize].map(f64::from));

        let cross: [f64; 3] = std::array::from_fn(|i| {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);

            (b[j] - a[j]) * (c[k] - a[k]) - (b[k] - a[k]) * (c[j] - a[j])
        });

        volume += (0..3).map(|i| a[i] * cross[i]).sum::<f64>() / 6.0;
        out &= t.iter().all(|&i| (0..3).map(|k| cross[k] * normals[i as usize][k] as f64).sum::<f64>() > 0.0);
    }

    (volume, out)
}

#[test]
fn rods_have_their_radii_and_caps() {
    use std::f64::consts::PI;

    let ball = 4.0 / 3.0 * PI;

    let cases = [
        ("cap=\"butt\"", "v1=\"0\" v2=\"1\"", 10.0 * PI),
        ("", "v1=\"0\" v2=\"1\"", 10.0 * PI + ball),
        ("cap=\"hemisphere\"", "v1=\"1\" v2=\"0\" cap2=\"butt\"", 10.0 * PI + ball / 2.0),
        ("cap=\"butt\"", "v1=\"0\" v2=\"1\" r1=\"2\"", 40.0 * PI),
        ("cap=\"butt\"", "v1=\"0\" v2=\"1\" r1=\"3\" r2=\"1\"", 10.0 / 3.0 * PI * 13.0),
    ];

    for (attributes, beam, volume) in cases {
        // Mirrored and stretched too, which mustn't turn it inside out.
        for (placed, times) in [("", 1.0), ("transform=\"-1 0 0 0 1 0 0 0 1 0 0 0\"", 1.0), ("transform=\"1 0 0 0 1 0 1 0 3 0 0 0\"", 3.0)] {
            let m = built(&lattice(attributes, &beams(beam), placed));
            let (got, out) = solid(&m);

            assert!((got / volume / times - 1.0).abs() < 0.02, "{beam} {placed}: {got} instead of {volume}");
            assert!(out, "{beam} {placed}");
            assert!(m.facts.watertight && m.facts.area.is_none() && m.facts.volume.is_none());
        }
    }
}

#[test]
fn balls_sit_where_the_lattice_wants_them() {
    let rod = beams("v1=\"0\" v2=\"1\"");

    let size = |attributes: &str, balls: &str| {
        let m = built(&lattice(&format!("cap=\"butt\" {attributes}"), &format!("{rod}{balls}"), ""));

        assert!(m.facts.watertight);

        m.facts.size[0]
    };

    let one = "<b:balls><b:ball vindex=\"1\" r=\"3\"/></b:balls>";

    assert_eq!(size("", one), 10.0, "none are wanted");
    assert!((12.8..13.2).contains(&size("ballmode=\"mixed\" ballradius=\"2\"", one)));
    assert!((14.8..15.3).contains(&size("b:ballmode=\"all\" b:ballradius=\"2\"", one)));
    assert!((13.8..14.3).contains(&size("ballmode=\"all\" ballradius=\"2\"", "")));
}

#[test]
fn lattices_are_cut_off_at_another_shape() {
    // This one goes through it at a slant.
    for clipping in ["clippingmode", "clipping"] {
        let m = built(&lattice(&format!("{clipping}=\"inside\" clippingmesh=\"9\""), &beams("v1=\"0\" v2=\"3\""), ""));

        assert!(m.facts.watertight);

        let [x, y, z] = m.facts.size;

        assert!((x - 4.0).abs() < 0.001 && y < 6.0 && z < 4.0, "flush with both sides: {:?}", m.facts.size);
    }

    let m = built(&lattice("cap=\"butt\" clippingmode=\"outside\" clippingmesh=\"9\"", &beams("v1=\"0\" v2=\"3\""), ""));

    assert!(m.facts.watertight);

    let middle: Vec<_> = m.parts[0].positions.iter().filter(|p| p[0].abs() < 0.9).collect();

    assert!(middle.is_empty(), "nothing is left inside: {middle:?}");
    assert!(m.facts.size[0] > 9.9);

    let gone = lattice("clippingmode=\"inside\" clippingmesh=\"9\"", &beams("v1=\"0\" v2=\"2\" r1=\"0.5\""), "");
    fails(&gone, "no triangles");
    fails(&lattice("clippingmode=\"inside\" clippingmesh=\"77\"", &beams("v1=\"0\" v2=\"1\""), ""), "isn't there");
}

#[test]
fn lattices_have_colours_and_keep_their_shape() {
    let list = "v1=\"0\" v2=\"1\",v1=\"0\" v2=\"2\" p1=\"1\",v1=\"1\" v2=\"3\" pid=\"5\" p1=\"1\"";
    let mut m = built(&lattice("pid=\"5\" pindex=\"0\"", &beams(list), ""));
    let one = 12 * 12;

    assert_eq!(filaments(&m), [("b", 2 * one), ("r", one)]);

    m.optimize(Simplify::Auto);

    assert_eq!(m.triangle_count(), 3 * one);

    let back = parse(&glb::write(&m, true), Format::Glb, None).unwrap();

    assert!(back.parts.iter().all(|p| p.normals.is_some()));

    m.optimize(Simplify::To { ratio: 0.3, error: 0.1 });

    assert!(m.triangle_count() < 2 * one, "unless asked to");

    // Many rods get fewer triangles each, and are left alone while a mesh beside them is simplified.
    let many = beams(&vec!["v1=\"0\" v2=\"1\""; 2000].join(","));
    let mut m = built(&lattice("", &many, ""));

    assert_eq!(m.facts.triangles, 2000 * 64);

    m.optimize(Simplify::Auto);

    assert_eq!(m.triangle_count(), 2000 * 64);

    let mut facts = Reader::facts_only(Format::ThreeMf);
    facts.push(&zip(&[("_rels/.rels", RELS), ("3D/3dmodel.model", &lattice("", &many, ""))], Pack::Deflate)).unwrap();

    assert_eq!(facts.finish_facts().unwrap(), m.facts);
}

#[test]
fn broken_lattices_are_errors() {
    fails(&lattice("", &beams("v1=\"0\" v2=\"4\""), ""), "missing vertex");
    fails(&lattice("", &beams("v1=\"0\" v2=\"1\" r1=\"-1\""), ""), "unreadable r1");
    fails(&lattice("", &beams("v1=\"0\" v2=\"1\" r1=\"NaN\""), ""), "unreadable r1");
    fails(&lattice("", &beams("v1=\"0\""), ""), "v2");
    fails(&lattice("", "<b:balls><b:ball vindex=\"9\"/></b:balls>", ""), "missing vertex");
    fails(&lattice("", &beams("v1=\"1\" v2=\"1\""), ""), "no triangles");
    fails(&lattice("", "", ""), "no triangles");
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

/// How many triangles each filament has.
fn filaments(m: &Model) -> Vec<(&str, usize)> {
    let mut out: Vec<_> = m.parts.iter().map(|p| (m.materials[p.material].name.as_str(), p.indices.len() / 3)).collect();
    out.sort();

    out
}

/// A project as OrcaSlicer writes it: an object with parts in a file of its own, and settings beside it.
fn project(settings: &str, colours: &str, paint: impl Fn(usize) -> String) -> Model {
    let component = |id: u32, x: u32| {
        format!("<component p:path=\"/3D/Objects/o.model\" objectid=\"{id}\" transform=\"1 0 0 0 1 0 0 0 1 {x} 0 0\"/>")
    };

    let root = model(
        "",
        &format!("<object id=\"8\"><components>{}{}{}</components></object>", component(1, 0), component(1, 5), component(3, 10)),
        "<item objectid=\"8\"/>",
    );

    let object = model("", &format!("<object id=\"1\">{0}</object><object id=\"3\">{0}</object>", mesh([1.0; 3], paint)), "");

    let files = [
        ("_rels/.rels", RELS),
        ("3D/3dmodel.model", &root),
        ("3D/Objects/o.model", &object),
        ("Metadata/model_settings.config", settings),
        ("Metadata/project_settings.config", colours),
    ];

    parse(&zip(&files, Pack::Deflate), Format::ThreeMf, None).unwrap()
}

const FILAMENTS: &str = r##"{"filament_colour": ["#FF0000", "#00FF00", "#0000FFFF"], "layer_height": "0.2"}"##;

fn parts(object: &str, extruders: [&str; 3], last: &str) -> String {
    let part = |id: u32, extruder: &str, subtype: &str| {
        let extruder = if extruder.is_empty() { String::new() } else { format!("<metadata key=\"extruder\" value=\"{extruder}\"/>") };

        format!("<part id=\"{id}\" subtype=\"{subtype}\"><metadata key=\"name\" value=\"a &amp; b\"/>{extruder}</part>")
    };

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<config><object id=\"8\"><metadata key=\"extruder\" value=\"{object}\"/>{}{}{}</object>\
         <plate><metadata key=\"extruder\" value=\"9\"/></plate></config>",
        part(1, extruders[0], "normal_part"), part(1, extruders[1], "normal_part"), part(3, extruders[2], last)
    )
}

#[test]
fn parts_have_the_colour_of_their_filament() {
    let plain = |_| String::new();

    // Two parts share a shape, and the last has nothing of its own.
    let m = project(&parts("3", ["1", "2", ""], "normal_part"), FILAMENTS, plain);

    assert_eq!(filaments(&m), [("Filament 1", 12), ("Filament 2", 12), ("Filament 3", 12)]);

    let red = m.materials.iter().find(|m| m.name == "Filament 1").unwrap();

    assert_eq!(red.color, [1.0, 0.0, 0.0, 1.0]);
    assert!(!m.takes_color());

    // Numbers without a filament fall back to the object, and that to the first.
    let m = project(&parts("2", ["0", "7", "2"], "normal_part"), FILAMENTS, plain);

    assert_eq!(filaments(&m), [("Filament 2", 36)]);

    let m = project(&parts("9", ["", "", ""], "normal_part"), FILAMENTS, plain);

    assert_eq!(filaments(&m), [("Filament 1", 36)]);

    for helper in ["modifier_part", "negative_part", "support_blocker", "support_enforcer"] {
        let m = project(&parts("1", ["", "", "2"], helper), FILAMENTS, plain);

        assert_eq!((filaments(&m), m.facts.triangles), (vec![("Filament 1", 24)], 24), "{helper}");
    }
}

#[test]
fn unreadable_settings_only_cost_the_colours() {
    let plain = |_| String::new();
    let good = parts("2", ["", "", ""], "normal_part");

    for colours in ["", "{", "[]", "{}", r#"{"filament_colour": 5}"#, r#"{"filament_colour": ["", "blue"]}"#] {
        assert_eq!(filaments(&project(&good, colours, plain)), [("", 36)], "{colours}");
    }

    for settings in ["", "<config>", "<config><object id=\"x\"/>", "<config><object id=\"8\"><part/></object></config>"] {
        assert_eq!(filaments(&project(settings, FILAMENTS, plain)), [("Filament 1", 36)], "{settings}");
    }
}

#[test]
fn painted_colours_cut_triangles() {
    // One triangle all green, one cut in four with a blue corner. Its three neighbours are cut to fit.
    let paint = |i| match i {
        0 => " paint_color=\"8\"".into(),
        6 => " paint_color=\"0C0003\"".into(),
        _ => String::new(),
    };

    let mut m = project(&parts("1", ["", "", ""], "normal_part"), FILAMENTS, paint);

    assert_eq!(m.facts.triangles, 36, "facts are about the file");
    assert!(m.facts.watertight && close(m.facts.volume.unwrap(), 3.0));

    let count = |m: &Model, name| filaments(m).iter().find(|f| f.0 == name).unwrap().1;

    assert_eq!((count(&m, "Filament 2"), count(&m, "Filament 3")), (3, 3));
    assert_eq!(m.triangle_count(), 3 * (12 + 3 + 3));

    let again = parse(&glb::write(&m, false), Format::Glb, None).unwrap();

    assert!(again.facts.watertight, "cutting opens no gaps");
    assert!(close(again.facts.area.unwrap(), m.facts.area.unwrap()));

    m.optimize(Simplify::None);

    assert_eq!(m.triangle_count(), 54);

    // With one filament there is nothing to tell apart.
    let m = project(&parts("1", ["", "", ""], "normal_part"), r##"{"filament_colour": ["#FF0000"]}"##, paint);

    assert_eq!(filaments(&m), [("Filament 1", 36)]);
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

#[test]
fn large_objects_are_simplified_in_blocks() {
    // A closed ring of 800,000 triangles in two colours, placed twice, once mirrored.
    const W: usize = 1000;
    const H: usize = 400;

    let turn = std::f32::consts::TAU;
    let mut text = String::from("<object id=\"1\" pid=\"5\" pindex=\"0\"><mesh><vertices>");

    for (i, j) in (0..W * H).map(|k| (k / H, k % H)) {
        let (u, v) = (i as f32 / W as f32 * turn, j as f32 / H as f32 * turn);
        let c = 40.0 + 12.0 * v.cos();
        text += &format!("<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>", c * u.cos(), c * u.sin(), 12.0 * v.sin());
    }

    text += "</vertices><triangles>";

    for (i, j) in (0..W * H).map(|k| (k / H, k % H)) {
        let at = |i: usize, j: usize| i % W * H + j % H;
        let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));

        for [a, b, c] in [[a, b, c], [a, c, d]] {
            text += &format!("<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\" pid=\"5\" p1=\"{}\"/>", j * 2 / H);
        }
    }

    text += "</triangles></mesh></object>";

    let colours = "<basematerials id=\"5\"><base name=\"r\" displaycolor=\"#FF0000\"/><base name=\"b\" displaycolor=\"#0000FF\"/></basematerials>";
    let root = model("", &(colours.to_owned() + &text), "<item objectid=\"1\"/><item objectid=\"1\" transform=\"-1 0 0 0 1 0 0 0 1 200 0 0\"/>");
    let file = zip(&[("_rels/.rels", RELS), ("3D/3dmodel.model", &root)], Pack::Deflate);

    let mut reader = Reader::new(Format::ThreeMf, Simplify::Auto, None);
    file.chunks(50_000).for_each(|p| reader.push(p).unwrap());

    let mut m = reader.finish().unwrap();

    assert_eq!((m.facts.triangles, m.parts.len()), (4 * W * H, 2));
    assert!(m.triangle_count() < W * H * 4 / 3, "simplified on the way in");

    let mut facts = Reader::facts_only(Format::ThreeMf);
    facts.push(&file).unwrap();

    assert_eq!(facts.finish_facts().unwrap(), m.facts);

    m.optimize(Simplify::Auto);

    assert!(m.triangle_count() <= W * H * 4 / 5 + 2);

    let after = parse(&glb::write(&m, false), Format::Glb, None).unwrap().facts;

    assert!(m.facts.watertight && after.watertight, "no cracks between blocks or colours");
    assert!((after.area.unwrap() / m.facts.area.unwrap() - 1.0).abs() < 0.005);
}
