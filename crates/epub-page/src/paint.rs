//! Painting a page (docs/plan-epub.md §7): what of a chapter lies on it, as large as it is asked for. Backgrounds and borders first,
//! then what keeps to itself, then lines, then what stands by itself.

mod borders;
mod letters;

use crate::flow::{Area, Down, Flow, Fragment, Line, Mark, Shift, Span};
use crate::fonts::{FontFiles, Fonts};
use crate::pages::{Page, Stand};
use crate::paragraph::{Letters, edge, is_drawn};
use crate::{Boxes, Inside, Picture, StyleId, Styled};
pub use letters::Outlines;
use mainsheet_css::{BackgroundSize, Colour, Direction, Meter, Paint as Said, Px, Size, Style};
use mainsheet_raster::{
    Brush, Budget, Clip, Exhausted, FillRule, Ink, Paint, Path, Pixmap, Point, Repeat, Rgb, Tiles,
    Transform, Within, fill, paint_with,
};

/// Where a page is painted, and how large.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// Pixels of the device for one of CSS's.
    pub scale: f64,
    /// Where what is on the page begins, in pixels of the device.
    pub left: f64,
    pub top: f64,
}

/// Where pictures come from: as they are decoded, for as long as they are kept.
pub trait Pictures {
    /// How many pixels across and down it has.
    fn size(&mut self, picture: &Picture) -> Option<(u32, u32)>;

    /// The picture, to be painted so many pixels wide and high: it may have fewer than [`Pictures::size`] says, if those are enough.
    fn get(
        &mut self,
        picture: &Picture,
        wanted: (u32, u32),
    ) -> Option<&mut mainsheet_raster::Picture>;
}

/// Paints the pages of a chapter.
#[derive(Debug)]
pub struct Painter<'a> {
    flow: &'a Flow,
    boxes: &'a Boxes,
    styled: &'a Styled,
    letters: Letters<'a>,
    outlines: Outlines,
}

/// What is painted of a chapter: a part of it, from one height to another.
#[derive(Debug, Clone, Copy)]
struct Window {
    page: Page,
    /// Not the page's own part, but the head of a table that goes on there.
    is_head: bool,
}

impl Window {
    fn ends(&self) -> (Down, Down) {
        match self.page.head.filter(|_| self.is_head) {
            Some(head) => head,
            None => (self.page.from, self.page.to),
        }
    }

    /// Whether a line or a picture is in it.
    fn shows(&self, top: Down, bottom: Down) -> bool {
        if self.is_head {
            let (from, to) = self.ends();
            from <= top && bottom <= to
        } else {
            self.page.shows(top, bottom)
        }
    }

    /// Whether anything of a background is in it.
    fn meets(&self, top: Down, bottom: Down) -> bool {
        let (from, to) = self.ends();
        top < to && bottom > from
    }
}

/// What everything is painted with.
struct Onto<'p> {
    pixmap: &'p mut Pixmap,
    pictures: &'p mut dyn Pictures,
    budget: &'p mut Budget,
    clip: Clip,
    window: Window,
    look: Look,
    /// Where the window begins on the device.
    top: f64,
}

/// Where a fragment is: how far right and down in the chapter, and how much smaller; and what takes its pixels to the device.
#[derive(Debug, Clone, Copy)]
struct Place {
    x: f64,
    stand: Stand,
    to_device: Transform,
}

fn pixels(down: Down) -> f64 {
    /// No chapter is higher, and an `f64` counts them exactly.
    const MOST: Down = 1 << 52;
    #[expect(clippy::as_conversions, clippy::cast_precision_loss, reason = "held to what is exact")]
    let parts = down.clamp(-MOST, MOST) as f64;
    parts / f64::from(Px::PARTS)
}

/// How much further right and down each of so many things is painted than it stands, all shifts that it is in taken together.
/// Nothing if there are none.
fn sums(
    shifts: &[Shift],
    part: impl Fn(&Shift) -> &std::ops::Range<usize>,
    count: usize,
    budget: &mut Budget,
) -> Result<Vec<(Down, Down)>, Exhausted> {
    let mut all: Vec<(Down, Down)> = Vec::new();
    if shifts.is_empty() {
        return Ok(all);
    }
    budget.spend_usize(shifts.len().saturating_add(count))?;
    all.try_reserve_exact(count).map_err(|_e| Exhausted)?;
    all.resize(count, (0, 0));
    // Where a shift begins it is added, and where it ends taken away: each thing then has the sum of all up to it.
    for shift in shifts {
        let (right, down) = (Down::from(shift.by.0.parts()), Down::from(shift.by.1.parts()));
        let range = part(shift);
        if range.is_empty() {
            continue;
        }
        if let Some(begin) = all.get_mut(range.start) {
            *begin = (begin.0.saturating_add(right), begin.1.saturating_add(down));
        }
        if let Some(end) = all.get_mut(range.end) {
            *end = (end.0.saturating_sub(right), end.1.saturating_sub(down));
        }
    }
    let mut sum: (Down, Down) = (0, 0);
    for one in &mut all {
        sum = (sum.0.saturating_add(one.0), sum.1.saturating_add(one.1));
        *one = sum;
    }
    Ok(all)
}

fn rgb(colour: Colour) -> Rgb {
    Rgb([colour.red, colour.green, colour.blue])
}

fn ink(colour: Colour) -> Ink {
    Ink { alpha: f64::from(colour.alpha) / f64::from(u8::MAX), ..Ink::PLAIN }
}

/// The colour that is meant by one that may be that of the text.
fn meant(said: Said, style: &Style) -> Colour {
    match said {
        Said::Text => style.color,
        Said::Is(colour) => colour,
    }
}

/// A rectangle in pixels: left, top, right, bottom.
type Sides = [f64; 4];

impl<'a> Painter<'a> {
    /// Goes on with the outlines that another painter of the same chapter read.
    #[must_use]
    pub fn with(self, outlines: Outlines) -> Self {
        Self { outlines, ..self }
    }

    /// The outlines it read, for the next page of the same chapter.
    #[must_use]
    pub fn into_outlines(self) -> Outlines {
        self.outlines
    }

    /// For the chapter of this flow, whose fonts these files are.
    #[must_use]
    pub fn new(flow: &'a Flow, boxes: &'a Boxes, styled: &'a Styled, files: &'a FontFiles) -> Self {
        let letters = Letters::new(Fonts::new(files));
        Self { flow, boxes, styled, letters, outlines: Outlines::default() }
    }

    /// Paints a page on a pixmap that is of one colour.
    ///
    /// # Errors
    /// [`Exhausted`] when the budget runs out; what was painted until then stays.
    pub fn page(
        &mut self,
        page: Page,
        look: Look,
        pixmap: &mut Pixmap,
        pictures: &mut dyn Pictures,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let ground = self.styled.style_of(self.boxes.ground());
        let colour = meant(ground.background_color, ground);
        if colour.alpha > 0 {
            let all = [0.0, 0.0, f64::from(pixmap.width()), f64::from(pixmap.height())];
            let paint = Paint { colour: rgb(colour), ink: ink(colour), clip: &Clip::none() };
            let rule = FillRule::NonZero;
            fill(pixmap, &rectangle(all), &Transform::IDENTITY, rule, &paint, budget)?;
        }
        let Some(root) = self.flow.root() else { return Ok(()) };
        let mut top = look.top;
        for is_head in [true, false] {
            if is_head && page.head.is_none() {
                continue;
            }
            let window = Window { page, is_head };
            let (from, to) = window.ends();
            let height = pixels(to.saturating_sub(from)) * look.scale;
            let (width, high) = (f64::from(pixmap.width()), pixmap.height());
            let mut part = Path::new();
            // (Whole pixels: what ends with the page is not to fade there.)
            part.rect(0.0, top.floor(), width, (top + height).ceil() - top.floor());
            let clip = Clip::none().intersect_shape(
                (pixmap.width(), high),
                &part,
                &Transform::IDENTITY,
                FillRule::NonZero,
                budget,
            )?;
            let mut onto = Onto {
                pixmap: &mut *pixmap,
                pictures: &mut *pictures,
                budget: &mut *budget,
                clip,
                window,
                look,
                top,
            };
            let stand = Stand { y: 0, by: 1.0 };
            self.fragment(root, onto.place(0.0, stand), &mut onto)?;
            top += height;
        }
        Ok(())
    }

    fn fragment(
        &mut self,
        fragment: &'a Fragment,
        place: Place,
        onto: &mut Onto<'_>,
    ) -> Result<(), Exhausted> {
        let Fragment { areas, inner, lines, marks, shifts, .. } = fragment;
        let count = areas.len().saturating_add(inner.len()).saturating_add(lines.len());
        // (All of a chapter is gone through for each page, and mostly passed over.)
        onto.budget.spend_usize(count.saturating_add(marks.len()).saturating_add(1))?;
        let budget = &mut *onto.budget;
        let of_areas = sums(shifts, |one| &one.areas, areas.len(), budget)?;
        let of_inner = sums(shifts, |one| &one.inner, inner.len(), budget)?;
        let of_lines = sums(shifts, |one| &one.lines, lines.len(), budget)?;
        let of_marks = sums(shifts, |one| &one.marks, marks.len(), budget)?;
        for (at, area) in areas.iter().enumerate() {
            self.area(area, place.moved(&of_areas, at), onto)?;
        }
        for (at, (x, top, id)) in inner.iter().enumerate() {
            let Some(inner) = self.flow.get(*id) else { continue };
            let place = place.moved(&of_inner, at);
            self.fragment(inner, place.within(*x, *top, inner), onto)?;
        }
        for (at, line) in lines.iter().enumerate() {
            let bottom = line.top.saturating_add(line.height.parts().into());
            if onto.window.shows(place.stand.down(line.top), place.stand.down(bottom)) {
                self.line(fragment, line, place.moved(&of_lines, at), onto)?;
            }
        }
        for (at, mark) in marks.iter().enumerate() {
            if onto.window.shows(place.stand.down(mark.top), place.stand.down(mark.bottom)) {
                self.mark(mark, place.moved(&of_marks, at), onto)?;
            }
        }
        for placed in &fragment.placed {
            let anchor = place.stand.down(placed.anchor);
            let (from, to) = onto.window.ends();
            if let Some(inner) = self.flow.get(placed.fragment)
                && (from..to.max(from.saturating_add(1))).contains(&anchor)
            {
                // (It is whole on the page that it belongs to.)
                let window = Window {
                    page: Page { from: Down::MIN, to: Down::MAX, after: Down::MIN, head: None },
                    is_head: false,
                };
                let window = std::mem::replace(&mut onto.window, window);
                let place = place.within(placed.x, placed.top, inner);
                let done = self.fragment(inner, place, onto);
                onto.window = window;
                done?;
            }
        }
        Ok(())
    }

    /// A box: its background and borders, or a picture.
    fn area(&mut self, area: &Area, place: Place, onto: &mut Onto<'_>) -> Result<(), Exhausted> {
        let Some(block) = self.boxes.get(area.of) else { return Ok(()) };
        let style = self.styled.style_of(block.style);
        let bottom = area.top.saturating_add(area.height);
        let (from, to) = (place.stand.down(area.top), place.stand.down(bottom));
        if block.is_nameless || !style.is_visible {
            return Ok(());
        }
        let sides = [
            area.x.pixels(),
            pixels(area.top),
            area.x.pixels() + area.width.pixels(),
            pixels(bottom),
        ];
        if let Inside::Picture(picture) = &block.inside {
            if onto.window.shows(from, to) {
                boxed(sides, style, [true; 4], place, onto)?;
                onto.picture(picture, inner(sides, style), place)?;
            }
            return Ok(());
        }
        if onto.window.meets(from, to) {
            if area.of == self.boxes.root() && block.style == self.boxes.ground() {
                // (Its background is painted.)
                return borders::paint(place.whole(sides), style, [true; 4], place, onto);
            }
            boxed(sides, style, [true; 4], place, onto)?;
        }
        Ok(())
    }

    fn line(
        &mut self,
        fragment: &Fragment,
        line: &Line,
        place: Place,
        onto: &mut Onto<'_>,
    ) -> Result<(), Exhausted> {
        let base = pixels(line.top) + line.base.pixels();
        let spans = fragment.spans.get(line.spans.clone()).unwrap_or_default();
        for span in spans {
            self.span(span, base, place, onto)?;
        }
        let stretches = fragment.stretches.get(line.stretches.clone()).unwrap_or_default();
        for stretch in stretches {
            let style = self.styled.style_of(stretch.style);
            if style.is_visible {
                let y = base - stretch.raise.pixels() + stretch.shift.1.pixels();
                let x = stretch.x.pixels() + stretch.shift.0.pixels();
                let text =
                    self.boxes.text(stretch.start, stretch.end.saturating_sub(stretch.start));
                self.stretch(stretch, text, style, (x, y), place, onto)?;
            }
        }
        // Lines at all letters of a block whose style wants them.
        if let Some(block) = self.boxes.get(line.of).filter(|block| !block.is_nameless)
            && let (Some(first), Some(last)) = (stretches.first(), stretches.last())
        {
            let ends = (first.x.pixels(), last.x.pixels() + last.width.pixels());
            self.decorated(block.style, ends, base, place, onto)?;
        }
        Ok(())
    }

    /// The background, the borders and the lines at the letters of an element in a line.
    fn span(
        &mut self,
        span: &Span,
        base: f64,
        place: Place,
        onto: &mut Onto<'_>,
    ) -> Result<(), Exhausted> {
        let style = self.styled.style_of(span.style);
        if !style.is_visible {
            return Ok(());
        }
        let base = base - span.raise.pixels() + span.shift.1.pixels();
        let left = span.x.pixels() + span.shift.0.pixels();
        let right = left + span.width.pixels();
        let heights = self.heights(span.style, onto.budget)?;
        let (above, below) = (edge_above(style), edge_below(style));
        let sides = [
            left,
            base - heights.above.pixels() - above,
            right,
            base + heights.below.pixels() + below,
        ];
        let (on_left, on_right) = if style.direction == Direction::Ltr {
            (span.begins, span.ends)
        } else {
            (span.ends, span.begins)
        };
        boxed(sides, style, [true, on_right, true, on_left], place, onto)?;
        self.decorated(span.style, (left, right), base, place, onto)
    }

    /// Lines under, over and through letters, as a style wants them for all that is in its element.
    fn decorated(
        &mut self,
        id: StyleId,
        (left, right): (f64, f64),
        base: f64,
        place: Place,
        onto: &mut Onto<'_>,
    ) -> Result<(), Exhausted> {
        let style = self.styled.style_of(id);
        let wants = style.text_decoration;
        if !(wants.under || wants.over || wants.through) {
            return Ok(());
        }
        let Some(rules) = self.rules(id, onto.budget)? else { return Ok(()) };
        let mut path = Path::new();
        let thick = (rules.thick * place.to_device.a).round().max(1.0);
        for (is_wanted, middle) in
            [(wants.under, rules.under), (wants.over, rules.over), (wants.through, rules.through)]
        {
            if is_wanted {
                let at = base - middle - rules.thick / 2.0;
                let [left, top, right, _] = place.whole([left, at, right, at]);
                path.rect(left, top, right - left, thick);
            }
        }
        let flat = Place { to_device: Transform::IDENTITY, ..place };
        onto.fill(&path, flat, style.color)
    }

    fn mark(&mut self, mark: &Mark, place: Place, onto: &mut Onto<'_>) -> Result<(), Exhausted> {
        let boxes = self.boxes;
        let Some(block) = boxes.get(mark.of) else { return Ok(()) };
        let style = self.styled.style_of(block.style);
        let Some(text) = block.mark.as_deref().filter(|_| style.is_visible) else { return Ok(()) };
        self.marked(text, block.style, (mark.x.pixels(), pixels(mark.base)), place, onto)
    }

    /// The fonts of a style; without work of their own, as all that is painted was laid out with them.
    fn list(&mut self, id: StyleId, budget: &mut Budget) -> Result<crate::FontsId, Exhausted> {
        let mut meter = Meter::new(budget.remaining());
        let list = self.letters.list(id, self.styled.style_of(id), &mut meter);
        budget.spend(meter.used())?;
        list.map_err(|_e| Exhausted)
    }
}

/// The background of a box and those of its borders that are there: above, right, below, left. Both on whole pixels.
fn boxed(
    sides: Sides,
    style: &Style,
    has: [bool; 4],
    place: Place,
    onto: &mut Onto<'_>,
) -> Result<(), Exhausted> {
    let sides = place.whole(sides);
    let background = meant(style.background_color, style);
    if background.alpha > 0 {
        let flat = Place { to_device: Transform::IDENTITY, ..place };
        onto.fill(&rectangle(sides), flat, background)?;
    }
    behind(sides, style, place.to_device.a, onto)?;
    borders::paint(sides, style, has, place, onto)
}

/// The picture behind a box, if its style has one. All in pixels of the device, of which `scale` make one of CSS's.
fn behind(
    [left, top, right, bottom]: Sides,
    style: &Style,
    scale: f64,
    onto: &mut Onto<'_>,
) -> Result<(), Exhausted> {
    let Some(address) = &style.background_image else { return Ok(()) };
    let picture = Picture::Styled(address.clone());
    let Some(own) = onto.pictures.size(&picture) else { return Ok(()) };
    let border = |kind, width: Px| if is_drawn(kind) { width.pixels() * scale } else { 0.0 };
    // It stands by what is within the borders, and is seen behind them too.
    let (x, y) = (
        left + border(style.border_left_style, style.border_left_width),
        top + border(style.border_top_style, style.border_top_width),
    );
    let across = right - border(style.border_right_style, style.border_right_width) - x;
    let down = bottom - border(style.border_bottom_style, style.border_bottom_width) - y;
    let (own_wide, own_high) = (f64::from(own.0.max(1)), f64::from(own.1.max(1)));
    // What a size is of a length of the device's pixels.
    let of = |size: Size, whole: f64| {
        let whole = Px::new(whole / scale);
        size.of(Some(whole)).map(|size| size.pixels() * scale)
    };
    let fits = |by: f64| (own_wide * by, own_high * by);
    let (wide, high) = match style.background_size {
        BackgroundSize::Cover => fits((across / own_wide).max(down / own_high)),
        BackgroundSize::Contain => fits((across / own_wide).min(down / own_high)),
        BackgroundSize::Is(width, height) => match (of(width, across), of(height, down)) {
            (Some(width), Some(height)) => (width, height),
            (Some(width), None) => fits(width / own_wide),
            (None, Some(height)) => fits(height / own_high),
            (None, None) => fits(scale),
        },
    };
    if wide < 1.0 || high < 1.0 {
        return Ok(());
    }
    let (at_x, at_y) = style.background_position;
    // (Percent are of what the picture leaves free: 50 stand for the middle.)
    let begin = |at: Size, free: f64| match at {
        Size::Percent(percent) => free * percent / 100.0,
        Size::Fixed(by) => by.pixels() * scale,
        Size::Auto => 0.0,
    };
    let (x, y) = (x + begin(at_x, across - wide), y + begin(at_y, down - high));
    let (goes_across, goes_down) = style.background_repeat;
    let part = [
        if goes_across { left } else { left.max(x) },
        if goes_down { top } else { top.max(y) },
        if goes_across { right } else { right.min(x + wide) },
        if goes_down { bottom } else { bottom.min(y + high) },
    ];
    if part[0] >= part[2] || part[1] >= part[3] {
        return Ok(());
    }
    let repeat = if goes_across || goes_down { Repeat::Tile } else { Repeat::None };
    let wanted = (whole_pixels(wide), whole_pixels(high));
    let Some(picture) = onto.pictures.get(&picture, wanted) else { return Ok(()) };
    let (viewbox, ctm) = (all_of(picture), Transform::IDENTITY);
    let tiles =
        Tiles::new(picture, viewbox, [x, y, wide, high], (repeat, false), &ctm, onto.budget)?;
    let path = rectangle(part);
    let within = Within::Fill { path: &path, ctm: &ctm, rule: FillRule::NonZero };
    let brush = (Brush::Tiles(&tiles), &ctm);
    paint_with(onto.pixmap, &within, brush, Ink::PLAIN, &onto.clip, onto.budget)
}

/// All of a picture, in its own pixels.
fn all_of(picture: &mainsheet_raster::Picture) -> [f64; 4] {
    let (width, height) = picture.size();
    [0.0, 0.0, f64::from(width), f64::from(height)]
}

/// So many pixels, the last one counted whole.
pub(crate) fn whole_pixels(length: f64) -> u32 {
    /// Longer than any side of a page.
    const MOST: f64 = 1e9;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "held to what fits; what is no number is nothing"
    )]
    let pixels = length.ceil().clamp(0.0, MOST) as u32;
    pixels
}

fn rectangle([left, top, right, bottom]: Sides) -> Path {
    let mut path = Path::new();
    path.rect(left, top, right - left, bottom - top);
    path
}

/// What stands above the letters of an element in a line: its padding and border.
fn edge_above(style: &Style) -> f64 {
    let border =
        if is_drawn(style.border_top_style) { style.border_top_width } else { Px::default() };
    style.padding_top.of(None).unwrap_or_default().pixels() + border.pixels()
}

fn edge_below(style: &Style) -> f64 {
    let border =
        if is_drawn(style.border_bottom_style) { style.border_bottom_width } else { Px::default() };
    style.padding_bottom.of(None).unwrap_or_default().pixels() + border.pixels()
}

/// What a box holds: itself without its borders and paddings.
fn inner([left, top, right, bottom]: Sides, style: &Style) -> Sides {
    // (Margins are not of the box: what `edge` has of them goes off again.)
    let margin = |size: mainsheet_css::Size| size.of(None).unwrap_or_default().pixels();
    [
        left + edge(style, true, None).pixels() - margin(style.margin_left),
        top + edge_above(style),
        right - edge(style, false, None).pixels() + margin(style.margin_right),
        bottom - edge_below(style),
    ]
}

impl Place {
    /// A rectangle in pixels of the device, each side on the nearest whole one.
    fn whole(self, [left, top, right, bottom]: Sides) -> Sides {
        let (from, to) = (Point::new(left, top), Point::new(right, bottom));
        let (from, to) = (self.to_device.apply(from), self.to_device.apply(to));
        [from.x.round(), from.y.round(), to.x.round(), to.y.round()]
    }

    /// Where a fragment is that stands in this one.
    fn within(self, x: Px, top: Down, inner: &Fragment) -> Self {
        let own = inner.smaller.unwrap_or(1.0);
        let stand = Stand { y: self.stand.down(top), by: self.stand.by * own };
        let to_device = Transform::new(own, 0.0, 0.0, own, x.pixels(), pixels(top));
        Self {
            x: self.x + x.pixels() * self.stand.by,
            stand,
            to_device: to_device.then(&self.to_device),
        }
    }

    /// The place of something with this number that is painted so much further right and down, in its own pixels.
    fn moved(self, by: &[(Down, Down)], at: usize) -> Self {
        let Some((right, down)) = by.get(at).map(|(right, down)| (pixels(*right), pixels(*down)))
        else {
            return self;
        };
        let to_device = Transform::new(1.0, 0.0, 0.0, 1.0, right, down).then(&self.to_device);
        Self { to_device, ..self }
    }
}

impl Onto<'_> {
    /// Where something of the chapter is on the device.
    fn place(&self, x: f64, stand: Stand) -> Place {
        let (from, _) = self.window.ends();
        let scale = self.look.scale;
        // (Of one that stands by itself, and so is in a window without an end, the page's own beginning counts.)
        let from = if from == Down::MIN { self.window.page.from } else { from };
        let y = pixels(stand.y.saturating_sub(from));
        let by = stand.by * scale;
        let to_device =
            Transform::new(by, 0.0, 0.0, by, self.look.left + x * scale, self.top + y * scale);
        Place { x, stand, to_device }
    }

    fn fill(&mut self, path: &Path, place: Place, colour: Colour) -> Result<(), Exhausted> {
        let paint = Paint { colour: rgb(colour), ink: ink(colour), clip: &self.clip };
        fill(self.pixmap, path, &place.to_device, FillRule::NonZero, &paint, self.budget)
    }

    /// A picture in its place; a grey box where there is none to be had.
    fn picture(&mut self, picture: &Picture, sides: Sides, place: Place) -> Result<(), Exhausted> {
        /// Light enough not to shout, and not to be taken for paper.
        const GREY: Colour = Colour { red: 0xCC, green: 0xCC, blue: 0xCC, alpha: u8::MAX };
        let [left, top, right, bottom] = sides;
        if right <= left || bottom <= top {
            return Ok(());
        }
        let [left, top, right, bottom] = place.whole(sides);
        // (Nothing that is there vanishes.)
        let (wide, high) = ((right - left).max(1.0), (bottom - top).max(1.0));
        let (path, ctm) = (rectangle([left, top, left + wide, top + high]), Transform::IDENTITY);
        let Some(picture) = self.pictures.get(picture, (whole_pixels(wide), whole_pixels(high)))
        else {
            return self.fill(&path, Place { to_device: ctm, ..place }, GREY);
        };
        let how = (Repeat::None, false);
        let viewport = [left, top, wide, high];
        let tiles = Tiles::new(picture, all_of(picture), viewport, how, &ctm, self.budget)?;
        let within = Within::Fill { path: &path, ctm: &ctm, rule: FillRule::NonZero };
        let brush = (Brush::Tiles(&tiles), &ctm);
        paint_with(self.pixmap, &within, brush, Ink::PLAIN, &self.clip, self.budget)
    }
}
