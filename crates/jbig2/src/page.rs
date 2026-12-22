//! The segments (T.88 §7): their headers, what each kind says before its data, and the page they
//! are drawn on.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::arith::{self, Decoder};
use crate::bitmap::{Bitmap, Combine};
use crate::generic::{self, Generic, Offset, Refinement, RefinementKind};
use crate::halftone;
use crate::huffman::{Bits, Table};
use crate::symbols::{Dictionary, DictionaryTables, Learned, MAX_SYMBOLS, bits_for};
use crate::text::{Contexts, Corner, Source, Tables, Text};
use crate::{Error, Image, Meter};

/// Work per segment, and per segment it refers to.
const SEGMENT_WORK: u64 = 100;
const REFERENCE_WORK: u64 = 20;
/// A segment whose length is not known, which only a generic region's can be (§7.2.7).
const UNKNOWN: u32 = u32::MAX;

struct Segment<'a> {
    number: u32,
    kind: u8,
    refers: Vec<u32>,
    data: &'a [u8],
    /// Its data ends before it should.
    cut: bool,
}

/// What a segment leaves for later ones.
enum Kept {
    Symbols(Vec<Rc<Bitmap>>, Learned),
    Patterns(Vec<Rc<Bitmap>>),
    Table(Rc<Table>),
    /// An intermediate region, to be refined.
    Region(Bitmap),
}

impl Kept {
    /// The bytes it holds besides bitmaps.
    fn bytes(&self) -> u64 {
        let bytes = match self {
            Self::Symbols(list, learned) => {
                std::mem::size_of_val(list.as_slice()).saturating_add(learned.bytes())
            }
            Self::Patterns(list) => std::mem::size_of_val(list.as_slice()),
            Self::Table(table) => table.bytes(),
            Self::Region(_) => 0,
        };
        u64::try_from(bytes).unwrap_or(u64::MAX)
    }
}

/// What a region says before its own data (§7.4.1).
struct Region {
    width: u32,
    height: u32,
    x: i64,
    y: i64,
    combine: Combine,
}

/// The most symbols a segment may refer to: as many as one dictionary may have.
const MOST_REFERRED: usize = 1 << 20;

struct State {
    kept: BTreeMap<u32, Kept>,
    page: Option<Bitmap>,
    width: u32,
    height: u32,
    complete: bool,
}

pub(crate) fn decode(
    globals: &[u8],
    data: &[u8],
    width: u32,
    height: u32,
    meter: &mut Meter,
) -> Result<Image, Error> {
    let mut state = State { kept: BTreeMap::new(), page: None, width, height, complete: true };
    let mut first = None;
    for stream in [globals, data] {
        let mut bits = Bits::new(stream);
        while !bits.rest().is_empty() {
            let segment = match header(&mut bits, meter) {
                Ok(segment) => segment,
                Err(Error::Corrupt(what)) => {
                    // Without its header nothing says where the next segment is.
                    first = first.or(Some(Error::Corrupt(what)));
                    state.complete = false;
                    break;
                }
                Err(e) => return Err(e),
            };
            // The end of the page, or of the file.
            if matches!(segment.kind, 49 | 51) {
                break;
            }
            state.complete &= !segment.cut;
            match state.segment(&segment, meter) {
                Ok(()) => {}
                // A damaged segment costs only itself, and what refers to it.
                Err(e @ (Error::Corrupt(_) | Error::Unsupported(_))) => {
                    first = first.or(Some(e));
                    state.complete = false;
                }
                Err(e) => return Err(e),
            }
        }
    }
    let Some(page) = state.page else { return Err(first.unwrap_or(Error::Corrupt("no page"))) };
    Ok(Image { width, height, stride: page.stride, data: page.data, complete: state.complete })
}

/// A segment's header (§7.2), and its data.
fn header<'a>(bits: &mut Bits<'a>, meter: &mut Meter) -> Result<Segment<'a>, Error> {
    meter.spend(SEGMENT_WORK)?;
    let number = bits.u32()?;
    let flags = bits.u8()?;
    let short = bits.u8()?;
    let count = if short >> 5 == 7 {
        let rest = [bits.u8()?, bits.u8()?, bits.u8()?];
        let [b, c, d] = rest;
        let count = u32::from_be_bytes([short & 0x1F, b, c, d]);
        // A bit for each, and one for this segment, saying what later ones still need.
        let _retained = bits.bytes(usize::try_from(count / 8).unwrap_or(0).saturating_add(1))?;
        count
    } else {
        u32::from(short >> 5)
    };
    meter.spend(u64::from(count).saturating_mul(REFERENCE_WORK))?;
    let mut refers = Vec::new();
    for _ in 0..count {
        let reference = match number {
            0..=256 => u32::from(bits.u8()?),
            257..=65_536 => u32::from(bits.u16()?),
            _ => bits.u32()?,
        };
        refers.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
        refers.push(reference);
    }
    // The page it belongs to: PDF has one.
    let _page = if flags & 0x40 == 0 { u32::from(bits.u8()?) } else { bits.u32()? };
    let length = bits.u32()?;
    let rest = bits.rest();
    let wanted = if length == UNKNOWN {
        unknown_length(rest, meter)?
    } else {
        usize::try_from(length).unwrap_or(usize::MAX)
    };
    let cut = wanted > rest.len();
    let data = bits.bytes(wanted.min(rest.len()))?;
    Ok(Segment { number, kind: flags & 0x3F, refers, data, cut })
}

/// The length of a generic region that does not say: up to the bytes that end its coding, and the
/// count of its rows after them (§7.2.7).
fn unknown_length(data: &[u8], meter: &mut Meter) -> Result<usize, Error> {
    // The region's information, and its flags, whose lowest bit says how it is coded.
    let flags = data.get(REGION_BYTES).ok_or(Error::Corrupt("data that ends early"))?;
    let end: &[u8] = if flags & 1 == 1 { &[0x00, 0x00] } else { &[0xFF, 0xAC] };
    let start = REGION_BYTES.saturating_add(1);
    let body = data.get(start..).unwrap_or_default();
    meter.spend(u64::try_from(body.len()).unwrap_or(u64::MAX))?;
    let at = body.windows(2).position(|pair| pair == end);
    let at = at.ok_or(Error::Corrupt("a region of unknown length that does not end"))?;
    Ok(start.saturating_add(at).saturating_add(6))
}

/// Bytes of a region's information: four numbers, and how it is combined with the page.
const REGION_BYTES: usize = 17;

fn region(bits: &mut Bits<'_>) -> Result<Region, Error> {
    let (width, height) = (bits.u32()?, bits.u32()?);
    // Read as signed: a region can begin before the page does.
    let (x, y) = (bits.i32()?, bits.i32()?);
    let combine = Combine::from_code(u32::from(bits.u8()? & 7));
    Ok(Region { width, height, x: i64::from(x), y: i64::from(y), combine })
}

fn offset(bits: &mut Bits<'_>) -> Result<Offset, Error> {
    Ok((bits.i8()?, bits.i8()?))
}

/// A template's adaptive pixels.
fn adaptive(bits: &mut Bits<'_>, template: u8) -> Result<[Offset; 4], Error> {
    let mut out = [(0, 0); 4];
    for slot in out.iter_mut().take(generic::adaptive_count(template)) {
        *slot = offset(bits)?;
    }
    Ok(out)
}

/// The refinement template a flag names, with its adaptive pixels if it has any.
fn refinement(bits: &mut Bits<'_>, short: bool) -> Result<RefinementKind, Error> {
    if short {
        return Ok(RefinementKind::Ten);
    }
    Ok(RefinementKind::Thirteen([offset(bits)?, offset(bits)?]))
}

impl State {
    fn segment(&mut self, segment: &Segment<'_>, meter: &mut Meter) -> Result<(), Error> {
        let mut bits = Bits::new(segment.data);
        let kept = match segment.kind {
            0 => self.symbols(segment, &mut bits, meter)?,
            4 | 6 | 7 => {
                let info = region(&mut bits)?;
                let drawn = self.text(segment, &info, &mut bits, meter)?;
                return self.finish(segment, &info, drawn, meter);
            }
            16 => Kept::Patterns(halftone::patterns(segment.data, meter)?),
            20 | 22 | 23 => {
                let info = region(&mut bits)?;
                let patterns = segment.refers.iter().find_map(|r| match self.kept.get(r) {
                    Some(Kept::Patterns(patterns)) => Some(patterns.as_slice()),
                    _ => None,
                });
                let drawn = halftone::region(
                    bits.rest(),
                    info.width,
                    info.height,
                    patterns.unwrap_or_default(),
                    meter,
                )?;
                return self.finish(segment, &info, drawn, meter);
            }
            36 | 38 | 39 => {
                let info = region(&mut bits)?;
                let drawn = generic_region(&info, &mut bits, meter)?;
                return self.finish(segment, &info, drawn, meter);
            }
            40 | 42 | 43 => {
                let info = region(&mut bits)?;
                let drawn = self.refined(segment, &info, &mut bits, meter)?;
                return self.finish(segment, &info, drawn, meter);
            }
            48 => return self.page_information(&mut bits, meter),
            53 => Kept::Table(Rc::new(Table::parse(segment.data, meter)?)),
            // The end of a stripe, profiles, and comments say nothing of the picture.
            50 | 52 | 62 => return Ok(()),
            _ => return Err(Error::Unsupported("a kind of segment")),
        };
        self.keep(segment.number, kept, meter)
    }

    /// Leaves `kept` for later segments, counted first: the only way in.
    fn keep(&mut self, number: u32, kept: Kept, meter: &mut Meter) -> Result<(), Error> {
        meter.keep(kept.bytes())?;
        self.kept.insert(number, kept);
        Ok(())
    }

    /// The page (§7.4.8), made the size PDF says the image has, whatever it says itself.
    fn page_information(&mut self, bits: &mut Bits<'_>, meter: &mut Meter) -> Result<(), Error> {
        let _size_and_resolution = bits.bytes(16)?;
        let flags = bits.u8()?;
        if self.page.is_some() {
            return Err(Error::Corrupt("a second page"));
        }
        let mut page = Bitmap::new(self.width, self.height, meter)?;
        if flags & 4 != 0 {
            page.blacken();
        }
        self.page = Some(page);
        Ok(())
    }

    /// Draws a region on the page, or keeps an intermediate one.
    fn finish(
        &mut self,
        segment: &Segment<'_>,
        info: &Region,
        (bitmap, whole): (Bitmap, bool),
        meter: &mut Meter,
    ) -> Result<(), Error> {
        self.complete &= whole;
        if matches!(segment.kind, 4 | 20 | 36 | 40) {
            return self.keep(segment.number, Kept::Region(bitmap), meter);
        }
        let page = self.page.as_mut().ok_or(Error::Corrupt("a region before its page"))?;
        page.draw(&bitmap, info.x, info.y, info.combine, meter)
    }

    /// The symbols of every dictionary a segment refers to, in order.
    fn referred_symbols(
        &self,
        segment: &Segment<'_>,
        meter: &mut Meter,
    ) -> Result<Vec<Rc<Bitmap>>, Error> {
        let mut out = Vec::new();
        for number in &segment.refers {
            if let Some(Kept::Symbols(symbols, _)) = self.kept.get(number) {
                meter.spend(u64::try_from(symbols.len()).unwrap_or(u64::MAX).saturating_mul(4))?;
                // A dictionary can be named again and again.
                if symbols.len().saturating_add(out.len()) > MOST_REFERRED {
                    return Err(Error::Corrupt("too many symbols"));
                }
                out.try_reserve(symbols.len()).map_err(|_e| Error::OutOfMemory)?;
                out.extend(symbols.iter().cloned());
            }
        }
        Ok(out)
    }

    /// The tables a segment refers to, in order: each is used where a flag asks for one.
    fn referred_tables<'s>(&'s self, segment: &'s Segment<'_>) -> Given<'s> {
        Given { tables: &self.kept, refers: segment.refers.iter() }
    }

    fn symbols(
        &self,
        segment: &Segment<'_>,
        bits: &mut Bits<'_>,
        meter: &mut Meter,
    ) -> Result<Kept, Error> {
        let flags = u32::from(bits.u16()?);
        let is = |bit: u32| flags.wrapping_shr(bit) & 1 == 1;
        let template = u8::try_from(flags >> 10 & 3).unwrap_or(0);
        let huffman = if is(0) {
            let mut given = self.referred_tables(segment);
            Some(DictionaryTables {
                height: given.pick(flags >> 2 & 3, &[4, 5], meter)?,
                width: given.pick(flags >> 4 & 3, &[2, 3], meter)?,
                size: given.pick(flags >> 6 & 1, &[1], meter)?,
                // Asked for only when symbols are made of others.
                instances: given.pick(if is(1) { flags >> 7 & 1 } else { 0 }, &[1], meter)?,
            })
        } else {
            None
        };
        let adaptive = if is(0) { [(0, 0); 4] } else { adaptive(bits, template)? };
        let refinement = if is(1) { Some(refinement(bits, is(12))?) } else { None };
        let (exported, new) = (bits.u32()?, bits.u32()?);
        if new > MAX_SYMBOLS || exported > MAX_SYMBOLS {
            return Err(Error::Corrupt("too many symbols"));
        }
        // Contexts can go on from where the last dictionary referred to left them.
        let mut learned = Learned::default();
        if is(8) {
            let before = segment.refers.iter().rev().find_map(|r| match self.kept.get(r) {
                Some(Kept::Symbols(_, learned)) => Some(learned),
                _ => None,
            });
            if let Some(before) = before {
                learned = before.again(meter)?;
            }
            let fits = |have: usize, want: usize| have == 0 || have == want;
            let refining = refinement.map_or(0, RefinementKind::contexts);
            if !fits(learned.generic.len(), generic::context_count(template))
                || !fits(learned.refining.len(), refining)
            {
                return Err(Error::Corrupt("contexts of another template"));
            }
        }
        let given = self.referred_symbols(segment, meter)?;
        let dictionary =
            Dictionary { huffman, refinement, template, adaptive, given: &given, new, exported };
        let symbols = dictionary.decode(bits.rest(), &mut learned, meter)?;
        if !is(9) {
            learned = Learned::default();
        }
        Ok(Kept::Symbols(symbols, learned))
    }

    fn text(
        &self,
        segment: &Segment<'_>,
        info: &Region,
        bits: &mut Bits<'_>,
        meter: &mut Meter,
    ) -> Result<(Bitmap, bool), Error> {
        let flags = u32::from(bits.u16()?);
        let is = |bit: u32| flags.wrapping_shr(bit) & 1 == 1;
        let huffman = if is(0) { Some(u32::from(bits.u16()?)) } else { None };
        let refinement = if is(1) { Some(refinement(bits, is(15))?) } else { None };
        let instances = bits.u32()?;
        let symbols = self.referred_symbols(segment, meter)?;
        // Five bits, the highest a sign.
        let offset = i64::from(flags >> 10 & 31);
        let text = Text {
            width: info.width,
            height: info.height,
            instances,
            strip_bits: flags >> 2 & 3,
            corner: Corner::from_code(flags >> 4),
            transposed: is(6),
            combine: Combine::from_code(flags >> 7 & 3),
            black: is(9),
            offset: if offset > 15 { offset.saturating_sub(32) } else { offset },
            refinement,
            symbols: &symbols,
            id_bits: bits_for(symbols.len()),
        };
        let count = refinement.map_or(0, RefinementKind::contexts);
        let mut refining = arith::contexts(count, meter)?;
        let Some(fields) = huffman else {
            let mut decoder = Decoder::new(bits.rest());
            let mut contexts = Contexts::new(text.id_bits, meter)?;
            let mut source = Source::Arithmetic(&mut decoder, &mut contexts);
            return text.decode(&mut source, &mut refining, meter);
        };
        let mut given = self.referred_tables(segment);
        let tables = Tables {
            first: given.pick(fields & 3, &[6, 7], meter)?,
            next: given.pick(fields >> 2 & 3, &[8, 9, 10], meter)?,
            strip: given.pick(fields >> 4 & 3, &[11, 12, 13], meter)?,
            width: given.pick(fields >> 6 & 3, &[14, 15], meter)?,
            height: given.pick(fields >> 8 & 3, &[14, 15], meter)?,
            x: given.pick(fields >> 10 & 3, &[14, 15], meter)?,
            y: given.pick(fields >> 12 & 3, &[14, 15], meter)?,
            size: given.pick(fields >> 14 & 1, &[1], meter)?,
            id: Rc::new(symbol_codes(symbols.len(), bits, meter)?),
        };
        text.decode(&mut Source::Huffman(bits, &tables), &mut refining, meter)
    }

    /// A region that refines another: an intermediate one, or the page as it is there (§7.4.7).
    fn refined(
        &self,
        segment: &Segment<'_>,
        info: &Region,
        bits: &mut Bits<'_>,
        meter: &mut Meter,
    ) -> Result<(Bitmap, bool), Error> {
        let flags = bits.u8()?;
        let kind = refinement(bits, flags & 1 == 1)?;
        let referred = segment.refers.iter().find_map(|r| match self.kept.get(r) {
            Some(Kept::Region(bitmap)) => Some(bitmap),
            _ => None,
        });
        let under;
        let reference = if let Some(bitmap) = referred {
            bitmap
        } else {
            let page = self.page.as_ref().ok_or(Error::Corrupt("a region before its page"))?;
            let mut part = Bitmap::new(info.width, info.height, meter)?;
            let (x, y) = (info.x.saturating_neg(), info.y.saturating_neg());
            part.draw(page, x, y, Combine::Replace, meter)?;
            under = part;
            &under
        };
        let refinement = Refinement {
            width: info.width,
            height: info.height,
            kind,
            reference,
            dx: 0,
            dy: 0,
            typical: flags & 2 != 0,
        };
        let mut contexts = arith::contexts(kind.contexts(), meter)?;
        refinement.decode(&mut Decoder::new(bits.rest()), &mut contexts, meter)
    }
}

/// The tables a segment refers to, taken one by one.
struct Given<'s> {
    tables: &'s BTreeMap<u32, Kept>,
    refers: std::slice::Iter<'s, u32>,
}

impl Given<'_> {
    /// The table a field names: one of the standard's, or, past them, the next one referred to.
    fn pick(
        &mut self,
        field: u32,
        standard: &[usize],
        meter: &mut Meter,
    ) -> Result<Rc<Table>, Error> {
        let field = usize::try_from(field).unwrap_or(usize::MAX);
        if let Some(&number) = standard.get(field) {
            return Table::standard(number, meter).map(Rc::new);
        }
        let next = self.refers.find_map(|r| match self.tables.get(r) {
            Some(Kept::Table(table)) => Some(Rc::clone(table)),
            _ => None,
        });
        next.ok_or(Error::Corrupt("a Huffman table there is not"))
    }
}

/// The codes of a Huffman-coded text region's symbols: their lengths, themselves coded in runs
/// (§7.4.3.1.7).
fn symbol_codes(count: usize, bits: &mut Bits<'_>, meter: &mut Meter) -> Result<Table, Error> {
    let mut runs = [0u8; 35];
    for length in &mut runs {
        *length = u8::try_from(bits.bits(4)?).unwrap_or(0);
    }
    let runs = Table::of_lengths(&runs, meter)?;
    let mut lengths: Vec<u8> = Vec::new();
    lengths.try_reserve_exact(count).map_err(|_e| Error::OutOfMemory)?;
    while lengths.len() < count {
        let code = runs.number(bits, meter)?;
        let (length, times) = match code {
            32 => {
                let last = lengths.last().copied();
                (last.ok_or(Error::Corrupt("a run of nothing"))?, bits.bits(2)?.saturating_add(3))
            }
            33 => (0, bits.bits(3)?.saturating_add(3)),
            34 => (0, bits.bits(7)?.saturating_add(11)),
            length => (u8::try_from(length).unwrap_or(0), 1),
        };
        let times = usize::try_from(times).unwrap_or(0);
        lengths.extend(std::iter::repeat_n(length, times.min(count.saturating_sub(lengths.len()))));
    }
    bits.align();
    Table::of_lengths(&lengths, meter)
}

fn generic_region(
    info: &Region,
    bits: &mut Bits<'_>,
    meter: &mut Meter,
) -> Result<(Bitmap, bool), Error> {
    let flags = bits.u8()?;
    if flags & 1 == 1 {
        let (bitmap, _, whole) = generic::fax(bits.rest(), info.width, info.height, meter)?;
        return Ok((bitmap, whole));
    }
    let template = flags >> 1 & 3;
    if flags & 0x10 != 0 && template == 0 {
        return Err(Error::Unsupported("the template of twelve adaptive pixels"));
    }
    let region = Generic {
        width: info.width,
        height: info.height,
        template,
        adaptive: adaptive(bits, template)?,
        typical: flags & 8 != 0,
        skip: None,
    };
    let mut contexts = arith::contexts(generic::context_count(template), meter)?;
    region.decode(&mut Decoder::new(bits.rest()), &mut contexts, meter)
}
