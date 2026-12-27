//! What a program draws with, and on: the graphics state (PostScript Language Reference, §4.2), the stack of those that
//! were saved, and the page.

use std::rc::Rc;

use mainsheet_ps_page::{
    Clip, ClipStep, Colour, Counted, DOTS, Described, Full, Ink, Ledger, Page, Paper, Pattern, Pen,
    Picture, Sheet, Turn,
};
use mainsheet_raster::{Path, Point, Transform};

use crate::error::Error;
use crate::fonts::{Key, Shape};
use crate::object::{DictId, Object};
use crate::ops::colour::Chosen;
use crate::ops::transfer::Curves;

/// The most graphics states saved by `gsave` and `save`, and clips by `clipsave` (docs/plan-postscript.md §5).
const MAX_SAVED: usize = 256;

/// Segments of all paths together, 56 bytes each: the current ones, those saved, and clips.
const MAX_SEGMENTS: usize = 1 << 20;

/// Bytes that the drawings of all patterns may take.
const MAX_TILED: usize = 32 << 20;

/// Objects that `gstate` made.
const MAX_STATES: usize = 1_000;

/// Dots to a point of 1/72 inch.
pub(crate) const SCALE: f64 = DOTS / 72.0;

/// Parameters that are kept for the program that asks, and have no effect on a screen; each with how many objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kept {
    Flat,
    Overprint,
    Smoothness,
    StrokeAdjust,
    /// Frequency, angle and spot function.
    Screen,
    /// The same for each of four colours.
    ColorScreen,
    Halftone,
    BlackGeneration,
    UndercolorRemoval,
    ColorRendering,
    /// What becomes of gray, or of each of four colours, before it is painted: the procedures, for the program that asks
    /// (`Look::curves` is what they come to).
    Transfer,
    ColorTransfer,
}

/// All of them, in the order in which a state holds their objects.
const KEPT: [(Kept, usize); 12] = [
    (Kept::Flat, 1),
    (Kept::Overprint, 1),
    (Kept::Smoothness, 1),
    (Kept::StrokeAdjust, 1),
    (Kept::Screen, 3),
    (Kept::ColorScreen, 12),
    (Kept::Halftone, 1),
    (Kept::BlackGeneration, 1),
    (Kept::UndercolorRemoval, 1),
    (Kept::ColorRendering, 1),
    (Kept::Transfer, 1),
    (Kept::ColorTransfer, 4),
];

/// How many objects those are: the sum of the counts above.
pub(crate) const KEPT_OBJECTS: usize = 28;

impl Kept {
    /// Where its objects are.
    pub(crate) fn places(self) -> std::ops::Range<usize> {
        let mut from = 0usize;
        for (kept, count) in KEPT {
            let to = from.saturating_add(count);
            if kept == self {
                return from..to;
            }
            from = to;
        }
        0..0
    }
}

/// A graphics state.
#[derive(Debug, Clone)]
pub(crate) struct Look {
    /// From user space to dots.
    pub(crate) matrix: Transform,
    pub(crate) path: Rc<Counted>,
    /// The box that `setbbox` set, in dots: left, bottom, right and top.
    pub(crate) bounds: Option<[f64; 4]>,
    pub(crate) clip: Clip,
    /// What `clipsave` saved.
    pub(crate) clips: Vec<Clip>,
    pub(crate) colour: Colour,
    /// What becomes of it before it is painted, if anything does.
    pub(crate) curves: Option<Rc<Curves>>,
    /// The colour space it was chosen in.
    pub(crate) space: Rc<Chosen>,
    pub(crate) pen: Pen,
    pub(crate) font: Option<DictId>,
    pub(crate) kept: Rc<[Object; KEPT_OBJECTS]>,
    /// The parameters of the page device, and what they come to.
    pub(crate) device: DictId,
    pub(crate) sheet: Sheet,
    /// After `nulldevice`: nothing is painted.
    pub(crate) nowhere: bool,
}

/// What `showpage` or the end of the program made: the page is on the paper until the program goes on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Finished {
    /// Its length in bytes.
    pub length: u64,
    pub sheet: Sheet,
}

/// A glyph that a font's own procedure is drawing (`ops/show.rs`).
#[derive(Debug)]
pub(crate) struct Building {
    /// The font's number, and which glyph of it.
    pub(crate) font: u32,
    pub(crate) key: Key,
    /// Whether it is to be seen, and not only measured.
    pub(crate) is_drawn: bool,
    /// The procedure has said `setcachedevice`: what it draws is the glyph, and kept.
    pub(crate) is_kept: bool,
    /// How far the next glyph is from it, in the font's own space.
    pub(crate) advance: Point,
    /// The font's matrix, at its size.
    pub(crate) own: Transform,
    /// The graphics state to come back to, and how many were saved by then.
    pub(crate) look: Option<Look>,
    pub(crate) depth: usize,
}

impl Building {
    pub(crate) fn new(font: u32, key: Key, is_drawn: bool) -> Self {
        let own = Transform::IDENTITY;
        Self {
            font,
            key,
            is_drawn,
            is_kept: false,
            advance: Point::default(),
            own,
            look: None,
            depth: 0,
        }
    }
}

/// What becomes of the drawing when the program goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    Fresh,
    GoesOn,
}

/// See the module.
#[derive(Debug)]
pub(crate) struct Graphics<'d> {
    pub(crate) look: Look,
    /// Saved states, each with the number of the `save` that made it, if it was one.
    saved: Vec<(Look, Option<u32>)>,
    /// What `gstate` made.
    pub(crate) states: Vec<Look>,
    pub(crate) page: Page<Box<dyn Paper + 'd>>,
    ledger: Ledger,
    /// Pages that were shown.
    pub(crate) shown: u32,
    /// The page's size is the document's own, as an EPS file's, and not the program's to set.
    is_fixed: bool,
    /// How pages that stand are turned.
    turn: Turn,
    /// The current path and its box, while one of an operand is in their place.
    pub(crate) aside: Option<(Rc<Counted>, Option<[f64; 4]>)>,
    /// Glyphs that procedures are drawing, one within the other; and the advance of the last one, in user space.
    pub(crate) building: Vec<Building>,
    /// The procedure of a transfer function has been asked for a value.
    pub(crate) curve_asked: bool,
    /// Patterns that were made, and the bytes of their drawings.
    pub(crate) patterns: Vec<Rc<Pattern>>,
    tiled: usize,
    pub(crate) built: Point,
    then: Option<Then>,
}

impl From<Full> for Error {
    /// Too many segments, for the program's paths are all that is counted where this is needed.
    fn from(_: Full) -> Self {
        Self::LimitCheck
    }
}

/// The matrix a page begins with: points become dots, from the lower left.
pub(crate) const DEFAULT_MATRIX: Transform = Transform::new(SCALE, 0.0, 0.0, SCALE, 0.0, 0.0);

/// The sides of `area`, in points, as a path in dots.
pub(crate) fn outline(area: [f64; 4]) -> Path {
    let [left, bottom, right, top] = area.map(|v| v * SCALE);
    let mut path = Path::new();
    path.rect(left, bottom, right - left, top - bottom);
    path
}

impl<'d> Graphics<'d> {
    pub(crate) fn new(
        paper: Box<dyn Paper + 'd>,
        sheet: Sheet,
        is_fixed: bool,
        device: DictId,
        kept: Rc<[Object; KEPT_OBJECTS]>,
    ) -> Result<Self, Error> {
        let ledger = Ledger::new(MAX_SEGMENTS);
        let look = Look {
            matrix: DEFAULT_MATRIX,
            path: Rc::new(Counted::new(Path::new(), &ledger)?),
            bounds: None,
            clip: Clip::default(),
            clips: Vec::new(),
            colour: Colour::Gray(0.0),
            curves: None,
            space: Rc::new(Chosen::of(Colour::Gray(0.0))),
            pen: Pen::default(),
            font: None,
            kept,
            device,
            sheet,
            nowhere: false,
        };
        let page = Page::new(paper);
        Ok(Self {
            look,
            saved: Vec::new(),
            states: Vec::new(),
            page,
            ledger,
            shown: 0,
            is_fixed,
            turn: sheet.turn,
            aside: None,
            building: Vec::new(),
            curve_asked: false,
            patterns: Vec::new(),
            tiled: 0,
            built: Point::default(),
            then: None,
        })
    }

    // --- states ---

    /// Whether one more state can be saved.
    pub(crate) fn has_room(&self) -> Result<(), Error> {
        if self.saved.len() < MAX_SAVED { Ok(()) } else { Err(Error::LimitCheck) }
    }

    /// `gsave`, or the part of `save` with that number.
    pub(crate) fn save(&mut self, by: Option<u32>) -> Result<(), Error> {
        self.has_room()?;
        self.saved.push((self.look.clone(), by));
        self.look.clips.clear();
        Ok(())
    }

    /// `grestore`: one that a `save` made stays.
    pub(crate) fn restore(&mut self) {
        match self.saved.last() {
            Some((look, Some(_))) => self.look = look.clone(),
            Some((_, None)) => {
                if let Some((look, _)) = self.saved.pop() {
                    self.look = look;
                }
            }
            None => {}
        }
    }

    /// `grestoreall`: back to what the last `save` made, or to the first.
    pub(crate) fn restore_all(&mut self) {
        while let Some((_, None)) = self.saved.last() {
            self.restore();
        }
        self.restore();
    }

    /// The part of `restore` to the `save` with that number.
    pub(crate) fn restore_to(&mut self, save: u32) {
        if let Some(at) = self.saved.iter().position(|(_, by)| *by == Some(save)) {
            self.saved.truncate(at.saturating_add(1));
            if let Some((look, _)) = self.saved.pop() {
                self.look = look;
            }
        }
    }

    /// How many states are saved.
    pub(crate) fn depth(&self) -> usize {
        self.saved.len()
    }

    /// Back to `look`, and to as many saved states as there were with it.
    pub(crate) fn come_back(&mut self, look: Option<Look>, depth: usize) {
        self.saved.truncate(depth);
        if let Some(look) = look {
            self.look = look;
        }
    }

    /// Gives up the glyph that a procedure was drawing, which has failed.
    pub(crate) fn abandon(&mut self) {
        if let Some(building) = self.building.pop() {
            if building.is_kept {
                self.page.end_glyph();
            }
            self.come_back(building.look, building.depth);
        }
    }

    pub(crate) fn save_clip(&mut self) -> Result<(), Error> {
        if self.look.clips.len() >= MAX_SAVED {
            return Err(Error::LimitCheck);
        }
        self.look.clips.push(Rc::clone(&self.look.clip));
        Ok(())
    }

    /// Notes the current state as one more object, whose number it is.
    pub(crate) fn note(&mut self) -> Result<u32, Error> {
        if self.states.len() >= MAX_STATES {
            return Err(Error::LimitCheck);
        }
        let number = u32::try_from(self.states.len()).map_err(|_e| Error::LimitCheck)?;
        self.states.push(self.look.clone());
        Ok(number)
    }

    /// `initgraphics`.
    pub(crate) fn reset(&mut self) -> Result<(), Error> {
        self.look.matrix = if self.look.nowhere { Transform::IDENTITY } else { DEFAULT_MATRIX };
        self.look.clip = Clip::default();
        self.set_colour(Colour::Gray(0.0));
        self.look.pen = Pen::default();
        self.new_path()
    }

    // --- the path ---

    pub(crate) fn new_path(&mut self) -> Result<(), Error> {
        self.look.bounds = None;
        self.set_path(Path::new())
    }

    pub(crate) fn set_path(&mut self, path: Path) -> Result<(), Error> {
        self.look.path = self.counted(path)?;
        Ok(())
    }

    pub(crate) fn counted(&self, path: Path) -> Result<Rc<Counted>, Error> {
        Ok(Rc::new(Counted::new(path, &self.ledger)?))
    }

    /// Whether the path is also a saved state's, and has to be copied before it is changed.
    pub(crate) fn is_shared(&self) -> bool {
        Rc::strong_count(&self.look.path) > 1
    }

    pub(crate) fn change_path(&mut self, with: impl FnOnce(&mut Path)) -> Result<(), Error> {
        if self.is_shared() {
            let copy = self.look.path.path().clone();
            self.set_path(copy)?;
        }
        if let Some(path) = Rc::get_mut(&mut self.look.path) {
            path.change(with)?;
        }
        Ok(())
    }

    /// Where the path is, in dots.
    pub(crate) fn current(&self) -> Result<Point, Error> {
        self.look.path.path().current().ok_or(Error::NoCurrentPoint)
    }

    // --- the clip ---

    /// Narrows the clip by the inside of `path`.
    pub(crate) fn clip_to(&mut self, path: Rc<Counted>, even_odd: bool) {
        let mut steps: Vec<Rc<ClipStep>> = self.look.clip.to_vec();
        steps.push(Rc::new(ClipStep { path, even_odd }));
        self.look.clip = Rc::new(steps);
    }

    // --- painting ---

    /// The colour as it is painted.
    fn painted(&self) -> Colour {
        let colour = self.look.colour;
        self.look.curves.as_ref().map_or(colour, |curves| curves.colour(colour))
    }

    /// Has the pattern that is the colour, if it is one, on the page.
    fn have_pattern(&mut self) {
        if let Colour::Pattern { number, .. } = self.look.colour
            && let Some(pattern) = usize::try_from(number).ok().and_then(|n| self.patterns.get(n))
        {
            self.page.pattern(number, pattern);
        }
    }

    /// Begins the drawing of a cell, in units of its own.
    pub(crate) fn begin_tile(&mut self, units: Transform, is_coloured: bool) -> Result<(), Error> {
        if is_coloured {
            self.page.begin_tile();
        } else {
            self.page.begin_glyph();
        }
        self.reset()?;
        self.look.matrix = units;
        self.look.nowhere = false;
        Ok(())
    }

    /// Whether what a shading holds has room beside the other patterns.
    pub(crate) fn has_room_for(&mut self, pattern: &Pattern) -> bool {
        if let Pattern::Shading(shading, _) = pattern {
            self.tiled = self.tiled.saturating_add(shading.cost());
        }
        self.tiled <= MAX_TILED
    }

    /// Notes the drawing of the pattern that was made last; whether there is room for it.
    pub(crate) fn keep_tile(&mut self, drawing: Vec<u8>) -> bool {
        self.tiled = self.tiled.saturating_add(drawing.len());
        let is_open =
            |p: &&mut Rc<Pattern>| matches!(p.as_ref(), Pattern::Tile(t) if t.drawing.is_empty());
        let last = self.patterns.iter_mut().rev().find(is_open);
        if let Some(Pattern::Tile(tile)) = last.and_then(Rc::get_mut) {
            tile.drawing = drawing;
        }
        self.tiled <= MAX_TILED
    }

    pub(crate) fn fill_shading(&mut self, shading: &Described) {
        if !self.look.nowhere {
            let ink = Ink { colour: self.painted(), clip: &self.look.clip };
            self.page.shade(shading, &self.look.matrix, ink);
        }
    }

    pub(crate) fn fill(&mut self, path: &Path, even_odd: bool) {
        self.have_pattern();
        if !self.look.nowhere {
            let ink = Ink { colour: self.painted(), clip: &self.look.clip };
            self.page.fill(path, even_odd, ink);
        }
    }

    pub(crate) fn stroke(&mut self, path: &Path, matrix: &Transform) {
        self.have_pattern();
        if !self.look.nowhere {
            let ink = Ink { colour: self.painted(), clip: &self.look.clip };
            self.page.stroke(path, &self.look.pen, matrix, ink);
        }
    }

    /// Chooses a colour of the device, and its space with it.
    pub(crate) fn set_colour(&mut self, colour: Colour) {
        self.look.colour = colour;
        self.look.space = Rc::new(Chosen::of(colour));
    }

    /// Begins an image, whose unit square `matrix` turns into dots: whether there is room for it.
    pub(crate) fn begin_image(&mut self, picture: &Picture, matrix: &Transform) -> bool {
        // Its samples have to be read all the same, and are passed over.
        if self.look.nowhere {
            return true;
        }
        self.have_pattern();
        let ink = Ink { colour: self.painted(), clip: &self.look.clip };
        self.page.begin_image(picture, matrix, ink)
    }

    pub(crate) fn show(&mut self, shape: &Shape, matrix: &Transform) {
        self.have_pattern();
        if !self.look.nowhere {
            let ink = Ink { colour: self.painted(), clip: &self.look.clip };
            self.page.show(shape.id, &shape.glyph, crate::fonts::EM, matrix, ink);
        }
    }

    // --- pages ---

    /// Makes a page of what was drawn; the drawing goes on on the next one if it `stays`. [`Graphics::go_on`] comes
    /// before anything else is drawn.
    pub(crate) fn finish(&mut self, stays: bool) -> Result<Finished, Full> {
        self.then = Some(if stays { Then::GoesOn } else { Then::Fresh });
        self.shown = self.shown.saturating_add(1);
        let mut sheet = self.look.sheet;
        // That a page is to be read lying does not say which way it lies: its text does.
        if sheet.turn != Turn::None {
            sheet.turn = self.page.reading().unwrap_or(sheet.turn);
        }
        Ok(Finished { length: self.page.finish(&sheet)?, sheet })
    }

    /// Clears the paper after a page was made of it.
    pub(crate) fn go_on(&mut self) {
        match self.then.take() {
            Some(Then::Fresh) => self.page.begin(),
            Some(Then::GoesOn) => self.page.go_on(),
            None => {}
        }
    }

    /// Has pages be of this size, if that is the program's to say. One that stands is turned if the document's comments
    /// say that it is to be read lying.
    pub(crate) fn set_size(&mut self, width: f64, height: f64) {
        if !self.is_fixed {
            let turn = if width < height { self.turn } else { Turn::None };
            self.look.sheet = Sheet { area: [0.0, 0.0, width, height], turn };
        }
    }
}
