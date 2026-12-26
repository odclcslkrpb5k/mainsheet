//! Writes Brotli streams bit by bit, as RFC 7932 has them: what a test wants to say, valid or not.

#[derive(Default)]
pub(crate) struct Writer {
    bytes: Vec<u8>,
    /// Bits used in the last byte: 0 for none, or all.
    used: u32,
}

impl Writer {
    /// After the header of a window of 4 MiB.
    pub(crate) fn new() -> Self {
        let mut w = Self::default();
        w.bits(0b1011, 4);
        w
    }

    /// The low `width` bits of `value`, the lowest first; zeros past its highest.
    pub(crate) fn bits(&mut self, value: u64, width: u32) -> &mut Self {
        for i in 0..width {
            if self.used == 0 {
                self.bytes.push(0);
            }
            if let Some(last) = self.bytes.last_mut() {
                *last |= u8::from(value.checked_shr(i).unwrap_or(0) & 1 == 1) << self.used;
            }
            self.used = (self.used + 1) % 8;
        }
        self
    }

    fn align(&mut self) -> &mut Self {
        self.used = 0;
        self
    }

    pub(crate) fn finish(&self) -> Vec<u8> {
        self.bytes.clone()
    }

    /// The end: a last meta-block, and empty.
    pub(crate) fn last(&mut self) -> &mut Self {
        self.bits(0b11, 2)
    }

    /// The length of a meta-block that is not the last, 65,536 bytes at most.
    fn length(&mut self, length: usize) -> &mut Self {
        self.bits(0b000, 3).bits(u64::try_from(length).unwrap_or(0).saturating_sub(1), 16)
    }

    pub(crate) fn stored(&mut self, bytes: &[u8]) -> &mut Self {
        self.length(bytes.len()).bits(1, 1).align();
        self.bytes.extend_from_slice(bytes);
        self
    }

    /// Up to 256 bytes that are not written.
    pub(crate) fn metadata(&mut self, bytes: &[u8]) -> &mut Self {
        self.bits(0b110, 3).bits(0, 1);
        match bytes.len().checked_sub(1) {
            None => self.bits(0, 2),
            Some(length) => self.bits(1, 2).bits(u64::try_from(length).unwrap_or(0), 8),
        };
        self.align().bytes.extend_from_slice(bytes);
        self
    }

    /// The header of a compressed meta-block of `length` bytes up to its codes: one type of each block, one code
    /// for all contexts.
    pub(crate) fn header(&mut self, length: usize) -> &mut Self {
        self.length(length).bits(0, 1).bits(0b000, 3).bits(0, 2 + 4).bits(0, 2).bits(0b00, 2)
    }

    /// A code for one to four `symbols` of an alphabet of `size`: of no bits, or of one, or of one, two and two, or
    /// of two each.
    pub(crate) fn code(&mut self, size: u32, symbols: &[u32]) -> &mut Self {
        let width = 32 - (size - 1).leading_zeros();
        self.bits(1, 2).bits(u64::try_from(symbols.len()).unwrap_or(1) - 1, 2);
        for symbol in symbols {
            self.bits(u64::from(*symbol), width);
        }
        self.bits(0, u32::from(symbols.len() == 4))
    }
}

impl Writer {
    /// A code of all 256 bytes with eight bits each: the lengths are told by one symbol that repeats the last, which
    /// takes no bits itself, 5, 17, 65 and then 256 times.
    pub(crate) fn even_code(&mut self) -> &mut Self {
        self.bits(0, 2).bits(0, 2 * 8).bits(0b10, 2).bits(0, 2 * 9).bits(0b01_10_10_10, 8)
    }
}

/// The insert-and-copy symbol of `insert` bytes, 0 to 5, and a copy of `copy`, 2 to 9, whose distance is told.
pub(crate) fn command(insert: u32, copy: u32) -> u32 {
    128 + insert * 8 + (copy - 2)
}

/// A distance, 1 or more, where none has a code of its own: its symbol, and the bits that follow.
pub(crate) fn distance(distance: u32) -> (u32, u64, u32) {
    let above = distance + 3;
    let width = above.ilog2() - 1;
    let high = above >> width & 1;
    (16 + 2 * (width - 1) + high, u64::from(above & ((1 << width) - 1)), width)
}
