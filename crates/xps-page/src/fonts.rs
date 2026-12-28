//! The fonts of a document, unscrambled, and the outlines of their glyphs: kept from page to page, up to a bound.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::Error;
use crate::shapes::moved;
use mainsheet_font::opentype::{Face, Sideways};
use mainsheet_font::{Fuel, Op, Point as FontPoint};
use mainsheet_raster::{Budget, Path, Point, Transform};
use mainsheet_xps_syntax::{
    Attribute, Error as SyntaxError, Kind, MAX_PART, Meter, NodeId, Package, PartId, Tree,
};

/// The most bytes of fonts and of their outlines that are kept; the largest document of the corpus has 13 MB of fonts on
/// one page. Beyond it all are let go, and read again when they are needed.
const KEPT: usize = 96 << 20;
/// Bytes a segment of an outline takes, about.
const SEGMENT_BYTES: usize = 56;
/// Bytes at the front of a scrambled font that are mixed with its name (ECMA-388 §9.1.7.3).
const SCRAMBLED: usize = 32;
/// Digits of the number in such a name, and bytes of it.
const DIGITS: usize = 32;
const KEY: usize = 16;

/// A font, and the outlines that were asked of it.
#[derive(Debug)]
pub(crate) struct Font {
    face: Face<Rc<[u8]>>,
    /// In parts of the em, y upwards. `None` for a glyph that is broken, or that the font has not.
    outlines: BTreeMap<u16, Option<Rc<Path>>>,
    /// Bytes the outlines took since that was asked last.
    taken: usize,
}

#[derive(Debug, Default)]
pub(crate) struct Fonts {
    /// By part, and number in a collection. `None` for one that cannot be used.
    known: BTreeMap<(PartId, u32), Option<Font>>,
    bytes: usize,
}

/// The key in the name of a scrambled font: the last part of its name begins with a number of 32 digits, with hyphens
/// or without, whose bytes count from the last.
fn key(name: &str) -> Option<[u8; KEY]> {
    let file = name.rsplit('/').next()?;
    let number = file.split_once('.').map_or(file, |(number, _)| number);
    let mut digits = [0u8; DIGITS];
    let mut count = 0usize;
    for digit in number.chars().filter(|c| *c != '-') {
        *digits.get_mut(count)? = u8::try_from(digit.to_digit(16)?).ok()?;
        count = count.saturating_add(1);
    }
    let mut key = [0; KEY];
    for (byte, pair) in key.iter_mut().rev().zip(digits.as_chunks::<2>().0) {
        let [high, low] = *pair;
        *byte = high.wrapping_shl(4) | low;
    }
    (count == DIGITS).then_some(key)
}

impl Fonts {
    /// The font in `part`, read if it is not known; `None` if there is none that can be used, or it is not of the type
    /// that the package says.
    pub(crate) fn get(
        &mut self,
        package: &Package<'_>,
        (part, number): (PartId, u32),
        budget: &mut Budget,
    ) -> Result<Option<&mut Font>, Error> {
        if self.bytes > KEPT {
            self.known.clear();
            self.bytes = 0;
        }
        if !self.known.contains_key(&(part, number)) {
            let font = read(package, part, number, budget)?;
            self.bytes = self.bytes.saturating_add(font.as_ref().map_or(0, |(_, bytes)| *bytes));
            self.known.insert((part, number), font.map(|(font, _)| font));
        }
        Ok(self.known.get_mut(&(part, number)).and_then(Option::as_mut))
    }

    /// The font that a run of letters names; `None` if there is none that can be used.
    pub(crate) fn of(
        &mut self,
        package: &Package<'_>,
        tree: &Tree,
        run: NodeId,
        budget: &mut Budget,
    ) -> Result<Option<&mut Font>, Error> {
        let uri = tree.attribute(run, Attribute::FontUri).unwrap_or_default();
        // Of a collection, the font by its number (§9.1.7.2).
        let number = uri.split_once('#').map_or(Some(0), |(_, number)| number.parse().ok());
        let part = match tree.part(run) {
            Some(from) => package.follow(from, uri)?,
            None => None,
        };
        match part.zip(number) {
            Some(which) => self.get(package, which, budget),
            None => Ok(None),
        }
    }

    /// Counts what a font took more.
    pub(crate) fn grew(&mut self, bytes: usize) {
        self.bytes = self.bytes.saturating_add(bytes);
    }
}

fn read(
    package: &Package<'_>,
    part: PartId,
    number: u32,
    budget: &mut Budget,
) -> Result<Option<(Font, usize)>, Error> {
    let kind = package.kind(part);
    if !matches!(kind, Kind::Font | Kind::ScrambledFont) {
        return Ok(None);
    }
    let mut meter = Meter::new(budget.remaining());
    let data = package.read(part, MAX_PART, &mut meter);
    budget.spend(meter.used())?;
    let mut data = match data {
        Ok(data) => data,
        // A checksum that is wrong is a fault of the page (docs/plan-xps.md §5).
        Err(e @ (SyntaxError::Zip(_) | SyntaxError::WorkLimit | SyntaxError::OutOfMemory)) => {
            return Err(e.into());
        }
        Err(_) => return Ok(None),
    };
    if kind == Kind::ScrambledFont {
        let Some(key) = key(package.name(part)) else { return Ok(None) };
        for (byte, mixed) in data.iter_mut().take(SCRAMBLED).zip(key.iter().cycle()) {
            *byte ^= mixed;
        }
    }
    let bytes = data.len();
    let face = Face::parse(Rc::<[u8]>::from(data), number).ok();
    Ok(face.map(|face| (Font { face, outlines: BTreeMap::new(), taken: 0 }, bytes)))
}

/// Does `work` with fuel from the budget.
fn fuelled<T>(budget: &mut Budget, work: impl FnOnce(&mut Fuel) -> T) -> Result<T, Error> {
    let mut fuel = Fuel::new(budget.remaining());
    let result = work(&mut fuel);
    budget.spend(budget.remaining().saturating_sub(fuel.remaining()))?;
    Ok(result)
}

impl Font {
    pub(crate) fn glyph(&self, character: u32, budget: &mut Budget) -> Result<u16, Error> {
        budget.spend_usize(self.face.look_up_work())?;
        Ok(self.face.glyph(character))
    }

    /// The bytes its outlines took since this was asked last: for [`Fonts::grew`].
    pub(crate) fn taken(&mut self) -> usize {
        std::mem::take(&mut self.taken)
    }

    /// In parts of the em.
    pub(crate) fn advance(&self, glyph: u16) -> f64 {
        self.face.advance(glyph)
    }

    pub(crate) fn sideways(&self, glyph: u16, budget: &mut Budget) -> Result<Sideways, Error> {
        fuelled(budget, |fuel| self.face.sideways(glyph, fuel))?.map_err(|_e| Error::Exhausted)
    }

    /// The outline of a glyph, in parts of the em; `None` for one that is broken or not there.
    pub(crate) fn outline(
        &mut self,
        glyph: u16,
        budget: &mut Budget,
    ) -> Result<Option<Rc<Path>>, Error> {
        if let Some(known) = self.outlines.get(&glyph) {
            return Ok(known.clone());
        }
        // (Between two runs the kept ones are counted; within one they have this bound.)
        if self.taken > KEPT {
            return Err(Error::Syntax(SyntaxError::Limit("the outlines of a run of letters")));
        }
        let outline = match fuelled(budget, |fuel| self.face.outline(glyph, fuel))? {
            Ok(outline) => outline,
            Err(mainsheet_font::Error::Exhausted) => return Err(Error::Exhausted),
            Err(_) => {
                self.outlines.insert(glyph, None);
                return Ok(None);
            }
        };
        let point = |p: FontPoint| Point::new(p.x, p.y);
        let mut path = Path::new();
        for op in outline.ops {
            match op {
                Op::MoveTo(p) => path.move_to(point(p)),
                Op::LineTo(p) => path.line_to(point(p)),
                Op::QuadTo(control, p) => {
                    let (from, control, to) =
                        (path.current().unwrap_or_default(), point(control), point(p));
                    let part = |end: Point| end + (control - end) * (2.0 / 3.0);
                    path.curve_to(part(from), part(to), to);
                }
                Op::CurveTo(a, b, p) => path.curve_to(point(a), point(b), point(p)),
                Op::Close => path.close(),
            }
        }
        let scale = 1.0 / self.face.units_per_em();
        let path = Rc::new(moved(&path, &Transform::new(scale, 0.0, 0.0, scale, 0.0, 0.0)));
        let bytes = path.len().saturating_mul(SEGMENT_BYTES);
        self.taken = self.taken.saturating_add(bytes);
        self.outlines.insert(glyph, Some(Rc::clone(&path)));
        Ok(Some(path))
    }
}
