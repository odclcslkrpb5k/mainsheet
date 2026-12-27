//! The predefined `CMaps` of Chinese, Japanese and Korean text (ISO 32000-2 table 116), and what the glyphs
//! they select say.
//!
//! They lie packed in the program (fonts/cmaps, made by tools/gen-cmaps), half a megabyte that is neither
//! read nor brought into memory until a document names one: a look into the index, less than a page of
//! memory, finds its data, and that alone is unpacked, once for a page.

use crate::map::{CMap, MAX_CODE_LEN, Space, flatten};

/// The file; tools/gen-cmaps describes it.
static DATA: &[u8] = include_bytes!("../../../fonts/cmaps/cmaps.bin");

/// The most `CMaps` that build on one another; two are the most there are.
const MAX_BASES: u32 = 4;

/// The base of a `CMap` that has none.
const NO_BASE: u8 = 255;

/// Reads the file from its beginning on.
struct Reader(&'static [u8]);

impl Reader {
    fn take(&mut self, count: usize) -> Option<&'static [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    /// A number of seven bits a byte, the lowest first.
    fn number(&mut self) -> Option<u32> {
        let mut value = 0u32;
        // Five bytes hold 32 bits.
        for shift in [0u32, 7, 14, 21, 28] {
            let byte = self.byte()?;
            value |= u32::from(byte & 0x7f).checked_shl(shift)?;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }
}

/// The entries of the index: each `CMap`'s name, and where its data begins.
fn index() -> impl Iterator<Item = (&'static [u8], usize)> {
    let mut reader = Reader(DATA);
    let count =
        reader.take(2).and_then(|c| <[u8; 2]>::try_from(c).ok()).map_or(0, u16::from_be_bytes);
    (0..count).map_while(move |_| {
        let length = reader.byte()?;
        let name = reader.take(usize::from(length))?;
        let begins = <[u8; 4]>::try_from(reader.take(4)?).ok()?;
        Some((name, usize::try_from(u32::from_be_bytes(begins)).ok()?))
    })
}

/// The predefined `CMap` called `name`.
pub(crate) fn cmap(name: &[u8]) -> Option<CMap> {
    let (_, begins) = index().find(|(n, _)| *n == name)?;
    let (mut spaces, mut ranges) = (Vec::new(), Vec::new());
    let vertical = unpack(begins, &mut spaces, &mut ranges, 0)?;
    // One by itself is in order. What builds on another was put after it, and wins.
    if !ranges.is_sorted_by(|a, b| a.1 < b.0) {
        ranges = flatten(&ranges);
    }
    Some(CMap { spaces, ranges, identity: false, vertical })
}

/// Unpacks what begins at `begins`, its base first; whether it writes downwards.
fn unpack(
    begins: usize,
    spaces: &mut Vec<Space>,
    ranges: &mut Vec<(u32, u32, u32)>,
    depth: u32,
) -> Option<bool> {
    let mut reader = Reader(DATA.get(begins..)?);
    let down = reader.byte()? == 1;
    let base = reader.byte()?;
    if base != NO_BASE && depth < MAX_BASES {
        let (_, begins) = index().nth(usize::from(base))?;
        unpack(begins, spaces, ranges, depth.saturating_add(1))?;
    }
    for _ in 0..reader.byte()? {
        let len = usize::from(reader.byte()?);
        let mut bound = || -> Option<[u8; MAX_CODE_LEN]> {
            let mut bytes = [0; MAX_CODE_LEN];
            bytes.get_mut(..len)?.copy_from_slice(reader.take(len)?);
            Some(bytes)
        };
        spaces.push(Space { len, low: bound()?, high: bound()? });
    }
    let (mut code, mut cid) = (0u32, 0u32);
    for _ in 0..reader.number()? {
        let first = code.checked_add(reader.number()?)?;
        let last = first.checked_add(reader.number()?)?;
        let step = reader.number()?;
        let half = step / 2;
        cid = if step % 2 == 0 {
            cid.checked_add(half)?
        } else {
            cid.checked_sub(half)?.checked_sub(1)?
        };
        ranges.push((first, last, cid));
        let after = last.saturating_sub(first).saturating_add(1);
        (code, cid) = (last.saturating_add(1), cid.checked_add(after)?);
    }
    Some(down)
}

/// For Adobe's character collection `ordering`: the `CMap` from Unicode, and one whose codes of one byte are
/// ASCII, for the letters of half the width, which Unicode does not tell from the others.
fn maps(ordering: &[u8]) -> Option<(&'static [u8], &'static [u8])> {
    Some(match ordering {
        b"GB1" => (b"UniGB-UTF16-H", b"GBK-EUC-H"),
        b"CNS1" => (b"UniCNS-UTF16-H", b"ETen-B5-H"),
        b"Japan1" => (b"UniJIS-UTF16-H", b"90ms-RKSJ-H"),
        b"Korea1" => (b"UniKS-UTF16-H", b"KSCms-UHC-HW-H"),
        _ => return None,
    })
}

/// The collection of Adobe's that the predefined `CMap` called `name` selects glyphs of (table 116).
#[must_use]
pub fn ordering(name: &[u8]) -> Option<&'static [u8]> {
    // What the names of the other collections begin with; the rest are of Japan1.
    const OTHERS: [(&[u8], &[u8]); 10] = [
        (b"GB", b"GB1"),
        (b"UniGB", b"GB1"),
        (b"B5", b"CNS1"),
        (b"HKscs", b"CNS1"),
        (b"ETen", b"CNS1"),
        (b"CNS", b"CNS1"),
        (b"UniCNS", b"CNS1"),
        (b"KSC", b"Korea1"),
        (b"UniKS", b"Korea1"),
        (b"", b"Japan1"),
    ];
    index().find(|(n, _)| *n == name)?;
    OTHERS.iter().find(|(start, _)| name.starts_with(start)).map(|(_, ordering)| *ordering)
}

/// How wide the glyphs of a collection are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    /// As the font has it: Latin letters.
    Own,
    /// Half as wide as they are high.
    Half,
    /// As wide as they are high.
    Whole,
}

/// The glyphs of half the width in Japan1 that are neither letters nor in one piece with them: kana, and frames (Adobe
/// Technical Note #5078). The others begin after them.
const JAPANESE_HALVES: (u32, u32) = (231, 632);

/// What the glyphs of a character collection say.
#[derive(Debug)]
pub struct Characters {
    /// First CID, last CID, and the first one's character.
    said: Vec<(u32, u32, u32)>,
    /// Glyphs that are half as wide as they are high.
    halves: Vec<(u32, u32)>,
    /// The space as wide as a character: the glyphs before it are Latin letters, each of its own width.
    first_wide: u32,
}

impl Characters {
    /// For fonts of Adobe's collection `ordering`.
    #[must_use]
    pub fn of(ordering: &[u8]) -> Option<Self> {
        let (unicode, ascii) = maps(ordering)?;
        // Two characters may show the same glyph. The last in this order wins: letters of half the width,
        // the shapes made for other uses, and of the rest the lowest at the end.
        let turned = |&(first, last, cid): &(u32, u32, u32)| {
            let length = last.checked_sub(first)?;
            Some((cid, cid.checked_add(length)?, character(first)?))
        };
        let of_ascii = |r: &&(u32, u32, u32)| r.0 >= 0x20 && r.1 <= 0x7e;
        let ranges = cmap(ascii)?.ranges;
        let mut said: Vec<_> = ranges.iter().filter(of_ascii).filter_map(turned).collect();
        let mut halves: Vec<_> = said.iter().map(|&(first, last, _)| (first, last)).collect();
        if ordering == b"Japan1" {
            halves.push(JAPANESE_HALVES);
        }
        let unicode = cmap(unicode)?;
        let first_wide = unicode.cid(0x3000);
        let ranges: Vec<_> = unicode.ranges.iter().rev().filter_map(turned).collect();
        let (made, plain): (Vec<_>, Vec<_>) = ranges.into_iter().partition(|r| is_made(r.2));
        said.extend(made);
        said.extend(plain);
        Some(Self { said: flatten(&said), halves, first_wide })
    }

    /// The character that the glyph `cid` shows.
    #[must_use]
    pub fn said(&self, cid: u32) -> Option<u32> {
        let i = self.said.partition_point(|r| r.0 <= cid);
        let &(first, last, character) = self.said.get(i.checked_sub(1)?)?;
        (cid <= last).then(|| character.saturating_add(cid.saturating_sub(first)))
    }

    /// How wide the glyph `cid` is.
    #[must_use]
    pub fn width(&self, cid: u32) -> Width {
        if self.halves.iter().any(|(first, last)| (*first..=*last).contains(&cid)) {
            Width::Half
        } else if cid < self.first_wide {
            Width::Own
        } else {
            Width::Whole
        }
    }

    /// How many ranges it has: what making it costs.
    #[must_use]
    pub fn count(&self) -> usize {
        self.said.len()
    }
}

/// The character that a code of UTF-16 stands for: of two bytes, or of a pair's four.
fn character(code: u32) -> Option<u32> {
    let Some(high) = (code >> 16).checked_sub(0xd800) else { return Some(code) };
    let low = (code & 0xffff).checked_sub(0xdc00)?;
    high.checked_mul(0x400)?.checked_add(low)?.checked_add(0x1_0000)
}

/// Whether `character` is a shape made for another use: a radical by itself, or for compatibility.
fn is_made(character: u32) -> bool {
    matches!(character, 0x2e80..=0x2fdf | 0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff00..=0xffef | 0x2_f800..=0x2_fa1f)
}
