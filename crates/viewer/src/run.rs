//! The windowed viewer: the helper is started first, the display connected while it locks
//! itself down, the window opened at its final size, and the first page rendered and shown
//! once (docs/plan.md §7). Then events, each burst handled with at most one render.

use mainsheet_display::{BACKGROUND, Display, Event, Key, Pointer};
use mainsheet_sandbox::sys::{self, POLLIN, PollFd};

use crate::clock::Instant;
use crate::document::{self, Document, OpenError, Outcome};
use crate::helper::Spec;
use crate::view::{Action, Hold, Layout, View, opening_window};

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

/// The first button, held down: where it took hold of the page, how the page lay then, and where the
/// pointer is now.
#[derive(Debug, Clone, Copy)]
struct Held {
    at: (i32, i32),
    hold: Hold,
    now: (i32, i32),
}

impl Held {
    fn new(at: (i32, i32), view: &View, size: (f64, f64)) -> Self {
        Self { at, hold: view.hold(size), now: at }
    }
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
    let mut shown = render(&mut display, &mut doc, &view, name)?;
    let rendered = microseconds(started);
    let mut exposed = false;
    let mut held: Option<Held> = None;
    loop {
        let mut todo = Todo::default();
        while let Some(event) = display.next_event().map_err(|e| e.to_string())? {
            handle(event, &mut display, &mut doc, &mut view, &mut held, &mut todo)?;
        }
        let Todo { rerender, mut represent, quit } = todo;
        if quit {
            doc.close();
            return Ok(());
        }
        if rerender {
            shown = render(&mut display, &mut doc, &view, name)?;
            represent |= exposed;
        }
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
        let mut fds = [PollFd { fd: display.fd(), events: POLLIN, revents: 0 }];
        match sys::poll(&mut fds, -1) {
            Ok(_) | Err(sys::Errno::EINTR) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// What a burst of events leaves to be done, once for all of them.
#[derive(Debug, Clone, Copy, Default)]
struct Todo {
    rerender: bool,
    represent: bool,
    quit: bool,
}

/// Applies one event to the view.
fn handle(
    event: Event,
    display: &mut Display,
    doc: &mut Document,
    view: &mut View,
    held: &mut Option<Held>,
    todo: &mut Todo,
) -> Result<(), String> {
    let before = view.clone();
    match event {
        Event::Close | Event::Key(Key::Quit) => todo.quit = true,
        Event::Expose => todo.represent = true,
        Event::Resized { width, height } => {
            view.resize((u32::from(width), u32::from(height)));
            *held = held.map(|h| Held::new(h.now, view, doc.size(view.page())));
        }
        Event::Key(key) => {
            view.act(action(key), doc.size(view.page()));
            // What moved under the pointer is taken hold of anew, as it lies now.
            *held = held.map(|h| Held::new(h.now, view, doc.size(view.page())));
        }
        Event::Press { x, y } => {
            *held = Some(Held::new((x, y), view, doc.size(view.page())));
        }
        Event::Drag { x, y } => {
            let size = doc.size(view.page());
            if let Some(held) = held {
                held.now = (x, y);
                if view.can_pan(size) {
                    let by = (x.saturating_sub(held.at.0), y.saturating_sub(held.at.1));
                    view.drag(held.hold, by, size);
                    display.set_pointer(Pointer::Dragging).map_err(|e| e.to_string())?;
                }
            }
        }
        Event::Release { .. } => {
            *held = None;
            display.set_pointer(Pointer::Usual).map_err(|e| e.to_string())?;
        }
    }
    todo.rerender |= *view != before;
    Ok(())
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
        Key::Right | Key::Quit => Action::Right,
        Key::ZoomIn => Action::ZoomIn,
        Key::ZoomOut => Action::ZoomOut,
        Key::ZoomFit => Action::ZoomFit,
    }
}

/// Renders the current page into the framebuffer (or decides on a placeholder) and sets the
/// title; [`show`] puts it on screen.
fn render(
    display: &mut Display,
    doc: &mut Document,
    view: &View,
    name: &str,
) -> Result<Shown, String> {
    let page = view.page();
    let size = doc.size(page);
    let Layout { dpi_milli, viewport, dest } = view.layout(size);
    let position =
        format!("{name} — {}/{} — {}%", page.saturating_add(1), view.pages(), view.percent(size));
    let (shown, title) = match doc.render(page, dpi_milli, viewport) {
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
    };
    display.set_title(&crate::helper::sanitize(&title, 300)).map_err(|e| e.to_string())?;
    Ok(shown)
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
