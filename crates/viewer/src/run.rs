//! The windowed viewer: the helper is started first, the display connected while it locks
//! itself down, the window opened at its final size, and the first page rendered and shown
//! once (docs/plan.md §7). Then events, each burst handled with at most one render.

use std::time::Duration;

use mainsheet_display::{BACKGROUND, Display};

use crate::clock::{self, Instant};
use crate::desk::{Desk, Todo};
use crate::document::{self, Ended, OpenError};
use crate::hand::Hand;
use crate::helper::Spec;
use crate::keeper::{Keeper, Left};
use crate::trail::Trail;
use crate::view::{View, opening_window};

/// The placeholder for a page that cannot be shown, and its border: the viewer's own chrome,
/// never pixels from the helper.
const PLACEHOLDER: u32 = 0x006b_6b6b;
const PLACEHOLDER_BORDER: u32 = 0x00c0_4040;

/// Paper.
const PAPER: u32 = 0x00ff_ffff;
/// Paper of a book with dark pages: what the helper makes of white.
const DARK_PAPER: u32 = 0x001a_1a1a;

/// How long a program may take to make its first page before the window opens without it: long enough for any simple
/// drawing, and short enough that nothing seems to be wrong.
const FIRST_PAGE: Duration = Duration::from_millis(100);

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
pub(crate) enum Shown {
    Page {
        width: u32,
        height: u32,
        at: (i32, i32),
    },
    Placeholder {
        width: u32,
        height: u32,
        at: (i32, i32),
    },
    /// Empty paper, for a page that is still being made; dark where pages are, or it would flash.
    Paper {
        width: u32,
        height: u32,
        at: (i32, i32),
        is_dark: bool,
    },
}

fn microseconds(since: Instant) -> u128 {
    since.elapsed().as_micros()
}

/// Has the pages of a book look as they did when it was left: dark, if they were, and with the letters as large, or the page would be another. Says
/// which page that was.
fn as_left(doc: &mut document::Document, (page, look): Left) -> u32 {
    let (step, is_dark) = look.unzip();
    if is_dark == Some(true) {
        let _ignored = doc.darken(true);
    }
    if let (Some(step), Some((now, _))) = (step, doc.letters())
        && step != now
    {
        // (A step that there is not is one that somebody wrote into the file.)
        let _ignored = doc.enlarge(step, 0, clock::after(FIRST_PAGE));
    }
    page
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
) -> Result<(), Ended> {
    let started = Instant::now();
    let mut keeper = Keeper::at_home();
    let left = keeper.look(&bytes);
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
        Err(e) => return Err(Ended::of(&e, Some(name))),
    };
    doc.make(1, Some(clock::after(FIRST_PAGE))).map_err(|e| format!("{name}: {e}"))?;
    let left = left.map(|place| as_left(&mut doc, place));
    let opened = microseconds(started);
    // Where it was left the last time, if that is kept: at once if the page is there, else as soon as it is made.
    let page = left.filter(|page| *page < doc.pages()).unwrap_or(0);
    let awaited = left.filter(|page| *page >= doc.pages() && doc.is_growing());
    let first = doc.size(page);
    let (sw, sh) = display.screen_size();
    let (w, h) = opening_window(first, (u32::from(sw), u32::from(sh)));
    let (w16, h16) = (u16::try_from(w).unwrap_or(u16::MAX), u16::try_from(h).unwrap_or(u16::MAX));
    display.open_window(w16, h16, name).map_err(|e| e.to_string())?;
    let framebuffer = doc.framebuffer().map_err(|e| e.to_string())?;
    display.attach_framebuffer(framebuffer).map_err(|e| e.to_string())?;
    let mut view = View::new(doc.pages(), (u32::from(w16), u32::from(h16)));
    view.jump(page, 0.0, first);
    let mut desk = Desk {
        doc,
        view,
        hand: Hand::default(),
        contents: None,
        finder: None,
        layers: None,
        trail: Trail::default(),
        pull: None,
        to_end: false,
        keeper,
        awaited,
        note: String::new(),
        asker,
        name,
    };
    // The helper renders while the window manager maps the window; the frame is shown on the
    // first expose, when it can be seen. Pixels sent to a window not yet mapped are lost.
    let (mut shown, mut title) = desk.render();
    set_title(&mut display, &title)?;
    let rendered = microseconds(started);
    let mut exposed = false;
    let mut todo = Todo::default();
    loop {
        while let Some(event) = display.next_event().map_err(|e| e.to_string())? {
            desk.handle(event, &mut todo);
        }
        desk.advance(&mut todo);
        desk.search(&mut todo);
        let Todo { rerender, exposed: expose, represent, retitle, quit, copy, trouble } =
            std::mem::take(&mut todo);
        if quit {
            desk.doc.close();
            return Ok(());
        }
        let trouble = trouble.or_else(|| desk.copy(copy?, &mut display).err());
        if rerender {
            (shown, title) = desk.render();
        } else if retitle {
            title = desk.title();
        }
        if desk.hand.look(&desk.view, &mut desk.doc) || rerender || retitle || trouble.is_some() {
            let leads = || desk.hand.leads_to();
            set_title(&mut display, &trouble.or_else(leads).unwrap_or(title.clone()))?;
        }
        let pointer = desk.hand.pointer(&desk.view, &mut desk.doc);
        display.set_pointer(pointer).map_err(|e| e.to_string())?;
        // Before the first expose there is nothing to show it on.
        if expose || (exposed && (represent || rerender)) {
            show(&mut display, shown)?;
            desk.mark(&mut display)?;
            if let Err(why) = desk.keep(shown) {
                set_title(&mut display, &why)?;
            }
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
                    desk.doc.close();
                    return Ok(());
                }
            }
        }
        display.flush().map_err(|e| e.to_string())?;
        desk.wait(&display, &mut todo)?;
    }
}

/// The longest title: more than a window's bar shows.
const MAX_TITLE: usize = 300;

fn set_title(display: &mut Display, title: &str) -> Result<(), String> {
    display.set_title(&crate::helper::sanitize(title, MAX_TITLE)).map_err(|e| e.to_string())
}

/// Draws `shown` and the background around it.
fn show(display: &mut Display, shown: Shown) -> Result<(), String> {
    let (window_w, window_h) = display.size();
    let (window_w, window_h) = (i32::from(window_w), i32::from(window_h));
    let (width, height, (left, top)) = match shown {
        Shown::Page { width, height, at }
        | Shown::Placeholder { width, height, at }
        | Shown::Paper { width, height, at, is_dark: _ } => (width, height, at),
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
        Shown::Paper { is_dark, .. } => {
            let paper = if is_dark { DARK_PAPER } else { PAPER };
            display.fill(paper, &[(left, top, width, height)]).map_err(|e| e.to_string())
        }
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
