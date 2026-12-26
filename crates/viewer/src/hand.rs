//! The pointer: what it holds, what it is over, and whether a press was a click or a drag; and what it has
//! selected.
//!
//! A drag moves the page if there is more of it than the window shows, and selects text if there is not, or
//! if Shift is held. Pressing twice selects a word, three times a line. A selection drawn past the window's
//! edge brings more of the page in, for as long as it is held there.

use mainsheet_display::Pointer;
use mainsheet_ipc::Unit;

use crate::document::{Document, Link, Part};
use crate::view::{Hold, View};

/// How far a hand may shake in a click, in pixels either way: a press that goes further is a drag.
const CLICK_SLACK: i32 = 4;

/// How soon a press follows another to count with it, in milliseconds: the usual double click.
const AGAIN: u32 = 400;

/// What a drag does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Grip {
    /// It moves the page, which lay so when it was taken hold of.
    Page(Hold),
    /// It selects, from this place of the page on.
    Text(Unit, (f64, f64)),
}

/// The first button, held down.
#[derive(Debug, Clone, PartialEq)]
struct Held {
    at: (i32, i32),
    /// The page it went down on.
    page: u32,
    grip: Grip,
    /// It has gone further than a click does.
    dragged: bool,
    /// The link it went down on.
    link: Option<Link>,
}

/// A press as it came.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Press {
    pub(crate) at: (i32, i32),
    pub(crate) shift: bool,
    /// The X server's time, in milliseconds.
    pub(crate) time: u32,
}

/// What letting go of the button meant.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Released {
    /// This link was clicked.
    Link(Link),
    /// Text was selected.
    Selected,
    Nothing,
}

/// Text that is selected, on its page.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Selection {
    pub(crate) page: u32,
    pub(crate) part: Part,
}

/// The pointer's state.
#[derive(Debug, Default)]
pub(crate) struct Hand {
    /// Where it is, in window pixels; `None` outside, and until it first moves.
    at: Option<(i32, i32)>,
    held: Option<Held>,
    /// The link it is over.
    over: Option<Link>,
    /// The last press, and how many came quickly together.
    last: Option<(Press, u32)>,
    pub(crate) selection: Option<Selection>,
}

/// The link at `at`.
fn link_at(at: (i32, i32), view: &View, doc: &mut Document) -> Option<Link> {
    let point = view.point(at, doc.size(view.page()))?;
    doc.link_at(view.page(), point)
}

/// Whether two places are within a shaking hand of each other.
fn near(a: (i32, i32), b: (i32, i32)) -> bool {
    a.0.abs_diff(b.0).max(a.1.abs_diff(b.1)) <= CLICK_SLACK.unsigned_abs()
}

impl Hand {
    pub(crate) fn press(&mut self, press: Press, view: &View, doc: &mut Document) {
        let Press { at, shift, time } = press;
        let clicks = match self.last {
            // Server time starts again after 49 days.
            Some((last, clicks)) if near(last.at, at) && time.wrapping_sub(last.time) <= AGAIN => {
                clicks.saturating_add(1)
            }
            _ => 1,
        };
        self.last = Some((press, clicks));
        let size = doc.size(view.page());
        let unit = match clicks {
            1 => Unit::Letters,
            2 => Unit::Words,
            _ => Unit::Lines,
        };
        let grip = if clicks > 1 || shift || !view.can_pan(size) {
            Grip::Text(unit, view.nearest(at, size))
        } else {
            Grip::Page(view.hold(size))
        };
        let link = if clicks == 1 && !shift { link_at(at, view, doc) } else { None };
        self.at = Some(at);
        // A word is selected by the press itself.
        self.held = Some(Held { at, page: view.page(), grip, dragged: clicks > 1, link });
        if clicks > 1 {
            self.select(at, view, doc);
        }
    }

    /// The pointer moved with the button down: the page goes with it, or the selection grows.
    pub(crate) fn drag(&mut self, at: (i32, i32), view: &mut View, doc: &mut Document) {
        self.at = Some(at);
        let Some(held) = &mut self.held else { return };
        if !near(at, held.at) {
            held.dragged = true;
            // The next press begins anew, however soon it comes.
            self.last = None;
        }
        if !held.dragged {
            return;
        }
        let size = doc.size(view.page());
        match held.grip {
            Grip::Text(..) => self.select(at, view, doc),
            Grip::Page(lay) if view.can_pan(size) => {
                let by = (at.0.saturating_sub(held.at.0), at.1.saturating_sub(held.at.1));
                view.drag(lay, by, size);
            }
            Grip::Page(_) => {}
        }
    }

    /// Selects from where the button went down to `at`.
    fn select(&mut self, at: (i32, i32), view: &View, doc: &mut Document) {
        let Some(Held { grip: Grip::Text(unit, from), .. }) = &self.held else { return };
        let (page, to) = (view.page(), view.nearest(at, doc.size(view.page())));
        let part = doc.select(page, *from, to, *unit).filter(|part| part.len > 0);
        self.selection = part.map(|part| Selection { page, part });
    }

    /// The button went up.
    pub(crate) fn release(&mut self) -> Released {
        match self.held.take() {
            Some(Held { dragged: true, grip: Grip::Text(..), .. }) if self.selection.is_some() => {
                Released::Selected
            }
            Some(Held { dragged: false, link, .. }) => {
                self.selection = None;
                link.map_or(Released::Nothing, Released::Link)
            }
            _ => Released::Nothing,
        }
    }

    pub(crate) fn moved(&mut self, at: Option<(i32, i32)>) {
        self.at = at;
    }

    /// The page moved under the pointer: what is held is taken hold of anew, as it lies now, and is no
    /// longer a click. A selection goes on, to what is under the pointer now, unless its page has gone.
    pub(crate) fn regrip(&mut self, view: &View, doc: &mut Document) {
        let (Some(held), Some(at)) = (&mut self.held, self.at) else { return };
        let page = view.page();
        if held.dragged && held.page == page && matches!(held.grip, Grip::Text(..)) {
            self.select(at, view, doc);
        } else {
            let grip = Grip::Page(view.hold(doc.size(page)));
            *held = Held { at, page, grip, dragged: true, link: None };
        }
    }

    /// The view a moment on, if a selection is being drawn past the window's edge and there is more there.
    pub(crate) fn pulled(&self, view: &View, doc: &mut Document) -> Option<View> {
        let held = self.held.as_ref().filter(|held| held.dragged && held.page == view.page())?;
        let Grip::Text(..) = held.grip else { return None };
        view.pulled(self.at?, doc.size(view.page()))
    }

    /// Looks what the pointer is over now; whether that is something else than before.
    pub(crate) fn look(&mut self, view: &View, doc: &mut Document) -> bool {
        let over = match (self.at, &self.held) {
            (Some(at), None) => link_at(at, view, doc),
            (_, Some(held)) if !held.dragged => held.link.clone(),
            _ => None,
        };
        let changed = over != self.over;
        self.over = over;
        changed
    }

    /// What the pointer should look like.
    pub(crate) fn pointer(&self, view: &View, doc: &mut Document) -> Pointer {
        match (&self.held, &self.over) {
            (Some(Held { dragged: true, grip, .. }), _) => match grip {
                Grip::Text(..) => Pointer::Text,
                Grip::Page(_) if view.can_pan(doc.size(view.page())) => Pointer::Dragging,
                Grip::Page(_) => Pointer::Usual,
            },
            (_, Some(Link::Page { .. } | Link::Address(_))) => Pointer::Hand,
            _ => Pointer::Usual,
        }
    }

    /// Where a click would lead, in words: an address exactly as it would be opened.
    pub(crate) fn leads_to(&self) -> Option<String> {
        Some(match self.over.as_ref()? {
            Link::Page { page, .. } => format!("to page {}", page.saturating_add(1)),
            Link::Address(address) => address.clone(),
            Link::Elsewhere => "a link this viewer does not follow".to_owned(),
        })
    }
}
