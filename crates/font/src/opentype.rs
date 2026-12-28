//! OpenType fonts as a format that names characters needs them, and not only glyphs (ECMA-388 §9.1.7.5 and §12.1): the
//! one character map that counts, and the measures for letters that stand on their side. The outlines are those of
//! [`crate::truetype`] and [`crate::cff`].

use mainsheet_bytes::Reader;

use crate::encoding::Base;
use crate::truetype::{
    Span, VERSION_1, VERSION_TRUE, cmap_lookup, cmap_steps, directory, i16_at, slice, version,
};
use crate::{Error, Fuel, Op, Outline, Point, cff, truetype};

/// The version of a font with PostScript outlines.
const VERSION_POSTSCRIPT: u32 = u32::from_be_bytes(*b"OTTO");
/// Where a symbol font has its characters: 0x20 to 0xFF lie here in the part of Unicode that is for private use.
const SYMBOLS: u32 = 0xF000;
/// Bytes of the `OS/2` table up to and with the typographic descender.
const OS2_LEN: usize = 78;

/// Which characters a map's codes are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Codes {
    Unicode,
    /// Codes of the font's own, at [`SYMBOLS`].
    Symbol,
    MacRoman,
}

#[derive(Debug)]
enum Outlines<D> {
    TrueType(truetype::Font<D>),
    PostScript(Box<cff::Font<D>>),
}

/// A font with a character map.
#[derive(Debug)]
pub struct Face<D> {
    data: D,
    outlines: Outlines<D>,
    units_per_em: f64,
    map: Option<(Codes, Span)>,
    /// The characters of Mac OS Roman in their order, each with its code; empty for a font whose map has others.
    roman: Vec<(u32, u8)>,
    /// What looking a character up costs at most, in steps.
    steps: usize,
    /// `hhea`, `hmtx`, `vhea`, `vmtx`, `OS/2` and `VORG`: empty where the font has none.
    header: Span,
    across: Span,
    vertical_header: Span,
    down: Span,
    os2: Span,
    origins: Span,
}

/// Where a letter that stands on its side is placed (ECMA-388 §12.1.6.1), in parts of the em.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sideways {
    /// The place in the upright letter that goes to the place on the page: the middle of its top.
    pub origin: Point,
    pub advance: f64,
}

/// The two bytes at `at` of `table`.
fn word(data: &[u8], table: Span, at: usize) -> Option<[u8; 2]> {
    let mut r = Reader::new(slice(data, table).ok()?);
    r.seek(at).ok()?;
    r.array::<2>().ok()
}

fn signed(data: &[u8], table: Span, at: usize) -> Option<f64> {
    word(data, table, at).map(|bytes| f64::from(i16::from_be_bytes(bytes)))
}

fn unsigned(data: &[u8], table: Span, at: usize) -> Option<u16> {
    word(data, table, at).map(u16::from_be_bytes)
}

impl<D: AsRef<[u8]> + Clone> Face<D> {
    /// Parses a font, or of a collection the one with this number, counted from 0.
    ///
    /// # Errors
    /// [`Error::Unsupported`], [`Error::Malformed`] or [`Error::Truncated`], as for its outlines.
    pub fn parse(data: D, index: u32) -> Result<Self, Error> {
        let bytes = data.as_ref();
        let (version, rest) = version(bytes, index)?;
        if ![VERSION_1, VERSION_TRUE, VERSION_POSTSCRIPT].contains(&version) {
            return Err(Error::Unsupported);
        }
        let tables = directory(rest)?;
        let table = |tag: &[u8; 4]| {
            let found = tables.iter().find(|(name, _)| name == tag).map(|&(_, span)| span);
            found.filter(|&span| slice(bytes, span).is_ok()).unwrap_or_default()
        };
        // (One with PostScript outlines in a collection is not read: none was seen in a document.)
        let outlines = if version == VERSION_POSTSCRIPT {
            Outlines::PostScript(Box::new(cff::Font::parse(data.clone())?))
        } else {
            Outlines::TrueType(truetype::Font::parse_at(data.clone(), index)?)
        };
        let units_per_em = match &outlines {
            Outlines::TrueType(font) => font.units_per_em(),
            Outlines::PostScript(_) => {
                unsigned(bytes, table(b"head"), 18).filter(|&units| units > 0).unwrap_or(1000)
            }
        };
        let map = best_map(bytes, table(b"cmap"));
        let roman = match map {
            Some((Codes::MacRoman, _)) => roman(),
            Some(_) | None => Vec::new(),
        };
        let steps = map.and_then(|(_, span)| slice(bytes, span).ok()).map_or(0, cmap_steps);
        Ok(Self {
            outlines,
            units_per_em: f64::from(units_per_em),
            map,
            roman,
            steps,
            header: table(b"hhea"),
            across: table(b"hmtx"),
            vertical_header: table(b"vhea"),
            down: table(b"vmtx"),
            os2: table(b"OS/2"),
            origins: table(b"VORG"),
            data,
        })
    }

    /// Units of its outlines to the em.
    #[must_use]
    pub fn units_per_em(&self) -> f64 {
        self.units_per_em
    }

    #[must_use]
    pub fn glyph_count(&self) -> u16 {
        match &self.outlines {
            Outlines::TrueType(font) => font.glyph_count(),
            Outlines::PostScript(font) => font.glyph_count(),
        }
    }

    /// The glyph of a character, by the one map that counts; 0, the glyph for what is missing, if it has none.
    #[must_use]
    pub fn glyph(&self, character: u32) -> u16 {
        self.look_up(character).filter(|&glyph| glyph < self.glyph_count()).unwrap_or(0)
    }

    /// What [`Face::glyph`] costs, in units of about a nanosecond.
    #[must_use]
    pub fn look_up_work(&self) -> usize {
        /// Whatever the map is like: found in halves, twice for a symbol font.
        const LEAST: usize = 100;
        self.steps.saturating_add(LEAST)
    }

    fn look_up(&self, character: u32) -> Option<u16> {
        let (codes, span) = self.map?;
        let table = slice(self.data.as_ref(), span).ok()?;
        let find = |code: u32| cmap_lookup(table, code).filter(|&glyph| glyph != 0);
        match codes {
            Codes::Unicode => find(character),
            // The text may have codes in place of characters (§9.1.7.5).
            Codes::Symbol => find(character).or_else(|| {
                find(
                    SYMBOLS
                        .checked_add(character)
                        .filter(|_| (0x20..=0xFF).contains(&character))?,
                )
            }),
            Codes::MacRoman => {
                let at = self.roman.partition_point(|known| known.0 < character);
                let (_, code) = self.roman.get(at).filter(|known| known.0 == character)?;
                find((*code).into())
            }
        }
    }

    /// How far on the next letter stands, in parts of the em.
    #[must_use]
    pub fn advance(&self, glyph: u16) -> f64 {
        self.measure(self.header, self.across, glyph).map_or(0.0, |(advance, _)| advance)
    }

    /// The advance and the bearing of a glyph, from `hhea` and `hmtx` or their like for lines that go down.
    fn measure(&self, header: Span, metrics: Span, glyph: u16) -> Option<(f64, f64)> {
        let data = self.data.as_ref();
        let long = unsigned(data, header, 34)?;
        // Those from the last with an advance of its own on share it.
        let last = long.checked_sub(1)?;
        let own = usize::from(glyph.min(last)).checked_mul(4)?;
        let advance = f64::from(unsigned(data, metrics, own)?);
        let bearing_at = match glyph.checked_sub(long) {
            None => own.checked_add(2)?,
            Some(rest) => {
                usize::from(long).checked_mul(4)?.checked_add(usize::from(rest).checked_mul(2)?)?
            }
        };
        let bearing = signed(data, metrics, bearing_at).unwrap_or(0.0);
        Some((advance / self.units_per_em, bearing / self.units_per_em))
    }

    /// How a letter that stands on its side is placed: by the font's own measures for that if it has them, or by those of
    /// all its letters together.
    ///
    /// # Errors
    /// [`Error::Exhausted`] when the fuel runs out.
    pub fn sideways(&self, glyph: u16, fuel: &mut Fuel) -> Result<Sideways, Error> {
        let data = self.data.as_ref();
        let em = self.units_per_em;
        let middle = self.advance(glyph) / 2.0;
        let own = self.measure(self.vertical_header, self.down, glyph);
        let top = match self.origin(glyph) {
            Some(top) => Some(top),
            None => match own {
                Some((_, bearing)) => self.top(glyph, fuel)?.map(|top| top + bearing),
                None => None,
            },
        };
        let whole = if self.os2.len >= OS2_LEN {
            signed(data, self.os2, 68).zip(signed(data, self.os2, 70))
        } else {
            signed(data, self.header, 4).zip(signed(data, self.header, 6))
        };
        let (ascender, descender) = whole.unwrap_or((em, 0.0));
        let top = top.unwrap_or(ascender / em);
        let advance = own.map_or(top + descender.abs() / em, |(advance, _)| advance);
        Ok(Sideways { origin: Point::new(middle, top), advance })
    }

    /// The top of a letter in a line that goes down, as fonts with PostScript outlines say it (`VORG`).
    fn origin(&self, glyph: u16) -> Option<f64> {
        let data = self.data.as_ref();
        let usual = signed(data, self.origins, 4)?;
        let count = unsigned(data, self.origins, 6)?;
        // Glyphs that differ, in their order, each with its top.
        let place = |i: u16| usize::from(i).checked_mul(4)?.checked_add(8);
        let (mut low, mut high) = (0u16, count);
        while low < high {
            let middle = low.midpoint(high);
            let at = place(middle)?;
            let found = unsigned(data, self.origins, at)?;
            match found.cmp(&glyph) {
                std::cmp::Ordering::Less => low = middle.checked_add(1)?,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => {
                    return Some(
                        signed(data, self.origins, at.checked_add(2)?)? / self.units_per_em,
                    );
                }
            }
        }
        Some(usual / self.units_per_em)
    }

    /// The highest place of a glyph's outline; `None` for one without.
    fn top(&self, glyph: u16, fuel: &mut Fuel) -> Result<Option<f64>, Error> {
        // As the font states it, before the outline.
        if let Outlines::TrueType(font) = &self.outlines {
            let stated = truetype::Glyphs::data(font, glyph).ok().and_then(|data| {
                let mut r = Reader::new(data);
                r.seek(8).ok()?;
                i16_at(&mut r).ok()
            });
            return Ok(stated.map(|top| f64::from(top) / self.units_per_em));
        }
        let outline = match self.outline(glyph, fuel) {
            Err(Error::Exhausted) => return Err(Error::Exhausted),
            Err(_) => return Ok(None),
            Ok(outline) => outline,
        };
        let highest = outline.ops.iter().filter_map(|op| match op {
            Op::MoveTo(p) | Op::LineTo(p) | Op::QuadTo(_, p) | Op::CurveTo(_, _, p) => Some(p.y),
            Op::Close => None,
        });
        Ok(highest.reduce(f64::max).map(|top| top / self.units_per_em))
    }

    /// The outline of a glyph, in units of the font.
    ///
    /// # Errors
    /// As [`truetype::Font::outline`] and [`cff::Font::outline`].
    pub fn outline(&self, glyph: u16, fuel: &mut Fuel) -> Result<Outline, Error> {
        match &self.outlines {
            Outlines::TrueType(font) => font.outline(glyph, fuel),
            Outlines::PostScript(font) => font.outline(glyph, fuel),
        }
    }
}

/// How much a map counts, by its platform and encoding; the highest is the only one that is used (ECMA-388 §9.1.7.5,
/// table 9-8). Not known are those of East Asian encodings from before Unicode: such a font's letters are found by their
/// numbers alone.
fn rank(platform: u16, encoding: u16) -> Option<(u8, Codes)> {
    match (platform, encoding) {
        (3, 10) => Some((5, Codes::Unicode)),
        (3, 1) => Some((4, Codes::Unicode)),
        (3, 0) => Some((3, Codes::Symbol)),
        // Variation sequences (5) are no map of characters.
        (0, 0..=4 | 6..) => Some((2, Codes::Unicode)),
        (1, 0) => Some((1, Codes::MacRoman)),
        _ => None,
    }
}

/// The characters of Mac OS Roman, in their order; of two codes for one, the first.
fn roman() -> Vec<(u32, u8)> {
    let mut all: Vec<(u32, u8)> = (0..=u8::MAX)
        .filter_map(|code| {
            let name = Base::MacRoman.glyph(code)?;
            Some((crate::encoding::unicode(name)?, code))
        })
        .collect();
    all.sort_unstable();
    all
}

fn best_map(data: &[u8], cmap: Span) -> Option<(Codes, Span)> {
    let mut r = Reader::new(slice(data, cmap).ok()?);
    r.skip(2).ok()?;
    let count = r.u16_be().ok()?;
    let mut best: Option<(u8, Codes, Span)> = None;
    for _ in 0..count {
        let (platform, encoding) = (r.u16_be().ok()?, r.u16_be().ok()?);
        let offset = usize::try_from(r.u32_be().ok()?).ok()?;
        let Some((rank, codes)) = rank(platform, encoding) else { continue };
        let Some(len) = cmap.len.checked_sub(offset) else { continue };
        let Some(offset) = cmap.offset.checked_add(offset) else { continue };
        // Of two that count the same, the first.
        if best.is_none_or(|(known, ..)| rank > known) {
            best = Some((rank, codes, Span { offset, len }));
        }
    }
    best.map(|(_, codes, span)| (codes, span))
}
