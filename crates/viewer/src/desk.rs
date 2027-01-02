//! What is on the viewer's desk: the document, the part of it that shows, the pointer, and the windows beside.
//! Each event changes them, and says what is left to be done about the screen.

use std::path::Path;
use std::time::Duration;

use mainsheet_display::{Display, Event, Key, Owned, Tint};
use mainsheet_ipc::LETTERS;
use paranoid_sandbox::sys::{self, POLLIN, PollFd};

use crate::clock::{self, Instant};
use crate::contents::{Contents, Said};
use crate::document::{Bounds, Document, Link, Outcome};
use crate::finder::{Finder, Step};
use crate::hand::{Hand, Press, Released, Selection};
use crate::keeper::Keeper;
use crate::layers::Layers;
use crate::run::Shown;
use crate::trail::{Leap, Trail};
use crate::view::{Action, Layout, View};

/// What marks look like: selected text blue, the place a search went to orange, the other places yellow.
/// Faint enough that black text stays easy to read, and strong enough to show on any paper.
const SELECTED: Tint = Tint { colour: 0x0020_60ff, opacity: 80 };
const FOUND: Tint = Tint { colour: 0x00ff_7000, opacity: 120 };
const OTHERS: Tint = Tint { colour: 0x00ff_e000, opacity: 100 };

/// How often a selection drawn past the window's edge brings more of the page in: as often as looks smooth,
/// and leaves time to draw it.
const PULL_EVERY: Duration = Duration::from_millis(25);

/// How long the contents of a book wait for its pages to be counted.
const COUNTING: Duration = Duration::from_secs(2);

/// What is said of a page that a program is still to make, and of a program that has made none.
const NOT_YET: &str = " — being drawn";
const NO_PAGES: &str = "the program draws no page";

/// What is said while the place is kept.
const KEPT: &str = " — place kept";

/// What a burst of events leaves to be done, once for all of them.
#[derive(Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "separate things to do, any of them together")]
pub(crate) struct Todo {
    pub(crate) rerender: bool,
    /// The window's contents are gone.
    pub(crate) exposed: bool,
    /// What is marked has changed.
    pub(crate) represent: bool,
    /// Only the title has.
    pub(crate) retitle: bool,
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
    pub(crate) layers: Option<Layers>,
    pub(crate) trail: Trail,
    /// When a selection past the window's edge next brings more of the page in.
    pub(crate) pull: Option<Instant>,
    /// The last page is to show, and there may be more to come.
    pub(crate) to_end: bool,
    /// Keeps the place for the next time, if it was asked to.
    pub(crate) keeper: Keeper,
    /// The page to open at, which a program has still to make.
    pub(crate) awaited: Option<u32>,
    /// What there is to say about the page that shows.
    pub(crate) note: String,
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
                Released::Link(Link::Page { page, top }) => self.jump((page, top), Leap::Single),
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
            Key::Layers => return todo.trouble = self.toggle_layers().err(),
            Key::Keep => {
                todo.retitle = true;
                return todo.trouble = self.toggle_keeper().err();
            }
            Key::Dark => {
                todo.rerender = true;
                return todo.trouble = self.doc.darken(!self.doc.is_dark()).err();
            }
            Key::LettersLarger | Key::LettersSmaller => {
                return todo.trouble = self.enlarge(key == Key::LettersLarger, todo).err();
            }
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
            Key::Back | Key::Forward => return self.retrace(key == Key::Back),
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
        let Self { doc, view, hand, trail, .. } = self;
        self.to_end = act == Action::LastPage;
        let from = view.place();
        view.act(act, doc.size(view.page()));
        if matches!(act, Action::FirstPage | Action::LastPage) {
            trail.leapt(from, view.place(), Leap::Single);
        }
        hand.regrip(view, doc);
    }

    fn jump(&mut self, (page, top): (u32, f64), leap: Leap) {
        let (size, from) = (self.doc.size(page), self.view.place());
        self.view.jump(page, top, size);
        self.trail.leapt(from, self.view.place(), leap);
    }

    /// Goes back to where the last leap was made from, or there again.
    fn retrace(&mut self, back: bool) {
        let Self { doc, view, hand, trail, .. } = self;
        let now = view.place();
        if let Some(place) = if back { trail.back(now) } else { trail.forward(now) } {
            view.return_to(place);
            hand.regrip(view, doc);
        }
    }

    /// Shows the letters a step larger, or smaller. What is known of pages by their numbers is forgotten: they are others now.
    fn enlarge(&mut self, is_larger: bool, todo: &mut Todo) -> Result<(), String> {
        let (step, _) = self.doc.letters().ok_or("the letters of this document have one size")?;
        let next = if is_larger { step.checked_add(1) } else { step.checked_sub(1) };
        let last = u32::try_from(LETTERS.len()).unwrap_or(0);
        // (At the last step there is nothing to do.)
        let Some(next) = next.filter(|next| *next < last) else { return Ok(()) };
        let page = self.awaited.take().unwrap_or(self.view.page());
        let page = self.doc.enlarge(next, page, clock::after(COUNTING))?;
        self.view.set_pages(self.doc.pages());
        let size = self.doc.size(page);
        self.view.jump(page, 0.0, size);
        (self.contents, self.trail, self.to_end) = (None, Trail::default(), false);
        self.hand.selection = None;
        if let Some(finder) = &mut self.finder {
            finder.forget();
        }
        todo.rerender = true;
        Ok(())
    }

    /// Keeps the place in this document from now on, or forgets it.
    fn toggle_keeper(&mut self) -> Result<(), String> {
        self.awaited = None;
        if self.keeper.is_on() {
            return self.keeper.end();
        }
        let document = self.doc.bytes().map_err(|e| format!("cannot keep the place: {e}"))?;
        self.keeper.begin(document.bytes(), (self.view.page(), self.look()))
    }

    /// How the pages of a book look, if it is one.
    fn look(&self) -> Option<(u32, bool)> {
        self.doc.letters().map(|(step, _)| (step, self.doc.is_dark()))
    }

    /// `shown` was put on the screen: the place to come back to, if it is kept and there is a page to see. One that
    /// cannot be drawn would be met first every time.
    ///
    /// # Errors
    /// Why it cannot be kept.
    pub(crate) fn keep(&mut self, shown: Shown) -> Result<(), String> {
        // Nor while the page to come back to is still being made.
        let is_there = matches!(shown, Shown::Page { .. }) && self.awaited.is_none();
        if is_there { self.keeper.shown((self.view.page(), self.look())) } else { Ok(()) }
    }

    /// Opens the window with the document's outline, or closes it.
    fn toggle_outline(&mut self) -> Result<(), String> {
        if self.contents.take().is_some() {
            return Ok(());
        }
        // (Entries lead to pages, which a book has once they are counted: a moment, for nearly all.)
        if !self.doc.is_made() && self.doc.is_growing() {
            let counted = self.doc.make(usize::MAX, Some(clock::after(COUNTING)));
            counted.map_err(|e| e.to_string())?;
            self.view.set_pages(self.doc.pages());
        }
        let entries = self.doc.outline().map_err(|e| format!("cannot read the outline: {e}"))?;
        if entries.is_empty() {
            return Err("this document has no outline".to_owned());
        }
        let opened = Contents::open(self.asker, self.name, &entries);
        self.contents = Some(opened.map_err(|e| format!("cannot show the outline: {e}"))?);
        Ok(())
    }

    /// Opens the window with the document's layers, or closes it.
    fn toggle_layers(&mut self) -> Result<(), String> {
        if self.layers.take().is_some() {
            return Ok(());
        }
        let layers = self.doc.layers().map_err(|e| format!("cannot read the layers: {e}"))?;
        if layers.is_empty() {
            return Err("this document has no layers".to_owned());
        }
        let opened = Layers::open(self.asker, self.name, layers);
        self.layers = Some(opened.map_err(|e| format!("cannot show the layers: {e}"))?);
        Ok(())
    }

    /// Shows and hides layers, as the window with their list has said; it is told how they all are then.
    fn switch(&mut self, wishes: &[(u32, bool)]) -> Result<(), String> {
        for (line, shown) in wishes {
            self.doc.switch(*line, *shown)?;
        }
        let layers = self.doc.layers()?;
        if let Some(window) = &mut self.layers {
            window.now(layers);
        }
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

    /// Takes what a program has made of its pages meanwhile, and has it go on: one page ahead of the reader, or to its end
    /// for a search and for the last page.
    pub(crate) fn advance(&mut self, todo: &mut Todo) {
        let page = usize::try_from(self.view.page()).unwrap_or(usize::MAX);
        let all = self.to_end || self.finder.as_ref().is_some_and(Finder::is_searching);
        // The one that shows, and the one after it.
        let awaited = self.awaited.map_or(0, |page| usize::try_from(page).unwrap_or(usize::MAX));
        self.doc.want(if all { usize::MAX } else { page.max(awaited).saturating_add(2) });
        if !self.doc.advance() {
            return;
        }
        let was_missing =
            page >= usize::try_from(self.view.pages()).unwrap_or(0) || self.note == NOT_YET;
        self.view.set_pages(self.doc.pages());
        // (Counting is soon done: there is no need to show the last page of each chapter on the way.)
        if self.to_end && (self.doc.is_made() || !self.doc.is_growing()) {
            let size = self.doc.size(self.view.page());
            self.view.act(Action::LastPage, size);
        }
        // The page that was left the last time is there now, or there is no such page.
        if let Some(page) = self.awaited
            && (page < self.view.pages() || !self.doc.is_growing())
        {
            self.awaited = None;
            let size = self.doc.size(page);
            self.view.jump(page, 0.0, size);
        }
        let is_other = usize::try_from(self.view.page()).unwrap_or(usize::MAX) != page;
        todo.rerender |= was_missing || is_other;
        todo.retitle = true;
        if !self.doc.is_growing() && self.doc.pages() == 0 {
            todo.trouble = Some(format!("{} — {NO_PAGES}", self.name));
        }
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
                self.trail.leapt(before.place(), self.view.place(), Leap::OneOfARow);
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
        let Self { doc, view, .. } = self;
        let page = view.page();
        let size = doc.size(page);
        let Layout { dpi_milli, viewport, dest } = view.layout(size);
        let (_, _, width, height) = viewport;
        let placeholder = Shown::Placeholder { width, height, at: dest };
        let (shown, note) = match doc.render(page, dpi_milli, viewport) {
            Outcome::Rendered { width, height, features } => {
                let note = crate::describe(&features);
                let note = note.map_or_else(String::new, |n| format!(" ({n})"));
                (Shown::Page { width, height, at: dest }, note)
            }
            Outcome::Failed(why) => {
                (placeholder, format!(" — this page cannot be drawn ({why:?})"))
            }
            Outcome::Poisoned(why) => {
                (placeholder, format!(" — this page could not be drawn: {why}"))
            }
            Outcome::NotYet => {
                let is_dark = doc.is_dark();
                (Shown::Paper { width, height, at: dest, is_dark }, NOT_YET.to_owned())
            }
        };
        self.note = note;
        (shown, self.title())
    }

    /// The document's name, where in it the reader is, and what there is to say about that.
    pub(crate) fn title(&mut self) -> String {
        let kept = if self.keeper.is_on() { KEPT } else { "" };
        let Self { doc, view, name, note, .. } = self;
        let page = view.page();
        let size = doc.size(page);
        let (number, pages) = (page.saturating_add(1), view.pages());
        // There may be more, or there would have been.
        let more = if doc.is_growing() { "+" } else { "" };
        let letters = doc.letters().filter(|(_, percent)| *percent != 100);
        let letters = letters.map_or_else(String::new, |(_, it)| format!(" — letters {it}%"));
        let trouble = doc.trouble().map_or_else(String::new, |why| format!(" — {why}"));
        format!(
            "{name} — {number}/{pages}{more} — {}%{letters}{kept}{note}{trouble}",
            view.percent(size)
        )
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

    /// Brings more of the page in under a selection held past the window's edge, once it is time to. How long
    /// it is until then, in milliseconds as `poll` takes them: below zero if there is nothing to bring.
    fn pull(&mut self, todo: &mut Todo) -> i32 {
        let Self { doc, view, hand, pull, .. } = self;
        let Some(next) = hand.pulled(view, doc) else {
            *pull = None;
            return -1;
        };
        let left = clock::remaining_ms(*pull.get_or_insert_with(|| clock::after(PULL_EVERY)));
        left.unwrap_or_else(|| {
            // Counted anew once this is on the screen.
            *pull = None;
            *view = next;
            hand.regrip(view, doc);
            todo.rerender = true;
            0
        })
    }

    /// Waits for the display or for one of the windows beside; not at all while a search is under way.
    pub(crate) fn wait(&mut self, display: &Display, todo: &mut Todo) -> Result<(), String> {
        // The kernel passes over a negative descriptor.
        let contents = self.contents.as_ref().map_or(-1, Contents::fd);
        let finder = self.finder.as_ref().map_or(-1, Finder::fd);
        let layers = self.layers.as_ref().map_or(-1, Layers::fd);
        // One that has pages to make is heard too, and has to answer in time.
        let growing = self.doc.is_growing();
        let (made, slice) = self.doc.awaited();
        let mut fds = [display.fd(), contents, finder, layers, made].map(|fd| PollFd {
            fd,
            events: POLLIN,
            revents: 0,
        });
        let searching = !growing && self.finder.as_ref().is_some_and(Finder::is_searching);
        // The shorter of the two, where below zero is for ever.
        let pull = self.pull(todo);
        let patience = if pull < 0 || (0..pull).contains(&slice) { slice } else { pull };
        match sys::poll(&mut fds, if searching { 0 } else { patience }) {
            Ok(_) | Err(sys::Errno::EINTR) => {}
            Err(e) => return Err(e.to_string()),
        }
        let [_, contents, finder, layers, _] = fds.map(|fd| fd.revents != 0);
        if let Some(window) = self.contents.as_mut().filter(|_| contents) {
            match window.hear() {
                Said::Place(Some(place)) => {
                    let before = self.view.clone();
                    self.jump(place, Leap::OneOfARow);
                    todo.rerender |= self.view != before;
                }
                Said::Place(None) => {}
                Said::Closed => self.contents = None,
            }
        }
        if let Some(window) = self.layers.as_mut().filter(|_| layers) {
            match window.hear() {
                None => self.layers = None,
                Some(wishes) if wishes.is_empty() => {}
                Some(wishes) => {
                    todo.trouble = self.switch(&wishes).err();
                    // What was marked may be hidden now, and the text has changed.
                    self.hand.selection = None;
                    if let Some(finder) = &mut self.finder {
                        finder.forget();
                    }
                    todo.rerender = true;
                }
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
