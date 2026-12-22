//! Symbol dictionaries (T.88 §6.5): bitmaps, mostly letters, that text regions place.

use std::rc::Rc;

use crate::arith::{self, Context, Decoder};
use crate::bitmap::{Bitmap, Combine};
use crate::generic::{self, Generic, Offset, Refinement, RefinementKind};
use crate::huffman::{Bits, Table};
use crate::text::{self, Contexts, Corner, Source, Tables, Text};
use crate::{Error, Meter};

/// The most symbols one dictionary may add or give: far past any page's (the test suite has one of
/// 2^18; `PDFium` stops at 65 535). Each is paid for as it comes; this bounds what is made for as
/// many as are claimed, a number's contexts, to 4 MiB.
pub(crate) const MAX_SYMBOLS: u32 = 1 << 20;

/// A dictionary to decode (Table 13).
#[derive(Debug)]
pub(crate) struct Dictionary<'a> {
    /// Its numbers' tables, if it is Huffman coded.
    pub(crate) huffman: Option<DictionaryTables>,
    /// Symbols can be made of others, or refine one.
    pub(crate) refinement: Option<RefinementKind>,
    pub(crate) template: u8,
    pub(crate) adaptive: [Offset; 4],
    /// The symbols of the dictionaries it builds on.
    pub(crate) given: &'a [Rc<Bitmap>],
    pub(crate) new: u32,
    pub(crate) exported: u32,
}

#[derive(Debug)]
pub(crate) struct DictionaryTables {
    pub(crate) height: Rc<Table>,
    pub(crate) width: Rc<Table>,
    /// The bytes of a height class's bitmap.
    pub(crate) size: Rc<Table>,
    /// How many symbols one is made of.
    pub(crate) instances: Rc<Table>,
}

/// The contexts a dictionary leaves for a later one to go on from.
#[derive(Debug, Default)]
pub(crate) struct Learned {
    pub(crate) generic: Vec<Context>,
    pub(crate) refining: Vec<Context>,
}

impl Learned {
    /// A copy, paid for as new contexts are.
    pub(crate) fn again(&self, meter: &mut Meter) -> Result<Self, Error> {
        let mut copy = |from: &[Context]| {
            let mut to = arith::contexts(from.len(), meter)?;
            for (t, f) in to.iter_mut().zip(from) {
                *t = *f;
            }
            Ok(to)
        };
        Ok(Self { generic: copy(&self.generic)?, refining: copy(&self.refining)? })
    }

    pub(crate) fn bytes(&self) -> usize {
        let size = |list: &Vec<Context>| std::mem::size_of_val(list.as_slice());
        size(&self.generic).saturating_add(size(&self.refining))
    }
}

/// The bits that number `count` things.
pub(crate) fn bits_for(count: usize) -> u32 {
    usize::BITS.saturating_sub(count.saturating_sub(1).leading_zeros())
}

/// Where a dictionary's numbers come from.
enum Numbers<'d> {
    Arithmetic { decoder: Decoder<'d>, contexts: Box<[arith::IntContexts; 4]>, text: Box<Contexts> },
    Huffman { bits: Bits<'d>, tables: DictionaryTables, text: Option<Box<Tables>> },
}

/// The places of a dictionary's own numbers among its contexts.
const HEIGHT: usize = 0;
const WIDTH: usize = 1;
const INSTANCES: usize = 2;
const EXPORT: usize = 3;

impl Numbers<'_> {
    /// A number of one of the dictionary's own kinds; `table` is its table when Huffman coded.
    fn read(
        &mut self,
        kind: usize,
        table: fn(&DictionaryTables) -> &Table,
        meter: &mut Meter,
    ) -> Result<Option<i64>, Error> {
        match self {
            Self::Arithmetic { decoder, contexts, .. } => {
                let contexts = contexts.get_mut(kind).ok_or(Error::Corrupt("no such number"))?;
                decoder.integer(contexts, meter)
            }
            Self::Huffman { bits, tables, .. } => table(tables).read(bits, meter),
        }
    }
}

impl Dictionary<'_> {
    /// The symbols exported, `learned` holding the contexts to start from and then those left.
    pub(crate) fn decode(
        mut self,
        data: &[u8],
        learned: &mut Learned,
        meter: &mut Meter,
    ) -> Result<Vec<Rc<Bitmap>>, Error> {
        let new = usize::try_from(self.new).map_err(|_e| Error::TooLarge)?;
        let total = self.given.len().saturating_add(new);
        let huffman = self.huffman.take();
        // A Huffman-coded number has at least one bit.
        let id_bits = bits_for(total).max(u32::from(huffman.is_some()));
        if learned.generic.is_empty() && huffman.is_none() {
            learned.generic = arith::contexts(generic::context_count(self.template), meter)?;
        }
        if let Some(kind) = self.refinement
            && learned.refining.is_empty()
        {
            learned.refining = arith::contexts(kind.contexts(), meter)?;
        }
        let mut numbers = match huffman {
            None => Numbers::Arithmetic {
                decoder: Decoder::new(data),
                contexts: Box::new([[0; 512]; 4]),
                text: Box::new(Contexts::new(id_bits, meter)?),
            },
            Some(tables) => {
                let text = if self.refinement.is_some() {
                    Some(Box::new(aggregate_tables(total, id_bits, meter)?))
                } else {
                    None
                };
                Numbers::Huffman { bits: Bits::new(data), tables, text }
            }
        };
        let mut symbols: Vec<Rc<Bitmap>> = Vec::new();
        symbols.try_reserve(self.given.len()).map_err(|_e| Error::OutOfMemory)?;
        symbols.extend(self.given.iter().cloned());
        let mut height = 0i64;
        while symbols.len() < total {
            let step = numbers.read(HEIGHT, |t| &t.height, meter)?;
            height = height.saturating_add(step.ok_or(Error::Corrupt("a height out of band"))?);
            let rows = u32::try_from(height).map_err(|_e| Error::Corrupt("a height below 0"))?;
            self.class(rows, total, id_bits, &mut numbers, &mut symbols, learned, meter)?;
        }
        self.export(&mut numbers, &symbols, meter)
    }

    /// The symbols of one height.
    #[expect(clippy::too_many_arguments, reason = "the state of a dictionary, once per height")]
    fn class(
        &self,
        height: u32,
        total: usize,
        id_bits: u32,
        numbers: &mut Numbers<'_>,
        symbols: &mut Vec<Rc<Bitmap>>,
        learned: &mut Learned,
        meter: &mut Meter,
    ) -> Result<(), Error> {
        let mut width = 0i64;
        let mut widths: Vec<u32> = Vec::new();
        while let Some(step) = numbers.read(WIDTH, |t| &t.width, meter)? {
            if symbols.len().saturating_add(widths.len()) >= total {
                return Err(Error::Corrupt("more symbols than were announced"));
            }
            width = width.saturating_add(step);
            let columns = u32::try_from(width).map_err(|_e| Error::Corrupt("a width below 0"))?;
            symbols.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
            let bitmap = match (self.refinement, &mut *numbers) {
                (Some(kind), numbers) => {
                    made(columns, height, kind, id_bits, numbers, symbols, learned, meter)?
                }
                (None, Numbers::Arithmetic { decoder, .. }) => {
                    let region = Generic {
                        width: columns,
                        height,
                        template: self.template,
                        adaptive: self.adaptive,
                        typical: false,
                        skip: None,
                    };
                    let (bitmap, whole) = region.decode(decoder, &mut learned.generic, meter)?;
                    if !whole {
                        return Err(Error::Corrupt("arithmetic data that ends early"));
                    }
                    Rc::new(bitmap)
                }
                (None, Numbers::Huffman { .. }) => {
                    // All of the class's symbols come side by side, after their widths.
                    widths.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
                    widths.push(columns);
                    continue;
                }
            };
            symbols.push(bitmap);
        }
        if let Numbers::Huffman { bits, tables, .. } = numbers
            && !widths.is_empty()
        {
            strip(&widths, height, bits, tables, symbols, meter)?;
        }
        Ok(())
    }

    /// Which symbols later segments see (§6.5.10): runs of those that are not and those that are.
    fn export(
        &self,
        numbers: &mut Numbers<'_>,
        symbols: &[Rc<Bitmap>],
        meter: &mut Meter,
    ) -> Result<Vec<Rc<Bitmap>>, Error> {
        let mut out = Vec::new();
        let (mut at, mut exporting, mut empty) = (0usize, false, 0u32);
        // Coded with a table of its own, B.1, whichever the others are.
        let table = match numbers {
            Numbers::Huffman { .. } => Some(Table::standard(1, meter)?),
            Numbers::Arithmetic { .. } => None,
        };
        while at < symbols.len() {
            let run = match (&mut *numbers, &table) {
                (Numbers::Huffman { bits, .. }, Some(table)) => table.read(bits, meter)?,
                (numbers, _) => numbers.read(EXPORT, |t| &t.size, meter)?,
            };
            let run = run
                .and_then(|n| usize::try_from(n).ok())
                .ok_or(Error::Corrupt("a run of exports below nothing"))?;
            // Two empty runs in a row can only be damage, and could go on for ever.
            empty = if run == 0 { empty.saturating_add(1) } else { 0 };
            let end = at.saturating_add(run);
            let these = symbols.get(at..end).filter(|_| empty < 4);
            let these = these.ok_or(Error::Corrupt("a run of exports past the symbols"))?;
            if exporting {
                out.try_reserve(these.len()).map_err(|_e| Error::OutOfMemory)?;
                out.extend(these.iter().cloned());
            }
            meter.spend(u64::try_from(run).unwrap_or(u64::MAX))?;
            (at, exporting) = (end, !exporting);
        }
        if u32::try_from(out.len()).ok() != Some(self.exported) {
            return Err(Error::Corrupt("not as many exports as were announced"));
        }
        Ok(out)
    }
}

/// A symbol made of others: one refined, or several placed as in a text region (§6.5.8.2).
#[expect(clippy::too_many_arguments, reason = "the state of a dictionary, once per symbol")]
fn made(
    width: u32,
    height: u32,
    kind: RefinementKind,
    id_bits: u32,
    numbers: &mut Numbers<'_>,
    symbols: &[Rc<Bitmap>],
    learned: &mut Learned,
    meter: &mut Meter,
) -> Result<Rc<Bitmap>, Error> {
    let instances = numbers.read(INSTANCES, |t| &t.instances, meter)?;
    let instances = instances
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(Error::Corrupt("a symbol made of no number of others"))?;
    if instances != 1 {
        let text = Text {
            width,
            height,
            instances,
            strip_bits: 0,
            corner: Corner::TopLeft,
            transposed: false,
            combine: Combine::Or,
            black: false,
            offset: 0,
            refinement: Some(kind),
            symbols,
            id_bits,
        };
        let mut source = match numbers {
            Numbers::Arithmetic { decoder, text, .. } => Source::Arithmetic(decoder, text),
            Numbers::Huffman { bits, text, .. } => {
                let tables = text.as_deref().ok_or(Error::Corrupt("no tables for symbols"))?;
                Source::Huffman(bits, tables)
            }
        };
        let (bitmap, whole) = text.decode(&mut source, &mut learned.refining, meter)?;
        if !whole {
            return Err(Error::Corrupt("a symbol made of others that is damaged"));
        }
        return Ok(Rc::new(bitmap));
    }
    let missing = Error::Corrupt("a symbol there is not");
    let some = |v: Option<i64>| v.ok_or(Error::Corrupt("an offset out of band"));
    let refine = |id: usize, dx: i64, dy: i64| -> Result<Refinement<'_>, Error> {
        let reference = symbols.get(id).ok_or(missing)?;
        Ok(Refinement { width, height, kind, reference, dx, dy, typical: false })
    };
    let (bitmap, whole) = match numbers {
        Numbers::Arithmetic { decoder, text, .. } => {
            let id = decoder.symbol(&mut text.id, id_bits, meter)?;
            let dx = some(decoder.integer(&mut text.x, meter)?)?;
            let dy = some(decoder.integer(&mut text.y, meter)?)?;
            refine(id, dx, dy)?.decode(decoder, &mut learned.refining, meter)?
        }
        Numbers::Huffman { bits, text, .. } => {
            let tables = text.as_deref().ok_or(Error::Corrupt("no tables for symbols"))?;
            let id = usize::try_from(bits.bits(id_bits)?).unwrap_or(usize::MAX);
            let dx = tables.x.number(bits, meter)?;
            let dy = tables.y.number(bits, meter)?;
            let size = tables.size.number(bits, meter)?;
            let refinement = refine(id, dx, dy)?;
            text::refine_bytes(&refinement, size, bits, &mut learned.refining, meter)?
        }
    };
    if !whole {
        return Err(Error::Corrupt("arithmetic data that ends early"));
    }
    Ok(Rc::new(bitmap))
}

/// The symbols of a height class, cut from the one bitmap that holds them side by side (§6.5.9).
fn strip(
    widths: &[u32],
    height: u32,
    bits: &mut Bits<'_>,
    tables: &DictionaryTables,
    symbols: &mut Vec<Rc<Bitmap>>,
    meter: &mut Meter,
) -> Result<(), Error> {
    let total = widths.iter().fold(0u32, |sum, &w| sum.saturating_add(w));
    let size = tables.size.number(bits, meter)?;
    let size = usize::try_from(size).map_err(|_e| Error::Corrupt("a size below nothing"))?;
    bits.align();
    let bitmap = if size == 0 {
        // Not compressed at all.
        let mut bitmap = Bitmap::new(total, height, meter)?;
        let rows = bits.bytes(bitmap.data.len())?;
        for (slot, &byte) in bitmap.data.iter_mut().zip(rows) {
            *slot = byte;
        }
        bitmap
    } else {
        let (bitmap, _, whole) = generic::fax(bits.bytes(size)?, total, height, meter)?;
        if !whole {
            return Err(Error::Corrupt("damaged fax data"));
        }
        bitmap
    };
    let mut x = 0u32;
    symbols.try_reserve(widths.len()).map_err(|_e| Error::OutOfMemory)?;
    for &width in widths {
        symbols.push(Rc::new(bitmap.columns(x, width, meter)?));
        x = x.saturating_add(width);
    }
    Ok(())
}

/// The tables for symbols made of others, which the standard fixes (Table 17).
fn aggregate_tables(total: usize, id_bits: u32, meter: &mut Meter) -> Result<Tables, Error> {
    let mut lengths = Vec::new();
    lengths.try_reserve_exact(total).map_err(|_e| Error::OutOfMemory)?;
    lengths.resize(total, u8::try_from(id_bits).unwrap_or(u8::MAX));
    let mut standard = |number| Table::standard(number, meter).map(Rc::new);
    let offsets = standard(15)?;
    Ok(Tables {
        first: standard(6)?,
        next: standard(8)?,
        strip: standard(11)?,
        width: Rc::clone(&offsets),
        height: Rc::clone(&offsets),
        x: Rc::clone(&offsets),
        y: offsets,
        size: standard(1)?,
        id: Rc::new(Table::of_lengths(&lengths, meter)?),
    })
}
