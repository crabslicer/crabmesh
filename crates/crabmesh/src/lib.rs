//! Converts STL, OBJ and 3MF to GLB, and renders PNG thumbnails.
//!
//! Everything is plain CPU Rust that touches no files or network, so it builds as native code, for WASI and
//! for the browser alike.
//!
//! ```
//! use crabmesh::{Format, RenderOptions, Simplify, glb, parse, render_png};
//!
//! let obj = b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
//!
//! let mut model = parse(obj, Format::Obj, None)?;
//! model.optimize(Simplify::Auto);
//!
//! let file = glb::write(&model, true);
//! let picture = render_png(&model, &RenderOptions::default())?;
//! # assert!(file.starts_with(b"glTF") && picture.starts_with(b"\x89PNG"));
//! # Ok::<(), crabmesh::Error>(())
//! ```
//!
//! For large files use [`Reader`], which simplifies while it reads and so needs far less memory.

mod blocks;
mod facts;
pub mod glb;
mod lattice;
mod meshopt;
pub mod model;
pub mod obj;
pub mod optimize;
mod paint;
mod polygon;
mod reader;
pub mod render;
mod solid;
pub mod stl;
mod surface;
mod texture;
pub mod threemf;
mod zip;

pub use facts::Facts;
pub use model::{Material, Model, Part};
pub use optimize::Simplify;
pub use reader::Reader;
pub use texture::{Texture, Wrap};
pub use render::{RenderOptions, Renderer, Style, Turntable, render_png};

/// The input can't be converted. Every variant is permanent: the same bytes fail the same way again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn err<T>(message: impl Into<String>) -> Result<T> {
    Err(Error(message.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Stl,
    Obj,
    ThreeMf,
    Glb,
}

impl Format {
    /// From a file name or a bare extension.
    pub fn from_name(name: &str) -> Result<Self> {
        match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
            "stl" => Ok(Self::Stl),
            "obj" => Ok(Self::Obj),
            "3mf" => Ok(Self::ThreeMf),
            "glb" => Ok(Self::Glb),
            other => err(format!("unsupported format '{other}': expected stl, obj, 3mf or glb")),
        }
    }

    /// Whether Z points up, as far as the format tells. STL and OBJ don't, so for them this is a mere default.
    pub fn is_z_up(self) -> bool {
        self == Self::ThreeMf
    }
}

/// Parse a file into a model centred on the origin. `mtl` is only used for OBJ.
pub fn parse(bytes: &[u8], format: Format, mtl: Option<&[u8]>) -> Result<Model> {
    let model = match format {
        Format::Stl => stl::parse(bytes)?,
        Format::Obj => obj::parse(bytes, mtl)?,
        Format::ThreeMf => threemf::parse(bytes)?,
        Format::Glb => glb::read(bytes)?,
    };

    ready(model)
}

fn ready(mut model: Model) -> Result<Model> {
    model.parts.retain(|p| !p.indices.is_empty());

    if model.parts.is_empty() {
        return err("the file contains no triangles");
    }

    model.center();

    Ok(model)
}
