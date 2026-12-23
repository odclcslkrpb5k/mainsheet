//! The codestream's markers (T.800 Annex A): the main header, and each tile's parts with what their
//! headers change.

use std::ops::Range;
use std::rc::Rc;

use crate::{Error, Meter, halved};

/// A component as SIZ has it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Kind {
    pub(crate) precision: u8,
    pub(crate) signed: bool,
    pub(crate) dx: u32,
    pub(crate) dy: u32,
}

/// The reference grid (Annex B.2): the image's area, and the tiles'.
#[derive(Debug)]
pub(crate) struct Size {
    pub(crate) x0: u32,
    pub(crate) y0: u32,
    pub(crate) x1: u32,
    pub(crate) y1: u32,
    /// A tile's sides, and the first one's corner.
    across: u32,
    down: u32,
    left: u32,
    top: u32,
    pub(crate) components: Vec<Kind>,
}

/// An area, its far sides excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Area {
    pub(crate) x0: u32,
    pub(crate) y0: u32,
    pub(crate) x1: u32,
    pub(crate) y1: u32,
}

impl Area {
    pub(crate) fn width(self) -> u32 {
        self.x1.saturating_sub(self.x0)
    }

    pub(crate) fn height(self) -> u32 {
        self.y1.saturating_sub(self.y0)
    }

    pub(crate) fn is_empty(self) -> bool {
        self.width() == 0 || self.height() == 0
    }

    /// This area on a grid `2^shift` times as coarse.
    pub(crate) fn halved(self, shift: u8) -> Self {
        Self {
            x0: halved(self.x0, shift),
            y0: halved(self.y0, shift),
            x1: halved(self.x1, shift),
            y1: halved(self.y1, shift),
        }
    }

    /// This area on the grid of a component.
    fn of(self, kind: Kind) -> Self {
        let up = |n: u32, step: u32| n.div_ceil(step.max(1));
        Self {
            x0: up(self.x0, kind.dx),
            y0: up(self.y0, kind.dy),
            x1: up(self.x1, kind.dx),
            y1: up(self.y1, kind.dy),
        }
    }
}

impl Size {
    fn parse(data: &[u8]) -> Result<Self, Error> {
        let mut read = Read(data);
        let capabilities = read.u16()?;
        if capabilities & 0x4000 != 0 {
            return Err(Error::Unsupported("the high-throughput coding of part 15"));
        }
        let mut next = || read.u32();
        let (x1, y1, x0, y0) = (next()?, next()?, next()?, next()?);
        let (across, down, left, top) = (next()?, next()?, next()?, next()?);
        let count = read.u16()?;
        let reaches = |start: u32, length: u32, from: u32| {
            start <= from && start.checked_add(length).is_none_or(|end| end > from)
        };
        if x0 >= x1 || y0 >= y1 || !reaches(left, across, x0) || !reaches(top, down, y0) {
            return Err(Error::Corrupt("an image or tiles of no size"));
        }
        let mut components = Vec::new();
        for _ in 0..count {
            let (depth, dx, dy) = (read.u8()?, read.u8()?, read.u8()?);
            let precision = (depth & 0x7F).saturating_add(1);
            if dx == 0 || dy == 0 || precision > 38 {
                return Err(Error::Corrupt("a component of no sensible size"));
            }
            components.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
            let (dx, dy) = (u32::from(dx), u32::from(dy));
            components.push(Kind { precision, signed: depth & 0x80 != 0, dx, dy });
        }
        if components.is_empty() {
            return Err(Error::Corrupt("an image of no components"));
        }
        Ok(Self { x0, y0, x1, y1, across, down, left, top, components })
    }

    pub(crate) fn area(&self) -> Area {
        Area { x0: self.x0, y0: self.y0, x1: self.x1, y1: self.y1 }
    }

    /// The image's sides, halved `reduce` times.
    pub(crate) fn reduced(&self, reduce: u8) -> (u32, u32) {
        let area = self.area().halved(reduce);
        (area.width(), area.height())
    }

    /// A component's area.
    pub(crate) fn component(&self, kind: Kind) -> Area {
        self.area().of(kind)
    }

    fn columns(&self) -> u32 {
        self.x1.saturating_sub(self.left).div_ceil(self.across.max(1))
    }

    /// Tile `number`'s area (B-7 to B-10), if there is such a tile.
    pub(crate) fn tile(&self, number: u16) -> Option<Area> {
        let columns = self.columns();
        let number = u32::from(number);
        let (p, q) = (number.checked_rem(columns)?, number.checked_div(columns)?);
        let start = |n: u32, length: u32, from: u32| {
            u32::try_from(
                u64::from(n).saturating_mul(u64::from(length)).saturating_add(from.into()),
            )
            .unwrap_or(u32::MAX)
        };
        let next = |n: u32| n.saturating_add(1);
        let area = Area {
            x0: start(p, self.across, self.left).max(self.x0),
            y0: start(q, self.down, self.top).max(self.y0),
            x1: start(next(p), self.across, self.left).min(self.x1),
            y1: start(next(q), self.down, self.top).min(self.y1),
        };
        (!area.is_empty()).then_some(area)
    }

    /// How many tiles there are.
    pub(crate) fn tiles(&self) -> u64 {
        let rows = self.y1.saturating_sub(self.top).div_ceil(self.down.max(1));
        u64::from(rows).saturating_mul(u64::from(self.columns()))
    }

    /// `tile`'s area in a component.
    pub(crate) fn tile_component(tile: Area, kind: Kind) -> Area {
        tile.of(kind)
    }
}

/// The most decomposition levels (Table A.15).
const MAX_LEVELS: u8 = 32;

/// How a component's coefficients are coded (Table A.20).
#[derive(Debug)]
pub(crate) struct Coding {
    pub(crate) levels: u8,
    /// The code-blocks' sides, as powers of 2.
    pub(crate) block: (u8, u8),
    /// The style bits of Table A.19.
    pub(crate) style: u8,
    /// The 5-3 wavelet, which loses nothing; or else the 9-7.
    pub(crate) reversible: bool,
    /// The precincts' sides at each resolution, as powers of 2: height above width.
    precincts: [u8; 33],
}

impl Coding {
    fn parse(read: &mut Read<'_>, own_precincts: bool) -> Result<Self, Error> {
        let (levels, width, height) = (read.u8()?, read.u8()?, read.u8()?);
        let (style, transform) = (read.u8()?, read.u8()?);
        let block = (width.saturating_add(2), height.saturating_add(2));
        if levels > MAX_LEVELS
            || block.0 > 10
            || block.1 > 10
            || block.0.saturating_add(block.1) > 12
            || transform > 1
        {
            return Err(Error::Corrupt("a coding style there is not"));
        }
        if style & 0x40 != 0 {
            return Err(Error::Unsupported("the high-throughput coding of part 15"));
        }
        let mut precincts = [0xFF; 33];
        if own_precincts {
            for (n, slot) in
                precincts.iter_mut().take(usize::from(levels).saturating_add(1)).enumerate()
            {
                *slot = read.u8()?;
                // Above the lowest resolution a precinct is halved among the bands.
                if n > 0 && (slot.trailing_zeros() >= 4 || slot.leading_zeros() >= 4) {
                    return Err(Error::Corrupt("precincts of no size"));
                }
            }
        }
        Ok(Self { levels, block, style, reversible: transform == 1, precincts })
    }

    /// The precincts' sides at a resolution, as powers of 2.
    pub(crate) fn precinct(&self, resolution: u8) -> (u8, u8) {
        let both = self.precincts.get(usize::from(resolution)).copied().unwrap_or(0xFF);
        (both & 0x0F, both >> 4)
    }
}

/// How a component's coefficients were quantised (Table A.28).
#[derive(Debug)]
pub(crate) struct Quantisation {
    /// 0 for none, 1 for steps derived from the first, 2 for a step for each band.
    style: u8,
    pub(crate) guard: u8,
    /// Each band's exponent and mantissa, from the lowest resolution up.
    steps: [(u8, u16); 97],
}

impl Quantisation {
    fn parse(read: &mut Read<'_>) -> Result<Self, Error> {
        let flags = read.u8()?;
        let style = flags & 0x1F;
        let mut steps = [(0, 0); 97];
        for slot in &mut steps {
            let step = match style {
                0 => read.u8().map(|b| (b >> 3, 0)),
                1 | 2 => read.u16().map(|w| (w.to_be_bytes()[0] >> 3, w & 0x07FF)),
                _ => return Err(Error::Corrupt("a quantisation there is not")),
            };
            let Ok(step) = step else { break };
            *slot = step;
        }
        Ok(Self { style, guard: flags >> 5, steps })
    }

    /// The exponent and mantissa of band `band` (0 to 3) of a resolution (E-5).
    pub(crate) fn step(&self, resolution: u8, band: u8) -> (u8, u16) {
        let first = self.steps.first().copied().unwrap_or_default();
        if self.style == 1 {
            return (first.0.saturating_sub(resolution.saturating_sub(1)), first.1);
        }
        if resolution == 0 {
            return first;
        }
        // After the lowest band's, three for each resolution.
        let at = usize::from(resolution).saturating_mul(3).saturating_sub(2);
        self.steps.get(at.saturating_add(usize::from(band))).copied().unwrap_or_default()
    }
}

/// A progression over part of a tile's packets (Table A.32).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Progression {
    pub(crate) order: u8,
    pub(crate) resolutions: (u8, u8),
    pub(crate) components: (u16, u16),
    pub(crate) layers: u16,
}

/// How a tile is coded: the main header's say, then as the tile's own headers change it.
#[derive(Debug, Clone)]
pub(crate) struct Params {
    order: u8,
    pub(crate) layers: u16,
    /// The first three components are one colour, transformed (Annex G).
    pub(crate) mixed: bool,
    /// Packets may begin with SOP, and their headers end with EPH.
    pub(crate) start_marks: bool,
    pub(crate) end_marks: bool,
    pub(crate) coding: Vec<Option<Rc<Coding>>>,
    pub(crate) quantisation: Vec<Option<Rc<Quantisation>>>,
    /// The components' own settings in this header: a later default does not replace them.
    own: Vec<(bool, bool)>,
    /// The shift of a region of interest (Annex H).
    pub(crate) regions: Vec<u8>,
    changes: Vec<Progression>,
}

/// The most progression changes: far past what any encoder writes.
const MAX_CHANGES: usize = 1024;

impl Params {
    fn new(components: usize) -> Result<Self, Error> {
        fn list<T: Clone>(count: usize, value: T) -> Result<Vec<T>, Error> {
            let mut list = Vec::new();
            list.try_reserve_exact(count).map_err(|_e| Error::OutOfMemory)?;
            list.resize(count, value);
            Ok(list)
        }
        Ok(Self {
            order: 0,
            layers: 1,
            mixed: false,
            start_marks: false,
            end_marks: false,
            coding: list(components, None)?,
            quantisation: list(components, None)?,
            own: list(components, (false, false))?,
            regions: list(components, 0)?,
            changes: Vec::new(),
        })
    }

    /// Reads a marker segment that changes how things are coded; others are passed over.
    fn segment(&mut self, marker: u8, data: &[u8]) -> Result<(), Error> {
        let mut read = Read(data);
        let many = self.coding.len() > 256;
        let component = |read: &mut Read<'_>| {
            let n = if many { read.u16()? } else { u16::from(read.u8()?) };
            Ok(usize::from(n))
        };
        match marker {
            COD => {
                let style = read.u8()?;
                (self.order, self.layers) = (read.u8()?, read.u16()?);
                self.mixed = read.u8()? == 1;
                self.start_marks = style & 2 != 0;
                self.end_marks = style & 4 != 0;
                if self.layers == 0 || self.order > 4 {
                    return Err(Error::Corrupt("a progression there is not"));
                }
                let coding = Rc::new(Coding::parse(&mut read, style & 1 != 0)?);
                for (slot, own) in self.coding.iter_mut().zip(&self.own) {
                    if !own.0 {
                        *slot = Some(Rc::clone(&coding));
                    }
                }
            }
            COC => {
                let n = component(&mut read)?;
                let style = read.u8()?;
                let coding = Coding::parse(&mut read, style & 1 != 0)?;
                if let (Some(slot), Some(own)) = (self.coding.get_mut(n), self.own.get_mut(n)) {
                    (*slot, own.0) = (Some(Rc::new(coding)), true);
                }
            }
            QCD => {
                let quantisation = Rc::new(Quantisation::parse(&mut read)?);
                for (slot, own) in self.quantisation.iter_mut().zip(&self.own) {
                    if !own.1 {
                        *slot = Some(Rc::clone(&quantisation));
                    }
                }
            }
            QCC => {
                let n = component(&mut read)?;
                let quantisation = Quantisation::parse(&mut read)?;
                let slots = (self.quantisation.get_mut(n), self.own.get_mut(n));
                if let (Some(slot), Some(own)) = slots {
                    (*slot, own.1) = (Some(Rc::new(quantisation)), true);
                }
            }
            RGN => {
                let n = component(&mut read)?;
                let _style = read.u8()?;
                let shift = read.u8()?;
                if let Some(slot) = self.regions.get_mut(n) {
                    *slot = shift;
                }
            }
            POC => {
                while !read.0.is_empty() && self.changes.len() < MAX_CHANGES {
                    let from = read.u8()?;
                    let first = component(&mut read)?;
                    let (layers, to) = (read.u16()?, read.u8()?);
                    let last = component(&mut read)?;
                    let order = read.u8()?;
                    // In one byte, 0 is 256.
                    let last = if last == 0 { 256 } else { last };
                    let number = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
                    self.changes.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
                    self.changes.push(Progression {
                        order: order.min(4),
                        resolutions: (from, to),
                        components: (number(first), number(last)),
                        layers,
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The progressions to follow, one after another.
    pub(crate) fn progressions(&self) -> impl Iterator<Item = Progression> + '_ {
        let whole = Progression {
            order: self.order,
            resolutions: (0, MAX_LEVELS.saturating_add(1)),
            components: (0, u16::MAX),
            layers: self.layers,
        };
        let changed =
            self.changes.iter().map(|c| Progression { layers: c.layers.min(self.layers), ..*c });
        // What the changes leave out follows in the order there was: nothing, in a sound file.
        changed.chain(self.changes.is_empty().then_some(whole))
    }
}

/// A tile-part: the marker segments of its header, and its packets.
#[derive(Debug, Clone, Copy)]
struct Part<'a> {
    tile: u16,
    header: &'a [u8],
    body: &'a [u8],
    /// Its place in the codestream, by which packed headers are shared out.
    number: usize,
}

/// The codestream, its main header read and its tile-parts found.
#[derive(Debug)]
pub(crate) struct Main<'a> {
    pub(crate) size: Size,
    params: Params,
    /// By tile, and in the codestream's order within one.
    parts: Vec<Part<'a>>,
    /// The packed packet headers (PPM), whole, and where each tile-part's lie.
    packed: Vec<u8>,
    shares: Vec<(usize, usize)>,
    /// The codestream ends as it should.
    pub(crate) whole: bool,
}

/// The markers read here (Table A.2), less their first byte, 0xFF.
const SOT: u8 = 0x90;
const SOD: u8 = 0x93;
const EOC: u8 = 0xD9;
const SIZ: u8 = 0x51;
const COD: u8 = 0x52;
const COC: u8 = 0x53;
const RGN: u8 = 0x5E;
const QCD: u8 = 0x5C;
const QCC: u8 = 0x5D;
const POC: u8 = 0x5F;
const PPM: u8 = 0x60;
const PPT: u8 = 0x61;

/// Work to read a marker segment, and each component's share of a header.
const SEGMENT_WORK: u64 = 400;
const COMPONENT_WORK: u64 = 4;

/// The marker segment at the start of `data`: its marker, its contents, and what follows.
fn segment(data: &[u8]) -> Result<(u8, &[u8], &[u8]), Error> {
    let mut read = Read(data);
    let marker = read.u16()?.to_be_bytes();
    let [0xFF, marker] = marker else { return Err(Error::Corrupt("no marker where one was due")) };
    // Those of 0x30 to 0x3F have no contents, whatever they mean.
    if marker == SOD || marker == EOC || (0x30..=0x3F).contains(&marker) {
        return Ok((marker, &[], read.0));
    }
    let length = usize::from(read.u16()?).checked_sub(2);
    let split = length.and_then(|n| read.0.split_at_checked(n));
    let (contents, rest) = split.ok_or(Error::Corrupt("a marker segment that ends early"))?;
    Ok((marker, contents, rest))
}

impl<'a> Main<'a> {
    pub(crate) fn parse(data: &'a [u8], meter: &mut Meter) -> Result<Self, Error> {
        let rest = data.get(2..).unwrap_or_default();
        let (marker, contents, mut rest) = segment(rest)?;
        if marker != SIZ {
            return Err(Error::Corrupt("no image size"));
        }
        meter.spend_each(contents.len(), COMPONENT_WORK)?;
        let size = Size::parse(contents)?;
        let count = size.components.len();
        let mut params = Params::new(count)?;
        let mut packed = Vec::new();
        loop {
            meter.spend(SEGMENT_WORK)?;
            meter.spend_each(count, COMPONENT_WORK)?;
            let (marker, contents, after) = segment(rest)?;
            match marker {
                SOT | SOD | EOC => break,
                PPM => {
                    packed.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
                    packed.push(contents);
                }
                _ => params.segment(marker, contents)?,
            }
            rest = after;
        }
        let packed = joined(packed, meter)?;
        let mut main =
            Self { size, params, parts: Vec::new(), packed, shares: Vec::new(), whole: false };
        main.find_parts(rest, meter)?;
        main.share_packed(meter)?;
        Ok(main)
    }

    /// Finds the tile-parts, as far as they go.
    fn find_parts(&mut self, mut rest: &'a [u8], meter: &mut Meter) -> Result<(), Error> {
        self.whole = true;
        loop {
            meter.spend(SEGMENT_WORK)?;
            let whole = rest;
            let Ok((marker, contents, after)) = segment(rest) else {
                // Many files lack the end marker; what follows the last part is not looked at.
                self.whole = self.whole && rest.is_empty();
                break;
            };
            if marker != SOT {
                self.whole = self.whole && marker == EOC;
                break;
            }
            let mut read = Read(contents);
            let (Ok(tile), Ok(length)) = (read.u16(), read.u32()) else {
                self.whole = false;
                break;
            };
            // From the marker's first byte; 0 for all there is.
            let length = usize::try_from(length).unwrap_or(usize::MAX);
            let length = if length == 0 { whole.len() } else { length };
            self.whole &= length <= whole.len();
            let end = length.min(whole.len()).max(whole.len().saturating_sub(after.len()));
            let used = whole.len().saturating_sub(after.len());
            let part = whole.get(used..end).unwrap_or_default();
            rest = whole.get(end..).unwrap_or_default();
            let mut body = part;
            let found = loop {
                meter.spend(SEGMENT_WORK)?;
                match segment(body) {
                    Ok((SOD, _, after)) => break Some(after),
                    Ok((_, _, after)) => body = after,
                    Err(_) => break None,
                }
            };
            let Some(found) = found else {
                self.whole = false;
                continue;
            };
            let header = part.get(..part.len().saturating_sub(found.len())).unwrap_or_default();
            let number = self.parts.len();
            meter.reserve(&mut self.parts, 1)?;
            self.parts.push(Part { tile, header, body: found, number });
        }
        meter.spend_each(self.parts.len(), SEGMENT_WORK)?;
        self.parts.sort_unstable_by_key(|p| (p.tile, p.number));
        Ok(())
    }

    /// Finds each tile-part's share of the packed headers: a length, then as many bytes (A.7.4).
    fn share_packed(&mut self, meter: &mut Meter) -> Result<(), Error> {
        let mut at = 0usize;
        while let Some(length) = self.packed.get(at..).and_then(<[u8]>::first_chunk::<4>) {
            meter.spend(SEGMENT_WORK)?;
            let start = at.saturating_add(4);
            let length = usize::try_from(u32::from_be_bytes(*length)).unwrap_or(usize::MAX);
            at = start.saturating_add(length).min(self.packed.len());
            meter.reserve(&mut self.shares, 1)?;
            self.shares.push((start, at));
        }
        Ok(())
    }

    /// The most times the image can be halved.
    pub(crate) fn reductions(&self) -> u8 {
        self.params.coding.iter().map(|c| c.as_ref().map_or(0, |c| c.levels)).min().unwrap_or(0)
    }

    /// Calls `each` with every tile there is data for: its number, how it is coded, its packets
    /// and its packed headers, if they are packed.
    pub(crate) fn tiles(
        &self,
        meter: &mut Meter,
        mut each: impl FnMut(&Tile, &mut Meter) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let mut complete = self.whole;
        let mut next = 0u32;
        for parts in self.parts.chunk_by(|a, b| a.tile == b.tile) {
            let number = parts.first().map_or(0, |p| u32::from(p.tile));
            complete &= !self.misses(next..number, meter)?;
            next = number.saturating_add(1);
            let mark = meter.mark();
            let tile = self.gather(parts, meter);
            let done = tile.and_then(|tile| each(&tile, meter));
            meter.release_to(mark);
            match done {
                Ok(()) => {}
                Err(e) if e.is_final() => return Err(e),
                Err(_) => complete = false,
            }
        }
        let tiles = u32::try_from(self.size.tiles()).unwrap_or(u32::MAX);
        Ok(complete && !self.misses(next..tiles, meter)?)
    }

    /// Whether any of the tiles `numbers`, which are not there, should have been: those that no
    /// sample of any component falls in need not be.
    fn misses(&self, numbers: Range<u32>, meter: &mut Meter) -> Result<bool, Error> {
        for number in numbers {
            meter.spend_each(self.size.components.len(), COMPONENT_WORK)?;
            // A tile that has no number cannot be there at all.
            let Ok(number) = u16::try_from(number) else { return Ok(true) };
            let Some(tile) = self.size.tile(number) else { continue };
            let has = |&kind: &Kind| !Size::tile_component(tile, kind).is_empty();
            if self.size.components.iter().any(has) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn gather(&self, parts: &[Part<'_>], meter: &mut Meter) -> Result<Tile, Error> {
        meter.spend_each(self.size.components.len(), COMPONENT_WORK.saturating_mul(4))?;
        let mut params = self.params.clone();
        params.own.fill((false, false));
        let number = parts.first().map_or(0, |p| p.tile);
        let area = self.size.tile(number).ok_or(Error::Corrupt("a tile outside the image"))?;
        let (mut data, mut headers) = (Vec::new(), Vec::new());
        let mut own_changes = false;
        for part in parts {
            let mut rest = part.header;
            let mut packed = Vec::new();
            while let Ok((marker, contents, after)) = segment(rest) {
                meter.spend(SEGMENT_WORK)?;
                match marker {
                    SOD => break,
                    PPT => {
                        packed.try_reserve(1).map_err(|_e| Error::OutOfMemory)?;
                        packed.push(contents);
                    }
                    _ => {
                        if marker == COD || marker == QCD {
                            meter.spend_each(self.size.components.len(), COMPONENT_WORK)?;
                        }
                        if marker == POC && !own_changes {
                            // The tile's own changes replace the main header's.
                            params.changes.clear();
                            own_changes = true;
                        }
                        params.segment(marker, contents)?;
                    }
                }
                rest = after;
            }
            let packed = joined(packed, meter)?;
            meter.reserve(&mut headers, packed.len())?;
            headers.extend_from_slice(&packed);
            if let Some(&(from, to)) = self.shares.get(part.number) {
                let share = self.packed.get(from..to).unwrap_or_default();
                meter.reserve(&mut headers, share.len())?;
                headers.extend_from_slice(share);
            }
            meter.reserve(&mut data, part.body.len())?;
            data.extend_from_slice(part.body);
        }
        let packed = !headers.is_empty();
        Ok(Tile { area, params, data, headers: packed.then_some(headers) })
    }
}

/// Packed headers in the order of their first byte, joined without it.
fn joined(mut pieces: Vec<&[u8]>, meter: &mut Meter) -> Result<Vec<u8>, Error> {
    pieces.sort_by_key(|p| p.first().copied());
    let mut out = Vec::new();
    for piece in pieces {
        let piece = piece.get(1..).unwrap_or_default();
        meter.reserve(&mut out, piece.len())?;
        out.extend_from_slice(piece);
    }
    Ok(out)
}

/// A tile's data, its parts joined.
#[derive(Debug)]
pub(crate) struct Tile {
    pub(crate) area: Area,
    pub(crate) params: Params,
    pub(crate) data: Vec<u8>,
    /// The packets' headers, when they are not in `data`.
    pub(crate) headers: Option<Vec<u8>>,
}

/// A reader of big-endian numbers.
struct Read<'a>(&'a [u8]);

impl Read<'_> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (bytes, rest) =
            self.0.split_first_chunk::<N>().ok_or(Error::Corrupt("a header that ends early"))?;
        self.0 = rest;
        Ok(*bytes)
    }

    fn u8(&mut self) -> Result<u8, Error> {
        self.array::<1>().map(|[b]| b)
    }

    fn u16(&mut self) -> Result<u16, Error> {
        self.array().map(u16::from_be_bytes)
    }

    fn u32(&mut self) -> Result<u32, Error> {
        self.array().map(u32::from_be_bytes)
    }
}
