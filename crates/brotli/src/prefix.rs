//! Prefix codes (RFC 7932, section 3): their descriptions, read into tables.
//!
//! A table has 256 entries, by the next 8 bits; codes that are longer go on in a second table, by as many bits
//! more as the longest of those that begin alike needs. The tables of a whole meta-block lie in one list, so
//! that a code is a place in it.

use crate::bits::Bits;
use crate::{Error, Meter};

/// Bits looked at first.
const FIRST_BITS: u32 = 8;
const FIRST_SIZE: usize = 1 << FIRST_BITS;
/// An entry's low byte is the length of its code, and the rest the symbol; or, with this bit, how many bits more
/// to look at, and the rest where among this code's entries the second table begins.
const GOES_ON: u32 = 0x80;
/// The longest code.
const MAX_LENGTH: usize = 15;

/// The most symbols that any alphabet has: insert-and-copy lengths.
const MAX_SYMBOLS: usize = 704;
/// The alphabet of code lengths: 0 to 15, and the two that repeat.
const LENGTH_SYMBOLS: usize = 18;
/// The order in which the lengths of those codes come.
const LENGTH_ORDER: [usize; LENGTH_SYMBOLS] =
    [1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// Work charged for a code of up to four symbols, and for one whose lengths are listed: reading it, and filling
/// some 256 entries, or up to about 1100.
const SIMPLE_WORK: u64 = 128;
const COMPLEX_WORK: u64 = 2048;

/// The tables of codes, one after the other.
#[derive(Default)]
pub(crate) struct Codes {
    entries: Vec<u32>,
}

/// Where a code's table begins among [`Codes`].
pub(crate) type Code = u32;

impl Codes {
    /// Forgets them all, and keeps the room.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    /// The next symbol of `code`, whose bits are taken.
    #[inline]
    pub(crate) fn next(&self, code: Code, bits: &mut Bits<'_>) -> Result<u32, Error> {
        bits.ready();
        let next = bits.peek();
        let entry = self.entry(code, next & 0xff);
        if entry & GOES_ON == 0 {
            bits.skip(entry & 0x7f)?;
            return Ok(entry.wrapping_shr(8));
        }
        let more = 1u64.wrapping_shl(entry & 0x7f).wrapping_sub(1);
        let place = code.wrapping_add(entry.wrapping_shr(8));
        let entry = self.entry(place, next.wrapping_shr(FIRST_BITS) & more);
        bits.skip(entry & 0x7f)?;
        Ok(entry.wrapping_shr(8))
    }

    #[inline]
    fn entry(&self, table: Code, at: u64) -> u32 {
        // Both are far below what a usize holds.
        let at = usize::try_from(u64::from(table).wrapping_add(at)).unwrap_or(usize::MAX);
        self.entries.get(at).copied().unwrap_or(0)
    }

    /// Reads the description of a code for an alphabet of `symbols`, and makes its table.
    pub(crate) fn read(
        &mut self,
        symbols: usize,
        bits: &mut Bits<'_>,
        meter: &mut Meter,
    ) -> Result<Code, Error> {
        let mut room = [0u8; MAX_SYMBOLS];
        let lengths = room.get_mut(..symbols).ok_or(Error::BadCode)?;
        match bits.take(2)? {
            1 => {
                meter.charge(SIMPLE_WORK)?;
                if let Some(only) = simple(lengths, bits)? {
                    return self.of_one(only);
                }
            }
            skipped => {
                meter.charge(COMPLEX_WORK)?;
                complex(lengths, usize::try_from(skipped).unwrap_or(0), bits)?;
            }
        }
        self.add(lengths)
    }

    /// The table of a code whose one symbol takes no bits.
    fn of_one(&mut self, symbol: u32) -> Result<Code, Error> {
        let place = self.room(FIRST_SIZE)?;
        self.entries.resize(self.entries.len().saturating_add(FIRST_SIZE), symbol.wrapping_shl(8));
        Ok(place)
    }

    /// Room for `more` entries, and where they will begin.
    fn room(&mut self, more: usize) -> Result<Code, Error> {
        self.entries.try_reserve(more).map_err(|_unavailable| Error::AllocationFailed)?;
        u32::try_from(self.entries.len()).map_err(|_too_many| Error::AllocationFailed)
    }

    /// The table of the canonical code with these `lengths`, which use up all codes exactly.
    fn add(&mut self, lengths: &[u8]) -> Result<Code, Error> {
        // How many codes there are of each length, and the first one of each (section 3.2).
        let mut counts = [0u32; MAX_LENGTH + 1];
        for length in lengths {
            if let Some(count) = counts.get_mut(usize::from(*length)) {
                *count = count.saturating_add(1);
            }
        }
        let mut firsts = [0u32; MAX_LENGTH + 1];
        let mut code = 0u32;
        for (first, count) in firsts.iter_mut().skip(1).zip(counts.iter().skip(1)) {
            *first = code;
            code = code.saturating_add(*count).saturating_mul(2);
        }
        let numbered = |mut nexts: [u32; MAX_LENGTH + 1]| {
            (0..=u32::MAX).zip(lengths).filter_map(move |(symbol, length)| {
                let next = nexts.get_mut(usize::from(*length)).filter(|_| *length > 0)?;
                let code = *next;
                *next = next.saturating_add(1);
                let length = u32::from(*length);
                // Codes are read from their highest bit on, and the input from its lowest.
                Some((symbol, length, code.reverse_bits().wrapping_shr(32u32.wrapping_sub(length))))
            })
        };
        // How many bits more the longest code needs that begins with each 8.
        let mut more = [0u32; FIRST_SIZE];
        for (_, length, code) in numbered(firsts) {
            if let Some(need) = length.checked_sub(FIRST_BITS + 1)
                && let Some(most) = more.get_mut(usize::from(low_byte(code)))
            {
                *most = (*most).max(need.saturating_add(1));
            }
        }
        let seconds = more.iter().filter(|m| **m > 0).map(|m| 1usize.wrapping_shl(*m));
        let size = seconds.fold(FIRST_SIZE, usize::saturating_add);
        let place = self.room(size)?;
        let start = self.entries.len();
        self.entries.resize(start.saturating_add(size), 0);
        let table = self.entries.get_mut(start..).unwrap_or_default();
        let mut second = FIRST_SIZE;
        for (first, more) in more.iter().enumerate().filter(|(_, more)| **more > 0) {
            let begins = u32::try_from(second).unwrap_or(0);
            if let Some(entry) = table.get_mut(first) {
                *entry = begins.wrapping_shl(8) | GOES_ON | *more;
            }
            second = second.saturating_add(1usize.wrapping_shl(*more));
        }
        for (symbol, length, code) in numbered(firsts) {
            let entry = symbol.wrapping_shl(8) | length;
            // Every place whose low bits are the code: in the first table, or in the second.
            let (from, size, step) = if length <= FIRST_BITS {
                (usize::try_from(code).unwrap_or(0), FIRST_SIZE, 1usize.wrapping_shl(length))
            } else {
                let first = usize::from(low_byte(code));
                let begins = table.get(first).map_or(0, |entry| entry.wrapping_shr(8));
                let more = more.get(first).copied().unwrap_or(0);
                let begins = usize::try_from(begins).unwrap_or(0);
                let rest = usize::try_from(code.wrapping_shr(FIRST_BITS)).unwrap_or(0);
                (
                    begins.saturating_add(rest),
                    begins.saturating_add(1usize.wrapping_shl(more)),
                    1usize.wrapping_shl(length.wrapping_sub(FIRST_BITS)),
                )
            };
            for slot in table.get_mut(from..size).unwrap_or_default().iter_mut().step_by(step) {
                *slot = entry;
            }
        }
        Ok(place)
    }
}

/// The first eight bits of a code, as they are looked at.
fn low_byte(code: u32) -> u8 {
    code.to_le_bytes()[0]
}

/// A code of up to four symbols (section 3.4): its `lengths`, or its one symbol.
fn simple(lengths: &mut [u8], bits: &mut Bits<'_>) -> Result<Option<u32>, Error> {
    let last = u32::try_from(lengths.len().saturating_sub(1)).unwrap_or(0);
    let width = 32u32.saturating_sub(last.leading_zeros());
    let count = usize::try_from(bits.take(2)?).unwrap_or(0).saturating_add(1);
    let mut room = [0u32; 4];
    let symbols = room.get_mut(..count).unwrap_or_default();
    for symbol in symbols.iter_mut() {
        *symbol = bits.take(width)?;
    }
    if let [only] = symbols {
        return if *only <= last { Ok(Some(*only)) } else { Err(Error::BadCode) };
    }
    let of: [u8; 4] = match count {
        2 => [1, 1, 0, 0],
        3 => [1, 2, 2, 0],
        _ if bits.flag()? => [1, 2, 3, 3],
        _ => [2; 4],
    };
    for (symbol, length) in symbols.iter().zip(of) {
        let slot = usize::try_from(*symbol).ok().and_then(|s| lengths.get_mut(s));
        // Past the alphabet, or named twice.
        let slot = slot.filter(|l| **l == 0).ok_or(Error::BadCode)?;
        *slot = length;
    }
    Ok(None)
}

/// A code whose `lengths` are listed, in a code of their own (section 3.5), of which the first `skipped` are 0.
fn complex(lengths: &mut [u8], skipped: usize, bits: &mut Bits<'_>) -> Result<(), Error> {
    let (table, one) = length_code(skipped, bits)?;
    // What is left of all codes, in the longest ones.
    let mut left = 1u32.wrapping_shl(15);
    let mut at = 0usize;
    // The last length that is not 0; and, where the last symbol was one that repeats: which length, and how often.
    let mut previous = 8u8;
    let mut run = (0u8, 0u32);
    while at < lengths.len() && left > 0 {
        let symbol = if let Some(one) = one {
            one
        } else {
            bits.refill();
            let next = usize::try_from(bits.peek() & 0x1f).unwrap_or(0);
            let (length, symbol) = table.get(next).copied().unwrap_or_default();
            bits.skip(u32::from(length))?;
            symbol
        };
        if symbol < 16 {
            run = (0, 0);
            if let Some(slot) = lengths.get_mut(at) {
                *slot = symbol;
            }
            at = at.saturating_add(1);
            if symbol > 0 {
                previous = symbol;
                left = left.checked_sub(share(symbol)).ok_or(Error::BadCode)?;
            }
            continue;
        }
        // Three to six of the length before, or three to ten of 0; the same symbol again multiplies.
        let (value, width) = if symbol == 16 { (previous, 2) } else { (0, 3) };
        let before = if run.0 == value { run.1 } else { 0 };
        let carried = before.saturating_sub(2).saturating_mul(1u32.wrapping_shl(width));
        let repeat = carried.saturating_add(bits.take(width)?).saturating_add(3);
        run = (value, repeat);
        let added = repeat.saturating_sub(before);
        let end =
            usize::try_from(added).ok().and_then(|n| at.checked_add(n)).ok_or(Error::BadCode)?;
        lengths.get_mut(at..end).ok_or(Error::BadCode)?.fill(value);
        at = end;
        if value > 0 {
            left = left.checked_sub(added.saturating_mul(share(value))).ok_or(Error::BadCode)?;
        }
    }
    if left == 0 { Ok(()) } else { Err(Error::BadCode) }
}

/// What a code of `length` takes of all codes, in the longest ones.
fn share(length: u8) -> u32 {
    1u32.wrapping_shl(15).wrapping_shr(u32::from(length))
}

/// A table by five bits: a code's length, and its symbol.
type LengthTable = [(u8, u8); 32];

/// The code that lengths are written in: its table, and its symbol if it has one only, which takes no bits.
fn length_code(skipped: usize, bits: &mut Bits<'_>) -> Result<(LengthTable, Option<u8>), Error> {
    // By four bits: how many are taken, and which length they are.
    const LENGTHS: [(u32, u8); 16] = [
        (2, 0),
        (2, 4),
        (2, 3),
        (3, 2),
        (2, 0),
        (2, 4),
        (2, 3),
        (4, 1),
        (2, 0),
        (2, 4),
        (2, 3),
        (3, 2),
        (2, 0),
        (2, 4),
        (2, 3),
        (4, 5),
    ];
    let mut lengths = [0u8; LENGTH_SYMBOLS];
    let mut left = 32u32;
    let mut used = 0u32;
    let mut last = 0usize;
    for symbol in LENGTH_ORDER.into_iter().skip(skipped) {
        if left == 0 {
            break;
        }
        bits.refill();
        let next = usize::try_from(bits.peek() & 0xf).unwrap_or(0);
        let (taken, length) = LENGTHS.get(next).copied().unwrap_or_default();
        bits.skip(taken)?;
        if length > 0 {
            left = left.checked_sub(32u32.wrapping_shr(u32::from(length))).ok_or(Error::BadCode)?;
            used = used.saturating_add(1);
            last = symbol;
            if let Some(slot) = lengths.get_mut(symbol) {
                *slot = length;
            }
        }
    }
    let mut table: LengthTable = [(0, 0); 32];
    if used == 1 {
        return Ok((table, u8::try_from(last).ok()));
    }
    if left > 0 {
        return Err(Error::BadCode);
    }
    // Codes in the order of their lengths, and of their symbols among those of one length.
    let mut code = 0u32;
    for length in 1..=5u8 {
        for (symbol, _) in (0..=u8::MAX).zip(lengths).filter(|(_, l)| *l == length) {
            let shift = 32u32.wrapping_sub(u32::from(length));
            let from = usize::try_from(code.reverse_bits().wrapping_shr(shift)).unwrap_or(0);
            let step = 1usize.wrapping_shl(u32::from(length));
            for slot in table.iter_mut().skip(from).step_by(step) {
                *slot = (length, symbol);
            }
            code = code.saturating_add(1);
        }
        code = code.saturating_mul(2);
    }
    Ok((table, None))
}
