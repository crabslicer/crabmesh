//! STL, read as a stream: neither the file nor the full mesh is ever in memory at once.

use std::collections::HashMap;

use crate::{
    Facts, Material, Model, Part, Result, Simplify,
    blocks::Blocks,
    err,
    model::{Vertex, usable},
};

/// Enough bytes to tell binary from text.
const SNIFF: usize = 1024;

pub fn parse(bytes: &[u8]) -> Result<Model> {
    let mut reader = Reader::new(Simplify::None);
    reader.push(bytes)?;

    reader.finish()
}

enum Kind {
    Unknown,
    Ascii,
    Binary { left: u32 },
}

/// Feed it the file in pieces of any size, then call `finish`.
pub struct Reader {
    kind: Kind,

    /// Input that doesn't make up a whole line or facet yet.
    pending: Vec<u8>,

    /// Corners of the ASCII facet being read.
    facet: Vec<[f32; 3]>,
    seen: HashMap<[u32; 3], u32>,
    blocks: Blocks,
}

impl Reader {
    /// `simplify` must be what is later passed to [`Model::optimize`], which finishes the job.
    pub fn new(simplify: Simplify) -> Self {
        let mut blocks = Blocks::new(simplify);
        blocks.add_part(Part::default());

        Self::with(blocks)
    }

    fn with(blocks: Blocks) -> Self {
        Self { kind: Kind::Unknown, pending: Vec::new(), facet: Vec::new(), seen: HashMap::new(), blocks }
    }

    /// Reads the facts and keeps no geometry, so memory stays the same however large the file is. End with
    /// [`finish_facts`](Self::finish_facts).
    pub fn facts_only() -> Self {
        Self::with(Blocks::only_measure())
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<()> {
        // Large input is handled in slices, so `pending` stays small whatever the caller sends.
        for piece in bytes.chunks(1 << 16) {
            self.pending.extend_from_slice(piece);

            if matches!(self.kind, Kind::Unknown) && self.pending.len() >= SNIFF {
                self.detect()?;
            }

            self.consume(false)?;
        }

        Ok(())
    }

    pub fn finish_facts(mut self) -> Result<Facts> {
        self.end()?;

        Ok(self.blocks.facts())
    }

    pub fn finish(mut self) -> Result<Model> {
        self.end()?;

        if self.blocks.only_measures() {
            return err("this reader only measures, and has no model to give");
        }

        Ok(self.blocks.finish(vec![Material::default()]))
    }

    fn end(&mut self) -> Result<()> {
        if matches!(self.kind, Kind::Unknown) {
            self.detect()?;
        }

        self.consume(true)?;

        if matches!(self.kind, Kind::Binary { left: 1.. }) {
            return err("the STL is truncated: it holds fewer triangles than it says");
        }

        if self.blocks.measure.triangles() == 0 {
            return err("the STL contains no triangles");
        }

        Ok(())
    }

    fn detect(&mut self) -> Result<()> {
        let head = &self.pending[..self.pending.len().min(SNIFF)];

        // Many binary files start with "solid" too, but only they contain zero bytes.
        let solid = head.trim_ascii_start().get(..5).is_some_and(|s| s.eq_ignore_ascii_case(b"solid"));

        if solid && !head.contains(&0) {
            self.kind = Kind::Ascii;
            return Ok(());
        }

        let Some(count) = head.get(80..84) else {
            return err("not an STL file, or a truncated one");
        };

        self.kind = Kind::Binary { left: u32::from_le_bytes(count.try_into().unwrap()) };
        self.pending.drain(..84);

        Ok(())
    }

    fn consume(&mut self, last: bool) -> Result<()> {
        let pending = std::mem::take(&mut self.pending);

        let used = match self.kind {
            Kind::Unknown => 0,
            Kind::Binary { left } => {
                let count = (pending.len() / 50).min(left as usize);

                for facet in pending.chunks_exact(50).take(count) {
                    let at = |i: usize| f32::from_le_bytes(facet[i..i + 4].try_into().unwrap());
                    self.triangle(std::array::from_fn(|v| std::array::from_fn(|c| at(12 + v * 12 + c * 4))));
                }

                self.kind = Kind::Binary { left: left - count as u32 };

                // Anything after the last facet is not geometry.
                if left as usize == count { pending.len() } else { count * 50 }
            }

            Kind::Ascii => {
                // Splitting on either character handles LF, CRLF and the old CR-only files alike.
                let is_end = |b: &u8| matches!(b, b'\n' | b'\r');
                let end = if last { pending.len() } else { pending.iter().rposition(is_end).map_or(0, |i| i + 1) };

                if end == 0 && pending.len() > 1 << 20 {
                    return err("the STL has an impossibly long line");
                }

                for line in pending[..end].split(is_end) {
                    self.line(line)?;
                }

                end
            }
        };

        self.pending = pending;
        self.pending.drain(..used);

        Ok(())
    }

    fn line(&mut self, line: &[u8]) -> Result<()> {
        let mut words = line.split(u8::is_ascii_whitespace).filter(|w| !w.is_empty());
        let Some(word) = words.next() else { return Ok(()) };

        if word.eq_ignore_ascii_case(b"facet") {
            self.facet.clear(); // an incomplete facet must not shift every one after it
        } else if word.eq_ignore_ascii_case(b"vertex") {
            let mut v = [0f32; 3];

            for c in &mut v {
                match words.next().and_then(|w| std::str::from_utf8(w).ok()?.parse().ok()) {
                    Some(x) => *c = x,
                    None => return err("the STL has an unreadable vertex"),
                }
            }

            self.facet.push(v);

            if let [a, b, c] = self.facet[..] {
                self.triangle([a, b, c]);
                self.facet.clear();
            }
        }

        Ok(())
    }

    fn triangle(&mut self, corners: [[f32; 3]; 3]) {
        // Some exporters write NaN for degenerate facets. Drop those, not the whole file.
        if !corners.iter().all(usable) {
            return;
        }

        self.blocks.measure.triangle(corners);

        if self.blocks.only_measures() {
            return;
        }

        let corners = corners.map(|p| {
            let p = p.map(|c| c + 0.0); // -0.0 equals 0.0 but has different bits
            *self.seen.entry(p.map(f32::to_bits)).or_insert_with(|| self.blocks.vertex(0, Vertex { position: p, ..Vertex::default() }))
        });

        if self.blocks.triangle(0, corners) {
            self.seen.clear();
        }
    }
}
