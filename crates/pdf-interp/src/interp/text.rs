//! Text (ISO 32000-2 §9): the text state and text object, the operators that set them, and
//! showing text, glyph by glyph, in the eight rendering modes.
//!
//! Each glyph's outline is read once per font (and kept), placed by the text rendering matrix
//! into user space, and filled or stroked with the graphics state's colours, opacity and
//! stroke style, so a stroked glyph's line width is in user space as for any path. Modes 4–7
//! also add the glyph to a clip path, applied when the text object ends.

use std::rc::Rc;

use mainsheet_font::{Fuel, Op, Outline, Point as FontPoint};
use mainsheet_pdf_syntax::{Dict, Name, Object, Ref};
use mainsheet_raster::{Exhausted, FillRule, Path, Point, Transform};

use super::{Interp, MAX_PATH_SEGMENTS, numbers};
use crate::features::Feature;
use crate::fonts::{Downwards, LoadedFont};
use crate::reading::Letter;
use crate::resources::Resources;

/// What showing one glyph costs beyond what the raster core charges for its segments, cells
/// and pixels: placing it (a path built from the cached outline), its matrix, and the fixed
/// setup of a fill (a rasterizer, a sort, spans), which for a glyph of a few pixels outweighs
/// the rest. Measured with the budget-honesty test (tests/scaling.rs, "text") in a release
/// build: about 4 µs a glyph at 12 pt.
const GLYPH_COST: u64 = 1024;

/// What reading one glyph costs, where nothing is painted: looking up what it says, and placing it.
const READ_COST: u64 = 128;

/// What reading a font dictionary costs beyond decoding its program (which the document's meter
/// charges): parsing the program's tables and choosing a glyph for each of 256 codes through
/// its character map. Measured ("many fonts"): about 26 µs a font in a release build.
const FONT_COST: u64 = 8192;

/// Type 3 glyphs nested in Type 3 glyphs (a glyph procedure may show text): a font whose glyph
/// shows itself stops here.
const MAX_TYPE3_DEPTH: u32 = 4;

/// Most fuel one glyph's outline may take, whatever the page has left: a glyph is a few hundred
/// points; this bounds a hostile one well below a page's budget.
const GLYPH_FUEL: u64 = 1 << 20;

/// The text state (§9.3): part of the graphics state, saved and restored with it.
#[derive(Debug, Clone)]
pub(super) struct TextState {
    char_spacing: f64,
    word_spacing: f64,
    /// Horizontal scaling, as a factor (Tz 100 is 1).
    scale: f64,
    leading: f64,
    font: Option<Rc<LoadedFont>>,
    size: f64,
    render: i64,
    rise: f64,
}

impl Default for TextState {
    fn default() -> Self {
        Self {
            char_spacing: 0.0,
            word_spacing: 0.0,
            scale: 1.0,
            leading: 0.0,
            font: None,
            size: 0.0,
            render: 0,
            rise: 0.0,
        }
    }
}

/// The text object (§9.4): its matrices, and the glyphs collected for a clip.
#[derive(Debug, Clone)]
pub(super) struct TextObject {
    matrix: Transform,
    line: Transform,
    clip: Option<Path>,
}

impl Default for TextObject {
    fn default() -> Self {
        Self { matrix: Transform::IDENTITY, line: Transform::IDENTITY, clip: None }
    }
}

fn translation(x: f64, y: f64) -> Transform {
    Transform::new(1.0, 0.0, 0.0, 1.0, x, y)
}

/// `v` if it is finite, else `None`.
fn finite(v: f64) -> Option<f64> {
    v.is_finite().then_some(v)
}

/// `outline` (font units) placed by `at` into a path.
fn place(outline: &Outline, at: &Transform) -> Path {
    let p = |q: &FontPoint| at.apply(Point::new(q.x, q.y));
    let mut path = Path::new();
    let mut current = Point::new(0.0, 0.0);
    for op in &outline.ops {
        match op {
            Op::MoveTo(q) => {
                current = p(q);
                path.move_to(current);
            }
            Op::LineTo(q) => {
                current = p(q);
                path.line_to(current);
            }
            Op::QuadTo(c, q) => {
                // A quadratic as the cubic that traces it: controls two thirds of the way from
                // each end towards the quadratic's control point.
                let (c, end) = (p(c), p(q));
                let toward = |from: Point| {
                    Point::new(
                        from.x + (c.x - from.x) * (2.0 / 3.0),
                        from.y + (c.y - from.y) * (2.0 / 3.0),
                    )
                };
                let (c1, c2) = (toward(current), toward(end));
                path.curve_to(c1, c2, end);
                current = end;
            }
            Op::CurveTo(a, b, q) => {
                current = p(q);
                path.curve_to(p(a), p(b), current);
            }
            Op::Close => path.close(),
        }
    }
    path
}

/// `extra` appended to `path`.
fn append(path: &mut Path, extra: &Path) {
    use mainsheet_raster::Segment;
    for segment in extra.segments() {
        match *segment {
            Segment::MoveTo(p) => path.move_to(p),
            Segment::LineTo(p) => path.line_to(p),
            Segment::CurveTo(a, b, p) => path.curve_to(a, b, p),
            Segment::Close => path.close(),
        }
    }
}

impl Interp<'_, '_, '_> {
    /// The text operators: state, positioning and showing.
    pub(super) fn text_operator(
        &mut self,
        operator: &[u8],
        o: &[Object],
        resources: &Rc<Resources>,
    ) -> Result<(), Exhausted> {
        let t = &mut self.gs.text;
        match operator {
            b"BT" => self.text = TextObject::default(),
            b"ET" => return self.end_text(),
            b"Tc" => {
                t.char_spacing =
                    numbers::<1>(o).and_then(|[v]| finite(v)).unwrap_or(t.char_spacing);
            }
            b"Tw" => {
                t.word_spacing =
                    numbers::<1>(o).and_then(|[v]| finite(v)).unwrap_or(t.word_spacing);
            }
            b"Tz" => t.scale = numbers::<1>(o).and_then(|[v]| finite(v / 100.0)).unwrap_or(t.scale),
            b"TL" => t.leading = numbers::<1>(o).and_then(|[v]| finite(v)).unwrap_or(t.leading),
            b"Ts" => t.rise = numbers::<1>(o).and_then(|[v]| finite(v)).unwrap_or(t.rise),
            b"Tr" => {
                if let Some(mode) =
                    o.last().and_then(Object::as_int).filter(|m| (0..=7).contains(m))
                {
                    t.render = mode;
                }
            }
            b"Tf" => {
                let size = o.last().and_then(Object::as_number).and_then(finite);
                let name = o.len().checked_sub(2).and_then(|i| o.get(i)).and_then(Object::as_name);
                if let (Some(size), Some(name)) = (size, name) {
                    let font = self.font_named(name, resources)?;
                    self.gs.text.font = font;
                    self.gs.text.size = size;
                }
            }
            b"Td" => {
                if let Some([x, y]) = numbers::<2>(o) {
                    self.move_line(x, y);
                }
            }
            b"TD" => {
                if let Some([x, y]) = numbers::<2>(o) {
                    t.leading = -y;
                    self.move_line(x, y);
                }
            }
            b"T*" => self.next_line(),
            b"Tm" => {
                if let Some([a, b, c, d, e, f]) = numbers::<6>(o) {
                    let m = Transform::new(a, b, c, d, e, f);
                    if m.is_finite() {
                        self.text.matrix = m;
                        self.text.line = m;
                    }
                }
            }
            b"Tj" => {
                if let Some(s) = o.last().and_then(Object::as_string) {
                    self.show(s, resources)?;
                }
            }
            b"'" => {
                self.next_line();
                if let Some(s) = o.last().and_then(Object::as_string) {
                    self.show(s, resources)?;
                }
            }
            b"\"" => {
                if let Some([aw, ac]) = o.get(..2).and_then(numbers::<2>) {
                    t.word_spacing = finite(aw).unwrap_or(t.word_spacing);
                    t.char_spacing = finite(ac).unwrap_or(t.char_spacing);
                }
                self.next_line();
                if let Some(s) = o.last().and_then(Object::as_string) {
                    self.show(s, resources)?;
                }
            }
            b"TJ" => {
                if let Some(items) = o.last().and_then(Object::as_array) {
                    for item in items {
                        if let Some(s) = item.as_string() {
                            self.show(s, resources)?;
                        } else if let Some(n) = item.as_number().and_then(finite) {
                            let t = &self.gs.text;
                            let by = -n / 1000.0 * t.size;
                            // Code 0 stands for any: all of a font's are written the same way.
                            let down = t.font.as_ref().is_some_and(|f| f.downwards(0).is_some());
                            let by = if down {
                                translation(0.0, by)
                            } else {
                                translation(by * t.scale, 0.0)
                            };
                            self.text.matrix = by.then(&self.text.matrix);
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn move_line(&mut self, x: f64, y: f64) {
        let line = translation(x, y).then(&self.text.line);
        if line.is_finite() {
            self.text.line = line;
            self.text.matrix = line;
        }
    }

    fn next_line(&mut self) {
        let leading = self.gs.text.leading;
        self.move_line(0.0, -leading);
    }

    /// The font for text whose own the document does not have: Helvetica, as `PDFium`.
    fn usual_font(&mut self) -> Result<Option<Rc<LoadedFont>>, Exhausted> {
        if self.usual_font.is_none() {
            self.budget.spend(FONT_COST)?;
            let entries: [(&[u8], &[u8]); 3] = [
                (b"Subtype", b"Type1"),
                (b"BaseFont", b"Helvetica"),
                (b"Encoding", b"WinAnsiEncoding"),
            ];
            let name = |n: &[u8]| Name(n.to_vec());
            let dict = entries.map(|(key, value)| (name(key), Object::Name(name(value))));
            let dict = Dict(dict.to_vec());
            let font = LoadedFont::load(self.doc, &self.programs, &dict);
            let font = if self.reading.is_some() {
                font.meaning_read(self.doc, &self.programs, &dict)
            } else {
                font
            };
            self.usual_font = Some(Rc::new(font));
        }
        Ok(self.usual_font.clone())
    }

    /// The font resource `name`, read once per font object.
    fn font_named(
        &mut self,
        name: &[u8],
        resources: &Resources,
    ) -> Result<Option<Rc<LoadedFont>>, Exhausted> {
        let Some(object) = resources.font(name).cloned() else { return self.usual_font() };
        let key =
            if let Object::Ref(r) = object { r } else { Ref { num: 0, generation: u16::MAX } };
        if let Some(found) = self.fonts.get(&key) {
            return Ok(found.clone());
        }
        self.budget.spend(FONT_COST)?;
        let Ok(Object::Dict(dict)) = self.doc.resolve(&object) else { return self.usual_font() };
        let before = (self.programs.decoded.get(), self.programs.worked.get());
        let font = match dict.name(b"Subtype") {
            Some(b"Type1" | b"TrueType" | b"MMType1") => {
                Some(LoadedFont::load(self.doc, &self.programs, &dict))
            }
            Some(b"Type0") => LoadedFont::load_composite(self.doc, &self.programs, &dict),
            Some(b"Type3") => LoadedFont::load_type3(self.doc, &dict),
            _ => None,
        };
        let font = if self.reading.is_some() {
            font.map(|f| f.meaning_read(self.doc, &self.programs, &dict))
        } else {
            font
        };
        let font = font.map(Rc::new);
        // Program bytes decoded for this font, charged as content is: a unit per 64 bytes.
        self.budget.spend_usize(self.programs.decoded.get().saturating_sub(before.0) / 64)?;
        self.budget.spend(self.programs.worked.get().saturating_sub(before.1))?;
        if key.generation != u16::MAX {
            self.fonts.insert(key, font.clone());
        }
        Ok(font)
    }

    /// Shows `string` with the current font: its codes split as the font says (a byte each for
    /// simple fonts, by the `CMap` for composite ones), one glyph each.
    fn show(&mut self, string: &[u8], resources: &Rc<Resources>) -> Result<(), Exhausted> {
        let t = self.gs.text.clone();
        let Some(font) = t.font.as_ref() else {
            if !string.is_empty() {
                self.features.add(Feature::Text);
            }
            return Ok(());
        };
        for f in font.features.iter() {
            self.features.add(f);
        }
        // Glyph space to text space (the font matrix, then size, scaling and rise: §9.4.4).
        let [ma, mb, mc, md, me, mf] = font.matrix();
        let glyph = Transform::new(ma, mb, mc, md, me, mf).then(&Transform::new(
            t.size * t.scale,
            0.0,
            0.0,
            t.size,
            0.0,
            t.rise,
        ));
        if t.render >= 4 && !string.is_empty() && self.reading.is_none() {
            self.text.clip.get_or_insert_with(Path::new);
        }
        let mut rest = string;
        while !rest.is_empty() {
            let (code, len) = font.next_code(rest);
            rest = rest.get(len..).unwrap_or_default();
            self.budget.spend(if self.reading.is_some() { READ_COST } else { GLYPH_COST })?;
            let hidden = self.marks.hidden_from.is_some();
            let downwards = font.downwards(code);
            if t.render != 3 && self.reading.is_none() && !hidden {
                let mut at = glyph.then(&self.text.matrix);
                if let Some(Downwards { from: (x, y), .. }) = downwards {
                    let (x, y) = (-x / 1000.0 * t.size * t.scale, -y / 1000.0 * t.size);
                    at = glyph.then(&translation(x, y)).then(&self.text.matrix);
                }
                if let Some((proc, font_resources)) = font.type3(code) {
                    self.draw_type3(proc, font_resources, &at, resources)?;
                } else {
                    self.draw_glyph(font, code, &at, t.render)?;
                }
            }
            let w0 = font.width(code) / 1000.0;
            // Word spacing applies to the one-byte code 32 only (§9.3.3).
            let word = if code == 32 && len == 1 { t.word_spacing } else { 0.0 };
            let spacing = t.char_spacing + word;
            // How far the glyph itself goes, and to where the next begins (§9.4.4).
            let (own, whole) = if let Some(Downwards { along, .. }) = downwards {
                let along = along / 1000.0 * t.size;
                (Point::new(0.0, along), Point::new(0.0, along + spacing))
            } else {
                let along = w0 * t.size;
                let across = |along: f64| Point::new(along * t.scale, 0.0);
                (across(along), across(along + spacing))
            };
            if let (Some(reader), Some(meaning), false) = (&mut self.reading, &font.meaning, hidden)
            {
                let place = self.text.matrix.then(&self.gs.ctm);
                // Written downwards, a letter reaches to both sides of the line.
                let (low, high) = if downwards.is_some() { (-0.5, 0.5) } else { meaning.reach };
                let above = |part: f64| {
                    let part = part * t.size;
                    place.apply(match downwards {
                        Some(_) => Point::new(part * t.scale, t.rise),
                        None => Point::new(0.0, t.rise + part),
                    })
                };
                let at = above(0.0);
                let along = place.apply(Point::new(own.x, t.rise + own.y)) - at;
                let (low, high) = (above(low), above(high));
                let size = (above(meaning.scale) - at).length();
                reader.glyph(
                    &font.letters(meaning, code),
                    Letter { says: ' ', at, along, low, high, size },
                );
            }
            let next = translation(whole.x, whole.y).then(&self.text.matrix);
            if next.is_finite() {
                self.text.matrix = next;
            }
        }
        Ok(())
    }

    fn draw_glyph(
        &mut self,
        font: &LoadedFont,
        code: u32,
        at: &Transform,
        mode: i64,
    ) -> Result<(), Exhausted> {
        let allowance = self.budget.remaining().min(GLYPH_FUEL);
        let mut fuel = Fuel::new(allowance);
        let outline = font.outline(code, &mut fuel, &mut self.cache_room);
        self.budget.spend(allowance.saturating_sub(fuel.remaining()))?;
        let Some(outline) = outline else {
            if font.lacks(code) {
                self.features.add(Feature::FontMissing);
            }
            return Ok(());
        };
        if outline.ops.is_empty() || !at.is_finite() {
            return Ok(());
        }
        self.budget.spend_usize(outline.ops.len())?;
        let path = place(&outline, at);
        let fill = matches!(mode, 0 | 2 | 4 | 6).then_some(FillRule::NonZero);
        let stroke = matches!(mode, 1 | 2 | 5 | 6);
        self.paint_path(&path, fill, stroke)?;
        if mode >= 4 {
            // The text clip is a path like any other: the same segment cap.
            let clip = self.text.clip.get_or_insert_with(Path::new);
            if clip.len().saturating_add(path.len()) > MAX_PATH_SEGMENTS {
                return Err(Exhausted);
            }
            append(clip, &path);
        }
        Ok(())
    }

    /// Draws a Type 3 glyph: its procedure run as content under `at` (glyph space to user space),
    /// with the font's resources (or the page's), everything it changes put back after.
    fn draw_type3(
        &mut self,
        proc: Option<&Object>,
        font_resources: Option<&Object>,
        at: &Transform,
        outer: &Rc<Resources>,
    ) -> Result<(), Exhausted> {
        let Some(proc) = proc else { return Ok(()) };
        if self.type3_depth >= MAX_TYPE3_DEPTH {
            self.features.add(Feature::Damaged);
            return Ok(());
        }
        let key = if let Object::Ref(r) = proc { Some(*r) } else { None };
        let data = if let Some(d) = key.and_then(|k| self.glyph_procs.get(&k)) {
            Rc::clone(d)
        } else {
            let Ok(Object::Stream(s)) = self.doc.resolve(proc) else { return Ok(()) };
            let decoded = self.doc.stream_data(&s).data;
            // Decoded bytes are metered as content streams are: one unit per 64 bytes.
            self.budget.spend_usize(decoded.len() / 64)?;
            let d = Rc::new(decoded);
            if let Some(k) = key {
                self.glyph_procs.insert(k, Rc::clone(&d));
            }
            d
        };
        let resources = match font_resources {
            Some(Object::Ref(r)) if let Some(found) = self.glyph_resources.get(r) => {
                Rc::clone(found)
            }
            Some(object) => {
                let made = Rc::new(Resources::new(self.doc, Some(object), &mut self.budget)?);
                if let Object::Ref(r) = object {
                    self.glyph_resources.insert(*r, Rc::clone(&made));
                }
                made
            }
            None => Rc::clone(outer),
        };
        self.budget.spend(GLYPH_COST)?;
        let saved = (
            self.gs.clone(),
            std::mem::take(&mut self.path),
            self.pending_clip.take(),
            self.text.clone(),
        );
        let depth = self.stack.len();
        let uncolored = self.uncolored;
        // Each glyph is coloured until its own d1 says otherwise (a d0 glyph shown inside a d1
        // glyph sets its own colours).
        self.uncolored = false;
        self.gs.ctm = at.then(&self.gs.ctm);
        self.type3_depth = self.type3_depth.saturating_add(1);
        let result = self.run(&data, &resources);
        self.type3_depth = self.type3_depth.saturating_sub(1);
        self.uncolored = uncolored;
        self.stack.truncate(depth);
        (self.gs, self.path, self.pending_clip, self.text) = saved;
        result
    }

    /// Ends the text object: glyphs shown in a clipping mode clip what follows.
    fn end_text(&mut self) -> Result<(), Exhausted> {
        // One that no glyph has a shape in lets nothing through.
        if let Some(clip) = self.text.clip.take() {
            let (w, h) = self.pixmap.reach();
            let (old, ctm, rule) = (&self.gs.clip, &self.gs.ctm, FillRule::NonZero);
            let clip = old.intersect_path(w, h, &clip, ctm, rule, &mut self.budget)?;
            self.gs.clip_to(clip);
        }
        Ok(())
    }
}
