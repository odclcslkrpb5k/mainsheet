//! A walk over a page of a chapter: everything that lies on it, in the order in which it is painted, and where (docs/plan-epub.md §7). The
//! painter goes it, and who asks what is at a place, or what a page says.

use crate::flow::{Area, Down, Flow, Fragment, Line, Mark, Seen, Shift};
use crate::pages::{Page, Stand};
use mainsheet_css::Px;
use mainsheet_raster::{Exhausted, Point, Transform};

/// Where a page is painted, and how large.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// Pixels of the device for one of CSS's.
    pub scale: f64,
    /// Where what is on the page begins, in pixels of the device.
    pub left: f64,
    pub top: f64,
}

/// What is painted of a chapter: a part of it, from one height to another.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Window {
    pub(crate) page: Page,
    /// Not the page's own part, but the head of a table that goes on there.
    pub(crate) is_head: bool,
}

impl Window {
    /// All of a chapter.
    pub(crate) const EVERYWHERE: Self = Self {
        page: Page {
            from: Down::MIN,
            to: Down::MAX,
            after: Down::MIN,
            head: None,
            is_last: false,
            lacks: false,
        },
        is_head: false,
    };

    /// The windows of a page one below the other, each with where it begins and ends on the device.
    pub(crate) fn of(page: Page, look: Look) -> impl Iterator<Item = (Self, f64, f64)> {
        let heads = page.head.map(|_| Self { page, is_head: true });
        let windows = heads.into_iter().chain([Self { page, is_head: false }]);
        windows.scan(look.top, move |top, window| {
            let (from, to) = window.ends();
            let begin = *top;
            *top += pixels(to.saturating_sub(from)) * look.scale;
            Some((window, begin, *top))
        })
    }

    pub(crate) fn ends(&self) -> (Down, Down) {
        match self.page.head.filter(|_| self.is_head) {
            Some(head) => head,
            None => (self.page.from, self.page.to),
        }
    }

    /// Whether a line or a picture is in it.
    pub(crate) fn shows(&self, top: Down, bottom: Down) -> bool {
        if self.is_head {
            let (from, to) = self.ends();
            from <= top && bottom <= to
        } else {
            self.page.shows(top, bottom)
        }
    }

    /// Whether something ends before it does.
    pub(crate) fn holds(&self, top: Down, bottom: Down) -> bool {
        let (from, to) = self.ends();
        from <= top && bottom <= to
    }

    /// Whether what stands by itself is on this page, by where it would stand if it did not: pages have what is between them as well.
    fn has(&self, anchor: Down) -> bool {
        let (from, to) = self.ends();
        if self.is_head {
            return (from..to).contains(&anchor);
        }
        self.page.after <= anchor && (anchor < to || self.page.is_last)
    }

    /// Whether it is that of something that is on its page as a whole.
    pub(crate) fn is_everywhere(&self) -> bool {
        self.page.to == Down::MAX
    }

    /// Whether anything of a background is in it.
    pub(crate) fn meets(&self, top: Down, bottom: Down) -> bool {
        let (from, to) = self.ends();
        top < to && bottom > from
    }
}

/// Where a fragment is: how far right and down in the chapter, and how much smaller; and what takes its pixels to the device.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Place {
    pub(crate) x: f64,
    pub(crate) stand: Stand,
    pub(crate) to_device: Transform,
    /// What is seen of it, in pixels of the device, if something that it is in hides the rest.
    pub(crate) seen: Option<Sides>,
}

pub(crate) fn pixels(down: Down) -> f64 {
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
    visit: &mut dyn Visit,
) -> Result<Vec<(Down, Down)>, Exhausted> {
    let mut all: Vec<(Down, Down)> = Vec::new();
    if shifts.is_empty() {
        return Ok(all);
    }
    visit.spend(shifts.len().saturating_add(count))?;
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

/// A rectangle in pixels: left, top, right, bottom.
pub(crate) type Sides = [f64; 4];

/// Who goes over a page.
pub(crate) trait Visit {
    /// Pays for what is gone through.
    fn spend(&mut self, units: usize) -> Result<(), Exhausted>;

    /// A box. It may lie in the window in part, or not at all: see [`Window::meets`].
    fn area(&mut self, area: &Area, place: Place, window: &Window) -> Result<(), Exhausted>;

    /// A line that is in the window.
    fn line(&mut self, of: &Fragment, line: &Line, place: Place) -> Result<(), Exhausted>;

    /// The mark of an item, in the window.
    fn mark(&mut self, mark: &Mark, place: Place) -> Result<(), Exhausted>;
}

impl Place {
    /// A rectangle in pixels of the device, each side on the nearest whole one.
    pub(crate) fn whole(self, [left, top, right, bottom]: Sides) -> Sides {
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
            seen: self.seen,
        }
    }

    /// The same with what else hides something of it; `None` if nothing of it is seen.
    fn held(self, seen: Option<&Vec<Option<Seen>>>, at: usize) -> Option<Self> {
        let Some(own) = seen.and_then(|all| *all.get(at)?) else { return Some(self) };
        if own.is_empty() {
            return None;
        }
        let [left, top, right, bottom] =
            self.whole([pixels(own.left), pixels(own.top), pixels(own.right), pixels(own.bottom)]);
        let all = [f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY];
        let [on_left, above, on_right, below] = self.seen.unwrap_or(all);
        let seen = [left.max(on_left), top.max(above), right.min(on_right), bottom.min(below)];
        (seen[0] < seen[2] && seen[1] < seen[3]).then_some(Self { seen: Some(seen), ..self })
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

/// Goes over what of a chapter is in a window that begins `top` pixels down the device.
pub(crate) fn walk(
    flow: &Flow,
    window: Window,
    (look, top): (Look, f64),
    visit: &mut dyn Visit,
) -> Result<(), Exhausted> {
    let Some(root) = flow.root() else { return Ok(()) };
    let (from, _) = window.ends();
    let stand = Stand { y: 0, by: 1.0 };
    let y = pixels(0i64.saturating_sub(from));
    let scale = look.scale;
    let to_device = Transform::new(scale, 0.0, 0.0, scale, look.left, top + y * scale);
    fragment(flow, root, Place { x: 0.0, stand, to_device, seen: None }, &window, visit)
}

fn fragment(
    flow: &Flow,
    fragment: &Fragment,
    place: Place,
    window: &Window,
    visit: &mut dyn Visit,
) -> Result<(), Exhausted> {
    let Fragment { areas, inner, lines, marks, shifts, .. } = fragment;
    let count = areas.len().saturating_add(inner.len()).saturating_add(lines.len());
    // (All of a chapter is gone through for each page, and mostly passed over.)
    visit.spend(count.saturating_add(marks.len()).saturating_add(1))?;
    let of_areas = sums(shifts, |one| &one.areas, areas.len(), visit)?;
    let of_inner = sums(shifts, |one| &one.inner, inner.len(), visit)?;
    let of_lines = sums(shifts, |one| &one.lines, lines.len(), visit)?;
    let of_marks = sums(shifts, |one| &one.marks, marks.len(), visit)?;
    // What is in boxes that hide what does not fit: those are painted beside their places with all that is in them.
    visit.spend(fragment.hidden_work())?;
    let moved = |at: usize| of_areas.get(at).copied().unwrap_or_default();
    let seen_areas = fragment.seen(|one| &one.areas, areas.len(), moved);
    let seen_inner = fragment.seen(|one| &one.inner, inner.len(), moved);
    let seen_lines = fragment.seen(|one| &one.lines, lines.len(), moved);
    let seen_marks = fragment.seen(|one| &one.marks, marks.len(), moved);
    let seen_placed = fragment.seen(|one| &one.placed, fragment.placed.len(), moved);
    for (at, area) in areas.iter().enumerate() {
        let Some(held) = place.held(seen_areas.as_ref(), at) else { continue };
        visit.area(area, held.moved(&of_areas, at), window)?;
    }
    for (at, (x, top, id)) in inner.iter().enumerate() {
        let Some(inner) = flow.get(*id) else { continue };
        let Some(held) = place.held(seen_inner.as_ref(), at) else { continue };
        let place = held.moved(&of_inner, at);
        self::fragment(flow, inner, place.within(*x, *top, inner), window, visit)?;
    }
    for (at, line) in lines.iter().enumerate() {
        let bottom = line.top.saturating_add(line.height.parts().into());
        if window.shows(place.stand.down(line.top), place.stand.down(bottom))
            && let Some(held) = place.held(seen_lines.as_ref(), at)
        {
            visit.line(fragment, line, held.moved(&of_lines, at))?;
        }
    }
    for (at, mark) in marks.iter().enumerate() {
        if window.shows(place.stand.down(mark.top), place.stand.down(mark.bottom))
            && let Some(held) = place.held(seen_marks.as_ref(), at)
        {
            visit.mark(mark, held.moved(&of_marks, at))?;
        }
    }
    for (at, placed) in fragment.placed.iter().enumerate() {
        let anchor = place.stand.down(placed.anchor);
        if let Some(inner) = flow.get(placed.fragment)
            && window.has(anchor)
            && let Some(held) = place.held(seen_placed.as_ref(), at)
        {
            // (It is whole on the page that it belongs to.)
            let place = held.within(placed.x, placed.top, inner);
            self::fragment(flow, inner, place, &Window::EVERYWHERE, visit)?;
        }
    }
    Ok(())
}
