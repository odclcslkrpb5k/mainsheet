//! What is decoded: a buffer that grows as it is filled, whatever a header promises, and never past the limit.

use crate::Error;
use crate::tables::{Kind, TRANSFORMS, WORD_BITS};

/// The static dictionary (RFC 7932, appendix A). Nothing reads it, and so nothing brings it into memory, until a
/// stream refers to a word.
static WORDS: &[u8; 122_784] = include_bytes!("dictionary.bin");

/// The longest word it has.
const LONGEST: usize = 24;

/// The least a buffer grows to.
const LEAST: usize = 1 << 12;
/// Bytes that a short copy moves at once, and how many are copied so at the most.
const BLOCK: usize = 16;
const SHORT: usize = 64;

pub(crate) struct Output {
    /// Zeroed ahead of what is written.
    data: Vec<u8>,
    len: usize,
    limit: usize,
}

impl Output {
    pub(crate) fn new(limit: usize) -> Self {
        Self { data: Vec::new(), len: 0, limit }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// What was written.
    pub(crate) fn finish(mut self) -> Vec<u8> {
        self.data.truncate(self.len);
        self.data
    }

    /// The last byte written, and the one before it: 0 where there is none.
    pub(crate) fn last_two(&self) -> (u8, u8) {
        let back = |n: usize| self.len.checked_sub(n).and_then(|at| self.data.get(at)).copied();
        (back(1).unwrap_or(0), back(2).unwrap_or(0))
    }

    /// Room for `n` bytes more, or for as many as the limit leaves; how many those are.
    #[inline]
    fn room(&mut self, n: usize) -> Result<usize, Error> {
        let n = n.min(self.limit.saturating_sub(self.len));
        let need = self.len.saturating_add(n);
        if need > self.data.len() {
            self.grow(need)?;
        }
        Ok(n)
    }

    #[cold]
    fn grow(&mut self, need: usize) -> Result<(), Error> {
        let size = need.max(self.data.len().saturating_mul(2)).max(LEAST).min(self.limit);
        let more = size.saturating_sub(self.data.len());
        self.data.try_reserve_exact(more).map_err(|_unavailable| Error::AllocationFailed)?;
        self.data.resize(size, 0);
        Ok(())
    }

    fn over(&self) -> Error {
        Error::OutputLimit { limit: self.limit }
    }

    /// Lets `fill` write `n` bytes, or as many as the limit leaves: it says how many it wrote, and what went wrong
    /// if that was not all.
    #[inline]
    pub(crate) fn write(
        &mut self,
        n: usize,
        fill: impl FnOnce(&mut [u8]) -> (usize, Result<(), Error>),
    ) -> Result<(), Error> {
        let room = self.room(n)?;
        let end = self.len.saturating_add(room);
        let (written, result) = fill(self.data.get_mut(self.len..end).unwrap_or_default());
        self.len = self.len.saturating_add(written.min(room));
        result?;
        if room < n { Err(self.over()) } else { Ok(()) }
    }

    /// Writes `n` bytes from `distance` back, which may be fewer than `n`: then they repeat.
    #[inline]
    pub(crate) fn copy(&mut self, distance: usize, n: usize) -> Result<(), Error> {
        let room = self.room(n)?;
        let from = self.len.saturating_sub(distance);
        let end = self.len.saturating_add(room);
        // Most copies are short: a whole block at a time, where one fits before what is written now and there is
        // room after it. What the last block writes too much is written over.
        if distance >= BLOCK && self.data.len().saturating_sub(end) >= BLOCK {
            let (done, mut to) = self.data.split_at_mut_checked(self.len).unwrap_or_default();
            let mut back = done.get(from..).unwrap_or_default();
            let mut left = room.min(SHORT);
            while left > 0
                && let (Some(block), Some(slot)) =
                    (back.first_chunk::<BLOCK>(), to.first_chunk_mut::<BLOCK>())
            {
                *slot = *block;
                let size = left.min(BLOCK);
                self.len = self.len.saturating_add(size);
                left = left.saturating_sub(size);
                back = back.get(BLOCK..).unwrap_or_default();
                to = to.get_mut(BLOCK..).unwrap_or_default();
            }
        }
        // Each round copies all there is from that place on, so that short distances double.
        let from = self.len.saturating_sub(distance);
        while self.len < end {
            let size = self.len.saturating_sub(from).min(end.saturating_sub(self.len));
            if size == 0 {
                break;
            }
            // No longer than what lies between, so that what is read and what is written lie apart.
            let (done, ahead) = self.data.split_at_mut_checked(self.len).unwrap_or_default();
            let back = done.get(from..).unwrap_or_default();
            for (to, from) in ahead.iter_mut().zip(back.iter().take(size)) {
                *to = *from;
            }
            self.len = self.len.saturating_add(size);
        }
        if room < n { Err(self.over()) } else { Ok(()) }
    }

    /// Writes the dictionary word of `length` that `number` says, by its place and its transformation
    /// (section 8), if it is of `most` bytes at the most; how many it is of.
    pub(crate) fn word(
        &mut self,
        length: usize,
        number: usize,
        most: usize,
    ) -> Result<usize, Error> {
        let mut begins = 0usize;
        let mut words = 0usize;
        for (of, bits) in WORD_BITS.iter().enumerate().take(length.saturating_add(1)) {
            begins = begins.saturating_add(words.saturating_mul(of.saturating_sub(1)));
            words = if *bits > 0 { 1usize.wrapping_shl(*bits) } else { 0 };
        }
        // Nor are there any past the table's end; and where there are none of a length, nothing is divided.
        let of_length = number.checked_rem(words).filter(|_| length < WORD_BITS.len());
        let index = of_length.ok_or(Error::BadWord)?;
        let transform = number.checked_div(words).ok_or(Error::BadWord)?;
        let place = begins.saturating_add(index.saturating_mul(length));
        let word = WORDS.get(place..place.saturating_add(length)).ok_or(Error::BadWord)?;
        let (prefix, kind, suffix) = TRANSFORMS.get(transform).ok_or(Error::BadWord)?;
        let word = match *kind {
            Kind::OmitFirst(n) => word.get(n..).unwrap_or_default(),
            Kind::OmitLast(n) => word.get(..length.saturating_sub(n)).unwrap_or_default(),
            Kind::Identity | Kind::FermentFirst | Kind::FermentAll => word,
        };
        let size = prefix.len().saturating_add(word.len()).saturating_add(suffix.len());
        if size > most {
            return Err(Error::TooLong);
        }
        // Shaped first and written after, so that a limit within the word cuts what is right.
        let mut room = [0u8; LONGEST];
        let shaped = room.get_mut(..word.len()).unwrap_or_default();
        for (to, from) in shaped.iter_mut().zip(word) {
            *to = *from;
        }
        match *kind {
            Kind::FermentFirst => {
                let _next = ferment(shaped);
            }
            Kind::FermentAll => {
                let mut rest = &mut *shaped;
                while !rest.is_empty() {
                    let next = ferment(rest);
                    rest = rest.get_mut(next..).unwrap_or_default();
                }
            }
            Kind::Identity | Kind::OmitFirst(_) | Kind::OmitLast(_) => {}
        }
        for part in [prefix, &*shaped, suffix] {
            self.literal(part)?;
        }
        Ok(size)
    }

    /// Writes `bytes` as they are.
    pub(crate) fn literal(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.write(bytes.len(), |to| {
            for (to, from) in to.iter_mut().zip(bytes) {
                *to = *from;
            }
            (to.len(), Ok(()))
        })
    }
}

/// Makes the first letter of `word` a capital, after a fashion that is right for ASCII and fair for two bytes of
/// UTF-8 (section 8); how many bytes the letter was.
fn ferment(word: &mut [u8]) -> usize {
    match word {
        [first @ b'a'..=b'z', ..] => {
            *first ^= 0x20;
            1
        }
        [0xc0..=0xdf, second, ..] => {
            *second ^= 0x20;
            2
        }
        [0xe0..=0xff, _, third, ..] => {
            *third ^= 0x05;
            3
        }
        [0xc0..=0xdf, ..] => 2,
        [0xe0..=0xff, ..] => 3,
        _ => 1,
    }
}
