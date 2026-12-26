//! The input, read bit by bit from the low end of each byte (RFC 7932, section 1.5.1).

use crate::Error;

/// Reads bits ahead into a word. Bits above `count` in it are the input's next ones too, or 0: only those below
/// count as read, and none is taken that is not there.
pub(crate) struct Bits<'a> {
    data: &'a [u8],
    /// Where the next byte is read ahead from.
    at: usize,
    ahead: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0, ahead: 0, count: 0 }
    }

    /// Reads ahead: at least 56 bits, unless the input ends before.
    #[inline]
    pub(crate) fn refill(&mut self) {
        let rest = self.data.get(self.at..).unwrap_or_default();
        if let Some(word) = rest.first_chunk::<8>() {
            self.ahead |= u64::from_le_bytes(*word).wrapping_shl(self.count);
            // As many whole bytes as fit above `count`, which then stands between 56 and 63.
            let bytes = 63u32.wrapping_sub(self.count).wrapping_shr(3);
            self.at = self.at.wrapping_add(usize::try_from(bytes).unwrap_or(0));
            self.count |= 0b11_1000;
            return;
        }
        for byte in rest {
            if self.count > 56 {
                break;
            }
            self.ahead |= u64::from(*byte).wrapping_shl(self.count);
            self.at = self.at.saturating_add(1);
            self.count = self.count.saturating_add(8);
        }
    }

    /// Reads ahead if there are fewer than a code may take.
    #[inline]
    pub(crate) fn ready(&mut self) {
        if self.count < 15 {
            self.refill();
        }
    }

    /// The bits read ahead, the next one lowest.
    #[inline]
    pub(crate) fn peek(&self) -> u64 {
        self.ahead
    }

    /// Takes `n` bits that were looked at.
    #[inline]
    pub(crate) fn skip(&mut self, n: u32) -> Result<(), Error> {
        self.count = self.count.checked_sub(n).ok_or(Error::Truncated)?;
        self.ahead = self.ahead.wrapping_shr(n);
        Ok(())
    }

    /// Takes the next `n` bits as a number: 24 at most.
    #[inline]
    pub(crate) fn take(&mut self, n: u32) -> Result<u32, Error> {
        if self.count < n {
            self.refill();
        }
        let mask = 1u64.wrapping_shl(n).wrapping_sub(1);
        let value = u32::try_from(self.ahead & mask).unwrap_or(0);
        self.skip(n)?;
        Ok(value)
    }

    pub(crate) fn flag(&mut self) -> Result<bool, Error> {
        Ok(self.take(1)? != 0)
    }

    /// Goes on at the next whole byte: what is left of this one has to be 0.
    pub(crate) fn align(&mut self) -> Result<(), Error> {
        let left = self.count % 8;
        if self.take(left)? == 0 { Ok(()) } else { Err(Error::BadPadding) }
    }

    /// Takes up to `n` whole bytes, as many as there are: after [`Self::align`].
    pub(crate) fn bytes(&mut self, n: usize) -> &'a [u8] {
        let ahead = usize::try_from(self.count / 8).unwrap_or(0);
        let rest = self.data.get(self.at.saturating_sub(ahead)..).unwrap_or_default();
        let taken = rest.get(..n).unwrap_or(rest);
        self.at = self.at.saturating_sub(ahead).saturating_add(taken.len());
        (self.ahead, self.count) = (0, 0);
        taken
    }
}
