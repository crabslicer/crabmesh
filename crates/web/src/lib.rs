//! The JavaScript side of [`crabmesh`].

use wasm_bindgen::prelude::*;

use crabmesh::{Format, Model, Reader, RenderOptions, Renderer, Simplify, Turntable, glb};

/// A parsed model that stays in WebAssembly memory, so it can be drawn from many angles.
#[wasm_bindgen(js_name = Model)]
pub struct JsModel {
    renderer: Renderer<'static>,
    look: RenderOptions,
}

impl JsModel {
    fn from(model: Model) -> Self {
        Self { renderer: Renderer::owned(model), look: RenderOptions::default() }
    }
}

fn js(e: crabmesh::Error) -> JsError {
    JsError::new(&e.0)
}

#[wasm_bindgen(js_class = Model)]
impl JsModel {
    /// `name` is a file name or extension. Without `z_up`, the format decides: Z is up in 3MF, and Y in others. The
    /// model is simplified unless `simplify` is false.
    #[wasm_bindgen(constructor)]
    pub fn new(
        bytes: &[u8],
        name: &str,
        mtl: Option<Vec<u8>>,
        z_up: Option<bool>,
        simplify: bool,
    ) -> Result<JsModel, JsError> {
        let mut reader = JsReader::new(name, mtl, simplify)?;
        reader.push(bytes)?;

        reader.finish(z_up)
    }

    #[wasm_bindgen(getter, js_name = sourceTriangles)]
    pub fn source_triangles(&self) -> usize {
        self.renderer.model().facts.triangles
    }

    #[wasm_bindgen(getter)]
    pub fn triangles(&self) -> usize {
        self.renderer.model().triangle_count()
    }

    /// Width, height and depth of the original, in the file's own unit.
    #[wasm_bindgen(getter)]
    pub fn size(&self) -> Vec<f32> {
        self.renderer.model().facts.size.to_vec()
    }

    /// What the lengths are, when the format tells: `mm` for 3MF.
    #[wasm_bindgen(getter)]
    pub fn unit(&self) -> Option<String> {
        self.renderer.model().facts.unit.map(Into::into)
    }

    /// The surface of the original, before simplifying. Undefined for a beam lattice, whose rods overlap.
    #[wasm_bindgen(getter)]
    pub fn area(&self) -> Option<f64> {
        self.renderer.model().facts.area
    }

    /// The volume of the original, or undefined when it isn't watertight or is a beam lattice.
    #[wasm_bindgen(getter)]
    pub fn volume(&self) -> Option<f64> {
        self.renderer.model().facts.volume
    }

    /// Whether the original encloses a volume, with every edge between two faces.
    #[wasm_bindgen(getter)]
    pub fn watertight(&self) -> bool {
        self.renderer.model().facts.watertight
    }

    /// Whether any of it lacks a colour of its own, so that the one in `setLook` makes a difference.
    #[wasm_bindgen(getter, js_name = takesColor)]
    pub fn takes_color(&self) -> bool {
        self.renderer.model().takes_color()
    }

    #[wasm_bindgen(js_name = toGlb)]
    pub fn to_glb(&self, compress: bool) -> Vec<u8> {
        glb::write(self.renderer.model(), compress)
    }

    /// How pictures look from now on; the GLB stays the same. `style` is solid, edges or mesh. `color`, such as
    /// `#e2562c`, is for models without colours of their own. `smooth` shades curved surfaces as curved.
    #[wasm_bindgen(js_name = setLook)]
    pub fn set_look(&mut self, style: &str, color: Option<String>, smooth: bool) -> Result<(), JsError> {
        let mut look = RenderOptions { style: style.parse().map_err(js)?, smooth, ..Default::default() };

        if let Some(color) = color {
            look = look.with_color(&color).map_err(js)?;
        }

        self.look = look;

        Ok(())
    }

    /// `orbit` as in model-viewer, e.g. `30deg 70deg auto`, or front, back, right, left, top, bottom or iso.
    #[wasm_bindgen(js_name = toPng)]
    pub fn to_png(&self, width: u32, height: u32, orbit: &str) -> Result<Vec<u8>, JsError> {
        let options = RenderOptions { width, height, ..self.look.clone() }.with_orbit(orbit).map_err(js)?;

        self.renderer.png(&options).map_err(js)
    }

    /// Several views in one PNG, separated by commas, such as `iso,front,right,top`. The size is that of each.
    #[wasm_bindgen(js_name = toSheet)]
    pub fn to_sheet(&self, width: u32, height: u32, views: &str) -> Result<Vec<u8>, JsError> {
        let options = RenderOptions { width, height, ..self.look.clone() };

        self.renderer.sheet_png(&options, &views.split(',').map(str::trim).collect::<Vec<_>>()).map_err(js)
    }

    /// An animated PNG of one full turn.
    #[wasm_bindgen(js_name = toTurntable)]
    pub fn to_turntable(
        &self,
        width: u32,
        height: u32,
        orbit: &str,
        frames: u32,
        seconds: f32,
    ) -> Result<Vec<u8>, JsError> {
        let options = RenderOptions { width, height, ..self.look.clone() }.with_orbit(orbit).map_err(js)?;

        self.renderer.turntable_png(&options, Turntable { frames, seconds }).map_err(js)
    }

    /// Raw RGBA for a canvas. `samples` per axis: 1 is quick enough to follow a drag, 3 is what `toPng` uses.
    #[wasm_bindgen(js_name = toPixels)]
    pub fn to_pixels(&self, width: u32, height: u32, orbit: &str, samples: u32) -> Result<Vec<u8>, JsError> {
        let options = RenderOptions { width, height, supersample: samples, ..self.look.clone() };

        self.renderer.rgba(&options.with_orbit(orbit).map_err(js)?).map_err(js)
    }
}

/// Reads a file piece by piece, so that a large one never has to be in memory. 3MF and GLB files do have to be, but not
/// all of their triangles.
#[wasm_bindgen(js_name = Reader)]
pub struct JsReader {
    reader: Reader,
    format: Format,
    simplify: Simplify,
}

#[wasm_bindgen(js_class = Reader)]
impl JsReader {
    /// `name` is a file name or extension. `mtl` has the materials of an OBJ. The model is simplified unless `simplify`
    /// is false.
    #[wasm_bindgen(constructor)]
    pub fn new(name: &str, mtl: Option<Vec<u8>>, simplify: bool) -> Result<JsReader, JsError> {
        let format = Format::from_name(name).map_err(js)?;
        let simplify = level(simplify);

        Ok(Self { reader: Reader::new(format, simplify, mtl.as_deref()), format, simplify })
    }

    /// The images that the MTL of an OBJ names, as it writes them.
    #[wasm_bindgen(getter)]
    pub fn images(&self) -> Vec<String> {
        self.reader.images()
    }

    /// Gives it one of those, at any time before `finish`. The name of the file is enough. Returns whether it was
    /// wanted, and is a PNG or JPEG.
    #[wasm_bindgen(js_name = addImage)]
    pub fn add_image(&mut self, name: &str, bytes: Vec<u8>) -> bool {
        self.reader.add_image(name, bytes)
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<(), JsError> {
        self.reader.push(bytes).map_err(js)
    }

    /// Without `z_up`, the format decides: Z is up in 3MF, and Y in others.
    pub fn finish(self, z_up: Option<bool>) -> Result<JsModel, JsError> {
        let mut model = self.reader.finish().map_err(js)?;

        if z_up.unwrap_or(self.format.is_z_up()) {
            model.z_up_to_y_up();
        }

        model.optimize(self.simplify);

        Ok(JsModel::from(model))
    }
}

fn level(simplify: bool) -> Simplify {
    if simplify { Simplify::Auto } else { Simplify::None }
}
