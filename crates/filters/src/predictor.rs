//! The Flate and LZW predictors (ISO 32000-2 §7.4.4.4): TIFF predictor 2 and the PNG row
//! filters (predictors 10..=15, where each row carries its own filter type byte).

use crate::{Decoded, Error};

/// Predictor parameters from `/DecodeParms`. Built only through [`Predictor::from_params`],
/// which refuses values that describe no valid row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Predictor {
    png: bool,
    colors: usize,
    bits: usize,
    columns: usize,
}

impl Predictor {
    /// `/Predictor`, `/Colors`, `/BitsPerComponent`, `/Columns` as written (defaults 1, 1, 8,
    /// 1). `Ok(None)` for predictor 1 (none).
    ///
    /// # Errors
    /// [`Error::BadPredictor`] for an unknown predictor, a bit depth other than 1, 2, 4, 8 or 16,
    /// or colors or columns out of range (at most 32 colors and 2^24 columns).
    pub fn from_params(
        predictor: i64,
        colors: i64,
        bits: i64,
        columns: i64,
    ) -> Result<Option<Self>, Error> {
        let png = match predictor {
            1 => return Ok(None),
            2 => false,
            10..=15 => true,
            _ => return Err(Error::BadPredictor),
        };
        let colors = usize::try_from(colors)
            .ok()
            .filter(|c| (1..=32).contains(c))
            .ok_or(Error::BadPredictor)?;
        let bits = usize::try_from(bits)
            .ok()
            .filter(|b| matches!(b, 1 | 2 | 4 | 8 | 16))
            .ok_or(Error::BadPredictor)?;
        let columns = usize::try_from(columns)
            .ok()
            .filter(|c| (1..=1 << 24).contains(c))
            .ok_or(Error::BadPredictor)?;
        Ok(Some(Self { png, colors, bits, columns }))
    }

    /// Bytes in one row of samples (without the PNG filter byte).
    fn row_bytes(&self) -> Option<usize> {
        self.colors.checked_mul(self.bits)?.checked_mul(self.columns)?.checked_add(7).map(|b| b / 8)
    }

    /// Bytes per complete pixel, at least 1: the distance PNG filters look back.
    fn pixel_bytes(&self) -> usize {
        self.colors.saturating_mul(self.bits).div_ceil(8).max(1)
    }

    /// Reverses the prediction over `data`. A final partial row is decoded as far as it goes and
    /// reported as [`Error::MissingEnd`].
    #[must_use]
    pub fn undo(&self, data: &[u8]) -> Decoded {
        let Some(row) = self.row_bytes() else {
            return Decoded::new(Vec::new(), Some(Error::BadPredictor));
        };
        if self.png { self.undo_png(data, row) } else { self.undo_tiff(data, row) }
    }

    fn undo_png(&self, data: &[u8], row: usize) -> Decoded {
        let stride = row.saturating_add(1);
        let bpp = self.pixel_bytes();
        let mut out: Vec<u8> = Vec::new();
        if out.try_reserve(data.len()).is_err() {
            return Decoded::new(out, Some(Error::AllocationFailed));
        }
        // The row above, never longer than the data: one row can be all of a large stream.
        let mut previous = Vec::new();
        if previous.try_reserve_exact(row.min(data.len())).is_err() {
            return Decoded::new(out, Some(Error::AllocationFailed));
        }
        let mut problem = None;
        for (index, chunk) in data.chunks(stride).enumerate() {
            let Some((&kind, raw)) = chunk.split_first() else { break };
            if raw.len() < row {
                problem = Some(Error::MissingEnd);
            }
            let start = out.len();
            for (i, &x) in raw.iter().enumerate() {
                let a = if i >= bpp {
                    out.get(start.saturating_add(i).saturating_sub(bpp)).copied().unwrap_or(0)
                } else {
                    0
                };
                let b = previous.get(i).copied().unwrap_or(0);
                let c = if i >= bpp {
                    previous.get(i.saturating_sub(bpp)).copied().unwrap_or(0)
                } else {
                    0
                };
                let value = match kind {
                    0 => x,
                    1 => x.wrapping_add(a),
                    2 => x.wrapping_add(b),
                    3 => x.wrapping_add(
                        u8::try_from((u16::from(a).saturating_add(u16::from(b))) / 2).unwrap_or(0),
                    ),
                    4 => x.wrapping_add(paeth(a, b, c)),
                    _ => return Decoded::new(out, Some(Error::BadRowFilter { row: index })),
                };
                out.push(value);
            }
            previous.clear();
            previous.extend_from_slice(out.get(start..).unwrap_or_default());
        }
        Decoded::new(out, problem)
    }

    fn undo_tiff(&self, data: &[u8], row: usize) -> Decoded {
        // As large as the decoded stream, which a small file can make hundreds of megabytes.
        let mut out = Vec::new();
        if out.try_reserve_exact(data.len()).is_err() {
            return Decoded::new(out, Some(Error::AllocationFailed));
        }
        out.extend_from_slice(data);
        let samples_per_row = self.colors.saturating_mul(self.columns);
        let mut problem = None;
        for chunk in out.chunks_mut(row) {
            if chunk.len() < row {
                problem = Some(Error::MissingEnd);
            }
            match self.bits {
                8 => {
                    for i in self.colors..chunk.len() {
                        let left = chunk.get(i.saturating_sub(self.colors)).copied().unwrap_or(0);
                        if let Some(x) = chunk.get_mut(i) {
                            *x = x.wrapping_add(left);
                        }
                    }
                }
                16 => {
                    let back = self.colors.saturating_mul(2);
                    let mut i = back;
                    while let (Some(&l0), Some(&l1), Some(&x0), Some(&x1)) = (
                        chunk.get(i.saturating_sub(back)),
                        chunk.get(i.saturating_sub(back).saturating_add(1)),
                        chunk.get(i),
                        chunk.get(i.saturating_add(1)),
                    ) {
                        let sum =
                            u16::from_be_bytes([x0, x1]).wrapping_add(u16::from_be_bytes([l0, l1]));
                        let [s0, s1] = sum.to_be_bytes();
                        if let Some(x) = chunk.get_mut(i) {
                            *x = s0;
                        }
                        if let Some(x) = chunk.get_mut(i.saturating_add(1)) {
                            *x = s1;
                        }
                        i = i.saturating_add(2);
                    }
                }
                bits => {
                    // 1, 2 or 4 bits: samples packed MSB first within each byte.
                    let mask = u8::try_from(
                        1u16.checked_shl(u32::try_from(bits).unwrap_or(8))
                            .unwrap_or(256)
                            .saturating_sub(1),
                    )
                    .unwrap_or(0xff);
                    let count = samples_per_row
                        .min(chunk.len().saturating_mul(8).checked_div(bits).unwrap_or(0));
                    for s in self.colors..count {
                        let left = sample(chunk, s.saturating_sub(self.colors), bits);
                        let here = sample(chunk, s, bits);
                        set_sample(chunk, s, bits, here.wrapping_add(left) & mask);
                    }
                }
            }
        }
        Decoded::new(out, problem)
    }
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (a16, b16, c16) = (i16::from(a), i16::from(b), i16::from(c));
    let p = a16.saturating_add(b16).saturating_sub(c16);
    let (pa, pb, pc) =
        (p.saturating_sub(a16).abs(), p.saturating_sub(b16).abs(), p.saturating_sub(c16).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Sample `index` of `bits` bits, MSB first.
fn sample(row: &[u8], index: usize, bits: usize) -> u8 {
    let bit = index.saturating_mul(bits);
    let byte = row.get(bit / 8).copied().unwrap_or(0);
    let shift = 8usize.saturating_sub(bit % 8).saturating_sub(bits);
    let mask = u8::try_from(
        1u16.checked_shl(u32::try_from(bits).unwrap_or(8)).unwrap_or(256).saturating_sub(1),
    )
    .unwrap_or(0xff);
    byte.checked_shr(u32::try_from(shift).unwrap_or(0)).unwrap_or(0) & mask
}

fn set_sample(row: &mut [u8], index: usize, bits: usize, value: u8) {
    let bit = index.saturating_mul(bits);
    let shift = u32::try_from(8usize.saturating_sub(bit % 8).saturating_sub(bits)).unwrap_or(0);
    let mask = u8::try_from(
        1u16.checked_shl(u32::try_from(bits).unwrap_or(8)).unwrap_or(256).saturating_sub(1),
    )
    .unwrap_or(0xff);
    if let Some(byte) = row.get_mut(bit / 8) {
        *byte = (*byte & !(mask.wrapping_shl(shift))) | (value & mask).wrapping_shl(shift);
    }
}
