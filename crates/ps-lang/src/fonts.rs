//! Glyphs of the fonts a program shows text with (PostScript Language Reference, §5): drawn once from the font's own
//! dictionaries, kept, and shown wherever they are wanted.

use std::collections::BTreeMap;
use std::rc::Rc;

use mainsheet_ps_page::{Glyph, GlyphId};
use mainsheet_raster::{Point, Transform};

use crate::error::Error;
use crate::faces::Faces;
use crate::object::{DictId, NameId};
use crate::standard::Standard;

/// Units of a kept glyph to one unit of what the font's own matrix makes of it: a font of size 1 is one such unit high, and
/// its glyphs are written with a hundredth of a thousandth of that.
pub(crate) const EM: f64 = 1000.0;

/// What all glyphs that are kept may cost together, in segments of 56 bytes: 28 MB.
const MAX_KEPT: usize = 1 << 19;

/// Fonts that a document can define: what is kept of each, 48 bytes, is never given back.
const MAX_FONTS: usize = 1 << 18;

/// What a glyph costs besides its drawing, in segments: its place in the maps.
const GLYPH: usize = 4;

/// The most units of work for the program of one glyph: some thousand times what the longest real ones take.
pub(crate) const MAX_WORK: u64 = 1 << 24;

/// A glyph that is kept.
#[derive(Debug)]
pub(crate) struct Shape {
    pub(crate) id: GlyphId,
    pub(crate) glyph: Glyph,
    /// How far the next one is from it, in the font's own space.
    pub(crate) advance: Point,
}

/// Which glyph of a font: by its name, or by its code for a font whose procedure goes by codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Key {
    Name(NameId),
    Code(u8),
    /// By its number in the font's character collection.
    Cid(u32),
}

/// All fonts that were defined, and their glyphs.
#[derive(Debug, Default)]
pub(crate) struct Fonts {
    /// By the number that is in a font's `FID`: the matrix it was defined with, which scaled copies of it do not have.
    roots: Vec<Transform>,
    shapes: BTreeMap<(u32, Key), Rc<Shape>>,
    kept: usize,
    next: u32,
    pub(crate) faces: Faces,
    own: BTreeMap<usize, Rc<Standard>>,
    /// The dictionaries of those, once a program has asked for one.
    pub(crate) built: BTreeMap<usize, DictId>,
}

/// The key in `Private` that says which face a font of ours is; no program can come upon it by chance.
pub(crate) const FACE_KEY: &str = "%face";

impl Fonts {
    /// The number of one more font, which was defined with `matrix`.
    pub(crate) fn define(&mut self, matrix: Transform) -> Result<u32, Error> {
        if self.roots.len() >= MAX_FONTS {
            return Err(Error::LimitCheck);
        }
        let number = u32::try_from(self.roots.len()).map_err(|_e| Error::LimitCheck)?;
        self.roots.push(matrix);
        Ok(number)
    }

    /// From the space of font `number` to units of its glyphs as they are kept.
    pub(crate) fn units(&self, number: u32) -> Result<Transform, Error> {
        let root = usize::try_from(number).ok().and_then(|n| self.roots.get(n));
        Ok(root.ok_or(Error::InvalidFont)?.then(&Transform::new(EM, 0.0, 0.0, EM, 0.0, 0.0)))
    }

    pub(crate) fn shape(&self, font: u32, key: Key) -> Option<Rc<Shape>> {
        self.shapes.get(&(font, key)).cloned()
    }

    pub(crate) fn keep(&mut self, font: u32, key: Key, glyph: Glyph, advance: Point) -> Rc<Shape> {
        let cost = glyph.cost().saturating_add(GLYPH);
        if self.kept.saturating_add(cost) > MAX_KEPT {
            // All of them: those that are still wanted are soon drawn again.
            self.shapes.clear();
            self.kept = 0;
        }
        self.kept = self.kept.saturating_add(cost);
        let id = GlyphId { font, glyph: self.next };
        self.next = self.next.wrapping_add(1);
        let shape = Rc::new(Shape { id, glyph, advance });
        self.shapes.insert((font, key), Rc::clone(&shape));
        shape
    }

    /// The standard font with that number, read when it is first wanted.
    pub(crate) fn standard(&mut self, number: usize) -> Result<Rc<Standard>, Error> {
        if let Some(font) = self.own.get(&number) {
            return Ok(Rc::clone(font));
        }
        let font = Rc::new(Standard::read(number)?);
        self.own.insert(number, Rc::clone(&font));
        Ok(font)
    }
}
