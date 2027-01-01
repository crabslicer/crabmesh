//! Cuts polygons into triangles.

/// Steps per corner before giving up on a neat result, so that a hostile file can't take forever.
const PATIENCE: usize = 10_000;

/// The corners of each triangle, two fewer than the polygon has, all turning the same way as it does. The polygon may be
/// concave, and only roughly flat. One that crosses itself gets some answer, but there is no right one.
pub(crate) fn triangulate(points: &[[f32; 3]]) -> Vec<[usize; 3]> {
    let fan = || (1..points.len().saturating_sub(1)).map(|i| [0, i, i + 1]);

    if points.len() < 4 {
        return fan().collect();
    }

    let Some(flat) = flatten(points) else { return fan().collect() };

    // When none of these is turned over, none lies outside the polygon either. That goes for all convex ones.
    if fan().all(|[a, b, c]| turn(flat[a], flat[b], flat[c]) >= 0.0) {
        return fan().collect();
    }

    clip_ears(&flat)
}

/// Seen from the side where it is widest and runs counterclockwise. `None` if it has no area.
fn flatten(points: &[[f32; 3]]) -> Option<Vec<[f64; 2]>> {
    let from_first = |p: &[f32; 3]| -> [f64; 3] { std::array::from_fn(|i| p[i] as f64 - points[0][i] as f64) };
    let mut normal = [0.0; 3];

    for pair in points.windows(2) {
        let [a, b] = [from_first(&pair[0]), from_first(&pair[1])];

        for (i, n) in normal.iter_mut().enumerate() {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            *n += a[j] * b[k] - a[k] * b[j];
        }
    }

    let up = (0..3).max_by(|&a, &b| normal[a].abs().total_cmp(&normal[b].abs()))?;
    let (x, y) = if normal[up] > 0.0 { ((up + 1) % 3, (up + 2) % 3) } else { ((up + 2) % 3, (up + 1) % 3) };

    (normal[up] != 0.0).then(|| points.iter().map(from_first).map(|p| [p[x], p[y]]).collect())
}

/// Positive when going from `a` by `b` to `c` turns left.
fn turn(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// Cuts off one corner at a time, where nothing else of the polygon is in the way.
fn clip_ears(points: &[[f64; 2]]) -> Vec<[usize; 3]> {
    let count = points.len();
    let mut next: Vec<usize> = (1..=count).map(|i| i % count).collect();
    let mut before: Vec<usize> = (0..count).map(|i| (i + count - 1) % count).collect();
    let is_convex = |[a, b, c]: [usize; 3]| turn(points[a], points[b], points[c]) > 0.0;

    // Only corners that point inwards can be in the way. Cutting makes others point outwards, never the reverse.
    let mut inward: Vec<usize> = (0..count).filter(|&i| !is_convex([before[i], i, next[i]])).collect();
    let mut triangles = Vec::with_capacity(count - 2);
    let mut patience = count.saturating_mul(PATIENCE);
    let (mut at, mut left, mut failed) = (0, count, 0);

    while left > 3 {
        let ear = [before[at], at, next[at]];

        // After a full round without an ear, the polygon crosses itself: take what comes.
        let stuck = failed > left || patience == 0;
        patience = patience.saturating_sub(inward.len() + 1);

        if !stuck && (!is_convex(ear) || inward.iter().any(|&i| is_inside(points, i, ear))) {
            failed += 1;
            at = next[at];
            continue;
        }

        triangles.push(ear);

        let [a, _, c] = ear;
        (next[a], before[c]) = (c, a);

        if patience > 0 {
            inward.retain(|&i| i != at && !((i == a || i == c) && is_convex([before[i], i, next[i]])));
        }

        left -= 1;
        failed = 0;

        // Skipping one keeps the triangles from all meeting at the same corner.
        at = next[c];
    }

    triangles.push([before[at], at, next[at]]);

    triangles
}

/// Also when it is right on an edge, but not when it is at a corner: polygons with a hole pass the same point twice.
fn is_inside(points: &[[f64; 2]], point: usize, triangle: [usize; 3]) -> bool {
    let p = points[point];
    let [a, b, c] = triangle.map(|i| points[i]);

    p != a && p != b && p != c && turn(a, b, p) >= 0.0 && turn(b, c, p) >= 0.0 && turn(c, a, p) >= 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every triangle turns the right way, and together they are as large as the polygon. So none is outside it, and
    /// none overlap. Tried from each corner, both ways around, and tilted.
    fn check(outline: &[[f32; 2]]) {
        let double = |p: &[[f64; 2]]| -> f64 { (1..p.len() - 1).map(|i| turn(p[0], p[i], p[i + 1])).sum() };

        for start in 0..outline.len().min(40) {
            for reverse in [false, true] {
                let mut p = outline.to_vec();
                p.rotate_left(start);

                if reverse {
                    p.reverse();
                }

                for tilt in 0..3 {
                    let solid: Vec<_> = p
                        .iter()
                        .map(|&[x, y]| [[x, y, 0.0], [y, 0.25 * x + 0.5 * y, x], [x + 100.0, x - y, 2.0 * y]][tilt])
                        .collect();

                    let triangles = triangulate(&solid);

                    assert_eq!(triangles.len(), p.len() - 2);

                    let flat = flatten(&solid).unwrap();
                    let areas: Vec<f64> = triangles.iter().map(|t| turn(flat[t[0]], flat[t[1]], flat[t[2]])).collect();
                    let whole = double(&flat);

                    assert!(areas.iter().all(|&a| a >= -1e-6 * whole), "{start} {reverse} {tilt}: {areas:?}");
                    assert!((areas.iter().sum::<f64>() / whole - 1.0).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn concave_shapes() {
        check(&[[0.0, 0.0], [4.0, 3.0], [0.0, 6.0], [1.0, 3.0]]); // an arrowhead
        check(&[[0.0, 0.0], [6.0, 0.0], [6.0, 2.0], [2.0, 2.0], [2.0, 6.0], [0.0, 6.0]]); // an L
        // With points along straight sides.
        check(&[[0.0, 0.0], [3.0, 0.0], [6.0, 0.0], [6.0, 2.0], [4.0, 2.0], [2.0, 2.0], [2.0, 4.0], [2.0, 6.0], [0.0, 6.0]]);

        // A square with a square hole, joined by a cut that is walked both ways.
        check(&[
            [0.0, 0.0], [9.0, 0.0], [9.0, 9.0], [0.0, 9.0], [0.0, 0.0],
            [3.0, 3.0], [3.0, 6.0], [6.0, 6.0], [6.0, 3.0], [3.0, 3.0],
        ]);
    }

    #[test]
    fn stars_combs_and_spirals() {
        let around = |i: usize, n: usize, r: f32| {
            let angle = i as f32 / n as f32 * std::f32::consts::TAU;

            [r * angle.cos(), r * angle.sin()]
        };

        for n in [10, 50, 500] {
            check(&(0..n).map(|i| around(i, n, if i % 2 == 0 { 9.0 } else { 4.0 })).collect::<Vec<_>>());

            // Rough, but the same every time.
            check(&(0..n).map(|i| around(i, n, 3.0 + (i * i * 7 % 11) as f32)).collect::<Vec<_>>());
        }

        let mut comb: Vec<_> = (0..200).map(|i| [i as f32, if i % 4 < 2 { 9.0 } else { 1.0 }]).collect();
        comb.extend([[199.0, 0.0], [0.0, 0.0]]);
        check(&comb);

        let arm = |i: usize, wide: f32| around(i, 40, 2.0 + i as f32 * 0.1 + wide);
        check(&(0..200).map(|i| arm(i, 0.0)).chain((0..200).rev().map(|i| arm(i, 2.0))).collect::<Vec<_>>());
    }

    #[test]
    fn fans_stay_fans() {
        let square = [[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];

        assert_eq!(triangulate(&square), [[0, 1, 2], [0, 2, 3]]);
        assert_eq!(triangulate(&square[..3]), [[0, 1, 2]]);
        assert_eq!(triangulate(&[[1.0; 3]; 5]), [[0, 1, 2], [0, 2, 3], [0, 3, 4]]);
        assert!(triangulate(&square[..2]).is_empty());
    }

    #[test]
    fn nonsense_ends_too() {
        let mut seed = 1u32;

        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);

            (seed >> 16) as f32 / 65536.0
        };

        for n in [4, 5, 8, 100, 3000] {
            let tangle: Vec<_> = (0..n).map(|_| [random(), random(), random()]).collect();

            assert_eq!(triangulate(&tangle).len(), n - 2);
        }
    }
}
