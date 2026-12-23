//! A tile's geometry (T.800 Annex B): resolutions, bands, precincts and code-blocks; and its
//! packets, which say what of each code-block's data comes when.

use crate::codestream::{Area, Coding, Progression, Quantisation, Size, Tile};
use crate::{Error, Meter, halved, size};

/// A band of one resolution of one component.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Band {
    pub(crate) component: u16,
    pub(crate) resolution: u8,
    /// 0 for the lowest resolution's only band, 1 for HL, 2 for LH, 3 for HH.
    pub(crate) kind: u8,
    /// The most bit-planes its coefficients have (E-2).
    planes: u8,
    /// Its step's exponent and mantissa.
    pub(crate) step: (u8, u16),
}

/// The code-blocks of one precinct in one band.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Grid {
    pub(crate) band: u32,
    pub(crate) first: u32,
    columns: u32,
    rows: u32,
    /// Where its two tag trees begin: in which layer each block is first in a packet, and how
    /// many of its bit-planes are zeros throughout.
    layers: u32,
    zeros: u32,
}

impl Grid {
    pub(crate) fn count(&self) -> usize {
        size(self.columns).saturating_mul(size(self.rows))
    }
}

/// A code-block.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Block {
    /// Its place in its band.
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u16,
    pub(crate) height: u16,
    /// The bit-planes it codes, once it has been in a packet: less than none for one outside a
    /// region of interest, whose shift is still to be added.
    pub(crate) planes: Option<i16>,
    /// The bits that tell a length (B.10.7.1).
    length_bits: u8,
    /// The coding passes of its last codeword segment, and the most that has.
    passes: u8,
    limit: u8,
    /// Its data was cut short.
    pub(crate) cut: bool,
    /// The first and last of its chunks.
    pub(crate) first: u32,
    last: u32,
}

/// Some of a code-block's data, from one packet.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chunk {
    pub(crate) at: usize,
    pub(crate) length: u32,
    pub(crate) passes: u8,
    /// It begins a codeword segment.
    pub(crate) fresh: bool,
    pub(crate) next: u32,
}

/// No chunk.
pub(crate) const NONE: u32 = u32::MAX;

/// One node of a tag tree (B.10.2): what its value is known to be at least, or, once it is
/// known, to be.
#[derive(Debug, Clone, Copy, Default)]
struct Node {
    low: u16,
    known: bool,
}

/// A precinct: one packet for each layer.
#[derive(Debug, Clone, Copy)]
struct Precinct {
    component: u16,
    resolution: u8,
    /// Its number within the resolution, and its place on the reference grid.
    number: u32,
    x: u32,
    y: u32,
    /// Its grids: one, or three.
    grids: u32,
    bands: u8,
    /// The first layer whose packet has not been read.
    layer: u16,
}

/// A tile laid out, and then filled by its packets.
#[derive(Debug, Default)]
pub(crate) struct Layout {
    pub(crate) bands: Vec<Band>,
    pub(crate) grids: Vec<Grid>,
    pub(crate) blocks: Vec<Block>,
    pub(crate) chunks: Vec<Chunk>,
    precincts: Vec<Precinct>,
    nodes: Vec<Node>,
}

/// Work to lay out a precinct in one band, and a code-block; to try a packet, and to sort one.
const PRECINCT_WORK: u64 = 60;
const BLOCK_WORK: u64 = 40;
const PACKET_WORK: u64 = 40;
/// Work to pass over a precinct whose packet of a layer was read already.
const PASS_OVER_WORK: u64 = 4;

/// `n / 2^shift`, rounded down.
fn down(n: u32, shift: u8) -> u32 {
    n.checked_shr(shift.into()).unwrap_or(0)
}

/// `n × 2^shift`, no more than there is room for.
fn up(n: u32, shift: u8) -> u32 {
    let wide = u64::from(n).checked_shl(shift.into()).unwrap_or(u64::MAX);
    if shift >= 32 && n > 0 { u32::MAX } else { u32::try_from(wide).unwrap_or(u32::MAX) }
}

/// A band's area (B-15): the coefficients `2^level` apart, from half that along where the band
/// is of high frequencies.
fn band_area(area: Area, level: u8, kind: u8) -> Area {
    if level == 0 {
        return area;
    }
    let one = |n: u32, high: bool| {
        let half = if high { 1u64.wrapping_shl(u32::from(level).saturating_sub(1)) } else { 0 };
        let scale = 1u64.wrapping_shl(u32::from(level));
        let from = u64::from(n).saturating_sub(half);
        u32::try_from(from.div_ceil(scale)).unwrap_or(u32::MAX)
    };
    let (across, along) = (kind & 1 == 1, kind & 2 == 2);
    Area {
        x0: one(area.x0, across),
        y0: one(area.y0, along),
        x1: one(area.x1, across),
        y1: one(area.y1, along),
    }
}

/// The part of `area` within square `(x, y)` of a grid `2^side.0` by `2^side.1`.
fn cell(area: Area, x: u32, y: u32, side: (u8, u8)) -> Area {
    Area {
        x0: up(x, side.0).max(area.x0),
        y0: up(y, side.1).max(area.y0),
        x1: up(x.saturating_add(1), side.0).min(area.x1),
        y1: up(y.saturating_add(1), side.1).min(area.y1),
    }
}

/// The squares of such a grid that `area` touches: the first, and how many, across and down.
fn cells(area: Area, side: (u8, u8)) -> (u32, u32, u32, u32) {
    if area.is_empty() {
        return (0, 0, 0, 0);
    }
    let (x, y) = (down(area.x0, side.0), down(area.y0, side.1));
    (x, y, halved(area.x1, side.0).saturating_sub(x), halved(area.y1, side.1).saturating_sub(y))
}

impl Layout {
    pub(crate) fn new(size: &Size, tile: &Tile, meter: &mut Meter) -> Result<Self, Error> {
        let mut layout = Self::default();
        let kinds = size.components.iter().zip(&tile.params.coding).zip(&tile.params.quantisation);
        for (n, ((&kind, coding), quantisation)) in kinds.enumerate() {
            let (Some(coding), Some(quantisation)) = (coding, quantisation) else {
                return Err(Error::Corrupt("a component whose coding is not said"));
            };
            let component = u16::try_from(n).unwrap_or(u16::MAX);
            let area = Size::tile_component(tile.area, kind);
            for resolution in 0..=coding.levels {
                let at = Place { component, resolution, step: (kind.dx, kind.dy), tile: tile.area };
                layout.resolution(at, area, coding, quantisation, meter)?;
            }
        }
        Ok(layout)
    }

    fn resolution(
        &mut self,
        at: Place,
        area: Area,
        coding: &Coding,
        quantisation: &Quantisation,
        meter: &mut Meter,
    ) -> Result<(), Error> {
        let above = coding.levels.saturating_sub(at.resolution);
        let lowest = at.resolution == 0;
        let whole = area.halved(above);
        let side = coding.precinct(at.resolution);
        let (px, py, across, along) = cells(whole, side);
        // The bands, and a precinct's part of each: above the lowest resolution, half its sides.
        let kinds = if lowest { 0..=0u8 } else { 1..=3 };
        let level = if lowest { above } else { above.saturating_add(1) };
        let less = u8::from(!lowest);
        let part = (side.0.saturating_sub(less), side.1.saturating_sub(less));
        let block = (coding.block.0.min(part.0), coding.block.1.min(part.1));
        let first_band = u32::try_from(self.bands.len()).unwrap_or(u32::MAX);
        for kind in kinds.clone() {
            let step = quantisation.step(at.resolution, kind.saturating_sub(1));
            let planes = step.0.saturating_add(quantisation.guard).saturating_sub(1);
            meter.reserve(&mut self.bands, 1)?;
            let (component, resolution) = (at.component, at.resolution);
            self.bands.push(Band { component, resolution, kind, planes, step });
        }
        let mut number = 0u32;
        for y in py..py.saturating_add(along) {
            for x in px..px.saturating_add(across) {
                meter.spend(PRECINCT_WORK)?;
                let grids = u32::try_from(self.grids.len()).unwrap_or(u32::MAX);
                for (kind, band) in kinds.clone().zip(first_band..) {
                    let band_area = band_area(area, level, kind);
                    self.grid(band, band_area, cell(band_area, x, y, part), block, meter)?;
                }
                // Its corner on the reference grid, or the tile's where it begins before that.
                let place = |n: u32, side: u8, step: u32| {
                    up(n, side.saturating_add(above)).saturating_mul(step)
                };
                meter.reserve(&mut self.precincts, 1)?;
                self.precincts.push(Precinct {
                    component: at.component,
                    resolution: at.resolution,
                    number,
                    x: place(x, side.0, at.step.0).max(at.tile.x0),
                    y: place(y, side.1, at.step.1).max(at.tile.y0),
                    grids,
                    bands: if lowest { 1 } else { 3 },
                    layer: 0,
                });
                number = number.saturating_add(1);
            }
        }
        Ok(())
    }

    /// The code-blocks of `area`, a precinct's part of a band.
    fn grid(
        &mut self,
        band: u32,
        whole: Area,
        area: Area,
        side: (u8, u8),
        meter: &mut Meter,
    ) -> Result<(), Error> {
        meter.spend(PRECINCT_WORK)?;
        let (bx, by, columns, rows) = cells(area, side);
        let first = u32::try_from(self.blocks.len()).unwrap_or(u32::MAX);
        let count = size(columns).saturating_mul(size(rows));
        meter.spend_each(count, BLOCK_WORK)?;
        meter.reserve(&mut self.blocks, count)?;
        for y in by..by.saturating_add(rows) {
            for x in bx..bx.saturating_add(columns) {
                let block = cell(area, x, y, side);
                self.blocks.push(Block {
                    x: block.x0.saturating_sub(whole.x0),
                    y: block.y0.saturating_sub(whole.y0),
                    width: u16::try_from(block.width()).unwrap_or(0),
                    height: u16::try_from(block.height()).unwrap_or(0),
                    planes: None,
                    length_bits: 3,
                    passes: 0,
                    limit: 0,
                    cut: false,
                    first: NONE,
                    last: NONE,
                });
            }
        }
        // Two trees: each level half the one below it, to a single node.
        let mut nodes = 0usize;
        let (mut w, mut h) = (columns, rows);
        loop {
            nodes = nodes.saturating_add(size(w).saturating_mul(size(h)));
            if w <= 1 && h <= 1 {
                break;
            }
            (w, h) = (w.div_ceil(2), h.div_ceil(2));
        }
        let layers = u32::try_from(self.nodes.len()).unwrap_or(u32::MAX);
        let zeros = layers.saturating_add(u32::try_from(nodes).unwrap_or(u32::MAX));
        let both = nodes.saturating_mul(2);
        meter.reserve(&mut self.nodes, both)?;
        self.nodes.resize(self.nodes.len().saturating_add(both), Node::default());
        meter.reserve(&mut self.grids, 1)?;
        self.grids.push(Grid { band, first, columns, rows, layers, zeros });
        Ok(())
    }

    /// Reads the tile's packets in their order; whether all of them were there.
    pub(crate) fn read(&mut self, tile: &Tile, meter: &mut Meter) -> Result<bool, Error> {
        let mut reader = Reader {
            headers: tile.headers.as_deref(),
            header_at: 0,
            data: &tile.data,
            at: 0,
            parts: Vec::new(),
        };
        for progression in tile.params.progressions() {
            if !self.follow(progression, tile, &mut reader, meter)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn follow(
        &mut self,
        along: Progression,
        tile: &Tile,
        reader: &mut Reader<'_>,
        meter: &mut Meter,
    ) -> Result<bool, Error> {
        // The precincts it covers, sorted into the order it takes them in: positions compare as
        // the standard's loops over the reference grid meet them.
        meter.spend_each(self.precincts.len(), PASS_OVER_WORK)?;
        let mut order: Vec<u32> = Vec::new();
        for (n, p) in (0u32..).zip(&self.precincts) {
            if (along.resolutions.0..along.resolutions.1).contains(&p.resolution)
                && p.component >= along.components.0
                && (p.component < along.components.1 || along.components.1 == u16::MAX)
            {
                meter.reserve(&mut order, 1)?;
                order.push(n);
            }
        }
        meter.spend_each(order.len(), PACKET_WORK)?;
        let key = |&n: &u32| {
            let p = self.precincts.get(size(n));
            p.map_or([0; 5], |p| {
                let (c, r) = (u32::from(p.component), u32::from(p.resolution));
                match along.order {
                    0 | 1 => [r, c, p.number, 0, 0],
                    2 => [r, p.y, p.x, c, p.number],
                    3 => [p.y, p.x, c, r, p.number],
                    _ => [c, p.y, p.x, r, p.number],
                }
            })
        };
        order.sort_unstable_by_key(key);
        match along.order {
            // Layer by layer: the whole tile, or a resolution at a time.
            0 | 1 => {
                let same = |a: &u32, b: &u32| {
                    let resolution = |n: &u32| self.precincts.get(size(*n)).map(|p| p.resolution);
                    along.order == 0 || resolution(a) == resolution(b)
                };
                let mut groups: Vec<usize> = Vec::new();
                for group in order.chunk_by(same) {
                    meter.reserve(&mut groups, 1)?;
                    groups.push(group.len());
                }
                let mut rest = order.as_slice();
                for length in groups {
                    let (group, after) = rest.split_at_checked(length).unwrap_or_default();
                    for layer in 0..along.layers {
                        for &precinct in group {
                            if !self.packet(precinct, layer, tile, reader, meter)? {
                                return Ok(false);
                            }
                        }
                    }
                    rest = after;
                }
            }
            _ => {
                for &precinct in &order {
                    for layer in 0..along.layers {
                        if !self.packet(precinct, layer, tile, reader, meter)? {
                            return Ok(false);
                        }
                    }
                }
            }
        }
        Ok(true)
    }

    /// Reads one packet, if it was not read before; whether there was one to read.
    fn packet(
        &mut self,
        precinct: u32,
        layer: u16,
        tile: &Tile,
        reader: &mut Reader<'_>,
        meter: &mut Meter,
    ) -> Result<bool, Error> {
        meter.spend(PASS_OVER_WORK)?;
        let Some(p) = self.precincts.get_mut(size(precinct)) else { return Ok(false) };
        if layer < p.layer {
            return Ok(true);
        }
        p.layer = layer.saturating_add(1);
        let p = *p;
        if reader.is_done() {
            return Ok(false);
        }
        meter.spend(PACKET_WORK)?;
        if tile.params.start_marks {
            reader.pass_start_mark();
        }
        let style = tile.params.coding.get(usize::from(p.component));
        let style = style.and_then(Option::as_ref).map_or(0, |c| c.style);
        reader.parts.clear();
        let mut bits = reader.bits();
        let read = (|| {
            if bits.bit()? == 0 {
                return Some(Ok(()));
            }
            for grid in p.grids..p.grids.saturating_add(p.bands.into()) {
                let read =
                    self.contributions(grid, layer, style, &mut bits, &mut reader.parts, meter)?;
                if read.is_err() {
                    return Some(read);
                }
            }
            Some(Ok(()))
        })();
        // A header that ends early, or makes no sense, ends the tile: what follows cannot be told
        // apart. A limit met ends the decode.
        let Some(read) = read else { return Ok(false) };
        read?;
        let used = bits.end();
        reader.end_header(used, tile.params.end_marks);
        self.take(reader, meter)
    }

    /// What a packet's header says of one grid's blocks (B.10). `None` when it ends early.
    fn contributions(
        &mut self,
        grid: u32,
        layer: u16,
        style: u8,
        bits: &mut Bits<'_>,
        parts: &mut Vec<Part>,
        meter: &mut Meter,
    ) -> Option<Result<(), Error>> {
        let grid = self.grids.get(size(grid)).copied()?;
        let planes = self.bands.get(size(grid.band)).map_or(0, |b| b.planes);
        for row in 0..grid.rows {
            if let Err(e) = meter.spend_each(size(grid.columns), BLOCK_WORK) {
                return Some(Err(e));
            }
            for column in 0..grid.columns {
                let n = row.saturating_mul(grid.columns).saturating_add(column);
                let n = grid.first.saturating_add(n);
                let seen = self.blocks.get(size(n))?.planes.is_some();
                let here = (column, row, grid.columns, grid.rows);
                let included = if seen {
                    bits.bit()? == 1
                } else {
                    tag(&mut self.nodes, grid.layers, here, layer.saturating_add(1), bits)?
                };
                if !included {
                    continue;
                }
                let block = self.blocks.get_mut(size(n))?;
                if !seen {
                    let mut zeros = 0u16;
                    while !tag(&mut self.nodes, grid.zeros, here, zeros.saturating_add(1), bits)? {
                        zeros = zeros.saturating_add(1);
                        if zeros > MOST_PLANES {
                            return None;
                        }
                    }
                    let zeros = i16::try_from(zeros).unwrap_or(i16::MAX);
                    block.planes = Some(i16::from(planes).saturating_sub(zeros));
                }
                let mut passes = bits.passes()?;
                while bits.bit()? == 1 {
                    block.length_bits = block.length_bits.saturating_add(1);
                }
                while passes > 0 {
                    let fresh = block.passes == block.limit;
                    if fresh {
                        block.limit = next_limit(style, block.limit);
                        block.passes = 0;
                    }
                    let now = passes.min(block.limit.saturating_sub(block.passes));
                    let count = u32::from(block.length_bits).saturating_add(now.max(1).ilog2());
                    let length = bits.bits(count)?;
                    if let Err(e) = meter.reserve(parts, 1) {
                        return Some(Err(e));
                    }
                    parts.push(Part { block: n, length, passes: now, fresh });
                    block.passes = block.passes.saturating_add(now);
                    passes = passes.saturating_sub(now);
                }
            }
        }
        Some(Ok(()))
    }

    /// The packet's body: each part's bytes, given to its block.
    fn take(&mut self, reader: &mut Reader<'_>, meter: &mut Meter) -> Result<bool, Error> {
        meter.spend_each(reader.parts.len(), BLOCK_WORK)?;
        for part in &reader.parts {
            let left = reader.data.len().saturating_sub(reader.at);
            let length = size(part.length).min(left);
            let cut = length < size(part.length);
            let new = u32::try_from(self.chunks.len()).unwrap_or(NONE);
            meter.reserve(&mut self.chunks, 1)?;
            self.chunks.push(Chunk {
                at: reader.at,
                length: u32::try_from(length).unwrap_or(0),
                passes: part.passes,
                fresh: part.fresh,
                next: NONE,
            });
            reader.at = reader.at.saturating_add(length);
            let Some(block) = self.blocks.get_mut(size(part.block)) else { continue };
            if let Some(last) = self.chunks.get_mut(size(block.last)) {
                last.next = new;
            } else {
                block.first = new;
            }
            block.last = new;
            block.cut |= cut;
            if cut {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Where a resolution belongs: the component's step on the reference grid, and the tile there.
#[derive(Debug, Clone, Copy)]
struct Place {
    component: u16,
    resolution: u8,
    step: (u32, u32),
    tile: Area,
}

/// More bit-planes than any coefficient has: 38 bits, 7 guard bits, and the region's shift.
const MOST_PLANES: u16 = 82;

/// How many passes the next codeword segment has (Table D.9), after one of `last`: all of them,
/// or one where each is terminated, or, where some skip the arithmetic coder, ten, then two and
/// one by turns.
fn next_limit(style: u8, last: u8) -> u8 {
    if style & crate::block::TERMINATED != 0 {
        1
    } else if style & crate::block::BYPASS != 0 {
        match last {
            0 => 10,
            1 | 10 => 2,
            _ => 1,
        }
    } else {
        // The most passes a block of 38 bit-planes has, and more than a packet can give.
        u8::MAX
    }
}

/// A part of a packet's body, as its header tells it.
#[derive(Debug, Clone, Copy)]
struct Part {
    block: u32,
    length: u32,
    passes: u8,
    fresh: bool,
}

/// Where the reading of a tile's packets is.
struct Reader<'a> {
    headers: Option<&'a [u8]>,
    header_at: usize,
    data: &'a [u8],
    at: usize,
    parts: Vec<Part>,
}

impl<'a> Reader<'a> {
    fn is_done(&self) -> bool {
        match self.headers {
            Some(headers) => self.header_at >= headers.len(),
            None => self.at >= self.data.len(),
        }
    }

    /// Passes over the marker that may begin a packet: SOP, and a number not looked at.
    fn pass_start_mark(&mut self) {
        let rest = self.data.get(self.at..).unwrap_or_default();
        if rest.starts_with(&[0xFF, 0x91]) {
            self.at = self.at.saturating_add(6);
        }
    }

    fn bits(&self) -> Bits<'a> {
        let from = match self.headers {
            Some(headers) => headers.get(self.header_at..),
            None => self.data.get(self.at..),
        };
        Bits { data: from.unwrap_or_default(), at: 0, byte: 0, left: 0 }
    }

    /// Goes past a header `used` bytes long, and the marker that may end it.
    fn end_header(&mut self, used: usize, marked: bool) {
        let (stream, at) = match self.headers {
            Some(headers) => (headers, &mut self.header_at),
            None => (self.data, &mut self.at),
        };
        *at = at.saturating_add(used);
        if marked && stream.get(*at..).is_some_and(|rest| rest.starts_with(&[0xFF, 0x92])) {
            *at = at.saturating_add(2);
        }
    }
}

/// The bits of a packet's header: after a byte of 1s, the next has only seven (B.10.1).
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    byte: u8,
    left: u8,
}

impl Bits<'_> {
    #[inline]
    fn bit(&mut self) -> Option<u8> {
        if self.left == 0 {
            self.left = if self.byte == 0xFF { 7 } else { 8 };
            self.byte = *self.data.get(self.at)?;
            self.at = self.at.saturating_add(1);
        }
        self.left = self.left.saturating_sub(1);
        Some(self.byte.wrapping_shr(self.left.into()) & 1)
    }

    fn bits(&mut self, count: u32) -> Option<u32> {
        // A length of more than 32 bits is past any data.
        if count > 32 {
            return None;
        }
        let mut value = 0u32;
        for _ in 0..count {
            value = value << 1 | u32::from(self.bit()?);
        }
        Some(value)
    }

    /// How many coding passes (Table B.4).
    fn passes(&mut self) -> Option<u8> {
        if self.bit()? == 0 {
            return Some(1);
        }
        if self.bit()? == 0 {
            return Some(2);
        }
        let mut from = 3u32;
        for (count, all) in [(2, 3), (5, 31), (7, u32::MAX)] {
            let value = self.bits(count)?;
            from = from.saturating_add(value);
            if value != all {
                break;
            }
        }
        u8::try_from(from).ok()
    }

    /// The bytes used, once the header is over: a last byte of 1s has a stuffed one after it.
    fn end(&self) -> usize {
        self.at.saturating_add(usize::from(self.byte == 0xFF)).min(self.data.len())
    }
}

/// Reads as much of a tag tree as tells whether the leaf at `(column, row)`, of a tree with so
/// many `columns` and `rows`, is less than `limit`.
fn tag(
    nodes: &mut [Node],
    first: u32,
    (column, row, columns, rows): (u32, u32, u32, u32),
    limit: u16,
    bits: &mut Bits<'_>,
) -> Option<bool> {
    // The way up from the leaf: a tree of 2^32 columns has 33 levels.
    let mut path = [0u32; 33];
    let mut length = 0usize;
    let (mut x, mut y, mut w, mut h) = (column, row, columns, rows);
    let mut base = first;
    for slot in &mut path {
        *slot = base.saturating_add(y.saturating_mul(w)).saturating_add(x);
        length = length.saturating_add(1);
        if w <= 1 && h <= 1 {
            break;
        }
        base = base.saturating_add(w.saturating_mul(h));
        (x, y, w, h) = (x / 2, y / 2, w.div_ceil(2), h.div_ceil(2));
    }
    // And down again: a node is at least what the one above it is.
    let mut low = 0u16;
    let mut known = false;
    for &at in path.get(..length)?.iter().rev() {
        let node = nodes.get_mut(size(at))?;
        node.low = node.low.max(low);
        while !node.known && node.low < limit {
            if bits.bit()? == 1 {
                node.known = true;
            } else {
                node.low = node.low.saturating_add(1);
            }
        }
        (low, known) = (node.low, node.known);
    }
    Some(known && low < limit)
}
