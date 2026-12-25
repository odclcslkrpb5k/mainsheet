//! The pointer: what it holds, what it is over, and whether a press was a click or a drag.

use mainsheet_display::Pointer;

use crate::document::{Document, Link};
use crate::view::{Hold, View};

/// How far a hand may shake in a click, in pixels either way: a press that goes further is a drag.
const CLICK_SLACK: i32 = 4;

/// The first button, held down.
#[derive(Debug, Clone, PartialEq)]
struct Held {
    /// Where it took hold of the page, and how the page lay then.
    at: (i32, i32),
    hold: Hold,
    /// It has gone further than a click does.
    dragged: bool,
    /// The link it went down on.
    link: Option<Link>,
}

/// The pointer's state.
#[derive(Debug, Default)]
pub(crate) struct Hand {
    /// Where it is, in window pixels; `None` outside, and until it first moves.
    at: Option<(i32, i32)>,
    held: Option<Held>,
    /// The link it is over.
    over: Option<Link>,
}

/// The link at `at`.
fn link_at(at: (i32, i32), view: &View, doc: &mut Document) -> Option<Link> {
    let point = view.point(at, doc.size(view.page()))?;
    doc.link_at(view.page(), point)
}

impl Hand {
    pub(crate) fn press(&mut self, at: (i32, i32), view: &View, doc: &mut Document) {
        let link = link_at(at, view, doc);
        let hold = view.hold(doc.size(view.page()));
        self.at = Some(at);
        self.held = Some(Held { at, hold, dragged: false, link });
    }

    /// The pointer moved with the button down: the page goes with it.
    pub(crate) fn drag(&mut self, at: (i32, i32), view: &mut View, doc: &mut Document) {
        self.at = Some(at);
        let Some(held) = &mut self.held else { return };
        let by = (at.0.saturating_sub(held.at.0), at.1.saturating_sub(held.at.1));
        held.dragged |= by.0.saturating_abs().max(by.1.saturating_abs()) > CLICK_SLACK;
        let size = doc.size(view.page());
        if held.dragged && view.can_pan(size) {
            view.drag(held.hold, by, size);
        }
    }

    /// The button went up: the link that was clicked, if that is what it was.
    pub(crate) fn release(&mut self) -> Option<Link> {
        self.held.take().filter(|held| !held.dragged)?.link
    }

    pub(crate) fn moved(&mut self, at: Option<(i32, i32)>) {
        self.at = at;
    }

    /// The page moved under the pointer: what is held is taken hold of anew, as it lies now, and is no
    /// longer a click.
    pub(crate) fn regrip(&mut self, view: &View, doc: &mut Document) {
        if let (Some(held), Some(at)) = (&mut self.held, self.at) {
            let hold = view.hold(doc.size(view.page()));
            *held = Held { at, hold, dragged: true, link: None };
        }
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
            (Some(held), _) if held.dragged && view.can_pan(doc.size(view.page())) => {
                Pointer::Dragging
            }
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
