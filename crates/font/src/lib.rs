#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::string_slice,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]
#![forbid(unsafe_code)]
//! Font programs from documents (docs/plan.md §4, M4): glyph outlines, character maps and
//! metrics from TrueType, CFF and Type 1 data, every byte of which is hostile.
//!
//! - Reading goes through `mainsheet_bytes::Reader`: a field past the end is an error, never a
//!   panic; counts and offsets are checked against what is there before anything is allocated.
//! - Work is metered: every point, operator and component draws on a [`Fuel`] the caller funds
//!   from the page's budget, so no glyph can cost more than the page allows.
//! - Recursion is bounded by explicit depth limits (composite glyphs, subroutines).
//! - No hinting: outlines are taken as designed (docs/plan.md §5: no bytecode VM).

pub mod cff;
pub mod encoding;
pub mod opentype;
mod tables;
pub mod truetype;
pub mod type1;

use std::fmt;

/// A point in font units (or, for Type 3 and after scaling, any user space).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    #[must_use]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// One step of an outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Op {
    MoveTo(Point),
    LineTo(Point),
    /// A quadratic Bézier (TrueType): control point, end.
    QuadTo(Point, Point),
    /// A cubic Bézier (CFF, Type 1): two control points, end.
    CurveTo(Point, Point, Point),
    Close,
}

/// A glyph's outline, in font units; filled with the non-zero rule.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outline {
    pub ops: Vec<Op>,
}

/// Why a font or a glyph could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The data ended, or an offset or count points outside it.
    Truncated,
    /// A required table or structure is missing or malformed.
    Malformed,
    /// A kind of font program or table this reader does not handle.
    Unsupported,
    /// Nested deeper than allowed (composite glyphs, subroutines).
    TooDeep,
    /// The fuel ran out.
    Exhausted,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Truncated => "the font data is truncated",
            Self::Malformed => "the font data is malformed",
            Self::Unsupported => "a font format this reader does not handle",
            Self::TooDeep => "the font nests deeper than allowed",
            Self::Exhausted => "the work allowed for the font ran out",
        })
    }
}

impl std::error::Error for Error {}

impl From<mainsheet_bytes::Error> for Error {
    fn from(_e: mainsheet_bytes::Error) -> Self {
        Self::Truncated
    }
}

/// Operations of one outline. The most detailed glyphs have some ten thousand; and what an operation is held in, 56 bytes,
/// is far more than the byte or two that can ask for it.
pub(crate) const MAX_OPS: usize = 1 << 18;

/// Work a font may still do, in units of about one point or operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fuel {
    left: u64,
}

impl Fuel {
    #[must_use]
    pub const fn new(units: u64) -> Self {
        Self { left: units }
    }

    /// Draws `units`.
    ///
    /// # Errors
    /// [`Error::Exhausted`] if fewer were left (which empties it).
    pub fn spend(&mut self, units: u64) -> Result<(), Error> {
        if let Some(left) = self.left.checked_sub(units) {
            self.left = left;
            Ok(())
        } else {
            self.left = 0;
            Err(Error::Exhausted)
        }
    }

    /// Draws one unit per item of `count`.
    ///
    /// # Errors
    /// [`Error::Exhausted`].
    pub fn spend_usize(&mut self, count: usize) -> Result<(), Error> {
        self.spend(u64::try_from(count).unwrap_or(u64::MAX))
    }

    #[must_use]
    pub fn remaining(&self) -> u64 {
        self.left
    }
}
