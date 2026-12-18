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
//! Bounds-checked reading of untrusted bytes (docs/plan.md §5).
//!
//! Every document parser reads through [`Reader`]. A read either returns the bytes asked for or an
//! [`Error`] naming where it stopped; nothing here indexes, slices or adds without a check, and
//! the crate carries the no-panic lint block that the gate verifies verbatim.
//!
//! Inner lengths are checked against what remains to read, never against the outer total: a
//! length field read from the input is untrusted until [`Reader::take`] accepts it.

use std::fmt;

mod exercise;
pub use exercise::exercise;

/// Why a read failed. Positions are byte offsets from the start of the reader's whole input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The input ended at `at` with `wanted` more bytes requested.
    UnexpectedEnd { at: usize, wanted: usize },
    /// A seek or sub-range named a position past the end of the input.
    OutOfRange { position: usize, len: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEnd { at, wanted } => {
                write!(f, "the input ended at byte {at} with {wanted} more wanted")
            }
            Self::OutOfRange { position, len } => {
                write!(f, "position {position} is past the end of {len} bytes")
            }
        }
    }
}

impl std::error::Error for Error {}

/// A cursor over a byte slice whose every read is checked.
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    /// A reader at the start of `data`.
    #[must_use]
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    /// The whole input, independent of the position.
    #[must_use]
    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    /// The offset of the next byte to read.
    #[must_use]
    pub fn position(&self) -> usize {
        self.position
    }

    /// The bytes not yet read.
    #[must_use]
    pub fn rest(&self) -> &'a [u8] {
        self.data.get(self.position..).unwrap_or_default()
    }

    /// How many bytes are not yet read.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.rest().len()
    }

    /// Whether every byte has been read.
    #[must_use]
    pub fn is_at_end(&self) -> bool {
        self.remaining() == 0
    }

    /// Moves to `position`, which may equal the length (the end) but not exceed it.
    ///
    /// # Errors
    /// [`Error::OutOfRange`] if `position` is past the end.
    pub fn seek(&mut self, position: usize) -> Result<(), Error> {
        if position > self.data.len() {
            return Err(Error::OutOfRange { position, len: self.data.len() });
        }
        self.position = position;
        Ok(())
    }

    /// The next byte, without consuming it.
    #[must_use]
    pub fn peek(&self) -> Option<u8> {
        self.rest().first().copied()
    }

    /// Consumes and returns the next `count` bytes.
    ///
    /// # Errors
    /// [`Error::UnexpectedEnd`] if fewer than `count` remain; the position is unchanged.
    pub fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let (taken, _) = self
            .rest()
            .split_at_checked(count)
            .ok_or(Error::UnexpectedEnd { at: self.position, wanted: count })?;
        // `count <= remaining`, so this cannot exceed the length.
        self.position = self.position.saturating_add(count);
        Ok(taken)
    }

    /// Consumes the next `count` bytes as a reader of their own, whose positions start at 0.
    ///
    /// # Errors
    /// [`Error::UnexpectedEnd`] if fewer than `count` remain; the position is unchanged.
    pub fn take_reader(&mut self, count: usize) -> Result<Reader<'a>, Error> {
        self.take(count).map(Reader::new)
    }

    /// Consumes `count` bytes.
    ///
    /// # Errors
    /// [`Error::UnexpectedEnd`] if fewer than `count` remain; the position is unchanged.
    pub fn skip(&mut self, count: usize) -> Result<(), Error> {
        self.take(count).map(|_| ())
    }

    /// Consumes `N` bytes as an array.
    ///
    /// # Errors
    /// [`Error::UnexpectedEnd`] if fewer than `N` remain; the position is unchanged.
    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let at = self.position;
        let bytes = self.take(N)?;
        bytes.try_into().map_err(|_ignored: std::array::TryFromSliceError| Error::UnexpectedEnd {
            at,
            wanted: N,
        })
    }

    /// Consumes one byte.
    ///
    /// # Errors
    /// [`Error::UnexpectedEnd`] at the end of the input.
    pub fn u8(&mut self) -> Result<u8, Error> {
        self.array::<1>().map(|[b]| b)
    }

    /// Consumes a big-endian `u16`.
    ///
    /// # Errors
    /// [`Error::UnexpectedEnd`] if fewer than 2 bytes remain.
    pub fn u16_be(&mut self) -> Result<u16, Error> {
        self.array().map(u16::from_be_bytes)
    }

    /// Consumes a big-endian `u32`.
    ///
    /// # Errors
    /// [`Error::UnexpectedEnd`] if fewer than 4 bytes remain.
    pub fn u32_be(&mut self) -> Result<u32, Error> {
        self.array().map(u32::from_be_bytes)
    }

    /// Consumes a little-endian `u16`.
    ///
    /// # Errors
    /// [`Error::UnexpectedEnd`] if fewer than 2 bytes remain.
    pub fn u16_le(&mut self) -> Result<u16, Error> {
        self.array().map(u16::from_le_bytes)
    }

    /// Consumes a little-endian `u32`.
    ///
    /// # Errors
    /// [`Error::UnexpectedEnd`] if fewer than 4 bytes remain.
    pub fn u32_le(&mut self) -> Result<u32, Error> {
        self.array().map(u32::from_le_bytes)
    }

    /// Consumes bytes while `keep` holds, returning them (possibly none).
    pub fn take_while(&mut self, mut keep: impl FnMut(u8) -> bool) -> &'a [u8] {
        let rest = self.rest();
        let count = rest.iter().position(|&b| !keep(b)).unwrap_or(rest.len());
        let (taken, _) = rest.split_at_checked(count).unwrap_or((rest, &[]));
        self.position = self.position.saturating_add(taken.len());
        taken
    }
}

/// The offset of the last occurrence of `needle` in `haystack`, if any. An empty needle is never
/// found. Used to find trailers from the end of a file.
#[must_use]
pub fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    haystack.windows(needle.len()).rposition(|window| window == needle)
}

/// The offset of the first occurrence of `needle` in `haystack`, if any. An empty needle is never
/// found.
#[must_use]
pub fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    haystack.windows(needle.len()).position(|window| window == needle)
}
