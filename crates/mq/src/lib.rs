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
//! The MQ decoder: the adaptive arithmetic decoder that JBIG2 (ITU-T T.88 Annex E) and JPEG 2000
//! (T.800 Annex C) share, for untrusted input. It reads no byte outside its data, and says when
//! what it gives is made of bytes that are not there; its callers meter the work, a few
//! nanoseconds a bit.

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

/// What a context leads to: its estimate, and the contexts after a more and a less likely symbol.
/// One for each byte, so that no context is out of range; those there are none of act as state 0.
const NEXT: [(u16, u8, u8); 256] = next();

const fn next() -> [(u16, u8, u8); 256] {
    let mut table = [(0x5601, 2, 3); 256];
    let mut states: &[(u16, u8, u8, bool)] = &STATES;
    let mut rest: &mut [(u16, u8, u8)] = &mut table;
    while let ([(qe, more, less, switch), after @ ..], [even, odd, others @ ..]) = (states, rest) {
        let (more, less, turned) = (*more << 1, *less << 1, if *switch { 1 } else { 0 });
        *even = (*qe, more, less | turned);
        *odd = (*qe, more | 1, less | (1 ^ turned));
        states = after;
        rest = others;
    }
    table
}

/// One context: its state, twice over, and the more likely symbol in the lowest bit.
pub type Context = u8;

/// Bytes the decoder may read past the end of its data before what it gives counts as noise: an
/// encoder may leave out trailing bytes that the decoder supplies, and the decoder reads ahead.
const SLACK: usize = 8;

/// The decoder over one run of coded data.
#[derive(Debug)]
pub struct Decoder<'a> {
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
    /// Starts on `data` (INITDEC).
    #[must_use]
    pub fn new(data: &'a [u8]) -> Self {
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
    #[must_use]
    pub fn exhausted(&self) -> bool {
        self.past > SLACK
    }

    /// The next bit in `context`.
    #[inline]
    pub fn bit(&mut self, context: &mut Context) -> u8 {
        let likely = *context & 1;
        let (qe, more, less) = NEXT.get(usize::from(*context)).copied().unwrap_or((0x5601, 2, 3));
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
        *context = if unlikely { less } else { more };
        self.renormalise();
        likely ^ u8::from(unlikely)
    }

    /// Shifts until the interval's top bit is set again, taking in bytes on the way.
    #[inline]
    fn renormalise(&mut self) {
        // The interval has 16 bits and is not 0: every estimate is at least 1.
        let mut shift = self.a.leading_zeros().saturating_sub(16);
        while shift > 0 {
            if self.ct == 0 {
                self.load();
            }
            let now = shift.min(self.ct);
            self.a = self.a.wrapping_shl(now);
            self.c = self.c.wrapping_shl(now);
            self.ct = self.ct.wrapping_sub(now);
            shift = shift.wrapping_sub(now);
        }
    }
}
