//! The arithmetic decoder (T.88 Annex E) and the integers coded with it (Annex A).

use crate::{Error, Meter};

/// Table E.1: a state's estimate of the less likely symbol, the states after a more and a less
/// likely one, and whether the latter switches which is which.
const STATES: [(u16, u8, u8, bool); 47] = [
    (0x5601, 1, 1, true),
    (0x3401, 2, 6, false),
    (0x1801, 3, 9, false),
    (0x0AC1, 4, 12, false),
    (0x0521, 5, 29, false),
    (0x0221, 38, 33, false),
    (0x5601, 7, 6, true),
    (0x5401, 8, 14, false),
    (0x4801, 9, 14, false),
    (0x3801, 10, 14, false),
    (0x3001, 11, 17, false),
    (0x2401, 12, 18, false),
    (0x1C01, 13, 20, false),
    (0x1601, 29, 21, false),
    (0x5601, 15, 14, true),
    (0x5401, 16, 14, false),
    (0x5101, 17, 15, false),
    (0x4801, 18, 16, false),
    (0x3801, 19, 17, false),
    (0x3401, 20, 18, false),
    (0x3001, 21, 19, false),
    (0x2801, 22, 19, false),
    (0x2401, 23, 20, false),
    (0x2201, 24, 21, false),
    (0x1C01, 25, 22, false),
    (0x1801, 26, 23, false),
    (0x1601, 27, 24, false),
    (0x1401, 28, 25, false),
    (0x1201, 29, 26, false),
    (0x1101, 30, 27, false),
    (0x0AC1, 31, 28, false),
    (0x09C1, 32, 29, false),
    (0x08A1, 33, 30, false),
    (0x0521, 34, 31, false),
    (0x0441, 35, 32, false),
    (0x02A1, 36, 33, false),
    (0x0221, 37, 34, false),
    (0x0141, 38, 35, false),
    (0x0111, 39, 36, false),
    (0x0085, 40, 37, false),
    (0x0049, 41, 38, false),
    (0x0025, 42, 39, false),
    (0x0015, 43, 40, false),
    (0x0009, 44, 41, false),
    (0x0005, 45, 42, false),
    (0x0001, 45, 43, false),
    (0x5601, 46, 46, false),
];

/// One context: its state, twice over, and the more likely symbol in the lowest bit.
pub(crate) type Context = u8;

/// Contexts cleared to a unit of work.
const CONTEXTS_PER_WORK: u64 = 4;

/// `count` contexts in their first state, paid for.
pub(crate) fn contexts(count: usize, meter: &mut Meter) -> Result<Vec<Context>, Error> {
    meter.spend(u64::try_from(count).unwrap_or(u64::MAX) / CONTEXTS_PER_WORK)?;
    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(|_e| Error::OutOfMemory)?;
    out.resize(count, 0);
    Ok(out)
}

/// Bytes the decoder may read past the end of its data before what it gives counts as noise: an
/// encoder may leave out trailing bytes that the decoder supplies, and the decoder reads ahead.
const SLACK: usize = 8;

#[derive(Debug)]
pub(crate) struct Decoder<'a> {
    data: &'a [u8],
    /// The byte last loaded.
    at: usize,
    c: u32,
    a: u32,
    ct: u32,
    /// Bytes wanted past the end.
    past: usize,
}

impl<'a> Decoder<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        let first = u32::from(data.first().copied().unwrap_or(0xFF));
        let mut d = Self { data, at: 0, c: first << 16, a: 0x8000, ct: 0, past: 0 };
        d.load();
        d.c = d.c.wrapping_shl(7);
        d.ct = d.ct.saturating_sub(7);
        d
    }

    /// BYTEIN: a byte after 0xFF holds one bit less, and one above 0x8F is a marker, past which
    /// there are only 1s; so there are past the end.
    fn load(&mut self) {
        let next = self.at.saturating_add(1);
        let here = self.data.get(self.at).copied().unwrap_or(0xFF);
        let following = self.data.get(next).copied();
        if following.is_none() {
            self.past = self.past.saturating_add(1);
        }
        let following = following.unwrap_or(0xFF);
        if here == 0xFF {
            if following > 0x8F {
                self.c = self.c.wrapping_add(0xFF00);
                self.ct = 8;
            } else {
                self.at = next;
                self.c = self.c.wrapping_add(u32::from(following) << 9);
                self.ct = 7;
            }
        } else {
            self.at = next;
            self.c = self.c.wrapping_add(u32::from(following) << 8);
            self.ct = 8;
        }
    }

    /// Whether what is decoded now is made of bytes that are not there.
    pub(crate) fn exhausted(&self) -> bool {
        self.past > SLACK
    }

    /// The next bit in `context`.
    #[inline]
    pub(crate) fn bit(&mut self, context: &mut Context) -> u8 {
        let state = usize::from(*context >> 1);
        let likely = *context & 1;
        let (qe, more, less, switch) = STATES.get(state).copied().unwrap_or((0x5601, 0, 0, false));
        let qe = u32::from(qe);
        self.a = self.a.wrapping_sub(qe);
        let lower = (self.c >> 16) < qe;
        if !lower {
            self.c = self.c.wrapping_sub(qe << 16);
            if self.a & 0x8000 != 0 {
                return likely;
            }
        }
        // The less likely symbol has the lower part, unless that part is the larger one.
        let unlikely = lower != (self.a < qe);
        if lower {
            self.a = qe;
        }
        let bit = if unlikely {
            let now = if switch { likely ^ 1 } else { likely };
            *context = less << 1 | now;
            likely ^ 1
        } else {
            *context = more << 1 | likely;
            likely
        };
        while self.a & 0x8000 == 0 {
            if self.ct == 0 {
                self.load();
            }
            self.a <<= 1;
            self.c = self.c.wrapping_shl(1);
            self.ct = self.ct.saturating_sub(1);
        }
        bit
    }
}

/// Contexts of one kind of integer (Annex A.2).
pub(crate) type IntContexts = [Context; 512];

/// Work to decode an integer: up to 40 bits in their contexts.
const INTEGER_WORK: u64 = 160;

/// The ranges of Table A.1, by how many 1s come before the first 0: the bits of the value, and
/// what they are counted from.
const RANGES: [(u32, i64); 6] = [(2, 0), (4, 4), (6, 20), (8, 84), (12, 340), (32, 4436)];

impl Decoder<'_> {
    /// An integer, or `None` for the out-of-band value.
    pub(crate) fn integer(
        &mut self,
        contexts: &mut IntContexts,
        meter: &mut Meter,
    ) -> Result<Option<i64>, Error> {
        meter.spend(INTEGER_WORK)?;
        if self.exhausted() {
            return Err(Error::Corrupt("arithmetic data that ends early"));
        }
        let mut previous = 1usize;
        let mut next = || {
            let bit = contexts.get_mut(previous & 511).map_or(0, |cx| self.bit(cx));
            let shifted = previous << 1 | usize::from(bit);
            previous = if previous < 256 { shifted } else { (shifted & 511) | 256 };
            bit
        };
        let negative = next() == 1;
        let mut ones = 0usize;
        while ones < 5 && next() == 1 {
            ones = ones.saturating_add(1);
        }
        let (bits, from) = RANGES.get(ones).copied().unwrap_or((32, 4436));
        let mut value = 0i64;
        for _ in 0..bits {
            value = value << 1 | i64::from(next());
        }
        let value = value.saturating_add(from);
        Ok(match (negative, value) {
            (true, 0) => None,
            (true, v) => Some(v.saturating_neg()),
            (false, v) => Some(v),
        })
    }

    /// A symbol's number, of `length` bits, in contexts twice as many as there can be numbers
    /// (Annex A.3).
    pub(crate) fn symbol(
        &mut self,
        contexts: &mut [Context],
        length: u32,
        meter: &mut Meter,
    ) -> Result<usize, Error> {
        meter.spend(INTEGER_WORK)?;
        if self.exhausted() {
            return Err(Error::Corrupt("arithmetic data that ends early"));
        }
        let mut previous = 1usize;
        for _ in 0..length {
            let bit = contexts.get_mut(previous).map_or(0, |cx| self.bit(cx));
            previous = previous << 1 | usize::from(bit);
        }
        Ok(previous.saturating_sub(1usize.checked_shl(length).unwrap_or(0)))
    }
}
