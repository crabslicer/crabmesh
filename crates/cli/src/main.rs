use std::io::{Read, Write};
use std::path::{Component, Path};
use std::process::ExitCode;

use crabmesh::{Format, Facts, Model, Reader, RenderOptions, Renderer, Simplify, Turntable, glb, render_png};

const HELP: &str = "\
Convert STL/OBJ/3MF to GLB and render thumbnails.

  crabmesh convert <in.stl|in.obj|in.3mf> <out.glb> [options]
  crabmesh thumbnail <in.stl|in.obj|in.3mf|in.glb> <out.png> [options]
  crabmesh turntable <in.stl|in.obj|in.3mf|in.glb> <out.png> [options]
  crabmesh info <in.stl|in.obj|in.3mf|in.glb> [--json]

Use - for stdin or stdout; stdin also needs --format.

  --format stl|obj|3mf|glb   input format, when the name doesn't say
  --mtl <file>           materials for an OBJ, and its images from the same folder or below
  --up y|z               which axis points up in the input (default z for 3MF, otherwise y: leave it
                         as it is)
  --thumbnail <out.png>  convert: also render a picture
  --simplify auto|none|<ratio>   convert: how many triangles to keep (default auto)
  --plain                convert: no meshopt compression, for readers that lack it
  --size <W>x<H>         picture size (default 800x600)
  --orbit <orbit>        camera, as in model-viewer (default '0deg 75deg auto'), or one of
                         front, back, right, left, top, bottom, iso
  --views <a,b,...>      thumbnail: several of these in one picture, each of --size
  --frames <n>           turntable: pictures in one turn (default 48)
  --seconds <s>          turntable: time for one turn (default 4)
  --json                 info: for other programs
  --style solid|edges|mesh   edges outlines corners, mesh every triangle (default solid)
  --color <#rrggbb>      colour for models that have none, such as STL
  --smooth               shade curved surfaces as curved
  --no-shadow            leave out the floor shadow

Exit codes: 0 done, 1 could not read or write a file, 2 bad input or usage.";

enum Failure {
    Io(String),
    Input(String),
}

impl From<crabmesh::Error> for Failure {
    fn from(e: crabmesh::Error) -> Self {
        Self::Input(e.0)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }

    let (message, code) = match run(args) {
        Ok(()) => return ExitCode::SUCCESS,
        Err(Failure::Io(m)) => (m, 1),
        Err(Failure::Input(m)) => (m, 2),
    };

    eprintln!("crabmesh: {message}");

    ExitCode::from(code)
}

fn run(args: Vec<String>) -> Result<(), Failure> {
    let bad = |m: String| Failure::Input(m);
    let mut files = Vec::new();
    let (mut format, mut mtl, mut picture) = (None, None, None);
    let (mut z_up, mut simplify, mut compress) = (None, Simplify::Auto, true);
    let mut render = RenderOptions::default();
    let (mut views, mut turn, mut as_json) = (None, Turntable::default(), false);

    let mut args = args.into_iter();

    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| Failure::Input(format!("{arg} needs a value")));

        match arg.as_str() {
            "--format" => format = Some(Format::from_name(&value()?)?),
            "--mtl" => {
                let path = value()?;
                mtl = Some((read(&path)?, path));
            }

            "--thumbnail" => picture = Some(value()?),
            "--plain" => compress = false,
            "--views" => views = Some(value()?),
            "--frames" => turn.frames = number(&arg, &value()?)?,
            "--seconds" => turn.seconds = number(&arg, &value()?)?,
            "--json" => as_json = true,
            "--style" => render.style = value()?.parse()?,
            "--color" => render = render.with_color(&value()?)?,
            "--smooth" => render.smooth = true,
            "--no-shadow" => render.shadow = false,
            "--orbit" => render = render.with_orbit(&value()?)?,
            "--up" => {
                z_up = match value()?.as_str() {
                    "y" => Some(false),
                    "z" => Some(true),
                    other => return Err(bad(format!("--up must be y or z, not '{other}'"))),
                }
            }

            "--size" => {
                let size = value()?;
                let parsed = size.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));

                (render.width, render.height) =
                    parsed.ok_or_else(|| bad(format!("--size must look like 800x600, not '{size}'")))?;
            }

            "--simplify" => {
                simplify = match value()?.as_str() {
                    "auto" => Simplify::Auto,
                    "none" => Simplify::None,
                    ratio => match ratio.parse::<f32>() {
                        Ok(ratio) if ratio > 0.0 && ratio <= 1.0 => Simplify::To { ratio, error: 0.05 },
                        _ => return Err(bad(format!("--simplify must be auto, none or 0 to 1, not '{ratio}'"))),
                    },
                }
            }

            flag if flag.starts_with("--") => return Err(bad(format!("unknown option {flag}"))),
            _ => files.push(arg),
        }
    }

    let (command, input, output) = match &files[..] {
        [command, input] if command == "info" => (command, input, ""),
        [command, input, output] if command != "info" => (command, input, output.as_str()),
        _ => return Err(bad("expected a command, an input and an output; see --help".into())),
    };

    // Only known once the command is, or a wrong command would complain about the file's name.
    let kind = || -> Result<(Format, bool), Failure> {
        let format = format.map_or_else(|| Format::from_name(input), Ok)?;

        Ok((format, z_up.unwrap_or(format.is_z_up())))
    };

    let load = || -> Result<Model, Failure> {
        let (format, z_up) = kind()?;
        let simplify = if command == "convert" { simplify } else { Simplify::None };
        let mut reader = Reader::new(format, simplify, mtl.as_ref().map(|(bytes, _)| &bytes[..]));

        if let Some((_, path)) = &mtl {
            add_images(&mut reader, Path::new(path));
        }

        let mut model = feed(input, reader)?.finish()?;

        if z_up {
            model.z_up_to_y_up();
        }

        Ok(model)
    };

    match command.as_str() {
        "convert" => {
            let mut model = load()?;
            let before = model.facts.triangles;
            model.optimize(simplify);

            let file = glb::write(&model, compress);
            write(output, &file)?;

            if let Some(path) = picture {
                write(&path, &render_png(&model, &render)?)?;
            }

            eprintln!("{before} -> {} triangles, {} bytes", model.triangle_count(), file.len());
        }

        "thumbnail" => {
            let model = load()?;
            let renderer = Renderer::new(&model);

            let picture = match &views {
                Some(views) => renderer.sheet_png(&render, &views.split(',').map(str::trim).collect::<Vec<_>>()),
                None => renderer.png(&render),
            };

            write(output, &picture?)?;
        }

        "turntable" => write(output, &Renderer::new(&load()?).turntable_png(&render, turn)?)?,
        "info" => {
            let (format, z_up) = kind()?;
            let mut facts = feed(input, Reader::facts_only(format))?.finish_facts()?;

            if z_up {
                facts.size.swap(1, 2);
            }

            write("-", describe(&facts, as_json).as_bytes())?;
        }

        other => return Err(bad(format!("unknown command '{other}'; see --help"))),
    }

    Ok(())
}

fn number<T: std::str::FromStr>(option: &str, text: &str) -> Result<T, Failure> {
    text.parse().map_err(|_| Failure::Input(format!("{option} must be a number, not '{text}'")))
}

fn describe(facts: &Facts, as_json: bool) -> String {
    let Facts { triangles, size: [x, y, z], area, volume, watertight, unit } = *facts;

    if as_json {
        let area = area.map_or("null".into(), |a| a.to_string());
        let volume = volume.map_or("null".into(), |v| v.to_string());
        let unit = unit.map_or("null".into(), |u| format!("\"{u}\""));

        return format!(
            "{{\"triangles\":{triangles},\"size\":[{x},{y},{z}],\"area\":{area},\"volume\":{volume},\"watertight\":{watertight},\"unit\":{unit}}}\n"
        );
    }

    let power = |p: &str| unit.map_or(String::new(), |u| format!(" {u}{p}"));
    let (length, square) = (power(""), power("²"));
    let why = if area.is_none() { "the rods of its lattice overlap" } else { "it is not watertight" };
    let volume = volume.map_or(format!("unknown, since {why}"), |v| format!("{v:.2}{}", power("³")));
    let area = area.map_or(format!("unknown, since {why}"), |a| format!("{a:.2}{square}"));
    let watertight = if watertight { "yes" } else { "no" };

    format!(
        "Triangles   {triangles}\nSize        {x:.2} x {y:.2} x {z:.2}{length}\nArea        {area}\nVolume      {volume}\nWatertight  {watertight}\n"
    )
}

fn feed(path: &str, mut reader: Reader) -> Result<Reader, Failure> {
    let failed = |e| Failure::Io(format!("could not read {path}: {e}"));

    let mut file: Box<dyn Read> =
        if path == "-" { Box::new(std::io::stdin()) } else { Box::new(std::fs::File::open(path).map_err(failed)?) };

    let mut buffer = vec![0; 1 << 16];

    loop {
        match file.read(&mut buffer).map_err(failed)? {
            0 => break,
            n => reader.push(&buffer[..n])?,
        }
    }

    Ok(reader)
}

/// The MTL may come from a stranger, so it can't name files elsewhere. Those are looked for next to it instead, since
/// many programs write where the image was on the computer that it was made on.
fn add_images(reader: &mut Reader, mtl: &Path) {
    let folder = mtl.parent().unwrap_or(Path::new(""));

    for name in reader.images() {
        let path = name.replace('\\', "/");
        let inside = Path::new(&path).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        let file = path.rsplit('/').next().unwrap_or("");
        let places = [inside.then_some(path.as_str()), Some(file).filter(|f| !matches!(*f, "" | "." | ".."))];
        let found = places.into_iter().flatten().find_map(|place| std::fs::read(folder.join(place)).ok());

        match found {
            None => eprintln!("crabmesh: left out the image '{name}', which is not next to the MTL"),
            Some(data) => {
                if !reader.add_image(&name, data) {
                    eprintln!("crabmesh: left out the image '{name}', which is not a PNG or JPEG");
                }
            }
        }
    }
}

fn read(path: &str) -> Result<Vec<u8>, Failure> {
    if path == "-" {
        let mut bytes = Vec::new();

        std::io::stdin().read_to_end(&mut bytes).map(|_| bytes)
    } else {
        std::fs::read(path)
    }
    .map_err(|e| Failure::Io(format!("could not read {path}: {e}")))
}

fn write(path: &str, bytes: &[u8]) -> Result<(), Failure> {
    if path == "-" { std::io::stdout().write_all(bytes) } else { std::fs::write(path, bytes) }
        .map_err(|e| Failure::Io(format!("could not write {path}: {e}")))
}
