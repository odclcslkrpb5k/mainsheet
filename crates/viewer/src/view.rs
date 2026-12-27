//! Navigation and layout: which page shows, at what scale, which part of it, and where in the
//! window. Pure arithmetic on numbers the viewer trusts (its window) and numbers it does not
//! (page sizes from the helper), so every result is clamped to sane ranges.

/// Space between the page and the window's edges when the page fits, in pixels.
pub const MARGIN: u32 = 8;

/// The largest side of a render, in pixels: the framebuffer is `FRAMEBUFFER_SIDE²` pixels, so a
/// viewport never exceeds it whatever the window's size.
pub const FRAMEBUFFER_SIDE: u32 = 8192;

/// The scale a page opens at when the screen has room: 96 pixels per inch, the conventional
/// desktop resolution, so a page appears at its printed size on a typical monitor.
const OPENING_PIXELS_PER_POINT: f64 = 96.0 / 72.0;

/// The share of the screen a new window may take at most.
const SCREEN_SHARE: f64 = 0.9;

/// Each zoom step multiplies the scale by this: eight steps make about six times.
const ZOOM_STEP: f64 = 1.25;

/// Zoom steps out from fitting the window (a fifth as large at most) and in (about 27 times).
const ZOOM_OUT_STEPS: i32 = -7;
const ZOOM_IN_STEPS: i32 = 15;

/// A page size the helper reports is taken within these bounds, in points (1/72 inch): from a
/// hundredth of an inch to the PDF maximum of 200 inches times a user unit of 75.
const MIN_POINTS: f64 = 0.72;
const MAX_POINTS: f64 = 14_400.0 * 75.0;

/// How far a selection that is drawn past the window's edge pulls the page along at a time, in pixels: at the
/// edge itself, where a pointer on a full screen can go no further, and at most.
const PULL: u32 = 8;
const MAX_PULL: u32 = 60;

/// Pixels past the edge that pull it by one more.
const PULL_BY: u32 = 4;

/// The share of the window one scroll step moves.
const SCROLL_SHARE: f64 = 0.1;

/// What the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    NextPage,
    PreviousPage,
    FirstPage,
    LastPage,
    Up,
    Down,
    Left,
    Right,
    ZoomIn,
    ZoomOut,
    ZoomFit,
}

/// Where a page goes: the render to ask for, and where to show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// The resolution to render at, in thousandths of a dot per inch.
    pub dpi_milli: u32,
    /// The part of the page, in its pixels at that resolution: x, y, width, height.
    pub viewport: (u32, u32, u32, u32),
    /// Where the viewport's top left goes in the window.
    pub dest: (i32, i32),
}

/// The page as it lay under the pointer when it was taken hold of: what a drag is measured from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hold {
    /// The viewport's top left then, in page pixels.
    start: (u32, u32),
}

/// A place in the document, to come back to: a page, and the part of it at the window's top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    page: u32,
    scroll: (f64, f64),
}

/// The navigation state.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pages: u32,
    page: u32,
    zoom: i32,
    /// The viewport's top left in page pixels, kept as a fraction of the page so that a zoom
    /// keeps the same spot in view.
    scroll: (f64, f64),
    window: (u32, u32),
}

/// A page size from the helper, made sane.
fn sane(points: f64) -> f64 {
    if points.is_finite() { points.clamp(MIN_POINTS, MAX_POINTS) } else { MIN_POINTS }
}

/// `v` rounded up to a whole number of pixels, within `1..=u32::MAX`.
fn pixels(v: f64) -> u32 {
    let v = v.ceil();
    if v >= f64::from(u32::MAX) {
        u32::MAX
    } else if v >= 1.0 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked above to be within 1..u32::MAX"
        )]
        let p = v as u32;
        p
    } else {
        1
    }
}

/// `v` rounded down to a whole number of pixels, within `0..=u32::MAX`.
fn floor_pixels(v: f64) -> u32 {
    if v >= 1.0 { pixels(v.floor()) } else { 0 }
}

/// The window size a page should open with on a screen of `screen` pixels.
#[must_use]
pub fn opening_window(page: (f64, f64), screen: (u32, u32)) -> (u32, u32) {
    let (w, h) = (sane(page.0), sane(page.1));
    let room = |side: u32| (f64::from(side) * SCREEN_SHARE - f64::from(2 * MARGIN)).max(1.0);
    let scale = OPENING_PIXELS_PER_POINT.min(room(screen.0) / w).min(room(screen.1) / h);
    let margin = 2 * MARGIN;
    (pixels(w * scale).saturating_add(margin), pixels(h * scale).saturating_add(margin))
}

impl View {
    /// A view of `pages` pages in a window of `window` pixels, at the first page, fitted.
    #[must_use]
    pub fn new(pages: u32, window: (u32, u32)) -> Self {
        Self { pages: pages.max(1), page: 0, zoom: 0, scroll: (0.0, 0.0), window }
    }

    #[must_use]
    pub fn page(&self) -> u32 {
        self.page
    }

    #[must_use]
    pub fn pages(&self) -> u32 {
        self.pages
    }

    /// The document has `pages` pages by now.
    pub fn set_pages(&mut self, pages: u32) {
        self.pages = pages.max(1);
        self.page = self.page.min(self.pages.saturating_sub(1));
    }

    /// What shows now, to [`View::return_to`].
    #[must_use]
    pub fn place(&self) -> Place {
        Place { page: self.page, scroll: self.scroll }
    }

    /// Shows `place` again, at the present zoom.
    pub fn return_to(&mut self, place: Place) {
        self.go(place.page.min(self.pages.saturating_sub(1)), place.scroll);
    }

    pub fn resize(&mut self, window: (u32, u32)) {
        self.window = window;
    }

    /// The scale, in pixels per point, for a page of `page` points.
    fn scale(&self, page: (f64, f64)) -> f64 {
        let (w, h) = (sane(page.0), sane(page.1));
        let room = |side: u32| f64::from(side.saturating_sub(2 * MARGIN).max(1));
        let fit = (room(self.window.0) / w).min(room(self.window.1) / h);
        fit * ZOOM_STEP.powi(self.zoom)
    }

    /// The zoom in percent of the page's printed size (96 pixels an inch), at least 1.
    #[must_use]
    pub fn percent(&self, page: (f64, f64)) -> u32 {
        pixels((self.scale(page) / OPENING_PIXELS_PER_POINT * 100.0).round())
    }

    /// The page's size in whole pixels at the present scale.
    fn full(&self, page: (f64, f64)) -> (u32, u32) {
        let scale = self.scale(page);
        (pixels(sane(page.0) * scale), pixels(sane(page.1) * scale))
    }

    /// Whether `page` is larger than the window, so that there is something to drag into it.
    #[must_use]
    pub fn can_pan(&self, page: (f64, f64)) -> bool {
        let full = self.full(page);
        let room = |window: u32| window.saturating_sub(2 * MARGIN);
        full.0 > room(self.window.0) || full.1 > room(self.window.1)
    }

    /// The place on the page under `at` (window pixels), in points from its top left as shown; `None`
    /// beside the page.
    #[must_use]
    pub fn point(&self, at: (i32, i32), page: (f64, f64)) -> Option<(f64, f64)> {
        let Layout { viewport: (x, y, width, height), dest, .. } = self.layout(page);
        let scale = self.scale(page);
        let axis = |at: i32, dest: i32, start: u32, length: u32| {
            let inside = u32::try_from(at.checked_sub(dest)?).ok().filter(|v| *v < length)?;
            // The middle of the pixel.
            Some((f64::from(start) + f64::from(inside) + 0.5) / scale)
        };
        Some((axis(at.0, dest.0, x, width)?, axis(at.1, dest.1, y, height)?))
    }

    /// The place on the page nearest to `at` (window pixels), in points from its top left as shown.
    #[must_use]
    pub fn nearest(&self, at: (i32, i32), page: (f64, f64)) -> (f64, f64) {
        let Layout { viewport: (x, y, width, height), dest, .. } = self.layout(page);
        let scale = self.scale(page);
        let axis = |at: i32, dest: i32, start: u32, length: u32| {
            let inside = (f64::from(at) + 0.5 - f64::from(dest)).clamp(0.0, f64::from(length));
            (f64::from(start) + inside) / scale
        };
        (axis(at.0, dest.0, x, width), axis(at.1, dest.1, y, height))
    }

    /// Where the part `[x0, y0, x1, y1]` of the page (in points from its top left as shown) is in the
    /// window: x, y, width and height; `None` if none of it shows.
    #[must_use]
    pub fn area(&self, part: [f64; 4], page: (f64, f64)) -> Option<(i32, i32, u32, u32)> {
        let Layout { viewport: (x, y, width, height), dest, .. } = self.layout(page);
        let scale = self.scale(page);
        let [x0, y0, x1, y1] = part;
        if !(x1 > x0 && y1 > y0) {
            return None;
        }
        let axis = |from: f64, to: f64, dest: i32, start: u32, length: u32| {
            let within =
                |v: f64| floor_pixels((v - f64::from(start)).clamp(0.0, f64::from(length)));
            let (from, to) = (within(from * scale), within((to * scale).ceil()));
            let at = dest.saturating_add(i32::try_from(from).ok()?);
            Some((at, to.checked_sub(from).filter(|length| *length > 0)?))
        };
        let (left, width) = axis(x0, x1, dest.0, x, width)?;
        let (top, height) = axis(y0, y1, dest.1, y, height)?;
        Some((left, top, width, height))
    }

    /// Goes to page `to`, whose size is `page`, so that `part` of it shows: not at all if it does already,
    /// else with it in the middle of the window, or as near as it can be.
    pub fn reveal(&mut self, to: u32, part: [f64; 4], page: (f64, f64)) {
        if to >= self.pages {
            return;
        }
        let [x0, y0, x1, y1] = part;
        let scale = self.scale(page);
        let (x, y, width, height) = self.layout(page).viewport;
        let inside = |from: f64, to: f64, start: u32, length: u32| {
            let (start, length) = (f64::from(start), f64::from(length));
            from * scale >= start && to * scale <= start + length
        };
        if to == self.page && inside(x0, x1, x, width) && inside(y0, y1, y, height) {
            return;
        }
        let start = |from: f64, to: f64, window: u32, points: f64| {
            let share = f64::from(window) / (sane(points) * scale);
            let start = f64::midpoint(from, to) / sane(points) - share / 2.0;
            let end = (1.0 - share).max(0.0);
            if start.is_finite() { start.clamp(0.0, end) } else { 0.0 }
        };
        let (wide, high) = self.window;
        self.go(to, (start(x0, x1, wide, page.0), start(y0, y1, high, page.1)));
    }

    /// Goes to page `to`, whose size is `page`, with the place `top` points down it at the window's
    /// top, or as near as it can be. A page that is not there is not gone to.
    pub fn jump(&mut self, to: u32, top: f64, page: (f64, f64)) {
        if to >= self.pages {
            return;
        }
        let full = f64::from(self.full(page).1);
        let end = (1.0 - f64::from(self.window.1) / full).max(0.0);
        let top = if top.is_finite() { top / sane(page.1) } else { 0.0 };
        self.go(to, (self.scroll.0, top.clamp(0.0, end)));
    }

    /// Takes hold of the page, to [`View::drag`] it.
    #[must_use]
    pub fn hold(&self, page: (f64, f64)) -> Hold {
        let (x, y, _, _) = self.layout(page).viewport;
        Hold { start: (x, y) }
    }

    /// Moves the page held at `hold` by `by` pixels from where it was then, and no further than its
    /// edges: always counted from there, so that the page stays under the pointer however many steps
    /// the way has. A side that fits the window stays in the middle.
    pub fn drag(&mut self, hold: Hold, by: (i32, i32), page: (f64, f64)) {
        let full = self.full(page);
        let side = |full: u32, window: u32, start: u32, by: i32, scroll: f64| {
            if full <= window.saturating_sub(2 * MARGIN) {
                return scroll;
            }
            let last = full.saturating_sub(window.clamp(1, FRAMEBUFFER_SIDE));
            let to = i64::from(start).saturating_sub(i64::from(by)).clamp(0, i64::from(last));
            // The middle of the pixel, so that `layout` finds this one again.
            let to = f64::from(u32::try_from(to).unwrap_or(0));
            if to > 0.0 { (to + 0.5) / f64::from(full) } else { 0.0 }
        };
        self.scroll = (
            side(full.0, self.window.0, hold.start.0, by.0, self.scroll.0),
            side(full.1, self.window.1, hold.start.1, by.1, self.scroll.1),
        );
    }

    /// The view a moment on, while a selection is drawn to `at` (window pixels) at or past the window's edge:
    /// more of the page has come in there. `None` if there is no more, or `at` is within.
    #[must_use]
    pub fn pulled(&self, at: (i32, i32), page: (f64, f64)) -> Option<Self> {
        let pull = |at: i32, window: u32| {
            let last = i32::try_from(window.saturating_sub(1)).unwrap_or(i32::MAX);
            let past =
                if at <= 0 { at.unsigned_abs() } else { at.saturating_sub(last).unsigned_abs() };
            let by = PULL.saturating_add(past / PULL_BY).min(MAX_PULL);
            let by = i32::try_from(by).unwrap_or(0);
            // The page goes the other way.
            if at <= 0 {
                by
            } else if at >= last {
                by.saturating_neg()
            } else {
                0
            }
        };
        let by = (pull(at.0, self.window.0), pull(at.1, self.window.1));
        let mut next = self.clone();
        next.drag(self.hold(page), by, page);
        (next.layout(page) != self.layout(page)).then_some(next)
    }

    /// Where page `page` (its size in points) goes in the window, now.
    #[must_use]
    pub fn layout(&self, page: (f64, f64)) -> Layout {
        let scale = self.scale(page);
        let full = self.full(page);
        let axis = |full: u32, window: u32, scroll: f64| -> (u32, u32, i32) {
            let room = window.saturating_sub(2 * MARGIN);
            if full <= room {
                let offset = window.saturating_sub(full) / 2;
                (0, full, i32::try_from(offset).unwrap_or(0))
            } else {
                let length = window.clamp(1, FRAMEBUFFER_SIDE);
                let max_start = full.saturating_sub(length);
                let start = floor_pixels(scroll.clamp(0.0, 1.0) * f64::from(full));
                (start.min(max_start), length, 0)
            }
        };
        let (x, w, dx) = axis(full.0, self.window.0, self.scroll.0);
        let (y, h, dy) = axis(full.1, self.window.1, self.scroll.1);
        let dpi_milli = pixels(scale * 72_000.0);
        Layout { dpi_milli, viewport: (x, y, w, h), dest: (dx, dy) }
    }

    /// Applies `action`; `page` is the current page's size in points, for scrolling.
    pub fn act(&mut self, action: Action, page: (f64, f64)) {
        let last = self.pages.saturating_sub(1);
        let scale = self.scale(page);
        let full = (sane(page.0) * scale, sane(page.1) * scale);
        let fits = (
            full.0 <= f64::from(self.window.0.saturating_sub(2 * MARGIN)),
            full.1 <= f64::from(self.window.1.saturating_sub(2 * MARGIN)),
        );
        // How far one step scrolls, and how far the viewport may start, as fractions of the page.
        let step = (
            SCROLL_SHARE * f64::from(self.window.0) / full.0,
            SCROLL_SHARE * f64::from(self.window.1) / full.1,
        );
        let end = (
            (1.0 - f64::from(self.window.0) / full.0).max(0.0),
            (1.0 - f64::from(self.window.1) / full.1).max(0.0),
        );
        match action {
            Action::NextPage => self.go(self.page.saturating_add(1).min(last), (0.0, 0.0)),
            Action::PreviousPage => self.go(self.page.saturating_sub(1), (0.0, 0.0)),
            Action::FirstPage => self.go(0, (0.0, 0.0)),
            Action::LastPage => self.go(last, (0.0, 0.0)),
            Action::Down if fits.1 || self.scroll.1 >= end.1 => {
                if self.page < last {
                    self.go(self.page.saturating_add(1), (self.scroll.0, 0.0));
                }
            }
            Action::Down => self.scroll.1 = (self.scroll.1 + step.1).min(end.1),
            Action::Up if fits.1 || self.scroll.1 <= 0.0 => {
                if self.page > 0 {
                    self.go(self.page.saturating_sub(1), (self.scroll.0, end.1));
                }
            }
            Action::Up => self.scroll.1 = (self.scroll.1 - step.1).max(0.0),
            Action::Right if fits.0 => self.go(self.page.saturating_add(1).min(last), (0.0, 0.0)),
            Action::Right => self.scroll.0 = (self.scroll.0 + step.0).min(end.0),
            Action::Left if fits.0 => self.go(self.page.saturating_sub(1), (0.0, 0.0)),
            Action::Left => self.scroll.0 = (self.scroll.0 - step.0).max(0.0),
            Action::ZoomIn => self.zoom_to(self.zoom.saturating_add(1), page),
            Action::ZoomOut => self.zoom_to(self.zoom.saturating_sub(1), page),
            Action::ZoomFit => self.zoom_to(0, page),
        }
    }

    fn go(&mut self, page: u32, scroll: (f64, f64)) {
        self.page = page;
        self.scroll = scroll;
    }

    /// Zooms to step `zoom`, keeping the same spot of the page in the middle of the window:
    /// the page's centre when it fitted, else the spot the window's middle was over.
    fn zoom_to(&mut self, zoom: i32, page: (f64, f64)) {
        let before = self.scale(page);
        let middle = |scroll: f64, window: u32, points: f64| {
            let full = sane(points) * before;
            if full <= f64::from(window.saturating_sub(2 * MARGIN)) {
                0.5
            } else {
                (scroll + 0.5 * f64::from(window) / full).clamp(0.0, 1.0)
            }
        };
        let centre = (
            middle(self.scroll.0, self.window.0, page.0),
            middle(self.scroll.1, self.window.1, page.1),
        );
        self.zoom = zoom.clamp(ZOOM_OUT_STEPS, ZOOM_IN_STEPS);
        let after = self.scale(page);
        let start = |centre: f64, window: u32, points: f64| {
            (centre - 0.5 * f64::from(window) / (sane(points) * after)).clamp(0.0, 1.0)
        };
        self.scroll =
            (start(centre.0, self.window.0, page.0), start(centre.1, self.window.1, page.1));
    }
}
