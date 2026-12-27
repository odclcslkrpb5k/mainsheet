#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::string_slice,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]
#![forbid(unsafe_code)]
//! Writes what a program draws as a PDF of one page (docs/plan-postscript.md §6).
//!
//! PostScript paints with whatever its graphics state happens to be, and PDF changes that state step by step. Here
//! every painting operation is given the *whole* state it is to be painted with ([`Ink`], [`Pen`], [`Clip`]), and the
//! page writes what differs from the last one. So nothing can be painted with a state that was forgotten.
//!
//! Points are in device space: [`DOTS`] to the inch, the origin at the lower left.

mod counted;
mod glyphs;
mod images;
mod number;
mod patterns;

use std::rc::Rc;

pub use counted::{Counted, Ledger};
pub use glyphs::{Drawing, Glyph, GlyphId};
use glyphs::{Fonts, Line};
pub use images::{Mask, Picture, Samples};
use mainsheet_raster::{Path, Point, Segment, Transform};
use number::{on_grid, put_exact, put_int, put_number, put_point, put_ratio};
pub use patterns::{Described, Pattern, Piece, Tile};

/// Dots per inch of the device that programs draw on: fine enough that a program which rounds to whole dots moves
/// nothing that can be seen (docs/plan-postscript.md §5).
pub const DOTS: f64 = 1200.0;

/// How a page's drawing begins: dots become points of 1/72 inch (72 / [`DOTS`] = 0.06), and the state is kept, for
/// [`Page::clip`] to come back to.
const OPENING: &[u8] = b"0.06 0 0 0.06 0 0 cm\nq\n";

/// Bytes of drawing that are collected before they are written as one part of the page: small beside the 16 MiB that
/// the runner may take in one piece, large beside what a part costs in the file, some 60 bytes.
const PART: usize = 256 << 10;

/// The most bytes of one glyph's drawing: a bitmap of 5000 by 5000 dots.
const MAX_GLYPH: usize = 4 << 20;

/// Where the PDF goes, from its beginning to its end.
pub trait Paper: std::fmt::Debug {
    /// Adds `bytes`, all or none of them; whether there was room.
    fn put(&mut self, bytes: &[u8]) -> bool;
    /// How many more bytes there is room for.
    fn room(&self) -> u64;
    /// Takes back all but the first `length` bytes.
    fn cut(&mut self, length: u64);
}

impl<P: Paper + ?Sized> Paper for Box<P> {
    fn put(&mut self, bytes: &[u8]) -> bool {
        (**self).put(bytes)
    }
    fn room(&self) -> u64 {
        (**self).room()
    }
    fn cut(&mut self, length: u64) {
        (**self).cut(length);
    }
}

/// The page has become too large for its paper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full;

/// A colour of the device, each component from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Colour {
    Gray(f32),
    Rgb([f32; 3]),
    Cmyk([f32; 4]),
    /// A pattern, by the number [`Page::pattern`] was told of it.
    Pattern {
        number: u32,
        under: Under,
    },
}

/// The colour that a pattern without colours of its own is painted in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Under {
    None,
    Gray(f32),
    Rgb([f32; 3]),
    Cmyk([f32; 4]),
}

/// One narrowing of the clip: the inside of a path, by one rule or the other.
#[derive(Debug)]
pub struct ClipStep {
    pub path: Rc<Counted>,
    pub even_odd: bool,
}

/// What can be painted on: the inside of all its steps. None is the whole page. Shared, so that keeping the graphics
/// state costs the same however many steps there are.
pub type Clip = Rc<Vec<Rc<ClipStep>>>;

/// What everything is painted with.
#[derive(Debug, Clone, Copy)]
pub struct Ink<'a> {
    pub colour: Colour,
    pub clip: &'a Clip,
}

/// What lines are drawn with besides, in user space.
#[derive(Debug, Clone, PartialEq)]
pub struct Pen {
    pub width: f64,
    /// 0 butt, 1 round, 2 square: the numbers are the same in both languages.
    pub cap: u8,
    /// 0 miter, 1 round, 2 bevel.
    pub join: u8,
    pub miter: f64,
    pub dash: Rc<Vec<f64>>,
    pub phase: f64,
}

impl Default for Pen {
    /// As `initgraphics` has it: one unit wide, butt caps, miter joins up to 10 widths, solid.
    fn default() -> Self {
        Self { width: 1.0, cap: 0, join: 0, miter: 10.0, dash: Rc::default(), phase: 0.0 }
    }
}

/// The page's size and how it is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sheet {
    /// Left, bottom, right and top, in points.
    pub area: [f64; 4],
    pub turn: Turn,
}

impl Sheet {
    /// Its width and height as it is shown, in points.
    #[must_use]
    pub fn shown(&self) -> (f64, f64) {
        let [left, bottom, right, top] = self.area;
        let (width, height) = (right - left, top - bottom);
        match self.turn {
            Turn::None | Turn::Half => (width, height),
            Turn::Quarter | Turn::ThreeQuarters => (height, width),
        }
    }
}

/// Quarter turns clockwise when the page is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Turn {
    #[default]
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

/// The state as it was last written.
#[derive(Debug, Default)]
struct Written {
    clip: Clip,
    fill: Option<Colour>,
    stroke: Option<Colour>,
    pen: Option<Pen>,
    /// The text that is under way.
    line: Option<Line>,
}

/// The image that masks the one that is coming: it is written behind that.
#[derive(Debug)]
struct Stencil {
    object: u32,
    width: u32,
    height: u32,
    painted: bool,
    /// Bytes it has, and those that are here.
    length: usize,
    rows: Vec<u8>,
}

/// An image whose data is coming.
#[derive(Debug, Clone, Copy)]
enum Coming {
    /// So many bytes of samples, and what stands for those that never do.
    Samples { left: u64, blank: u8 },
    /// The one sample of a mask of one by one, painted if its bit is as this says: a rectangle. (Old programs draw their
    /// lines so, and as images they would be as wide as the pixels they touch.)
    Dot { square: Transform, painted: bool },
    /// A JPEG file: so many bytes have come, and the object with that number is to say how many there are.
    Jpeg { length: u64, object: u32 },
}

/// A page being written.
#[derive(Debug)]
pub struct Page<P> {
    paper: P,
    /// Where on the paper each object begins, by its number less one.
    objects: Vec<u64>,
    at: u64,
    /// Where the parts of the drawing end: what comes after them is only there to make it a PDF.
    drawn: u64,
    /// And how many objects there are by then.
    kept: usize,
    is_full: bool,
    /// Drawing that is not on the paper yet, and the objects that hold what is.
    drawing: Vec<u8>,
    parts: Vec<u32>,
    written: Written,
    fonts: Fonts,
    has_marks: bool,
    /// Glyphs whose lines run to the right, up, to the left and down.
    runs: [u32; 4],
    /// The images of the page, by the objects that hold them.
    images: Vec<u32>,
    /// Its patterns: the caller's numbers, and the objects.
    patterns: Vec<(u32, u32)>,
    shadings: Vec<u32>,
    /// The one whose samples are coming: how many bytes are still to come, and what stands for those that never do.
    image: Option<Coming>,
    stencil: Option<Stencil>,
    padded: u64,
    /// While a glyph is being drawn, or the cell of a pattern: what the page had before.
    outside: Option<Box<(Vec<u8>, Written, bool)>>,
    /// It is a cell that has colours of its own.
    is_coloured: bool,
}

/// Objects whose numbers are used before they are written: the catalog, the list of pages, the page.
const CATALOG: u32 = 1;
const PAGES: u32 = 2;
const PAGE: u32 = 3;
/// How many those are.
const FIXED: usize = 3;

impl<P: Paper> Page<P> {
    /// An empty page on `paper`.
    #[must_use]
    pub fn new(paper: P) -> Self {
        let mut page = Self {
            paper,
            objects: Vec::new(),
            at: 0,
            drawn: 0,
            kept: FIXED,
            is_full: false,
            drawing: Vec::new(),
            parts: Vec::new(),
            written: Written::default(),
            fonts: Fonts::default(),
            has_marks: false,
            runs: [0; 4],
            images: Vec::new(),
            patterns: Vec::new(),
            shadings: Vec::new(),
            image: None,
            stencil: None,
            padded: 0,
            outside: None,
            is_coloured: false,
        };
        page.begin();
        page
    }

    /// Begins the next page, on the same paper.
    pub fn begin(&mut self) {
        self.paper.cut(0);
        self.at = 0;
        self.drawn = 0;
        self.is_full = false;
        self.objects.clear();
        self.objects.resize(FIXED, 0);
        self.drawing.clear();
        self.parts.clear();
        self.written = Written::default();
        self.has_marks = false;
        self.fonts = Fonts::default();
        self.runs = [0; 4];
        self.images.clear();
        self.patterns.clear();
        self.shadings.clear();
        self.image = None;
        self.stencil = None;
        self.outside = None;
        self.put(b"%PDF-1.7\n");
        self.draw(OPENING);
    }

    #[must_use]
    pub fn paper(&self) -> &P {
        &self.paper
    }

    /// Whether anything was painted, seen or not.
    #[must_use]
    pub fn has_marks(&self) -> bool {
        // While a glyph is drawn, what the page had by then counts too.
        self.has_marks || self.outside.as_ref().is_some_and(|outside| outside.2)
    }

    /// Takes what is painted so far for no mark: a program's frame around every page does not make one.
    pub fn forget_marks(&mut self) {
        self.has_marks = false;
    }

    /// Whether there was no room for something: nothing after it is on the page.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.is_full
    }

    /// How many segments of paths have to be written before something can be painted under `clip`: for charging it.
    #[must_use]
    pub fn clip_cost(&self, clip: &Clip) -> usize {
        let kept = self.kept(clip).unwrap_or(0);
        clip.iter()
            .skip(kept)
            .fold(0, |sum, step| sum.saturating_add(step.path.path().len()).saturating_add(1))
    }

    // --- painting ---

    /// Fills the inside of `path`.
    pub fn fill(&mut self, path: &Path, even_odd: bool, ink: Ink<'_>) {
        self.has_marks = true;
        if path.is_empty() || !path.is_finite() {
            return;
        }
        self.clip(ink.clip);
        self.end_line();
        self.fill_colour(ink.colour);
        self.path(path, None);
        self.draw(if even_odd { b"f*\n" } else { b"f\n" });
        self.settle(PART);
    }

    /// Draws `path` with `pen`, which `matrix` turns from user space into device space.
    pub fn stroke(&mut self, path: &Path, pen: &Pen, matrix: &Transform, ink: Ink<'_>) {
        self.has_marks = true;
        if path.is_empty() || !path.is_finite() {
            return;
        }
        // The pen's space is written with units about as large as dots, whatever the program's are, for the numbers
        // on the page have a fixed count of decimals. Where the page is does not matter to a pen.
        let (stretch, least) = matrix.singular_values();
        let part = |v: f64| v / stretch;
        let space = Transform::new(
            part(matrix.a),
            part(matrix.b),
            part(matrix.c),
            part(matrix.d),
            0.0,
            0.0,
        );
        // Under a matrix without an inverse a stroke draws nothing.
        let Some(inverse) = space.invert() else { return };
        self.clip(ink.clip);
        self.end_line();
        if self.written.stroke != Some(ink.colour) && (self.outside.is_none() || self.is_coloured) {
            self.colour(ink.colour, [b"G\n", b"RG\n", b"K\n"]);
            self.written.stroke = Some(ink.colour);
        }
        self.pen(pen, stretch);
        // A round pen stays round where both axes are stretched alike: then the path can stay as it is.
        if stretch - least <= stretch * ROUND {
            self.path(path, None);
            self.draw(b"S\n");
        } else {
            self.draw(b"q ");
            for value in [space.a, space.b, space.c, space.d] {
                put_ratio(&mut self.drawing, value);
            }
            self.draw(b"0 0 cm\n");
            self.path(path, Some(&inverse));
            self.draw(b"S Q\n");
        }
        self.settle(PART);
    }

    // --- patterns ---

    /// Has `tile` on the page, under `number`, before anything is painted with it.
    pub fn pattern(&mut self, number: u32, pattern: &Pattern) {
        if self.outside.is_some() || self.image.is_some() || self.has_pattern(number) {
            return;
        }
        let cost = match pattern {
            Pattern::Tile(tile) => tile.drawing.len(),
            Pattern::Shading(shading, _) => shading.cost(),
        };
        if !self.has_room(cost) {
            return;
        }
        let tile = match pattern {
            Pattern::Tile(tile) => tile,
            Pattern::Shading(shading, matrix) => {
                let shading = self.describe(shading);
                let mut text =
                    format!("<< /Type /Pattern /PatternType 2 /Shading {shading} 0 R /Matrix [")
                        .into_bytes();
                for value in [matrix.a, matrix.b, matrix.c, matrix.d, matrix.e, matrix.f] {
                    put_ratio(&mut text, value * 72.0 / DOTS);
                }
                text.extend_from_slice(b"] >>");
                let object = self.number();
                self.object(object, &text);
                self.patterns.push((number, object));
                return;
            }
        };
        {
            let object = self.number();
            self.begin_object(object);
            self.put(b"<< ");
            self.put(&tile.dictionary());
            self.put(format!("/Length {} >>\nstream\n", tile.drawing.len()).as_bytes());
            self.put(&tile.drawing);
            self.put(b"\nendstream\nendobj\n");
            self.patterns.push((number, object));
        }
    }

    /// Writes `object`, and the ones in it before: its number.
    fn describe(&mut self, object: &Described) -> u32 {
        let mut text = b"<< ".to_vec();
        for piece in &object.pieces {
            match piece {
                Piece::Text(part) => text.extend_from_slice(part),
                Piece::Object(inner) => {
                    let number = self.describe(inner);
                    text.extend_from_slice(format!("{number} 0 R ").as_bytes());
                }
            }
        }
        if let Some(data) = &object.data {
            text.extend_from_slice(format!("/Length {} >>\nstream\n", data.len()).as_bytes());
            text.extend_from_slice(data);
            text.extend_from_slice(b"\nendstream");
        } else {
            text.extend_from_slice(b">>");
        }
        let number = self.number();
        self.object(number, &text);
        number
    }

    /// Paints `shading` over all that the clip lets through; `matrix` turns its space into dots.
    pub fn shade(&mut self, shading: &Described, matrix: &Transform, ink: Ink<'_>) {
        self.has_marks = true;
        let needed = count_of(&self.drawing).saturating_add(self.reserve());
        let size = u64::try_from(shading.cost()).unwrap_or(u64::MAX);
        if self.outside.is_some() || self.image.is_some() || !matrix.is_finite() {
            return;
        }
        if self.is_full || needed.saturating_add(size) > self.paper.room() {
            self.is_full = true;
            return;
        }
        let object = self.describe(shading);
        self.clip(ink.clip);
        self.end_line();
        self.draw(b"q ");
        for value in [matrix.a, matrix.b, matrix.c, matrix.d, matrix.e, matrix.f] {
            put_number(&mut self.drawing, value);
        }
        self.draw(format!("cm /S{} sh Q\n", self.shadings.len()).as_bytes());
        self.shadings.push(object);
        self.settle(PART);
    }

    /// Whether the pattern is on the page.
    #[must_use]
    pub fn has_pattern(&self, number: u32) -> bool {
        self.patterns.iter().any(|(known, _)| *known == number)
    }

    // --- images ---

    /// Begins an image, whose unit square `matrix` puts on the page, its first row at the top of that; its samples come
    /// with [`Page::samples`], and until [`Page::end_image`] nothing else is drawn. Whether there is room for it.
    pub fn begin_image(&mut self, picture: &Picture, matrix: &Transform, ink: Ink<'_>) -> bool {
        self.end_image();
        self.has_marks = true;
        // Of a JPEG file there is room for what comes of it.
        let length = if picture.is_jpeg { 1 } else { picture.length() };
        if length == 0 || !matrix.is_finite() {
            return true;
        }
        self.clip(ink.clip);
        self.end_line();
        self.fill_colour(ink.colour);
        if let (Samples::Mask { painted }, 1, 1) = (&picture.samples, picture.width, picture.height)
        {
            self.image = Some(Coming::Dot { square: *matrix, painted: *painted });
            return true;
        }
        self.draw(b"q ");
        for value in [matrix.a, matrix.b, matrix.c, matrix.d, matrix.e, matrix.f] {
            put_number(&mut self.drawing, value);
        }
        self.draw(b"cm\n");
        let dictionary = picture.dictionary(self.outside.is_some());
        if self.outside.is_some() {
            if picture.is_jpeg || length > u64::try_from(MAX_GLYPH).unwrap_or(0) {
                self.is_full = true;
                self.draw(b"Q\n");
                return false;
            }
            self.draw(b"BI ");
            self.draw(&dictionary);
            self.draw(format!("/L {length} ID ").as_bytes());
        } else {
            let masking = picture.mask.as_ref().map_or(0, Mask::length);
            let needed = length
                .saturating_add(masking)
                .saturating_add(count_of(&dictionary))
                .saturating_add(count_of(&self.drawing))
                .saturating_add(self.reserve());
            if self.is_full || needed > self.paper.room() {
                self.is_full = true;
                self.draw(b"Q\n");
                return false;
            }
            let object = self.number();
            self.begin_object(object);
            self.put(b"<< /Type /XObject /Subtype /Image ");
            self.put(&dictionary);
            if let Some(Mask::Stencil { width, height, painted }) = picture.mask {
                let (object, length) = (self.number(), usize::try_from(masking).unwrap_or(0));
                self.put(format!("/Mask {object} 0 R ").as_bytes());
                let rows = Vec::new();
                self.stencil = Some(Stencil { object, width, height, painted, length, rows });
            }
            if picture.is_jpeg {
                let count = self.number();
                self.put(format!("/Length {count} 0 R >>\nstream\n").as_bytes());
                self.image = Some(Coming::Jpeg { length: 0, object: count });
            } else {
                self.put(format!("/Length {length} >>\nstream\n").as_bytes());
            }
            self.draw(format!("/I{} Do Q\n", self.images.len()).as_bytes());
            self.images.push(object);
        }
        if !picture.is_jpeg {
            self.image = Some(Coming::Samples { left: length, blank: picture.blank() });
        }
        true
    }

    /// Bytes of samples that are still to come.
    #[must_use]
    pub fn image_left(&self) -> u64 {
        match self.image {
            Some(Coming::Samples { left, .. }) => left,
            Some(Coming::Dot { .. }) => 1,
            Some(Coming::Jpeg { .. }) => u64::MAX,
            None => 0,
        }
    }

    /// The next rows of the image that masks the one that is coming; more than it has are passed over.
    pub fn mask(&mut self, rows: &[u8]) {
        if let Some(stencil) = &mut self.stencil {
            let left = stencil.length.saturating_sub(stencil.rows.len());
            stencil.rows.extend_from_slice(rows.get(..left).unwrap_or(rows));
        }
    }

    /// Writes that image: what never came of it shows nothing.
    fn write_stencil(&mut self) {
        let Some(mut stencil) = self.stencil.take() else { return };
        let blank = if stencil.painted { 0 } else { u8::MAX };
        stencil.rows.resize(stencil.length, blank);
        let picture = Picture {
            width: stencil.width,
            height: stencil.height,
            bits: 1,
            // In a mask the ones are masked out, unless it says otherwise: just as in one that is painted.
            samples: Samples::Mask { painted: stencil.painted },
            decode: Vec::new(),
            smooth: false,
            mask: None,
            is_jpeg: false,
        };
        self.begin_object(stencil.object);
        self.put(b"<< /Type /XObject /Subtype /Image ");
        self.put(&picture.dictionary(false));
        self.put(format!("/Length {} >>\nstream\n", stencil.length).as_bytes());
        self.put(&stencil.rows);
        self.put(b"\nendstream\nendobj\n");
    }

    /// The next samples, or the next part of the file; more than the image has are passed over.
    pub fn samples(&mut self, bytes: &[u8]) {
        match &mut self.image {
            None => {}
            Some(Coming::Dot { square, painted }) => {
                let (square, painted) = (*square, *painted);
                let Some(byte) = bytes.first() else { return };
                self.image = None;
                if (byte & 0x80 != 0) == painted {
                    let mut path = Path::new();
                    path.rect(0.0, 0.0, 1.0, 1.0);
                    self.path(&path, Some(&square));
                    self.draw(b"f\n");
                }
            }
            Some(Coming::Samples { left, .. }) => {
                let most = usize::try_from(*left).unwrap_or(usize::MAX);
                let bytes = bytes.get(..most).unwrap_or(bytes);
                *left = left.saturating_sub(count_of(bytes));
                if self.outside.is_some() {
                    self.draw(bytes);
                } else {
                    self.put(bytes);
                }
            }
            Some(Coming::Jpeg { length, .. }) => {
                let after = length.saturating_add(count_of(bytes));
                *length = after;
                let needed = count_of(bytes)
                    .saturating_add(count_of(&self.drawing))
                    .saturating_add(self.reserve());
                if self.is_full || needed > self.paper.room() {
                    self.is_full = true;
                    if let Some(Coming::Jpeg { length, .. }) = &mut self.image {
                        *length = length.saturating_sub(count_of(bytes));
                    }
                } else {
                    self.put(bytes);
                }
            }
        }
    }

    /// Bytes that were written for samples that never came, since this was last asked.
    pub fn take_padded(&mut self) -> u64 {
        std::mem::take(&mut self.padded)
    }

    /// Ends the image: what never came shows nothing, or white.
    pub fn end_image(&mut self) {
        /// Bytes that are written at a time for that.
        const PIECE: usize = 4096;
        match self.image {
            None => return,
            // It never came.
            Some(Coming::Dot { .. }) => self.image = None,
            Some(Coming::Samples { mut left, blank }) => {
                self.padded = self.padded.saturating_add(left);
                let piece = [blank; PIECE];
                while left > 0 {
                    self.samples(&piece);
                    left = left.saturating_sub(count_of(&piece));
                }
                self.image = None;
                if self.outside.is_some() {
                    self.draw(b"\nEI Q\n");
                    return;
                }
                self.put(b"\nendstream\nendobj\n");
            }
            Some(Coming::Jpeg { length, object }) => {
                self.image = None;
                self.put(b"\nendstream\nendobj\n");
                self.object(object, length.to_string().as_bytes());
            }
        }
        self.write_stencil();
        self.settle(PART);
    }

    // --- text ---

    /// How the page has to be turned for most of its text to be read; `None` if it has none.
    #[must_use]
    pub fn reading(&self) -> Option<Turn> {
        let turns = [Turn::None, Turn::Quarter, Turn::Half, Turn::ThreeQuarters];
        let most = self.runs.iter().zip(turns).max_by_key(|(count, _)| **count);
        most.filter(|(count, _)| **count > 0).map(|(_, turn)| turn)
    }

    /// Draws `glyph`, of a font with `em` units, where `matrix` puts it: that turns units of the font into dots.
    pub fn show(&mut self, id: GlyphId, glyph: &Glyph, em: f64, matrix: &Transform, ink: Ink<'_>) {
        self.has_marks = true;
        // Nothing else can be written while an image is.
        if glyph.is_blank() || !matrix.is_finite() || self.image.is_some() {
            return;
        }
        self.clip(ink.clip);
        if self.outside.is_some() {
            self.fill_colour(ink.colour);
            // A glyph within a glyph is part of its drawing, which has no fonts of its own.
            self.draw_in_place(glyph, matrix);
            self.settle(PART);
            return;
        }
        self.fill_colour(ink.colour);
        let way = match (matrix.a.abs() >= matrix.b.abs(), matrix.a > 0.0, matrix.b > 0.0) {
            (true, true, _) => 0,
            (false, _, true) => 1,
            (true, false, _) => 2,
            (false, _, false) => 3,
        };
        if let Some(count) = self.runs.get_mut(way) {
            *count = count.saturating_add(1);
        }
        let Some(place) = self.have_glyph(id, glyph, em) else { return };
        let line = self.written.line.take();
        self.written.line =
            Some(Line::put(line, &mut self.drawing, place, (glyph.advance, em), matrix));
        self.settle(PART);
    }

    /// Has `glyph` on the page: where it is; `None` if there is no room.
    fn have_glyph(&mut self, id: GlyphId, glyph: &Glyph, em: f64) -> Option<(usize, u8)> {
        if let Some(place) = self.fonts.place(id) {
            return Some(place);
        }
        let mut text = glyphs::opening(glyph.advance);
        match &glyph.drawing {
            Drawing::Outline(path) => {
                let page = std::mem::replace(&mut self.drawing, text);
                self.segments(path, None, usize::MAX);
                self.draw(b"f");
                text = std::mem::replace(&mut self.drawing, page);
            }
            Drawing::Operators(operators) => text.extend_from_slice(operators),
        }
        if !self.has_room(text.len()) {
            return None;
        }
        let object = self.stream(&text);
        Some(self.fonts.add(id, em, object, glyph))
    }

    fn draw_in_place(&mut self, glyph: &Glyph, matrix: &Transform) {
        match &glyph.drawing {
            Drawing::Outline(path) => {
                self.path(path, Some(matrix));
                self.draw(b"f\n");
            }
            Drawing::Operators(operators) => {
                self.draw(b"q ");
                for value in [matrix.a, matrix.b, matrix.c, matrix.d, matrix.e, matrix.f] {
                    put_ratio(&mut self.drawing, value);
                }
                self.draw(b"cm\n");
                self.drawing.extend_from_slice(operators);
                self.draw(b"\nQ\n");
            }
        }
    }

    /// Whether a glyph is being drawn.
    #[must_use]
    pub fn is_in_glyph(&self) -> bool {
        self.outside.is_some()
    }

    /// From here on what is painted belongs to a glyph, in units of its font, until [`Page::end_glyph`]: it has no colour
    /// of its own, and the clip is none at first. Within a glyph there is no other.
    pub fn begin_glyph(&mut self) {
        self.is_coloured = false;
        if self.outside.is_none() {
            let drawing = std::mem::replace(&mut self.drawing, b"q\n".to_vec());
            let written = std::mem::take(&mut self.written);
            self.outside = Some(Box::new((drawing, written, self.has_marks)));
            self.has_marks = false;
        }
    }

    /// The same for the cell of a pattern that has colours of its own.
    pub fn begin_tile(&mut self) {
        self.begin_glyph();
        self.is_coloured = true;
    }

    /// What was painted since, as operators: none if that is nothing.
    pub fn end_glyph(&mut self) -> Vec<u8> {
        let Some(outside) = self.outside.take() else { return Vec::new() };
        let is_blank = !self.has_marks;
        let mut drawn = std::mem::replace(&mut self.drawing, outside.0);
        (self.written, self.has_marks) = (outside.1, outside.2);
        drawn.extend_from_slice(b"Q");
        if is_blank { Vec::new() } else { drawn }
    }

    /// How many lines ending the page writes, one for each part of the drawing and a few: for charging it.
    #[must_use]
    pub fn end_cost(&self) -> usize {
        self.objects.len().saturating_add(2)
    }

    /// Ends the page: the PDF is whole then, and its length is returned.
    ///
    /// A page that is full can be ended too, with what found room.
    ///
    /// # Errors
    /// [`Full`] if the paper has no room even for an empty page.
    pub fn finish(&mut self, sheet: &Sheet) -> Result<u64, Full> {
        self.end_image();
        self.end_glyph();
        self.end_line();
        self.draw(b"Q\n");
        self.settle(0);
        self.drawn = self.at;
        self.kept = self.objects.len();
        let mut fonts = Vec::new();
        let written: Vec<(String, Vec<u8>, Vec<u8>)> = self.fonts.written().collect();
        for (name, dictionary, characters) in written {
            let map = self.stream(&characters);
            let font = self.number();
            let body =
                [b"<< ", &dictionary[..], format!(" /ToUnicode {map} 0 R >>").as_bytes()].concat();
            self.object(font, &body);
            fonts.extend_from_slice(format!("/{name} {font} 0 R ").as_bytes());
        }
        let mut text = Vec::new();
        text.extend_from_slice(
            format!("<< /Type /Page /Parent {PAGES} 0 R /MediaBox [").as_bytes(),
        );
        for side in sheet.area {
            put_number(&mut text, side);
        }
        let degrees = match sheet.turn {
            Turn::None => 0,
            Turn::Quarter => 90,
            Turn::Half => 180,
            Turn::ThreeQuarters => 270,
        };
        text.extend_from_slice(format!("] /Rotate {degrees} /Resources << /Font << ").as_bytes());
        text.append(&mut fonts);
        text.extend_from_slice(b">> /XObject << ");
        for (number, object) in self.images.iter().enumerate() {
            text.extend_from_slice(format!("/I{number} {object} 0 R ").as_bytes());
        }
        text.extend_from_slice(b">> /Pattern << ");
        for (number, object) in &self.patterns {
            text.extend_from_slice(format!("/P{number} {object} 0 R ").as_bytes());
        }
        text.extend_from_slice(b">> /Shading << ");
        for (number, object) in self.shadings.iter().enumerate() {
            text.extend_from_slice(format!("/S{number} {object} 0 R ").as_bytes());
        }
        text.extend_from_slice(b">> /ColorSpace << /UG [/Pattern /DeviceGray] /UR [/Pattern /DeviceRGB] /UC [/Pattern /DeviceCMYK] >> >> /Contents [");
        for part in &self.parts {
            text.extend_from_slice(format!("{part} 0 R ").as_bytes());
        }
        text.extend_from_slice(b"] >>");
        self.object(PAGE, &text);
        self.object(PAGES, format!("<< /Type /Pages /Kids [{PAGE} 0 R] /Count 1 >>").as_bytes());
        self.object(CATALOG, format!("<< /Type /Catalog /Pages {PAGES} 0 R >>").as_bytes());
        let (table, count) = (self.at, self.objects.len().saturating_add(1));
        let mut text = format!("xref\n0 {count}\n0000000000 65535 f \n").into_bytes();
        for at in &self.objects {
            text.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes());
        }
        let trailer = format!(
            "trailer\n<< /Size {count} /Root {CATALOG} 0 R >>\nstartxref\n{table}\n%%EOF\n"
        );
        text.extend_from_slice(trailer.as_bytes());
        self.put(&text);
        // Written or not, all of it: `put` counts only what found room.
        if self.at == table.saturating_add(count_of(&text)) { Ok(self.at) } else { Err(Full) }
    }

    /// After [`Page::finish`]: goes on drawing on what is there, for a page that shows more.
    pub fn go_on(&mut self) {
        self.paper.cut(self.drawn);
        self.at = self.drawn;
        self.objects.truncate(self.kept);
        // The state of the drawing was closed with it.
        self.draw(b"q\n");
        self.written = Written::default();
    }

    // --- objects ---

    /// Whether `bytes` more fit on the paper beside what ending the page takes. If not, the page is full.
    fn has_room(&mut self, bytes: usize) -> bool {
        let needed = u64::try_from(bytes)
            .unwrap_or(u64::MAX)
            .saturating_add(count_of(&self.drawing))
            .saturating_add(self.reserve());
        self.is_full |= needed > self.paper.room();
        !self.is_full
    }

    fn put(&mut self, bytes: &[u8]) {
        if self.paper.put(bytes) {
            self.at = self.at.saturating_add(count_of(bytes));
        }
    }

    /// Bytes that have to stay free for ending the page. For every object a line in the table of 20 bytes, and one in the
    /// list of parts of at most 15, or in its font its width, its name twice, and its character, some 80; for every font
    /// some 700; and what is there once, some 400.
    fn reserve(&self) -> u64 {
        let of = |count: usize, bytes: u64| {
            u64::try_from(count).unwrap_or(u64::MAX).saturating_mul(bytes)
        };
        of(self.objects.len(), 128).saturating_add(of(self.fonts.len(), 1024)).saturating_add(1024)
    }
    fn object(&mut self, object: u32, body: &[u8]) {
        self.begin_object(object);
        self.put(body);
        self.put(b"\nendobj\n");
    }

    fn begin_object(&mut self, object: u32) {
        let place = usize::try_from(object).ok().and_then(|n| n.checked_sub(1));
        if let Some(slot) = place.and_then(|p| self.objects.get_mut(p)) {
            *slot = self.at;
        }
        self.put(format!("{object} 0 obj\n").as_bytes());
    }

    /// Puts what was drawn on the paper as a part of the page, if it is at least `least` bytes. A page's parts are read
    /// as one, so this can happen between any two words.
    fn settle(&mut self, least: usize) {
        if self.drawing.is_empty() || self.drawing.len() < least {
            return;
        }
        // The paper is taken by an image.
        if self.image.is_some() {
            return;
        }
        // A glyph's drawing is kept together; one that is too large for that makes the page too large.
        if self.outside.is_some() {
            if self.drawing.len() > MAX_GLYPH {
                self.is_full = true;
                self.drawing.clear();
            }
            return;
        }
        // Once a part had no room no other is written, or a small one after it would still fit.
        let needed = count_of(&self.drawing).saturating_add(self.reserve());
        if self.is_full || needed > self.paper.room() {
            self.is_full = true;
            self.drawing.clear();
            return;
        }
        let mut drawing = std::mem::take(&mut self.drawing);
        let part = self.stream(&drawing);
        self.parts.push(part);
        drawing.clear();
        self.drawing = drawing;
    }

    /// Room for one more object, whose number it is.
    fn number(&mut self) -> u32 {
        self.objects.push(0);
        u32::try_from(self.objects.len()).unwrap_or(u32::MAX)
    }

    /// Writes `data` as a stream of its own.
    fn stream(&mut self, data: &[u8]) -> u32 {
        let object = self.number();
        let mut body = format!("<< /Length {} >>\nstream\n", data.len()).into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(b"\nendstream");
        self.object(object, &body);
        object
    }

    // --- state ---

    fn draw(&mut self, text: &[u8]) {
        self.drawing.extend_from_slice(text);
    }

    /// How many steps of `clip` are written already, if it goes on from what is written.
    fn kept(&self, clip: &Clip) -> Option<usize> {
        let written = &self.written.clip;
        if Rc::ptr_eq(written, clip) {
            return Some(clip.len());
        }
        let goes_on = written.len() <= clip.len()
            && written.iter().zip(clip.iter()).all(|(a, b)| Rc::ptr_eq(a, b));
        goes_on.then_some(written.len())
    }

    /// Has the clip be `clip`: narrowed further if it goes on from what is written, or else begun anew, for PDF cannot
    /// widen one.
    fn clip(&mut self, clip: &Clip) {
        if self.kept(clip) == Some(clip.len()) && self.written.clip.len() == clip.len() {
            return;
        }
        self.end_line();
        let kept = self.kept(clip).unwrap_or_else(|| {
            self.draw(b"Q q\n");
            self.written = Written::default();
            0
        });
        for step in clip.iter().skip(kept) {
            if step.path.path().is_empty() || !step.path.path().is_finite() {
                // Nothing is inside of nothing: a rectangle without a size says so to every reader.
                self.draw(b"0 0 0 0 re ");
            } else {
                self.path(step.path.path(), None);
            }
            self.draw(if step.even_odd { b"W* n\n" } else { b"W n\n" });
        }
        self.written.clip = Rc::clone(clip);
    }

    /// Nothing but text stands within a text.
    fn end_line(&mut self) {
        if self.written.line.take().is_some() {
            Line::end(&mut self.drawing);
        }
    }

    /// Has fills and text be of `colour`; within a glyph they are of the text's.
    fn fill_colour(&mut self, colour: Colour) {
        if self.written.fill != Some(colour) && (self.outside.is_none() || self.is_coloured) {
            self.end_line();
            self.colour(colour, [b"g\n", b"rg\n", b"k\n"]);
            self.written.fill = Some(colour);
        }
    }

    fn colour(&mut self, colour: Colour, operators: [&[u8]; 3]) {
        let [gray, rgb, cmyk] = operators;
        if let Colour::Pattern { number, under } = colour {
            // Strokes have the names of the same operators in capitals.
            let (space, choose) =
                if gray.starts_with(b"G") { (" CS ", "SCN\n") } else { (" cs ", "scn\n") };
            let (name, values): (_, &[f32]) = match &under {
                Under::None => ("/Pattern", &[]),
                Under::Gray(v) => ("/UG", std::slice::from_ref(v)),
                Under::Rgb(v) => ("/UR", v),
                Under::Cmyk(v) => ("/UC", v),
            };
            self.draw(format!("{name}{space}").as_bytes());
            for value in values {
                put_ratio(&mut self.drawing, f64::from(*value).clamp(0.0, 1.0));
            }
            self.draw(format!("/P{number} {choose}").as_bytes());
            return;
        }
        let (values, operator): (&[f32], _) = match &colour {
            Colour::Pattern { .. } => (&[], gray),
            Colour::Gray(v) => (std::slice::from_ref(v), gray),
            Colour::Rgb(v) => (v, rgb),
            Colour::Cmyk(v) => (v, cmyk),
        };
        for value in values {
            put_ratio(&mut self.drawing, f64::from(*value).clamp(0.0, 1.0));
        }
        self.draw(operator);
    }

    /// Has the pen be as `pen` says, its lengths times `scale`.
    fn pen(&mut self, pen: &Pen, scale: f64) {
        let (dash, phase) = scaled_dash(pen, scale);
        let wanted = Pen { width: pen.width * scale, dash: Rc::new(dash), phase, ..*pen };
        let before = self.written.pen.replace(wanted.clone());
        let differs =
            |same: fn(&Pen, &Pen) -> bool| before.as_ref().is_none_or(|b| !same(b, &wanted));
        let out = &mut self.drawing;
        if differs(|a, b| a.width.total_cmp(&b.width).is_eq()) {
            put_number(out, wanted.width);
            out.extend_from_slice(b"w\n");
        }
        if differs(|a, b| a.cap == b.cap) {
            put_int(out, i64::from(wanted.cap));
            out.extend_from_slice(b"J\n");
        }
        if differs(|a, b| a.join == b.join) {
            put_int(out, i64::from(wanted.join));
            out.extend_from_slice(b"j\n");
        }
        if differs(|a, b| a.miter.total_cmp(&b.miter).is_eq()) {
            put_number(out, wanted.miter);
            out.extend_from_slice(b"M\n");
        }
        if differs(|a, b| a.dash == b.dash && a.phase.total_cmp(&b.phase).is_eq()) {
            out.extend_from_slice(b"[");
            for length in wanted.dash.iter() {
                put_exact(out, *length);
            }
            out.extend_from_slice(b"] ");
            put_exact(out, wanted.phase);
            out.extend_from_slice(b"d\n");
        }
    }

    /// Writes `path`, through `matrix` if there is one; a long one goes to the paper in parts.
    fn path(&mut self, path: &Path, matrix: Option<&Transform>) {
        self.segments(path, matrix, PART);
    }

    /// The same, in parts of `least` bytes.
    fn segments(&mut self, path: &Path, matrix: Option<&Transform>, least: usize) {
        let through = |p: Point| matrix.map_or(p, |m| m.apply(p));
        for segment in path.segments() {
            let out = &mut self.drawing;
            match *segment {
                Segment::MoveTo(p) => {
                    put_point(out, through(p));
                    out.extend_from_slice(b"m\n");
                }
                Segment::LineTo(p) => {
                    put_point(out, through(p));
                    out.extend_from_slice(b"l\n");
                }
                Segment::CurveTo(a, b, c) => {
                    for p in [a, b, c] {
                        put_point(out, through(p));
                    }
                    out.extend_from_slice(b"c\n");
                }
                Segment::Close => out.extend_from_slice(b"h\n"),
            }
            self.settle(least);
        }
    }
}

/// How much more one axis may be stretched than the other for a pen to count as round: a line of a thousand dots would be
/// a hundredth of a dot off in its width.
const ROUND: f64 = 1e-5;

/// The dash pattern of `pen` and its phase, with all lengths times `scale`; no pattern if the line is solid.
///
/// A phase often lies exactly where a dash ends (`[2] 2 setdash`), and whether one begins there is to be seen: with
/// round caps it is a dot. So where it lies is worked out in the program's own numbers, and what is written are lengths
/// that a reader adds up without rounding.
fn scaled_dash(pen: &Pen, scale: f64) -> (Vec<f64>, f64) {
    let total: f64 = pen.dash.iter().sum();
    let valid = pen.dash.iter().all(|v| *v >= 0.0) && total.is_normal() && total.is_sign_positive();
    if !valid || !pen.phase.is_finite() {
        return (Vec::new(), 0.0);
    }
    let lengths: Vec<f64> = pen.dash.iter().map(|v| on_grid(v * scale)).collect();
    // A pattern of an odd count of lengths repeats after two rounds, for lines and gaps change places.
    let mut rest = pen.phase.rem_euclid(total * 2.0);
    let mut phase = 0.0;
    for (length, written) in
        pen.dash.iter().zip(&lengths).cycle().take(lengths.len().saturating_mul(2))
    {
        if rest < *length {
            break;
        }
        rest -= length;
        phase += written;
    }
    (lengths, phase + on_grid(rest * scale))
}

fn count_of(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}
