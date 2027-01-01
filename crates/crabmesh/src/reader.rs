use crate::{Facts, Format, Model, Result, Simplify, blocks::Blocks, glb, obj, ready, stl, threemf::Project};

/// Reads a file of any format in pieces of any size, and simplifies it on the way. The triangles of a large file are
/// never in memory all at once.
///
/// ```
/// use crabmesh::{Format, Reader, Simplify};
///
/// let mut reader = Reader::new(Format::Obj, Simplify::Auto, None);
/// for piece in ["v 0 0 0\nv 1 0", " 0\nv 0 1 0\nf 1 2 3\n"] {
///     reader.push(piece.as_bytes())?;
/// }
/// let mut model = reader.finish()?;
/// model.optimize(Simplify::Auto);
/// # assert_eq!(model.triangle_count(), 1);
/// # Ok::<(), crabmesh::Error>(())
/// ```
pub struct Reader(Kind);

enum Kind {
    Stl(stl::Reader),
    Obj(Box<obj::Reader>),

    /// Formats with their table of contents at the end, or one that is needed all along.
    Whole { bytes: Vec<u8>, format: Format, blocks: Blocks },
}

impl Reader {
    /// `simplify` must be what is later passed to [`Model::optimize`], which finishes the job. `mtl` is only used for
    /// OBJ.
    pub fn new(format: Format, simplify: Simplify, mtl: Option<&[u8]>) -> Self {
        Self(match format {
            Format::Stl => Kind::Stl(stl::Reader::new(simplify)),
            Format::Obj => Kind::Obj(Box::new(obj::Reader::new(simplify, mtl))),
            _ => Kind::Whole { bytes: Vec::new(), format, blocks: Blocks::new(simplify) },
        })
    }

    /// Reads the facts and keeps no triangles, which takes the least memory. End with
    /// [`finish_facts`](Self::finish_facts).
    pub fn facts_only(format: Format) -> Self {
        Self(match format {
            Format::Stl => Kind::Stl(stl::Reader::facts_only()),
            Format::Obj => Kind::Obj(Box::new(obj::Reader::facts_only())),
            _ => Kind::Whole { bytes: Vec::new(), format, blocks: Blocks::only_measure() },
        })
    }

    /// The images that the MTL of an OBJ names, as it writes them. Their files are for you to find: a name may lead
    /// anywhere on the computer, so think twice before opening it as it is.
    pub fn images(&self) -> Vec<String> {
        if let Kind::Obj(reader) = &self.0 { reader.images() } else { Vec::new() }
    }

    /// Gives it one of those, at any time before `finish`. The name of the file is enough. Returns whether it was
    /// wanted, and is a PNG or JPEG; without it, the model gets the material's plain colour.
    pub fn add_image(&mut self, name: &str, data: Vec<u8>) -> bool {
        if let Kind::Obj(reader) = &mut self.0 { reader.add_image(name, data) } else { false }
    }

    pub fn push(&mut self, piece: &[u8]) -> Result<()> {
        match &mut self.0 {
            Kind::Stl(reader) => reader.push(piece)?,
            Kind::Obj(reader) => reader.push(piece)?,
            Kind::Whole { bytes, .. } => bytes.extend_from_slice(piece),
        }

        Ok(())
    }

    /// The model, centred on the origin.
    pub fn finish(self) -> Result<Model> {
        ready(match self.0 {
            Kind::Stl(reader) => reader.finish()?,
            Kind::Obj(reader) => reader.finish()?,
            Kind::Whole { bytes, format: Format::ThreeMf, blocks } => project(bytes)?.build(blocks)?,
            Kind::Whole { bytes, .. } => glb::read(&bytes)?,
        })
    }

    pub fn finish_facts(self) -> Result<Facts> {
        let facts = match self.0 {
            Kind::Stl(reader) => reader.finish_facts()?,
            Kind::Obj(reader) => reader.finish_facts()?,
            Kind::Whole { bytes, format: Format::ThreeMf, blocks } => project(bytes)?.build(blocks)?.facts,
            Kind::Whole { bytes, .. } => glb::read(&bytes)?.facts,
        };

        if facts.triangles == 0 { crate::err("the file contains no triangles") } else { Ok(facts) }
    }
}

/// Lets go of the file before the model is built.
fn project(bytes: Vec<u8>) -> Result<Project> {
    Project::read(&bytes)
}
