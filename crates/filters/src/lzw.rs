//! `LZWDecode` (ISO 32000-2 §7.4.4): 9- to 12-bit codes, MSB first; 256 clears the table, 257
//! ends the data. With `EarlyChange` (the default) the code width grows one code early.

use crate::{Decoded, Error, Output};

// The code values ISO 32000-2 §7.4.4.2 fixes: 0..=255 stand for themselves, 256 clears the
// table, 257 ends the data, and new strings take codes from 258 up to the 12-bit limit, 4096.
const CLEAR: u16 = 256;
const END: u16 = 257;
const FIRST_FREE: u16 = 258;
const MAX_CODES: usize = 4096;

/// One table entry: the code of the string it extends (none for single bytes) and its last byte.
#[derive(Clone, Copy)]
struct Entry {
    prefix: Option<u16>,
    last: u8,
}

struct Table {
    entries: Vec<Entry>,
    width: u32,
    early: u16,
}

impl Table {
    fn new(early_change: bool) -> Self {
        let mut entries = Vec::with_capacity(MAX_CODES);
        entries.extend((0..=255u8).map(|last| Entry { prefix: None, last }));
        // Placeholders for CLEAR and END: never valid string codes.
        entries.extend([Entry { prefix: None, last: 0 }; 2]);
        Self { entries, width: 9, early: u16::from(early_change) }
    }

    fn reset(&mut self) {
        self.entries.truncate(usize::from(FIRST_FREE));
        self.width = 9;
    }

    fn next(&self) -> u16 {
        u16::try_from(self.entries.len()).unwrap_or(u16::MAX)
    }

    fn add(&mut self, prefix: u16, last: u8) {
        if self.entries.len() < MAX_CODES {
            self.entries.push(Entry { prefix: Some(prefix), last });
        }
        let threshold = 1u32.wrapping_shl(self.width);
        if u32::from(self.next().saturating_add(self.early)) >= threshold && self.width < 12 {
            self.width = self.width.saturating_add(1);
        }
    }

    /// Writes the string for `code` into `scratch`, in order. None for a code with no string.
    fn string(&self, code: u16, scratch: &mut Vec<u8>) -> Option<()> {
        scratch.clear();
        let mut at = Some(code);
        while let Some(c) = at {
            if c == CLEAR || c == END {
                return None;
            }
            let entry = self.entries.get(usize::from(c))?;
            scratch.push(entry.last);
            // A chain never exceeds the table size; a longer one would mean a cycle.
            if scratch.len() > MAX_CODES {
                return None;
            }
            at = entry.prefix;
        }
        scratch.reverse();
        Some(())
    }
}

/// MSB-first reader of variable-width codes.
struct Codes<'a> {
    input: &'a [u8],
    pos: usize,
    buf: u32,
    count: u32,
    /// Bits consumed, for error positions.
    consumed: usize,
}

impl Codes<'_> {
    fn read(&mut self, width: u32) -> Option<u16> {
        while self.count < width {
            let byte = *self.input.get(self.pos)?;
            self.pos = self.pos.saturating_add(1);
            self.buf = self.buf.wrapping_shl(8) | u32::from(byte);
            self.count = self.count.saturating_add(8);
        }
        let shift = self.count.saturating_sub(width);
        let mask = 1u32.wrapping_shl(width).wrapping_sub(1);
        let code = self.buf.checked_shr(shift).unwrap_or(0) & mask;
        self.count = shift;
        self.buf &= 1u32.wrapping_shl(shift).wrapping_sub(1);
        self.consumed = self.consumed.saturating_add(usize::try_from(width).unwrap_or(0));
        u16::try_from(code).ok()
    }
}

pub(crate) fn decode(input: &[u8], early_change: bool, limit: usize) -> Decoded {
    let mut out = Output::new(limit);
    let mut table = Table::new(early_change);
    let mut codes = Codes { input, pos: 0, buf: 0, count: 0, consumed: 0 };
    let mut previous: Option<u16> = None;
    let mut string = Vec::with_capacity(MAX_CODES);
    let mut prior = Vec::with_capacity(MAX_CODES);
    loop {
        let at = codes.consumed;
        let Some(code) = codes.read(table.width) else {
            return out.finish(Some(Error::MissingEnd));
        };
        match code {
            CLEAR => {
                table.reset();
                previous = None;
                continue;
            }
            END => return out.finish(None),
            _ => {}
        }
        let next = table.next();
        if code > next {
            return out.finish(Some(Error::BadCode { at }));
        }
        if code < next {
            if table.string(code, &mut string).is_none() {
                return out.finish(Some(Error::BadCode { at }));
            }
            if let (Some(p), Some(&first)) = (previous, string.first()) {
                table.add(p, first);
            }
        } else {
            // code == next, the KwKwK case: the code being defined is the previous string plus its own first
            // byte.
            let Some(p) = previous else { return out.finish(Some(Error::BadCode { at })) };
            if table.string(p, &mut prior).is_none() {
                return out.finish(Some(Error::BadCode { at }));
            }
            let Some(&first) = prior.first() else {
                return out.finish(Some(Error::BadCode { at }));
            };
            string.clear();
            string.extend_from_slice(&prior);
            string.push(first);
            table.add(p, first);
        }
        if let Err(e) = out.extend(&string) {
            return out.finish(Some(e));
        }
        previous = Some(code);
    }
}
