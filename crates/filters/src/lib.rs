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
//! PDF stream filters (ISO 32000-2 §7.4) for untrusted input (docs/plan.md §5).
//!
//! Each decoder caps its output at the caller's `limit`, keeps everything decoded before a
//! problem, and reports the problem in [`Decoded::problem`]. Image-only filters (DCT, JPX, JBIG2)
//! are not here, and report [`Error::Unsupported`]; `CCITTFax`, whose output is plain rows of
//! bits, is.

use std::fmt;

mod ascii;
mod fax;
mod predictor;
mod run_length;

pub use fax::Fax;
pub use predictor::Predictor;

/// A stream filter, by its PDF name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    Flate,
    Brotli,
    Lzw,
    Ascii85,
    AsciiHex,
    RunLength,
    CcittFax,
    /// A filter this crate does not decode (DCT, JPX, JBIG2, Crypt, or unknown).
    Other,
}

impl Filter {
    /// The filter a PDF name (without the slash) names, long or abbreviated (§8.9.7).
    #[must_use]
    pub fn from_name(name: &[u8]) -> Self {
        match name {
            b"FlateDecode" | b"Fl" => Self::Flate,
            // Not in ISO 32000-2: the extension that the PDF Association is preparing.
            b"BrotliDecode" => Self::Brotli,
            b"LZWDecode" | b"LZW" => Self::Lzw,
            b"ASCII85Decode" | b"A85" => Self::Ascii85,
            b"ASCIIHexDecode" | b"AHx" => Self::AsciiHex,
            b"RunLengthDecode" | b"RL" => Self::RunLength,
            b"CCITTFaxDecode" | b"CCF" => Self::CcittFax,
            _ => Self::Other,
        }
    }
}

/// A filter's parameters (`/DecodeParms`), as far as these filters use them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Params {
    /// Flate, Brotli and LZW only.
    pub predictor: Option<Predictor>,
    /// LZW only: code widths grow one code early (the default, 1).
    pub early_change: bool,
    /// `CCITTFax` only.
    pub fax: Fax,
}

impl Default for Params {
    fn default() -> Self {
        Self { predictor: None, early_change: true, fax: Fax::default() }
    }
}

/// Why decoding stopped before a clean end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Flate(paranoid_inflate::Error),
    Brotli(mainsheet_brotli::Error),
    /// The input ended without its end-of-data marker; everything before it was kept.
    MissingEnd,
    /// A byte that the encoding does not allow.
    BadInput {
        at: usize,
    },
    /// An LZW code that names no table entry.
    BadCode {
        at: usize,
    },
    /// The output reached the caller's limit.
    OutputLimit {
        limit: usize,
    },
    /// Memory for the output could not be reserved.
    AllocationFailed,
    /// Predictor parameters that describe no valid row (zero columns, an unsupported bit depth).
    BadPredictor,
    /// A row filter type outside 0..=4 in PNG-predicted data.
    BadRowFilter {
        row: usize,
    },
    /// Image data (fax, JBIG2) that is damaged or ends early; what it gave was kept.
    DamagedImage,
    /// The filter is not one this crate decodes.
    Unsupported,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Flate(e) => write!(f, "flate: {e}"),
            Self::Brotli(e) => write!(f, "brotli: {e}"),
            Self::MissingEnd => f.write_str("the data ended without its end marker"),
            Self::BadInput { at } => write!(f, "an invalid byte at {at}"),
            Self::BadCode { at } => write!(f, "an invalid LZW code at bit {at}"),
            Self::OutputLimit { limit } => write!(f, "the output reached its limit of {limit}"),
            Self::AllocationFailed => f.write_str("memory for the output could not be reserved"),
            Self::BadPredictor => f.write_str("invalid predictor parameters"),
            Self::BadRowFilter { row } => write!(f, "an invalid PNG row filter in row {row}"),
            Self::DamagedImage => f.write_str("damaged image data"),
            Self::Unsupported => f.write_str("a filter this decoder does not handle"),
        }
    }
}

impl std::error::Error for Error {}

/// Decoded bytes, and why decoding stopped early, if it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    pub data: Vec<u8>,
    pub problem: Option<Error>,
}

impl Decoded {
    fn new(data: Vec<u8>, problem: Option<Error>) -> Self {
        Self { data, problem }
    }
}

/// Decodes `input` through one filter, with its parameters, keeping at most `limit` bytes.
#[must_use]
pub fn decode(filter: Filter, params: &Params, input: &[u8], limit: usize) -> Decoded {
    decode_metered(filter, params, input, limit, u64::MAX, &mut 0)
}

/// [`decode`], with Flate's deflate blocks charged as they are read against `max_work` and added
/// to `work` (paranoid-inflate's meter: an empty dynamic block is about 11 bytes and three table
/// builds, some 50 times an ordinary byte's cost), as Brotli's codes and commands are, and fax data's rows and bits likewise (a row
/// can be one bit). The bytes read and written are the caller's to
/// charge. Past the allowance, Flate and Brotli stop with their own `WorkLimit`, and fax
/// data with [`Error::OutputLimit`].
#[must_use]
pub fn decode_metered(
    filter: Filter,
    params: &Params,
    input: &[u8],
    limit: usize,
    max_work: u64,
    work: &mut u64,
) -> Decoded {
    let decoded = match filter {
        Filter::Flate => {
            let out = paranoid_inflate::zlib_metered(input, limit, max_work, work);
            // A wrong checksum over complete data is common in real files and harmless here.
            let problem = match out.problem {
                Some(paranoid_inflate::Error::ChecksumMismatch { .. }) | None => None,
                Some(e) => Some(Error::Flate(e)),
            };
            Decoded::new(out.data, problem)
        }
        Filter::Brotli => {
            let out = mainsheet_brotli::decode_metered(input, limit, max_work, work);
            Decoded::new(out.data, out.problem.map(Error::Brotli))
        }
        Filter::Lzw => {
            let variant = paranoid_lzw::Variant::pdf(params.early_change);
            let out = paranoid_lzw::decode(input, variant, limit);
            let problem = out.problem.map(|e| match e {
                paranoid_lzw::Error::MissingEnd => Error::MissingEnd,
                paranoid_lzw::Error::BadCode { at } => Error::BadCode { at },
                paranoid_lzw::Error::OutputLimit { limit } => Error::OutputLimit { limit },
                paranoid_lzw::Error::AllocationFailed => Error::AllocationFailed,
            });
            Decoded::new(out.data, problem)
        }
        Filter::Ascii85 => ascii::decode_85(input, limit),
        Filter::AsciiHex => ascii::decode_hex(input, limit),
        Filter::RunLength => run_length::decode(input, limit),
        Filter::CcittFax => params.fax.decode(input, limit, max_work, work),
        Filter::Other => return Decoded::new(Vec::new(), Some(Error::Unsupported)),
    };
    match (filter, params.predictor) {
        (Filter::Flate | Filter::Brotli | Filter::Lzw, Some(predictor)) => {
            let mut out = predictor.undo(&decoded.data);
            out.problem = decoded.problem.or(out.problem);
            out
        }
        _ => decoded,
    }
}

/// An output buffer that never grows past `limit` and reserves without aborting.
pub(crate) struct Output {
    pub(crate) data: Vec<u8>,
    limit: usize,
}

impl Output {
    pub(crate) fn new(limit: usize) -> Self {
        Self { data: Vec::new(), limit }
    }

    /// Room for `n` more bytes, or why not.
    pub(crate) fn reserve(&mut self, n: usize) -> Result<(), Error> {
        let wanted =
            self.data.len().checked_add(n).ok_or(Error::OutputLimit { limit: self.limit })?;
        if wanted > self.limit {
            return Err(Error::OutputLimit { limit: self.limit });
        }
        if wanted > self.data.capacity() {
            let target =
                wanted.max(self.data.capacity().saturating_mul(2)).max(1024).min(self.limit);
            let extra = target.saturating_sub(self.data.len());
            self.data.try_reserve(extra).map_err(|_ignored| Error::AllocationFailed)?;
        }
        Ok(())
    }

    pub(crate) fn push(&mut self, byte: u8) -> Result<(), Error> {
        self.reserve(1)?;
        self.data.push(byte);
        Ok(())
    }

    /// Appends as much of `bytes` as the limit allows; an error if not all of it fit.
    pub(crate) fn extend(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let room = self.limit.saturating_sub(self.data.len());
        let fits = bytes.get(..room).unwrap_or(bytes);
        self.reserve(fits.len())?;
        self.data.extend_from_slice(fits);
        if fits.len() < bytes.len() {
            Err(Error::OutputLimit { limit: self.limit })
        } else {
            Ok(())
        }
    }

    pub(crate) fn finish(self, problem: Option<Error>) -> Decoded {
        Decoded::new(self.data, problem)
    }
}
