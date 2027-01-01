//! Answers where points and lines are, relative to a closed mesh.

use std::cell::Cell;

pub(crate) type P = [f64; 3];

pub(crate) fn add(a: P, b: P) -> P {
    std::array::from_fn(|i| a[i] + b[i])
}
pub(crate) fn sub(a: P, b: P) -> P {
    std::array::from_fn(|i| a[i] - b[i])
}
pub(crate) fn scale(a: P, by: f64) -> P {
    a.map(|c| c * by)
}
pub(crate) fn dot(a: P, b: P) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}
pub(crate) fn cross(a: P, b: P) -> P {
    std::array::from_fn(|i| a[(i + 1) % 3] * b[(i + 2) % 3] - a[(i + 2) % 3] * b[(i + 1) % 3])
}

/// Triangles to look at one by one, once there are this few.
const FEW: usize = 8;
/// Boxes to look at in all. Real shapes need a few for each question, but one can be made where it is always all.
const PATIENCE: usize = 100_000_000;

struct Node {
    min: P,
    max: P,

    /// Triangles of a leaf; for others the first child is the next node, and this is the second.
    from: usize,
    count: usize,
}

/// Boxes within boxes, so that most triangles needn't be looked at.
pub(crate) struct Solid {
    triangles: Vec<[P; 3]>,
    nodes: Vec<Node>,

    /// Closer to the surface than this counts as on it.
    near: f64,
    patience: Cell<usize>,
}

impl Solid {
    pub fn new(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> Self {
        let corners = |t: &[u32; 3]| t.map(|i| positions[i as usize].map(f64::from));
        let mut solid = Self { triangles: triangles.iter().map(corners).collect(), nodes: Vec::new(), near: 0.0, patience: Cell::new(PATIENCE) };
        solid.split(0, triangles.len());

        let size = sub(solid.nodes[0].max, solid.nodes[0].min).into_iter().fold(0.0, f64::max);
        solid.near = if size.is_finite() { size * 1e-6 } else { 0.0 };

        solid
    }

    /// After this turns true, no answer is to be trusted.
    pub fn gave_up(&self) -> bool {
        self.patience.get() == 0
    }

    fn look(&self) -> bool {
        self.patience.set(self.patience.get().saturating_sub(1));

        !self.gave_up()
    }

    fn split(&mut self, from: usize, to: usize) {
        let mine = &mut self.triangles[from..to];
        let points = || mine.iter().flatten();
        let min: P = std::array::from_fn(|i| points().map(|p| p[i]).fold(f64::INFINITY, f64::min));
        let max: P = std::array::from_fn(|i| points().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max));
        let node = self.nodes.len();
        self.nodes.push(Node { min, max, from, count: to - from });

        if to - from <= FEW {
            return;
        }

        let size = sub(max, min);
        let axis = (0..3).max_by(|&a, &b| size[a].total_cmp(&size[b])).unwrap_or(0);
        let middle = |t: &[P; 3]| t[0][axis] + t[1][axis] + t[2][axis];
        let half = mine.len() / 2;
        mine.select_nth_unstable_by(half, |a, b| middle(a).total_cmp(&middle(b)));
        self.split(from, from + half);

        let second = self.nodes.len();
        self.split(from + half, to);
        (self.nodes[node].from, self.nodes[node].count) = (second, 0);
    }

    /// Where the line from `a` to `b` goes through the surface: how far along, and the triangle's normal.
    pub fn hits(&self, a: P, b: P) -> Vec<(f64, P)> {
        let along = sub(b, a);
        let mut hits = Vec::new();
        let mut open = vec![0];

        while let Some(at) = open.pop().filter(|_| self.look()) {
            let node = &self.nodes[at];
            let (mut enter, mut leave) = (0f64, 1f64);

            for i in 0..3 {
                if along[i] == 0.0 {
                    if a[i] < node.min[i] || a[i] > node.max[i] {
                        leave = -1.0;
                    }
                } else {
                    let (s, t) = ((node.min[i] - a[i]) / along[i], (node.max[i] - a[i]) / along[i]);
                    enter = enter.max(s.min(t) - 1e-9);
                    leave = leave.min(s.max(t) + 1e-9);
                }
            }

            if enter > leave {
                continue;
            }

            if node.count == 0 {
                open.extend([at + 1, node.from]);
                continue;
            }

            for [p, q, r] in &self.triangles[node.from..node.from + node.count] {
                let (u, v) = (sub(*q, *p), sub(*r, *p));
                let normal = cross(u, v);
                let slope = dot(normal, along);

                if slope == 0.0 {
                    continue;
                }

                let t = dot(normal, sub(*p, a)) / slope;

                // The same as the volumes that the line makes with each side, so that neighbours agree about it.
                let (p, q, r) = (sub(*p, a), sub(*q, a), sub(*r, a));
                let sides = [dot(along, cross(p, q)), dot(along, cross(q, r)), dot(along, cross(r, p))];

                if (0.0..=1.0).contains(&t) && (sides.iter().all(|&s| s >= 0.0) || sides.iter().all(|&s| s <= 0.0)) {
                    hits.push((t, normal));
                }
            }
        }

        hits
    }

    /// The point of the surface that is nearest.
    pub fn nearest(&self, p: P) -> P {
        let away = |node: &Node| {
            let d: P = std::array::from_fn(|i| (node.min[i] - p[i]).max(p[i] - node.max[i]).max(0.0));

            dot(d, d)
        };

        let (mut best, mut found) = (f64::INFINITY, p);
        let mut open = vec![(0.0, 0)];

        while let Some((distance, at)) = open.pop().filter(|_| self.look()) {
            let node = &self.nodes[at];

            if distance >= best {
                continue;
            }

            if node.count == 0 {
                let mut both = [at + 1, node.from].map(|n| (away(&self.nodes[n]), n));
                both.sort_by(|a, b| b.0.total_cmp(&a.0));
                open.extend(both);
                continue;
            }

            for t in &self.triangles[node.from..node.from + node.count] {
                let q = nearest_on(t, p);
                let d = sub(q, p);

                if dot(d, d) < best {
                    (best, found) = (dot(d, d), q);
                }
            }
        }

        found
    }

    /// Whether `p` is inside, or outside if `inside` is false. What is on the surface is both.
    pub fn is_on_side(&self, p: P, inside: bool) -> bool {
        // An odd direction, so that it hardly ever goes through an edge.
        let size = sub(self.nodes[0].max, self.nodes[0].min);
        let far = dot(size, size).sqrt() * 2.0 + dot(sub(p, self.nodes[0].min), sub(p, self.nodes[0].min)).sqrt() * 2.0;
        let end = add(p, scale([0.5773, 0.6141, 0.5381], far));
        let is_in = self.hits(p, end).len() % 2 == 1;

        is_in == inside || {
            let d = sub(self.nearest(p), p);

            dot(d, d) <= self.near * self.near
        }
    }
}

fn nearest_on([a, b, c]: &[P; 3], p: P) -> P {
    let on_line = |a: P, b: P| {
        let ab = sub(b, a);
        let t = dot(sub(p, a), ab) / dot(ab, ab);

        if t > 0.0 { add(a, scale(ab, t.min(1.0))) } else { a }
    };

    let normal = cross(sub(*b, *a), sub(*c, *a));
    let sides = [(*a, *b), (*b, *c), (*c, *a)];
    let size = dot(normal, normal);

    if size > 0.0 && sides.iter().all(|&(a, b)| dot(cross(sub(b, a), sub(p, a)), normal) >= 0.0) {
        return add(p, scale(normal, dot(sub(*a, p), normal) / size));
    }

    let far = |q: &P| dot(sub(*q, p), sub(*q, p));

    sides.map(|(a, b)| on_line(a, b)).into_iter().min_by(|a, b| far(a).total_cmp(&far(b))).unwrap_or(*a)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ball of radius 1 with 2 × 40 × 40 triangles.
    fn ball() -> Solid {
        let at = |i: usize, j: usize| {
            let (u, v) = (i as f32 / 40.0 * std::f32::consts::TAU, j as f32 / 40.0 * std::f32::consts::PI);

            [v.sin() * u.cos(), v.sin() * u.sin(), v.cos()]
        };

        let mut positions = Vec::new();

        for (i, j) in (0..1600).map(|k| (k / 40, k % 40)) {
            let [a, b, c, d] = [at(i, j), at(i, j + 1), at((i + 1) % 40, j + 1), at((i + 1) % 40, j)];
            positions.extend([a, b, c, a, c, d]);
        }

        let triangles: Vec<_> = (0..3200).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect();

        Solid::new(&positions, &triangles)
    }

    #[test]
    fn sides_and_nearest_points() {
        let ball = ball();

        for i in 0..500 {
            let t = i as f64;
            let p = [(t * 0.71).sin() * 1.3, (t * 1.13).sin() * 1.3, (t * 1.77).sin() * 1.3];
            let r = dot(p, p).sqrt();

            if (r - 1.0).abs() < 0.01 {
                continue;
            }

            assert_eq!((ball.is_on_side(p, true), ball.is_on_side(p, false)), (r < 1.0, r > 1.0), "{p:?}");

            let q = ball.nearest(p);

            assert!((dot(q, q).sqrt() - 1.0).abs() < 0.01);

            let off = sub(q, p);

            assert!((dot(off, off).sqrt() - (r - 1.0).abs()).abs() < 0.01, "{p:?} {q:?}");
            assert!(ball.is_on_side(q, true) && ball.is_on_side(q, false));
        }

        let mut hits: Vec<f64> = ball.hits([-2.0, 0.01, 0.02], [2.0, 0.01, 0.02]).iter().map(|h| h.0).collect();
        hits.sort_by(f64::total_cmp);

        assert!(hits.len() == 2 && (hits[0] - 0.25).abs() < 0.01 && (hits[1] - 0.75).abs() < 0.01);
    }
}
