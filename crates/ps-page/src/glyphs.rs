//! Text on a page: glyphs as characters of Type 3 fonts, which a page has as many of as it needs (docs/plan-postscript.md
//! §6). A glyph is written when a page first uses it, whole in itself, and stands for a character of the text if anybody
//! knows which.

use std::collections::BTreeMap;

use mainsheet_raster::{Path, Point, Transform};

use crate::number::{put_int, put_number, put_ratio};

/// Glyphs to a font of the page: a character is one byte.
const CODES: usize = 256;

/// Characters in a row before a line is begun anew: the row is one operand, and rounding adds up along it.
const MAX_ROW: usize = 200;

/// How far a glyph may be from its place, in dots, before it is put right: a hundredth of a point and a half.
const NEAR: f64 = 0.25;

/// How a glyph is drawn.
#[derive(Debug)]
pub enum Drawing {
    /// The inside of an outline, in units of the font.
    Outline(Path),
    /// Operators, as [`crate::Page::end_glyph`] gave them: in the same units, and whole in themselves.
    Operators(Vec<u8>),
}

/// A glyph.
#[derive(Debug)]
pub struct Glyph {
    pub drawing: Drawing,
    /// How far the next one is from it along the line, in units of the font.
    pub advance: f64,
    /// The character it stands for, for selecting and searching.
    pub text: Option<char>,
}

impl Glyph {
    /// Bytes or segments that writing it takes, for charging it.
    #[must_use]
    pub fn cost(&self) -> usize {
        match &self.drawing {
            Drawing::Outline(path) => path.len(),
            Drawing::Operators(text) => text.len() / 16,
        }
    }

    pub(crate) fn is_blank(&self) -> bool {
        match &self.drawing {
            Drawing::Outline(path) => path.is_empty() || !path.is_finite(),
            Drawing::Operators(text) => text.is_empty(),
        }
    }
}

/// Which font a glyph is of, and which of its glyphs: numbers of the caller's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct GlyphId {
    pub font: u32,
    pub glyph: u32,
}

/// One font on the page, of up to [`CODES`] glyphs.
#[derive(Debug, Default)]
struct Set {
    /// For each code: the object that draws it, how far it goes, and what it stands for.
    glyphs: Vec<(u32, f64, Option<char>)>,
}

/// The fonts of a page.
#[derive(Debug, Default)]
pub(crate) struct Fonts {
    /// For each font of the caller's its units to the em, and its sets here by their numbers.
    sets: Vec<(u32, f64, Set)>,
    /// Where a glyph is: the place of its set, and its code there.
    places: BTreeMap<GlyphId, (usize, u8)>,
}

impl Fonts {
    pub(crate) fn place(&self, id: GlyphId) -> Option<(usize, u8)> {
        self.places.get(&id).copied()
    }

    /// Notes that `object` draws glyph `id`, of a font with `em` units.
    pub(crate) fn add(&mut self, id: GlyphId, em: f64, object: u32, glyph: &Glyph) -> (usize, u8) {
        let is_open =
            |(font, _, set): &(u32, f64, Set)| *font == id.font && set.glyphs.len() < CODES;
        let at = self.sets.iter().rposition(is_open).unwrap_or_else(|| {
            self.sets.push((id.font, em, Set::default()));
            self.sets.len().saturating_sub(1)
        });
        let mut code = 0;
        if let Some((_, _, set)) = self.sets.get_mut(at) {
            code = u8::try_from(set.glyphs.len()).unwrap_or(0);
            set.glyphs.push((object, glyph.advance, glyph.text));
        }
        self.places.insert(id, (at, code));
        (at, code)
    }

    pub(crate) fn len(&self) -> usize {
        self.sets.len()
    }

    /// The fonts as PDF has them: for each its name on the page, what is in its dictionary, and what says which characters
    /// its codes stand for.
    pub(crate) fn written(&self) -> impl Iterator<Item = (String, Vec<u8>, Vec<u8>)> + '_ {
        self.sets
            .iter()
            .enumerate()
            .map(|(at, (_, em, set))| (name(at), set.dictionary(*em), set.characters()))
    }
}

/// The name of a font in the page's resources.
fn name(set: usize) -> String {
    format!("F{set}")
}

impl Set {
    fn dictionary(&self, em: f64) -> Vec<u8> {
        let last = self.glyphs.len().saturating_sub(1);
        let mut out = b"/Type /Font /Subtype /Type3 /FontBBox [0 0 0 0] /FontMatrix [".to_vec();
        for value in [1.0 / em, 0.0, 0.0, 1.0 / em, 0.0, 0.0] {
            put_ratio(&mut out, value);
        }
        out.extend_from_slice(
            format!("] /Resources << >> /FirstChar 0 /LastChar {last} /Widths [").as_bytes(),
        );
        for (_, advance, _) in &self.glyphs {
            put_number(&mut out, *advance);
        }
        out.extend_from_slice(b"] /Encoding << /Differences [0 ");
        for code in 0..self.glyphs.len() {
            out.extend_from_slice(format!("/g{code} ").as_bytes());
        }
        out.extend_from_slice(b"] >> /CharProcs << ");
        for (code, (object, ..)) in self.glyphs.iter().enumerate() {
            out.extend_from_slice(format!("/g{code} {object} 0 R ").as_bytes());
        }
        out.extend_from_slice(b">>");
        out
    }

    /// A character map to Unicode (ISO 32000-2 §9.10.3).
    fn characters(&self) -> Vec<u8> {
        /// The most entries of one list there.
        const LIST: usize = 100;
        let mut out =
            b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapType 2 def\n\
                        1 begincodespacerange <00> <ff> endcodespacerange\n"
                .to_vec();
        let known: Vec<(usize, char)> = self
            .glyphs
            .iter()
            .enumerate()
            .filter_map(|(code, (_, _, text))| text.map(|t| (code, t)))
            .collect();
        for list in known.chunks(LIST) {
            out.extend_from_slice(format!("{} beginbfchar\n", list.len()).as_bytes());
            for (code, text) in list {
                out.extend_from_slice(format!("<{code:02x}> <").as_bytes());
                for unit in text.encode_utf16(&mut [0; 2]) {
                    out.extend_from_slice(format!("{unit:04x}").as_bytes());
                }
                out.extend_from_slice(b">\n");
            }
            out.extend_from_slice(b"endbfchar\n");
        }
        out.extend_from_slice(b"endcmap end end");
        out
    }
}

/// A line of text that is under way: glyphs of one set, turned and sized alike.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Line {
    set: usize,
    /// From units of the font to dots, without the place.
    turn: [f64; 4],
    /// Where the next glyph would stand if nothing more were said.
    next: Point,
    row: usize,
}

impl Line {
    /// Writes glyph `code` of `set` at its place under `matrix`: at the end of `line` if it goes on from there, or in a
    /// line of its own. `em` is in units of the font.
    pub(crate) fn put(
        line: Option<Self>,
        out: &mut Vec<u8>,
        (set, code): (usize, u8),
        (advance, em): (f64, f64),
        matrix: &Transform,
    ) -> Self {
        let turn = [matrix.a, matrix.b, matrix.c, matrix.d];
        let (place, along) = (Point::new(matrix.e, matrix.f), Point::new(matrix.a, matrix.b));
        let end = place + along * advance;
        if let Some(line) = line {
            let gap = place - line.next;
            let length = along.dot(along);
            // How far to go on along the line, in units of the font; and how far off it that leaves the glyph.
            let on = if length > 0.0 { gap.dot(along) / length } else { 0.0 };
            let off = (gap - along * on).length();
            let alike = line.turn.iter().zip(turn).all(|(a, b)| a.total_cmp(&b).is_eq());
            let same = line.set == set && alike;
            if same && off <= NEAR && line.row < MAX_ROW && on.is_finite() {
                let mut next = line.next + along * advance;
                if (along * on).length() > NEAR {
                    // Thousandths of the font's size, to the left; as written they are rounded.
                    let back = (-on / em * 1000.0).round();
                    out.extend_from_slice(b">");
                    put_number(out, back);
                    out.extend_from_slice(b"<");
                    next = next + along * (-back * em / 1000.0);
                }
                out.extend_from_slice(format!("{code:02x}").as_bytes());
                return Self { next, row: line.row.saturating_add(1), ..line };
            }
            out.extend_from_slice(b">]TJ\n");
            if line.set != set {
                out.extend_from_slice(format!("/{} 1 Tf\n", name(set)).as_bytes());
            }
        } else {
            out.extend_from_slice(format!("BT\n/{} 1 Tf\n", name(set)).as_bytes());
        }
        // At size 1 the font's em is one unit of the text's own space.
        for value in turn {
            put_number(out, value * em);
        }
        put_number(out, place.x);
        put_number(out, place.y);
        out.extend_from_slice(format!("Tm\n[<{code:02x}").as_bytes());
        Self { set, turn, next: end, row: 1 }
    }

    /// Ends the text.
    pub(crate) fn end(out: &mut Vec<u8>) {
        out.extend_from_slice(b">]TJ\nET\n");
    }
}

/// The beginning of a glyph's own drawing: how far it goes, and that its colour is the text's.
pub(crate) fn opening(advance: f64) -> Vec<u8> {
    let mut out = Vec::new();
    put_number(&mut out, advance);
    // The box says nothing: a renderer that believed it would cut the glyph.
    for _ in 0..5 {
        put_int(&mut out, 0);
    }
    out.extend_from_slice(b"d1\n");
    out
}
