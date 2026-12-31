//! The JavaScript side of [`crabmesh`].

use wasm_bindgen::prelude::*;

use crabmesh::{Format, Model, RenderOptions, Renderer, Simplify, glb, parse, stl};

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
    /// `name` is a file name or extension. The model is simplified unless `simplify` is false.
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8], name: &str, mtl: Option<Vec<u8>>, z_up: bool, simplify: bool) -> Result<JsModel, JsError> {
        let mut model = parse(bytes, Format::from_name(name).map_err(js)?, mtl.as_deref()).map_err(js)?;
        if z_up {
            model.z_up_to_y_up();
        }
        model.optimize(level(simplify));
        Ok(Self::from(model))
    }

    #[wasm_bindgen(getter, js_name = sourceTriangles)]
    pub fn source_triangles(&self) -> usize {
        self.renderer.model().source_triangles
    }

    #[wasm_bindgen(getter)]
    pub fn triangles(&self) -> usize {
        self.renderer.model().triangle_count()
    }

    /// Width, height and depth, in the file's own unit.
    #[wasm_bindgen(getter)]
    pub fn size(&self) -> Vec<f32> {
        let (min, max) = self.renderer.model().bounds();
        (0..3).map(|i| max[i] - min[i]).collect()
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

    /// `orbit` as in model-viewer, e.g. `30deg 70deg auto`.
    #[wasm_bindgen(js_name = toPng)]
    pub fn to_png(&self, width: u32, height: u32, orbit: &str) -> Result<Vec<u8>, JsError> {
        let options = RenderOptions { width, height, ..self.look.clone() }.with_orbit(orbit).map_err(js)?;
        self.renderer.png(&options).map_err(js)
    }

    /// Raw RGBA for a canvas. `samples` per axis: 1 is quick enough to follow a drag, 3 is what `toPng` uses.
    #[wasm_bindgen(js_name = toPixels)]
    pub fn to_pixels(&self, width: u32, height: u32, orbit: &str, samples: u32) -> Result<Vec<u8>, JsError> {
        let options = RenderOptions { width, height, supersample: samples, ..self.look.clone() };
        self.renderer.rgba(&options.with_orbit(orbit).map_err(js)?).map_err(js)
    }
}

/// Reads an STL piece by piece, so a large file never has to be in memory.
#[wasm_bindgen]
pub struct StlReader {
    reader: stl::Reader,
    simplify: Simplify,
}

#[wasm_bindgen]
impl StlReader {
    #[wasm_bindgen(constructor)]
    pub fn new(simplify: bool) -> Self {
        Self { reader: stl::Reader::new(level(simplify)), simplify: level(simplify) }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<(), JsError> {
        self.reader.push(bytes).map_err(js)
    }

    pub fn finish(self, z_up: bool) -> Result<JsModel, JsError> {
        let mut model = self.reader.finish().map_err(js)?;
        model.center();
        if z_up {
            model.z_up_to_y_up();
        }
        model.optimize(self.simplify);
        Ok(JsModel::from(model))
    }
}

fn level(simplify: bool) -> Simplify {
    if simplify { Simplify::Auto } else { Simplify::None }
}
