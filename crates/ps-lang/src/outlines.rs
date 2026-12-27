//! What draws a glyph: the programs of the kinds of font that a program can define (PostScript Language Reference, §5), as
//! they lie in its own dictionaries and strings.

use std::borrow::Cow;

use mainsheet_font::encoding::unicode;
use mainsheet_font::type1::{self, Charstrings};
use mainsheet_font::{Fuel, Op, Outline, cff, truetype};
use mainsheet_ps_page::{Drawing, Glyph};
use mainsheet_raster::{Path, Point, Transform};

use crate::error::Error;
use crate::memory::Memory;
use crate::object::{DictId, Object, Part};

/// A glyph as its font's program draws it, in the font's own space.
#[derive(Debug)]
pub(crate) struct Drawn {
    outline: Outline,
    /// Where it says that it begins: its left side bearing.
    bearing: Point,
    /// How far the next one is from it.
    pub(crate) advance: Point,
}

/// What a font's `Metrics` says of a glyph, against what its program says (§5.9.2).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Metrics {
    pub(crate) bearing: Option<Point>,
    pub(crate) advance: Point,
}

impl Drawn {
    /// The same with what `metrics` says instead.
    pub(crate) fn with(mut self, metrics: Option<Metrics>) -> Self {
        let Some(metrics) = metrics else { return self };
        self.advance = metrics.advance;
        if let Some(bearing) = metrics.bearing {
            let by = bearing - self.bearing;
            self.bearing = bearing;
            self.outline = mapped(&self.outline, |p| Point::new(p.x + by.x, p.y + by.y));
        }
        self
    }

    /// The same through `matrix`: into the space of the font that this one is a part of.
    pub(crate) fn under(self, matrix: &Transform) -> Self {
        let level = Transform { e: 0.0, f: 0.0, ..*matrix };
        Self {
            outline: mapped(&self.outline, |p| matrix.apply(Point::new(p.x, p.y))),
            bearing: matrix.apply(self.bearing),
            advance: level.apply(self.advance),
        }
    }

    /// As it is kept: in `units`, and standing for `text`.
    pub(crate) fn glyph(&self, units: &Transform, text: Option<char>) -> Glyph {
        let to = |p: mainsheet_font::Point| units.apply(Point::new(p.x, p.y));
        let mut path = Path::new();
        let mut at = Point::default();
        for op in &self.outline.ops {
            match *op {
                Op::MoveTo(p) => {
                    at = to(p);
                    path.move_to(at);
                }
                Op::LineTo(p) => {
                    at = to(p);
                    path.line_to(at);
                }
                Op::QuadTo(c, p) => {
                    // The same curve in the third degree: its handles go two thirds of the way.
                    let (c, end) = (to(c), to(p));
                    let handle = |from: Point| from + (c - from) * (2.0 / 3.0);
                    path.curve_to(handle(at), handle(end), end);
                    at = end;
                }
                Op::CurveTo(a, b, c) => {
                    at = to(c);
                    path.curve_to(to(a), to(b), at);
                }
                Op::Close => path.close(),
            }
        }
        Glyph { drawing: Drawing::Outline(path), advance: along(units, self.advance), text }
    }
}

fn mapped(outline: &Outline, to: impl Fn(mainsheet_font::Point) -> Point) -> Outline {
    let to = |p| {
        let p = to(p);
        mainsheet_font::Point::new(p.x, p.y)
    };
    let one = |op: &Op| match *op {
        Op::MoveTo(p) => Op::MoveTo(to(p)),
        Op::LineTo(p) => Op::LineTo(to(p)),
        Op::QuadTo(c, p) => Op::QuadTo(to(c), to(p)),
        Op::CurveTo(a, b, c) => Op::CurveTo(to(a), to(b), to(c)),
        Op::Close => Op::Close,
    };
    Outline { ops: outline.ops.iter().map(one).collect() }
}

/// How far `advance`, in the font's own space, goes along the line in units as they are kept.
pub(crate) fn along(units: &Transform, advance: Point) -> f64 {
    let level = Transform { e: 0.0, f: 0.0, ..*units };
    level.apply(advance).x
}

/// The character that a glyph stands for: by its name, or, if that says nothing, by its code.
pub(crate) fn character(name: &[u8], code: u8) -> Option<char> {
    let named = std::str::from_utf8(name).ok().and_then(unicode).and_then(char::from_u32);
    named.or_else(|| Some(char::from(code)).filter(char::is_ascii_graphic))
}

/// Why a font's program cannot be run. That it took too much work is said by the work itself.
fn why(_: mainsheet_font::Error) -> Error {
    Error::InvalidFont
}

/// A Type 1 font as a program has built it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Built<'m> {
    pub(crate) memory: &'m Memory,
    pub(crate) charstrings: DictId,
    pub(crate) subroutines: Option<Part>,
    /// Bytes that say nothing at the beginning of a charstring; `None` if they are not encrypted.
    pub(crate) skip: Option<usize>,
}

impl Built<'_> {
    fn program(&self, object: Object) -> Option<Cow<'_, [u8]>> {
        let Object::String { part, .. } = object else { return None };
        Some(type1::charstring(self.memory.bytes(part), self.skip))
    }

    /// Runs `program`, one of its glyphs.
    pub(crate) fn drawn(&self, program: Object, fuel: &mut Fuel) -> Result<Drawn, Error> {
        let Object::String { part, .. } = program else { return Err(Error::InvalidFont) };
        fuel.spend(part.len().into()).map_err(why)?;
        of_charstring(self, &self.program(program).ok_or(Error::InvalidFont)?, fuel)
    }
}

/// What `program` draws, a charstring of `font` as it is without its encryption.
pub(crate) fn of_charstring(
    font: &impl Charstrings,
    program: &[u8],
    fuel: &mut Fuel,
) -> Result<Drawn, Error> {
    let drawn = type1::draw(font, program, &[], fuel).map_err(why)?;
    let point = |p: mainsheet_font::Point| Point::new(p.x, p.y);
    let (bearing, advance) = (point(drawn.bearing), point(drawn.advance));
    Ok(Drawn { outline: drawn.outline, bearing, advance })
}

impl Charstrings for Built<'_> {
    fn subroutine(&self, index: usize) -> Option<Cow<'_, [u8]>> {
        self.program(self.memory.item(self.subroutines?, u32::try_from(index).ok()?)?)
    }

    fn named(&self, name: &[u8]) -> Option<Cow<'_, [u8]>> {
        let name = self.memory.known(name)?;
        self.program(self.memory.peek(self.charstrings, Object::name(name))?)
    }
}

/// Glyph `number` of `face`.
pub(crate) fn of_cff<D: AsRef<[u8]>>(
    face: &cff::Font<D>,
    number: u16,
    fuel: &mut Fuel,
) -> Result<Drawn, Error> {
    let outline = face.outline(number, fuel).map_err(why)?;
    let advance = Point::new(face.advance(number, fuel).map_err(why)?, 0.0);
    // It does not say where it begins: that is where its outline does.
    let least = outline.ops.iter().filter_map(least).fold(f64::INFINITY, f64::min);
    let bearing = Point::new(if least.is_finite() { least } else { 0.0 }, 0.0);
    Ok(Drawn { outline, bearing, advance })
}

/// How far left `op` goes.
fn least(op: &Op) -> Option<f64> {
    match *op {
        Op::MoveTo(p) | Op::LineTo(p) => Some(p.x),
        Op::QuadTo(a, b) => Some(a.x.min(b.x)),
        Op::CurveTo(a, b, c) => Some(a.x.min(b.x).min(c.x)),
        Op::Close => None,
    }
}

/// A TrueType font as a program has built it (§5.8).
#[derive(Debug, Clone, Copy)]
pub(crate) struct TrueType<'m, D> {
    pub(crate) memory: &'m Memory,
    pub(crate) font: &'m truetype::Font<D>,
    /// Its `GlyphDirectory`: a dictionary or an array of strings, if its glyphs are there.
    pub(crate) directory: Option<Object>,
    /// `MetricsCount`: numbers of two bytes at the beginning of each string there, of which the last two are the advance
    /// and the side bearing of text that runs along a line.
    pub(crate) metrics: usize,
}

impl<D: AsRef<[u8]>> TrueType<'_, D> {
    /// What the directory has for glyph `gid`: the numbers, and the glyph.
    fn entry(&self, gid: u16) -> Option<(&[u8], &[u8])> {
        #[expect(clippy::wildcard_enum_match_arm, reason = "two of the kinds hold others")]
        let found = match self.directory? {
            Object::Dict { id, .. } => self.memory.peek(id, Object::Int(gid.into())),
            Object::Array { part, .. } => self.memory.item(part, gid.into()),
            _ => None,
        };
        let Some(Object::String { part, .. }) = found else { return None };
        self.memory.bytes(part).split_at_checked(self.metrics.checked_mul(2)?)
    }

    /// The advance and the side bearing there.
    fn stated(&self, gid: u16) -> Option<[u8; 4]> {
        self.entry(gid)?.0.last_chunk::<4>().copied()
    }

    /// Glyph `gid`.
    pub(crate) fn drawn(&self, gid: u16, fuel: &mut Fuel) -> Result<Drawn, Error> {
        let outline = truetype::outline(self, gid, fuel).map_err(why)?;
        let em = f64::from(self.font.units_per_em());
        let advance = match self.stated(gid) {
            Some([a, b, ..]) => u16::from_be_bytes([a, b]),
            None => self.font.advance(gid).unwrap_or(0),
        };
        let bearing = truetype::Glyphs::bearing(self, gid).unwrap_or(0);
        Ok(Drawn {
            outline: mapped(&outline, |p| Point::new(p.x / em, p.y / em)),
            bearing: Point::new(f64::from(bearing) / em, 0.0),
            advance: Point::new(f64::from(advance) / em, 0.0),
        })
    }
}

impl<D: AsRef<[u8]>> truetype::Glyphs for TrueType<'_, D> {
    fn data(&self, gid: u16) -> Result<&[u8], mainsheet_font::Error> {
        match self.directory {
            // One that is not there yet, or never will be, is as good as blank.
            Some(_) => Ok(self.entry(gid).map_or(&[], |(_, glyph)| glyph)),
            None => self.font.data(gid),
        }
    }

    fn bearing(&self, gid: u16) -> Option<i16> {
        match self.stated(gid) {
            Some([.., a, b]) => Some(i16::from_be_bytes([a, b])),
            None => self.font.bearing(gid),
        }
    }
}
