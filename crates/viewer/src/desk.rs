//! What is on the viewer's desk: the document, the part of it that shows, the pointer, and the windows beside.
//! Each event changes them, and says what is left to be done about the screen.

use std::path::Path;

use mainsheet_display::{Display, Event, Key, Owned, Tint};
use mainsheet_sandbox::sys::{self, POLLIN, PollFd};

use crate::contents::{Contents, Said};
use crate::document::{Bounds, Document, Link, Outcome};
use crate::finder::{Finder, Step};
use crate::hand::{Hand, Press, Released, Selection};
use crate::run::Shown;
use crate::view::{Action, Layout, View};

/// What marks look like: selected text blue, the place a search went to orange, the other places yellow.
/// Faint enough that black text stays easy to read, and strong enough to show on any paper.
const SELECTED: Tint = Tint { colour: 0x0020_60ff, opacity: 80 };
const FOUND: Tint = Tint { colour: 0x00ff_7000, opacity: 120 };
const OTHERS: Tint = Tint { colour: 0x00ff_e000, opacity: 100 };

/// What a burst of events leaves to be done, once for all of them.
#[derive(Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "separate things to do, any of them together")]
pub(crate) struct Todo {
    pub(crate) rerender: bool,
    /// The window's contents are gone.
    pub(crate) exposed: bool,
    /// What is marked has changed.
    pub(crate) represent: bool,
    pub(crate) quit: bool,
    /// The selected text goes there.
    pub(crate) copy: Option<Owned>,
    /// What the user should know went wrong.
    pub(crate) trouble: Option<String>,
}

pub(crate) struct Desk<'a> {
    pub(crate) doc: Document,
    pub(crate) view: View,
    pub(crate) hand: Hand,
    pub(crate) contents: Option<Contents>,
    pub(crate) finder: Option<Finder>,
    /// `mainsheet-ask`, and the name of the document.
    pub(crate) asker: &'a Path,
    pub(crate) name: &'a str,
}

impl Desk<'_> {
    /// Applies one event.
    pub(crate) fn handle(&mut self, event: Event, todo: &mut Todo) {
        let before = self.view.clone();
        let selection = self.hand.selection.clone();
        let Self { doc, view, hand, .. } = self;
        match event {
            Event::Close => todo.quit = true,
            Event::Expose => todo.exposed = true,
            Event::Resized { width, height } => {
                view.resize((u32::from(width), u32::from(height)));
                hand.regrip(view, doc);
            }
            Event::Key(key) => self.key(key, todo),
            Event::Press { x, y, shift, time } => {
                hand.press(Press { at: (x, y), shift, time }, view, doc);
            }
            Event::Drag { x, y } => hand.drag((x, y), view, doc),
            Event::Move { x, y } => hand.moved(Some((x, y))),
            Event::Leave => hand.moved(None),
            Event::Release { .. } => match hand.release() {
                Released::Link(Link::Page { page, top }) => self.jump((page, top)),
                Released::Link(Link::Address(address)) => {
                    todo.trouble = crate::address::open(&address).err();
                }
                Released::Selected => todo.copy = Some(Owned::Primary),
                Released::Link(Link::Elsewhere) | Released::Nothing => {}
            },
        }
        todo.rerender |= self.view != before;
        todo.represent |= self.hand.selection != selection;
    }

    fn key(&mut self, key: Key, todo: &mut Todo) {
        let act = match key {
            Key::Quit => return todo.quit = true,
            Key::Copy => return todo.copy = Some(Owned::Clipboard),
            Key::Outline => return todo.trouble = self.toggle_outline().err(),
            Key::Find => {
                todo.represent = true;
                return todo.trouble = self.toggle_finder().err();
            }
            Key::FindNext | Key::FindPrevious => {
                let (showing, pages) = (self.view.page(), self.view.pages());
                let back = key == Key::FindPrevious;
                let step = self.finder.as_mut().map(|f| f.next(back, showing, pages));
                return self.follow(step.unwrap_or(Step::Nothing), todo);
            }
            Key::NextPage => Action::NextPage,
            Key::PreviousPage => Action::PreviousPage,
            Key::FirstPage => Action::FirstPage,
            Key::LastPage => Action::LastPage,
            Key::Up => Action::Up,
            Key::Down => Action::Down,
            Key::Left => Action::Left,
            Key::Right => Action::Right,
            Key::ZoomIn => Action::ZoomIn,
            Key::ZoomOut => Action::ZoomOut,
            Key::ZoomFit => Action::ZoomFit,
        };
        let Self { doc, view, hand, .. } = self;
        view.act(act, doc.size(view.page()));
        hand.regrip(view, doc);
    }

    fn jump(&mut self, (page, top): (u32, f64)) {
        let size = self.doc.size(page);
        self.view.jump(page, top, size);
    }

    /// Opens the window with the document's outline, or closes it.
    fn toggle_outline(&mut self) -> Result<(), String> {
        if self.contents.take().is_some() {
            return Ok(());
        }
        let entries = self.doc.outline().map_err(|e| format!("cannot read the outline: {e}"))?;
        if entries.is_empty() {
            return Err("this document has no outline".to_owned());
        }
        let opened = Contents::open(self.asker, self.name, &entries);
        self.contents = Some(opened.map_err(|e| format!("cannot show the outline: {e}"))?);
        Ok(())
    }

    /// Opens the window that asks what to find, or closes it.
    fn toggle_finder(&mut self) -> Result<(), String> {
        if self.finder.take().is_none() {
            let opened = Finder::open(self.asker, self.name);
            self.finder = Some(opened.map_err(|e| format!("cannot ask what to find: {e}"))?);
        }
        Ok(())
    }

    /// Searches one more page, if a search is under way.
    pub(crate) fn search(&mut self, todo: &mut Todo) {
        if let Some(finder) = &mut self.finder {
            let step = finder.step(&mut self.doc);
            self.follow(step, todo);
        }
    }

    fn follow(&mut self, step: Step, todo: &mut Todo) {
        match step {
            Step::Nothing => {}
            Step::Marks => todo.represent = true,
            Step::Go(page, place) => {
                let before = self.view.clone();
                let size = self.doc.size(page);
                self.view.reveal(page, place, size);
                todo.rerender |= self.view != before;
                todo.represent = true;
            }
        }
    }

    /// Has the selected text where other programs look for it.
    ///
    /// # Errors
    /// Why not.
    pub(crate) fn copy(&mut self, to: Owned, display: &mut Display) -> Result<(), String> {
        let selection = self.hand.selection.as_ref().ok_or("no text is selected")?;
        let Selection { page, part } = selection;
        let text = self.doc.selected(*page, part).ok_or("cannot read the selected text")?;
        display.own(to, text).map_err(|e| e.to_string())
    }

    /// Renders the current page into the framebuffer (or decides on a placeholder), to be put on the
    /// screen; and the title that goes with it.
    pub(crate) fn render(&mut self) -> (Shown, String) {
        let Self { doc, view, name, .. } = self;
        let page = view.page();
        let size = doc.size(page);
        let Layout { dpi_milli, viewport, dest } = view.layout(size);
        let (number, pages) = (page.saturating_add(1), view.pages());
        let position = format!("{name} — {number}/{pages} — {}%", view.percent(size));
        match doc.render(page, dpi_milli, viewport) {
            Outcome::Rendered { width, height, features } => {
                let note = crate::describe(&features);
                let note = note.map_or_else(String::new, |n| format!(" ({n})"));
                (Shown::Page { width, height, at: dest }, format!("{position}{note}"))
            }
            Outcome::Failed(why) => (
                Shown::Placeholder { width: viewport.2, height: viewport.3, at: dest },
                format!("{position} — this page cannot be drawn ({why:?})"),
            ),
            Outcome::Poisoned(why) => (
                Shown::Placeholder { width: viewport.2, height: viewport.3, at: dest },
                format!("{position} — this page could not be drawn: {why}"),
            ),
        }
    }

    /// Marks what is selected and what was found, over the page as it was just shown.
    pub(crate) fn mark(&mut self, display: &mut Display) -> Result<(), String> {
        let page = self.view.page();
        let size = self.doc.size(page);
        let finder = self.finder.as_ref();
        let (current, others) = finder.map_or_default(|finder| finder.marks(page));
        let selection = self.hand.selection.as_ref().filter(|s| s.page == page);
        let selected = selection.map_or_default(|s| s.part.boxes.clone());
        for (tint, boxes) in [(OTHERS, others), (FOUND, current), (SELECTED, selected)] {
            let areas = |place: &Bounds| self.view.area(*place, size);
            let areas: Vec<_> = boxes.iter().filter_map(areas).collect();
            display.tint(tint, &areas).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Waits for the display or for one of the windows beside; not at all while a search is under way.
    pub(crate) fn wait(&mut self, display: &Display, todo: &mut Todo) -> Result<(), String> {
        // The kernel passes over a negative descriptor.
        let contents = self.contents.as_ref().map_or(-1, Contents::fd);
        let finder = self.finder.as_ref().map_or(-1, Finder::fd);
        let mut fds =
            [display.fd(), contents, finder].map(|fd| PollFd { fd, events: POLLIN, revents: 0 });
        let searching = self.finder.as_ref().is_some_and(Finder::is_searching);
        match sys::poll(&mut fds, if searching { 0 } else { -1 }) {
            Ok(_) | Err(sys::Errno::EINTR) => {}
            Err(e) => return Err(e.to_string()),
        }
        let [_, contents, finder] = fds.map(|fd| fd.revents != 0);
        if let Some(window) = self.contents.as_mut().filter(|_| contents) {
            match window.hear() {
                Said::Place(Some(place)) => {
                    let before = self.view.clone();
                    self.jump(place);
                    todo.rerender |= self.view != before;
                }
                Said::Place(None) => {}
                Said::Closed => self.contents = None,
            }
        }
        if let Some(window) = self.finder.as_mut().filter(|_| finder) {
            if let Some(step) = window.hear(self.view.page(), self.view.pages()) {
                self.follow(step, todo);
            } else {
                self.finder = None;
                todo.represent = true;
            }
        }
        Ok(())
    }
}
