//! A code-block's coefficients, bit-plane by bit-plane (T.800 Annex D): three passes over each
//! plane, their bits read by the arithmetic decoder or, where the style says so, as they are.

use mainsheet_mq::{Context, Decoder};

/// The style bits of Table A.19: later planes' first two passes bypass the arithmetic coder;
/// contexts begin anew with each pass; each pass ends its codeword; contexts do not look at the
/// stripe below; and a cleanup pass ends with a mark.
pub(crate) const BYPASS: u8 = 1;
const RESET: u8 = 2;
pub(crate) const TERMINATED: u8 = 4;
const CAUSAL: u8 = 8;
const MARKED: u8 = 32;

/// What is known of a coefficient and around it: which of its neighbours are significant (N, S,
/// W, E, then the corners), whether it is, whether this plane's first pass took it, whether it was
/// refined before, and which of the first four neighbours are negative.
type Flags = u16;
// One bit each, in the order just given; `AROUND` is all eight neighbours.
const NORTH: Flags = 1;
const SOUTH: Flags = 1 << 1;
const WEST: Flags = 1 << 2;
const EAST: Flags = 1 << 3;
const NORTH_WEST: Flags = 1 << 4;
const NORTH_EAST: Flags = 1 << 5;
const SOUTH_WEST: Flags = 1 << 6;
const SOUTH_EAST: Flags = 1 << 7;
const AROUND: Flags = 0xFF;
const SIGNIFICANT: Flags = 1 << 8;
const TAKEN: Flags = 1 << 9;
const REFINED: Flags = 1 << 10;
/// A neighbour's sign lies this far above its significance.
const SIGNS: u32 = 11;

/// The first context of each kind (Table D.7's order): 9 for significance, 5 for signs, 3 for
/// refinement, one for runs, one for bits as likely one way as the other.
const SIGN: u8 = 9;
const REFINE: u8 = 14;
const RUN: usize = 17;
const UNIFORM: usize = 18;

/// The contexts as a block begins (Table D.7): a state in the upper bits of each.
const FRESH: [Context; 19] =
    [4 << 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3 << 1, 46 << 1];

/// The significance context (Table D.1) by the neighbours' flags, for bands of vertical high
/// frequencies and the lowest one, of horizontal, and of both.
const SIGNIFICANCE: [[u8; 256]; 3] = [significance(0), significance(1), significance(2)];

const fn significance(kind: u8) -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut rest: &mut [u8] = &mut table;
    let mut flags: Flags = 0;
    while let Some((slot, after)) = rest.split_first_mut() {
        let across = (flags & (WEST | EAST)).count_ones();
        let along = (flags & (NORTH | SOUTH)).count_ones();
        let corners = (flags & 0xF0).count_ones();
        let (first, second) = if kind == 1 { (along, across) } else { (across, along) };
        *slot = if kind == 2 {
            match (corners, first.wrapping_add(second)) {
                (3.., _) => 8,
                (2, 1..) => 7,
                (2, _) => 6,
                (1, 2..) => 5,
                (1, 1) => 4,
                (1, _) => 3,
                (_, 2..) => 2,
                (_, 1) => 1,
                _ => 0,
            }
        } else {
            match (first, second, corners) {
                (2.., _, _) => 8,
                (1, 1.., _) => 7,
                (1, _, 1..) => 6,
                (1, _, _) => 5,
                (_, 2.., _) => 4,
                (_, 1, _) => 3,
                (_, _, 2..) => 2,
                (_, _, 1) => 1,
                _ => 0,
            }
        };
        rest = after;
        flags = flags.wrapping_add(1);
    }
    table
}

/// The sign context and whether the bit is turned (Tables D.2 and D.3), by the first four
/// neighbours' significance and, above it, signs.
const SIGNED: [(u8, u8); 256] = signed();

const fn signed() -> [(u8, u8); 256] {
    /// What two neighbours together say: positive, negative, or nothing.
    const fn both(flags: Flags, one: Flags, other: Flags) -> i8 {
        const fn single(flags: Flags, which: Flags) -> i8 {
            if flags & which == 0 {
                0
            } else if flags & which << 4 == 0 {
                1
            } else {
                -1
            }
        }
        match single(flags, one).wrapping_add(single(flags, other)) {
            1.. => 1,
            0 => 0,
            _ => -1,
        }
    }
    let mut table = [(0u8, 0u8); 256];
    let mut rest: &mut [(u8, u8)] = &mut table;
    let mut flags: Flags = 0;
    while let Some((slot, after)) = rest.split_first_mut() {
        *slot = match (both(flags, WEST, EAST), both(flags, NORTH, SOUTH)) {
            (1, 1) => (SIGN + 4, 0),
            (1, 0) => (SIGN + 3, 0),
            (1, _) => (SIGN + 2, 0),
            (0, 1) => (SIGN + 1, 0),
            (0, 0) => (SIGN, 0),
            (0, _) => (SIGN + 1, 1),
            (_, 1) => (SIGN + 2, 1),
            (_, 0) => (SIGN + 3, 1),
            _ => (SIGN + 4, 1),
        };
        rest = after;
        flags = flags.wrapping_add(1);
    }
    table
}

/// Bits as they are (D.6): after a byte of 1s the next has seven, and past the end are 1s.
struct Raw<'a> {
    data: &'a [u8],
    at: usize,
    byte: u8,
    left: u8,
}

impl Raw<'_> {
    fn bit(&mut self) -> u8 {
        if self.left == 0 {
            let next = self.data.get(self.at).copied().unwrap_or(0xFF);
            if self.byte == 0xFF && next > 0x8F {
                self.left = 8;
            } else {
                self.left = if self.byte == 0xFF { 7 } else { 8 };
                self.byte = next;
                self.at = self.at.saturating_add(1);
            }
        }
        self.left = self.left.saturating_sub(1);
        self.byte.wrapping_shr(self.left.into()) & 1
    }
}

/// Where a pass's bits come from.
enum Source<'a> {
    Coded(Decoder<'a>),
    Raw(Raw<'a>),
}

/// The flags of four coefficients, one below another: a stripe's part of a column, which each pass
/// goes down before it goes on to the next.
pub(crate) type Column = [Flags; 4];

/// How many [`Column`]s a block needs: one more on every side, for the edges' neighbours.
pub(crate) fn columns(width: usize, height: usize) -> usize {
    width.saturating_add(2).saturating_mul(height.div_ceil(4).saturating_add(2))
}

/// Room for one block's work, used again for the next.
#[derive(Debug, Default)]
pub(crate) struct Scratch {
    pub(crate) flags: Vec<Column>,
    /// The coefficients, row by row, with one bit below the units.
    pub(crate) values: Vec<i32>,
    /// The block's data, its chunks joined; and each codeword segment's end in it, and passes.
    pub(crate) data: Vec<u8>,
    pub(crate) segments: Vec<(usize, u8)>,
}

/// A block to decode.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Shape {
    pub(crate) width: usize,
    pub(crate) height: usize,
    /// 0 to 3: the lowest band, HL, LH, HH.
    pub(crate) kind: u8,
    pub(crate) style: u8,
    /// The bit-planes coded, a region of interest's shift included; and the plane from which on
    /// the arithmetic coder may be bypassed, the shift left out.
    pub(crate) planes: u8,
    pub(crate) bypass_from: i16,
    /// Its data was cut short: decoding stops where the data does.
    pub(crate) cut: bool,
}

struct Work<'s> {
    flags: &'s mut [Column],
    values: &'s mut [i32],
    width: usize,
    height: usize,
    /// Columns a stripe: one more than the width on either side.
    stride: usize,
    table: &'static [u8; 256],
    causal: bool,
    contexts: [Context; 19],
}

/// Decodes the block whose data is in `scratch` into its values, which are zeros to begin with, as
/// the flags are.
pub(crate) fn decode(scratch: &mut Scratch, shape: Shape) {
    let kind = match shape.kind {
        1 => 1,
        3 => 2,
        _ => 0,
    };
    let [first, ..] = &SIGNIFICANCE;
    let mut work = Work {
        flags: &mut scratch.flags,
        values: &mut scratch.values,
        width: shape.width,
        height: shape.height,
        stride: shape.width.saturating_add(2),
        table: SIGNIFICANCE.get(kind).unwrap_or(first),
        causal: shape.style & CAUSAL != 0,
        contexts: FRESH,
    };
    let mut plane = shape.planes;
    let mut pass = 2u8;
    let mut from = 0usize;
    for &(end, passes) in &scratch.segments {
        let data = scratch.data.get(from..end).unwrap_or_default();
        from = end;
        let bypass = shape.style & BYPASS != 0 && pass < 2 && i16::from(plane) <= shape.bypass_from;
        let mut source = if bypass {
            Source::Raw(Raw { data, at: 0, byte: 0, left: 0 })
        } else {
            Source::Coded(Decoder::new(data))
        };
        for _ in 0..passes {
            let over = match &source {
                Source::Coded(d) => d.exhausted(),
                Source::Raw(r) => r.at > r.data.len(),
            };
            if plane == 0 || (shape.cut && over) {
                return;
            }
            // The bit this plane gives, and the half below it that stands for what is not known.
            let one = 1i32.wrapping_shl(plane.into());
            match (&mut source, pass) {
                (Source::Coded(d), 0) => {
                    work.significance(one | one >> 1, false, |c, cx| {
                        c.get_mut(cx).map_or(0, |c| d.bit(c))
                    });
                }
                (Source::Raw(r), 0) => work.significance(one | one >> 1, true, |_, _| r.bit()),
                (Source::Coded(d), 1) => {
                    work.refinement(one >> 1, |c, cx| c.get_mut(cx).map_or(0, |c| d.bit(c)));
                }
                (Source::Raw(r), 1) => work.refinement(one >> 1, |_, _| r.bit()),
                (Source::Coded(d), _) => work.cleanup(one | one >> 1, d, shape.style & MARKED != 0),
                // A cleanup pass is never raw.
                (Source::Raw(_), _) => return,
            }
            if shape.style & RESET != 0 && !bypass {
                work.contexts = FRESH;
            }
            (pass, plane) = if pass == 2 {
                (0, plane.saturating_sub(1))
            } else {
                (pass.saturating_add(1), plane)
            };
        }
    }
}

impl Work<'_> {
    /// The place of a stripe's column `x`.
    #[inline]
    fn at(&self, stripe: usize, x: usize) -> usize {
        stripe.wrapping_add(1).wrapping_mul(self.stride).wrapping_add(x).wrapping_add(1)
    }

    #[inline]
    fn column(&self, at: usize) -> Column {
        self.flags.get(at).copied().unwrap_or_default()
    }

    /// How many rows the stripe has: four, or what the last has.
    #[inline]
    fn rows(&self, stripe: usize) -> usize {
        self.height.saturating_sub(stripe.wrapping_mul(4)).min(4)
    }

    #[inline]
    fn mark(&mut self, at: usize, row: usize, flags: Flags) {
        if let Some(slot) = self.flags.get_mut(at).and_then(|c| c.get_mut(row)) {
            *slot |= flags;
        }
    }

    /// Makes a coefficient significant: its value, and what its neighbours know.
    #[inline]
    fn become_significant(&mut self, spot: Spot, value: i32, negative: u8) {
        let Spot { at, x, stripe, row } = spot;
        let place = stripe.wrapping_mul(4).wrapping_add(row).wrapping_mul(self.width);
        if let Some(slot) = self.values.get_mut(place.wrapping_add(x)) {
            *slot = if negative == 1 { value.wrapping_neg() } else { value };
        }
        let sign = if negative == 1 { AROUND } else { 0 };
        let told = |side: Flags| side | (side & sign).wrapping_shl(SIGNS);
        let (left, right) = (at.wrapping_sub(1), at.wrapping_add(1));
        self.mark(at, row, SIGNIFICANT);
        self.mark(left, row, told(EAST));
        self.mark(right, row, told(WEST));
        // The row below, which may be the next stripe's first.
        let (down, first) = if row == 3 { (self.stride, 0) } else { (0, row.wrapping_add(1)) };
        self.mark(at.wrapping_add(down), first, told(NORTH));
        self.mark(left.wrapping_add(down), first, NORTH_EAST);
        self.mark(right.wrapping_add(down), first, NORTH_WEST);
        // And the one above: the stripe above does not look at this one where contexts are causal.
        if row > 0 || !self.causal {
            let (up, last) = if row == 0 { (self.stride, 3) } else { (0, row.wrapping_sub(1)) };
            self.mark(at.wrapping_sub(up), last, told(SOUTH));
            self.mark(left.wrapping_sub(up), last, SOUTH_EAST);
            self.mark(right.wrapping_sub(up), last, SOUTH_WEST);
        }
    }

    /// The context of a sign, and whether it is turned.
    #[inline]
    fn sign_context(flags: Flags) -> (usize, u8) {
        let index = (flags & 0x0F) | (flags.wrapping_shr(SIGNS) & 0x0F) << 4;
        let (context, turned) = SIGNED.get(usize::from(index)).copied().unwrap_or((SIGN, 0));
        (usize::from(context), turned)
    }

    #[inline]
    fn significance_context(&self, flags: Flags) -> usize {
        self.table.get(usize::from(flags & AROUND)).copied().unwrap_or(0).into()
    }

    /// The first pass (D.3.1): what is not significant, beside something that is. `raw` for bits
    /// as they are, whose signs are not turned.
    #[inline]
    fn significance(
        &mut self,
        value: i32,
        raw: bool,
        mut bit: impl FnMut(&mut [Context; 19], usize) -> u8,
    ) {
        for stripe in 0..self.height.div_ceil(4) {
            let rows = self.rows(stripe);
            for x in 0..self.width {
                let at = self.at(stripe, x);
                // Nothing is near any of the four: as nothing in this column changes that before
                // the pass has gone by, it is passed over.
                if self.column(at).iter().fold(0, |all, f| all | f) & AROUND == 0 {
                    continue;
                }
                for row in 0..rows {
                    let flags = self.column(at).get(row).copied().unwrap_or(0);
                    if flags & SIGNIFICANT != 0 || flags & AROUND == 0 {
                        continue;
                    }
                    let context = self.significance_context(flags);
                    if bit(&mut self.contexts, context) == 1 {
                        let (context, turned) = Self::sign_context(flags);
                        let turned = if raw { 0 } else { turned };
                        let negative = bit(&mut self.contexts, context) ^ turned;
                        self.become_significant(Spot { at, x, stripe, row }, value, negative);
                    }
                    self.mark(at, row, TAKEN);
                }
            }
        }
    }

    /// The second pass (D.3.3): one more bit of what was significant before this plane.
    #[inline]
    fn refinement(&mut self, half: i32, mut bit: impl FnMut(&mut [Context; 19], usize) -> u8) {
        for stripe in 0..self.height.div_ceil(4) {
            let top = stripe.wrapping_mul(4).wrapping_mul(self.width);
            for x in 0..self.width {
                let at = self.at(stripe, x);
                let mut column = self.column(at);
                if column.iter().fold(0, |all, f| all | f) & SIGNIFICANT == 0 {
                    continue;
                }
                // Nothing becomes significant in this pass, so the column stands as it is.
                let mut place = top.wrapping_add(x);
                for flags in &mut column {
                    if *flags & (SIGNIFICANT | TAKEN) == SIGNIFICANT {
                        let context =
                            if *flags & REFINED != 0 { 2 } else { u8::from(*flags & AROUND != 0) };
                        let context = usize::from(REFINE.wrapping_add(context));
                        let up = bit(&mut self.contexts, context) == 1;
                        if let Some(slot) = self.values.get_mut(place) {
                            // Away from zero for a 1, towards it for a 0.
                            let away = up != (*slot < 0);
                            *slot =
                                slot.wrapping_add(if away { half } else { half.wrapping_neg() });
                        }
                        *flags |= REFINED;
                    }
                    place = place.wrapping_add(self.width);
                }
                if let Some(slot) = self.flags.get_mut(at) {
                    *slot = column;
                }
            }
        }
    }

    /// The third pass (D.3.4): all that is left, four at a time where nothing is near.
    fn cleanup(&mut self, value: i32, decoder: &mut Decoder<'_>, marked: bool) {
        let mut bit = |contexts: &mut [Context; 19], cx: usize| {
            contexts.get_mut(cx).map_or(0, |c| decoder.bit(c))
        };
        for stripe in 0..self.height.div_ceil(4) {
            let rows = self.rows(stripe);
            for x in 0..self.width {
                let at = self.at(stripe, x);
                let column = self.column(at);
                let mut from = 0usize;
                let mut found = false;
                let any = column.iter().fold(0, |all, f| all | f);
                if rows == 4 && any & (AROUND | SIGNIFICANT | TAKEN) == 0 {
                    if bit(&mut self.contexts, RUN) == 0 {
                        continue;
                    }
                    let high = bit(&mut self.contexts, UNIFORM);
                    let low = bit(&mut self.contexts, UNIFORM);
                    from = usize::from(high << 1 | low);
                    found = true;
                }
                for row in from..rows {
                    let flags = self.column(at).get(row).copied().unwrap_or(0);
                    if !found && flags & (SIGNIFICANT | TAKEN) != 0 {
                        continue;
                    }
                    let context = self.significance_context(flags);
                    if found || bit(&mut self.contexts, context) == 1 {
                        let (context, turned) = Self::sign_context(flags);
                        let negative = bit(&mut self.contexts, context) ^ turned;
                        self.become_significant(Spot { at, x, stripe, row }, value, negative);
                    }
                    found = false;
                }
            }
        }
        for flags in self.flags.as_flattened_mut() {
            *flags &= !TAKEN;
        }
        if marked {
            for _ in 0..4 {
                let _mark = bit(&mut self.contexts, UNIFORM);
            }
        }
    }
}

/// Where a coefficient is: its column's place among the flags, and its own.
#[derive(Debug, Clone, Copy)]
struct Spot {
    at: usize,
    x: usize,
    stripe: usize,
    row: usize,
}
