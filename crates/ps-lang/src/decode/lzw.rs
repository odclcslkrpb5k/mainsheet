//! `LZWDecode` in steps: codes of 9 to 12 bits, the highest bit first (PostScript Language Reference, §3.13.3).

use super::{State, Step};

/// The code that empties the table, and the one that ends the data.
const CLEAR: u16 = 256;
const END: u16 = 257;
/// The first code that stands for more than a byte, and the most codes there are.
const FIRST: u16 = 258;
const CODES: u16 = 4096;

#[derive(Debug)]
pub(crate) struct Lzw {
    /// 1 if a code gets longer one code earlier than it must, as nearly all writers do.
    early: u16,
    bits: u32,
    held: u32,
    width: u32,
    /// For each code from [`FIRST`] on: the code before its last byte, and that byte.
    table: Vec<(u16, u8)>,
    last: Option<u16>,
    /// The bytes of one code, last first.
    word: Vec<u8>,
}

impl Lzw {
    pub(crate) fn new(early: bool) -> Self {
        let early = u16::from(early);
        Self { early, bits: 0, held: 0, width: 9, table: Vec::new(), last: None, word: Vec::new() }
    }

    pub(super) fn step(&mut self, input: &[u8], out: &mut Vec<u8>, room: usize) -> Step {
        let mut used = 0usize;
        loop {
            while self.held < self.width {
                let Some(byte) = input.get(used) else { return Step { used, state: State::Going } };
                self.bits = self.bits << 8 | u32::from(*byte);
                self.held = self.held.saturating_add(8);
                used = used.saturating_add(1);
            }
            let left = self.held.saturating_sub(self.width);
            let code = u16::try_from(
                self.bits.wrapping_shr(left) & 1u32.wrapping_shl(self.width).wrapping_sub(1),
            )
            .unwrap_or(END);
            // Only the marks are still taken when the room is full.
            if out.len() >= room && !matches!(code, CLEAR | END) {
                return Step { used, state: State::Going };
            }
            self.held = left;
            match code {
                CLEAR => {
                    self.table.clear();
                    self.width = 9;
                    self.last = None;
                }
                END => return Step { used, state: State::Ended },
                _ => {
                    if !self.code(code, out) {
                        return Step { used, state: State::Broken };
                    }
                }
            }
        }
    }

    /// Writes what `code` stands for, and notes a new one; whether there is such a code.
    fn code(&mut self, code: u16, out: &mut Vec<u8>) -> bool {
        let next = FIRST.saturating_add(u16::try_from(self.table.len()).unwrap_or(CODES));
        // The one that is about to be made: the last one, with its own first byte once more.
        let (spelt, again) = match self.last {
            Some(last) if code == next => (last, true),
            _ if code < CLEAR || code < next => (code, false),
            _ => return false,
        };
        self.word.clear();
        let mut at = spelt;
        while let Some((before, byte)) =
            at.checked_sub(FIRST).and_then(|i| self.table.get(usize::from(i)))
        {
            self.word.push(*byte);
            at = *before;
        }
        let first = u8::try_from(at).unwrap_or(0);
        out.push(first);
        out.extend(self.word.iter().rev());
        if again {
            out.push(first);
        }
        if let Some(last) = self.last
            && next < CODES
        {
            self.table.push((last, first));
            let coming = next.saturating_add(1).saturating_add(self.early);
            if u32::from(coming) >= 1u32.wrapping_shl(self.width) && self.width < 12 {
                self.width = self.width.saturating_add(1);
            }
        }
        self.last = Some(code);
        true
    }
}
