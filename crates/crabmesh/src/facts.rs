use crate::model::Model;

/// What the file itself holds, measured before anything is simplified. Lengths are in the file's own unit,
/// which is millimetres for most STL files, though the format doesn't say.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Facts {
    pub triangles: usize,

    /// Width, height and depth.
    pub size: [f32; 3],

    /// Unknown for a beam lattice, whose rods run into each other.
    pub area: Option<f64>,

    /// Only a watertight model has one, and not a beam lattice.
    pub volume: Option<f64>,

    /// Every edge has a face on each side, and they agree on which way is out.
    pub watertight: bool,

    /// Set when the format tells what the lengths are: `mm` for 3MF.
    pub unit: Option<&'static str>,
}

impl Facts {
    pub(crate) fn of(model: &Model) -> Self {
        let mut measure = Measure::default();

        for part in &model.parts {
            for t in part.indices.as_chunks::<3>().0 {
                measure.triangle(t.map(|i| part.positions[i as usize]));
            }
        }

        measure.finish()
    }
}

/// Measures triangles one at a time, in constant memory.
pub(crate) struct Measure {
    triangles: usize,
    min: [f32; 3],
    max: [f32; 3],
    area: f64,

    /// Six times the volume of the current body, with its sign.
    volume: f64,

    /// The same for those before it, without signs.
    bodies: f64,

    /// Volumes are measured from the first point: far from the model, precision would suffer.
    origin: Option<[f64; 3]>,

    /// Each edge adds a number for its direction and takes away the one for the opposite direction. A closed
    /// surface walks every edge both ways, so all of it cancels out; anything else leaves a remainder, but for
    /// a chance of about one in 2^64. That saves remembering every edge.
    unmatched: u64,

    /// Set when parts are known to run into each other, so that they can't be added up.
    pub overlaps: bool,
}

impl Default for Measure {
    fn default() -> Self {
        Self {
            triangles: 0,
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
            area: 0.0,
            volume: 0.0,
            bodies: 0.0,
            origin: None,
            unmatched: 0,
            overlaps: false,
        }
    }
}

impl Measure {
    pub fn triangle(&mut self, corners: [[f32; 3]; 3]) {
        let origin = *self.origin.get_or_insert(corners[0].map(f64::from));
        self.triangles += 1;

        for p in &corners {
            for i in 0..3 {
                self.min[i] = self.min[i].min(p[i]);
                self.max[i] = self.max[i].max(p[i]);
            }
        }

        let [a, b, c] = corners.map(|p| std::array::from_fn::<f64, 3, _>(|i| p[i] as f64 - origin[i]));
        let sides = [b, c].map(|p| std::array::from_fn::<f64, 3, _>(|i| p[i] - a[i]));

        let normal: [f64; 3] = std::array::from_fn(|i| {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);

            sides[0][j] * sides[1][k] - sides[0][k] * sides[1][j]
        });

        self.area += normal.iter().map(|v| v * v).sum::<f64>().sqrt() / 2.0;
        self.volume += (0..3).map(|i| a[i] * normal[i]).sum::<f64>();

        let [a, b, c] = corners.map(hash_point);

        for (from, to) in [(a, b), (b, c), (c, a)] {
            self.unmatched = self.unmatched.wrapping_add(hash_edge(from, to)).wrapping_sub(hash_edge(to, from));
        }
    }

    /// Call between objects that stand on their own. Otherwise one that is inside out would be taken away from the
    /// others.
    pub fn end_body(&mut self) {
        // An open one may be closed by the next, so those stay together.
        if self.unmatched == 0 {
            self.bodies += self.volume.abs();
            (self.volume, self.origin) = (0.0, None);
        }
    }

    pub fn extent(&self) -> [f32; 3] {
        std::array::from_fn(|i| (self.max[i] - self.min[i]).max(0.0))
    }

    pub fn triangles(&self) -> usize {
        self.triangles
    }

    pub fn finish(&self) -> Facts {
        let watertight = self.triangles > 0 && self.unmatched == 0;

        Facts {
            triangles: self.triangles,
            size: self.extent(),
            area: (!self.overlaps).then_some(self.area),
            // Negative when the whole model is inside out, which encloses just as much.
            volume: (watertight && !self.overlaps).then_some((self.bodies + self.volume.abs()) / 6.0),
            watertight,
            unit: None,
        }
    }
}

/// The finishing step of SplitMix64: every bit of the input affects every bit of the result.
fn mix(mut v: u64) -> u64 {
    v = (v ^ v >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    v = (v ^ v >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);

    v ^ v >> 31
}

fn hash_point(p: [f32; 3]) -> u64 {
    // Adding zero turns -0.0 into 0.0, which is the same place.
    p.iter().fold(0x9E37_79B9_7F4A_7C15, |h, c| mix(h ^ (c + 0.0).to_bits() as u64).wrapping_add(0x9E37_79B9_7F4A_7C15))
}

fn hash_edge(from: u64, to: u64) -> u64 {
    mix(mix(from).wrapping_add(to))
}
