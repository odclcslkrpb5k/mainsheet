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
//! Brotli (RFC 7932), written for untrusted input.
//!
//! - Output is capped by the caller's `limit`; a stream that would exceed it stops there.
//! - A broken stream keeps everything decoded before the break, and [`Decoded::problem`] says why it stopped.
//! - Work is metered ([`decode_metered`]): a code of one symbol takes no bits, so a stream can ask for much work
//!   with little input. Whatever the bytes read and written do not account for is charged before it is done.
//! - Memory grows with what is written, never by what a header says: neither the window nor a meta-block's
//!   length is taken at its word. It is reserved fallibly.
//! - The static dictionary is read-only data that nothing reads until a stream refers to a word.
//!
//! What follows the end of the stream is not looked at. Large windows (an extension of `google/brotli`, not of the
//! RFC) are refused.

mod bits;
mod meta;
mod output;
mod prefix;
#[rustfmt::skip]
mod tables;

use std::fmt;

/// Why decoding stopped before a clean end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The input ended inside the stream.
    Truncated,
    /// The window's size is written in a way that the RFC leaves out, as large windows are.
    BadWindow,
    /// A meta-block's length is not in its shortest form, or its reserved bit is set.
    BadLength,
    /// Bits left over in a byte are not 0.
    BadPadding,
    /// The description of a prefix code: too many codes or too few, or a symbol that its alphabet has not, or
    /// has twice.
    BadCode,
    /// A context map with more entries than it has room for.
    BadContextMap,
    /// A distance of 0, or less.
    BadDistance,
    /// A reference to a word that the static dictionary has not.
    BadWord,
    /// A command that writes more than its meta-block has left.
    TooLong,
    /// The output reached the caller's limit.
    OutputLimit { limit: usize },
    /// Memory for the output, or for the tables of a meta-block, could not be reserved.
    AllocationFailed,
    /// The stream costs more work than the caller allows ([`decode_metered`]).
    WorkLimit,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("the compressed data ended early"),
            Self::BadWindow => f.write_str("the size of the window is invalid, or too large"),
            Self::BadLength => f.write_str("the length of a meta-block is invalid"),
            Self::BadPadding => f.write_str("bits that fill a byte are not zero"),
            Self::BadCode => f.write_str("the description of a prefix code is invalid"),
            Self::BadContextMap => f.write_str("a context map is too long"),
            Self::BadDistance => f.write_str("a distance that is not positive"),
            Self::BadWord => f.write_str("a word that the static dictionary does not have"),
            Self::TooLong => f.write_str("a command writes more than its meta-block holds"),
            Self::OutputLimit { limit } => write!(f, "the output reached its limit of {limit}"),
            Self::AllocationFailed => f.write_str("memory for the output could not be reserved"),
            Self::WorkLimit => f.write_str("the stream costs more work than allowed"),
        }
    }
}

impl std::error::Error for Error {}

/// The output of a decode: every byte decoded, and why decoding stopped early, if it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    pub data: Vec<u8>,
    pub problem: Option<Error>,
}

/// Decodes a Brotli stream, keeping at most `limit` bytes of output.
#[must_use]
pub fn decode(input: &[u8], limit: usize) -> Decoded {
    decode_metered(input, limit, u64::MAX, &mut 0)
}

/// [`decode`], charging work in units of about a nanosecond, before it is done, against `max_work`, and adding
/// what was charged to `work` whatever the outcome. Past the allowance it stops with [`Error::WorkLimit`], keeping
/// what it decoded. The bytes read and written are the caller's to pay for: charged are the tables of prefix codes,
/// context maps, and each command, block and word.
#[must_use]
pub fn decode_metered(input: &[u8], limit: usize, max_work: u64, work: &mut u64) -> Decoded {
    let mut decoder = meta::Decoder::new(input, limit, max_work);
    let problem = decoder.run().err();
    let (data, spent) = decoder.finish();
    *work = work.saturating_add(spent);
    Decoded { data, problem }
}

/// The work done, and what is allowed.
struct Meter {
    spent: u64,
    max: u64,
}

impl Meter {
    #[inline]
    fn charge(&mut self, units: u64) -> Result<(), Error> {
        let spent = self.spent.saturating_add(units);
        if spent > self.max {
            return Err(Error::WorkLimit);
        }
        self.spent = spent;
        Ok(())
    }
}
