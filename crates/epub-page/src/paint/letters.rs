//! Letters on a page: shaped once more, as they were measured, and filled as outlines. Nothing is hinted.

use super::{Onto, Painter, Place};
use crate::flow::Stretch;
use crate::fonts::{FontId, Heights, Used};
use crate::paragraph::{capitals, opens, shaping};
use crate::{FontsId, StyleId};
use mainsheet_css::{Colour, Direction, Em, Style};
use mainsheet_raster::{
    Budget, Exhausted, FillRule, Paint, Path, Point, StrokeStyle, Transform, fill, stroke,
};
use paranoid_font::{Char, Error, Face, Fuel, Glyph, Op};
use paranoid_unicode::{is_ignorable, is_mark};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Units of a budget for a unit of a font's fuel.
const FUEL_COST: u64 = 2;
/// How many outlines are kept. Beyond that all are let go.
const KEPT: usize = 20_000;
/// How far a letter leans that is made to: a quarter of its height, as browsers have it.
const SLANT: f64 = 0.25;
/// How much wider each stem is of a letter that is made bold, in parts of the letters' size.
const BOLDER: f64 = 1.0 / 24.0;

/// The outlines of glyphs, each read once. `None` for one that cannot be.
#[derive(Debug, Default)]
pub struct Outlines(BTreeMap<(FontId, u16), Option<Rc<Path>>>);

/// Where lines at letters go: how far above where the letters stand, and how thick.
#[derive(Debug, Clone, Copy)]
pub(super) struct Rules {
    pub(super) under: f64,
    pub(super) over: f64,
    pub(super) through: f64,
    pub(super) thick: f64,
}

/// Does what takes a font's fuel, and pays for it.
fn fuelled<T>(
    budget: &mut Budget,
    run: impl FnOnce(&mut Fuel) -> Result<T, Error>,
) -> Result<Option<T>, Exhausted> {
    let allowed = budget.remaining() / FUEL_COST;
    let mut fuel = Fuel::new(allowed);
    let done = run(&mut fuel);
    let used = allowed.saturating_sub(fuel.remaining()).saturating_add(1);
    budget.spend(used.saturating_mul(FUEL_COST))?;
    match done {
        Ok(done) => Ok(Some(done)),
        Err(Error::Exhausted | Error::OutOfMemory) => Err(Exhausted),
        Err(Error::Truncated | Error::Malformed | Error::Unsupported | Error::TooDeep) => Ok(None),
    }
}

/// What stands for a letter that no font has: an empty box, as wide as the font would have it, in units of which `em` make the size of the letters.
fn no_letter(advance: f64, em: f64) -> Path {
    /// What is free on each side, how high a capital is, and how thick the line is, of an em; and how wide it is at least.
    const FREE: f64 = 0.06;
    const HIGH: f64 = 0.66;
    const LINE: f64 = 0.04;
    const LEAST: f64 = 0.25;
    let wide = advance.max(LEAST * em) - 2.0 * FREE * em;
    let mut path = Path::new();
    path.rect(FREE * em, 0.0, wide, HIGH * em);
    path.rect((FREE + LINE) * em, LINE * em, wide - 2.0 * LINE * em, (HIGH - 2.0 * LINE) * em);
    path
}

impl Outlines {
    fn get(
        &mut self,
        font: FontId,
        face: &Face<'_>,
        glyph: u16,
        budget: &mut Budget,
    ) -> Result<Option<Rc<Path>>, Exhausted> {
        if let Some(known) = self.0.get(&(font, glyph)) {
            return Ok(known.clone());
        }
        let found = fuelled(budget, |fuel| face.outline(glyph, fuel))?.map(|outline| {
            let point = |p: paranoid_font::Point| Point::new(p.x, p.y);
            let mut path = Path::new();
            for op in outline.ops {
                match op {
                    Op::MoveTo(p) => path.move_to(point(p)),
                    Op::LineTo(p) => path.line_to(point(p)),
                    Op::QuadTo(control, p) => {
                        // The same curve with two control points: each two thirds of the way.
                        let (from, control, to) =
                            (path.current().unwrap_or_default(), point(control), point(p));
                        let near = |end: Point| end + (control - end) * (2.0 / 3.0);
                        path.curve_to(near(from), near(to), to);
                    }
                    Op::CurveTo(a, b, p) => path.curve_to(point(a), point(b), point(p)),
                    Op::Close => path.close(),
                }
            }
            Rc::new(path)
        });
        if self.0.len() >= KEPT {
            self.0.clear();
        }
        self.0.insert((font, glyph), found.clone());
        Ok(found)
    }
}

/// A mark that is drawn: the same sign is of another size in each font.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Shape {
    Disc,
    Circle,
    Square,
}

impl Shape {
    fn of(text: &str) -> Option<Self> {
        match text {
            "\u{2022}" => Some(Self::Disc),
            "\u{25E6}" => Some(Self::Circle),
            "\u{25AA}" => Some(Self::Square),
            _ => None,
        }
    }

    /// Beside `x`, where the text begins, and above `y`, where letters as high as `ascent` stand. The measures are those of browsers.
    fn path(self, ascent: f64, direction: Direction, (x, y): (f64, f64)) -> Path {
        /// How far from the text a mark ends, in pixels.
        const GAP: f64 = 8.0;
        /// The controls of a curve that is a quarter of a circle, in parts of its radius.
        const ROUND: f64 = 0.552_285;
        let size = f64::midpoint(ascent * 2.0 / 3.0, 1.0).max(1.0);
        let left = if direction == Direction::Rtl { x + GAP } else { x - GAP - size };
        // (As far from the top of the letters as half of a third of their height three times.)
        let top = y - ascent / 2.0;
        let mut path = Path::new();
        if self == Self::Square {
            path.rect(left, top, size, size);
            return path;
        }
        let middle = Point::new(left + size / 2.0, top + size / 2.0);
        // `turn` is which way around: a hole goes the other way.
        let mut ring = |radius: f64, turn: f64| {
            let at =
                |x: f64, y: f64| Point::new(middle.x + x * radius, middle.y + y * radius * turn);
            path.move_to(at(1.0, 0.0));
            path.curve_to(at(1.0, ROUND), at(ROUND, 1.0), at(0.0, 1.0));
            path.curve_to(at(-ROUND, 1.0), at(-1.0, ROUND), at(-1.0, 0.0));
            path.curve_to(at(-1.0, -ROUND), at(-ROUND, -1.0), at(0.0, -1.0));
            path.curve_to(at(ROUND, -1.0), at(1.0, -ROUND), at(1.0, 0.0));
            path.close();
        };
        ring(size / 2.0, 1.0);
        if self == Self::Circle {
            // A line of one pixel.
            ring((size / 2.0 - 1.0).max(0.0), -1.0);
        }
        path
    }
}

/// Glyphs, and how much wider each letter was made: see [`Painter::shaped`].
pub(crate) type Shaped = (Vec<Glyph>, Vec<Option<f64>>);

/// How letters are painted.
#[derive(Debug, Clone, Copy)]
struct Hand {
    font: Used,
    size: Em,
    colour: Colour,
}

impl Painter<'_> {
    /// The glyphs of letters of one font from left to right, each with the number of its letter; and how much wider each letter was made than
    /// its glyphs, `None` for one that is not shown.
    pub(crate) fn shaped(
        &self,
        stretch: &Stretch,
        text: &str,
        style: &Style,
        budget: &mut Budget,
    ) -> Result<Option<Shaped>, Exhausted> {
        let (mut chars, mut wider) = (Vec::new(), Vec::new());
        budget.spend_usize(text.len())?;
        let mut letters = text.chars().enumerate().peekable();
        while let Some((at, c)) = letters.next() {
            if stretch.is_small {
                chars.extend(capitals(c).map(|c| Char { c, cluster: at, apart: false }));
            } else {
                chars.push(Char { c, cluster: at, apart: false });
            }
            // What was added to its width when it was measured.
            let between = if is_mark(c) { 0.0 } else { style.letter_spacing.pixels() };
            let is_space = matches!(c, ' ' | '\u{A0}');
            let word = if is_space { style.word_spacing.pixels() } else { 0.0 };
            let opens = opens(c, letters.peek().map(|(_, next)| *next));
            let filled = if opens { stretch.wider.pixels() } else { 0.0 };
            let is_hidden = is_ignorable(c) || c.is_control();
            wider.push((!is_hidden).then_some(between + word + filled));
        }
        let Some(face) = self.letters.fonts.face(stretch.font.font) else { return Ok(None) };
        let is_apart = style.letter_spacing != Em::default();
        let how = shaping(stretch.script, stretch.level, !is_apart);
        let glyphs = fuelled(budget, |fuel| face.shape(&chars, how, fuel))?;
        Ok(glyphs.map(|glyphs| (glyphs, wider)))
    }

    /// Letters of one font, from left to right, the first at `x`.
    pub(super) fn stretch(
        &mut self,
        stretch: &Stretch,
        text: &str,
        style: &Style,
        (x, y): (f64, f64),
        place: Place,
        onto: &mut Onto<'_>,
    ) -> Result<(), Exhausted> {
        let Some((glyphs, wider)) = self.shaped(stretch, text, style, onto.budget)? else {
            return Ok(());
        };
        let hand = Hand { font: stretch.font, size: stretch.size, colour: style.color };
        // (Spaces of a width that the font does not know are spaces all the same.)
        let is_blank = |c: char| c.is_whitespace() || c.is_control();
        let blanks: Vec<bool> = text.chars().map(is_blank).collect();
        let end = self.glyphs(&glyphs, (&wider, &blanks), hand, (x, y), place, onto)?;
        if stretch.has_hyphen && stretch.level.is_multiple_of(2) {
            let Some(face) = self.letters.fonts.face(stretch.font.font) else { return Ok(()) };
            let id = ['\u{2010}', '-'].into_iter().find_map(|c| face.glyph(c));
            let one = |id| Glyph { id, cluster: 0, advance: 0, offset: (0, 0), mark: false };
            let hyphen: Vec<Glyph> = id.map(one).into_iter().collect();
            self.glyphs(&hyphen, (&[], &[]), hand, (end, y), place, onto)?;
        }
        Ok(())
    }

    /// Fills glyphs, each where the one before it leaves off. Where the last one does. Of each letter: what is added behind it, and whether it is a
    /// space.
    fn glyphs(
        &mut self,
        glyphs: &[Glyph],
        (wider, blanks): (&[Option<f64>], &[bool]),
        hand: Hand,
        (mut x, y): (f64, f64),
        place: Place,
        onto: &mut Onto<'_>,
    ) -> Result<f64, Exhausted> {
        let Some(face) = self.letters.fonts.face(hand.font.font) else { return Ok(x) };
        let em = f64::from(face.units_per_em().max(1));
        let unit = hand.size.pixels() / em;
        let lean = if hand.font.is_slanted { SLANT } else { 0.0 };
        let paint = Paint {
            colour: super::shade(hand.colour, onto.is_dark),
            ink: super::ink(hand.colour),
            clip: &onto.clip,
        };
        for (at, glyph) in glyphs.iter().enumerate() {
            let own = wider.get(glyph.cluster).copied().unwrap_or(Some(0.0));
            let Some(more) = own else { continue };
            let (right, up) = (f64::from(glyph.offset.0) * unit, f64::from(glyph.offset.1) * unit);
            let at_glyph = Transform::new(unit, 0.0, unit * lean, -unit, x + right, y - up);
            let ctm = at_glyph.then(&place.to_device);
            // (Number 0 is what a font shows for what it has not: nothing at all, in many.)
            if glyph.id == 0 {
                if blanks.get(glyph.cluster) == Some(&true) {
                    x += f64::from(glyph.advance) * unit + more;
                    continue;
                }
                self.lacks_letters = true;
                let path = no_letter(f64::from(glyph.advance), em);
                fill(onto.pixmap, &path, &ctm, FillRule::EvenOdd, &paint, onto.budget)?;
            } else if let Some(path) =
                self.outlines.get(hand.font.font, face, glyph.id, onto.budget)?
                && !path.is_empty()
            {
                fill(onto.pixmap, &path, &ctm, FillRule::NonZero, &paint, onto.budget)?;
                if hand.font.is_thickened {
                    let style = StrokeStyle { width: em * BOLDER, ..StrokeStyle::default() };
                    stroke(onto.pixmap, &path, &ctm, &style, &paint, onto.budget)?;
                }
            }
            x += f64::from(glyph.advance) * unit;
            // (What goes between letters comes once for each of them, behind the last of its glyphs.)
            let next = glyphs.get(at.saturating_add(1));
            if next.is_none_or(|next| next.cluster != glyph.cluster) {
                x += more;
            }
        }
        Ok(x)
    }

    /// An item's mark, which ends a little before `x`, or begins a little behind it if the text goes from right to left.
    pub(super) fn marked(
        &mut self,
        text: &str,
        id: StyleId,
        (x, y): (f64, f64),
        place: Place,
        onto: &mut Onto<'_>,
    ) -> Result<(), Exhausted> {
        let style = self.styled.style_of(id);
        if let Some(shape) = Shape::of(text) {
            let ascent = self.heights(id, onto.budget)?.above.pixels();
            return onto.fill(&shape.path(ascent, style.direction, (x, y)), place, style.color);
        }
        let list = self.list(id, onto.budget)?;
        let first = text.chars().next().and_then(|c| self.letters.fonts.font_of(list, c));
        let Some((font, face)) =
            first.and_then(|used| Some((used, self.letters.fonts.face(used.font)?)))
        else {
            return Ok(());
        };
        let chars: Vec<Char> =
            text.chars().enumerate().map(|(at, c)| Char { c, cluster: at, apart: false }).collect();
        let how = shaping(*b"latn", 0, true);
        let Some(glyphs) = fuelled(onto.budget, |fuel| face.shape(&chars, how, fuel))? else {
            return Ok(());
        };
        let unit = style.font_size.pixels() / f64::from(face.units_per_em().max(1));
        let wide: f64 = glyphs.iter().map(|glyph| f64::from(glyph.advance) * unit).sum();
        let space = face.glyph(' ').map_or(0.0, |space| f64::from(face.advance(space)) * unit);
        let x = if style.direction == Direction::Rtl { x + space } else { x - space - wide };
        let hand = Hand { font, size: style.font_size, colour: style.color };
        self.glyphs(&glyphs, (&[], &[]), hand, (x, y), place, onto).map(|_end| ())
    }

    /// The first font of a style.
    fn first(&mut self, id: StyleId, budget: &mut Budget) -> Result<Option<Used>, Exhausted> {
        let list: FontsId = self.list(id, budget)?;
        Ok(self.letters.fonts.first(list))
    }

    /// How high the letters of a style are.
    pub(super) fn heights(
        &mut self,
        id: StyleId,
        budget: &mut Budget,
    ) -> Result<Heights, Exhausted> {
        let size = self.styled.style_of(id).font_size;
        let first = self.first(id, budget)?;
        Ok(first.map_or_else(Heights::default, |used| self.letters.fonts.heights(used.font, size)))
    }

    /// Where lines at the letters of a style go, as its font has them.
    pub(super) fn rules(
        &mut self,
        id: StyleId,
        budget: &mut Budget,
    ) -> Result<Option<Rules>, Exhausted> {
        let size = self.styled.style_of(id).font_size.pixels();
        let first = self.first(id, budget)?;
        let Some(face) = first.and_then(|used| self.letters.fonts.face(used.font)) else {
            return Ok(None);
        };
        let unit = size / f64::from(face.units_per_em().max(1));
        let metrics = face.metrics();
        let at = |units: i16| f64::from(units) * unit;
        Ok(Some(Rules {
            under: at(metrics.underline),
            over: at(metrics.ascent),
            through: at(metrics.strikeout),
            // (None is thinner than a hair, nor thicker than a stem can be.)
            thick: at(metrics.underline_thickness).clamp(size / 100.0, size / 8.0),
        }))
    }
}
