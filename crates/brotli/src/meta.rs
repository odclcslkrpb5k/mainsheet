//! The stream, meta-block by meta-block (RFC 7932, sections 9 and 10).

use crate::bits::Bits;
use crate::output::Output;
use crate::prefix::{Code, Codes};
use crate::tables::CONTEXTS;
use crate::{Error, Meter};

/// Work charged for a meta-block's header; for a command, and as much for a change of blocks; for a word of the
/// dictionary; and for an entry of a context map, whose undoing of the move to the front moves up to 256 bytes.
const META_WORK: u64 = 16;
const COMMAND_WORK: u64 = 24;
const WORD_WORK: u64 = 64;
const MAP_WORK: u64 = 8;

/// The contexts of a literal and of a distance, for each type of block (section 7).
const LITERAL_CONTEXTS: usize = 64;
const DISTANCE_CONTEXTS: usize = 4;

/// The sizes of the alphabets of literals, of insert-and-copy lengths and of block counts.
const LITERALS: usize = 256;
const COMMANDS: usize = 704;
const COUNTS: usize = 26;

/// Commands whose number is below this repeat the last distance without saying so (section 5).
const SAME_DISTANCE: u32 = 128;

/// A length's code: the least one, and how many bits say what to add to it.
type Length = (u32, u32);

/// Insert lengths, copy lengths (section 5) and block counts (section 6), by their codes.
const INSERTS: [Length; 24] = [
    (0, 0),
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 1),
    (8, 1),
    (10, 2),
    (14, 2),
    (18, 3),
    (26, 3),
    (34, 4),
    (50, 4),
    (66, 5),
    (98, 5),
    (130, 6),
    (194, 7),
    (322, 8),
    (578, 9),
    (1090, 10),
    (2114, 12),
    (6210, 14),
    (22594, 24),
];
const COPIES: [Length; 24] = [
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 1),
    (12, 1),
    (14, 2),
    (18, 2),
    (22, 3),
    (30, 3),
    (38, 4),
    (54, 4),
    (70, 5),
    (102, 5),
    (134, 6),
    (198, 7),
    (326, 8),
    (582, 9),
    (1094, 10),
    (2118, 24),
];
const BLOCK_COUNTS: [Length; COUNTS] = [
    (1, 2),
    (5, 2),
    (9, 2),
    (13, 2),
    (17, 3),
    (25, 3),
    (33, 3),
    (41, 3),
    (49, 4),
    (65, 4),
    (81, 4),
    (97, 4),
    (113, 5),
    (145, 5),
    (177, 5),
    (209, 5),
    (241, 6),
    (305, 6),
    (369, 7),
    (497, 8),
    (753, 9),
    (1265, 10),
    (2289, 11),
    (4337, 12),
    (8433, 13),
    (16625, 24),
];
/// The first insert code and the first copy code of each 64 commands (section 5).
const CELLS: [(u32, u32); 11] =
    [(0, 0), (0, 8), (0, 0), (0, 8), (8, 0), (8, 8), (0, 16), (16, 0), (8, 16), (16, 8), (16, 16)];

/// The block count of a category that has one type only: more than any meta-block writes.
const ENDLESS: u32 = 1 << 24;

pub(crate) struct Decoder<'a> {
    bits: Bits<'a>,
    out: Output,
    meter: Meter,
    codes: Codes,
    /// The last four distances, the latest at `latest`.
    distances: [usize; 4],
    latest: usize,
    /// How far back a distance reaches at the most.
    window: usize,
}

/// A category's blocks (section 6): literals, commands or distances.
struct Blocks {
    types: u32,
    /// The codes of types and of counts, where there is more than one type.
    codes: Option<(Code, Code)>,
    left: u32,
    current: u32,
    previous: u32,
}

/// What a meta-block's header says of distances (section 4).
struct Distances {
    /// Bits of a distance that its code ends in.
    postfix: u32,
    /// Distances that have a code each.
    direct: u32,
    blocks: Blocks,
    /// The code for each type of block and context.
    map: Vec<Code>,
}

struct Literals {
    blocks: Blocks,
    /// For each type of block, how its contexts are told: a place in [`CONTEXTS`].
    modes: Vec<u8>,
    map: Vec<Code>,
}

impl<'a> Decoder<'a> {
    pub(crate) fn new(input: &'a [u8], limit: usize, max_work: u64) -> Self {
        Self {
            bits: Bits::new(input),
            out: Output::new(limit),
            meter: Meter { spent: 0, max: max_work },
            codes: Codes::default(),
            // As every stream begins (section 4): 4 is the last one, and 16 the fourth to last.
            distances: [16, 15, 11, 4],
            latest: 3,
            window: 0,
        }
    }

    /// What was decoded, and the work it took.
    pub(crate) fn finish(self) -> (Vec<u8>, u64) {
        (self.out.finish(), self.meter.spent)
    }

    pub(crate) fn run(&mut self) -> Result<(), Error> {
        self.window = self.window_size()?;
        loop {
            self.meter.charge(META_WORK)?;
            let last = self.bits.flag()?;
            if last && self.bits.flag()? {
                return self.bits.align();
            }
            let nibbles = match self.bits.take(2)? {
                3 => {
                    self.metadata()?;
                    if last {
                        return Ok(());
                    }
                    continue;
                }
                more => more.saturating_add(4),
            };
            let length = self.bits.take(nibbles.saturating_mul(4))?;
            if nibbles > 4 && length.wrapping_shr(nibbles.saturating_sub(1).saturating_mul(4)) == 0
            {
                return Err(Error::BadLength);
            }
            let length = usize::try_from(length).unwrap_or(0).saturating_add(1);
            if !last && self.bits.flag()? {
                self.bits.align()?;
                let bytes = self.bits.bytes(length);
                self.out.literal(bytes)?;
                if bytes.len() < length {
                    return Err(Error::Truncated);
                }
                continue;
            }
            self.compressed(length)?;
            if last {
                return self.bits.align();
            }
        }
    }

    /// The size of the window (section 9.1).
    fn window_size(&mut self) -> Result<usize, Error> {
        let bits = if self.bits.flag()? {
            match self.bits.take(3)? {
                0 => match self.bits.take(3)? {
                    0 => 17,
                    1 => return Err(Error::BadWindow),
                    n => n.saturating_add(8),
                },
                n => n.saturating_add(17),
            }
        } else {
            16
        };
        Ok(1usize.wrapping_shl(bits).saturating_sub(16))
    }

    /// Passes over a meta-block that writes nothing (section 9.2).
    fn metadata(&mut self) -> Result<(), Error> {
        if self.bits.flag()? {
            return Err(Error::BadLength);
        }
        let bytes = self.bits.take(2)?;
        let length = self.bits.take(bytes.saturating_mul(8))?;
        if bytes > 1 && length.wrapping_shr(bytes.saturating_sub(1).saturating_mul(8)) == 0 {
            return Err(Error::BadLength);
        }
        self.bits.align()?;
        if bytes > 0 {
            let length = usize::try_from(length).unwrap_or(0).saturating_add(1);
            if self.bits.bytes(length).len() < length {
                return Err(Error::Truncated);
            }
        }
        Ok(())
    }

    /// A number from 1 to 256, small ones in few bits (section 9.2).
    fn count(&mut self) -> Result<u32, Error> {
        if !self.bits.flag()? {
            return Ok(1);
        }
        let width = self.bits.take(3)?;
        let more = self.bits.take(width)?;
        Ok(1u32.wrapping_shl(width).saturating_add(more).saturating_add(1))
    }

    /// A length by its code in `table`, and the bits that follow.
    #[inline]
    fn length(&mut self, table: &[Length], code: u32) -> Result<u32, Error> {
        let code = usize::try_from(code).unwrap_or(usize::MAX);
        let (least, width) = table.get(code).copied().ok_or(Error::BadCode)?;
        Ok(least.saturating_add(self.bits.take(width)?))
    }

    fn blocks(&mut self) -> Result<Blocks, Error> {
        let types = self.count()?;
        let mut blocks = Blocks { types, codes: None, left: ENDLESS, current: 0, previous: 1 };
        if types > 1 {
            let symbols = usize::try_from(types).unwrap_or(0).saturating_add(2);
            let of_types = self.codes.read(symbols, &mut self.bits, &mut self.meter)?;
            let of_counts = self.codes.read(COUNTS, &mut self.bits, &mut self.meter)?;
            blocks.codes = Some((of_types, of_counts));
            let code = self.codes.next(of_counts, &mut self.bits)?;
            blocks.left = self.length(&BLOCK_COUNTS, code)?;
        }
        Ok(blocks)
    }

    /// Goes on to the next block, whose count is not 0.
    #[cold]
    fn switch(&mut self, blocks: &mut Blocks) -> Result<(), Error> {
        self.meter.charge(COMMAND_WORK)?;
        let Some((of_types, of_counts)) = blocks.codes else {
            blocks.left = ENDLESS;
            return Ok(());
        };
        let next = match self.codes.next(of_types, &mut self.bits)? {
            0 => blocks.previous,
            1 => blocks.current.saturating_add(1),
            n => n.saturating_sub(2),
        };
        blocks.previous = blocks.current;
        blocks.current = if next >= blocks.types { 0 } else { next };
        let code = self.codes.next(of_counts, &mut self.bits)?;
        blocks.left = self.length(&BLOCK_COUNTS, code)?;
        Ok(())
    }

    /// A context map of `size` entries (section 7.3), and how many codes it chooses among.
    fn map(&mut self, size: usize) -> Result<(Vec<u8>, u32), Error> {
        let codes = self.count()?;
        self.meter.charge(u64::try_from(size).unwrap_or(u64::MAX).saturating_mul(MAP_WORK))?;
        let mut map = Vec::new();
        map.try_reserve_exact(size).map_err(|_unavailable| Error::AllocationFailed)?;
        if codes == 1 {
            map.resize(size, 0);
            return Ok((map, codes));
        }
        let runs = if self.bits.flag()? { self.bits.take(4)?.saturating_add(1) } else { 0 };
        let symbols = usize::try_from(codes.saturating_add(runs)).unwrap_or(0);
        let code = self.codes.read(symbols, &mut self.bits, &mut self.meter)?;
        while map.len() < size {
            let symbol = self.codes.next(code, &mut self.bits)?;
            if symbol > 0 && symbol <= runs {
                let zeros = 1u32.wrapping_shl(symbol).saturating_add(self.bits.take(symbol)?);
                let end = map.len().saturating_add(usize::try_from(zeros).unwrap_or(usize::MAX));
                if end > size {
                    return Err(Error::BadContextMap);
                }
                map.resize(end, 0);
            } else {
                map.push(u8::try_from(symbol.saturating_sub(runs)).unwrap_or(0));
            }
        }
        if self.bits.flag()? {
            forth_from_front(&mut map);
        }
        Ok((map, codes))
    }

    /// Reads `count` codes for an alphabet of `symbols`.
    fn group(&mut self, count: u32, symbols: usize) -> Result<Vec<Code>, Error> {
        (0..count).map(|_| self.codes.read(symbols, &mut self.bits, &mut self.meter)).collect()
    }

    /// A meta-block of `length` bytes: its header (section 9.2), and its commands.
    fn compressed(&mut self, length: usize) -> Result<(), Error> {
        self.codes.clear();
        let literals = self.blocks()?;
        let commands = self.blocks()?;
        let distances = self.blocks()?;
        let postfix = self.bits.take(2)?;
        let direct = self.bits.take(4)?.wrapping_shl(postfix);
        let types = |blocks: &Blocks| usize::try_from(blocks.types).unwrap_or(0);
        let mut modes = Vec::with_capacity(types(&literals));
        for _ in 0..literals.types {
            modes.push(u8::try_from(self.bits.take(2)?).unwrap_or(0));
        }
        let (literal_map, literal_codes) =
            self.map(types(&literals).saturating_mul(LITERAL_CONTEXTS))?;
        let (distance_map, distance_codes) =
            self.map(types(&distances).saturating_mul(DISTANCE_CONTEXTS))?;
        let literal_codes = self.group(literal_codes, LITERALS)?;
        let command_codes = self.group(commands.types, COMMANDS)?;
        // Sixteen for the last distances, the direct ones, and 48 for each ending (section 4).
        let symbols = 48u32.wrapping_shl(postfix).saturating_add(16).saturating_add(direct);
        let distance_codes =
            self.group(distance_codes, usize::try_from(symbols).unwrap_or(usize::MAX))?;
        let literals =
            Literals { blocks: literals, modes, map: placed(&literal_map, &literal_codes) };
        let distances = Distances {
            postfix,
            direct,
            blocks: distances,
            map: placed(&distance_map, &distance_codes),
        };
        self.commands(length, literals, commands, &command_codes, distances)
    }

    /// The commands of a meta-block (section 9.3), until `left` bytes are written.
    fn commands(
        &mut self,
        mut left: usize,
        mut literals: Literals,
        mut commands: Blocks,
        codes: &[Code],
        mut distances: Distances,
    ) -> Result<(), Error> {
        let of = |blocks: &Blocks| {
            usize::try_from(blocks.current).ok().and_then(|c| codes.get(c)).copied().unwrap_or(0)
        };
        let mut code = of(&commands);
        loop {
            // A command may write nothing and take no bits: it is paid for all the same.
            self.meter.charge(COMMAND_WORK)?;
            if commands.left == 0 {
                self.switch(&mut commands)?;
                code = of(&commands);
            }
            commands.left = commands.left.saturating_sub(1);
            let command = self.codes.next(code, &mut self.bits)?;
            let cell = usize::try_from(command.wrapping_shr(6)).unwrap_or(usize::MAX);
            let (insert, copy) = CELLS.get(cell).copied().ok_or(Error::BadCode)?;
            let insert = self.length(&INSERTS, insert | (command.wrapping_shr(3) & 7))?;
            let copy = self.length(&COPIES, copy | (command & 7))?;
            let insert = usize::try_from(insert).unwrap_or(usize::MAX);
            let copy = usize::try_from(copy).unwrap_or(usize::MAX);
            left = left.checked_sub(insert).ok_or(Error::TooLong)?;
            if insert > 0 {
                self.insert(insert, &mut literals)?;
            }
            if left == 0 {
                return Ok(());
            }
            let distance =
                if command < SAME_DISTANCE { None } else { self.distance(copy, &mut distances)? };
            let farthest = self.window.min(self.out.len());
            let (distance, is_new) = match distance {
                Some(distance) => (distance, true),
                None => (self.past(0), false),
            };
            let written = if distance <= farthest {
                if is_new {
                    self.latest = self.latest.wrapping_add(1) & 3;
                    if let Some(slot) = self.distances.get_mut(self.latest) {
                        *slot = distance;
                    }
                }
                if copy > left {
                    return Err(Error::TooLong);
                }
                self.out.copy(distance, copy)?;
                copy
            } else {
                self.meter.charge(WORD_WORK)?;
                let number = distance.saturating_sub(farthest).saturating_sub(1);
                self.out.word(copy, number, left)?
            };
            left = left.saturating_sub(written);
            if left == 0 {
                return Ok(());
            }
        }
    }

    /// Writes `n` literals.
    #[inline]
    fn insert(&mut self, mut n: usize, literals: &mut Literals) -> Result<(), Error> {
        while n > 0 {
            if literals.blocks.left == 0 {
                self.switch(&mut literals.blocks)?;
            }
            let of_block = usize::try_from(literals.blocks.left).unwrap_or(usize::MAX).min(n);
            let kind = usize::try_from(literals.blocks.current).unwrap_or(0);
            let mode = literals.modes.get(kind).copied().unwrap_or(0);
            let begins = kind.saturating_mul(LITERAL_CONTEXTS);
            let map = literals.map.get(begins..begins.saturating_add(LITERAL_CONTEXTS));
            let map =
                map.and_then(|m| m.first_chunk::<LITERAL_CONTEXTS>()).ok_or(Error::BadCode)?;
            let [by_last, by_before] = CONTEXTS.get(usize::from(mode & 3)).ok_or(Error::BadCode)?;
            let (mut last, mut before) = self.out.last_two();
            let (codes, bits) = (&self.codes, &mut self.bits);
            self.out.write(of_block, |to| {
                let mut written = 0usize;
                for slot in to.iter_mut() {
                    let one = by_last.get(usize::from(last)).copied().unwrap_or(0);
                    let two = by_before.get(usize::from(before)).copied().unwrap_or(0);
                    let code = map.get(usize::from((one | two) & 63)).copied().unwrap_or(0);
                    match codes.next(code, bits) {
                        Ok(symbol) => *slot = symbol.to_le_bytes()[0],
                        Err(problem) => return (written, Err(problem)),
                    }
                    (last, before) = (*slot, last);
                    written = written.saturating_add(1);
                }
                (written, Ok(()))
            })?;
            literals.blocks.left =
                literals.blocks.left.saturating_sub(u32::try_from(of_block).unwrap_or(u32::MAX));
            n = n.saturating_sub(of_block);
        }
        Ok(())
    }

    /// The distance used `back` times ago.
    fn past(&self, back: usize) -> usize {
        self.distances.get(self.latest.wrapping_sub(back) & 3).copied().unwrap_or(0)
    }

    /// The distance of a copy of `copy` bytes (section 4), or `None` for the last one again, which is no new one.
    fn distance(&mut self, copy: usize, distances: &mut Distances) -> Result<Option<usize>, Error> {
        let blocks = &mut distances.blocks;
        if blocks.left == 0 {
            self.switch(blocks)?;
        }
        blocks.left = blocks.left.saturating_sub(1);
        // Copies of two, three and four bytes have contexts of their own.
        let context = copy.saturating_sub(2).min(DISTANCE_CONTEXTS.saturating_sub(1));
        let kind = usize::try_from(blocks.current).unwrap_or(0);
        let place = kind.saturating_mul(DISTANCE_CONTEXTS).saturating_add(context);
        let code = distances.map.get(place).copied().ok_or(Error::BadCode)?;
        let symbol = self.codes.next(code, &mut self.bits)?;
        let number = |n: u32| usize::try_from(n).unwrap_or(usize::MAX);
        if symbol < 16 {
            return match symbol {
                0 => Ok(None),
                1..=3 => Ok(Some(self.past(number(symbol)))),
                // Near the last one, or the one before it: 1, 2 or 3 less, or more.
                _ => {
                    let from = self.past(usize::from(symbol >= 10));
                    let step = symbol.saturating_sub(4) % 6;
                    let by = number(step.wrapping_shr(1).saturating_add(1));
                    let near =
                        if step & 1 == 0 { from.checked_sub(by) } else { from.checked_add(by) };
                    near.filter(|d| *d > 0).map(Some).ok_or(Error::BadDistance)
                }
            };
        }
        let symbol = symbol.saturating_sub(16);
        let Some(coded) = symbol.checked_sub(distances.direct) else {
            return Ok(Some(number(symbol).saturating_add(1)));
        };
        let postfix = distances.postfix;
        let width = coded.wrapping_shr(postfix.saturating_add(1)).saturating_add(1);
        let high = coded.wrapping_shr(postfix);
        let ending = coded & 1u32.wrapping_shl(postfix).saturating_sub(1);
        let offset = (2 | (high & 1)).wrapping_shl(width).saturating_sub(4);
        let far = offset.saturating_add(self.bits.take(width)?);
        let far = far.wrapping_shl(postfix).saturating_add(ending);
        Ok(Some(number(far.saturating_add(distances.direct)).saturating_add(1)))
    }
}

/// The codes that a map's entries choose.
fn placed(map: &[u8], codes: &[Code]) -> Vec<Code> {
    map.iter().map(|c| codes.get(usize::from(*c)).copied().unwrap_or(0)).collect()
}

/// Undoes the move to the front of each value as it is used (section 7.3).
fn forth_from_front(map: &mut [u8]) {
    let mut front = [0u8; 256];
    for (value, slot) in (0u8..=255).zip(front.iter_mut()) {
        *slot = value;
    }
    for slot in map {
        let at = usize::from(*slot);
        let value = front.get(at).copied().unwrap_or(0);
        front.copy_within(..at, 1);
        if let Some(first) = front.first_mut() {
            *first = value;
        }
        *slot = value;
    }
}
