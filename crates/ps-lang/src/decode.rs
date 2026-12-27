//! Decoding filters that work in steps (PostScript Language Reference, §3.13; docs/plan-postscript.md §5): each takes
//! what bytes there are, says how many it used, and goes on where it stopped when there are more. The program goes
//! on right behind the data, so at its end a filter has used exactly what belongs to it.

mod flate;
mod lzw;
mod pictures;

use crate::lexer::{is_space, pair};
pub(crate) use flate::Flate;
pub(crate) use lzw::Lzw;
pub(crate) use pictures::{Fax, Jpeg};

/// How a step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// It can go on: with more bytes, or with more room.
    Going,
    /// The data has come to its end.
    Ended,
    /// The data is damaged from here on.
    Broken,
}

/// What a step did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// Bytes of the input that are done with.
    pub used: usize,
    pub state: State,
}

/// A filter at work.
#[derive(Debug)]
pub(crate) enum Decoder {
    Hexadecimal(Hexadecimal),
    Base85(Base85),
    RunLength(RunLength),
    SubFile(SubFile),
    Eexec(Eexec),
    Lzw(Box<Lzw>),
    Flate(Box<Flate>),
    Jpeg(Box<Jpeg>),
    Fax(Box<Fax>),
    /// Any of them with rows predicted from the one before.
    Predicted(Box<Self>, Box<Predictor>),
}

impl Decoder {
    /// Bytes it takes up, its tables included.
    pub(crate) fn size(&self) -> usize {
        /// A window of 32 KiB and two tables of 1024 entries; and 4096 codes.
        const FLATE: usize = 44 << 10;
        const LZW: usize = 32 << 10;
        match self {
            Self::Hexadecimal(_) | Self::Base85(_) | Self::RunLength(_) | Self::Eexec(_) => {
                size_of::<Self>()
            }
            Self::SubFile(d) => {
                d.mark.len().saturating_mul(1usize.saturating_add(size_of::<usize>()))
            }
            Self::Lzw(_) => LZW,
            Self::Flate(_) => FLATE,
            Self::Jpeg(d) => d.size(),
            Self::Fax(d) => d.size(),
            Self::Predicted(inner, rows) => {
                inner.size().saturating_add(rows.row_bytes.saturating_mul(3))
            }
        }
    }

    /// The source has come to its end: gives what is still held back.
    pub(crate) fn finish(&mut self, out: &mut Vec<u8>) {
        match self {
            Self::SubFile(part) => out.extend(part.rest()),
            Self::Jpeg(d) => {
                d.finish(out);
            }
            Self::Fax(d) => d.finish(out),
            Self::Hexadecimal(_)
            | Self::Base85(_)
            | Self::RunLength(_)
            | Self::Eexec(_)
            | Self::Lzw(_)
            | Self::Flate(_)
            | Self::Predicted(..) => {}
        }
    }

    /// Work done since this was asked last that does not go with the bytes taken and given.
    pub(crate) fn take_work(&mut self) -> u64 {
        match self {
            Self::Jpeg(d) => std::mem::take(&mut d.work),
            Self::Fax(d) => std::mem::take(&mut d.work),
            Self::Predicted(inner, _) => inner.take_work(),
            Self::Hexadecimal(_)
            | Self::Base85(_)
            | Self::RunLength(_)
            | Self::SubFile(_)
            | Self::Eexec(_)
            | Self::Lzw(_)
            | Self::Flate(_) => 0,
        }
    }

    /// Decodes from `input` into `out` until that has `room` bytes or a few more, or the input is used up.
    pub(crate) fn step(&mut self, input: &[u8], out: &mut Vec<u8>, room: usize) -> Step {
        match self {
            Self::Hexadecimal(d) => d.step(input, out, room),
            Self::Base85(d) => d.step(input, out, room),
            Self::RunLength(d) => d.step(input, out, room),
            Self::SubFile(d) => d.step(input, out, room),
            Self::Eexec(d) => d.step(input, out, room),
            Self::Lzw(d) => d.step(input, out, room),
            Self::Flate(d) => d.step(input, out, room),
            Self::Jpeg(d) => d.step(input, out, room),
            Self::Fax(d) => d.step(input, out),
            Self::Predicted(inner, rows) => {
                let mut plain = Vec::new();
                let step = inner.step(input, &mut plain, room.saturating_sub(out.len()).max(1));
                rows.feed(&plain, out, step.state != State::Going);
                step
            }
        }
    }
}

/// `ASCIIHexDecode`.
#[derive(Debug, Default)]
pub(crate) struct Hexadecimal {
    half: Option<u32>,
}

impl Hexadecimal {
    fn step(&mut self, input: &[u8], out: &mut Vec<u8>, room: usize) -> Step {
        for (at, byte) in input.iter().enumerate() {
            let used = at.saturating_add(1);
            if *byte == b'>' {
                if let Some(high) = self.half.take() {
                    out.push(pair(high, 0));
                }
                return Step { used, state: State::Ended };
            }
            // At the end of the room only what cannot make another byte is still taken, the end mark above all.
            if out.len() >= room && !is_space(*byte) {
                return Step { used: at, state: State::Going };
            }
            match char::from(*byte).to_digit(16) {
                Some(digit) => match self.half.take() {
                    None => self.half = Some(digit),
                    Some(high) => out.push(pair(high, digit)),
                },
                None if is_space(*byte) => {}
                None => return Step { used, state: State::Broken },
            }
        }
        Step { used: input.len(), state: State::Going }
    }
}

/// `ASCII85Decode`.
#[derive(Debug, Default)]
pub(crate) struct Base85 {
    group: u32,
    count: u8,
    /// A `~` was seen, and a `>` should follow.
    ending: bool,
}

impl Base85 {
    pub(crate) fn step(&mut self, input: &[u8], out: &mut Vec<u8>, room: usize) -> Step {
        for (at, byte) in input.iter().enumerate() {
            let used = at.saturating_add(1);
            if self.ending {
                // Some writers leave the `>` out, or put it on the next line.
                if is_space(*byte) {
                    continue;
                }
                let used = if *byte == b'>' { used } else { at };
                return Step { used, state: State::Ended };
            }
            match byte {
                b'~' => {
                    self.finish(out);
                    self.ending = true;
                }
                byte if is_space(*byte) => {}
                _ if out.len() >= room => return Step { used: at, state: State::Going },
                b'z' if self.count == 0 => out.extend_from_slice(&[0; 4]),
                b'!'..=b'u' => {
                    let digit = u32::from(byte.saturating_sub(b'!'));
                    self.group = self.group.wrapping_mul(85).wrapping_add(digit);
                    self.count = self.count.saturating_add(1);
                    if self.count == 5 {
                        out.extend_from_slice(&self.group.to_be_bytes());
                        (self.group, self.count) = (0, 0);
                    }
                }
                _ => return Step { used, state: State::Broken },
            }
        }
        Step { used: input.len(), state: State::Going }
    }

    /// What a group of fewer than five stands for: a byte fewer than it has digits.
    fn finish(&mut self, out: &mut Vec<u8>) {
        let missing = 5u8.saturating_sub(self.count);
        for _ in 0..missing {
            self.group = self.group.wrapping_mul(85).wrapping_add(84);
        }
        let bytes = self.group.to_be_bytes();
        out.extend(bytes.iter().take(usize::from(self.count.saturating_sub(1))));
        (self.group, self.count) = (0, 0);
    }
}

/// `RunLengthDecode`.
#[derive(Debug, Default)]
pub(crate) struct RunLength {
    /// Bytes to be copied as they are.
    copy: usize,
    /// How often the next byte is to be repeated.
    repeat: usize,
}

impl RunLength {
    fn step(&mut self, input: &[u8], out: &mut Vec<u8>, room: usize) -> Step {
        let mut rest = input;
        let used = |rest: &[u8]| input.len().saturating_sub(rest.len());
        while let Some((byte, after)) = rest.split_first() {
            if self.copy > 0 {
                let take = self.copy.min(rest.len()).min(room.saturating_sub(out.len()));
                let (now, later) = rest.split_at_checked(take).unwrap_or_default();
                out.extend_from_slice(now);
                self.copy = self.copy.saturating_sub(take);
                rest = later;
                if take == 0 {
                    break;
                }
            } else if self.repeat > 0 {
                if out.len() >= room {
                    break;
                }
                out.resize(out.len().saturating_add(self.repeat), *byte);
                self.repeat = 0;
                rest = after;
            } else {
                rest = after;
                match byte {
                    128 => return Step { used: used(rest), state: State::Ended },
                    0..=127 => self.copy = usize::from(*byte).saturating_add(1),
                    129..=255 => self.repeat = 257usize.saturating_sub(usize::from(*byte)),
                }
            }
        }
        Step { used: used(rest), state: State::Going }
    }
}

/// `SubFileDecode`: the bytes up to a mark, or a number of them.
#[derive(Debug)]
pub(crate) struct SubFile {
    /// What ends it; nothing for a number of bytes.
    mark: Vec<u8>,
    /// Marks that are passed on before the one that ends it, or bytes that are left.
    left: u64,
    /// Neither: all there is.
    all: bool,
    /// How much of the mark the last bytes were.
    matched: usize,
    /// For each length of match, the longest shorter one that ends the same way (Knuth, Morris and Pratt).
    shorter: Vec<usize>,
}

impl SubFile {
    pub(crate) fn new(mark: Vec<u8>, count: u64) -> Self {
        let mut shorter = vec![0usize; mark.len()];
        let mut length = 0usize;
        for at in 1..mark.len() {
            while length > 0 && mark.get(at) != mark.get(length) {
                length = shorter.get(length.saturating_sub(1)).copied().unwrap_or(0);
            }
            if mark.get(at) == mark.get(length) {
                length = length.saturating_add(1);
            }
            if let Some(slot) = shorter.get_mut(at) {
                *slot = length;
            }
        }
        let all = mark.is_empty() && count == 0;
        // Without passing any on, the first mark ends it and is not part of it.
        Self { mark, left: count, all, matched: 0, shorter }
    }

    fn step(&mut self, input: &[u8], out: &mut Vec<u8>, room: usize) -> Step {
        let space = room.saturating_sub(out.len());
        if self.mark.is_empty() {
            let left = if self.all {
                usize::MAX
            } else {
                usize::try_from(self.left).unwrap_or(usize::MAX)
            };
            let take = input.len().min(space).min(left);
            out.extend(input.iter().take(take));
            if !self.all {
                self.left = self.left.saturating_sub(u64::try_from(take).unwrap_or(u64::MAX));
            }
            let state = if self.all || self.left > 0 { State::Going } else { State::Ended };
            return Step { used: take, state };
        }
        for (at, byte) in input.iter().enumerate() {
            if out.len() >= room && self.matched == 0 && self.mark.first() != Some(byte) {
                return Step { used: at, state: State::Going };
            }
            while self.matched > 0 && self.mark.get(self.matched) != Some(byte) {
                let kept = self.shorter.get(self.matched.saturating_sub(1)).copied().unwrap_or(0);
                // What turns out not to be the mark is data after all.
                out.extend(self.mark.iter().take(self.matched.saturating_sub(kept)));
                self.matched = kept;
            }
            if self.mark.get(self.matched) == Some(byte) {
                self.matched = self.matched.saturating_add(1);
            } else {
                out.push(*byte);
            }
            if self.matched == self.mark.len() {
                self.matched = 0;
                let used = at.saturating_add(1);
                if self.left == 0 {
                    return Step { used, state: State::Ended };
                }
                self.left = self.left.saturating_sub(1);
                out.extend_from_slice(&self.mark);
                if self.left == 0 {
                    return Step { used, state: State::Ended };
                }
            }
        }
        Step { used: input.len(), state: State::Going }
    }

    /// The bytes held back as the beginning of a mark, which the end of the input shows they are not.
    pub(crate) fn rest(&mut self) -> Vec<u8> {
        let held = self.mark.iter().take(self.matched).copied().collect();
        self.matched = 0;
        held
    }
}

/// The key and the factors of `eexec` (Adobe Type 1 Font Format, §7.2).
const EEXEC_KEY: u16 = 55_665;
const C1: u16 = 52_845;
const C2: u16 = 22_719;
/// The bytes at the beginning that say nothing.
const RANDOM_BYTES: u8 = 4;

/// `eexec`: the encrypted part of a Type 1 font, as bytes or in hexadecimal.
#[derive(Debug)]
pub(crate) struct Eexec {
    key: u16,
    skip: u8,
    /// Whether it is in hexadecimal, once its first four characters have said so.
    hexadecimal: Option<bool>,
    half: Option<u32>,
}

impl Default for Eexec {
    fn default() -> Self {
        Self { key: EEXEC_KEY, skip: RANDOM_BYTES, hexadecimal: None, half: None }
    }
}

impl Eexec {
    /// How many characters of the input `bytes` that were decoded take up, not counting space; with a digit that waits
    /// for its other half. And whether they are digits.
    pub(crate) fn characters(&self, bytes: usize) -> (usize, bool) {
        if self.hexadecimal == Some(true) {
            (bytes.saturating_mul(2).saturating_add(usize::from(self.half.is_some())), true)
        } else {
            (bytes, false)
        }
    }

    fn step(&mut self, input: &[u8], out: &mut Vec<u8>, room: usize) -> Step {
        let mut start = 0usize;
        let hexadecimal = if let Some(known) = self.hexadecimal {
            known
        } else {
            // Space may stand before it (§7.2); then, unless all of four characters are digits, it is bytes.
            start = input.iter().position(|b| !is_space(*b)).unwrap_or(input.len());
            let Some(first) = input.get(start..).and_then(|rest| rest.first_chunk::<4>()) else {
                return Step { used: start, state: State::Going };
            };
            *self.hexadecimal.insert(first.iter().all(|b| b.is_ascii_hexdigit() || is_space(*b)))
        };
        for (at, byte) in input.iter().enumerate().skip(start) {
            // One byte at a time: the program closes this file in the middle of what is there, and goes on in the
            // one beneath right after the last byte it read.
            if out.len() >= room {
                return Step { used: at, state: State::Going };
            }
            let cipher = if hexadecimal {
                match (char::from(*byte).to_digit(16), self.half.take()) {
                    (Some(low), Some(high)) => pair(high, low),
                    (Some(high), None) => {
                        self.half = Some(high);
                        continue;
                    }
                    (None, half) => {
                        self.half = half;
                        if is_space(*byte) {
                            continue;
                        }
                        return Step { used: at, state: State::Broken };
                    }
                }
            } else {
                *byte
            };
            let plain = cipher ^ self.key.to_be_bytes()[0];
            self.key = u16::from(cipher).wrapping_add(self.key).wrapping_mul(C1).wrapping_add(C2);
            if self.skip > 0 {
                self.skip = self.skip.saturating_sub(1);
            } else {
                out.push(plain);
            }
        }
        Step { used: input.len(), state: State::Going }
    }
}

/// How rows were predicted, for `LZWDecode` and `FlateDecode` (§3.13.3).
#[derive(Debug)]
pub(crate) struct Predictor {
    /// The TIFF kind, or else PNG's, where each row says which.
    tiff: bool,
    /// Samples of a pixel, and bits of a sample.
    colours: usize,
    bits: usize,
    row_bytes: usize,
    pixel_bytes: usize,
    before: Vec<u8>,
    row: Vec<u8>,
}

/// The longest row: 2^20 pixels of 32 samples are more than any image has.
const MAX_ROW: usize = 1 << 26;

impl Predictor {
    /// `None` if there is nothing to undo, or no such rows.
    pub(crate) fn new(kind: i32, colours: i32, bits: i32, columns: i32) -> Option<Self> {
        let (colours, bits) = (usize::try_from(colours).ok()?, usize::try_from(bits).ok()?);
        let columns = usize::try_from(columns).ok()?;
        let row = columns.checked_mul(colours)?.checked_mul(bits)?.div_ceil(8);
        if kind < 2
            || row == 0
            || row > MAX_ROW
            || !(1..=32).contains(&colours)
            || !matches!(bits, 1 | 2 | 4 | 8 | 16)
        {
            return None;
        }
        let pixel_bytes = colours.saturating_mul(bits).div_ceil(8).max(1);
        let before = vec![0; row];
        Some(Self {
            tiff: kind == 2,
            colours,
            bits,
            row_bytes: row,
            pixel_bytes,
            before,
            row: Vec::new(),
        })
    }

    pub(crate) fn row_bytes(&self) -> usize {
        self.row_bytes
    }

    /// Takes `plain` as it was decoded, and adds each row to `out` once it is whole, or `last`.
    fn feed(&mut self, plain: &[u8], out: &mut Vec<u8>, last: bool) {
        let whole = self.row_bytes.saturating_add(usize::from(!self.tiff));
        let mut rest = plain;
        while !rest.is_empty() {
            let take = whole.saturating_sub(self.row.len()).min(rest.len());
            let (now, later) = rest.split_at_checked(take).unwrap_or_default();
            self.row.extend_from_slice(now);
            rest = later;
            if self.row.len() >= whole {
                self.undo(out);
            }
        }
        if last && self.row.len() > usize::from(!self.tiff) {
            self.undo(out);
        }
    }

    fn undo(&mut self, out: &mut Vec<u8>) {
        let mut row = std::mem::take(&mut self.row);
        if self.tiff {
            self.undo_tiff(&mut row);
            out.extend_from_slice(&row);
            row.clear();
            self.row = row;
            return;
        }
        let Some((kind, samples)) = row.split_first_mut() else { return };
        for at in 0..samples.len() {
            let left_at = at.checked_sub(self.pixel_bytes);
            let left = left_at.and_then(|i| samples.get(i)).copied().unwrap_or(0);
            let above = self.before.get(at).copied().unwrap_or(0);
            let corner = left_at.and_then(|i| self.before.get(i)).copied().unwrap_or(0);
            let guess = match kind {
                1 => left,
                2 => above,
                3 => u8::midpoint(left, above),
                4 => paeth(left, above, corner),
                _ => 0,
            };
            if let Some(sample) = samples.get_mut(at) {
                *sample = sample.wrapping_add(guess);
            }
        }
        out.extend_from_slice(samples);
        self.before.clear();
        self.before.extend_from_slice(samples);
        row.clear();
        self.row = row;
    }

    /// Each sample is the difference from the same one of the pixel to the left.
    fn undo_tiff(&self, row: &mut [u8]) {
        if self.bits == 8 {
            for at in self.colours..row.len() {
                let left =
                    at.checked_sub(self.colours).and_then(|i| row.get(i)).copied().unwrap_or(0);
                if let Some(sample) = row.get_mut(at) {
                    *sample = sample.wrapping_add(left);
                }
            }
            return;
        }
        // Other depths, a sample at a time.
        let depth = u32::try_from(self.bits).unwrap_or(0);
        let mask = 1u32.wrapping_shl(depth).wrapping_sub(1);
        let mut left = vec![0u32; self.colours];
        let samples = row.len().saturating_mul(8).checked_div(self.bits).unwrap_or(0);
        for sample in 0..samples {
            let bit = sample.saturating_mul(self.bits);
            let (byte, within) = (bit / 8, bit % 8);
            let Some(slot) = left.get_mut(sample.checked_rem(self.colours).unwrap_or(0)) else {
                return;
            };
            if self.bits == 16 {
                let Some([high, low]) = row.get_mut(byte..).and_then(|r| r.first_chunk_mut::<2>())
                else {
                    return;
                };
                *slot = slot.wrapping_add(u32::from(u16::from_be_bytes([*high, *low]))) & mask;
                [*high, *low] = u16::try_from(*slot).unwrap_or(0).to_be_bytes();
            } else {
                let shift = 8usize.saturating_sub(within).saturating_sub(self.bits);
                let shift = u32::try_from(shift).unwrap_or(0);
                let Some(cell) = row.get_mut(byte) else { return };
                *slot = slot.wrapping_add(u32::from(*cell).wrapping_shr(shift)) & mask;
                let cleared = u32::from(*cell) & !mask.wrapping_shl(shift);
                *cell = u8::try_from((cleared | slot.wrapping_shl(shift)) & 0xFF).unwrap_or(0);
            }
        }
    }
}

/// PNG's fourth predictor: whichever of the three is nearest to left + above - corner.
fn paeth(left: u8, above: u8, corner: u8) -> u8 {
    let (a, b, c) = (i16::from(left), i16::from(above), i16::from(corner));
    let guess = a.saturating_add(b).saturating_sub(c);
    let off = |v: i16| guess.saturating_sub(v).unsigned_abs();
    if off(a) <= off(b) && off(a) <= off(c) {
        left
    } else if off(b) <= off(c) {
        above
    } else {
        corner
    }
}
