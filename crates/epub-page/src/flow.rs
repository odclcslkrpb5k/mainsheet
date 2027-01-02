//! Where everything goes (docs/plan-epub.md §6): blocks below each other, lines in them, and what floats beside them. Each box is
//! laid out once, at one width.
//!
//! What keeps to itself (a float, a box in a line, a cell) is a [`Fragment`] of its own, with places that count from its own top
//! left corner. So nothing that is placed is ever moved.

mod columns;
mod floats;
mod lines;
mod tables;
mod widths;

use crate::fonts::{FontFiles, Fonts, Used};
use crate::paragraph::{FINE, Letters, Measure, border_left, border_right, is_drawn};
use crate::{BoxId, Boxes, Error, Inside, Picture, StyleId, Styled, push, spend};
use floats::Floats;
use lines::Metric;
use mainsheet_css::{Clear, Direction, Em, Float, Meter, Position, Px, Size, Style, TextAlign};
use std::collections::BTreeMap;
use widths::Widths;

/// The smallest that a table is made to fit on its page: letters of 12 points then have 7.
const SMALLEST: f64 = 0.6;
/// Units of work for a box, once it is known what is in it.
const BOX_WORK: u64 = 400;

/// A height, or a place down a chapter, in parts of a [`Px`]. Chapters are longer than any one length may be.
pub type Down = i64;

/// A part of a [`Flow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FragmentId(u32);

/// Letters in one font, style and direction, side by side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stretch {
    pub style: StyleId,
    pub font: Used,
    /// Smaller than the style's for capitals that stand for small letters.
    pub size: Em,
    pub script: [u8; 4],
    pub is_small: bool,
    /// Odd if it goes from right to left.
    pub level: u8,
    /// Which bytes of the boxes' text.
    pub start: u32,
    pub end: u32,
    /// From the fragment's left.
    pub x: Px,
    pub width: Px,
    /// How much higher than the line's own baseline it stands.
    pub raise: Px,
    /// Where it is painted instead: to the right, and down.
    pub shift: (Px, Px),
    /// What each space in it is wider, to fill the line.
    pub wider: Px,
    /// The line ends with a hyphen that is only there for that.
    pub has_hyphen: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// The box whose line it is.
    pub of: BoxId,
    pub top: Down,
    pub height: Px,
    /// Where its letters stand, from its top.
    pub base: Px,
    /// Its stretches, from left to right.
    pub stretches: std::ops::Range<usize>,
    pub spans: std::ops::Range<usize>,
}

/// A box with a background and borders, or a picture: all but its margins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub of: BoxId,
    pub x: Px,
    pub top: Down,
    pub width: Px,
    pub height: Down,
}

/// An element in a line that is seen itself, by its background or its borders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub style: StyleId,
    pub x: Px,
    pub width: Px,
    /// How much higher than the line's own baseline it stands.
    pub raise: Px,
    /// Whether it begins in this line, and ends in it: there it has its borders and paddings.
    pub begins: bool,
    pub ends: bool,
    /// Where it is painted instead: to the right, and down.
    pub shift: (Px, Px),
}

/// An item's mark or number, beside its first line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    /// The item, whose [`mark`](crate::Block::mark) it is.
    pub of: BoxId,
    /// Where what is in the item begins: the mark ends before that, or begins behind it if the text goes from right to left.
    pub x: Px,
    /// The line that it belongs to, from its top to its bottom, and where its letters stand.
    pub top: Down,
    pub bottom: Down,
    pub base: Down,
}

/// Parts of a fragment that are painted beside where they stand (`position: relative`): from which to which of each list, and how far
/// to the right and down. One may lie in another.
#[derive(Debug, Clone, PartialEq)]
pub struct Shift {
    pub areas: std::ops::Range<usize>,
    pub lines: std::ops::Range<usize>,
    pub inner: std::ops::Range<usize>,
    pub marks: std::ops::Range<usize>,
    pub by: (Px, Px),
}

/// Parts of a fragment that are in a box which hides what does not fit into it (`overflow: hidden`): which of its areas that is, how wide its borders
/// are, and from which to which of each list goes what is in it. One may lie in another.
#[derive(Debug, Clone, PartialEq)]
pub struct Hidden {
    pub by: usize,
    /// Above, right, below and left.
    pub borders: [Px; 4],
    pub areas: std::ops::Range<usize>,
    pub lines: std::ops::Range<usize>,
    pub inner: std::ops::Range<usize>,
    pub marks: std::ops::Range<usize>,
    pub placed: std::ops::Range<usize>,
}

/// What is seen of something: from its left to its right, and from its top to its bottom, in its fragment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(crate) left: Down,
    pub(crate) top: Down,
    pub(crate) right: Down,
    pub(crate) bottom: Down,
}

impl Seen {
    pub(crate) fn is_empty(self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    fn and(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }
}

/// A box that stands by itself (`position: absolute`), and in no other's way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub x: Px,
    pub top: Down,
    pub fragment: FragmentId,
    /// Where it would stand if it did not: it is on the page that shows this.
    pub anchor: Down,
}

/// The rows that stand at the head of a table, and are shown again on each page that it goes on to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Head {
    pub top: Down,
    pub bottom: Down,
    /// Where the table's last row ends.
    pub end: Down,
}

/// What is laid out together.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fragment {
    /// It is painted so much smaller, with all that is in it: a table that is wider than its page. Between 0.6 and 1.
    /// Places within it are as if it were not.
    pub smaller: Option<f64>,
    pub heads: Vec<Head>,
    pub areas: Vec<Area>,
    pub lines: Vec<Line>,
    pub stretches: Vec<Stretch>,
    pub spans: Vec<Span>,
    pub marks: Vec<Mark>,
    pub shifts: Vec<Shift>,
    pub hidden: Vec<Hidden>,
    /// Others that lie in it, and where.
    pub inner: Vec<(Px, Down, FragmentId)>,
    pub placed: Vec<Placed>,
    pub height: Down,
    /// Where the letters of its first line stand, and those of its last.
    pub first_base: Option<Down>,
    pub last_base: Option<Down>,
}

impl Fragment {
    /// What is seen of each of so many things, which `part` picks, if they are in boxes that hide something: nothing at all if there is no such box.
    /// `moved` is how far beside its place an area is painted.
    pub(crate) fn seen(
        &self,
        part: impl Fn(&Hidden) -> &std::ops::Range<usize>,
        count: usize,
        moved: impl Fn(usize) -> (Down, Down),
    ) -> Option<Vec<Option<Seen>>> {
        if self.hidden.is_empty() {
            return None;
        }
        let mut all: Vec<Option<Seen>> = Vec::new();
        all.try_reserve_exact(count).ok()?;
        all.resize(count, None);
        for hidden in &self.hidden {
            let Some(area) = self.areas.get(hidden.by) else { continue };
            let (right, down) = moved(hidden.by);
            let [top, on_right, bottom, on_left] = hidden.borders.map(|px| Down::from(px.parts()));
            let (x, y) =
                (Down::from(area.x.parts()).saturating_add(right), area.top.saturating_add(down));
            let own = Seen {
                left: x.saturating_add(on_left),
                top: y.saturating_add(top),
                right: x.saturating_add(area.width.parts().into()).saturating_sub(on_right),
                bottom: y.saturating_add(area.height).saturating_sub(bottom),
            };
            for one in all.get_mut(part(hidden).clone()).unwrap_or_default() {
                *one = Some(one.map_or(own, |seen| seen.and(own)));
            }
        }
        Some(all)
    }

    /// What [`Fragment::seen`] goes through, for each of its lists.
    pub(crate) fn hidden_work(&self) -> usize {
        self.hidden.iter().fold(0, |sum, hidden| {
            let parts =
                [&hidden.areas, &hidden.lines, &hidden.inner, &hidden.marks, &hidden.placed];
            parts.iter().fold(sum, |sum, part| sum.saturating_add(part.len()).saturating_add(1))
        })
    }
}

/// A chapter laid out, and not yet cut into pages.
#[derive(Debug, Default)]
pub struct Flow {
    fragments: Vec<Fragment>,
    root: Option<FragmentId>,
    /// Whether something was left out: a part of a paragraph that is longer than any, or of a table that is wider than any.
    is_cut: bool,
    /// Its first page begins where the chapter does, and not with the first thing that is there.
    pub(crate) is_from_top: bool,
}

/// What is asked of pictures: how large one is by itself, if it is there.
pub type PictureSize<'p> = dyn Fn(&Picture) -> Option<(Px, Px)> + 'p;

/// What a chapter is laid out in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    pub width: Px,
    /// Of a page.
    pub height: Px,
    /// Whether nothing goes beyond the page, which cannot be pushed aside: words that are longer than their line are broken, and
    /// pictures made smaller, even if their style does not want that. Browsers let them stand out.
    pub is_held: bool,
}

impl Flow {
    /// Lays out a chapter as one long page.
    ///
    /// # Errors
    /// When the work is used up, or the memory, or something is over its limit.
    pub fn new(
        (boxes, styled): (&Boxes, &Styled),
        files: &FontFiles,
        pictures: &PictureSize<'_>,
        page: Room,
        meter: &mut Meter,
    ) -> Result<Self, Error> {
        let mut letters = Letters::new(Fonts::new(files));
        let measure = Measure { boxes, styled, letters: &mut letters, meter };
        let mut making = Making {
            measure,
            pictures,
            widths: Widths::default(),
            floats: Floats::default(),
            pending: Vec::new(),
            metrics: BTreeMap::new(),
            centers: false,
            is_smaller: false,
            waiting: Vec::new(),
            held: page.is_held.then_some(page.height),
            width: page.width,
            limit: page.width,
            lines: 0,
            spans: 0,
            hides: None,
            flow: Self::default(),
        };
        let mut all = Fragment::default();
        let mut at = At::default();
        making.block(boxes.root(), (Px::default(), page.width), &mut at, &mut all)?;
        making.settle(&mut at, &mut all)?;
        all.height = at.y.max(making.floats.bottom(making.measure.meter)?);
        // What is placed in no box counts from the chapter's left, and from where it stands.
        for (id, x, y) in std::mem::take(&mut making.waiting) {
            making.place(id, (x, y), None, &mut all)?;
        }
        // A chapter that is nothing but boxes that stand by themselves is cut into pages as others are: there is nothing else to show what is in them.
        if all.lines.is_empty() && all.inner.is_empty() && !making.has_pictures(&all) {
            let placed = std::mem::take(&mut all.placed);
            making.flow.is_from_top = !placed.is_empty();
            for Placed { x, top, fragment, .. } in placed {
                let high = making.flow.get(fragment).map_or(0, |inner| inner.height);
                all.height = all.height.max(top.saturating_add(high));
                push(&mut all.inner, (x, top, fragment))?;
            }
        }
        let root = making.add(all)?;
        making.flow.root = Some(root);
        Ok(making.flow)
    }

    /// Whether something was left out that is over a limit.
    #[must_use]
    pub fn is_cut(&self) -> bool {
        self.is_cut
    }

    #[must_use]
    pub fn root(&self) -> Option<&Fragment> {
        self.get(self.root?)
    }

    #[must_use]
    pub fn get(&self, id: FragmentId) -> Option<&Fragment> {
        self.fragments.get(usize::try_from(id.0).ok()?)
    }
}

/// Margins that fall together: the largest, and the one furthest below nothing (CSS 2.1 §8.3.1).
#[derive(Debug, Clone, Copy, Default)]
struct Margins {
    most: Down,
    least: Down,
}

impl Margins {
    fn add(&mut self, margin: Px) {
        let margin = Down::from(margin.parts());
        self.most = self.most.max(margin);
        self.least = self.least.min(margin);
    }

    fn sum(self) -> Down {
        self.most.saturating_add(self.least)
    }
}

/// How far down a fragment is filled.
#[derive(Debug, Clone, Copy, Default)]
struct At {
    y: Down,
    /// Margins that are still to be kept free, once something comes that they do not fall together with.
    margins: Margins,
    /// Where the first thing stood since this was last asked.
    first: Option<Down>,
}

impl At {
    /// The top of something that keeps to itself: nothing above it can still move.
    fn top() -> Self {
        Self { first: Some(0), ..Self::default() }
    }

    /// Keeps the margins free: what comes next stands below them.
    fn settle(&mut self) {
        self.y = self.y.saturating_add(self.margins.sum());
        self.margins = Margins::default();
        self.first = self.first.or(Some(self.y));
    }

    fn go_down(&mut self, by: Down) {
        self.y = self.y.saturating_add(by);
    }
}

/// Borders and paddings of a box, one side after the other.
#[derive(Debug, Clone, Copy, Default)]
struct Pads {
    top: Px,
    right: Px,
    bottom: Px,
    left: Px,
}

fn add(a: Px, b: Px) -> Px {
    Px::from_parts(a.parts().saturating_add(b.parts()))
}

fn less(a: Px, b: Px) -> Px {
    Px::from_parts(a.parts().saturating_sub(b.parts()))
}

fn half(a: Px) -> Px {
    Px::from_parts(a.parts().saturating_div(2))
}

/// From [`FINE`] parts, to the nearest.
fn px(fine: i64) -> Px {
    let parts = fine.saturating_add(FINE / 2).div_euclid(FINE);
    Px::from_parts(i32::try_from(parts).unwrap_or(if fine < 0 { i32::MIN } else { i32::MAX }))
}

impl Pads {
    /// `width` is what percent are of, those above and below too.
    fn new(style: &Style, width: Option<Px>) -> Self {
        let of = |size: Size| size.of(width).unwrap_or_default().max(Px::default());
        let top =
            if is_drawn(style.border_top_style) { style.border_top_width } else { Px::default() };
        let bottom = if is_drawn(style.border_bottom_style) {
            style.border_bottom_width
        } else {
            Px::default()
        };
        Self {
            top: add(of(style.padding_top), top),
            right: add(of(style.padding_right), border_right(style)),
            bottom: add(of(style.padding_bottom), bottom),
            left: add(of(style.padding_left), border_left(style)),
        }
    }

    fn across(self) -> Px {
        add(self.left, self.right)
    }

    fn down(self) -> Px {
        add(self.top, self.bottom)
    }
}

/// A length that is stated, without the borders and paddings it may have in it.
fn inner(style: &Style, stated: Option<Px>, pads: Px) -> Option<Px> {
    let stated = stated?;
    Some(if style.is_border_box { less(stated, pads).max(Px::default()) } else { stated })
}

/// A height that is stated. Percent are of a height that is not known, and so none is.
fn height(style: &Style, pads: Pads) -> Option<Px> {
    inner(style, style.height.of(None), pads.down())
}

/// A height within what it may be at least and at most.
fn hold_height(style: &Style, height: Down, pads: Pads) -> Down {
    let of = |size: Size| inner(style, size.of(None), pads.down()).map(|px| Down::from(px.parts()));
    let most = of(style.max_height).unwrap_or(Down::MAX);
    height.min(most).max(of(style.min_height).unwrap_or(0))
}

pub(crate) struct Making<'m, 'f> {
    measure: Measure<'m, 'f>,
    pictures: &'m PictureSize<'m>,
    widths: Widths,
    /// Those of the fragment that is being laid out.
    floats: Floats,
    /// Floats at the very top of boxes whose place is not known yet: a margin that comes later may still move them down. And the
    /// room that each is in.
    pending: Vec<(BoxId, (Px, Px))>,
    metrics: BTreeMap<StyleId, Metric>,
    /// Whether a table is being laid out that is painted smaller.
    is_smaller: bool,
    /// Whether blocks stand in the middle of what is being laid out, as in `<center>`.
    centers: bool,
    /// Boxes that stand by themselves and wait for the one that they are placed in: where they would stand.
    waiting: Vec<(BoxId, Px, Down)>,
    /// How high a page is, if nothing goes beyond it ([`Room::is_held`]).
    held: Option<Px>,
    /// How wide the page is.
    width: Px,
    /// How far to the right anything may go in the fragment that is being laid out, if nothing goes beyond the page.
    limit: Px,
    /// How many lines there are, and elements in them that are seen themselves.
    lines: usize,
    spans: usize,
    /// Of the block that was laid out last, if it hides what does not fit: what was there before the first thing in it.
    hides: Option<Begun>,
    flow: Flow,
}

/// The borders of a box as they are drawn: above, right, below, left.
fn drawn_borders(style: &Style) -> [Px; 4] {
    [
        (style.border_top_style, style.border_top_width),
        (style.border_right_style, style.border_right_width),
        (style.border_bottom_style, style.border_bottom_width),
        (style.border_left_style, style.border_left_width),
    ]
    .map(|(kind, width)| if is_drawn(kind) { width } else { Px::default() })
}

impl Making<'_, '_> {
    fn has_pictures(&self, fragment: &Fragment) -> bool {
        let boxes = self.measure.boxes;
        fragment.areas.iter().any(|area| {
            boxes.get(area.of).is_some_and(|block| matches!(block.inside, Inside::Picture(_)))
        })
    }

    fn add(&mut self, fragment: Fragment) -> Result<FragmentId, Error> {
        let id = u32::try_from(self.flow.fragments.len());
        let id = FragmentId(id.map_err(|_e| Error::Limit("the number of boxes"))?);
        push(&mut self.flow.fragments, fragment)?;
        Ok(id)
    }

    /// Keeps the margins free, and puts the floats that waited for that.
    fn settle(&mut self, at: &mut At, out: &mut Fragment) -> Result<(), Error> {
        at.settle();
        self.put_pending(at.y, out)
    }

    fn put_pending(&mut self, y: Down, out: &mut Fragment) -> Result<(), Error> {
        for (id, room) in std::mem::take(&mut self.pending) {
            self.float(id, room, y, out)?;
        }
        Ok(())
    }

    /// Lays a block out below what is there. `room` is where its margins begin, and how wide it may be with them.
    fn block(
        &mut self,
        id: BoxId,
        (x, room): (Px, Px),
        at: &mut At,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        spend(self.measure.meter, BOX_WORK)?;
        let boxes = self.measure.boxes;
        let Some(block) = boxes.get(id) else { return Ok(()) };
        if block.is_nameless {
            // It only holds others together: nothing of its style is its own.
            return self.inside(id, (x, room), at, out);
        }
        let styled = self.measure.styled;
        let style = styled.style_of(block.style);
        let begun = Begun::new(out, self.waiting.len());
        let first = at.first.take();
        self.own_block((id, style), (x, room), at, out)?;
        let hides = self.hides.take();
        let top = at.first.unwrap_or(at.y);
        at.first = first.or(at.first);
        if block.mark.is_some() {
            self.mark((id, style), begun.lines, (x, room), at, out)?;
        }
        if style.position != Position::Static {
            let width = content_width(style, room, Pads::new(style, Some(room)));
            let area = out.areas.get(begun.areas).copied();
            let whole = Area { of: id, x, top, width, height: at.y.saturating_sub(top) };
            let waiting = self.waiting.split_off(begun.waiting.min(self.waiting.len()));
            for (inner, x, y) in waiting {
                self.place(inner, (x, y), Some(area.unwrap_or(whole)), out)?;
            }
        }
        if let Some(within) = hides {
            let hidden = within.hidden(out, drawn_borders(style));
            push(&mut out.hidden, hidden)?;
        }
        if style.position == Position::Relative {
            let by = shifted(style, Some(room));
            let shift = begun.shift(out, by);
            push(&mut out.shifts, shift)?;
        }
        Ok(())
    }

    /// Puts an item's mark beside its first line; if it has none, it gets one.
    fn mark(
        &mut self,
        (id, style): (BoxId, &Style),
        begun: usize,
        (x, room): (Px, Px),
        at: &mut At,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        let pads = Pads::new(style, Some(room));
        let left = beside(style, room, add(content_width(style, room, pads), pads.across()));
        let left = add(add(x, left), pads.left);
        let x = if style.direction == Direction::Rtl {
            add(left, content_width(style, room, pads))
        } else {
            left
        };
        let (top, height, base) = if let Some(line) = out.lines.get(begun) {
            (line.top, line.height, line.base)
        } else {
            let Some(block) = self.measure.boxes.get(id) else { return Ok(()) };
            let (up, down) = self.strut(block.style)?;
            let is_empty = match &block.inside {
                Inside::Lines(_) => true,
                Inside::Blocks(blocks) => blocks.is_empty(),
                Inside::Table(_) | Inside::Picture(_) => false,
            };
            if is_empty {
                self.settle(at, out)?;
                let top = at.y;
                at.go_down(add(up, down).parts().into());
                (top, add(up, down), up)
            } else {
                (out.areas.last().map_or(at.y, |area| area.top), add(up, down), up)
            }
        };
        let bottom = top.saturating_add(height.parts().into());
        let base = top.saturating_add(base.parts().into());
        push(&mut out.marks, Mark { of: id, x, top, bottom, base })
    }

    /// Places a box that stands by itself: by the edges of the one that it is placed in, or where it would stand.
    fn place(
        &mut self,
        id: BoxId,
        (x, y): (Px, Down),
        within: Option<Area>,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        let Some(block) = self.measure.boxes.get(id) else { return Ok(()) };
        let style = self.measure.styled.style_of(block.style);
        let (left, top, width, height) = match within {
            Some(area) => (area.x, area.top, area.width, Some(area.height)),
            // (Nothing says how high a chapter is; and it is as wide as the page.)
            None => (Px::default(), y, self.width, None),
        };
        let across = |size: Size| size.of(Some(width));
        let down = |size: Size| {
            let whole = height.and_then(|height| i32::try_from(height).ok()).map(Px::from_parts);
            size.of(whole).map(|px| Down::from(px.parts()))
        };
        // One whose sides are both said, and not its size, goes from the one to the other (CSS 2.1 §10.3.7 and §10.6.4).
        let fills = Fills {
            width: across(style.left)
                .zip(across(style.right))
                .map(|(left, right)| less(width, add(left, right))),
            height: down(style.top)
                .zip(down(style.bottom))
                .zip(height)
                .map(|((top, bottom), all)| all.saturating_sub(top).saturating_sub(bottom)),
        };
        let own = self.own_filling(id, width, fills)?;
        let Some(fragment) = own.fragment else { return Ok(()) };
        let x = match (across(style.left), across(style.right)) {
            (Some(by), _) => add(left, by),
            (None, Some(by)) => less(add(left, width), add(own.width, by)),
            (None, None) => x,
        };
        let at = match (down(style.top), down(style.bottom), height) {
            (Some(by), ..) => top.saturating_add(by),
            (None, Some(by), Some(height)) => {
                top.saturating_add(height).saturating_sub(own.height).saturating_sub(by)
            }
            _ => y,
        };
        let of = |size: Size| across(size).unwrap_or_default();
        let (margin, behind) = (of(style.margin_left), of(style.margin_right));
        let first = add(x, margin);
        let wide = less(own.width, add(margin, behind));
        let x = add(x, less(self.in_sight(first, wide), first));
        push(&mut out.placed, Placed { x, top: at, fragment, anchor: y })
    }

    /// The room beside floats for a block that they may not lie in, as it keeps to itself (CSS 2.1 §9.5): less than its own, if it says no width.
    fn beside_floats(
        &mut self,
        style: &Style,
        (left, width): (Px, Px),
        pads: Pads,
        at: &At,
    ) -> Result<(Px, Px), Error> {
        if !style.is_clipped || style.width != Size::Auto {
            return Ok((left, width));
        }
        let y = at.y.saturating_add(at.margins.sum());
        let whole = add(width, pads.across());
        let (from, to) = self.floats.band((y, 1), (left, whole), self.measure.meter)?;
        let free = less(to, from);
        // (Where there is hardly any it stands below them, as its lines find out.)
        if free >= whole || free.pixels() < whole.pixels() / 4.0 {
            return Ok((left, width));
        }
        Ok((from, less(free, pads.across()).max(Px::default())))
    }

    /// Where a box that stands by itself begins, if it would go over an edge of the page: it is moved onto it. One that is beside the page altogether
    /// was meant not to be seen.
    fn in_sight(&self, left: Px, width: Px) -> Px {
        /// The part of a page's width that one may hang over its text, as numbers of pages do: the paper goes on a sixth of it.
        const HANGS: f64 = 1.0 / 8.0;
        let (none, right) = (Px::default(), add(left, width));
        let hangs = Px::new(self.limit.pixels() * HANGS);
        if self.held.is_none() || right <= none || left >= self.limit {
            left
        } else if left < less(none, hangs) {
            none
        } else if right > add(self.limit, hangs) {
            less(self.limit, width).max(none)
        } else {
            left
        }
    }

    /// Keeps a block on a page that cannot be pushed aside: one that goes over its edge begins further left, and if that is not enough it is narrower
    /// than its style wants. Books are made with blocks of 600 pixels, and margins of 400.
    fn on_page(&self, style: &Style, left: Px, width: Px, pads: Pads) -> (Px, Px) {
        /// A block is left so many letters' room at least, if the page has it.
        const LEAST: f64 = 8.0;
        let none = Px::default();
        if self.held.is_none() {
            return (left, width);
        }
        let least = Px::new(style.font_size.pixels() * LEAST).min(less(self.limit, pads.across()));
        let end = |width: Px| add(left, add(width, pads.across()));
        // (One that is narrow where there is room for more is meant so.)
        if end(width.max(least)) <= self.limit {
            return (left, width);
        }
        let wanted = width.max(least);
        let first = less(self.limit, add(wanted, pads.across())).max(none.min(left));
        let left = left.min(first);
        let width = wanted.min(less(self.limit, add(left, pads.across()))).max(none);
        (left, width)
    }

    /// The same of one whose style is its own, without what goes with its place.
    fn own_block(
        &mut self,
        (id, style): (BoxId, &Style),
        (x, room): (Px, Px),
        at: &mut At,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        let Some(block) = self.measure.boxes.get(id) else { return Ok(()) };
        let centers = self.centers;
        let of = |size: Size| size.of(Some(room)).unwrap_or_default();
        self.clear(style, of(style.margin_top), at, out)?;
        if let Inside::Table(_) = &block.inside {
            let margins = add(of(style.margin_left), of(style.margin_right));
            self.settle(at, out)?;
            let (left, width) = self.table_place(id, (x, room), margins, at)?;
            if self.held.is_some() && width > room && !self.is_smaller {
                self.smaller_table(id, (x, room), at, out)?;
            } else {
                let left = add(left, middle(centers, style, room, width));
                self.table(id, (left, width, room), at, out)?;
            }
            at.margins.add(of(style.margin_bottom));
            return Ok(());
        }
        let pads = Pads::new(style, Some(room));
        if let Inside::Picture(picture) = &block.inside {
            let (width, high) = self.picture(style, picture, Some(room));
            self.settle(at, out)?;
            let wide = add(width, pads.across());
            let left = add(add(x, beside(style, room, wide)), middle(centers, style, room, wide));
            let size = (add(width, pads.across()), Down::from(add(high, pads.down()).parts()));
            push(
                &mut out.areas,
                Area { of: id, x: left, top: at.y, width: size.0, height: size.1 },
            )?;
            at.go_down(size.1);
            at.margins.add(of(style.margin_bottom));
            return Ok(());
        }
        let width = content_width(style, room, pads);
        let wide = add(width, pads.across());
        let left = add(add(x, beside(style, room, wide)), middle(centers, style, room, wide));
        let (left, width) = self.on_page(style, left, width, pads);
        let (left, width) = self.beside_floats(style, (left, width), pads, at)?;
        let stated = height(style, pads);
        let before = at.first.take();
        // What keeps its margins apart from those within.
        if pads.top > Px::default() || stated.is_some() || style.is_clipped {
            self.settle(at, out)?;
        }
        at.go_down(pads.top.parts().into());
        let top = at.y;
        // (A background lies below what is in the box, and so comes first. How high it is, is known later.)
        let place = out.areas.len();
        let area = Area { of: id, x: left, top, width: add(width, pads.across()), height: 0 };
        let hides = style.is_clipped.then(|| Begun::new(out, self.waiting.len()));
        push(&mut out.areas, area)?;
        self.centers = style.text_align == TextAlign::CenterAll;
        // (What floats in one that hides what does not fit is no matter of what is around it, and it is as high as that.)
        let around = style.is_clipped.then(|| std::mem::take(&mut self.floats));
        let done = self.inside(id, (add(left, pads.left), width), at, out);
        if let Some(around) = around {
            let own = std::mem::replace(&mut self.floats, around);
            let bottom = own.bottom(self.measure.meter)?;
            if bottom > at.y.saturating_add(at.margins.sum()) {
                self.settle(at, out)?;
                at.y = at.y.max(bottom);
            }
        }
        self.centers = centers;
        done?;
        let begun =
            at.first.map_or(top, |first| if pads.top > Px::default() { top } else { first });
        if let Some(stated) = stated {
            at.margins = Margins::default();
            at.y = top.saturating_add(hold_height(style, stated.parts().into(), pads));
        } else {
            let high = at.y.saturating_sub(begun);
            let held = hold_height(style, high, pads);
            if held != high {
                self.settle(at, out)?;
                at.y = begun.saturating_add(held);
            }
        }
        if pads.bottom > Px::default() || style.is_clipped {
            self.settle(at, out)?;
            at.go_down(pads.bottom.parts().into());
        }
        let begun = begun.saturating_sub(pads.top.parts().into());
        if let Some(area) = out.areas.get_mut(place) {
            (area.top, area.height) = (begun, at.y.saturating_sub(begun).max(0));
        }
        at.first = before.or(at.first);
        at.margins.add(of(style.margin_bottom));
        self.hides = hides;
        Ok(())
    }

    /// Lays out a table that is wider than its room: as narrow as it can be, and then painted smaller, but no smaller than
    /// [`SMALLEST`]. Only the outermost is: tables in tables would shrink to nothing.
    fn smaller_table(
        &mut self,
        id: BoxId,
        (x, room): (Px, Px),
        at: &mut At,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        let width = self.widths(id)?.0.max(room);
        if width <= room {
            return self.table(id, (x, room, room), at, out);
        }
        let by = (room.pixels() / width.pixels()).max(SMALLEST);
        let around = std::mem::take(&mut self.floats);
        let (mut own, mut whole) = (At::default(), Fragment::default());
        self.is_smaller = true;
        let done = self.table(id, (Px::default(), width, room), &mut own, &mut whole);
        self.is_smaller = false;
        self.floats = around;
        done?;
        whole.height = own.y;
        whole.smaller = Some(by);
        let inner = self.add(whole)?;
        push(&mut out.inner, (x, at.y, inner))?;
        at.go_down(smaller(own.y, by));
        Ok(())
    }

    /// Finds a place for a table: the highest beside what floats where it fits, by its least width if nothing is said of it. Then it is laid out
    /// once, at the width that it has there.
    fn table_place(
        &mut self,
        id: BoxId,
        (x, room): (Px, Px),
        margins: Px,
        at: &mut At,
    ) -> Result<(Px, Px), Error> {
        let whole = self.table_width(id, room, margins)?;
        let Some(block) = self.measure.boxes.get(id) else { return Ok((x, whole)) };
        let style = self.measure.styled.style_of(block.style);
        let (least, _) = self.widths(id)?;
        let place = add(x, beside(style, room, whole));
        loop {
            let (left, right) = self.floats.band((at.y, 1), (x, room), self.measure.meter)?;
            if left <= x && right >= add(x, room) {
                return Ok((place, whole));
            }
            let free = less(right, left);
            if whole <= free {
                // (Where it would stand without floats, as far as they let it.)
                return Ok((place.min(less(right, whole)).max(left), whole));
            }
            if style.width == Size::Auto && least <= free {
                return Ok((left, free));
            }
            let Some(next) = self.floats.next(at.y, self.measure.meter)? else {
                return Ok((place, whole));
            };
            at.y = next;
        }
    }

    /// Goes below floats, if a block wants that, and adds its margin above.
    fn clear(
        &mut self,
        style: &Style,
        margin: Px,
        at: &mut At,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        if style.clear != Clear::None && !self.pending.is_empty() {
            // It asks for the place of what waits for its margin: that one is not counted then.
            let y = at.y.saturating_add(at.margins.sum());
            at.first = at.first.or(Some(y));
            self.put_pending(y, out)?;
        }
        let below = self.floats.clear(style.clear, self.measure.meter)?;
        let mut margins = at.margins;
        margins.add(margin);
        if below.is_some_and(|below| below > at.y.saturating_add(margins.sum())) {
            at.y = below.unwrap_or(at.y);
            at.margins = Margins::default();
            at.first = at.first.or(Some(at.y));
        } else {
            at.margins = margins;
        }
        Ok(())
    }

    /// What is in a box, in the room for it.
    fn inside(
        &mut self,
        id: BoxId,
        room: (Px, Px),
        at: &mut At,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        let Some(block) = self.measure.boxes.get(id) else { return Ok(()) };
        match &block.inside {
            Inside::Lines(items) => self.lines(id, (items, block.style), room, at, out),
            Inside::Blocks(blocks) => {
                for inner in blocks {
                    self.block(*inner, room, at, out)?;
                }
                Ok(())
            }
            Inside::Table(_) => {
                self.settle(at, out)?;
                let width = self.table_width(id, room.1, Px::default())?;
                self.table(id, (room.0, width, room.1), at, out)
            }
            Inside::Picture(_) => Ok(()),
        }
    }

    /// Lays out what is in a box by itself, as a fragment of this width.
    fn apart(&mut self, id: BoxId, width: Px) -> Result<Fragment, Error> {
        let around = std::mem::take(&mut self.floats);
        let waiting = std::mem::take(&mut self.waiting);
        let pending = std::mem::take(&mut self.pending);
        let centers = self.centers;
        let limit = std::mem::replace(&mut self.limit, width);
        let align = self.measure.boxes.get(id);
        let align = align.map(|block| self.measure.styled.style_of(block.style).text_align);
        self.centers = align == Some(TextAlign::CenterAll);
        let (mut at, mut out) = (At::top(), Fragment::default());
        let done = self.inside(id, (Px::default(), width), &mut at, &mut out);
        self.centers = centers;
        let done = done.and_then(|()| self.settle(&mut at, &mut out));
        self.limit = limit;
        self.pending = pending;
        let bottom = self.floats.bottom(self.measure.meter);
        self.floats = around;
        done?;
        out.height = at.y.max(bottom?);
        // (What stands by itself in it is placed in it: it has a place of its own.)
        let whole = Area { of: id, x: Px::default(), top: 0, width, height: out.height };
        for (inner, x, y) in std::mem::replace(&mut self.waiting, waiting) {
            self.place(inner, (x, y), Some(whole), &mut out)?;
        }
        Ok(out)
    }

    /// A box that stands in a line or floats: how wide and high it is with its margins, where its letters stand from the top of
    /// those, and what it is.
    fn own(&mut self, id: BoxId, room: Px) -> Result<Own, Error> {
        self.own_filling(id, room, Fills::default())
    }

    /// The same of one that fills what it is given, where its style does not say how large it is.
    fn own_filling(&mut self, id: BoxId, room: Px, fills: Fills) -> Result<Own, Error> {
        spend(self.measure.meter, BOX_WORK)?;
        let (boxes, styled) = (self.measure.boxes, self.measure.styled);
        let Some(block) = boxes.get(id) else { return Ok(Own::default()) };
        let style = styled.style_of(block.style);
        let of = |size: Size| size.of(Some(room)).unwrap_or_default();
        let margins =
            [style.margin_top, style.margin_right, style.margin_bottom, style.margin_left];
        let [above, right, below, left] = margins.map(of);
        let pads = Pads::new(style, Some(room));
        let (width, mut out) = if let Inside::Picture(picture) = &block.inside {
            let (width, high) = self.picture(style, picture, Some(room));
            (width, Fragment { height: high.parts().into(), ..Fragment::default() })
        } else if let Inside::Table(_) = &block.inside {
            return self.own_table(id, room, [above, right, below, left]);
        } else {
            let beside = add(pads.across(), add(left, right));
            let width = if let Some(width) = stated_width(style, room, pads) {
                // (Nor is there room beside the page for one that floats.)
                let most = less(self.limit, pads.across()).max(Px::default());
                if self.held.is_some() { width.min(most) } else { width }
            } else if let Some(whole) = fills.width {
                hold_width(style, less(whole, beside), room, pads)
            } else {
                // As wide as it wants, but no wider than there is room, if it can be less.
                let (least, most) = self.widths(id)?;
                hold_width(style, most.min(less(room, beside).max(least)), room, pads)
            };
            let mut out = self.apart(id, width)?;
            let edges = Down::from(add(pads.down(), add(above, below)).parts());
            if let Some(stated) = height(style, pads) {
                out.height = stated.parts().into();
            } else if let Some(whole) = fills.height {
                out.height = whole.saturating_sub(edges).max(0);
            }
            out.height = hold_height(style, out.height, pads);
            (width, out)
        };
        let (dx, dy) = (add(left, pads.left), Down::from(add(above, pads.top).parts()));
        let height = out.height.saturating_add(pads.down().parts().into());
        let all = height.saturating_add(add(above, below).parts().into());
        let base = out.last_base.filter(|_| !style.is_clipped).map(|base| base.saturating_add(dy));
        let area = Area {
            of: id,
            x: left,
            top: above.parts().into(),
            width: add(width, pads.across()),
            height,
        };
        // What is in it lies in its own fragment, the area around that.
        let mut whole = Fragment { height: all, ..Fragment::default() };
        push(&mut whole.areas, area)?;
        if !matches!(block.inside, Inside::Picture(_)) {
            out.height = out.height.max(0);
            let inner = self.add(out)?;
            push(&mut whole.inner, (dx, dy, inner))?;
            if style.is_clipped {
                let borders = drawn_borders(style);
                let (none, one) = (0..0, 0..1);
                let hidden = Hidden {
                    by: 0,
                    borders,
                    areas: none.clone(),
                    lines: none.clone(),
                    inner: one,
                    marks: none.clone(),
                    placed: none,
                };
                push(&mut whole.hidden, hidden)?;
            }
        }
        let fragment = self.add(whole)?;
        let wide = add(add(width, pads.across()), add(left, right));
        Ok(Own { width: wide, height: all, base, fragment: Some(fragment) })
    }

    /// The same of a table, whose margins these are.
    fn own_table(&mut self, id: BoxId, room: Px, margins: [Px; 4]) -> Result<Own, Error> {
        let [above, right, below, left] = margins;
        let beside = add(left, right);
        let width = self.table_width(id, room, beside)?;
        let around = std::mem::take(&mut self.floats);
        let (mut at, mut out) = (At::default(), Fragment::default());
        at.go_down(above.parts().into());
        let done = self.table(id, (left, width, room), &mut at, &mut out);
        self.floats = around;
        done?;
        at.go_down(below.parts().into());
        out.height = at.y;
        let base = out.first_base;
        let fragment = self.add(out)?;
        Ok(Own { width: add(width, beside), height: at.y, base, fragment: Some(fragment) })
    }

    /// How large a picture is shown, without what is around it.
    fn picture(&self, style: &Style, picture: &Picture, room: Option<Px>) -> (Px, Px) {
        let (width, height) = (self.pictures)(picture).unwrap_or_default();
        let pads = Pads::new(style, room);
        let scaled = |one: Px, of: Px, by: Px| {
            if of > Px::default() {
                Px::new(one.pixels() * by.pixels() / of.pixels())
            } else {
                Px::default()
            }
        };
        let of = |size: Size, all: Option<Px>, pads: Px| inner(style, size.of(all), pads);
        let stated = (of(style.width, room, pads.across()), of(style.height, None, pads.down()));
        let (mut wide, mut high) = match stated {
            (Some(wide), Some(high)) => (wide, high),
            (Some(wide), None) => (wide, scaled(height, width, wide)),
            (None, Some(high)) => (scaled(width, height, high), high),
            (None, None) => (width, height),
        };
        // Held to what it may be, with its sides as they are to each other unless both are stated (CSS 2.1 §10.4).
        let most = of(style.max_width, room, pads.across());
        if let Some(most) = most.filter(|most| wide > *most) {
            if stated.1.is_none() {
                high = scaled(high, wide, most);
            }
            wide = most;
        }
        let most = of(style.max_height, None, pads.down());
        if let Some(most) = most.filter(|most| high > *most) {
            if stated.0.is_none() {
                wide = scaled(wide, high, most);
            }
            high = most;
        }
        let (mut wide, mut high) = (wide.max(Px::default()), high.max(Px::default()));
        if let Some(page) = self.held {
            // A page cannot be pushed aside: it is made smaller until it fits across and down, whatever is said of it.
            let across = room.map_or(Px::MOST, |room| less(room, pads.across()).max(Px::default()));
            let down = less(page, pads.down()).max(Px::default());
            if wide > across {
                (wide, high) = (across, scaled(high, wide, across));
            }
            if high > down {
                (wide, high) = (scaled(wide, high, down), down);
            }
        }
        (wide, high)
    }

    /// Lays out a float and puts it where there is room, no higher than `y`.
    fn float(
        &mut self,
        id: BoxId,
        (x, room): (Px, Px),
        y: Down,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        let own = self.own(id, room)?;
        let Some(block) = self.measure.boxes.get(id) else { return Ok(()) };
        let style = self.measure.styled.style_of(block.style);
        self.place_float(style, own, (x, room), y, out)
    }

    /// The same of one that is laid out.
    fn place_float(
        &mut self,
        style: &Style,
        own: Own,
        room: (Px, Px),
        y: Down,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        let below = self.floats.clear(style.clear, self.measure.meter)?;
        let y = below.map_or(y, |below| below.max(y));
        let is_left = style.float != Float::Right;
        let size = (own.width, own.height);
        let (left, top) = self.floats.place(is_left, size, room, y, self.measure.meter)?;
        if let Some(fragment) = own.fragment {
            push(&mut out.inner, (left, top, fragment))?;
        }
        Ok(())
    }
}

/// How much room a box fills, margins and all, where that is known.
#[derive(Debug, Clone, Copy, Default)]
struct Fills {
    width: Option<Px>,
    height: Option<Down>,
}

/// A box that keeps to itself, laid out.
#[derive(Debug, Clone, Copy, Default)]
struct Own {
    width: Px,
    height: Down,
    base: Option<Down>,
    fragment: Option<FragmentId>,
}

/// The width that a style states for what is in its box.
fn stated_width(style: &Style, room: Px, pads: Pads) -> Option<Px> {
    let stated = inner(style, style.width.of(Some(room)), pads.across())?;
    Some(hold_width(style, stated, room, pads))
}

/// A width within what it may be at least and at most.
fn hold_width(style: &Style, width: Px, room: Px, pads: Pads) -> Px {
    let of = |size: Size| inner(style, size.of(Some(room)), pads.across());
    let most = of(style.max_width).unwrap_or(Px::MOST);
    width.min(most).max(of(style.min_width).unwrap_or_default()).max(Px::default())
}

/// How wide what is in a block is.
fn content_width(style: &Style, room: Px, pads: Pads) -> Px {
    stated_width(style, room, pads).unwrap_or_else(|| {
        let of = |size: Size| size.of(Some(room)).unwrap_or_default();
        let margins = add(of(style.margin_left), of(style.margin_right));
        hold_width(style, less(room, add(margins, pads.across())), room, pads)
    })
}

/// How far from the left a block of this width begins, borders and all: margins that are `auto` share what is left over.
fn beside(style: &Style, room: Px, width: Px) -> Px {
    let free = less(room, width);
    let of = |size: Size| size.of(Some(room));
    let none = Px::default();
    match (of(style.margin_left), of(style.margin_right)) {
        (None, None) => half(free).max(none),
        (None, Some(right)) => less(free, right).max(none),
        // (Of too many widths that on the side where text ends gives way.)
        (Some(_), Some(right)) if style.direction == Direction::Rtl => less(free, right),
        (Some(left), _) => left,
    }
}

/// A place or a height within something that is painted smaller, as it is painted.
pub(crate) fn smaller(down: Down, by: f64) -> Down {
    /// Far more than any chapter has, and far less than a [`Down`] has room for.
    const MOST: f64 = 1e15;
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "no chapter has as many parts as an `f64` counts exactly, and it is held to that"
    )]
    let painted = (down as f64 * by).round().clamp(-MOST, MOST) as Down;
    painted
}

/// How much further right a block stands in `<center>`, if it does not say itself where it stands.
fn middle(centers: bool, style: &Style, room: Px, width: Px) -> Px {
    let none = Px::default();
    let is_set =
        matches!(style.margin_left, Size::Auto) || matches!(style.margin_right, Size::Auto);
    if !centers || is_set {
        return none;
    }
    let of = |size: Size| size.of(Some(room)).unwrap_or_default();
    half(less(less(room, width), add(of(style.margin_left), of(style.margin_right)))).max(none)
}

/// How far beside its place something is painted (CSS 2.1 §9.4.3). Percent of a height that is not known are nothing.
fn shifted(style: &Style, room: Option<Px>) -> (Px, Px) {
    let by = |first: Size, second: Size, whole: Option<Px>| {
        let back = second.of(whole).map(|by| less(Px::default(), by));
        first.of(whole).or(back).unwrap_or_default()
    };
    (by(style.left, style.right, room), by(style.top, style.bottom, None))
}

/// How much was in a fragment when a box began.
struct Begun {
    areas: usize,
    lines: usize,
    inner: usize,
    marks: usize,
    placed: usize,
    waiting: usize,
}

impl Begun {
    fn new(out: &Fragment, waiting: usize) -> Self {
        let (areas, lines) = (out.areas.len(), out.lines.len());
        Self {
            areas,
            lines,
            inner: out.inner.len(),
            marks: out.marks.len(),
            placed: out.placed.len(),
            waiting,
        }
    }

    /// All that was added since then but the first area, which hides it.
    fn hidden(&self, out: &Fragment, borders: [Px; 4]) -> Hidden {
        Hidden {
            by: self.areas,
            borders,
            areas: self.areas.saturating_add(1)..out.areas.len(),
            lines: self.lines..out.lines.len(),
            inner: self.inner..out.inner.len(),
            marks: self.marks..out.marks.len(),
            placed: self.placed..out.placed.len(),
        }
    }

    /// All that was added since then, painted so far beside its place.
    fn shift(&self, out: &Fragment, by: (Px, Px)) -> Shift {
        Shift {
            areas: self.areas..out.areas.len(),
            lines: self.lines..out.lines.len(),
            inner: self.inner..out.inner.len(),
            marks: self.marks..out.marks.len(),
            by,
        }
    }
}
