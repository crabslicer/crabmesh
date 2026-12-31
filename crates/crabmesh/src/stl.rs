//! STL, read as a stream: neither the file nor the full mesh is ever in memory at once.

use std::collections::HashMap;

use meshopt_rs::simplify::{SimplificationOptions, simplify};

use crate::{Facts, Material, Model, Part, Result, Simplify, err, facts::Measure, model::usable};

/// Triangles collected before they are simplified. Bounds the peak: the simplifier needs roughly
/// 100 bytes per triangle it works on.
const BLOCK: usize = 500_000;
/// How far that first pass may move the surface, relative to the model. Small, since only the final
/// pass sees the whole model and can judge where detail matters.
const BLOCK_ERROR: f32 = 0.001;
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
    /// Share of triangles to keep per block; `None` keeps everything.
    ratio: Option<f32>,
    block: Part,
    seen: HashMap<[u32; 3], u32>,
    done: Part,
    measure: Measure,
    only_measure: bool,
}

impl Reader {
    /// `simplify` must be what is later passed to [`Model::optimize`], which finishes the job.
    pub fn new(simplify: Simplify) -> Self {
        // Leave the final pass some triangles to choose from.
        let ratio = match simplify {
            Simplify::None => None,
            // Anything that fills a block is in the largest tier, which keeps 20%.
            Simplify::Auto => Some(0.25),
            Simplify::To { ratio, .. } => Some(ratio * 1.25).filter(|r| *r < 1.0),
        };
        Self {
            kind: Kind::Unknown,
            pending: Vec::new(),
            facet: Vec::new(),
            ratio,
            block: Part::default(),
            seen: HashMap::new(),
            done: Part::default(),
            measure: Measure::default(),
            only_measure: false,
        }
    }

    /// Reads the facts and keeps no geometry, so memory stays the same however large the file is. End with
    /// [`finish_facts`](Self::finish_facts).
    pub fn facts_only() -> Self {
        Self { only_measure: true, ..Self::new(Simplify::None) }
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
        Ok(self.measure.finish())
    }

    pub fn finish(mut self) -> Result<Model> {
        self.end()?;
        if self.only_measure {
            return err("this reader only measures, and has no model to give");
        }
        let part = if self.done.indices.is_empty() {
            self.block
        } else {
            self.flush();
            self.done
        };
        Ok(Model { parts: vec![part], materials: vec![Material::default()], facts: self.measure.finish() })
    }

    fn end(&mut self) -> Result<()> {
        if matches!(self.kind, Kind::Unknown) {
            self.detect()?;
        }
        self.consume(true)?;
        if matches!(self.kind, Kind::Binary { left: 1.. }) {
            return err("the STL is truncated: it holds fewer triangles than it says");
        }
        if self.measure.triangles() == 0 {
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
        self.measure.triangle(corners);
        if self.only_measure {
            return;
        }
        for p in corners {
            let p = p.map(|c| c + 0.0); // -0.0 equals 0.0 but has different bits
            let positions = &mut self.block.positions;
            let index = *self.seen.entry(p.map(f32::to_bits)).or_insert_with(|| {
                positions.push(p);
                positions.len() as u32 - 1
            });
            self.block.indices.push(index);
        }
        if self.ratio.is_some() && self.block.indices.len() >= BLOCK * 3 {
            self.flush();
        }
    }

    /// Simplify the block and move what is left of it to `done`.
    fn flush(&mut self) {
        let Part { positions, indices, .. } = &mut self.block;
        let extent = self.measure.extent().into_iter().fold(0.0, f32::max);
        // The block's border is where it meets other blocks, so it has to stay exactly as it is.
        let options = SimplificationOptions::SimplifyLockBorder | SimplificationOptions::SimplifyErrorAbsolute;
        let goal = (indices.len() as f32 / 3.0 * self.ratio.unwrap_or(1.0)) as usize * 3;
        let mut kept = vec![0; indices.len()];
        let len = simplify(&mut kept, indices, positions, goal, extent * BLOCK_ERROR, options, None);

        let mut remap = vec![u32::MAX; positions.len()];
        for &i in &kept[..len] {
            let to = &mut remap[i as usize];
            if *to == u32::MAX {
                *to = self.done.positions.len() as u32;
                self.done.positions.push(positions[i as usize]);
            }
            self.done.indices.push(*to);
        }
        positions.clear();
        indices.clear();
        self.seen.clear();
    }
}
