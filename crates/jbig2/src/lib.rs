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
//! JBIG2 images (ITU-T T.88) as PDF embeds them (ISO 32000-2 §7.4.7), for untrusted input: every
//! region, dictionary and coding of the standard but the colour extension and the 12-pixel
//! template, which no PDF producer writes.
//!
//! [`decode_metered`] gives packed rows, one bit a pixel, **1 for black** as the standard has it
//! (PDF wants the inverse: the caller's to make). Work is paid for before it is done, pixels and
//! symbols alike, and data that ends early or is damaged leaves the page as far as it was drawn,
//! with [`Image::complete`] false.

use std::fmt;

mod arith;
mod bitmap;
mod generic;
mod halftone;
mod huffman;
mod page;
mod symbols;
mod text;

pub use huffman::standard_tables_are_complete;

/// Caps on what a decode may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most pixels in one bitmap: the page, a region, a symbol, or a dictionary's strip.
    pub max_pixels: u64,
    /// The most bytes all the bitmaps together may take, over the whole decode.
    pub max_bytes: u64,
    /// The most work, in units of about a nanosecond.
    pub max_work: u64,
}

/// Why no image could be given, or why decoding stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The data breaks the standard's rules, or ends too soon.
    Corrupt(&'static str),
    /// Something the standard has and this decoder does not.
    Unsupported(&'static str),
    /// Larger than the [`Limits`] allow.
    TooLarge,
    /// More work than [`Limits::max_work`] allows.
    WorkLimit,
    /// Memory could not be had.
    OutOfMemory,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Corrupt(what) => write!(f, "damaged JBIG2 data: {what}"),
            Self::Unsupported(what) => write!(f, "JBIG2 not decoded here: {what}"),
            Self::TooLarge => f.write_str("a JBIG2 image larger than the limits allow"),
            Self::WorkLimit => f.write_str("the JBIG2 image needs more work than allowed"),
            Self::OutOfMemory => f.write_str("no memory for the JBIG2 image"),
        }
    }
}

impl std::error::Error for Error {}

/// A decoded page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Bytes a row: the width in bits, rounded up.
    pub stride: usize,
    /// 1 for black, most significant bit first; the bits past the width are 0.
    pub data: Vec<u8>,
    /// Nothing was damaged or left out.
    pub complete: bool,
}

/// Decodes the page in `data`, whose shared segments are in `globals` (empty for none), into an
/// image `width × height` pixels, adding the work done to `work` whether it succeeds or fails.
///
/// # Errors
/// [`Error::WorkLimit`], [`Error::OutOfMemory`] and [`Error::TooLarge`] whenever they are met; any
/// other only when there is no page to show. Once there is, a damaged segment costs itself and what
/// builds on it, and the page comes back with the rest.
pub fn decode_metered(
    globals: &[u8],
    data: &[u8],
    width: u32,
    height: u32,
    limits: Limits,
    work: &mut u64,
) -> Result<Image, Error> {
    let mut meter = Meter { limits, spent: 0, bytes: 0 };
    let result = page::decode(globals, data, width, height, &mut meter);
    *work = work.saturating_add(meter.spent);
    result
}

/// What the decode has taken so far.
#[derive(Debug)]
pub(crate) struct Meter {
    limits: Limits,
    spent: u64,
    bytes: u64,
}

impl Meter {
    /// Pays for `units` of work about to be done.
    #[inline]
    pub(crate) fn spend(&mut self, units: u64) -> Result<(), Error> {
        self.spent = self.spent.saturating_add(units);
        if self.spent > self.limits.max_work { Err(Error::WorkLimit) } else { Ok(()) }
    }

    pub(crate) fn remaining(&self) -> u64 {
        self.limits.max_work.saturating_sub(self.spent)
    }

    /// Counts a bitmap about to be made. One with no rows, or none across, is as large as its other
    /// side: a decoder works by rows as wide as the bitmap whether there are any or not.
    pub(crate) fn bitmap(&mut self, width: u32, height: u32, bytes: u64) -> Result<(), Error> {
        let pixels = u64::from(width.max(1)).saturating_mul(u64::from(height.max(1)));
        self.bytes = self.bytes.saturating_add(bytes).saturating_add(BITMAP_BYTES);
        if pixels > self.limits.max_pixels || self.bytes > self.limits.max_bytes {
            return Err(Error::TooLarge);
        }
        self.spend((bytes / BYTES_PER_WORK).saturating_add(BITMAP_WORK))
    }

    /// Pays for `bytes` cleared to work in, which must fit beside what is counted already.
    pub(crate) fn scratch(&mut self, bytes: usize) -> Result<(), Error> {
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        if self.bytes.saturating_add(bytes) > self.limits.max_bytes {
            return Err(Error::TooLarge);
        }
        self.spend(bytes / BYTES_PER_WORK)
    }

    /// Counts `bytes` a segment leaves for later ones, besides its bitmaps, which count
    /// themselves.
    pub(crate) fn keep(&mut self, bytes: u64) -> Result<(), Error> {
        self.bytes = self.bytes.saturating_add(bytes).saturating_add(KEPT_BYTES);
        if self.bytes > self.limits.max_bytes { Err(Error::TooLarge) } else { Ok(()) }
    }

    pub(crate) fn max_pixels(&self) -> u64 {
        self.limits.max_pixels
    }
}

/// Bytes anything kept takes besides what it holds: its place in the map, and its lists' own.
const KEPT_BYTES: u64 = 128;
/// Bytes cleared to a unit of work.
const BYTES_PER_WORK: u64 = 16;
/// Work to make a bitmap, however small: an allocation, and its place in a dictionary.
const BITMAP_WORK: u64 = 100;
/// Bytes a bitmap takes besides its pixels: its own fields, those that share it, and two
/// allocations' own.
const BITMAP_BYTES: u64 = 128;
