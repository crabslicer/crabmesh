//! Beam lattices: rods between points, which a file describes by their ends and radii instead of by triangles.
//!
//! Each rod becomes a closed tube of its own. They run into each other where they meet, which looks the same as if they
//! were joined, but makes area and volume unknown.

use std::f64::consts::{FRAC_PI_2, TAU};

use crate::solid::{P, Solid, add, cross, dot, scale, sub};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Cap {
    Round,
    Flat,
}

pub(crate) struct Beam {
    pub ends: [u32; 2],
    pub radii: [f32; 2],
    pub caps: [Cap; 2],
    pub material: u32,
}

pub(crate) struct Ball {
    pub center: u32,
    pub radius: f32,
    pub material: u32,
}

#[derive(Default)]
pub(crate) struct Lattice {
    pub beams: Vec<Beam>,
    pub balls: Vec<Ball>,

    /// The object to cut it off at, and whether to keep what is inside of that.
    pub clip: Option<(u32, bool)>,
}

/// The fewer rods there are, the closer one can look at each.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Detail {
    /// Of a tube.
    sides: usize,

    /// Between a round end's tip and its rim.
    rings: usize,
}

impl Detail {
    pub fn of(rods: usize) -> Self {
        match rods {
            ..=1_000 => Self { sides: 12, rings: 2 },
            ..=10_000 => Self { sides: 8, rings: 1 },
            ..=100_000 => Self { sides: 6, rings: 1 },
            _ => Self { sides: 4, rings: 0 },
        }
    }

    /// The most triangles that a rod can take.
    pub fn triangles(self) -> usize {
        self.sides * (4 + 4 * self.rings)
    }
}

/// Points, with the direction that each faces, and triangles.
#[derive(Default)]
pub(crate) struct Shape {
    pub points: Vec<P>,
    pub normals: Vec<P>,
    pub triangles: Vec<[u32; 3]>,
}

/// A circle around the axis of a rod.
struct Ring {
    along: f64,
    radius: f64,

    /// How much its points face along the axis, and away from it.
    facing: [f64; 2],

    /// Nothing is between this and the ring before it: they are the two sides of an edge.
    edge: bool,

    /// The normal of the surface that cuts the rod off here.
    cut: Option<P>,
}

impl Lattice {
    pub fn materials(&self) -> impl Iterator<Item = u32> {
        self.beams.iter().map(|b| b.material).chain(self.balls.iter().map(|b| b.material))
    }

    /// Hands over each rod and ball as a shape, with its material.
    pub fn build(&self, positions: &[[f32; 3]], clip: Option<&Solid>, detail: Detail, mut each: impl FnMut(u32, &Shape)) {
        let inside = self.clip.is_none_or(|(_, inside)| inside);

        let mut give = |material: u32, mut shape: Shape| {
            if let Some(solid) = clip {
                let mut any = false;

                for p in &mut shape.points {
                    if solid.is_on_side(*p, inside) {
                        any = true;
                    } else {
                        *p = solid.nearest(*p);
                    }
                }

                if !any {
                    return;
                }
            }

            each(material, &shape);
        };

        let at = |i: u32| positions[i as usize].map(f64::from);

        for ball in &self.balls {
            let radius = ball.radius as f64;
            let half = |end| round_end(0.0, radius, end, detail);
            let mut rings = half(-1.0);
            rings.push(Ring { along: 0.0, radius, facing: [0.0, 1.0], edge: false, cut: None });
            rings.extend(half(1.0));
            give(ball.material, revolve(at(ball.center), [0.0, 0.0, 1.0], &rings, [-radius, radius], detail));
        }

        for beam in &self.beams {
            let [a, b] = beam.ends.map(at);
            let length = dot(sub(b, a), sub(b, a)).sqrt();
            let axis = scale(sub(b, a), 1.0 / length);

            if !axis.iter().all(|c| c.is_finite()) {
                continue;
            }

            // Where it goes in and out of the surface that it is cut off at.
            let mut stops = vec![(0.0, None)];

            if let Some(solid) = clip {
                stops.extend(solid.hits(a, b).into_iter().map(|(t, normal)| (t, Some(normal))));
                stops.sort_by(|a, b| a.0.total_cmp(&b.0));
            }

            stops.push((1.0, None));

            for pair in stops.windows(2) {
                let [(from, cut_from), (to, cut_to)] = [pair[0], pair[1]];
                let middle = add(a, scale(axis, (from + to) / 2.0 * length));

                if (to - from) * length <= 1e-9 * length || clip.is_some_and(|s| !s.is_on_side(middle, inside)) {
                    continue;
                }

                let radius = |t: f64| beam.radii[0] as f64 * (1.0 - t) + beam.radii[1] as f64 * t;
                let slope = (radius(0.0) - radius(1.0)) / length;
                let long = (1.0 + slope * slope).sqrt();

                let side = |t: f64, cut| Ring {
                    along: t * length,
                    radius: radius(t),
                    facing: [slope / long, 1.0 / long],
                    edge: false,
                    cut,
                };

                // The tip or the middle of an end, and the circles on the way to the side.
                let end = |t: f64, cut: Option<P>, cap: Cap, way: f64| {
                    let along = t * length;

                    if cut.is_none() && cap == Cap::Round {
                        return (along + way * radius(t), round_end(along, radius(t), way, detail));
                    }

                    (along, vec![Ring { along, radius: radius(t), facing: [way, 0.0], edge: way > 0.0, cut }])
                };

                let (first, mut rings) = end(from, cut_from, beam.caps[0], -1.0);
                let (last, after) = end(to, cut_to, beam.caps[1], 1.0);
                let start_is_flat = rings.last().is_some_and(|r| r.facing == [-1.0, 0.0]);
                rings.push(Ring { edge: start_is_flat, ..side(from, cut_from) });
                rings.push(side(to, cut_to));
                rings.extend(after);
                give(beam.material, revolve(a, axis, &rings, [first, last], detail));
            }
        }
    }
}

/// The circles of half a ball, without its rim. `way` is -1 at the start of a rod and 1 at its end.
fn round_end(along: f64, radius: f64, way: f64, detail: Detail) -> Vec<Ring> {
    let ring = |k: usize| {
        let angle = k as f64 / (detail.rings + 1) as f64 * FRAC_PI_2;
        let facing = [way * angle.cos(), angle.sin()];

        Ring { along: along + radius * facing[0], radius: radius * facing[1], facing, edge: false, cut: None }
    };

    let mut rings: Vec<_> = (1..=detail.rings).map(ring).collect();

    if way > 0.0 {
        rings.reverse();
    }

    rings
}

/// Turns the circles into a closed shape. `tips` are where its first and last point are along the axis.
fn revolve(origin: P, axis: P, rings: &[Ring], tips: [f64; 2], detail: Detail) -> Shape {
    let sides = detail.sides;

    // Wide enough to be as thick as a real circle: its corners are a little outside, and its sides inside.
    let wide = (TAU / (sides as f64 * (TAU / sides as f64).sin())).sqrt();
    let across = if axis[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let u = cross(axis, across);
    let u = scale(u, 1.0 / dot(u, u).sqrt());
    let v = cross(axis, u);

    let around: Vec<P> = (0..sides)
        .map(|k| (k as f64 / sides as f64 * TAU).sin_cos())
        .map(|(sin, cos)| add(scale(u, cos), scale(v, sin)))
        .collect();

    let mut shape = Shape::default();

    let mut point = |p: P, normal: P| {
        shape.points.push(p);
        shape.normals.push(normal);
    };

    point(add(origin, scale(axis, tips[0])), scale(axis, -1.0));

    for ring in rings {
        let center = add(origin, scale(axis, ring.along));

        for &out in &around {
            let mut p = add(center, scale(out, ring.radius * wide));

            if let Some(normal) = ring.cut {
                // Slanted, to lie flush with the surface.
                let far = dot(normal, sub(center, p)) / dot(normal, axis);
                let most = 2.0 * ring.radius;
                p = add(p, scale(axis, if far.is_finite() { far.clamp(-most, most) } else { 0.0 }));
            }

            point(p, add(scale(axis, ring.facing[0]), scale(out, ring.facing[1])));
        }
    }

    point(add(origin, scale(axis, tips[1])), axis);

    let on = |ring: usize, k: usize| (1 + ring * sides + k % sides) as u32;
    let last = shape.points.len() as u32 - 1;

    for k in 0..sides {
        shape.triangles.push([0, on(0, k + 1), on(0, k)]);

        for r in (1..rings.len()).filter(|&r| !rings[r].edge) {
            let (a, b, c, d) = (on(r - 1, k), on(r - 1, k + 1), on(r, k + 1), on(r, k));
            shape.triangles.extend([[a, b, c], [a, c, d]]);
        }

        shape.triangles.push([last, on(rings.len() - 1, k), on(rings.len() - 1, k + 1)]);
    }

    shape
}
