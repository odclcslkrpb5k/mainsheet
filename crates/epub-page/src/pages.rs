//! Where a chapter is cut into pages (docs/plan-epub.md §6): in one straight line through everything that stands at that height, so that
//! what goes around a picture never comes to lie on it. A cut crosses no line and no picture.
//!
//! All places where a cut may be are found once. Then each page looks for the best of those that are on it, in one look back.

use crate::flow::{Area, Down, Flow, Fragment, Head, Line, Seen, smaller};
use crate::{BoxId, Boxes, Error, Inside, StyleId, Styled, push, spend};
use mainsheet_css::{BorderStyle, Colour, Meter, PageBreak, Paint, Px, Style};
use std::collections::BTreeMap;

/// Units of work for a line or a box: found, sorted, and looked at for the places beside it.
const THING_WORK: u64 = 400;
/// The most pages of one chapter. What lies beyond is not shown, and the title says that text is missing.
const MAX_PAGES: usize = 10_000;
/// What a line may go over the paper, in pixels of CSS, before that is told: less than any letter is wide.
const SLACK: f64 = 1.0;
/// And what one thing may be higher than the page, 4 pixels.
const LOW: Down = 4 * 64;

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
    /// No page comes behind it: what would stand below its end is on it too.
    pub is_last: bool,
    /// Something that should be on it is not: it goes over the edge, or is higher than the page.
    pub lacks: bool,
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
    /// Boxes that stand by themselves: the place whose page they are on, and where they end.
    placed: Vec<(Down, Down)>,
    /// Where lines stand that go over the edge of the paper.
    beside: Vec<Down>,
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
    placed: Vec<(Down, Down)>,
    /// From where to where the paper goes, in pixels of CSS, and where lines stand that go beyond that.
    paper: (f64, f64),
    beside: Vec<Down>,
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
        (height, paper): (Px, (Px, Px)),
        meter: &mut Meter,
    ) -> Result<Self, Error> {
        let mut finding = Finding {
            flow,
            boxes,
            styled,
            meter,
            things: vec![],
            wishes: vec![],
            heads: vec![],
            placed: vec![],
            paper: (paper.0.pixels() - SLACK, paper.1.pixels() + SLACK),
            beside: vec![],
        };
        if flow.is_from_top {
            let none = Harm::None;
            push(&mut finding.things, Thing { top: 0, bottom: 0, before: none, behind: none })?;
        }
        if let Some(root) = flow.root() {
            finding.fragment(root, Stand { y: 0, by: 1.0 }, 0.0)?;
        }
        let Finding { mut things, mut wishes, heads: mut found, placed, mut beside, .. } = finding;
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
        beside.sort_unstable();
        let mut cuts = Self { things, places, heads, height, placed, beside };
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
            return Some(Page {
                from,
                to: forced.bottom,
                after,
                head,
                is_last: false,
                lacks: false,
            });
        }
        // Everything that is left fits.
        let left = self.things.get(first..).unwrap_or_default();
        if end == self.places.len() && left.iter().all(|thing| thing.bottom <= limit) {
            let to = left.iter().map(|thing| thing.bottom).max().unwrap_or(limit);
            return Some(Page { from, to, after, head, is_last: false, lacks: false });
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
        Some(Page { from, to, after, head, is_last: false, lacks: false })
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

    /// All pages from the first on, and whether they show all there is: no more pages than allowed, nothing higher than one, and nothing beside one.
    /// Each page that lacks something says so.
    ///
    /// # Errors
    /// When the work is used up, or the memory.
    pub fn pages(&self, meter: &mut Meter) -> Result<(Vec<Page>, bool), Error> {
        let mut pages: Vec<Page> = Vec::new();
        let (mut from, mut after) = (Down::MIN, Down::MIN);
        while let Some(mut page) = self.page(from, after) {
            if pages.len() >= MAX_PAGES {
                if let Some(last) = pages.last_mut() {
                    last.lacks = true;
                }
                break;
            }
            // What is looked at is on this page, or not much beyond it.
            let first = self.things.partition_point(|thing| thing.top < page.from);
            let last = self.things.partition_point(|thing| thing.top <= page.to);
            let count = u64::try_from(last.saturating_sub(first)).unwrap_or(u64::MAX);
            spend(meter, count.saturating_add(1).saturating_mul(THING_WORK))?;
            let things = self.things.get(first..last).unwrap_or_default();
            // (What begins where it ends is on the next one. And what is over by less than any letter is high is not missed.)
            let most = self.height.saturating_add(LOW);
            let is_higher = |thing: &Thing| {
                thing.top < page.to && thing.bottom.saturating_sub(thing.top) > most
            };
            // (What stands by itself may have its place between two pages.)
            let behind = self.beside.partition_point(|top| *top < page.after);
            page.lacks = things.iter().any(is_higher)
                || self.beside.get(behind).is_some_and(|top| *top < page.to);
            push(&mut pages, page)?;
            let Some(next) = self.behind(page) else { break };
            (from, after) = (next, page.to);
        }
        if let Some(last) = pages.last_mut() {
            last.is_last = true;
        }
        // (What stands by itself is on one page, and ends with that.)
        for &(anchor, bottom) in &self.placed {
            spend(meter, THING_WORK)?;
            let behind = pages.partition_point(|page| page.after <= anchor);
            if let Some(page) = behind.checked_sub(1).and_then(|at| pages.get_mut(at)) {
                page.lacks |= bottom > page.from.max(0).saturating_add(self.height);
            }
        }
        let is_all = !pages.iter().any(|page| page.lacks);
        Ok((pages, is_all))
    }
}

impl Finding<'_> {
    fn fragment(&mut self, fragment: &Fragment, stand: Stand, x: f64) -> Result<(), Error> {
        let count = fragment.areas.len().saturating_add(fragment.lines.len());
        let count = count.saturating_add(fragment.inner.len()).saturating_add(1);
        let count = u64::try_from(count).unwrap_or(u64::MAX);
        spend(self.meter, count.saturating_mul(THING_WORK))?;
        let work = u64::try_from(fragment.hidden_work()).unwrap_or(u64::MAX);
        spend(self.meter, work)?;
        // (What is painted beside its place takes its room there all the same.)
        let still = |_: usize| (0, 0);
        let seen_lines = fragment.seen(|one| &one.lines, fragment.lines.len(), still);
        let seen_inner = fragment.seen(|one| &one.inner, fragment.inner.len(), still);
        let seen_areas = fragment.seen(|one| &one.areas, fragment.areas.len(), still);
        for (at, area) in fragment.areas.iter().enumerate() {
            if Self::is_hidden(seen_areas.as_ref(), at, (area.top, area.height)) {
                continue;
            }
            self.area(area, stand)?;
        }
        for placed in &fragment.placed {
            if let Some(inner) = self.flow.get(placed.fragment) {
                let anchor = stand.down(placed.anchor);
                let own = Stand { y: stand.down(placed.top), by: stand.by };
                let bottom = self.alone(inner, own, x + placed.x.pixels() * stand.by, anchor)?;
                push(&mut self.placed, (anchor, bottom))?;
            }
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
        for (at, line) in fragment.lines.iter().enumerate() {
            let held = seen_lines.as_ref().and_then(|all| *all.get(at)?);
            if Self::is_hidden(seen_lines.as_ref(), at, (line.top, line.height.parts().into())) {
                continue;
            }
            if held.is_none() && self.is_beside(fragment, line, (stand.by, x)) {
                push(&mut self.beside, stand.down(line.top))?;
            }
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
            let bottom = line.top.saturating_add(line.height.parts().into());
            let bottom = stand.down(held.map_or(bottom, |held| bottom.min(held.bottom)));
            let thing = Thing {
                top,
                bottom: bottom.max(top),
                before: few(number),
                behind: few(number.saturating_add(1)),
            };
            push(&mut self.things, thing)?;
        }
        for (at, (right, top, id)) in fragment.inner.iter().enumerate() {
            if let Some(inner) = self.flow.get(*id)
                && !Self::is_hidden(seen_inner.as_ref(), at, (*top, inner.height))
            {
                let by = stand.by * inner.smaller.unwrap_or(1.0);
                let x = x + right.pixels() * stand.by;
                self.fragment(inner, Stand { y: stand.down(*top), by }, x)?;
            }
        }
        Ok(())
    }

    /// Whether a line goes over an edge of the paper. One that is beside it altogether, on the left, was meant not to be seen.
    fn is_beside(&self, fragment: &Fragment, line: &Line, (by, x): (f64, f64)) -> bool {
        let stretches = fragment.stretches.get(line.stretches.clone()).unwrap_or_default();
        let (Some(first), Some(last)) = (stretches.first(), stretches.last()) else { return false };
        let from = x + first.x.pixels() * by;
        let to = x + (last.x.pixels() + last.width.pixels()) * by;
        to > self.paper.1 || (from < self.paper.0 && to > self.paper.0)
    }

    /// Goes over what stands by itself, on the page where `anchor` is: where the last line or picture in it ends, and whether a line goes over an edge.
    fn alone(
        &mut self,
        fragment: &Fragment,
        stand: Stand,
        x: f64,
        anchor: Down,
    ) -> Result<Down, Error> {
        let count = fragment.lines.len().saturating_add(fragment.inner.len());
        let count = count.saturating_add(fragment.areas.len()).saturating_add(1);
        spend(self.meter, u64::try_from(count).unwrap_or(u64::MAX).saturating_mul(THING_WORK))?;
        let mut end = Down::MIN;
        // (Of boxes that hide something nobody asks how much.)
        let is_open = fragment.hidden.is_empty();
        for line in fragment.lines.iter().filter(|_| is_open) {
            end = end.max(stand.down(line.top.saturating_add(line.height.parts().into())));
            if self.is_beside(fragment, line, (stand.by, x)) {
                push(&mut self.beside, anchor)?;
            }
        }
        for area in &fragment.areas {
            let block = self.boxes.get(area.of);
            if block.is_some_and(|block| matches!(block.inside, Inside::Picture(_))) {
                end = end.max(stand.down(area.top.saturating_add(area.height)));
            }
        }
        let inner = fragment.inner.iter().map(|(x, top, id)| (*x, *top, *id));
        let placed = fragment.placed.iter().map(|one| (one.x, one.top, one.fragment));
        for (right, top, id) in inner.chain(placed).filter(|_| is_open) {
            if let Some(inner) = self.flow.get(id) {
                let own = Stand { y: stand.down(top), by: stand.by * inner.smaller.unwrap_or(1.0) };
                end = end.max(self.alone(inner, own, x + right.pixels() * stand.by, anchor)?);
            }
        }
        Ok(end)
    }

    /// Whether nothing of something is seen, as the box that it is in hides it.
    fn is_hidden(all: Option<&Vec<Option<Seen>>>, at: usize, (top, height): (Down, Down)) -> bool {
        let Some(seen) = all.and_then(|all| *all.get(at)?) else { return false };
        seen.is_empty() || top >= seen.bottom || top.saturating_add(height.max(1)) <= seen.top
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
