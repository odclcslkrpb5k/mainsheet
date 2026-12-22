//! Text regions (T.88 §6.4): symbols from dictionaries, placed one after another along strips.

use std::rc::Rc;

use crate::arith::{self, Context, Decoder, IntContexts};
use crate::bitmap::{Bitmap, Combine};
use crate::generic::{Refinement, RefinementKind};
use crate::huffman::{Bits, Table};
use crate::{Error, Meter};

/// Work per symbol placed, besides reading its numbers and drawing it.
const INSTANCE_WORK: u64 = 60;

/// Which of its corners a symbol is placed by, `REFCORNER`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Corner {
    BottomLeft,
    TopLeft,
    BottomRight,
    TopRight,
}

impl Corner {
    pub(crate) fn from_code(code: u32) -> Self {
        match code & 3 {
            0 => Self::BottomLeft,
            1 => Self::TopLeft,
            2 => Self::BottomRight,
            _ => Self::TopRight,
        }
    }

    fn is_right(self) -> bool {
        matches!(self, Self::BottomRight | Self::TopRight)
    }

    fn is_bottom(self) -> bool {
        matches!(self, Self::BottomLeft | Self::BottomRight)
    }
}

/// A text region to decode (Table 9).
#[derive(Debug)]
pub(crate) struct Text<'a> {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) instances: u32,
    /// The logarithm of a strip's height.
    pub(crate) strip_bits: u32,
    pub(crate) corner: Corner,
    /// Strips run down the page instead of across it.
    pub(crate) transposed: bool,
    pub(crate) combine: Combine,
    pub(crate) black: bool,
    /// Added between one symbol and the next.
    pub(crate) offset: i64,
    /// How symbols can be refined where they are placed, if they can.
    pub(crate) refinement: Option<RefinementKind>,
    pub(crate) symbols: &'a [Rc<Bitmap>],
    /// Bits in a symbol's number.
    pub(crate) id_bits: u32,
}

/// The contexts of a text region's numbers.
#[derive(Debug)]
pub(crate) struct Contexts {
    strip: IntContexts,
    first: IntContexts,
    next: IntContexts,
    within: IntContexts,
    refined: IntContexts,
    width: IntContexts,
    height: IntContexts,
    pub(crate) x: IntContexts,
    pub(crate) y: IntContexts,
    pub(crate) id: Vec<Context>,
}

impl Contexts {
    pub(crate) fn new(id_bits: u32, meter: &mut Meter) -> Result<Self, Error> {
        let zero = [0; 512];
        let ids = 1usize.checked_shl(id_bits.saturating_add(1)).ok_or(Error::TooLarge)?;
        Ok(Self {
            strip: zero,
            first: zero,
            next: zero,
            within: zero,
            refined: zero,
            width: zero,
            height: zero,
            x: zero,
            y: zero,
            id: arith::contexts(ids, meter)?,
        })
    }
}

/// The tables of a text region's numbers.
#[derive(Debug)]
pub(crate) struct Tables {
    pub(crate) first: Rc<Table>,
    pub(crate) next: Rc<Table>,
    pub(crate) strip: Rc<Table>,
    pub(crate) width: Rc<Table>,
    pub(crate) height: Rc<Table>,
    pub(crate) x: Rc<Table>,
    pub(crate) y: Rc<Table>,
    /// The bytes a refinement takes.
    pub(crate) size: Rc<Table>,
    pub(crate) id: Rc<Table>,
}

/// Where a text region's numbers come from.
pub(crate) enum Source<'s, 'd> {
    Arithmetic(&'s mut Decoder<'d>, &'s mut Contexts),
    Huffman(&'s mut Bits<'d>, &'s Tables),
}

/// A number whose reading allows no out-of-band value.
fn some(value: Option<i64>) -> Result<i64, Error> {
    value.ok_or(Error::Corrupt("an out-of-band value where a number belongs"))
}

impl Text<'_> {
    /// The region, and whether all of it decoded: damage ends it, with the symbols placed so far.
    pub(crate) fn decode(
        &self,
        source: &mut Source<'_, '_>,
        refining: &mut [Context],
        meter: &mut Meter,
    ) -> Result<(Bitmap, bool), Error> {
        let mut out = Bitmap::new(self.width, self.height, meter)?;
        if self.black {
            out.blacken();
        }
        match self.place(&mut out, source, refining, meter) {
            Ok(()) => Ok((out, true)),
            Err(Error::Corrupt(_)) => Ok((out, false)),
            Err(e) => Err(e),
        }
    }

    fn place(
        &self,
        out: &mut Bitmap,
        source: &mut Source<'_, '_>,
        refining: &mut [Context],
        meter: &mut Meter,
    ) -> Result<(), Error> {
        let strips = 1i64.wrapping_shl(self.strip_bits);
        let mut strip = strip_step(source, meter)?.saturating_mul(strips).saturating_neg();
        let (mut first, mut placed) = (0i64, 0u32);
        while placed < self.instances {
            strip = strip.saturating_add(strip_step(source, meter)?.saturating_mul(strips));
            let step = match source {
                Source::Arithmetic(d, cx) => some(d.integer(&mut cx.first, meter)?)?,
                Source::Huffman(bits, tables) => tables.first.number(bits, meter)?,
            };
            first = first.saturating_add(step);
            let mut along = first;
            loop {
                meter.spend(INSTANCE_WORK)?;
                let within = match source {
                    _ if self.strip_bits == 0 => 0,
                    Source::Arithmetic(d, cx) => some(d.integer(&mut cx.within, meter)?)?,
                    Source::Huffman(bits, _) => i64::from(bits.bits(self.strip_bits)?),
                };
                let across = strip.saturating_add(within);
                let symbol = self.symbol(source, refining, meter)?;
                along = self.put(out, &symbol, along, across, meter)?;
                placed = placed.saturating_add(1);
                // The strip's end is coded even after the last symbol.
                let gap = match source {
                    Source::Arithmetic(d, cx) => d.integer(&mut cx.next, meter)?,
                    Source::Huffman(bits, tables) => tables.next.read(bits, meter)?,
                };
                let Some(gap) = gap else { break };
                if placed >= self.instances {
                    break;
                }
                along = along.saturating_add(gap).saturating_add(self.offset);
            }
        }
        Ok(())
    }

    /// The next symbol, refined if the data says so.
    fn symbol(
        &self,
        source: &mut Source<'_, '_>,
        refining: &mut [Context],
        meter: &mut Meter,
    ) -> Result<Rc<Bitmap>, Error> {
        let id = match source {
            Source::Arithmetic(d, cx) => d.symbol(&mut cx.id, self.id_bits, meter)?,
            Source::Huffman(bits, tables) => {
                usize::try_from(tables.id.number(bits, meter)?).unwrap_or(usize::MAX)
            }
        };
        let symbol = self.symbols.get(id).ok_or(Error::Corrupt("a symbol there is not"))?;
        let Some(kind) = self.refinement else { return Ok(Rc::clone(symbol)) };
        let refined = match source {
            Source::Arithmetic(d, cx) => some(d.integer(&mut cx.refined, meter)?)? != 0,
            Source::Huffman(bits, _) => bits.bit()? == 1,
        };
        if !refined {
            return Ok(Rc::clone(symbol));
        }
        let [dw, dh, dx, dy] = match source {
            Source::Arithmetic(d, cx) => [
                some(d.integer(&mut cx.width, meter)?)?,
                some(d.integer(&mut cx.height, meter)?)?,
                some(d.integer(&mut cx.x, meter)?)?,
                some(d.integer(&mut cx.y, meter)?)?,
            ],
            Source::Huffman(bits, tables) => [
                tables.width.number(bits, meter)?,
                tables.height.number(bits, meter)?,
                tables.x.number(bits, meter)?,
                tables.y.number(bits, meter)?,
            ],
        };
        let side = |old: u32, change: i64| {
            u32::try_from(i64::from(old).saturating_add(change))
                .map_err(|_e| Error::Corrupt("a refined symbol of no size"))
        };
        let refinement = Refinement {
            width: side(symbol.width, dw)?,
            height: side(symbol.height, dh)?,
            kind,
            reference: symbol,
            dx: dw.div_euclid(2).saturating_add(dx),
            dy: dh.div_euclid(2).saturating_add(dy),
            typical: false,
        };
        let (bitmap, whole) = match source {
            Source::Arithmetic(d, _) => refinement.decode(d, refining, meter)?,
            Source::Huffman(bits, tables) => {
                let bytes = tables.size.number(bits, meter)?;
                refine_bytes(&refinement, bytes, bits, refining, meter)?
            }
        };
        if !whole {
            return Err(Error::Corrupt("arithmetic data that ends early"));
        }
        Ok(Rc::new(bitmap))
    }

    /// Draws `symbol` at `along` its strip, returning where the next is counted from.
    fn put(
        &self,
        out: &mut Bitmap,
        symbol: &Bitmap,
        along: i64,
        across: i64,
        meter: &mut Meter,
    ) -> Result<i64, Error> {
        let (width, height) = (i64::from(symbol.width), i64::from(symbol.height));
        // A symbol placed by its far end begins that much later; one placed by its near end leaves
        // the next that much further on (§6.4.5, 3c vi to x).
        let (length, far) = if self.transposed {
            (height.saturating_sub(1), self.corner.is_bottom())
        } else {
            (width.saturating_sub(1), self.corner.is_right())
        };
        let along = if far { along.saturating_add(length) } else { along };
        let (x, y) = if self.transposed { (across, along) } else { (along, across) };
        let x = if self.corner.is_right() { x.saturating_sub(width).saturating_add(1) } else { x };
        let y =
            if self.corner.is_bottom() { y.saturating_sub(height).saturating_add(1) } else { y };
        out.draw(symbol, x, y, self.combine, meter)?;
        Ok(if far { along } else { along.saturating_add(length) })
    }
}

/// How far on the next strip is, in strips.
fn strip_step(source: &mut Source<'_, '_>, meter: &mut Meter) -> Result<i64, Error> {
    match source {
        Source::Arithmetic(d, cx) => some(d.integer(&mut cx.strip, meter)?),
        Source::Huffman(bits, tables) => tables.strip.number(bits, meter),
    }
}

/// Decodes a refinement from the next `size` whole bytes: arithmetic data amid Huffman codes.
pub(crate) fn refine_bytes(
    refinement: &Refinement<'_>,
    size: i64,
    bits: &mut Bits<'_>,
    refining: &mut [Context],
    meter: &mut Meter,
) -> Result<(Bitmap, bool), Error> {
    bits.align();
    let size = usize::try_from(size).map_err(|_e| Error::Corrupt("a size below nothing"))?;
    let mut decoder = Decoder::new(bits.bytes(size)?);
    refinement.decode(&mut decoder, refining, meter)
}
