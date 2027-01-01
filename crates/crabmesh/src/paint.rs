//! Colours painted onto a model in a slicer, which are finer than its triangles.
//!
//! Each painted triangle has a line of hexadecimal digits, to be read from the end. They describe a tree: a triangle
//! is either whole and has a filament, or it is cut at the middle of one, two or three of its sides.

use std::collections::HashMap;

/// Slicers stop far earlier, when the pieces are smaller than a nozzle.
const DEEPEST: usize = 32;

type Corners = [u32; 3];

#[derive(Default)]
pub(crate) struct Painted {
    pub positions: Vec<[f32; 3]>,
    pub pieces: Vec<Piece>,

    /// The point halfway between two others.
    middles: HashMap<(u32, u32), u32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Piece {
    pub corners: Corners,

    /// The triangle that it comes from.
    pub source: u32,

    /// Counted from 1; 0 where nothing is painted.
    pub filament: u32,
}

impl Painted {
    /// `paint` has the number of a triangle and its digits, in order. Unreadable paint is left out.
    pub fn new(positions: &[[f32; 3]], triangles: &[Corners], paint: &[(u32, String)]) -> Self {
        let mut painted = Self { positions: positions.to_vec(), ..Self::default() };
        let mut paint = paint.iter().peekable();
        let mut whole = Vec::with_capacity(triangles.len());

        for (source, &corners) in (0..).zip(triangles) {
            let digits = paint.next_if(|(triangle, _)| *triangle == source).map(|(_, digits)| digits);
            let before = whole.len();

            if let Some(digits) = digits {
                let mut digits = digits.chars().rev().map_while(|c| c.to_digit(16));

                if painted.read(&mut digits, corners, source, 0, &mut whole).is_none() {
                    whole.truncate(before);
                }
            }

            if whole.len() == before {
                whole.push(Piece { corners, source, filament: 0 });
            }
        }

        // Where only one of two neighbours was cut, cut the other too, or there would be a gap between them.
        whole.into_iter().for_each(|piece| painted.fit(piece));

        painted
    }

    fn read(
        &mut self,
        digits: &mut impl Iterator<Item = u32>,
        corners: Corners,
        source: u32,
        depth: usize,
        out: &mut Vec<Piece>,
    ) -> Option<()> {
        let code = digits.next()?;
        let (cuts, detail) = (code & 3, code >> 2);

        if cuts == 0 {
            // Two bits for the filament, or else one more digit, or else two.
            let filament = match detail {
                3 => match digits.next()? {
                    15 => digits.next()? + 18,
                    more => more + 3,
                },
                few => few,
            };

            out.push(Piece { corners, source, filament });
            return Some(());
        }

        if depth == DEEPEST || (cuts < 3 && detail == 3) {
            return None;
        }

        // The side that is cut, or the one that isn't, is told by the corner to start from.
        let first = if cuts == 3 { 0 } else { detail as usize };
        let [a, b, c] = [0, 1, 2].map(|i| corners[(first + i) % 3]);

        let children = match cuts {
            1 => {
                let bc = self.middle(b, c);

                vec![[a, b, bc], [bc, c, a]]
            }

            2 => {
                let (ab, ca) = (self.middle(a, b), self.middle(c, a));

                vec![[a, ab, ca], [ab, b, ca], [b, c, ca]]
            }

            _ => {
                let (ab, bc, ca) = (self.middle(a, b), self.middle(b, c), self.middle(c, a));

                vec![[a, ab, ca], [ab, b, bc], [bc, c, ca], [ab, bc, ca]]
            }
        };

        children.into_iter().rev().try_for_each(|child| self.read(digits, child, source, depth + 1, out))
    }

    fn middle(&mut self, a: u32, b: u32) -> u32 {
        *self.middles.entry((a.min(b), a.max(b))).or_insert_with(|| {
            let [a, b] = [a, b].map(|i| self.positions[i as usize]);
            self.positions.push(std::array::from_fn(|i| a[i] * 0.5 + b[i] * 0.5));

            self.positions.len() as u32 - 1
        })
    }

    fn fit(&mut self, piece: Piece) {
        let mut open = vec![piece.corners];

        while let Some(corners) = open.pop() {
            let cut = (0..3).find_map(|i| {
                let [a, b, c] = [0, 1, 2].map(|k| corners[(i + k) % 3]);

                self.middles.get(&(a.min(b), a.max(b))).map(|&middle| [[a, middle, c], [middle, b, c]])
            });

            match cut {
                Some(halves) => open.extend(halves),
                None => self.pieces.push(Piece { corners, ..piece }),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: [[f32; 3]; 4] = [[0.0; 3], [8.0, 0.0, 0.0], [8.0, 8.0, 0.0], [0.0, 8.0, 0.0]];

    fn paint(digits: &[(u32, &str)]) -> Painted {
        let digits: Vec<_> = digits.iter().map(|(i, d)| (*i, d.to_string())).collect();

        Painted::new(&SQUARE, &[[0, 1, 2], [0, 2, 3]], &digits)
    }

    /// The area of each filament, with its sign.
    fn areas(p: &Painted) -> Vec<(u32, f32)> {
        let mut out: Vec<(u32, f32)> = Vec::new();

        for piece in &p.pieces {
            let [a, b, c] = piece.corners.map(|i| p.positions[i as usize]);
            let area = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0;

            assert!(area > 0.0, "{piece:?} is flat or turned over");

            match out.iter_mut().find(|(f, _)| *f == piece.filament) {
                Some((_, sum)) => *sum += area,
                None => out.push((piece.filament, area)),
            }
        }

        out.sort_by_key(|(f, _)| *f);

        out
    }

    /// Edges that aren't walked both ways: only the outline, unless there are gaps.
    fn open_length(p: &Painted) -> f32 {
        let edges: Vec<_> = p.pieces.iter().flat_map(|t| [0, 1, 2].map(|i| (t.corners[i], t.corners[(i + 1) % 3]))).collect();
        let open = edges.iter().filter(|(a, b)| !edges.contains(&(*b, *a)));

        open.map(|(a, b)| {
            let [a, b] = [a, b].map(|i| p.positions[*i as usize]);

            (a[0] - b[0]).hypot(a[1] - b[1])
        })
        .sum()
    }

    #[test]
    fn whole_triangles() {
        for (digits, filament) in [("0", 0), ("4", 1), ("8", 2), ("0C", 3), ("1C", 4), ("EC", 17), ("0FC", 18), ("3FC", 21)] {
            assert_eq!(areas(&paint(&[(0, digits)])), if filament == 0 { vec![(0, 64.0)] } else { vec![(0, 32.0), (filament, 32.0)] });
        }
    }

    #[test]
    fn cuts_keep_the_surface_closed() {
        // Digits from the end: how it is cut, and then the pieces, the last one first.
        for (digits, painted) in [
            ("841", vec![(1, 16.0), (2, 16.0)]),
            ("845", vec![(1, 16.0), (2, 16.0)]),
            ("849", vec![(1, 16.0), (2, 16.0)]),
            ("8842", vec![(1, 16.0), (2, 16.0)]),
            ("4883", vec![(0, 0.0), (1, 8.0), (2, 16.0)]),
            ("44443", vec![(1, 32.0)]),
            // The last piece is cut again.
            ("444888833", vec![(1, 24.0), (2, 8.0)]),
        ] {
            let p = paint(&[(0, digits)]);

            if digits.len() == 4 && digits.ends_with('3') {
                // One piece short: the paint is left out, but what it cut still fits.
                assert_eq!(areas(&p), [(0, 64.0)]);
            } else {
                let mut expected = vec![(0, 32.0)];
                expected.extend(painted);

                assert_eq!(areas(&p), expected, "{digits}");
            }

            assert!((open_length(&p) - 32.0).abs() < 1e-4, "{digits}: {}", open_length(&p));
        }
    }

    #[test]
    fn the_right_corner_is_painted() {
        // Three cuts, and only the piece at the first corner, which comes last.
        let p = paint(&[(0, "40003")]);
        let piece = p.pieces.iter().find(|p| p.filament == 1).unwrap();

        assert!(piece.corners.contains(&0));

        // One cut across from the second corner: the first piece has corners 1 and 2.
        let p = paint(&[(0, "405")]);
        let piece = p.pieces.iter().find(|p| p.filament == 1).unwrap();

        assert!(piece.corners.contains(&1) && piece.corners.contains(&2));
    }

    #[test]
    fn unreadable_paint_is_left_out() {
        let endless = "3".repeat(100_000);

        for digits in ["", "C", "FC", "1", "443", "44D", "xyz", "4x3", &endless] {
            let p = paint(&[(0, digits), (1, "8")]);

            assert_eq!(areas(&p), [(0, 32.0), (2, 32.0)]);
        }
    }
}
