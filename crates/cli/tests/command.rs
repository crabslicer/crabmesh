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
