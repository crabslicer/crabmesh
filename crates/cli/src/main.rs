use std::io::{Read, Write};
use std::process::ExitCode;

use crabmesh::{Format, Model, RenderOptions, Simplify, glb, parse, render_png, stl};

const HELP: &str = "\
Convert STL/OBJ to GLB and render thumbnails.

  crabmesh convert <in.stl|in.obj> <out.glb> [options]
  crabmesh thumbnail <in.stl|in.obj|in.glb> <out.png> [options]

Use - for stdin or stdout; stdin also needs --format.

  --format stl|obj|glb   input format, when the name doesn't say
  --mtl <file>           materials for an OBJ
  --up y|z               which axis points up in the input (default y: leave it as it is)
  --thumbnail <out.png>  convert: also render a picture
  --simplify auto|none|<ratio>   convert: how many triangles to keep (default auto)
  --plain                convert: no meshopt compression, for readers that lack it
  --size <W>x<H>         picture size (default 800x600)
  --orbit <orbit>        camera, as in model-viewer (default '0deg 75deg auto')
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
    let (mut z_up, mut simplify, mut compress) = (false, Simplify::Auto, true);
    let mut render = RenderOptions::default();

    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| Failure::Input(format!("{arg} needs a value")));
        match arg.as_str() {
            "--format" => format = Some(Format::from_name(&value()?)?),
            "--mtl" => mtl = Some(read(&value()?)?),
            "--thumbnail" => picture = Some(value()?),
            "--plain" => compress = false,
            "--style" => render.style = value()?.parse()?,
            "--color" => render = render.with_color(&value()?)?,
            "--smooth" => render.smooth = true,
            "--no-shadow" => render.shadow = false,
            "--orbit" => render = render.with_orbit(&value()?)?,
            "--up" => {
                z_up = match value()?.as_str() {
                    "y" => false,
                    "z" => true,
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
    let [command, input, output] = &files[..] else {
        return Err(bad("expected a command, an input and an output; see --help".into()));
    };

    let load = || -> Result<Model, Failure> {
        let format = format.map_or_else(|| Format::from_name(input), Ok)?;
        let mut model = if format == Format::Stl {
            read_stl(input, if command == "convert" { simplify } else { Simplify::None })?
        } else {
            parse(&read(input)?, format, mtl.as_deref())?
        };
        if z_up {
            model.z_up_to_y_up();
        }
        Ok(model)
    };
    match command.as_str() {
        "convert" => {
            let mut model = load()?;
            let before = model.source_triangles;
            model.optimize(simplify);
            let file = glb::write(&model, compress);
            write(output, &file)?;
            if let Some(path) = picture {
                write(&path, &render_png(&model, &render)?)?;
            }
            eprintln!("{before} -> {} triangles, {} bytes", model.triangle_count(), file.len());
        }
        "thumbnail" => write(output, &render_png(&load()?, &render)?)?,
        other => return Err(bad(format!("unknown command '{other}'; see --help"))),
    }
    Ok(())
}

fn read_stl(path: &str, simplify: Simplify) -> Result<Model, Failure> {
    let failed = |e| Failure::Io(format!("could not read {path}: {e}"));
    let mut file: Box<dyn Read> =
        if path == "-" { Box::new(std::io::stdin()) } else { Box::new(std::fs::File::open(path).map_err(failed)?) };
    let mut reader = stl::Reader::new(simplify);
    let mut buffer = vec![0; 1 << 16];
    loop {
        match file.read(&mut buffer).map_err(failed)? {
            0 => break,
            n => reader.push(&buffer[..n])?,
        }
    }
    let mut model = reader.finish()?;
    model.center();
    Ok(model)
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
