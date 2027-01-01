//! Runs the real command.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const TRIANGLE: &str = "solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\n\
                        endloop\nendfacet\nendsolid t\n";

/// A folder of its own for each test, removed afterwards.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("crabmesh-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();

        Self(path)
    }

    fn file(&self, name: &str, content: &str) -> String {
        std::fs::write(self.0.join(name), content).unwrap();

        self.path(name)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn crabmesh(args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_crabmesh"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    // The command may well stop before it reads anything.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());

    child.wait_with_output().unwrap()
}

fn assert_fails(args: &[&str], code: i32, message: &str) {
    let out = crabmesh(args, "");
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert_eq!(out.status.code(), Some(code), "{args:?}: {stderr}");
    assert!(stderr.contains(message), "{args:?}: {stderr}");
}

#[test]
fn converts_and_takes_a_picture() {
    let f = Folder::new("convert");
    let (glb, png, again) = (f.path("t.glb"), f.path("t.png"), f.path("again.png"));
    let out = crabmesh(&["convert", &f.file("t.STL", TRIANGLE), &glb, "--thumbnail", &png], "");

    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(std::fs::read(&glb).unwrap().starts_with(b"glTF"));

    // Its own GLB gives the same kind of picture, at the size asked for.
    let out = crabmesh(&["thumbnail", &glb, &again, "--size", "40x30", "--orbit", "10deg 80deg auto"], "");

    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    let size = |path| std::fs::read(path).unwrap()[16..24].to_vec();

    assert_eq!(size(&png), [0, 0, 3, 32, 0, 0, 2, 88]);
    assert_eq!(size(&again), [0, 0, 0, 40, 0, 0, 0, 30]);
}

#[test]
fn styles_change_the_picture() {
    let picture = |look: &[&str]| {
        let mut args = vec!["thumbnail", "-", "-", "--format", "stl", "--size", "80x60"];
        args.extend(look);

        let out = crabmesh(&args, TRIANGLE);

        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

        out.stdout
    };

    let plain = picture(&[]);

    assert!(plain == picture(&["--style", "solid"]));
    assert!(plain != picture(&["--style", "edges"]));
    assert!(plain != picture(&["--color", "#e2562c", "--smooth"]));
}

#[test]
fn tells_facts_for_people_and_programs() {
    let f = Folder::new("info");
    let stl = f.file("t.stl", TRIANGLE);

    let text = |args: &[&str]| {
        let out = crabmesh(args, TRIANGLE);

        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

        String::from_utf8(out.stdout).unwrap()
    };

    assert!(text(&["info", &stl]).contains("Watertight  no"));

    let json = r#"{"triangles":1,"size":[1,1,0],"area":0.5,"volume":null,"watertight":false,"unit":null}"#;

    assert_eq!(text(&["info", &stl, "--json"]).trim(), json);
    assert_eq!(text(&["info", "-", "--json", "--format", "stl"]).trim(), json);
    assert!(text(&["info", &stl, "--json", "--up", "z"]).contains("[1,0,1]"));
    assert_fails(&["info"], 2, "expected a command");
    assert_fails(&["info", &stl, "extra"], 2, "expected a command");
}

/// A plate of 4 x 3 x 0 that lies flat, in a stored ZIP without checks beyond the sum.
fn flat_3mf() -> Vec<u8> {
    let model = r#"<model unit="centimeter"><resources><object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="4" y="0" z="0"/><vertex x="0" y="3" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#;

    let sum = !model.bytes().fold(!0u32, |crc, b| {
        (0..8).fold(crc ^ b as u32, |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 })
    });

    let name = "3D/3dmodel.model";
    let mut common = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    common.extend([sum, model.len() as u32, model.len() as u32, name.len() as u32].map(u32::to_le_bytes).as_flattened());

    let mut out = [b"PK\x03\x04", &common[..], name.as_bytes(), model.as_bytes()].concat();
    let start = out.len() as u32;
    out.extend([b"PK\x01\x02\x14\0", &common[..], &[0; 14], name.as_bytes()].concat());

    let size = out.len() as u32 - start;
    out.extend([b"PK\x05\x06\0\0\0\0\x01\0\x01\0", &size.to_le_bytes()[..], &start.to_le_bytes(), &[0; 2]].concat());

    out
}

#[test]
fn reads_3mf_with_its_unit_and_its_own_way_up() {
    let f = Folder::new("3mf");
    let path = f.path("plate.3mf");
    std::fs::write(&path, flat_3mf()).unwrap();

    let info = |args: &[&str]| String::from_utf8(crabmesh(args, "").stdout).unwrap();

    assert!(info(&["info", &path]).contains("Size        40.00 x 0.00 x 30.00 mm\nArea        600.00 mm²"));
    assert!(info(&["info", &path, "--json"]).contains(r#""size":[40,0,30]"#));
    assert!(info(&["info", &path, "--json"]).contains(r#""unit":"mm""#));
    assert!(info(&["info", &path, "--json", "--up", "y"]).contains(r#""size":[40,30,0]"#));

    let glb = f.path("plate.glb");

    assert!(crabmesh(&["convert", &path, &glb], "").status.success());
    assert!(info(&["info", &glb]).contains("Size        40.00 x 0.00 x 30.00\n"), "{}", info(&["info", &glb]));
}

#[test]
fn draws_sheets_and_turntables() {
    let f = Folder::new("sheet");
    let (stl, out) = (f.file("t.stl", TRIANGLE), f.path("out.png"));

    let width = |args: &[&str]| {
        let result = crabmesh(args, "");

        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));

        let png = std::fs::read(&out).unwrap();

        (u32::from_be_bytes(png[16..20].try_into().unwrap()), png.windows(4).any(|w| w == b"acTL"))
    };

    assert_eq!(width(&["thumbnail", &stl, &out, "--size", "40x30", "--views", "iso, front,top"]), (120, false));
    assert_eq!(width(&["turntable", &stl, &out, "--size", "40x30", "--frames", "3"]), (40, true));
    assert_fails(&["thumbnail", &stl, &out, "--views", "front,sideways"], 2, "camera orbit");
    assert_fails(&["turntable", &stl, &out, "--frames", "many"], 2, "--frames must be a number");
    assert_fails(&["turntable", &stl, &out, "--frames", "1"], 2, "2 to 360 frames");
}

#[test]
fn works_in_a_pipe() {
    let out = crabmesh(&["convert", "-", "-", "--format", "stl"], TRIANGLE);

    assert!(out.status.success());
    assert!(out.stdout.starts_with(b"glTF"), "only the file goes to stdout");
}

#[test]
fn reads_obj_materials() {
    let f = Folder::new("mtl");
    let obj = f.file("t.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl red\nf 1 2 3\n");
    let mtl = f.file("t.mtl", "newmtl red\nKd 1 0 0\n");
    let out = crabmesh(&["convert", &obj, "-", "--mtl", &mtl, "--plain"], "");
    let text = String::from_utf8_lossy(&out.stdout);

    assert!(text.contains(r#""name":"red""#));
    assert!(!text.contains("EXT_meshopt_compression"), "--plain leaves out compression");
}

#[test]
fn bad_input_and_usage_exit_with_2() {
    let f = Folder::new("bad");
    let good = f.file("good.stl", TRIANGLE);
    let junk = f.file("junk.stl", "junk");

    assert_fails(&["convert", &junk, "-"], 2, "not an STL");
    assert_fails(&["convert", &f.file("x.step", ""), "-"], 2, "unsupported format 'step'");
    assert_fails(&["convert", &good], 2, "expected a command");
    assert_fails(&["explode", &good, "-"], 2, "unknown command");
    assert_fails(&["convert", &good, "-", "--fast"], 2, "unknown option");
    assert_fails(&["convert", &good, "-", "--up", "x"], 2, "--up must be");
    assert_fails(&["convert", &good, "-", "--simplify", "2"], 2, "--simplify must be");
    assert_fails(&["thumbnail", &good, "-", "--size", "big"], 2, "--size must look like");
    assert_fails(&["thumbnail", &good, "-", "--size", "99999x1"], 2, "image size");
    assert_fails(&["thumbnail", &good, "-", "--style", "fancy"], 2, "unknown style");
    assert_fails(&["thumbnail", &good, "-", "--color", "red"], 2, "unreadable colour");
    assert_fails(&["thumbnail", &good, "-", "--orbit"], 2, "needs a value");
}

#[test]
fn files_that_cannot_be_opened_exit_with_1() {
    let f = Folder::new("missing");

    assert_fails(&["convert", &f.path("nothing.stl"), "-"], 1, "could not read");
    assert_fails(&["convert", &f.path("nothing.obj"), "-"], 1, "could not read");

    let good = f.file("good.stl", TRIANGLE);

    assert_fails(&["convert", &good, &f.path("no/such/folder.glb")], 1, "could not write");
}

#[test]
fn help_is_not_an_error() {
    for args in [&[][..], &["--help"], &["convert", "-h"]] {
        let out = crabmesh(args, "");

        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("crabmesh convert"));
    }
}

#[test]
fn images_come_from_the_folder_of_the_mtl_only() {
    let folder = Folder::new("images");
    let jpeg = include_bytes!("../../crabmesh/tests/four.jpg");
    std::fs::create_dir_all(folder.0.join("inner")).unwrap();
    std::fs::write(folder.0.join("secret.jpg"), jpeg).unwrap();
    std::fs::write(folder.0.join("inner/ok.jpg"), jpeg).unwrap();

    let obj = folder.file("a.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nusemtl a\nf 1/1 2/2 3/3\n");

    let size = |image: &str| {
        let mtl = folder.file("inner/a.mtl", &format!("newmtl a\nmap_Kd {image}\n"));
        let out = crabmesh(&["convert", &obj, &folder.path("a.glb"), "--mtl", &mtl], "");

        assert!(out.status.success());

        let warned = String::from_utf8_lossy(&out.stderr).contains("left out the image");
        let glb = std::fs::read(folder.path("a.glb")).unwrap();

        (glb.windows(jpeg.len()).any(|w| w == jpeg), warned)
    };

    assert_eq!(size("ok.jpg"), (true, false));
    assert_eq!(size("C:\\work\\ok.jpg"), (true, false));
    assert_eq!(size("../secret.jpg"), (false, true));
    assert_eq!(size(&folder.path("secret.jpg")), (false, true));
}
