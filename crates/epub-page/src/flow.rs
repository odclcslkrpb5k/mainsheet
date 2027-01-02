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
use mainsheet_css::{Em, Float, Meter, Px, Size, Style};
use std::collections::BTreeMap;
use widths::Widths;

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

/// What is laid out together.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fragment {
    pub areas: Vec<Area>,
    pub lines: Vec<Line>,
    pub stretches: Vec<Stretch>,
    /// Others that lie in it, and where.
    pub inner: Vec<(Px, Down, FragmentId)>,
    pub height: Down,
    /// Where the letters of its first line stand, and those of its last.
    pub first_base: Option<Down>,
    pub last_base: Option<Down>,
}

/// A chapter laid out, and not yet cut into pages.
#[derive(Debug, Default)]
pub struct Flow {
    fragments: Vec<Fragment>,
    root: Option<FragmentId>,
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
            metrics: BTreeMap::new(),
            held: page.is_held.then_some(page.height),
            flow: Self::default(),
        };
        let mut all = Fragment::default();
        let mut at = At::default();
        making.block(boxes.root(), (Px::default(), page.width), &mut at, &mut all)?;
        at.settle();
        all.height = at.y.max(making.floats.bottom());
        let root = making.add(all)?;
        making.flow.root = Some(root);
        Ok(making.flow)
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
    metrics: BTreeMap<StyleId, Metric>,
    /// How high a page is, if nothing goes beyond it ([`Room::is_held`]).
    held: Option<Px>,
    flow: Flow,
}

impl Making<'_, '_> {
    fn add(&mut self, fragment: Fragment) -> Result<FragmentId, Error> {
        let id = u32::try_from(self.flow.fragments.len());
        let id = FragmentId(id.map_err(|_e| Error::Limit("the number of boxes"))?);
        push(&mut self.flow.fragments, fragment)?;
        Ok(id)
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
        let of = |size: Size| size.of(Some(room)).unwrap_or_default();
        self.clear(style, of(style.margin_top), at);
        if let Inside::Table(_) = &block.inside {
            let margins = add(of(style.margin_left), of(style.margin_right));
            at.settle();
            let (left, width) = self.table_place(id, (x, room), margins, at)?;
            self.table(id, (left, width), at, out)?;
            at.margins.add(of(style.margin_bottom));
            return Ok(());
        }
        let pads = Pads::new(style, Some(room));
        if let Inside::Picture(picture) = &block.inside {
            let (width, high) = self.picture(style, picture, Some(room));
            at.settle();
            let left = add(x, beside(style, room, add(width, pads.across())));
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
        let left = add(x, beside(style, room, add(width, pads.across())));
        let stated = height(style, pads);
        let before = at.first.take();
        // What keeps its margins apart from those within.
        if pads.top > Px::default() || stated.is_some() || style.is_clipped {
            at.settle();
        }
        at.go_down(pads.top.parts().into());
        let top = at.y;
        // (A background lies below what is in the box, and so comes first. How high it is, is known later.)
        let place = out.areas.len();
        let area = Area { of: id, x: left, top, width: add(width, pads.across()), height: 0 };
        push(&mut out.areas, area)?;
        self.inside(id, (add(left, pads.left), width), at, out)?;
        let begun =
            at.first.map_or(top, |first| if pads.top > Px::default() { top } else { first });
        if let Some(stated) = stated {
            at.margins = Margins::default();
            at.y = top.saturating_add(hold_height(style, stated.parts().into(), pads));
        } else {
            let high = at.y.saturating_sub(begun);
            let held = hold_height(style, high, pads);
            if held != high {
                at.settle();
                at.y = begun.saturating_add(held);
            }
        }
        if pads.bottom > Px::default() || style.is_clipped {
            at.settle();
            at.go_down(pads.bottom.parts().into());
        }
        let begun = begun.saturating_sub(pads.top.parts().into());
        if let Some(area) = out.areas.get_mut(place) {
            (area.top, area.height) = (begun, at.y.saturating_sub(begun).max(0));
        }
        at.first = before.or(at.first);
        at.margins.add(of(style.margin_bottom));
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
            let Some(next) = self.floats.next(at.y) else { return Ok((place, whole)) };
            at.y = next;
        }
    }

    /// Goes below floats, if a block wants that, and adds its margin above.
    fn clear(&mut self, style: &Style, margin: Px, at: &mut At) {
        let below = self.floats.clear(style.clear);
        let mut margins = at.margins;
        margins.add(margin);
        if below.is_some_and(|below| below > at.y.saturating_add(margins.sum())) {
            at.y = below.unwrap_or(at.y);
            at.margins = Margins::default();
            at.first = at.first.or(Some(at.y));
        } else {
            at.margins = margins;
        }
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
                at.settle();
                let width = self.table_width(id, room.1, Px::default())?;
                self.table(id, (room.0, width), at, out)
            }
            Inside::Picture(_) => Ok(()),
        }
    }

    /// Lays out what is in a box by itself, as a fragment of this width.
    fn apart(&mut self, id: BoxId, width: Px) -> Result<Fragment, Error> {
        let around = std::mem::take(&mut self.floats);
        let (mut at, mut out) = (At::default(), Fragment::default());
        let done = self.inside(id, (Px::default(), width), &mut at, &mut out);
        at.settle();
        out.height = at.y.max(self.floats.bottom());
        self.floats = around;
        done.map(|()| out)
    }

    /// A box that stands in a line or floats: how wide and high it is with its margins, where its letters stand from the top of
    /// those, and what it is.
    fn own(&mut self, id: BoxId, room: Px) -> Result<Own, Error> {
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
                width
            } else {
                // As wide as it wants, but no wider than there is room, if it can be less.
                let (least, most) = self.widths(id)?;
                hold_width(style, most.min(less(room, beside).max(least)), room, pads)
            };
            let mut out = self.apart(id, width)?;
            if let Some(stated) = height(style, pads) {
                out.height = stated.parts().into();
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
        let done = self.table(id, (left, width), &mut at, &mut out);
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
        let y = self.floats.clear(style.clear).map_or(y, |below| below.max(y));
        let is_left = style.float != Float::Right;
        let size = (own.width, own.height);
        let (left, top) = self.floats.place(is_left, size, room, y, self.measure.meter)?;
        if let Some(fragment) = own.fragment {
            push(&mut out.inner, (left, top, fragment))?;
        }
        Ok(())
    }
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
        (Some(_), Some(right)) if style.direction == mainsheet_css::Direction::Rtl => {
            less(free, right)
        }
        (Some(left), _) => left,
    }
}
