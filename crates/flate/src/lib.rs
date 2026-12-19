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
//! Inflate (RFC 1951) and the zlib wrapper (RFC 1950), written for untrusted input
//! (docs/plan.md §3, §5).
//!
//! - Output is capped by the caller's `limit`; a stream that would exceed it stops there.
//! - A broken stream keeps everything decoded before the break: PDF streams are often truncated
//!   or carry a wrong checksum, and readers show what decodes. [`Decoded::problem`] says why it
//!   stopped, if it did not end cleanly.
//! - Memory is reserved with `try_reserve`, so an allocation failure is an error, not an abort.
//!
//! Huffman codes of up to 9 bits are decoded through a 512-entry table; longer ones canonically,
//! bit by bit. Table building is cheap and fixed in cost, so no stream can buy work out of
//! proportion to its size.

use std::fmt;

/// Why decoding stopped before a clean end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The input ended inside the stream.
    Truncated,
    /// A block header named block type 3, which does not exist.
    BadBlockType,
    /// A stored block's length and its complement disagree.
    StoredLengthMismatch,
    /// The code lengths describe no valid Huffman code (over-subscribed, or a repeat with
    /// nothing to repeat, or more lengths than symbols).
    BadCodeLengths,
    /// The input holds a bit pattern that no symbol has, or a symbol outside the alphabet.
    BadSymbol,
    /// A back-reference reaches before the start of the output.
    DistanceTooFar { distance: usize, available: usize },
    /// The output reached the caller's limit.
    OutputLimit { limit: usize },
    /// Memory for the output could not be reserved.
    AllocationFailed,
    /// The zlib header is not one (wrong method, window or check bits).
    BadZlibHeader,
    /// The zlib stream needs a preset dictionary, which PDF never supplies.
    PresetDictionary,
    /// The zlib checksum of the output does not match the stream's.
    ChecksumMismatch { expected: u32, computed: u32 },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("the compressed data ended early"),
            Self::BadBlockType => f.write_str("a block of the reserved type 3"),
            Self::StoredLengthMismatch => f.write_str("a stored block's length check failed"),
            Self::BadCodeLengths => f.write_str("the Huffman code lengths are invalid"),
            Self::BadSymbol => f.write_str("a code that names no symbol"),
            Self::DistanceTooFar { distance, available } => {
                write!(f, "a back-reference of {distance} with only {available} bytes before it")
            }
            Self::OutputLimit { limit } => write!(f, "the output reached its limit of {limit}"),
            Self::AllocationFailed => f.write_str("memory for the output could not be reserved"),
            Self::BadZlibHeader => f.write_str("the zlib header is invalid"),
            Self::PresetDictionary => f.write_str("the zlib stream needs a preset dictionary"),
            Self::ChecksumMismatch { expected, computed } => {
                write!(f, "the Adler-32 checksum is {computed:08x}, not {expected:08x}")
            }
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

/// Inflates a raw deflate stream (no zlib header), keeping at most `limit` bytes of output.
#[must_use]
pub fn inflate(input: &[u8], limit: usize) -> Decoded {
    let mut inflater = Inflater::new(input, limit);
    let problem = inflater.run().err();
    Decoded { data: inflater.out, problem }
}

/// Inflates a zlib stream, keeping at most `limit` bytes of output, and checks its Adler-32.
///
/// A stream whose two header bytes are not a zlib header is inflated as raw deflate, as other
/// PDF readers do; if that fails too, the problem reported is [`Error::BadZlibHeader`].
#[must_use]
pub fn zlib(input: &[u8], limit: usize) -> Decoded {
    let header = input.get(..2).and_then(|h| <[u8; 2]>::try_from(h).ok());
    let Some([cmf, flg]) = header else {
        return Decoded { data: Vec::new(), problem: Some(Error::Truncated) };
    };
    let check = u16::from(cmf).wrapping_mul(256).wrapping_add(u16::from(flg));
    let is_zlib = cmf & 0x0f == 8 && cmf >> 4 <= 7 && check % 31 == 0;
    if !is_zlib {
        let raw = inflate(input, limit);
        return match raw.problem {
            None => raw,
            Some(_) => Decoded { data: raw.data, problem: Some(Error::BadZlibHeader) },
        };
    }
    if flg & 0x20 != 0 {
        return Decoded { data: Vec::new(), problem: Some(Error::PresetDictionary) };
    }
    let body = input.get(2..).unwrap_or_default();
    let mut inflater = Inflater::new(body, limit);
    if let Err(problem) = inflater.run() {
        return Decoded { data: inflater.out, problem: Some(problem) };
    }
    let end = inflater.bits.byte_position();
    let trailer =
        body.get(end..).and_then(|t| t.get(..4)).and_then(|t| <[u8; 4]>::try_from(t).ok());
    let problem = match trailer {
        None => Some(Error::Truncated),
        Some(bytes) => {
            let expected = u32::from_be_bytes(bytes);
            let computed = adler32(&inflater.out);
            (expected != computed).then_some(Error::ChecksumMismatch { expected, computed })
        }
    };
    Decoded { data: inflater.out, problem }
}

/// Adler-32 (RFC 1950) of `data`.
#[must_use]
pub fn adler32(data: &[u8]) -> u32 {
    // Adler-32's modulus, fixed by RFC 1950: the largest prime below 2^16.
    const MOD: u32 = 65521;
    // 5552 bytes is the most that can be summed before the 32-bit sums could overflow.
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a = a.wrapping_add(u32::from(byte));
            b = b.wrapping_add(a);
        }
        a %= MOD;
        b %= MOD;
    }
    b.wrapping_shl(16) | a
}

/// LSB-first bit reader over the input.
struct Bits<'a> {
    input: &'a [u8],
    /// The next input byte not yet in `buf`.
    pos: usize,
    buf: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    fn new(input: &'a [u8]) -> Self {
        Self { input, pos: 0, buf: 0, count: 0 }
    }

    fn refill(&mut self) {
        while self.count <= 56 {
            let Some(&byte) = self.input.get(self.pos) else { break };
            self.buf |= u64::from(byte).wrapping_shl(self.count);
            // Bounded: count <= 56 here, and pos < input.len().
            self.count = self.count.saturating_add(8);
            self.pos = self.pos.saturating_add(1);
        }
    }

    /// The next `n` (<= 32) bits, consumed.
    fn take(&mut self, n: u32) -> Result<u32, Error> {
        if self.count < n {
            self.refill();
            if self.count < n {
                return Err(Error::Truncated);
            }
        }
        let mask = 1u64.wrapping_shl(n).wrapping_sub(1);
        let value = u32::try_from(self.buf & mask).map_err(|_ignored| Error::BadSymbol)?;
        self.consume(n);
        Ok(value)
    }

    fn consume(&mut self, n: u32) {
        self.buf = self.buf.checked_shr(n).unwrap_or(0);
        self.count = self.count.saturating_sub(n);
    }

    /// Up to 15 bits of lookahead, zero-padded past the end, and how many of them are real.
    fn peek15(&mut self) -> (usize, u32) {
        if self.count < 15 {
            self.refill();
        }
        let bits = usize::try_from(self.buf & 0x7fff).unwrap_or(0);
        (bits, self.count.min(15))
    }

    /// Drops the bits up to the next byte boundary and returns any whole bytes still buffered
    /// to the input, so byte-aligned reads continue from `pos`.
    fn align_to_byte(&mut self) {
        let partial = self.count % 8;
        self.consume(partial);
        let whole = usize::try_from(self.count / 8).unwrap_or(0);
        self.pos = self.pos.saturating_sub(whole);
        self.buf = 0;
        self.count = 0;
    }

    /// The position of the first byte not consumed by a byte-aligned reader.
    fn byte_position(&self) -> usize {
        let buffered = usize::try_from(self.count / 8).unwrap_or(0);
        self.pos.saturating_sub(buffered)
    }
}

/// A Huffman decoding table. Codes of up to [`FAST_BITS`] bits are found in one step through a
/// 2^9-entry table indexed by the next input bits (LSB-first); an entry holds
/// `(symbol << 4) | length`, or 0 for a longer code or no code. Longer codes, rare in practice,
/// are decoded canonically, one bit at a time, from the counts of codes per length.
///
/// Building a table costs about 800 steps however the lengths are chosen, so a stream that is
/// nothing but empty dynamic blocks costs work in proportion to its size, never more.
struct Table {
    fast: [u16; FAST_SIZE],
    /// How many codes have each length, 0..=15.
    count: [u16; 16],
    /// Symbols in canonical order: by code length, then by symbol.
    symbols: Vec<u16>,
}

// Codes of up to 9 bits decode in one table step (zlib uses the same root size): the commonest
// literal and length codes are the short ones, and 512 two-byte entries stay in L1 cache.
const FAST_BITS: u32 = 9;
const FAST_SIZE: usize = 1 << FAST_BITS;
// The longest Huffman code DEFLATE allows (RFC 1951 §3.2.7).
const MAX_BITS: u32 = 15;

impl Table {
    /// Builds the canonical Huffman code for `lengths` (RFC 1951 §3.2.2). Incomplete codes are
    /// allowed (the spec permits them, e.g. a single distance code); a pattern no symbol has
    /// fails as [`Error::BadSymbol`] if it ever appears. Over-subscribed codes are refused.
    fn build(lengths: &[u8]) -> Result<Self, Error> {
        let mut count = [0u16; 16];
        for &len in lengths {
            let slot = count.get_mut(usize::from(len)).ok_or(Error::BadCodeLengths)?;
            *slot = slot.checked_add(1).ok_or(Error::BadCodeLengths)?;
        }
        if let Some(zero) = count.get_mut(0) {
            *zero = 0;
        }
        // Over-subscription: the code space left must never go negative.
        let mut left: i64 = 1;
        for len in 1..16usize {
            left = left.checked_mul(2).ok_or(Error::BadCodeLengths)?;
            left = left
                .checked_sub(i64::from(count.get(len).copied().unwrap_or(0)))
                .ok_or(Error::BadCodeLengths)?;
            if left < 0 {
                return Err(Error::BadCodeLengths);
            }
        }
        // Canonical order, and each length's first code.
        let mut offsets = [0usize; 16];
        let mut next = [0u32; 16];
        let mut code = 0u32;
        let mut offset = 0usize;
        for len in 1..16usize {
            let previous = u32::from(count.get(len.saturating_sub(1)).copied().unwrap_or(0));
            code = code
                .checked_add(previous)
                .and_then(|c| c.checked_mul(2))
                .ok_or(Error::BadCodeLengths)?;
            if let Some(slot) = next.get_mut(len) {
                *slot = code;
            }
            if let Some(slot) = offsets.get_mut(len) {
                *slot = offset;
            }
            offset = offset.saturating_add(usize::from(count.get(len).copied().unwrap_or(0)));
        }
        let mut symbols = Vec::new();
        symbols.try_reserve_exact(offset).map_err(|_ignored| Error::AllocationFailed)?;
        symbols.resize(offset, 0u16);
        let mut fast = [0u16; FAST_SIZE];
        for (symbol, &len) in lengths.iter().enumerate() {
            if len == 0 {
                continue;
            }
            let symbol = u16::try_from(symbol).map_err(|_ignored| Error::BadCodeLengths)?;
            let at = offsets.get_mut(usize::from(len)).ok_or(Error::BadCodeLengths)?;
            *symbols.get_mut(*at).ok_or(Error::BadCodeLengths)? = symbol;
            *at = at.saturating_add(1);
            let slot = next.get_mut(usize::from(len)).ok_or(Error::BadCodeLengths)?;
            let code = *slot;
            *slot = code.checked_add(1).ok_or(Error::BadCodeLengths)?;
            let bits = u32::from(len);
            if bits > FAST_BITS {
                continue;
            }
            let reversed = code.reverse_bits().checked_shr(32u32.saturating_sub(bits)).unwrap_or(0);
            let entry =
                symbol.checked_shl(4).map(|s| s | u16::from(len)).ok_or(Error::BadCodeLengths)?;
            let step = 1usize.checked_shl(bits).ok_or(Error::BadCodeLengths)?;
            let start = usize::try_from(reversed).map_err(|_ignored| Error::BadCodeLengths)?;
            for slot in fast.iter_mut().skip(start).step_by(step) {
                *slot = entry;
            }
        }
        Ok(Self { fast, count, symbols })
    }

    fn decode(&self, bits: &mut Bits<'_>) -> Result<usize, Error> {
        let (lookahead, available) = bits.peek15();
        let entry = self.fast.get(lookahead & (FAST_SIZE - 1)).copied().unwrap_or(0);
        let len = u32::from(entry & 0x0f);
        if entry != 0 && len <= available {
            bits.consume(len);
            return Ok(usize::from(entry >> 4));
        }
        // Canonical decoding (as in zlib's puff): the code's bits arrive most significant first.
        let mut code = 0u32;
        let mut first = 0u32;
        let mut index = 0usize;
        for len in 1..=MAX_BITS {
            if len > available {
                return Err(Error::Truncated);
            }
            let bit = u32::try_from(lookahead.checked_shr(len.saturating_sub(1)).unwrap_or(0) & 1)
                .unwrap_or(0);
            code |= bit;
            let count =
                u32::from(self.count.get(usize::try_from(len).unwrap_or(0)).copied().unwrap_or(0));
            if let Some(position) = code.checked_sub(first).filter(|&p| p < count) {
                let at = index.saturating_add(usize::try_from(position).unwrap_or(usize::MAX));
                let symbol = self.symbols.get(at).copied().ok_or(Error::BadSymbol)?;
                bits.consume(len);
                return Ok(usize::from(symbol));
            }
            index = index.saturating_add(usize::try_from(count).unwrap_or(0));
            first = first.saturating_add(count).wrapping_shl(1);
            code = code.wrapping_shl(1);
        }
        Err(Error::BadSymbol)
    }
}

/// Base lengths and extra bits for length symbols 257..=285.
const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] =
    [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
/// Base distances and extra bits for distance symbols 0..=29.
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order in which code-length code lengths are stored (RFC 1951 §3.2.7).
const CODE_LENGTH_ORDER: [usize; 19] =
    [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

struct Inflater<'a> {
    bits: Bits<'a>,
    out: Vec<u8>,
    limit: usize,
    /// The fixed-code tables, built at most once per stream.
    fixed: Option<(Table, Table)>,
}

impl<'a> Inflater<'a> {
    fn new(input: &'a [u8], limit: usize) -> Self {
        Self { bits: Bits::new(input), out: Vec::new(), limit, fixed: None }
    }

    fn run(&mut self) -> Result<(), Error> {
        loop {
            let last = self.bits.take(1)? == 1;
            match self.bits.take(2)? {
                0 => self.stored()?,
                1 => self.fixed()?,
                2 => self.dynamic()?,
                _ => return Err(Error::BadBlockType),
            }
            if last {
                return Ok(());
            }
        }
    }

    /// Room for `n` more bytes within the limit, reserved without aborting.
    fn reserve(&mut self, n: usize) -> Result<(), Error> {
        let wanted =
            self.out.len().checked_add(n).ok_or(Error::OutputLimit { limit: self.limit })?;
        if wanted > self.limit {
            return Err(Error::OutputLimit { limit: self.limit });
        }
        if wanted > self.out.capacity() {
            // Grow geometrically, never past the limit.
            let target =
                wanted.max(self.out.capacity().saturating_mul(2)).max(4096).min(self.limit);
            let extra = target.saturating_sub(self.out.len());
            self.out.try_reserve(extra).map_err(|_ignored| Error::AllocationFailed)?;
        }
        Ok(())
    }

    fn stored(&mut self) -> Result<(), Error> {
        self.bits.align_to_byte();
        let header = self.bits.input.get(self.bits.pos..).and_then(|r| r.get(..4));
        let Some(&[l0, l1, n0, n1]) = header else { return Err(Error::Truncated) };
        let len = u16::from_le_bytes([l0, l1]);
        if len != !u16::from_le_bytes([n0, n1]) {
            return Err(Error::StoredLengthMismatch);
        }
        let start = self.bits.pos.saturating_add(4);
        let len = usize::from(len);
        let available = self.bits.input.get(start..).unwrap_or_default();
        let take = len.min(available.len());
        let room = self.limit.saturating_sub(self.out.len());
        let copy = take.min(room);
        self.reserve(copy)?;
        self.out.extend_from_slice(available.get(..copy).unwrap_or_default());
        self.bits.pos = start.saturating_add(copy);
        if copy < take {
            return Err(Error::OutputLimit { limit: self.limit });
        }
        if take < len {
            return Err(Error::Truncated);
        }
        Ok(())
    }

    fn fixed(&mut self) -> Result<(), Error> {
        let tables = if let Some(tables) = self.fixed.take() {
            tables
        } else {
            let mut lengths = [0u8; 288];
            for (symbol, len) in lengths.iter_mut().enumerate() {
                *len = match symbol {
                    144..=255 => 9,
                    256..=279 => 7,
                    _ => 8,
                };
            }
            (Table::build(&lengths)?, Table::build(&[5u8; 30])?)
        };
        let result = self.codes(&tables.0, &tables.1);
        self.fixed = Some(tables);
        result
    }

    fn dynamic(&mut self) -> Result<(), Error> {
        let literal_count = usize::try_from(self.bits.take(5)?).unwrap_or(0).saturating_add(257);
        let distance_count = usize::try_from(self.bits.take(5)?).unwrap_or(0).saturating_add(1);
        let code_length_count = usize::try_from(self.bits.take(4)?).unwrap_or(0).saturating_add(4);
        if literal_count > 286 || distance_count > 30 {
            return Err(Error::BadCodeLengths);
        }
        let mut code_lengths = [0u8; 19];
        for &position in CODE_LENGTH_ORDER.iter().take(code_length_count) {
            let len = u8::try_from(self.bits.take(3)?).map_err(|_ignored| Error::BadCodeLengths)?;
            if let Some(slot) = code_lengths.get_mut(position) {
                *slot = len;
            }
        }
        let code_length_table = Table::build(&code_lengths)?;

        let total = literal_count.saturating_add(distance_count);
        let mut lengths: Vec<u8> = Vec::with_capacity(total);
        while lengths.len() < total {
            let symbol = code_length_table.decode(&mut self.bits)?;
            let (value, repeat) = match symbol {
                0..=15 => (u8::try_from(symbol).map_err(|_ignored| Error::BadSymbol)?, 1),
                16 => {
                    let previous = *lengths.last().ok_or(Error::BadCodeLengths)?;
                    (
                        previous,
                        3usize.saturating_add(usize::try_from(self.bits.take(2)?).unwrap_or(0)),
                    )
                }
                17 => (0, 3usize.saturating_add(usize::try_from(self.bits.take(3)?).unwrap_or(0))),
                18 => (0, 11usize.saturating_add(usize::try_from(self.bits.take(7)?).unwrap_or(0))),
                _ => return Err(Error::BadSymbol),
            };
            if lengths.len().saturating_add(repeat) > total {
                return Err(Error::BadCodeLengths);
            }
            lengths.extend(std::iter::repeat_n(value, repeat));
        }
        let (literal_lengths, distance_lengths) = lengths.split_at(literal_count);
        // The end-of-block symbol must have a code, or the block could never end.
        if literal_lengths.get(256).copied().unwrap_or(0) == 0 {
            return Err(Error::BadCodeLengths);
        }
        let literals = Table::build(literal_lengths)?;
        let distances = Table::build(distance_lengths)?;
        self.codes(&literals, &distances)
    }

    fn codes(&mut self, literals: &Table, distances: &Table) -> Result<(), Error> {
        loop {
            let symbol = literals.decode(&mut self.bits)?;
            if symbol < 256 {
                self.reserve(1)?;
                self.out.push(u8::try_from(symbol).map_err(|_ignored| Error::BadSymbol)?);
                continue;
            }
            if symbol == 256 {
                return Ok(());
            }
            let index = symbol.checked_sub(257).ok_or(Error::BadSymbol)?;
            let base = LENGTH_BASE.get(index).copied().ok_or(Error::BadSymbol)?;
            let extra = LENGTH_EXTRA.get(index).copied().ok_or(Error::BadSymbol)?;
            let length = usize::from(base)
                .saturating_add(usize::try_from(self.bits.take(u32::from(extra))?).unwrap_or(0));

            let dist_symbol = distances.decode(&mut self.bits)?;
            let base = DIST_BASE.get(dist_symbol).copied().ok_or(Error::BadSymbol)?;
            let extra = DIST_EXTRA.get(dist_symbol).copied().ok_or(Error::BadSymbol)?;
            let distance = usize::from(base)
                .saturating_add(usize::try_from(self.bits.take(u32::from(extra))?).unwrap_or(0));

            let available = self.out.len();
            let start = available
                .checked_sub(distance)
                .ok_or(Error::DistanceTooFar { distance, available })?;
            let room = self.limit.saturating_sub(available);
            let copy = length.min(room);
            self.reserve(copy)?;
            // Byte by byte: the source may overlap what this copy writes (distance < length).
            for offset in 0..copy {
                let byte =
                    self.out.get(start.saturating_add(offset)).copied().ok_or(Error::BadSymbol)?;
                self.out.push(byte);
            }
            if copy < length {
                return Err(Error::OutputLimit { limit: self.limit });
            }
        }
    }
}
