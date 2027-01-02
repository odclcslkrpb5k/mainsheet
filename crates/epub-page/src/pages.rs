//! Where a chapter is cut into pages (docs/plan-epub.md §6): in one straight line through everything that stands at that height, so that
//! what goes around a picture never comes to lie on it. A cut crosses no line and no picture.
//!
//! All places where a cut may be are found once. Then each page looks for the best of those that are on it, in one look back.

use crate::flow::{Area, Down, Flow, Fragment, Head, smaller};
use crate::{BoxId, Boxes, Error, Inside, StyleId, Styled, push, spend};
use mainsheet_css::{BorderStyle, Colour, Meter, PageBreak, Paint, Px, Style};
use std::collections::BTreeMap;

/// Units of work for a line or a box: found, sorted, and looked at for the places beside it.
const THING_WORK: u64 = 400;
/// The most pages of one chapter. What lies beyond is not shown, and the title says that text is missing.
const MAX_PAGES: usize = 10_000;

/// A page: which part of the chapter it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    /// What stands at the top of the page.
    pub from: Down,
    /// Where it ends. Backgrounds go as far as this.
    pub to: Down,
    /// Where the one before it ended. That is above `from` by the margin between them, or below it, where lines of cells beside each
    /// other do not stand at one height.
    pub after: Down,
    /// The head of a table that goes on here: from where to where it stands in the chapter. It is shown again at the top of the page, and all else
    /// below it.
    pub head: Option<(Down, Down)>,
}

impl Page {
    /// Whether a line or a picture is on this page: each is on one and no other. One that is higher than a page is on the one that it
    /// begins, as far as that goes.
    #[must_use]
    pub fn shows(&self, top: Down, bottom: Down) -> bool {
        // (It may begin higher than where the last page ended, but never higher than this one begins.)
        let is_whole = self.after < bottom && bottom <= self.to;
        (top >= self.from && is_whole) || (top == self.from && bottom > self.to)
    }
}

/// How bad it is to cut somewhere, from the best on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
enum Harm {
    #[default]
    None,
    /// Too few lines of a paragraph are left alone.
    Few,
    /// What wants to stay together does not, such as a heading and what follows it.
    Parted,
}

/// A place where nothing stands across.
#[derive(Debug, Clone, Copy)]
struct Place {
    /// Where everything above it has ended, and where the first thing below it begins.
    bottom: Down,
    top: Down,
    harm: Harm,
    /// A page has to end here.
    is_forced: bool,
}

/// A line, a picture, or the edge of a box that is seen.
#[derive(Debug, Clone, Copy)]
struct Thing {
    top: Down,
    bottom: Down,
    /// How bad it is to cut right before it, and right behind it.
    before: Harm,
    behind: Harm,
}

/// All places where a chapter may be cut.
#[derive(Debug, Default)]
pub struct Cuts {
    things: Vec<Thing>,
    places: Vec<Place>,
    /// Of the tables that are in no other with a head, from top to bottom.
    heads: Vec<Head>,
    height: Down,
}

/// What is found in the fragments.
struct Finding<'a> {
    flow: &'a Flow,
    boxes: &'a Boxes,
    styled: &'a Styled,
    meter: &'a mut Meter,
    things: Vec<Thing>,
    /// Boxes that say something of page ends: where they begin and end, and what.
    wishes: Vec<(Down, Down, Wish)>,
    heads: Vec<Head>,
}

/// Where a fragment stands in the chapter: how far down, and how much smaller it is painted.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stand {
    pub(crate) y: Down,
    pub(crate) by: f64,
}

impl Stand {
    pub(crate) fn down(self, own: Down) -> Down {
        self.y.saturating_add(if self.by < 1.0 { smaller(own, self.by) } else { own })
    }
}

#[derive(Debug, Clone, Copy)]
struct Wish {
    before: PageBreak,
    behind: PageBreak,
    within: PageBreak,
}

impl Cuts {
    /// Finds them, for pages of this height.
    ///
    /// # Errors
    /// When the work is used up, or the memory.
    pub fn new(
        flow: &Flow,
        (boxes, styled): (&Boxes, &Styled),
        height: Px,
        meter: &mut Meter,
    ) -> Result<Self, Error> {
        let mut finding =
            Finding { flow, boxes, styled, meter, things: vec![], wishes: vec![], heads: vec![] };
        if let Some(root) = flow.root() {
            finding.fragment(root, Stand { y: 0, by: 1.0 })?;
        }
        let Finding { mut things, mut wishes, heads: mut found, .. } = finding;
        let height = Down::from(height.parts()).max(1);
        // One that takes more than a quarter of the page is not shown again, or little else would be.
        found.retain(|head| head.bottom.saturating_sub(head.top) <= height / 4);
        paranoid_unicode::sort(&mut found, |a, b| a.top <= b.top);
        let mut heads: Vec<Head> = Vec::new();
        for head in found {
            if heads.last().is_none_or(|last| last.end <= head.top) {
                // A page does not end right behind it.
                let (before, auto) = (PageBreak::Avoid, PageBreak::Auto);
                let wish = Wish { before, behind: auto, within: auto };
                push(&mut wishes, (head.bottom, head.bottom, wish))?;
                push(&mut heads, head)?;
            }
        }
        paranoid_unicode::sort(&mut things, |a, b| (a.top, a.bottom) <= (b.top, b.bottom));
        let mut places: Vec<Place> = Vec::new();
        let mut last: Option<Thing> = None;
        for &thing in &things {
            if let Some(before) = last
                && before.bottom <= thing.top
            {
                let harm = before.behind.max(thing.before);
                let place = Place { bottom: before.bottom, top: thing.top, harm, is_forced: false };
                push(&mut places, place)?;
            }
            // What reaches furthest down counts, and of those that end together the last.
            last = match last {
                Some(before) if before.bottom > thing.bottom => Some(before),
                _ => Some(thing),
            };
        }
        let mut cuts = Self { things, places, heads, height };
        cuts.wish(&wishes);
        Ok(cuts)
    }

    /// Puts what boxes say of page ends to the places that it is about.
    fn wish(&mut self, wishes: &[(Down, Down, Wish)]) {
        // How many boxes that want to stay whole begin, less those that end, at each place.
        let mut whole: BTreeMap<usize, i64> = BTreeMap::new();
        for &(top, bottom, wish) in wishes {
            let before = self.places.partition_point(|place| place.top < top);
            let behind =
                self.places.partition_point(|place| place.top < bottom || place.top <= top);
            for (at, says) in [(before, wish.before), (behind, wish.behind)] {
                // (The first thing of a chapter has no place before it, nor the last one behind it.)
                let Some(place) = self.places.get_mut(at) else { continue };
                match says {
                    PageBreak::Always => place.is_forced = true,
                    PageBreak::Avoid => place.harm = place.harm.max(Harm::Parted),
                    PageBreak::Auto => {}
                }
            }
            if wish.within == PageBreak::Avoid {
                // From the first place below its top to the last above its bottom.
                let first = self.places.partition_point(|place| place.top <= top);
                if first < behind {
                    let begun = whole.entry(first).or_insert(0);
                    *begun = begun.saturating_add(1);
                    let ended = whole.entry(behind).or_insert(0);
                    *ended = ended.saturating_sub(1);
                }
            }
        }
        let mut open = 0i64;
        for (at, place) in self.places.iter_mut().enumerate() {
            open = open.saturating_add(whole.get(&at).copied().unwrap_or(0));
            if open > 0 {
                place.harm = Harm::Parted;
            }
        }
    }

    /// The page that begins with what stands at `from`, or below it. `None` if nothing does.
    #[must_use]
    pub fn page(&self, from: Down, after: Down) -> Option<Page> {
        let first = self.things.partition_point(|thing| thing.top < from);
        let from = self.things.get(first)?.top;
        let before = self.heads.partition_point(|head| head.bottom <= from);
        let head = before.checked_sub(1).and_then(|at| self.heads.get(at));
        let head = head.filter(|head| from < head.end).map(|head| (head.top, head.bottom));
        let high = head.map_or(0, |(top, bottom)| bottom.saturating_sub(top));
        let height = self.height.saturating_sub(high);
        let limit = from.saturating_add(height);
        let begin = self.places.partition_point(|place| place.top <= from);
        let end = self.places.partition_point(|place| place.bottom <= limit).max(begin);
        let on_page = self.places.get(begin..end).unwrap_or_default();
        if let Some(forced) = on_page.iter().find(|place| place.is_forced) {
            return Some(Page { from, to: forced.bottom, after, head });
        }
        // Everything that is left fits.
        let left = self.things.get(first..).unwrap_or_default();
        if end == self.places.len() && left.iter().all(|thing| thing.bottom <= limit) {
            let to = left.iter().map(|thing| thing.bottom).max().unwrap_or(limit);
            return Some(Page { from, to, after, head });
        }
        let half = from.saturating_add(height / 2);
        let lower = on_page.iter().rev().take_while(|place| place.bottom >= half);
        // The best in the lower half, and of those the last; or else the last there is.
        let best = lower.fold(None::<Place>, |best, place| match best {
            Some(best) if best.harm <= place.harm => Some(best),
            _ => Some(*place),
        });
        let to = match best.or_else(|| on_page.last().copied()) {
            Some(place) => place.bottom,
            // Something stands across everywhere: cells beside each other, whose lines do not stand at one height. Each is cut
            // between lines of its own.
            None => limit,
        };
        Some(Page { from, to, after, head })
    }

    /// Where the page after this one begins: with the first thing that this does not show. `None` if it is the last.
    #[must_use]
    pub fn behind(&self, page: Page) -> Option<Down> {
        let first = self.things.partition_point(|thing| thing.top < page.from);
        let rest = self.things.get(first..)?;
        // (One that is higher than a page is shown as far as that goes, and then it is done: nothing is come to twice.)
        let is_left = |thing: &&Thing| thing.bottom > page.to && thing.top > page.from;
        rest.iter().find(is_left).map(|thing| thing.top)
    }

    /// All pages from the first on, and whether they show all there is: no more pages than allowed, and nothing higher than one.
    ///
    /// # Errors
    /// When the work is used up, or the memory.
    pub fn pages(&self, meter: &mut Meter) -> Result<(Vec<Page>, bool), Error> {
        let mut pages: Vec<Page> = Vec::new();
        let (mut from, mut after) = (Down::MIN, Down::MIN);
        while let Some(page) = self.page(from, after) {
            if pages.len() >= MAX_PAGES {
                return Ok((pages, false));
            }
            // What is looked at is on this page, or not much beyond it.
            let first = self.things.partition_point(|thing| thing.top < page.from);
            let last = self.things.partition_point(|thing| thing.top <= page.to);
            let count = u64::try_from(last.saturating_sub(first)).unwrap_or(u64::MAX);
            spend(meter, count.saturating_add(1).saturating_mul(THING_WORK))?;
            push(&mut pages, page)?;
            let Some(next) = self.behind(page) else { break };
            (from, after) = (next, page.to);
        }
        let fits = |thing: &Thing| thing.bottom.saturating_sub(thing.top) <= self.height;
        Ok((pages, self.things.iter().all(fits)))
    }
}

impl Finding<'_> {
    fn fragment(&mut self, fragment: &Fragment, stand: Stand) -> Result<(), Error> {
        let count = fragment.areas.len().saturating_add(fragment.lines.len());
        let count = count.saturating_add(fragment.inner.len()).saturating_add(1);
        let count = u64::try_from(count).unwrap_or(u64::MAX);
        spend(self.meter, count.saturating_mul(THING_WORK))?;
        for area in &fragment.areas {
            self.area(area, stand)?;
        }
        for head in &fragment.heads {
            let [top, bottom, end] = [head.top, head.bottom, head.end].map(|at| stand.down(at));
            push(&mut self.heads, Head { top, bottom, end })?;
        }
        // How many lines each box has here, and at which of them we are.
        let mut counts: BTreeMap<BoxId, (u16, u16)> = BTreeMap::new();
        for line in &fragment.lines {
            let count = counts.entry(line.of).or_insert((0, 0));
            count.0 = count.0.saturating_add(1);
        }
        for line in &fragment.lines {
            let Some(count) = counts.get_mut(&line.of) else { continue };
            let (all, number) = *count;
            count.1 = number.saturating_add(1);
            let style = self.style(line.of).map(|style| self.styled.style_of(style));
            let (orphans, widows) = style.map_or((0, 0), |style| (style.orphans, style.widows));
            // (The first line has all of its box behind it, and the cut before it parts nothing.)
            let few = |before: u16| {
                let is_within = before > 0 && before < all;
                if is_within && (before < orphans || all.saturating_sub(before) < widows) {
                    Harm::Few
                } else {
                    Harm::None
                }
            };
            let top = stand.down(line.top);
            let bottom = stand.down(line.top.saturating_add(line.height.parts().into()));
            let thing = Thing {
                top,
                bottom: bottom.max(top),
                before: few(number),
                behind: few(number.saturating_add(1)),
            };
            push(&mut self.things, thing)?;
        }
        for (_, top, id) in &fragment.inner {
            if let Some(inner) = self.flow.get(*id) {
                let by = stand.by * inner.smaller.unwrap_or(1.0);
                self.fragment(inner, Stand { y: stand.down(*top), by })?;
            }
        }
        Ok(())
    }

    fn style(&self, id: BoxId) -> Option<StyleId> {
        self.boxes.get(id).map(|block| block.style)
    }

    fn area(&mut self, area: &Area, stand: Stand) -> Result<(), Error> {
        let Some(block) = self.boxes.get(area.of) else { return Ok(()) };
        let style = self.styled.style_of(block.style);
        let top = stand.down(area.top);
        let bottom = stand.down(area.top.saturating_add(area.height.max(0)));
        let none = Harm::None;
        if let Inside::Picture(_) = block.inside {
            push(&mut self.things, Thing { top, bottom, before: none, behind: none })?;
        } else if !block.is_nameless && is_seen(style) {
            // Its edges stay with what is in it.
            let parted = Harm::Parted;
            push(&mut self.things, Thing { top, bottom: top, before: none, behind: parted })?;
            push(&mut self.things, Thing { top: bottom, bottom, before: parted, behind: none })?;
        }
        let wish = Wish {
            before: style.break_before,
            behind: style.break_after,
            within: style.break_inside,
        };
        let says =
            [wish.before, wish.behind, wish.within].iter().any(|one| *one != PageBreak::Auto);
        if says && !block.is_nameless {
            push(&mut self.wishes, (top, bottom, wish))?;
        }
        Ok(())
    }
}

/// Whether a box itself is seen, and not only what is in it.
pub(crate) fn is_seen(style: &Style) -> bool {
    let borders = [
        (style.border_top_style, style.border_top_width),
        (style.border_right_style, style.border_right_width),
        (style.border_bottom_style, style.border_bottom_width),
        (style.border_left_style, style.border_left_width),
    ];
    let is_drawn = |(kind, width): (BorderStyle, Px)| {
        !matches!(kind, BorderStyle::None | BorderStyle::Hidden) && width > Px::default()
    };
    let is_clear = |paint: Paint| paint == Paint::Is(Colour::CLEAR);
    borders.into_iter().any(is_drawn)
        || !is_clear(style.background_color)
        || style.background_image.is_some()
}
