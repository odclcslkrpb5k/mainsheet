//! Bits read in order, and the Huffman tables: the standard's fifteen (T.88 Annex B.5) and those a
//! segment gives (B.2).

use crate::{Error, Meter};

/// Work to read a code and its value: a few bits at a time, and a step for each length of code.
const CODE_WORK: u64 = 60;
/// The longest code read: longer ones cannot be told apart in the 32 bits the standard's own
/// numbers have.
const LONGEST: usize = 32;

#[derive(Debug, Clone)]
pub(crate) struct Bits<'a> {
    data: &'a [u8],
    /// The next bit.
    at: usize,
}

impl<'a> Bits<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    pub(crate) fn bit(&mut self) -> Result<u32, Error> {
        let byte = self.data.get(self.at / 8).ok_or(Error::Corrupt("data that ends early"))?;
        let shift = 7u32.saturating_sub(u32::try_from(self.at % 8).unwrap_or(0));
        self.at = self.at.saturating_add(1);
        Ok(u32::from(byte.wrapping_shr(shift) & 1))
    }

    /// The next `count` bits, at most 32.
    pub(crate) fn bits(&mut self, count: u32) -> Result<u32, Error> {
        let mut value = 0u32;
        for _ in 0..count {
            value = value << 1 | self.bit()?;
        }
        Ok(value)
    }

    /// Moves to the next whole byte.
    pub(crate) fn align(&mut self) {
        self.at = self.at.div_ceil(8).saturating_mul(8);
    }

    /// What is left, from the byte the next bit is in.
    pub(crate) fn rest(&self) -> &'a [u8] {
        self.data.get(self.at / 8..).unwrap_or_default()
    }

    /// The next `count` bytes, from a whole byte on.
    pub(crate) fn bytes(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let taken = self.rest().get(..count).ok_or(Error::Corrupt("data that ends early"))?;
        self.at = self.at.saturating_add(count.saturating_mul(8));
        Ok(taken)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, Error> {
        self.array().map(|[b]| b)
    }

    pub(crate) fn i8(&mut self) -> Result<i8, Error> {
        self.array().map(i8::from_be_bytes)
    }

    pub(crate) fn u16(&mut self) -> Result<u16, Error> {
        self.array().map(u16::from_be_bytes)
    }

    pub(crate) fn u32(&mut self) -> Result<u32, Error> {
        self.array().map(u32::from_be_bytes)
    }

    pub(crate) fn i32(&mut self) -> Result<i32, Error> {
        self.array().map(i32::from_be_bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let bytes = self.bytes(N)?;
        <[u8; N]>::try_from(bytes).map_err(|_e| Error::Corrupt("data that ends early"))
    }
}

/// What a code stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value {
    /// This much and the next bits, so many of them.
    Up(i32, u32),
    /// This much less the next 32 bits.
    Down(i32),
    /// The out-of-band value.
    Outside,
}

/// A table, its codes assigned (B.3): those of one length are consecutive numbers.
#[derive(Debug, Clone)]
pub(crate) struct Table {
    /// By length: the first code, how many there are, and where their values start.
    lengths: Vec<(u32, u32, usize)>,
    /// Values, shortest codes first.
    values: Vec<Value>,
}

impl Table {
    pub(crate) fn bytes(&self) -> usize {
        std::mem::size_of_val(self.lengths.as_slice())
            .saturating_add(std::mem::size_of_val(self.values.as_slice()))
    }

    /// The table giving each value a code of its length; a length of 0 gives none.
    fn new(lines: &[(u8, Value)], meter: &mut Meter) -> Result<Self, Error> {
        meter.spend(u64::try_from(lines.len()).unwrap_or(u64::MAX).saturating_mul(40))?;
        let mut counts = [0u32; LONGEST + 1];
        for &(length, _) in lines {
            let count = counts.get_mut(usize::from(length));
            let count = count.ok_or(Error::Corrupt("a Huffman code longer than 32 bits"))?;
            *count = count.saturating_add(1);
        }
        counts[0] = 0;
        let (mut code, mut place) = (0u64, 0usize);
        let mut lengths = Vec::new();
        lengths.try_reserve_exact(LONGEST).map_err(|_e| Error::OutOfMemory)?;
        for &count in counts.iter().skip(1) {
            code <<= 1;
            lengths.push((u32::try_from(code).unwrap_or(u32::MAX), count, place));
            code = code.saturating_add(u64::from(count));
            place = place.saturating_add(usize::try_from(count).unwrap_or(0));
        }
        let mut values = Vec::new();
        values.try_reserve_exact(place).map_err(|_e| Error::OutOfMemory)?;
        values.resize(place, Value::Outside);
        let mut next = lengths.clone();
        for &(length, value) in lines {
            let Some(slot) = usize::from(length).checked_sub(1).and_then(|i| next.get_mut(i))
            else {
                continue;
            };
            if let Some(v) = values.get_mut(slot.2) {
                *v = value;
            }
            slot.2 = slot.2.saturating_add(1);
        }
        Ok(Self { lengths, values })
    }

    /// The next value, or `None` for the out-of-band one.
    pub(crate) fn read(
        &self,
        bits: &mut Bits<'_>,
        meter: &mut Meter,
    ) -> Result<Option<i64>, Error> {
        meter.spend(CODE_WORK)?;
        let mut code = 0u32;
        for &(first, count, place) in &self.lengths {
            code = code << 1 | bits.bit()?;
            let Some(at) = code.checked_sub(first).filter(|&at| at < count) else { continue };
            let at = place.saturating_add(usize::try_from(at).unwrap_or(usize::MAX));
            return Ok(match self.values.get(at) {
                Some(&Value::Up(from, count)) => {
                    Some(i64::from(from).saturating_add(i64::from(bits.bits(count)?)))
                }
                Some(&Value::Down(from)) => {
                    Some(i64::from(from).saturating_sub(i64::from(bits.bits(32)?)))
                }
                Some(Value::Outside) | None => None,
            });
        }
        Err(Error::Corrupt("a Huffman code its table does not have"))
    }

    /// The next value of a table that has no out-of-band one.
    pub(crate) fn number(&self, bits: &mut Bits<'_>, meter: &mut Meter) -> Result<i64, Error> {
        self.read(bits, meter)?.ok_or(Error::Corrupt("an out-of-band value where a number belongs"))
    }

    /// A table of numbers from 0 on, each with a code of the length given for it.
    pub(crate) fn of_lengths(lengths: &[u8], meter: &mut Meter) -> Result<Self, Error> {
        let mut lines = Vec::new();
        lines.try_reserve_exact(lengths.len()).map_err(|_e| Error::OutOfMemory)?;
        for (number, &length) in (0i32..).zip(lengths) {
            lines.push((length, Value::Up(number, 0)));
        }
        Self::new(&lines, meter)
    }

    /// The standard's table `number`, 1 to 15.
    pub(crate) fn standard(number: usize, meter: &mut Meter) -> Result<Self, Error> {
        let table = number.checked_sub(1).and_then(|i| STANDARD.get(i));
        let &(lines, below, above, outside) = table.ok_or(Error::Corrupt("no such table"))?;
        let up = lines.iter().map(|&(length, bits, from)| (length, Value::Up(from, bits)));
        let down = below.map(|(length, from)| (length, Value::Down(from)));
        let rest = above.map(|(length, from)| (length, Value::Up(from, 32)));
        let outside = outside.map(|length| (length, Value::Outside));
        let mut all = [(0u8, Value::Outside); MOST_LINES];
        let mut used = 0usize;
        for (slot, line) in all.iter_mut().zip(up.chain(down).chain(rest).chain(outside)) {
            *slot = line;
            used = used.saturating_add(1);
        }
        Self::new(all.get(..used).unwrap_or_default(), meter)
    }

    /// The table a segment gives (B.2).
    pub(crate) fn parse(data: &[u8], meter: &mut Meter) -> Result<Self, Error> {
        let mut bits = Bits::new(data);
        let flags = u32::from(bits.u8()?);
        let length_bits = (flags >> 1 & 7).saturating_add(1);
        let range_bits = (flags >> 4 & 7).saturating_add(1);
        let (low, high) = (bits.i32()?, bits.i32()?);
        let length = |bits: &mut Bits<'_>| {
            bits.bits(length_bits).map(|l| u8::try_from(l).unwrap_or(u8::MAX))
        };
        let mut lines = Vec::new();
        let mut from = i64::from(low);
        while from < i64::from(high) {
            // Each line takes bits, so the data bounds them; each is paid for as well.
            meter.spend(CODE_WORK)?;
            let prefix = length(&mut bits)?;
            let range = bits.bits(range_bits)?;
            if range > 32 {
                return Err(Error::Corrupt("a Huffman range of more than 32 bits"));
            }
            lines.try_reserve(4).map_err(|_e| Error::OutOfMemory)?;
            lines.push((prefix, Value::Up(i32::try_from(from).unwrap_or(i32::MAX), range)));
            from = from.saturating_add(1i64.checked_shl(range).unwrap_or(i64::MAX));
        }
        lines.try_reserve(3).map_err(|_e| Error::OutOfMemory)?;
        lines.push((length(&mut bits)?, Value::Down(low.saturating_sub(1))));
        lines.push((length(&mut bits)?, Value::Up(high, 32)));
        if flags & 1 == 1 {
            lines.push((length(&mut bits)?, Value::Outside));
        }
        Self::new(&lines, meter)
    }
}

/// The most lines a standard table has: B.10's, its last three included.
const MOST_LINES: usize = 24;

/// A standard table: its lines (the length of the code, the bits of the range, where it starts),
/// then the lengths and starts of the ranges below and above those, and of the out-of-band code.
type Lines = (&'static [(u8, u32, i32)], Option<(u8, i32)>, Option<(u8, i32)>, Option<u8>);

/// Tables B.1 to B.15, checked against `PDFium`'s `jbig2_huffman_table.cpp`. In each the codes fill the
/// whole space (tests/tables.rs).
const STANDARD: [Lines; 15] = [
    (&[(1, 4, 0), (2, 8, 16), (3, 16, 272)], None, Some((3, 65808)), None),
    (&[(1, 0, 0), (2, 0, 1), (3, 0, 2), (4, 3, 3), (5, 6, 11)], None, Some((6, 75)), Some(6)),
    (
        &[(8, 8, -256), (1, 0, 0), (2, 0, 1), (3, 0, 2), (4, 3, 3), (5, 6, 11)],
        Some((8, -257)),
        Some((7, 75)),
        Some(6),
    ),
    (&[(1, 0, 1), (2, 0, 2), (3, 0, 3), (4, 3, 4), (5, 6, 12)], None, Some((5, 76)), None),
    (
        &[(7, 8, -255), (1, 0, 1), (2, 0, 2), (3, 0, 3), (4, 3, 4), (5, 6, 12)],
        Some((7, -256)),
        Some((6, 76)),
        None,
    ),
    (
        &[
            (5, 10, -2048),
            (4, 9, -1024),
            (4, 8, -512),
            (4, 7, -256),
            (5, 6, -128),
            (5, 5, -64),
            (4, 5, -32),
            (2, 7, 0),
            (3, 7, 128),
            (3, 8, 256),
            (4, 9, 512),
            (4, 10, 1024),
        ],
        Some((6, -2049)),
        Some((6, 2048)),
        None,
    ),
    (
        &[
            (4, 9, -1024),
            (3, 8, -512),
            (4, 7, -256),
            (5, 6, -128),
            (5, 5, -64),
            (4, 5, -32),
            (4, 5, 0),
            (5, 5, 32),
            (5, 6, 64),
            (4, 7, 128),
            (3, 8, 256),
            (3, 9, 512),
            (3, 10, 1024),
        ],
        Some((5, -1025)),
        Some((5, 2048)),
        None,
    ),
    (
        &[
            (8, 3, -15),
            (9, 1, -7),
            (8, 1, -5),
            (9, 0, -3),
            (7, 0, -2),
            (4, 0, -1),
            (2, 1, 0),
            (5, 0, 2),
            (6, 0, 3),
            (3, 4, 4),
            (6, 1, 20),
            (4, 4, 22),
            (4, 5, 38),
            (5, 6, 70),
            (5, 7, 134),
            (6, 7, 262),
            (7, 8, 390),
            (6, 10, 646),
        ],
        Some((9, -16)),
        Some((9, 1670)),
        Some(2),
    ),
    (
        &[
            (8, 4, -31),
            (9, 2, -15),
            (8, 2, -11),
            (9, 1, -7),
            (7, 1, -5),
            (4, 1, -3),
            (3, 1, -1),
            (3, 1, 1),
            (5, 1, 3),
            (6, 1, 5),
            (3, 5, 7),
            (6, 2, 39),
            (4, 5, 43),
            (4, 6, 75),
            (5, 7, 139),
            (5, 8, 267),
            (6, 8, 523),
            (7, 9, 779),
            (6, 11, 1291),
        ],
        Some((9, -32)),
        Some((9, 3339)),
        Some(2),
    ),
    (
        &[
            (7, 4, -21),
            (8, 0, -5),
            (7, 0, -4),
            (5, 0, -3),
            (2, 2, -2),
            (5, 0, 2),
            (6, 0, 3),
            (7, 0, 4),
            (8, 0, 5),
            (2, 6, 6),
            (5, 5, 70),
            (6, 5, 102),
            (6, 6, 134),
            (6, 7, 198),
            (6, 8, 326),
            (6, 9, 582),
            (6, 10, 1094),
            (7, 11, 2118),
        ],
        Some((8, -22)),
        Some((8, 4166)),
        Some(2),
    ),
    (
        &[
            (1, 0, 1),
            (2, 1, 2),
            (4, 0, 4),
            (4, 1, 5),
            (5, 1, 7),
            (5, 2, 9),
            (6, 2, 13),
            (7, 2, 17),
            (7, 3, 21),
            (7, 4, 29),
            (7, 5, 45),
            (7, 6, 77),
        ],
        None,
        Some((7, 141)),
        None,
    ),
    (
        &[
            (1, 0, 1),
            (2, 0, 2),
            (3, 1, 3),
            (5, 0, 5),
            (5, 1, 6),
            (6, 1, 8),
            (7, 0, 10),
            (7, 1, 11),
            (7, 2, 13),
            (7, 3, 17),
            (7, 4, 25),
            (8, 5, 41),
        ],
        None,
        Some((8, 73)),
        None,
    ),
    (
        &[
            (1, 0, 1),
            (3, 0, 2),
            (4, 0, 3),
            (5, 0, 4),
            (4, 1, 5),
            (3, 3, 7),
            (6, 1, 15),
            (6, 2, 17),
            (6, 3, 21),
            (6, 4, 29),
            (6, 5, 45),
            (7, 6, 77),
        ],
        None,
        Some((7, 141)),
        None,
    ),
    (&[(3, 0, -2), (3, 0, -1), (1, 0, 0), (3, 0, 1), (3, 0, 2)], None, None, None),
    (
        &[
            (7, 4, -24),
            (6, 2, -8),
            (5, 1, -4),
            (4, 0, -2),
            (3, 0, -1),
            (1, 0, 0),
            (3, 0, 1),
            (4, 0, 2),
            (5, 1, 3),
            (6, 2, 5),
            (7, 4, 9),
        ],
        Some((7, -25)),
        Some((7, 25)),
        None,
    ),
];

/// Whether the codes of every standard table fill the space of codes exactly, as a complete
/// Huffman code's do: a length mistyped shows.
#[must_use]
pub fn standard_tables_are_complete() -> bool {
    STANDARD.iter().all(|&(lines, below, above, outside)| {
        let lengths = lines.iter().map(|l| l.0);
        let ends = [below.map(|b| b.0), above.map(|a| a.0), outside];
        let share = |length: u8| 1u32.checked_shl(16u32.saturating_sub(u32::from(length)));
        lengths.chain(ends.into_iter().flatten()).map(|l| share(l).unwrap_or(0)).sum::<u32>()
            == 1 << 16
    })
}
