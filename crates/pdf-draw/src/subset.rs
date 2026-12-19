//! A glyph subset of a TrueType font, for fixtures that embed one: the glyphs a fixture shows
//! (and the components of composite ones) keep their outlines, every other glyph is emptied,
//! and the tables a renderer does not need are dropped. Glyph indices do not change, so the
//! font's own `cmap` and `hmtx` stay valid as they are.

use std::collections::BTreeSet;

use mainsheet_font::truetype::{CmapKind, Font};

/// The tables kept, in the sorted order a table directory wants.
const KEEP: [&[u8; 4]; 7] = [b"cmap", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp"];

/// `head`'s indexToLocFormat field, as a byte offset: the subset always writes long offsets.
const INDEX_TO_LOC_FORMAT: usize = 50;

// Composite-glyph flags (OpenType "glyf"): what follows each component's glyph index.
const ARG_1_AND_2_ARE_WORDS: u16 = 0x0001;
const WE_HAVE_A_SCALE: u16 = 0x0008;
const MORE_COMPONENTS: u16 = 0x0020;
const WE_HAVE_AN_X_AND_Y_SCALE: u16 = 0x0040;
const WE_HAVE_A_TWO_BY_TWO: u16 = 0x0080;

fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*data.get(at)?, *data.get(at.checked_add(1)?)?]))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    let b = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([*b.first()?, *b.get(1)?, *b.get(2)?, *b.get(3)?]))
}

/// The tables of `font`: tag and bytes.
fn tables(font: &[u8]) -> Option<Vec<([u8; 4], &[u8])>> {
    let count = usize::from(be16(font, 4)?);
    (0..count)
        .map(|i| {
            let record = 12usize.checked_add(i.checked_mul(16)?)?;
            let tag: [u8; 4] = font.get(record..record.checked_add(4)?)?.try_into().ok()?;
            let offset = usize::try_from(be32(font, record.checked_add(8)?)?).ok()?;
            let len = usize::try_from(be32(font, record.checked_add(12)?)?).ok()?;
            Some((tag, font.get(offset..offset.checked_add(len)?)?))
        })
        .collect()
}

/// The glyph ranges `loca` gives (long or short offsets), one per glyph.
fn ranges(loca: &[u8], long: bool, glyphs: usize) -> Option<Vec<(usize, usize)>> {
    let at = |i: usize| -> Option<usize> {
        if long {
            usize::try_from(be32(loca, i.checked_mul(4)?)?).ok()
        } else {
            usize::from(be16(loca, i.checked_mul(2)?)?).checked_mul(2)
        }
    };
    (0..glyphs).map(|g| Some((at(g)?, at(g.checked_add(1)?)?))).collect()
}

/// The glyphs a composite glyph's data names.
fn components(glyph: &[u8]) -> Vec<u16> {
    let mut out = Vec::new();
    if be16(glyph, 0).is_none_or(|n| n & 0x8000 == 0) {
        return out;
    }
    let mut at = 10usize;
    while let (Some(flags), Some(gid)) = (be16(glyph, at), be16(glyph, at.saturating_add(2))) {
        out.push(gid);
        let args = if flags & ARG_1_AND_2_ARE_WORDS != 0 { 4 } else { 2 };
        let scale = if flags & WE_HAVE_A_SCALE != 0 {
            2
        } else if flags & WE_HAVE_AN_X_AND_Y_SCALE != 0 {
            4
        } else if flags & WE_HAVE_A_TWO_BY_TWO != 0 {
            8
        } else {
            0
        };
        if flags & MORE_COMPONENTS == 0 {
            break;
        }
        at = at.saturating_add(4).saturating_add(args).saturating_add(scale);
    }
    out
}

/// A subset of `font` that draws the characters of `text`; `None` if the font cannot be read.
pub(crate) fn subset(font: &[u8], text: &str) -> Option<Vec<u8>> {
    let parsed = Font::parse(font).ok()?;
    let glyphs = usize::from(parsed.glyph_count());
    let all = tables(font)?;
    let table = |tag: &[u8; 4]| all.iter().find(|(t, _)| t == tag).map(|&(_, d)| d);
    let long = be16(table(b"head")?, INDEX_TO_LOC_FORMAT)? != 0;
    let glyf = table(b"glyf")?;
    let spans = ranges(table(b"loca")?, long, glyphs)?;
    // The glyphs to keep: .notdef, the text's, and every component of those, transitively.
    let mut keep: BTreeSet<u16> = BTreeSet::from([0]);
    let mut work: Vec<u16> = text
        .chars()
        .filter_map(|c| parsed.lookup(CmapKind::WindowsUnicode, u32::from(c)))
        .collect();
    while let Some(g) = work.pop() {
        if keep.insert(g) {
            let &(start, end) = spans.get(usize::from(g))?;
            work.extend(components(glyf.get(start..end)?));
        }
    }
    let mut new_glyf = Vec::new();
    let mut new_loca = Vec::new();
    for (g, &(start, end)) in spans.iter().enumerate() {
        new_loca.extend_from_slice(&u32::try_from(new_glyf.len()).ok()?.to_be_bytes());
        if keep.contains(&u16::try_from(g).ok()?) {
            new_glyf.extend_from_slice(glyf.get(start..end)?);
            // Glyphs start on even offsets.
            if new_glyf.len() % 2 == 1 {
                new_glyf.push(0);
            }
        }
    }
    new_loca.extend_from_slice(&u32::try_from(new_glyf.len()).ok()?.to_be_bytes());
    let mut head = table(b"head")?.to_vec();
    *head.get_mut(INDEX_TO_LOC_FORMAT.checked_add(1)?)? = 1;
    *head.get_mut(INDEX_TO_LOC_FORMAT)? = 0;
    let body: Vec<(&[u8; 4], Vec<u8>)> = KEEP
        .iter()
        .map(|&tag| {
            let data = match tag {
                b"glyf" => new_glyf.clone(),
                b"loca" => new_loca.clone(),
                b"head" => head.clone(),
                other => table(other)?.to_vec(),
            };
            Some((tag, data))
        })
        .collect::<Option<_>>()?;
    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    out.extend_from_slice(&u16::try_from(body.len()).ok()?.to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    let mut offset = 12usize.checked_add(body.len().checked_mul(16)?)?;
    for (tag, data) in &body {
        out.extend_from_slice(*tag);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&u32::try_from(offset).ok()?.to_be_bytes());
        out.extend_from_slice(&u32::try_from(data.len()).ok()?.to_be_bytes());
        // Tables start on four-byte boundaries.
        offset = offset.checked_add(data.len())?.next_multiple_of(4);
    }
    for (_, data) in &body {
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    Some(out)
}
