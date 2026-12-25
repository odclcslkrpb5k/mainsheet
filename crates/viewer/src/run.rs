//! The windowed viewer: the helper is started first, the display connected while it locks
//! itself down, the window opened at its final size, and the first page rendered and shown
//! once (docs/plan.md §7). Then events, each burst handled with at most one render.

use mainsheet_display::{BACKGROUND, Display, Event, Key};
use mainsheet_sandbox::sys::{self, POLLIN, PollFd};

use crate::clock::Instant;
use crate::contents::{Contents, Said};
use crate::document::{self, Document, Link, OpenError, Outcome};
use crate::hand::Hand;
use crate::helper::Spec;
use crate::view::{Action, Layout, View, opening_window};

/// The placeholder for a page that cannot be shown, and its border: the viewer's own chrome,
/// never pixels from the helper.
const PLACEHOLDER: u32 = 0x006b_6b6b;
const PLACEHOLDER_BORDER: u32 = 0x00c0_4040;

/// The placeholder's border width in pixels.
const BORDER: u32 = 3;

/// Options for the gate's measurements.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Options {
    /// Report the time to first frame and the counters on stderr.
    pub(crate) trace: bool,
    /// Exit once the first frame is acknowledged by the server.
    pub(crate) exit_after_first_frame: bool,
}

/// What is on screen now, to show again on an expose without rendering again.
#[derive(Debug, Clone, Copy)]
enum Shown {
    Page { width: u32, height: u32, at: (i32, i32) },
    Placeholder { width: u32, height: u32, at: (i32, i32) },
}

fn microseconds(since: Instant) -> u128 {
    since.elapsed().as_micros()
}

/// Shows the document until the user quits.
///
/// # Errors
/// Why the viewer could not show it.
pub(crate) fn run(
    spec: Spec,
    asker: &std::path::Path,
    bytes: Vec<u8>,
    name: &str,
    options: Options,
    warn: &dyn Fn(&str),
) -> Result<(), String> {
    let started = Instant::now();
    let pending = document::start(spec, &bytes).map_err(|e| e.to_string())?;
    // Sealed into the memfd now: the viewer keeps no second copy of the file.
    drop(bytes);
    let spawned = microseconds(started);
    let mut display = Display::connect().map_err(|e| e.to_string())?;
    let connected = microseconds(started);
    let mut ask = |again| crate::ask::password(asker, name, again);
    let mut doc = match pending.finish_with(Some(&mut ask)) {
        Ok(doc) => doc,
        // The user's own choice: nothing to say about it.
        Err(OpenError::NotGiven) => return Ok(()),
        Err(e) => return Err(format!("{name}: {e}")),
    };
    let opened = microseconds(started);
    let first = doc.size(0);
    let (sw, sh) = display.screen_size();
    let (w, h) = opening_window(first, (u32::from(sw), u32::from(sh)));
    let (w16, h16) = (u16::try_from(w).unwrap_or(u16::MAX), u16::try_from(h).unwrap_or(u16::MAX));
    display.open_window(w16, h16, name).map_err(|e| e.to_string())?;
    let framebuffer = doc.framebuffer().map_err(|e| e.to_string())?;
    display.attach_framebuffer(framebuffer).map_err(|e| e.to_string())?;
    let mut view = View::new(doc.pages(), (u32::from(w16), u32::from(h16)));
    // The helper renders while the window manager maps the window; the frame is shown on the
    // first expose, when it can be seen. Pixels sent to a window not yet mapped are lost.
    let (mut shown, mut title) = render(&mut doc, &view, name);
    set_title(&mut display, &title)?;
    let rendered = microseconds(started);
    let mut exposed = false;
    let mut hand = Hand::default();
    let mut contents: Option<Contents> = None;
    let mut chosen = None;
    loop {
        let mut todo = Todo::default();
        if let Some(place) = chosen.take() {
            jump(place, &mut doc, &mut view, &mut todo);
        }
        while let Some(event) = display.next_event().map_err(|e| e.to_string())? {
            handle(event, &mut doc, &mut view, &mut hand, &mut todo);
        }
        if todo.outline {
            contents = match contents.take() {
                Some(_open) => None,
                None => match outline(&mut doc, asker, name) {
                    Ok(window) => Some(window),
                    Err(why) => {
                        todo.trouble = Some(why);
                        None
                    }
                },
            };
        }
        let Todo { rerender, mut represent, quit, trouble, .. } = todo;
        if quit {
            doc.close();
            return Ok(());
        }
        if rerender {
            (shown, title) = render(&mut doc, &view, name);
            represent |= exposed;
        }
        if hand.look(&view, &mut doc) || rerender || trouble.is_some() {
            set_title(&mut display, &trouble.or_else(|| hand.leads_to()).unwrap_or(title.clone()))?;
        }
        let pointer = hand.pointer(&view, &mut doc);
        display.set_pointer(pointer).map_err(|e| e.to_string())?;
        if represent {
            show(&mut display, shown)?;
            if !exposed {
                exposed = true;
                if options.trace {
                    let presented = microseconds(started);
                    display.sync().map_err(|e| e.to_string())?;
                    let acknowledged = microseconds(started);
                    let c = display.counters();
                    warn(&format!(
                        "trace: spawned {spawned} connected {connected} opened {opened} rendered {rendered} presented {presented} acknowledged {acknowledged} us; round-trips-before-map {} frames {}",
                        c.round_trips_before_map, c.frames
                    ));
                }
                if options.exit_after_first_frame {
                    doc.close();
                    return Ok(());
                }
            }
        }
        display.flush().map_err(|e| e.to_string())?;
        chosen = wait(&display, &mut contents)?;
    }
}

/// What a burst of events leaves to be done, once for all of them.
#[derive(Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "separate things to do, any of them together")]
struct Todo {
    rerender: bool,
    represent: bool,
    quit: bool,
    /// The outline is wanted, or no longer.
    outline: bool,
    /// What the user should know went wrong.
    trouble: Option<String>,
}

/// Applies one event to the view.
fn handle(event: Event, doc: &mut Document, view: &mut View, hand: &mut Hand, todo: &mut Todo) {
    let before = view.clone();
    match event {
        Event::Close | Event::Key(Key::Quit) => todo.quit = true,
        Event::Expose => todo.represent = true,
        Event::Resized { width, height } => {
            view.resize((u32::from(width), u32::from(height)));
            hand.regrip(view, doc);
        }
        Event::Key(Key::Outline) => todo.outline = !todo.outline,
        Event::Key(key) => {
            view.act(action(key), doc.size(view.page()));
            hand.regrip(view, doc);
        }
        Event::Press { x, y } => hand.press((x, y), view, doc),
        Event::Drag { x, y } => hand.drag((x, y), view, doc),
        Event::Move { x, y } => hand.moved(Some((x, y))),
        Event::Leave => hand.moved(None),
        Event::Release { .. } => match hand.release() {
            Some(Link::Page { page, top }) => jump((page, top), doc, view, todo),
            Some(Link::Address(address)) => todo.trouble = crate::address::open(&address).err(),
            Some(Link::Elsewhere) | None => {}
        },
    }
    todo.rerender |= *view != before;
}

fn jump((page, top): (u32, f64), doc: &mut Document, view: &mut View, todo: &mut Todo) {
    let before = view.clone();
    let size = doc.size(page);
    view.jump(page, top, size);
    todo.rerender |= *view != before;
}

/// Opens the window with the document's outline.
fn outline(doc: &mut Document, asker: &std::path::Path, name: &str) -> Result<Contents, String> {
    let entries = doc.outline().map_err(|e| format!("cannot read the outline: {e}"))?;
    if entries.is_empty() {
        return Err("this document has no outline".to_owned());
    }
    Contents::open(asker, name, &entries).map_err(|e| format!("cannot show the outline: {e}"))
}

/// Waits for the display or the outline's window: the place that was chosen there, if one was.
fn wait(display: &Display, contents: &mut Option<Contents>) -> Result<Option<(u32, f64)>, String> {
    // The kernel passes over a negative descriptor.
    let theirs = contents.as_ref().map_or(-1, Contents::fd);
    let mut fds = [display.fd(), theirs].map(|fd| PollFd { fd, events: POLLIN, revents: 0 });
    match sys::poll(&mut fds, -1) {
        Ok(_) | Err(sys::Errno::EINTR) => {}
        Err(e) => return Err(e.to_string()),
    }
    let [_, heard] = fds;
    if let Some(window) = contents.as_mut().filter(|_| heard.revents != 0) {
        match window.hear() {
            Said::Place(place) => return Ok(place),
            Said::Closed => *contents = None,
        }
    }
    Ok(None)
}

fn action(key: Key) -> Action {
    match key {
        Key::NextPage => Action::NextPage,
        Key::PreviousPage => Action::PreviousPage,
        Key::FirstPage => Action::FirstPage,
        Key::LastPage => Action::LastPage,
        Key::Up => Action::Up,
        Key::Down => Action::Down,
        Key::Left => Action::Left,
        Key::Right | Key::Outline | Key::Quit => Action::Right,
        Key::ZoomIn => Action::ZoomIn,
        Key::ZoomOut => Action::ZoomOut,
        Key::ZoomFit => Action::ZoomFit,
    }
}

/// The longest title: more than a window's bar shows.
const MAX_TITLE: usize = 300;

fn set_title(display: &mut Display, title: &str) -> Result<(), String> {
    display.set_title(&crate::helper::sanitize(title, MAX_TITLE)).map_err(|e| e.to_string())
}

/// Renders the current page into the framebuffer (or decides on a placeholder), for [`show`] to put on
/// screen; and the title that goes with it.
fn render(doc: &mut Document, view: &View, name: &str) -> (Shown, String) {
    let page = view.page();
    let size = doc.size(page);
    let Layout { dpi_milli, viewport, dest } = view.layout(size);
    let position =
        format!("{name} — {}/{} — {}%", page.saturating_add(1), view.pages(), view.percent(size));
    match doc.render(page, dpi_milli, viewport) {
        Outcome::Rendered { width, height, features } => {
            let note = crate::describe(&features).map_or_else(String::new, |n| format!(" ({n})"));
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

/// Draws `shown` and the background around it.
fn show(display: &mut Display, shown: Shown) -> Result<(), String> {
    let (window_w, window_h) = display.size();
    let (window_w, window_h) = (i32::from(window_w), i32::from(window_h));
    let (width, height, (left, top)) = match shown {
        Shown::Page { width, height, at } | Shown::Placeholder { width, height, at } => {
            (width, height, at)
        }
    };
    let right = left.saturating_add(i32::try_from(width).unwrap_or(i32::MAX));
    let bottom = top.saturating_add(i32::try_from(height).unwrap_or(i32::MAX));
    let len = |v: i32| u32::try_from(v.max(0)).unwrap_or(0);
    let around = [
        (0, 0, len(window_w), len(top)),
        (0, bottom, len(window_w), len(window_h.saturating_sub(bottom))),
        (0, top, len(left), height),
        (right, top, len(window_w.saturating_sub(right)), height),
    ];
    display.fill(BACKGROUND, &around).map_err(|e| e.to_string())?;
    match shown {
        Shown::Page { .. } => display.present(width, height, left, top).map_err(|e| e.to_string()),
        Shown::Placeholder { .. } => {
            let edge = i32::try_from(BORDER).unwrap_or(0);
            let inner = |v: u32| v.saturating_sub(2 * BORDER);
            let inside =
                (left.saturating_add(edge), top.saturating_add(edge), inner(width), inner(height));
            display
                .fill(PLACEHOLDER_BORDER, &[(left, top, width, height)])
                .map_err(|e| e.to_string())?;
            display.fill(PLACEHOLDER, &[inside]).map_err(|e| e.to_string())
        }
    }
}
