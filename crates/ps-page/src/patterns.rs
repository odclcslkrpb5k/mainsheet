//! Patterns: cells of drawing that are painted over and over (docs/plan-postscript.md §6). A page has those it uses, each
//! whole in itself.

use mainsheet_raster::Transform;

use crate::number::{put_int, put_number, put_ratio};

/// An object of PDF in words, with others in it that have to be objects of their own: a function in a shading, say.
#[derive(Debug)]
pub struct Described {
    /// What is in its dictionary.
    pub pieces: Vec<Piece>,
    /// Its data, if it is a stream.
    pub data: Option<Vec<u8>>,
}

/// A part of a dictionary.
#[derive(Debug)]
pub enum Piece {
    Text(Vec<u8>),
    /// The object is written first, and named here.
    Object(Box<Described>),
}

impl Described {
    /// Bytes that writing it takes, for charging it.
    #[must_use]
    pub fn cost(&self) -> usize {
        let pieces = self.pieces.iter().map(|piece| match piece {
            Piece::Text(text) => text.len(),
            Piece::Object(object) => object.cost().saturating_add(64),
        });
        pieces.fold(self.data.as_ref().map_or(0, Vec::len), usize::saturating_add)
    }
}

/// What a pattern is.
#[derive(Debug)]
pub enum Pattern {
    Tile(Tile),
    /// A shading, and from its space to dots.
    Shading(Described, Transform),
}

/// A pattern of tiles.
#[derive(Debug)]
pub struct Tile {
    /// Operators, as [`crate::Page::end_glyph`] gave them, in units of the cell.
    pub drawing: Vec<u8>,
    /// The cell: left, bottom, right and top; and how far it is to the next one.
    pub bounds: [f64; 4],
    pub step: (f64, f64),
    /// From units of the cell to dots, wherever it is used.
    pub matrix: Transform,
    /// Whether it has colours of its own, or is painted in the current one.
    pub is_coloured: bool,
}

impl Tile {
    /// Its dictionary, but for the length.
    pub(crate) fn dictionary(&self) -> Vec<u8> {
        /// Points to a dot: a pattern lies on the page as it is, and not on what the drawing makes of it.
        const POINTS: f64 = 72.0 / crate::DOTS;
        let paint = if self.is_coloured { 1 } else { 2 };
        let mut out =
            b"/Type /Pattern /PatternType 1 /TilingType 1 /Resources << >> /PaintType ".to_vec();
        put_int(&mut out, paint);
        out.extend_from_slice(b"/BBox [");
        for side in self.bounds {
            put_number(&mut out, side);
        }
        out.extend_from_slice(b"] /XStep ");
        put_number(&mut out, self.step.0);
        out.extend_from_slice(b"/YStep ");
        put_number(&mut out, self.step.1);
        out.extend_from_slice(b"/Matrix [");
        let m = &self.matrix;
        for value in [m.a, m.b, m.c, m.d, m.e, m.f] {
            put_ratio(&mut out, value * POINTS);
        }
        out.extend_from_slice(b"] ");
        out
    }
}
