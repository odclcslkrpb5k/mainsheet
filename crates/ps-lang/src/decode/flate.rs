//! `FlateDecode` in steps: zlib's wrapper (RFC 1950) around deflate (RFC 1951). It keeps the last 32 KiB of its own
//! output, for references back, and between two steps no more than a few bits of the input: a block's header or a
//! code that is not all there is left for the next step, whole.

use super::{State, Step};

/// How far back a reference reaches (RFC 1951, §3.2.5).
const WINDOW: usize = 1 << 15;

/// The longest code, and the length up to which one is looked up in one go.
const LONGEST: usize = 15;
const QUICK: u32 = 10;

/// The bits a length and its distance take at most: 15 and 5 for the length, 15 and 13 for the distance.
const PAIR_BITS: u32 = 48;

/// What the length codes from 257 on stand for, and their extra bits; then the same for distances (§3.2.5).
const LENGTHS: [(u16, u8); 29] = [
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 0),
    (11, 1),
    (13, 1),
    (15, 1),
    (17, 1),
    (19, 2),
    (23, 2),
    (27, 2),
    (31, 2),
    (35, 3),
    (43, 3),
    (51, 3),
    (59, 3),
    (67, 4),
    (83, 4),
    (99, 4),
    (115, 4),
    (131, 5),
    (163, 5),
    (195, 5),
    (227, 5),
    (258, 0),
];
const DISTANCES: [(u16, u8); 30] = [
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 1),
    (7, 1),
    (9, 2),
    (13, 2),
    (17, 3),
    (25, 3),
    (33, 4),
    (49, 4),
    (65, 5),
    (97, 5),
    (129, 6),
    (193, 6),
    (257, 7),
    (385, 7),
    (513, 8),
    (769, 8),
    (1025, 9),
    (1537, 9),
    (2049, 10),
    (3073, 10),
    (4097, 11),
    (6145, 11),
    (8193, 12),
    (12289, 12),
    (16385, 13),
    (24577, 13),
];
/// The order in which the lengths of the code for code lengths come (§3.2.7).
const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// A Huffman code.
#[derive(Debug, Default)]
struct Code {
    /// For each value of the next [`QUICK`] bits: the symbol and the length of its code; 0 for a longer one.
    quick: Vec<(u16, u8)>,
    /// How many codes there are of each length, and the symbols in the order of their codes.
    counts: [u16; LONGEST + 1],
    symbols: Vec<u16>,
}

impl Code {
    /// The code whose symbols have these `lengths`; `None` if there are more codes than fit.
    fn new(lengths: &[u8]) -> Option<Self> {
        let mut code = Self { quick: vec![(0, 0); 1 << QUICK], ..Self::default() };
        for length in lengths {
            let count = code.counts.get_mut(usize::from(*length))?;
            *count = count.saturating_add(1);
        }
        let mut left = 1i32;
        let mut starts = [0u16; LONGEST + 2];
        let mut firsts = [0u16; LONGEST + 2];
        for length in 1..=LONGEST {
            let count = *code.counts.get(length)?;
            left = left.saturating_mul(2).saturating_sub(i32::from(count));
            if left < 0 {
                return None;
            }
            let next = length.saturating_add(1);
            *starts.get_mut(next)? = starts.get(length)?.saturating_add(count);
            *firsts.get_mut(next)? = firsts.get(length)?.saturating_add(count).wrapping_shl(1);
        }
        code.symbols = vec![0; lengths.len()];
        for (symbol, length) in lengths.iter().enumerate().filter(|(_, l)| **l > 0) {
            let (symbol, slot) =
                (u16::try_from(symbol).ok()?, starts.get_mut(usize::from(*length))?);
            *code.symbols.get_mut(usize::from(*slot))? = symbol;
            *slot = slot.saturating_add(1);
            let bits = firsts.get_mut(usize::from(*length))?;
            code.look_up(*bits, *length, symbol);
            *bits = bits.wrapping_add(1);
        }
        code.counts[0] = 0;
        Some(code)
    }

    /// Notes a short code wherever the next bits begin with it. (Codes come highest bit first, all else lowest.)
    fn look_up(&mut self, code: u16, length: u8, symbol: u16) {
        if u32::from(length) > QUICK {
            return;
        }
        let shift = 16u32.saturating_sub(u32::from(length));
        let reversed = usize::from(code.reverse_bits().wrapping_shr(shift));
        for entry in
            self.quick.iter_mut().skip(reversed).step_by(1usize.wrapping_shl(u32::from(length)))
        {
            *entry = (symbol, length);
        }
    }

    /// The symbol whose code `bits` begins with, and how long that is.
    fn symbol(&self, bits: u64) -> Option<(u16, u32)> {
        let low = usize::try_from(bits & ((1 << QUICK) - 1)).unwrap_or(0);
        match self.quick.get(low) {
            Some((symbol, length)) if *length > 0 => return Some((*symbol, u32::from(*length))),
            _ => {}
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for (count, length) in self.counts.iter().skip(1).zip(0u32..) {
            code |= i32::from(bits.wrapping_shr(length) & 1 != 0);
            let count = i32::from(*count);
            if code.saturating_sub(count) < first {
                let place = index.saturating_add(code.saturating_sub(first));
                let symbol = self.symbols.get(usize::try_from(place).ok()?)?;
                return Some((*symbol, length.saturating_add(1)));
            }
            index = index.saturating_add(count);
            first = first.saturating_add(count).saturating_mul(2);
            code = code.saturating_mul(2);
        }
        None
    }
}

#[derive(Debug)]
enum Stage {
    /// Before zlib's two bytes.
    Wrapper,
    /// Before a block.
    Block,
    /// Bytes to be copied.
    Stored(usize),
    Codes(Box<(Code, Code)>),
    /// Before the four bytes of the checksum, which is not checked: what is there is shown.
    Checksum,
}

/// Bits of the input, lowest first.
#[derive(Debug, Clone, Copy)]
struct Bits<'a> {
    input: &'a [u8],
    used: usize,
    ahead: u64,
    held: u32,
}

impl Bits<'_> {
    /// Holds at least `count` bits, up to 56, if there are as many.
    fn fill(&mut self, count: u32) -> bool {
        while self.held < count {
            let Some(byte) = self.input.get(self.used) else { return false };
            self.ahead |= u64::from(*byte).wrapping_shl(self.held);
            self.held = self.held.saturating_add(8);
            self.used = self.used.saturating_add(1);
        }
        true
    }

    fn drop(&mut self, count: u32) {
        self.ahead = self.ahead.wrapping_shr(count);
        self.held = self.held.saturating_sub(count);
    }

    /// The next `count` bits, 16 at most; `None` if they are not there.
    fn take(&mut self, count: u32) -> Option<u32> {
        if !self.fill(count) {
            return None;
        }
        let value = u32::try_from(self.ahead & 1u64.wrapping_shl(count).wrapping_sub(1)).ok()?;
        self.drop(count);
        Some(value)
    }
}

/// See the module.
#[derive(Debug)]
pub(crate) struct Flate {
    stage: Stage,
    /// The block under way is the last one.
    last: bool,
    bits: u64,
    held: u32,
    window: Vec<u8>,
    /// Where in the window the next byte goes, and whether it has been around.
    at: usize,
    full: bool,
    /// The part of a reference that did not fit into the room: how long, and how far back.
    left: (usize, usize),
}

/// Why a part cannot be read.
enum Short {
    /// It is not all there.
    Cut,
    Broken,
}

impl Default for Flate {
    fn default() -> Self {
        let window = vec![0; WINDOW];
        Self {
            stage: Stage::Wrapper,
            last: false,
            bits: 0,
            held: 0,
            window,
            at: 0,
            full: false,
            left: (0, 0),
        }
    }
}

impl Flate {
    pub(super) fn step(&mut self, input: &[u8], out: &mut Vec<u8>, room: usize) -> Step {
        let mut from = Bits { input, used: 0, ahead: self.bits, held: self.held };
        let state = loop {
            // What a part has used only counts once the part is whole.
            let before = from;
            match self.part(&mut from, out, room) {
                Ok(None) => {}
                Ok(Some(state)) => break state,
                Err(Short::Cut) => {
                    from = before;
                    break State::Going;
                }
                Err(Short::Broken) => break State::Broken,
            }
        };
        if state != State::Going {
            // Whole bytes that were only held are not used.
            from.used = from.used.saturating_sub(usize::try_from(from.held / 8).unwrap_or(0));
            from.held = 0;
            from.ahead = 0;
        }
        (self.bits, self.held) = (from.ahead, from.held);
        Step { used: from.used, state }
    }

    /// Reads a header, or codes until the room is full: `None` to go on.
    fn part(
        &mut self,
        from: &mut Bits<'_>,
        out: &mut Vec<u8>,
        room: usize,
    ) -> Result<Option<State>, Short> {
        match &mut self.stage {
            Stage::Wrapper => {
                let header = from.take(16).ok_or(Short::Cut)?;
                let [method, flags] = u16::try_from(header).unwrap_or(0).to_le_bytes();
                let check = u16::from_be_bytes([method, flags]);
                if method & 0x0F != 8 || check % 31 != 0 || flags & 0x20 != 0 {
                    return Err(Short::Broken);
                }
                self.stage = Stage::Block;
            }
            Stage::Block if self.last => self.stage = Stage::Checksum,
            Stage::Block => {
                self.last = from.take(1).ok_or(Short::Cut)? == 1;
                match Self::block(from) {
                    Ok(stage) => self.stage = stage,
                    Err(why) => {
                        self.last = false;
                        return Err(why);
                    }
                }
            }
            Stage::Stored(left) => {
                if *left == 0 {
                    self.stage = Stage::Block;
                } else if out.len() >= room {
                    return Ok(Some(State::Going));
                } else {
                    let byte = u8::try_from(from.take(8).ok_or(Short::Cut)?).unwrap_or(0);
                    *left = left.saturating_sub(1);
                    self.put(byte, out);
                }
            }
            Stage::Codes(_) => return self.codes(from, out, room),
            Stage::Checksum => {
                let odd = from.held % 8;
                from.drop(odd);
                from.take(16).ok_or(Short::Cut)?;
                from.take(16).ok_or(Short::Cut)?;
                return Ok(Some(State::Ended));
            }
        }
        Ok(None)
    }

    /// The header of a block, after the bit that says whether it is the last.
    fn block(from: &mut Bits<'_>) -> Result<Stage, Short> {
        Ok(match from.take(2).ok_or(Short::Cut)? {
            0 => {
                let odd = from.held % 8;
                from.drop(odd);
                let length = from.take(16).ok_or(Short::Cut)?;
                let check = from.take(16).ok_or(Short::Cut)?;
                if length ^ check != 0xFFFF {
                    return Err(Short::Broken);
                }
                Stage::Stored(usize::try_from(length).unwrap_or(0))
            }
            1 => {
                // The code everybody knows (§3.2.6).
                let lengths: Vec<u8> = (0u16..288)
                    .map(|s| match s {
                        144..=255 => 9,
                        256..=279 => 7,
                        _ => 8, // 0 to 143, and 280 to 287
                    })
                    .collect();
                let codes = Code::new(&lengths).zip(Code::new(&[5; 30]));
                Stage::Codes(Box::new(codes.ok_or(Short::Broken)?))
            }
            2 => Stage::Codes(Box::new(dynamic(from)?)),
            _ => return Err(Short::Broken),
        })
    }

    fn put(&mut self, byte: u8, out: &mut Vec<u8>) {
        out.push(byte);
        if let Some(slot) = self.window.get_mut(self.at) {
            *slot = byte;
        }
        self.at = self.at.saturating_add(1);
        if self.at == WINDOW {
            self.at = 0;
            self.full = true;
        }
    }

    /// Copies what was left of a reference, as far as there is room.
    fn copy(&mut self, out: &mut Vec<u8>, room: usize) {
        let (length, back) = self.left;
        let now = length.min(room.saturating_sub(out.len()));
        for _ in 0..now {
            let from = self.at.wrapping_sub(back) & (WINDOW - 1);
            let byte = self.window.get(from).copied().unwrap_or(0);
            self.put(byte, out);
        }
        self.left = (length.saturating_sub(now), back);
    }

    fn codes(
        &mut self,
        from: &mut Bits<'_>,
        out: &mut Vec<u8>,
        room: usize,
    ) -> Result<Option<State>, Short> {
        let Stage::Codes(codes) = std::mem::replace(&mut self.stage, Stage::Block) else {
            return Err(Short::Broken);
        };
        let outcome = loop {
            self.copy(out, room);
            // What is owed comes before anything else, the end of the block too.
            if self.left.0 > 0 {
                break Ok(Some(State::Going));
            }
            let before = *from;
            // Short of that many bits, the end of the data may still hold a whole code.
            from.fill(PAIR_BITS);
            let Some((symbol, length)) = codes.0.symbol(from.ahead) else {
                break Err(Short::Broken);
            };
            if length > from.held {
                *from = before;
                break Ok(Some(State::Going));
            }
            if symbol == 256 {
                from.drop(length);
                return Ok(None);
            }
            // Only the end of the block is still taken when the room is full.
            if out.len() >= room {
                *from = before;
                break Ok(Some(State::Going));
            }
            from.drop(length);
            if let Ok(byte) = u8::try_from(symbol) {
                self.put(byte, out);
                continue;
            }
            match reference(symbol, &codes.1, from) {
                Ok((_, back)) if back > self.at && !self.full => break Err(Short::Broken),
                Ok(pair) => self.left = pair,
                Err(Short::Cut) => {
                    *from = before;
                    break Ok(Some(State::Going));
                }
                Err(Short::Broken) => break Err(Short::Broken),
            }
        };
        self.stage = Stage::Codes(codes);
        outcome
    }
}

/// The length and the distance that begin with `symbol`.
fn reference(symbol: u16, distances: &Code, from: &mut Bits<'_>) -> Result<(usize, usize), Short> {
    let (base, extra) =
        LENGTHS.get(usize::from(symbol.saturating_sub(257))).ok_or(Short::Broken)?;
    let more = from.take(u32::from(*extra)).ok_or(Short::Cut)?;
    let length = usize::from(*base).saturating_add(usize::try_from(more).unwrap_or(0));
    from.fill(28);
    let (symbol, bits) = distances.symbol(from.ahead).ok_or(Short::Broken)?;
    if bits > from.held {
        return Err(Short::Cut);
    }
    from.drop(bits);
    let (base, extra) = DISTANCES.get(usize::from(symbol)).ok_or(Short::Broken)?;
    let more = from.take(u32::from(*extra)).ok_or(Short::Cut)?;
    Ok((length, usize::from(*base).saturating_add(usize::try_from(more).unwrap_or(0))))
}

/// The two codes a block brings along (§3.2.7).
fn dynamic(from: &mut Bits<'_>) -> Result<(Code, Code), Short> {
    let mut count = |bits: u32, least: usize| {
        let more = from.take(bits).ok_or(Short::Cut)?;
        Ok(usize::try_from(more).unwrap_or(0).saturating_add(least))
    };
    let (literals, distances, lengths) = (count(5, 257)?, count(5, 1)?, count(4, 4)?);
    let mut first = [0u8; 19];
    for place in ORDER.iter().take(lengths) {
        let length = u8::try_from(from.take(3).ok_or(Short::Cut)?).unwrap_or(0);
        if let Some(slot) = first.get_mut(*place) {
            *slot = length;
        }
    }
    let code = Code::new(&first).ok_or(Short::Broken)?;
    let all = literals.saturating_add(distances);
    let mut lengths: Vec<u8> = Vec::with_capacity(all);
    while lengths.len() < all {
        from.fill(14);
        let (symbol, bits) = code.symbol(from.ahead).ok_or(Short::Broken)?;
        if bits > from.held {
            return Err(Short::Cut);
        }
        from.drop(bits);
        let (value, least, extra) = match symbol {
            0..=15 => (u8::try_from(symbol).unwrap_or(0), 1, 0),
            16 => (*lengths.last().ok_or(Short::Broken)?, 3, 2),
            17 => (0, 3, 3),
            _ => (0, 11, 7),
        };
        let more = from.take(extra).ok_or(Short::Cut)?;
        let times = usize::try_from(more).unwrap_or(0).saturating_add(least);
        if lengths.len().saturating_add(times) > all {
            return Err(Short::Broken);
        }
        lengths.resize(lengths.len().saturating_add(times), value);
    }
    let (first, second) = lengths.split_at_checked(literals).unwrap_or_default();
    Code::new(first).zip(Code::new(second)).ok_or(Short::Broken)
}
