//! Pattern dictionaries and halftone regions (T.88 §6.6, §6.7): greys drawn as a grid of patterns.

use std::rc::Rc;

use crate::arith::{self, Decoder};
use crate::bitmap::{Bitmap, Combine};
use crate::generic::{self, Generic, Offset};
use crate::huffman::Bits;
use crate::symbols::bits_for;
use crate::{Error, Meter};

/// The most patterns: more greys than any scanner tells apart, as `PDFium` has it.
const MAX_PATTERNS: u32 = 65_535;
/// Work per cell of the grid: its grey put together, and its place found.
const CELL_WORK: u64 = 30;

/// Reads a pattern dictionary segment's data (§7.4.4).
pub(crate) fn patterns(data: &[u8], meter: &mut Meter) -> Result<Vec<Rc<Bitmap>>, Error> {
    let mut bits = Bits::new(data);
    let flags = bits.u8()?;
    let (width, height) = (bits.u8()?, bits.u8()?);
    let last = bits.u32()?;
    if width == 0 || height == 0 || last >= MAX_PATTERNS {
        return Err(Error::Corrupt("a pattern dictionary of no sensible size"));
    }
    let count = last.saturating_add(1);
    let total = count.saturating_mul(u32::from(width));
    let template = flags >> 1 & 3;
    let left = i8::try_from(width).map_or(i8::MIN, i8::saturating_neg);
    let (all, whole) = if flags & 1 == 1 {
        let (bitmap, _, whole) = generic::fax(bits.rest(), total, u32::from(height), meter)?;
        (bitmap, whole)
    } else {
        let region = Generic {
            width: total,
            height: u32::from(height),
            template,
            adaptive: [(left, 0), (-3, -1), (2, -2), (-2, -2)],
            typical: false,
            skip: None,
        };
        let mut contexts = arith::contexts(generic::context_count(template), meter)?;
        region.decode(&mut Decoder::new(bits.rest()), &mut contexts, meter)?
    };
    if !whole {
        return Err(Error::Corrupt("a pattern dictionary that ends early"));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(usize::try_from(count).unwrap_or(0)).map_err(|_e| Error::OutOfMemory)?;
    for n in 0..count {
        let x = n.saturating_mul(u32::from(width));
        out.push(Rc::new(all.columns(x, u32::from(width), meter)?));
    }
    Ok(out)
}

/// The grid: how many cells, where the first is, and the way from one to the next, in 1/256ths of
/// a pixel.
struct Grid {
    width: u32,
    height: u32,
    x: i64,
    y: i64,
    across: i64,
    down: i64,
}

impl Grid {
    /// Where cell `n` of row `m` lies.
    fn at(&self, m: u32, n: u32) -> (i64, i64) {
        let (m, n) = (i64::from(m), i64::from(n));
        let x = self.x.saturating_add(m.saturating_mul(self.down));
        let y = self.y.saturating_add(m.saturating_mul(self.across));
        (
            x.saturating_add(n.saturating_mul(self.across)) >> 8,
            y.saturating_sub(n.saturating_mul(self.down)) >> 8,
        )
    }
}

/// Decodes a halftone region of `width × height` pixels from what follows its region information
/// (§7.4.5), and says whether all of it was there.
pub(crate) fn region(
    data: &[u8],
    width: u32,
    height: u32,
    patterns: &[Rc<Bitmap>],
    meter: &mut Meter,
) -> Result<(Bitmap, bool), Error> {
    let mut bits = Bits::new(data);
    let flags = bits.u8()?;
    let grid = Grid {
        width: bits.u32()?,
        height: bits.u32()?,
        x: i64::from(bits.i32()?),
        y: i64::from(bits.i32()?),
        across: i64::from(bits.u16()?),
        down: i64::from(bits.u16()?),
    };
    let first = patterns.first().ok_or(Error::Corrupt("a halftone with no patterns"))?;
    let mut out = Bitmap::new(width, height, meter)?;
    if flags >> 7 == 1 {
        out.blacken();
    }
    // A row of no cells is still gone through.
    let cells = u64::from(grid.width).saturating_add(1).saturating_mul(u64::from(grid.height));
    meter.spend(cells.saturating_mul(CELL_WORK))?;
    let template = flags >> 1 & 3;
    let combine = Combine::from_code(u32::from(flags >> 4 & 7));

    // Cells that would fall outside the region altogether are not coded.
    let skip = if flags >> 3 & 1 == 1 {
        let mut skip = Bitmap::new(grid.width, grid.height, meter)?;
        let mut row = Vec::new();
        for m in 0..grid.height {
            row.clear();
            for n in 0..grid.width {
                let (x, y) = grid.at(m, n);
                let outside = x.saturating_add(i64::from(first.width)) <= 0
                    || x >= i64::from(width)
                    || y.saturating_add(i64::from(first.height)) <= 0
                    || y >= i64::from(height);
                row.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
                row.push(u8::from(outside));
            }
            skip.store(m, &row);
        }
        Some(skip)
    } else {
        None
    };

    // The greys, a plane for each bit, highest first; each but the first says only where it
    // differs from the one before (Annex C.5).
    let mut planes: Vec<Bitmap> = Vec::new();
    let mut whole = true;
    let (mut decoder, mut contexts) = (Decoder::new(bits.rest()), Vec::new());
    if flags & 1 == 0 {
        contexts = arith::contexts(generic::context_count(template), meter)?;
    }
    let beside: Offset = (if template <= 1 { 3 } else { 2 }, -1);
    for _ in 0..bits_for(patterns.len()) {
        let (mut plane, all) = if flags & 1 == 1 {
            let (plane, used, all) = generic::fax(bits.rest(), grid.width, grid.height, meter)?;
            let _read = bits.bytes(used)?;
            (plane, all)
        } else {
            let region = Generic {
                width: grid.width,
                height: grid.height,
                template,
                adaptive: [beside, (-3, -1), (2, -2), (-2, -2)],
                typical: false,
                skip: skip.as_ref(),
            };
            region.decode(&mut decoder, &mut contexts, meter)?
        };
        whole &= all;
        if let Some(higher) = planes.last() {
            plane.draw(higher, 0, 0, Combine::Xor, meter)?;
        }
        planes.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
        planes.push(plane);
        if !all {
            // The planes that did not come would be noise: leave the region as it is.
            return Ok((out, false));
        }
    }
    for m in 0..grid.height {
        for n in 0..grid.width {
            let (column, row) = (i64::from(n), i64::from(m));
            let grey = planes
                .iter()
                .fold(0usize, |grey, plane| grey << 1 | usize::from(plane.get(column, row)));
            // A grey past the last pattern is drawn as it, as `PDFium` does.
            let pattern = patterns.get(grey).or(patterns.last()).unwrap_or(first);
            let (x, y) = grid.at(m, n);
            out.draw(pattern, x, y, combine, meter)?;
        }
    }
    Ok((out, whole))
}
