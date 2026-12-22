//! Generic regions (T.88 §6.2), coded arithmetically pixel by pixel or as fax data, and
//! refinements of a bitmap (§6.3).

use crate::arith::{Context, Decoder};
use crate::bitmap::{Bitmap, bit};
use crate::{Error, Meter};

/// Work per pixel decoded in a generic region, its context made and its bit decoded.
const PIXEL_WORK: u64 = 14;
/// Work per pixel of a refinement: up to ten pixels fetched one by one.
const REFINED_WORK: u64 = 40;
/// Work per row besides its pixels: its buffers turned over and packed.
const ROW_WORK: u64 = 40;

/// An adaptive pixel, relative to the one decoded.
pub(crate) type Offset = (i8, i8);

/// How a template makes a context (Figures 3 to 6): from the pixels before this one in its row,
/// from windows on the two rows above, and from the adaptive pixels between. The numbering is
/// free, contexts all starting alike, but for the one typical prediction uses.
struct Template {
    /// Pixels before this one.
    here: u32,
    /// The bits of the adaptive pixels.
    adaptive: &'static [u32],
    /// The row above: how far right of this pixel its window ends, how wide it is, and its place.
    near: (usize, u32, u32),
    /// The same of the row above that.
    far: (usize, u32, u32),
    /// The context that says whether a row is like the one above (Figures 8 to 11).
    typical: usize,
    contexts: usize,
}

/// The four templates of Figures 3 to 6, by number: which pixels before the one decoded make its
/// context, and the context that says a row is like the one above (Figures 8 to 11).
const TEMPLATES: [Template; 4] = [
    Template {
        here: 4,
        adaptive: &[4, 10, 11, 15],
        near: (2, 5, 5),
        far: (1, 3, 12),
        typical: 0x9B25,
        contexts: 1 << 16,
    },
    Template {
        here: 3,
        adaptive: &[3],
        near: (2, 5, 4),
        far: (2, 4, 9),
        typical: 0x0795,
        contexts: 1 << 13,
    },
    Template {
        here: 2,
        adaptive: &[2],
        near: (1, 4, 3),
        far: (1, 3, 7),
        typical: 0x00E5,
        contexts: 1 << 10,
    },
    Template {
        here: 4,
        adaptive: &[4],
        near: (1, 5, 5),
        far: (0, 0, 0),
        typical: 0x0195,
        contexts: 1 << 10,
    },
];

fn template(number: u8) -> &'static Template {
    let [first, ..] = &TEMPLATES;
    TEMPLATES.get(usize::from(number)).unwrap_or(first)
}

/// How many contexts template `number` has.
pub(crate) fn context_count(number: u8) -> usize {
    template(number).contexts
}

/// How many adaptive pixels it has.
pub(crate) fn adaptive_count(number: u8) -> usize {
    template(number).adaptive.len()
}

/// A generic region to decode.
#[derive(Debug)]
pub(crate) struct Generic<'a> {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) template: u8,
    pub(crate) adaptive: [Offset; 4],
    /// Rows like the one above are said to be so.
    pub(crate) typical: bool,
    /// Pixels not coded, which are white.
    pub(crate) skip: Option<&'a Bitmap>,
}

/// `N` rows to work in, `width` pixels of a byte each, paid for.
fn rows<const N: usize>(width: usize, meter: &mut Meter) -> Result<[Vec<u8>; N], Error> {
    meter.scratch(width.saturating_mul(N))?;
    let mut rows = [const { Vec::new() }; N];
    for row in &mut rows {
        row.try_reserve_exact(width).map_err(|_e| Error::OutOfMemory)?;
        row.resize(width, 0);
    }
    Ok(rows)
}

/// Pixel `x` of a row of a byte a pixel: 0 outside.
#[inline]
fn pixel(row: &[u8], x: i64) -> u8 {
    usize::try_from(x).ok().and_then(|x| row.get(x)).copied().unwrap_or(0)
}

/// The window on `row` before its first shift: its first `ahead` pixels.
fn window(row: &[u8], ahead: usize) -> usize {
    (0..ahead).fold(0, |w, x| w << 1 | usize::from(row.get(x).copied().unwrap_or(0)))
}

/// The low `bits` bits.
fn low(bits: u32) -> usize {
    1usize.wrapping_shl(bits).wrapping_sub(1)
}

impl Generic<'_> {
    /// The region, and whether the data lasted: rows past its end are white.
    pub(crate) fn decode(
        &self,
        decoder: &mut Decoder<'_>,
        contexts: &mut [Context],
        meter: &mut Meter,
    ) -> Result<(Bitmap, bool), Error> {
        let mut out = Bitmap::new(self.width, self.height, meter)?;
        let t = template(self.template);
        let width = usize::try_from(self.width).map_err(|_e| Error::TooLarge)?;
        let [mut here, mut near, mut far] = rows(width, meter)?;
        let mut like_above = 0u8;
        for y in 0..self.height {
            meter
                .spend(u64::from(self.width).saturating_mul(PIXEL_WORK).saturating_add(ROW_WORK))?;
            if decoder.exhausted() {
                return Ok((out, false));
            }
            if self.typical {
                like_above ^= contexts.get_mut(t.typical).map_or(0, |cx| decoder.bit(cx));
            }
            if like_above == 1 {
                here.copy_from_slice_or_clear(&near);
            } else {
                here.fill(0);
                self.row(y, t, decoder, contexts, (&mut here, &near, &far), &out);
            }
            out.store(y, &here);
            // This row becomes the one above, and that one the one above it.
            std::mem::swap(&mut far, &mut near);
            std::mem::swap(&mut near, &mut here);
        }
        Ok((out, true))
    }

    fn row(
        &self,
        y: u32,
        t: &Template,
        decoder: &mut Decoder<'_>,
        contexts: &mut [Context],
        (here, near, far): (&mut Vec<u8>, &[u8], &[u8]),
        above: &Bitmap,
    ) {
        let (near_ahead, near_bits, near_place) = t.near;
        let (far_ahead, far_bits, far_place) = t.far;
        let mut before = 0usize;
        let (mut n, mut f) = (window(near, near_ahead), window(far, far_ahead));
        for x in 0..here.len() {
            let next = |row: &[u8], ahead: usize| {
                usize::from(row.get(x.saturating_add(ahead)).copied().unwrap_or(0))
            };
            n = (n << 1 | next(near, near_ahead)) & low(near_bits);
            f = (f << 1 | next(far, far_ahead)) & low(far_bits);
            let column = i64::try_from(x).unwrap_or(i64::MAX);
            if self.skip.is_some_and(|skip| skip.get(column, i64::from(y)) == 1) {
                before = (before << 1) & low(t.here);
                continue;
            }
            let mut context = before | n << near_place | f << far_place;
            for (&(dx, dy), &place) in self.adaptive.iter().zip(t.adaptive) {
                let at = column.saturating_add(i64::from(dx));
                let value = match dy {
                    0 => pixel(here, at),
                    -1 => pixel(near, at),
                    -2 => pixel(far, at),
                    _ => above.get(at, i64::from(y).saturating_add(i64::from(dy))),
                };
                context |= usize::from(value).wrapping_shl(place);
            }
            let value = contexts.get_mut(context).map_or(0, |cx| decoder.bit(cx));
            if let Some(slot) = here.get_mut(x) {
                *slot = value;
            }
            before = (before << 1 | usize::from(value)) & low(t.here);
        }
    }
}

/// `copy_from_slice` for rows known to be as long as each other, with no way to panic.
trait CopyRow {
    fn copy_from_slice_or_clear(&mut self, from: &[u8]);
}

impl CopyRow for Vec<u8> {
    fn copy_from_slice_or_clear(&mut self, from: &[u8]) {
        for (slot, &value) in self.iter_mut().zip(from) {
            *slot = value;
        }
    }
}

/// A region coded as fax data (Group 4, §6.2.6): the bitmap, the bytes it took, and whether all of
/// it was there.
pub(crate) fn fax(
    data: &[u8],
    width: u32,
    height: u32,
    meter: &mut Meter,
) -> Result<(Bitmap, usize, bool), Error> {
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    let bytes = u64::from(width.div_ceil(8)).saturating_mul(u64::from(height));
    meter.bitmap(width, height, bytes)?;
    if pixels == 0 {
        return Ok((Bitmap::new(width, height, meter)?, 0, true));
    }
    let params = paranoid_ccitt::Params {
        coding: paranoid_ccitt::Coding::Group4,
        columns: width,
        rows: Some(height),
        byte_align: false,
        lsb_first: false,
    };
    let limits = paranoid_ccitt::Limits {
        max_side: u32::MAX,
        max_pixels: meter.max_pixels(),
        max_work: meter.remaining(),
    };
    let mut work = 0;
    let image = paranoid_ccitt::decode_metered(data, params, limits, &mut work);
    meter.spend(work)?;
    match image {
        Ok(image) => {
            let bitmap = Bitmap::packed(width, height, image.stride, image.data);
            Ok((bitmap, image.consumed, image.complete))
        }
        Err(paranoid_ccitt::Error::Corrupt) => Err(Error::Corrupt("fax data that is none")),
        Err(paranoid_ccitt::Error::TooLarge { .. }) => Err(Error::TooLarge),
        Err(paranoid_ccitt::Error::WorkLimit) => Err(Error::WorkLimit),
        Err(paranoid_ccitt::Error::OutOfMemory) => Err(Error::OutOfMemory),
    }
}

/// A bitmap coded as the changes to another.
#[derive(Debug)]
pub(crate) struct Refinement<'a> {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) kind: RefinementKind,
    pub(crate) reference: &'a Bitmap,
    /// Where the reference's top left pixel lies.
    pub(crate) dx: i64,
    pub(crate) dy: i64,
    /// Rows whose pixels follow a flat reference are said to.
    pub(crate) typical: bool,
}

/// The template (Figures 12 and 13), and the adaptive pixels of the first: one of the bitmap, one
/// of the reference.
#[derive(Debug, Clone, Copy)]
pub(crate) enum RefinementKind {
    Thirteen([Offset; 2]),
    Ten,
}

impl RefinementKind {
    pub(crate) fn contexts(self) -> usize {
        match self {
            Self::Thirteen(_) => 1 << 13,
            Self::Ten => 1 << 10,
        }
    }

    /// The context for a row's typical prediction (Figures 14 and 15): all white but the
    /// reference's pixel here.
    fn typical(self) -> usize {
        match self {
            Self::Thirteen(_) => 1 << 8,
            Self::Ten => 1 << 7,
        }
    }
}

impl Refinement<'_> {
    pub(crate) fn decode(
        &self,
        decoder: &mut Decoder<'_>,
        contexts: &mut [Context],
        meter: &mut Meter,
    ) -> Result<(Bitmap, bool), Error> {
        let mut out = Bitmap::new(self.width, self.height, meter)?;
        let width = usize::try_from(self.width).map_err(|_e| Error::TooLarge)?;
        let [mut here, mut near] = rows(width, meter)?;
        let mut predicted = 0u8;
        for y in 0..self.height {
            meter.spend(
                u64::from(self.width).saturating_mul(REFINED_WORK).saturating_add(ROW_WORK),
            )?;
            if decoder.exhausted() {
                return Ok((out, false));
            }
            if self.typical {
                let typical = contexts.get_mut(self.kind.typical());
                predicted ^= typical.map_or(0, |cx| decoder.bit(cx));
            }
            here.fill(0);
            let row = i64::from(y).saturating_sub(self.dy);
            let rows = [row.saturating_sub(1), row, row.saturating_add(1)];
            let [up, level, down] = rows.map(|row| self.reference.row(row));
            for x in 0..width {
                let column = i64::try_from(x).unwrap_or(i64::MAX);
                let at = column.saturating_sub(self.dx);
                // The reference is white outside; `bit` reads a row's padding as white too.
                let from = |row: &[u8], dx: i64| usize::from(bit(row, at.saturating_add(dx)));
                if predicted == 1 {
                    let first = from(level, 0);
                    let flat = [up, level, down]
                        .iter()
                        .all(|row| [-1, 0, 1].iter().all(|&dx| from(row, dx) == first));
                    if flat {
                        if let Some(slot) = here.get_mut(x) {
                            *slot = u8::from(first == 1);
                        }
                        continue;
                    }
                }
                let drawn =
                    |row: &[u8], dx: i64| usize::from(pixel(row, column.saturating_add(dx)));
                let shared = drawn(&here, -1) | drawn(&near, 1) << 1 | drawn(&near, 0) << 2;
                let context = match self.kind {
                    RefinementKind::Thirteen([(ax, ay), (bx, by)]) => {
                        let own = match ay {
                            0 => drawn(&here, i64::from(ax)),
                            -1 => drawn(&near, i64::from(ax)),
                            _ => {
                                let y = i64::from(y).saturating_add(i64::from(ay));
                                usize::from(out.get(column.saturating_add(i64::from(ax)), y))
                            }
                        };
                        let theirs = self.reference.get(
                            at.saturating_add(i64::from(bx)),
                            row.saturating_add(i64::from(by)),
                        );
                        shared
                            | own << 3
                            | from(down, 1) << 4
                            | from(down, 0) << 5
                            | from(down, -1) << 6
                            | from(level, 1) << 7
                            | from(level, 0) << 8
                            | from(level, -1) << 9
                            | from(up, 1) << 10
                            | from(up, 0) << 11
                            | usize::from(theirs) << 12
                    }
                    RefinementKind::Ten => {
                        shared
                            | drawn(&near, -1) << 3
                            | from(down, 1) << 4
                            | from(down, 0) << 5
                            | from(level, 1) << 6
                            | from(level, 0) << 7
                            | from(level, -1) << 8
                            | from(up, 0) << 9
                    }
                };
                let value = contexts.get_mut(context).map_or(0, |cx| decoder.bit(cx));
                if let Some(slot) = here.get_mut(x) {
                    *slot = value;
                }
            }
            out.store(y, &here);
            std::mem::swap(&mut near, &mut here);
        }
        Ok((out, true))
    }
}
