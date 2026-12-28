//! Runs of letters (ECMA-388 §12.1): which glyphs, and where each stands.

use crate::Error;
use crate::fonts::Font;
use mainsheet_raster::{Budget, Path, Segment, Transform};
use mainsheet_xps_syntax::values::{self, Glyph};
use mainsheet_xps_syntax::{Attribute, NodeId, Tree};

/// Units of work for a letter, and for each segment of its outline: found, moved, and put with the others.
const GLYPH_WORK: usize = 60;
const SEGMENT_WORK: usize = 12;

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

/// One glyph of a run, and what is said of it.
struct Placed {
    glyph: u16,
    said: Glyph,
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
    /// characters, by `find`. `None` if the two contradict each other.
    fn glyphs(
        &self,
        mut find: impl FnMut(char) -> u16,
        budget: &mut Budget,
    ) -> Result<Vec<Placed>, Error> {
        budget.spend_usize(self.text.len().saturating_add(self.indices.len()))?;
        let mut out: Vec<Placed> = Vec::new();
        let mut text = self.text.chars();
        // Glyphs that still belong to the cluster begun last.
        let mut inside = 0u32;
        let none = Glyph { cluster: None, index: None, advance: None, offset: (0.0, 0.0) };
        let mut place = |said: Glyph, text: &mut std::str::Chars<'_>| {
            let character = if inside > 0 {
                None
            } else if let Some((units, glyphs)) = said.cluster {
                inside = glyphs;
                take(text, units)
            } else {
                text.next()
            };
            inside = inside.saturating_sub(1);
            let glyph = said.index.unwrap_or_else(|| character.map_or(0, &mut find));
            out.push(Placed { glyph, said });
        };
        if !self.indices.trim().is_empty() {
            // The value was checked when it was read.
            values::indices(self.indices, |said| place(said, &mut text));
        }
        // What `Indices` does not reach.
        while !text.as_str().is_empty() {
            place(none, &mut text);
        }
        Ok(out)
    }

    /// How a letter's own space, in parts of the em and with y upwards, lies on the page's.
    fn frame(&self) -> Transform {
        // Leaning to the right by its height, or on its side by its width.
        let lean = if self.is_slanted { SLANT_DEGREES.to_radians().tan() } else { 0.0 };
        let size = self.size;
        if self.is_sideways {
            // Turned a quarter to the left: what was up goes left, what was right goes up. Its right edge leans down.
            Transform::new(1.0, lean, 0.0, 1.0, 0.0, 0.0)
                .then(&Transform::new(0.0, -size, -size, 0.0, 0.0, 0.0))
        } else {
            Transform::new(1.0, 0.0, lean, 1.0, 0.0, 0.0)
                .then(&Transform::new(size, 0.0, 0.0, -size, 0.0, 0.0))
        }
    }

    /// The run as one shape, in the element's own units; and how many bytes its outlines took to keep.
    pub(crate) fn shape(
        &self,
        font: &mut Font,
        budget: &mut Budget,
    ) -> Result<(Path, usize), Error> {
        let glyphs = self.glyphs(|character| font.glyph(character.into()), budget)?;
        let frame = self.frame();
        let forwards = if self.is_leftwards { -1.0 } else { 1.0 };
        let more = if self.is_bold { BOLD_ADVANCE } else { 0.0 };
        let (mut x, y) = self.origin;
        let (mut shape, mut bytes) = (Path::new(), 0usize);
        for Placed { glyph, said } in glyphs {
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
            let (outline, taken) = font.outline(glyph, budget)?;
            bytes = bytes.saturating_add(taken);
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
            append(&mut shape, &outline, &at);
            x += forwards * advance * self.size;
        }
        Ok((shape, bytes))
    }

    /// Boxes in place of the letters, where there is no font; and how wide their lines are.
    pub(crate) fn boxes(&self, budget: &mut Budget) -> Result<(Path, f64), Error> {
        let glyphs = self.glyphs(|_| 0, budget)?;
        let frame = self.frame();
        let forwards = if self.is_leftwards { -1.0 } else { 1.0 };
        let (mut x, y) = self.origin;
        let mut shape = Path::new();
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
