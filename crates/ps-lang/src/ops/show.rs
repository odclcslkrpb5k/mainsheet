//! Showing text (§5.3, §5.7, §8.1), a glyph at a time: what a program's own procedures draw or are asked in between runs
//! like everything else, on the machine's stack.

use mainsheet_font::Fuel;
use mainsheet_raster::{Path, Point, Transform};

use super::font::{entry, matrix};
use super::path::COPY;
use super::userpath;
use crate::error::Error;
use crate::fonts::{self, Built, Key, Shape};
use crate::graphics::{Building, Look};
use crate::machine::{Done, Frame, Halt, Machine};
use crate::object::{Access, DictId, NameId, Object, Part};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("show", |m| {
        let text = text(m)?;
        begin(m, Showing::of(text, What::Draw))
    }),
    ("ashow", |m| {
        let text = text(m)?;
        let [x, y] = m.pop_numbers()?;
        begin(m, Showing { extra: Point::new(x, y), ..Showing::of(text, What::Draw) })
    }),
    ("widthshow", |m| {
        let text = text(m)?;
        let wide = wide(m)?;
        begin(m, Showing { wide: Some(wide), ..Showing::of(text, What::Draw) })
    }),
    ("awidthshow", |m| {
        let text = text(m)?;
        let [x, y] = m.pop_numbers()?;
        let wide = wide(m)?;
        let extra = Point::new(x, y);
        begin(m, Showing { extra, wide: Some(wide), ..Showing::of(text, What::Draw) })
    }),
    ("kshow", |m| {
        let text = text(m)?;
        let between = m.pop_procedure()?;
        begin(m, Showing { between: Some(between), ..Showing::of(text, What::Draw) })
    }),
    ("xshow", |m| placed(m, true, false)),
    ("yshow", |m| placed(m, false, true)),
    ("xyshow", |m| placed(m, true, true)),
    ("glyphshow", |m| {
        let Object::Name { id, .. } = m.pop()? else { return Err(Error::TypeCheck.into()) };
        begin(m, Showing { name: Some(id), ..Showing::of(vec![0], What::Draw) })
    }),
    ("charpath", |m| {
        // Whether the outline is to be stroked matters only to a font that is made of lines.
        m.pop_bool()?;
        let text = text(m)?;
        begin(m, Showing::of(text, What::Path))
    }),
    ("stringwidth", |m| {
        let text = text(m)?;
        begin(m, Showing::of(text, What::Measure(Point::default())))
    }),
    ("cshow", |m| {
        let text = text(m)?;
        let each = m.pop_procedure()?;
        begin(m, Showing::of(text, What::Each(each)))
    }),
    ("setcachedevice", |m| {
        let [x, y, ..]: [f64; 6] = m.pop_numbers()?;
        keep(m, Point::new(x, y))
    }),
    ("setcachedevice2", |m| {
        // The last four are for text that runs downwards.
        let [x, y, ..]: [f64; 10] = m.pop_numbers()?;
        keep(m, Point::new(x, y))
    }),
    ("setcharwidth", |m| {
        let [x, y] = m.pop_numbers()?;
        let building = m.graphics.building.last_mut().ok_or(Error::Undefined)?;
        building.advance = Point::new(x, y);
        Ok(())
    }),
];

/// What is done with each glyph.
#[derive(Debug, Clone, Copy)]
enum What {
    Draw,
    /// Its outline is added to the path.
    Path,
    /// Its advance is added up.
    Measure(Point),
    /// The procedure is told its code and advance.
    Each(Part),
}

/// A text that is being shown.
#[derive(Debug)]
pub(crate) struct Showing {
    text: Vec<u8>,
    next: usize,
    /// For `glyphshow`: the glyph, whatever its code.
    name: Option<NameId>,
    what: What,
    /// What is added to each advance, in user space; and to that of one character.
    extra: Point,
    wide: Option<(u8, Point)>,
    /// What each advance is instead: with both numbers, or only the one along x or y.
    advances: Option<(Vec<f64>, bool, bool)>,
    /// The procedure that runs between two characters.
    between: Option<Part>,
    /// The font's own procedure is drawing the glyph; its advance is there when this comes on again.
    is_drawing: bool,
    /// The procedure between has run.
    is_after: bool,
}

impl Showing {
    fn of(text: Vec<u8>, what: What) -> Self {
        Self {
            text,
            next: 0,
            name: None,
            what,
            extra: Point::default(),
            wide: None,
            advances: None,
            between: None,
            is_drawing: false,
            is_after: false,
        }
    }

    /// The procedures it still has to run.
    pub(crate) fn holds(&self) -> Vec<Object> {
        let each = if let What::Each(body) = self.what { Some(body) } else { None };
        each.into_iter().chain(self.between).map(Object::array).collect()
    }
}

fn text(m: &mut Machine<'_>) -> Result<Vec<u8>, Halt> {
    let part = m.pop_string(Access::ReadOnly)?;
    m.charge(u64::from(part.len()))?;
    Ok(m.memory.bytes(part).to_vec())
}

/// `cx cy char`: the character that gets more room, and how much.
fn wide(m: &mut Machine<'_>) -> Result<(u8, Point), Error> {
    let code = m.pop_int()?;
    let [x, y] = m.pop_numbers()?;
    Ok((u8::try_from(code).map_err(|_e| Error::RangeCheck)?, Point::new(x, y)))
}

/// `xshow` and its like: the text, and a list of advances.
fn placed(m: &mut Machine<'_>, along_x: bool, along_y: bool) -> Done {
    let list = m.pop()?;
    let text = text(m)?;
    let advances = userpath::numbers(m, list)?;
    let each = if along_x && along_y { 2 } else { 1 };
    if advances.len() < text.len().saturating_mul(each) {
        return Err(Error::RangeCheck.into());
    }
    begin(
        m,
        Showing { advances: Some((advances, along_x, along_y)), ..Showing::of(text, What::Draw) },
    )
}

fn begin(m: &mut Machine<'_>, showing: Showing) -> Done {
    m.graphics.look.font.ok_or(Error::InvalidFont)?;
    if matches!(showing.what, What::Draw | What::Path) {
        m.graphics.current()?;
    }
    m.push_frame(Frame::Show(Box::new(showing)))
}

/// Units for a glyph besides what drawing it takes: the font's dictionaries are looked into some ten times.
const GLYPH: u64 = 1024;

/// One glyph further with the text whose frame this was.
pub(crate) fn step(m: &mut Machine<'_>, mut showing: Box<Showing>) -> Done {
    if std::mem::take(&mut showing.is_drawing) {
        let advance = m.graphics.built;
        return advanced(m, showing, advance);
    }
    m.charge(GLYPH)?;
    let Some(code) = showing.text.get(showing.next).copied() else {
        if let What::Measure(sum) = showing.what {
            m.push_point(sum)?;
        }
        return Ok(());
    };
    if let Some(body) = showing.between
        && showing.next > 0
        && !std::mem::replace(&mut showing.is_after, true)
    {
        let before = showing.text.get(showing.next.saturating_sub(1)).copied().unwrap_or(0);
        m.push(Object::Int(before.into()))?;
        m.push(Object::Int(code.into()))?;
        m.push_frame(Frame::Show(showing))?;
        return m.enter(body);
    }
    showing.is_after = false;
    let font = m.graphics.look.font.ok_or(Error::InvalidFont)?;
    let name = match showing.name {
        Some(name) => name,
        None => encoded(m, font, code)?,
    };
    let is_drawn = matches!(showing.what, What::Draw);
    match shape(m, font, code, name)? {
        Found::Shape(shape, number) => {
            let own = matrix(m, font)?;
            match showing.what {
                What::Draw => place(m, &shape, number, &own)?,
                What::Path => add_outline(m, &shape, number, &own)?,
                What::Measure(_) | What::Each(_) => {}
            }
            let advance = Transform { e: 0.0, f: 0.0, ..own }.apply(shape.advance);
            advanced(m, showing, advance)
        }
        Found::Procedure { body, key, number } => {
            showing.is_drawing = true;
            m.push_frame(Frame::Show(showing))?;
            build(m, font, (code, name), Building::new(number, key, is_drawn), body)
        }
    }
}

/// Goes on by `advance`, in user space, or by what the text says instead, and to the next glyph.
fn advanced(m: &mut Machine<'_>, mut showing: Box<Showing>, advance: Point) -> Done {
    let at = showing.next;
    let code = showing.text.get(at).copied().unwrap_or(0);
    let mut by = advance;
    if let Some((advances, along_x, along_y)) = &showing.advances {
        let of = |n: usize| advances.get(n).copied().unwrap_or(0.0);
        by = match (along_x, along_y) {
            (true, true) => {
                Point::new(of(at.saturating_mul(2)), of(at.saturating_mul(2).saturating_add(1)))
            }
            (true, false) => Point::new(of(at), 0.0),
            _ => Point::new(0.0, of(at)),
        };
    }
    by = by + showing.extra;
    if let Some((_, more)) = showing.wide.filter(|(wide, _)| *wide == code) {
        by = by + more;
    }
    showing.next = at.saturating_add(1);
    match &mut showing.what {
        What::Draw | What::Path => {
            let level = Transform { e: 0.0, f: 0.0, ..m.graphics.look.matrix };
            let to = m.graphics.current()? + level.apply(by);
            if !to.is_finite() {
                return Err(Error::LimitCheck.into());
            }
            if m.graphics.is_shared() {
                m.charge(super::path::segments(m.graphics.look.path.path()).saturating_mul(COPY))?;
            }
            m.graphics.change_path(|path| path.move_to(to))?;
        }
        What::Measure(sum) => *sum = *sum + by,
        What::Each(body) => {
            let body = *body;
            m.push(Object::Int(code.into()))?;
            m.push_point(by)?;
            m.push_frame(Frame::Show(showing))?;
            return m.enter(body);
        }
    }
    m.push_frame(Frame::Show(showing))
}

/// The name of the glyph that `code` stands for in `font`.
fn encoded(m: &mut Machine<'_>, font: DictId, code: u8) -> Result<NameId, Error> {
    let name = match entry(m, font, "Encoding")? {
        Some(Object::Array { part, .. }) => m.memory.item(part, code.into()),
        _ => None,
    };
    match name {
        Some(Object::Name { id, .. }) => Ok(id),
        _ => m.memory.name(b".notdef"),
    }
}

/// Where a glyph comes from.
enum Found {
    /// It is kept, of the font with that number.
    Shape(std::rc::Rc<Shape>, u32),
    /// The font's own procedure draws it.
    Procedure { body: Part, key: Key, number: u32 },
}

fn shape(m: &mut Machine<'_>, font: DictId, code: u8, name: NameId) -> Result<Found, Halt> {
    let Some(Object::Font(number)) = entry(m, font, "FID")? else {
        return Err(Error::InvalidFont.into());
    };
    let kind = entry(m, font, "FontType")?;
    if kind == Some(Object::Int(3)) {
        let by_name = entry(m, font, "BuildGlyph")?;
        let key = if by_name.is_some() { Key::Name(name) } else { Key::Code(code) };
        if let Some(shape) = m.fonts.shape(number, key) {
            return Ok(Found::Shape(shape, number));
        }
        let by_code = entry(m, font, "BuildChar")?;
        let Some(Object::Array { part, .. }) = by_name.or(by_code) else {
            return Err(Error::InvalidFont.into());
        };
        return Ok(Found::Procedure { body: part, key, number });
    }
    let key = Key::Name(name);
    if let Some(shape) = m.fonts.shape(number, key) {
        return Ok(Found::Shape(shape, number));
    }
    if kind != Some(Object::Int(1)) {
        return Err(Error::InvalidFont.into());
    }
    let shape = outline(m, font, number, code, name)?;
    Ok(Found::Shape(shape, number))
}

/// Draws glyph `name` of a Type 1 font, and keeps it.
fn outline(
    m: &mut Machine<'_>,
    font: DictId,
    number: u32,
    code: u8,
    name: NameId,
) -> Result<std::rc::Rc<Shape>, Halt> {
    let Some(Object::Dict { id: charstrings, .. }) = entry(m, font, "CharStrings")? else {
        return Err(Error::InvalidFont.into());
    };
    let units = m.fonts.units(number)?;
    let program = match m.memory.get(charstrings, Object::name(name)) {
        Some(program) => Some(program),
        None => entry(m, charstrings, ".notdef")?,
    };
    let private = match entry(m, font, "Private")? {
        Some(Object::Dict { id, .. }) => Some(id),
        _ => None,
    };
    let of_private = |m: &mut Machine<'_>, key: &str| match private {
        Some(private) => entry(m, private, key),
        None => Ok(None),
    };
    let text = fonts::character(m.memory.name_text(name), code);
    let most = m.work_left().min(fonts::MAX_WORK);
    let mut fuel = Fuel::new(most);
    let drawn = match program {
        Some(Object::Int(glyph)) => {
            let face = of_private(m, fonts::FACE_KEY)?;
            let Some(Object::Int(face)) = face else { return Err(Error::InvalidFont.into()) };
            let face = m.fonts.face(usize::try_from(face).unwrap_or(usize::MAX))?;
            let glyph = u16::try_from(glyph).map_err(|_e| Error::InvalidFont)?;
            fonts::drawn_from(&face, glyph, &units, text, &mut fuel)
        }
        Some(program) => {
            let subroutines = match of_private(m, "Subrs")? {
                Some(Object::Array { part, .. }) => Some(part),
                _ => None,
            };
            let skip = match of_private(m, "lenIV")? {
                Some(Object::Int(skip)) => usize::try_from(skip).ok(),
                // As every font has it that says nothing (Adobe Type 1 Font Format, §5.6).
                _ => Some(4),
            };
            let built = Built { memory: &m.memory, charstrings, subroutines, skip };
            fonts::drawn(&built, program, &units, text, &mut fuel)
        }
        None => Err(Error::InvalidFont),
    };
    m.charge(most.saturating_sub(fuel.remaining()))?;
    let (glyph, advance) = drawn?;
    Ok(m.fonts.keep(number, Key::Name(name), glyph, advance))
}

/// From units of a kept glyph of font `number`, whose matrix is `own` at this size, to dots: at the current point.
fn to_dots(m: &Machine<'_>, number: u32, own: &Transform) -> Result<Option<Transform>, Error> {
    let at = m.graphics.current()?;
    // A font that is flat shows nothing.
    let Some(back) = m.fonts.units(number)?.invert() else { return Ok(None) };
    let level = Transform { e: 0.0, f: 0.0, ..m.graphics.look.matrix };
    let to = back.then(own).then(&level);
    Ok(Some(Transform { e: to.e + at.x, f: to.f + at.y, ..to }))
}

/// Draws `shape` at the current point.
fn place(m: &mut Machine<'_>, shape: &Shape, number: u32, own: &Transform) -> Done {
    /// Units for each segment of a glyph, of which only the first on a page is written: they are charged for all.
    const SEGMENT: u64 = 8;
    let segments = u64::try_from(shape.glyph.cost()).unwrap_or(u64::MAX);
    let clip = u64::try_from(m.graphics.page.clip_cost(&m.graphics.look.clip)).unwrap_or(u64::MAX);
    m.charge(segments.saturating_mul(SEGMENT).saturating_add(clip.saturating_mul(128)))?;
    if let Some(to) = to_dots(m, number, own)? {
        m.graphics.show(shape, &to);
    }
    super::paint::found_room(m)
}

/// Adds the outline of `shape` to the path (`charpath`): a glyph that a procedure has drawn has none.
fn add_outline(m: &mut Machine<'_>, shape: &Shape, number: u32, own: &Transform) -> Done {
    use mainsheet_raster::Segment::{Close, CurveTo, LineTo, MoveTo};
    let mainsheet_ps_page::Drawing::Outline(outline) = &shape.glyph.drawing else { return Ok(()) };
    let Some(to) = to_dots(m, number, own)? else { return Ok(()) };
    m.charge(super::path::segments(outline).saturating_mul(COPY))?;
    let add = |path: &mut Path| {
        for segment in outline.segments() {
            match *segment {
                MoveTo(p) => path.move_to(to.apply(p)),
                LineTo(p) => path.line_to(to.apply(p)),
                CurveTo(a, b, c) => path.curve_to(to.apply(a), to.apply(b), to.apply(c)),
                Close => path.close(),
            }
        }
    };
    let at = m.graphics.current()?;
    m.graphics.change_path(add)?;
    // From where the glyph stands the next one is measured, and not from where its outline ends.
    Ok(m.graphics.change_path(|path| path.move_to(at))?)
}

// --- glyphs that a procedure draws ---

/// Fonts whose glyphs are drawn with text of their own, in each other.
const MAX_BUILDING: usize = 8;

/// Has `body` draw the glyph, in a graphics state of its own.
fn build(
    m: &mut Machine<'_>,
    font: DictId,
    (code, name): (u8, NameId),
    mut building: Building,
    body: Part,
) -> Done {
    if m.graphics.building.len() >= MAX_BUILDING {
        return Err(Error::LimitCheck.into());
    }
    let own = matrix(m, font)?;
    let at = m.graphics.current().unwrap_or_default();
    let level = Transform { e: 0.0, f: 0.0, ..m.graphics.look.matrix };
    let to = own.then(&level);
    building.own = own;
    let look = m.graphics.look.clone();
    building.save(look, m.graphics.depth());
    m.graphics.look.matrix = Transform { e: to.e + at.x, f: to.f + at.y, ..to };
    m.graphics.look.nowhere |= !building.is_drawn;
    m.graphics.new_path()?;
    let by_name = matches!(building.key, Key::Name(_));
    m.graphics.building.push(building);
    m.push_frame(Frame::Built)?;
    m.push(Object::dict(font))?;
    m.push(if by_name { Object::name(name) } else { Object::Int(code.into()) })?;
    m.enter(body)
}

/// `setcachedevice`: from here on the glyph is drawn to be kept, whatever text it is part of now.
fn keep(m: &mut Machine<'_>, advance: Point) -> Done {
    let units = {
        let building = m.graphics.building.last().ok_or(Error::Undefined)?;
        m.fonts.units(building.font)?
    };
    let is_free = !m.graphics.page.is_in_glyph() && !m.graphics.look.nowhere;
    let building = m.graphics.building.last_mut().ok_or(Error::Undefined)?;
    building.advance = advance;
    if is_free && !building.is_kept && units.invert().is_some() {
        building.is_kept = true;
        m.graphics.page.begin_glyph();
        m.graphics.look.matrix = units;
        m.graphics.look.clip = std::rc::Rc::default();
        m.graphics.new_path()?;
    }
    Ok(())
}

/// The font's procedure is through.
pub(crate) fn built(m: &mut Machine<'_>) -> Done {
    let Some(building) = m.graphics.building.pop() else { return Ok(()) };
    let operators = if building.is_kept { m.graphics.page.end_glyph() } else { Vec::new() };
    let Building { font, key, advance, own, is_kept, look, depth, .. } = building;
    m.graphics.come_back(look, depth);
    m.graphics.built = Transform { e: 0.0, f: 0.0, ..own }.apply(advance);
    if is_kept {
        let units = m.fonts.units(font)?;
        let text = match key {
            Key::Name(name) => fonts::character(m.memory.name_text(name), 0),
            Key::Code(code) => fonts::character(b"", code),
        };
        m.charge(u64::try_from(operators.len()).unwrap_or(u64::MAX) / 4)?;
        let glyph = mainsheet_ps_page::Glyph {
            drawing: mainsheet_ps_page::Drawing::Operators(operators),
            advance: fonts::along(&units, advance),
            text,
        };
        let shape = m.fonts.keep(font, key, glyph, advance);
        place(m, &shape, font, &own)?;
    }
    super::paint::found_room(m)
}

impl Building {
    fn save(&mut self, look: Look, depth: usize) {
        self.look = Some(look);
        self.depth = depth;
    }
}
