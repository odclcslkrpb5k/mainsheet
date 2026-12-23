//! The arithmetic decoder (T.88 Annex E, `mainsheet-mq`) and the integers coded with it (Annex A).

pub(crate) use mainsheet_mq::Context;

use crate::{Error, Meter};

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

/// The decoder, which reads integers too.
#[derive(Debug)]
pub(crate) struct Decoder<'a>(mainsheet_mq::Decoder<'a>);

impl<'a> Decoder<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self(mainsheet_mq::Decoder::new(data))
    }

    /// Whether what is decoded now is made of bytes that are not there.
    pub(crate) fn exhausted(&self) -> bool {
        self.0.exhausted()
    }

    /// The next bit in `context`.
    #[inline]
    pub(crate) fn bit(&mut self, context: &mut Context) -> u8 {
        self.0.bit(context)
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
