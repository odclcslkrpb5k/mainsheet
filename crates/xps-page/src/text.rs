//! Runs of letters (ECMA-388 §12.1): which glyphs, and where each stands.

use std::rc::Rc;

use crate::Error;
use crate::fonts::Font;
use mainsheet_raster::{Budget, Path, Point, Segment, Transform};
use mainsheet_xps_syntax::values::{self, Glyph, MAX_GLYPHS};
use mainsheet_xps_syntax::{Attribute, Error as SyntaxError, NodeId, Tree};

/// Units of work for a letter, and for each segment of its outline: found, moved, and put with the others.
const GLYPH_WORK: usize = 60;
const SEGMENT_WORK: usize = 12;
/// The most segments of a run. Some 5,000 letters of an ordinary font have a quarter of it.
const MAX_SEGMENTS: usize = 1_000_000;

/// How far on each side the strokes of a letter are widened to make it bold, and how much further on the next one
/// stands, in parts of the em (§12.1.5).
pub(crate) const BOLDER: f64 = 0.01;
const BOLD_ADVANCE: f64 = 0.02;
/// By how much slanted letters lean (§12.1.5).
const SLANT_DEGREES: f64 = 20.0;
/// How wide the box of a letter without a font is where nothing says it, in parts of the em; and how high every box.
const BOX_ADVANCE: f64 = 0.5;
const BOX_HEIGHT: f64 = 0.7;
/// The room around it on either side, and the width of its line.
const BOX_ROOM: f64 = 0.05;
const BOX_LINE: f64 = 0.04;

/// What a `Glyphs` element says of its run.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is an attribute of the format, and any may go with any"
)]
pub(crate) struct Run<'t> {
    text: &'t str,
    indices: &'t str,
    /// The font's size.
    size: f64,
    origin: (f64, f64),
    is_sideways: bool,
    /// Written from the right: letters go to the left from where the run begins.
    is_leftwards: bool,
    pub(crate) is_bold: bool,
    is_slanted: bool,
}

/// What a run comes to.
pub(crate) struct Letters {
    pub(crate) shape: Path,
    /// Every glyph was in the font: where one was not, there is a box.
    pub(crate) is_whole: bool,
}

/// One glyph of a run, and what is said of it.
struct Placed<'t> {
    glyph: u16,
    said: Glyph,
    /// What of the text it shows; nothing for the further glyphs of a cluster.
    says: &'t str,
}

/// Where the letters of a run stand that are shown together, in the element's own units.
pub(crate) struct Stand {
    /// Where they begin on their line, on the left, and how far they go along it.
    pub(crate) at: Point,
    pub(crate) wide: f64,
    /// How far they reach below and above that line.
    pub(crate) reach: (f64, f64),
}

impl<'t> Run<'t> {
    pub(crate) fn of(tree: &'t Tree, node: NodeId) -> Self {
        let get = |attribute| tree.attribute(node, attribute).unwrap_or_default();
        let number = |attribute| values::number(get(attribute)).unwrap_or(0.0);
        let simulated = get(Attribute::StyleSimulations).trim();
        let level = get(Attribute::BidiLevel).trim();
        Self {
            text: values::unicode(get(Attribute::UnicodeString)).unwrap_or_default(),
            indices: get(Attribute::Indices),
            size: number(Attribute::FontRenderingEmSize),
            origin: (number(Attribute::OriginX), number(Attribute::OriginY)),
            is_sideways: get(Attribute::IsSideways).trim() == "true",
            is_leftwards: level.ends_with(['1', '3', '5', '7', '9']),
            is_bold: matches!(simulated, "BoldSimulation" | "BoldItalicSimulation"),
            is_slanted: matches!(simulated, "ItalicSimulation" | "BoldItalicSimulation"),
        }
    }

    /// The font's size, in the run's own units.
    pub(crate) fn size(&self) -> f64 {
        self.size
    }

    /// Whether the run says no glyph at all, which is an error (§12.1.4, M5.2).
    pub(crate) fn says_nothing(&self) -> bool {
        self.text.is_empty() && self.indices.trim().is_empty()
    }

    /// The glyphs in their order (§12.1.3): those that `Indices` names, and for what it leaves open those of the text's
    /// characters, by `find`.
    ///
    /// # Errors
    /// If the two contradict each other: a cluster has more glyphs than there are, or begins within another.
    fn glyphs(
        &self,
        mut find: impl FnMut(char, &mut Budget) -> Result<u16, Error>,
        budget: &mut Budget,
    ) -> Result<Vec<Placed<'t>>, Error> {
        let refused = |what| Error::Syntax(SyntaxError::Refused(what));
        budget.spend_usize(self.text.len().saturating_add(self.indices.len()))?;
        let mut out: Vec<Placed<'t>> = Vec::new();
        let mut text = self.text.chars();
        // Glyphs that still belong to the cluster begun last.
        let mut inside = 0u32;
        let none = Glyph { cluster: None, index: None, advance: None, offset: (0.0, 0.0) };
        let mut place = |said: Glyph, text: &mut std::str::Chars<'t>| {
            if out.len() >= MAX_GLYPHS {
                return Err(Error::Syntax(SyntaxError::Limit("the letters of a run")));
            }
            let before = text.as_str();
            let character = if inside > 0 {
                if said.cluster.is_some() {
                    return Err(refused("a cluster of letters within another"));
                }
                None
            } else if let Some((units, glyphs)) = said.cluster {
                inside = glyphs;
                take(text, units)
            } else {
                text.next()
            };
            inside = inside.saturating_sub(1);
            let glyph = match (said.index, character) {
                (Some(glyph), _) => glyph,
                (None, Some(character)) => find(character, budget)?,
                (None, None) => 0,
            };
            let taken = before.len().saturating_sub(text.as_str().len());
            out.push(Placed { glyph, said, says: before.get(..taken).unwrap_or_default() });
            Ok(inside)
        };
        let mut left = Ok(0);
        if !self.indices.trim().is_empty() {
            // The value was checked when it was read.
            values::indices(self.indices, |said| {
                if left.is_ok() {
                    left = place(said, &mut text);
                }
            });
            if left? > 0 {
                return Err(refused("a cluster of more letters than there are"));
            }
        }
        // What `Indices` does not reach.
        while !text.as_str().is_empty() {
            place(none, &mut text)?;
        }
        Ok(out)
    }

    /// How a letter's own space, in parts of the em and with y upwards, lies on the page's.
    fn frame(&self) -> Transform {
        // Leaning to the right by its height, or on its side by its width.
        let lean = if self.is_slanted { SLANT_DEGREES.to_radians().tan() } else { 0.0 };
        let size = self.size;
        if self.is_sideways {
            // Its right edge leans down. Then it is turned a quarter to the left: what was up goes left, and what was right up.
            Transform::new(1.0, -lean, 0.0, 1.0, 0.0, 0.0)
                .then(&Transform::new(0.0, -size, -size, 0.0, 0.0, 0.0))
        } else {
            Transform::new(1.0, 0.0, lean, 1.0, 0.0, 0.0)
                .then(&Transform::new(size, 0.0, 0.0, -size, 0.0, 0.0))
        }
    }

    /// The run as one shape, in the element's own units.
    pub(crate) fn shape(&self, font: &mut Font, budget: &mut Budget) -> Result<Letters, Error> {
        let glyphs =
            self.glyphs(|character, budget| font.glyph(character.into(), budget), budget)?;
        let frame = self.frame();
        let forwards = if self.is_leftwards { -1.0 } else { 1.0 };
        let more = if self.is_bold { BOLD_ADVANCE } else { 0.0 };
        let (mut x, y) = self.origin;
        let mut letters = Letters { shape: Path::new(), is_whole: true };
        for Placed { glyph, said, .. } in glyphs {
            let across = font.advance(glyph) + more;
            // The place in the letter that goes to the place on the page.
            let (from, usual) = if self.is_sideways {
                let measures = font.sideways(glyph, budget)?;
                ((measures.origin.x, measures.origin.y), measures.advance + more)
            } else if self.is_leftwards {
                ((across, 0.0), across)
            } else {
                ((0.0, 0.0), across)
            };
            let advance = said.advance.map_or(usual, |hundredths| hundredths / 100.0);
            let outline = font.outline(glyph, budget)?.unwrap_or_else(|| {
                letters.is_whole = false;
                Rc::new(hollow_box(if across > 0.0 { across } else { BOX_ADVANCE }))
            });
            if letters.shape.len().saturating_add(outline.len()) > MAX_SEGMENTS {
                return Err(Error::Syntax(SyntaxError::Limit("the outlines of a run of letters")));
            }
            budget.spend_usize(
                outline.len().saturating_mul(SEGMENT_WORK).saturating_add(GLYPH_WORK),
            )?;
            let (u, v) = said.offset;
            // Bolder strokes grow to all sides: moved up and right by as much, a letter stands where it stood.
            let bolder = if self.is_bold { BOLDER * self.size } else { 0.0 };
            let px = x + forwards * u / 100.0 * self.size + bolder;
            let py = y - v / 100.0 * self.size - bolder;
            let at = Transform::new(1.0, 0.0, 0.0, 1.0, -from.0, -from.1)
                .then(&frame)
                .then(&Transform::new(1.0, 0.0, 0.0, 1.0, px, py));
            append(&mut letters.shape, &outline, &at);
            x += forwards * advance * self.size;
        }
        Ok(letters)
    }

    /// What the letters say and where they stand, as [`Run::shape`] and [`Run::boxes`] put them, for selecting and searching.
    /// Glyphs of which the text says nothing are left out.
    pub(crate) fn letters(
        &self,
        mut font: Option<&mut Font>,
        budget: &mut Budget,
        mut each: impl FnMut(&str, Stand),
    ) -> Result<(), Error> {
        /// How far letters reach below and above their line, in parts of their size: as for PDF, where a font does not say.
        const REACH: (f64, f64) = (0.2, 0.8);
        let glyphs = self.glyphs(
            |character, budget| match font.as_deref_mut() {
                Some(font) => font.glyph(character.into(), budget),
                None => Ok(0),
            },
            budget,
        )?;
        budget.spend_usize(glyphs.len().saturating_mul(GLYPH_WORK))?;
        let forwards = if self.is_leftwards { -1.0 } else { 1.0 };
        let more = if self.is_bold { BOLD_ADVANCE } else { 0.0 };
        let (mut x, y) = self.origin;
        // The letters of the cluster met last, and where it begins.
        let mut open: Option<(&str, Stand)> = None;
        for Placed { glyph, said, says } in glyphs {
            let (across, usual) = match font.as_deref_mut() {
                None => (BOX_ADVANCE, BOX_ADVANCE),
                Some(font) if self.is_sideways => {
                    (font.advance(glyph), font.sideways(glyph, budget)?.advance + more)
                }
                Some(font) => (font.advance(glyph), font.advance(glyph) + more),
            };
            let advance = said.advance.map_or(usual, |hundredths| hundredths / 100.0) * self.size;
            if !says.is_empty() {
                if let Some((says, stand)) = open.take() {
                    each(says, stand);
                }
                let (u, v) = said.offset;
                let (below, above) =
                    if self.is_sideways { (across / 2.0, across / 2.0) } else { REACH };
                let at =
                    Point::new(x + forwards * u / 100.0 * self.size, y - v / 100.0 * self.size);
                open = Some((
                    says,
                    Stand { at, wide: 0.0, reach: (below * self.size, above * self.size) },
                ));
            }
            if let Some((_, stand)) = &mut open {
                stand.wide += advance;
                if self.is_leftwards {
                    stand.at.x -= advance;
                }
            }
            x += forwards * advance;
        }
        if let Some((says, stand)) = open {
            each(says, stand);
        }
        Ok(())
    }

    /// Boxes in place of the letters, where there is no font; and how wide their lines are.
    pub(crate) fn boxes(&self, budget: &mut Budget) -> Result<(Path, f64), Error> {
        let glyphs = self.glyphs(|_, _| Ok(0), budget)?;
        let frame = self.frame();
        let forwards = if self.is_leftwards { -1.0 } else { 1.0 };
        let (mut x, y) = self.origin;
        let mut shape = Path::new();
        budget.spend_usize(glyphs.len().saturating_mul(GLYPH_WORK))?;
        for Placed { said, .. } in glyphs {
            let advance = said.advance.map_or(BOX_ADVANCE, |hundredths| hundredths / 100.0);
            let left = if self.is_leftwards { -advance } else { 0.0 };
            let mut outline = Path::new();
            outline.rect(left + BOX_ROOM, 0.0, (advance - 2.0 * BOX_ROOM).max(0.0), BOX_HEIGHT);
            append(&mut shape, &outline, &frame.then(&Transform::new(1.0, 0.0, 0.0, 1.0, x, y)));
            x += forwards * advance * self.size;
        }
        Ok((shape, BOX_LINE * self.size))
    }
}

/// The frame that stands for a glyph the font has not, in parts of the em: as wide as the letter, but for some room.
fn hollow_box(advance: f64) -> Path {
    let mut frame = Path::new();
    frame.rect(BOX_ROOM, 0.0, (advance - 2.0 * BOX_ROOM).max(BOX_LINE), BOX_HEIGHT);
    let (wide, high) = (advance - 2.0 * (BOX_ROOM + BOX_LINE), BOX_HEIGHT - 2.0 * BOX_LINE);
    if wide > 0.0 {
        // From its right side to the left: it runs the other way round, and so is left out.
        frame.rect(BOX_ROOM + BOX_LINE + wide, BOX_LINE, -wide, high);
    }
    frame
}

/// Takes as many UTF-16 units of the text; its first character.
fn take(text: &mut std::str::Chars<'_>, units: u32) -> Option<char> {
    let mut left = usize::try_from(units).unwrap_or(usize::MAX);
    let mut first = None;
    while left > 0 {
        let Some(character) = text.next() else { break };
        first = first.or(Some(character));
        left = left.saturating_sub(character.len_utf16());
    }
    first
}

fn append(shape: &mut Path, outline: &Path, at: &Transform) {
    for segment in outline.segments() {
        match *segment {
            Segment::MoveTo(p) => shape.move_to(at.apply(p)),
            Segment::LineTo(p) => shape.line_to(at.apply(p)),
            Segment::CurveTo(a, b, p) => shape.curve_to(at.apply(a), at.apply(b), at.apply(p)),
            Segment::Close => shape.close(),
        }
    }
}
