//! Bitmaps, packed one bit a pixel, and how they are combined (T.88 §6.4.5, §7.4.1.5).

use crate::{Error, Meter};

/// How a bitmap is drawn onto another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Combine {
    Or,
    And,
    Xor,
    Xnor,
    Replace,
}

impl Combine {
    /// The operator a segment's field names; those past the last are taken for it.
    pub(crate) fn from_code(code: u32) -> Self {
        match code {
            0 => Self::Or,
            1 => Self::And,
            2 => Self::Xor,
            3 => Self::Xnor,
            _ => Self::Replace,
        }
    }

    fn apply(self, under: u8, over: u8) -> u8 {
        match self {
            Self::Or => under | over,
            Self::And => under & over,
            Self::Xor => under ^ over,
            Self::Xnor => !(under ^ over),
            Self::Replace => over,
        }
    }
}

/// Rows of `stride` bytes, 1 for black, most significant bit first; bits past the width are 0.
#[derive(Debug, Clone)]
pub(crate) struct Bitmap {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) stride: usize,
    pub(crate) data: Vec<u8>,
}

/// Work per row drawn, and per byte of it: finding its place, then shifting and masking.
const ROW_WORK: u64 = 8;
const BYTE_WORK: u64 = 3;

impl Bitmap {
    /// A bitmap of 0s, paid for; it can have no pixels.
    pub(crate) fn new(width: u32, height: u32, meter: &mut Meter) -> Result<Self, Error> {
        let stride = usize::try_from(width.div_ceil(8)).map_err(|_e| Error::TooLarge)?;
        let rows = usize::try_from(height).map_err(|_e| Error::TooLarge)?;
        let len = stride.checked_mul(rows).ok_or(Error::TooLarge)?;
        let bytes = u64::try_from(len).map_err(|_e| Error::TooLarge)?;
        meter.bitmap(width, height, bytes)?;
        let mut data = Vec::new();
        data.try_reserve_exact(len).map_err(|_e| Error::OutOfMemory)?;
        data.resize(len, 0);
        Ok(Self { width, height, stride, data })
    }

    /// The bitmap `data` packs, whose rows are already `stride` bytes.
    pub(crate) fn packed(width: u32, height: u32, stride: usize, data: Vec<u8>) -> Self {
        Self { width, height, stride, data }
    }

    /// Makes every pixel black.
    pub(crate) fn blacken(&mut self) {
        let last = self.last_mask();
        for row in self.data.chunks_exact_mut(self.stride.max(1)) {
            row.fill(0xFF);
            if let Some(byte) = row.last_mut() {
                *byte = last;
            }
        }
    }

    /// The bits of a row's last byte that are pixels.
    fn last_mask(&self) -> u8 {
        match self.width % 8 {
            0 => 0xFF,
            used => !0xFFu8.wrapping_shr(used),
        }
    }

    pub(crate) fn row(&self, y: i64) -> &[u8] {
        let Ok(y) = usize::try_from(y) else { return &[] };
        let start = y.saturating_mul(self.stride);
        self.data.get(start..start.saturating_add(self.stride)).unwrap_or_default()
    }

    /// The pixel at `(x, y)`: 0 outside.
    #[inline]
    pub(crate) fn get(&self, x: i64, y: i64) -> u8 {
        if x < 0 || x >= i64::from(self.width) {
            return 0;
        }
        bit(self.row(y), x)
    }

    /// Stores a row given a byte a pixel.
    pub(crate) fn store(&mut self, y: u32, pixels: &[u8]) {
        let start = usize::try_from(y).unwrap_or(usize::MAX).saturating_mul(self.stride);
        let Some(row) = self.data.get_mut(start..start.saturating_add(self.stride)) else { return };
        for (byte, eight) in row.iter_mut().zip(pixels.chunks(8)) {
            let packed = eight.iter().fold(0u8, |packed, &p| packed << 1 | (p & 1));
            let short = 8u32.saturating_sub(u32::try_from(eight.len()).unwrap_or(8));
            *byte = packed.wrapping_shl(short);
        }
    }

    /// The part `width` wide from column `x` on, as a bitmap of its own.
    pub(crate) fn columns(&self, x: u32, width: u32, meter: &mut Meter) -> Result<Self, Error> {
        let mut out = Self::new(width, self.height, meter)?;
        out.draw(self, i64::from(x).saturating_neg(), 0, Combine::Replace, meter)?;
        Ok(out)
    }

    /// Draws `over` with its top left pixel at `(x, y)`; what falls outside is left out.
    pub(crate) fn draw(
        &mut self,
        over: &Self,
        x: i64,
        y: i64,
        how: Combine,
        meter: &mut Meter,
    ) -> Result<(), Error> {
        let (width, height) = (i64::from(self.width), i64::from(self.height));
        // The rows and columns of `over` that land inside.
        let top = y.saturating_neg().max(0);
        let bottom = height.saturating_sub(y).min(i64::from(over.height));
        let left = x.saturating_neg().max(0);
        let right = width.saturating_sub(x).min(i64::from(over.width));
        if top >= bottom || left >= right {
            return meter.spend(ROW_WORK);
        }
        let rows = u64::try_from(bottom.saturating_sub(top)).unwrap_or(0);
        let bytes = u64::try_from(right.saturating_sub(left)).unwrap_or(0) / 8;
        let row_work = bytes.saturating_add(2).saturating_mul(BYTE_WORK).saturating_add(ROW_WORK);
        meter.spend(rows.saturating_mul(row_work))?;
        // The destination's bytes that are touched, and how far `over` is shifted within them.
        let (from, to) = (x.saturating_add(left), x.saturating_add(right));
        let (first, last) = (from.div_euclid(8), to.saturating_sub(1).div_euclid(8));
        for row in top..bottom {
            let source = over.row(row);
            let start = usize::try_from(y.saturating_add(row)).unwrap_or(usize::MAX);
            let start = start.saturating_mul(self.stride);
            let line = self.data.get_mut(start..start.saturating_add(self.stride));
            let Some(line) = line else { continue };
            for at in first..=last {
                let begin = at.saturating_mul(8);
                let mut mask = 0xFFu8;
                if begin < from {
                    let skip = u32::try_from(from.saturating_sub(begin)).unwrap_or(0);
                    mask &= 0xFFu8.wrapping_shr(skip);
                }
                if begin.saturating_add(8) > to {
                    let keep = u32::try_from(to.saturating_sub(begin)).unwrap_or(0);
                    mask &= !0xFFu8.wrapping_shr(keep);
                }
                let bits = eight(source, begin.saturating_sub(x));
                if let Some(byte) = usize::try_from(at).ok().and_then(|at| line.get_mut(at)) {
                    *byte = (*byte & !mask) | (how.apply(*byte, bits) & mask);
                }
            }
        }
        Ok(())
    }
}

/// Pixel `x` of a packed row: 0 outside.
#[inline]
pub(crate) fn bit(row: &[u8], x: i64) -> u8 {
    let Ok(x) = usize::try_from(x) else { return 0 };
    let shift = 7u32.saturating_sub(u32::try_from(x % 8).unwrap_or(0));
    row.get(x / 8).map_or(0, |byte| byte.wrapping_shr(shift) & 1)
}

/// The eight pixels of a packed row from `x` on: 0s outside.
fn eight(row: &[u8], x: i64) -> u8 {
    let (byte, shift) = (x.div_euclid(8), u32::try_from(x.rem_euclid(8)).unwrap_or(0));
    let at = |byte: i64| usize::try_from(byte).ok().and_then(|b| row.get(b)).copied().unwrap_or(0);
    let pair = u16::from_be_bytes([at(byte), at(byte.saturating_add(1))]);
    let [high, _] = pair.wrapping_shl(shift).to_be_bytes();
    high
}
