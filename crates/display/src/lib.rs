#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::string_slice,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]
#![forbid(unsafe_code)]
//! The window (docs/plan.md §4, §7): an X11 connection through x11rb, a framebuffer shown with
//! MIT-SHM straight from the memfd the render helper draws into, the viewer's own chrome, and
//! input. This is the only crate that may use x11rb (`tools/check-structure`); it never sees a
//! document byte, only pixels and the viewer's titles.
//!
//! For time to first frame it counts what costs: round trips to the server before the window
//! is mapped (one, for the atoms and the SHM version together) and frames presented. Geometry
//! changes after the window is mapped are not counted because they cannot happen: the window
//! is created at its final size, and this crate has no call that moves or resizes it.

use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};

use x11rb::connection::Connection;
use x11rb::errors::{ConnectError, ConnectionError, ReplyError, ReplyOrIdError};
use x11rb::protocol::Event as XEvent;
use x11rb::protocol::render::{Color, ConnectionExt as _, CreatePictureAux, PictOp, Picture};
use x11rb::protocol::shm::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeGCAux, ChangeWindowAttributesAux, ConnectionExt as _, CreateGCAux,
    CreateWindowAux, EventMask, ImageFormat, KeyButMask, PropMode, Rectangle,
    SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, Timestamp, Visualid,
    Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// The only depth this display draws at: 24-bit colour in 32-bit pixels, BGRX in memory, which
/// is what the helper writes. Every X server of the platform offers it.
const DEPTH: u8 = 24;

/// Bits per pixel of the image format at [`DEPTH`] that the framebuffer layout assumes.
const BITS_PER_PIXEL: u8 = 32;

/// The window's background and the frame around a page: a dark grey that sets the page off.
pub const BACKGROUND: u32 = 0x003a_3a3a;

/// MIT-SHM 1.2 is the first version that takes a memfd (`AttachFd`).
const SHM_FD_VERSION: (u16, u16) = (1, 2);

/// Why the display could not start or went away.
#[derive(Debug)]
pub enum Error {
    Connect(ConnectError),
    Connection(ConnectionError),
    Reply(String),
    /// The server has no 24-bit, 32-bits-per-pixel format, or no MIT-SHM 1.2.
    Unsupported(&'static str),
    /// A size beyond what X can express (65535 pixels a side).
    TooLarge,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect(e) => write!(f, "cannot connect to the X server: {e}"),
            Self::Connection(e) => write!(f, "the X connection failed: {e}"),
            Self::Reply(e) => write!(f, "the X server refused a request: {e}"),
            Self::Unsupported(what) => write!(f, "the X server lacks {what}"),
            Self::TooLarge => f.write_str("a size beyond what X can express"),
        }
    }
}

impl std::error::Error for Error {}

impl From<ConnectError> for Error {
    fn from(e: ConnectError) -> Self {
        Self::Connect(e)
    }
}

impl From<ConnectionError> for Error {
    fn from(e: ConnectionError) -> Self {
        Self::Connection(e)
    }
}

impl From<ReplyError> for Error {
    fn from(e: ReplyError) -> Self {
        Self::Reply(e.to_string())
    }
}

impl From<ReplyOrIdError> for Error {
    fn from(e: ReplyOrIdError) -> Self {
        Self::Reply(e.to_string())
    }
}

/// What the user did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Key(Key),
    /// The window's contents must be drawn again.
    Expose,
    /// The window has a new size.
    Resized {
        width: u16,
        height: u16,
    },
    /// The window manager asked the window to close.
    Close,
    /// The first button went down here, in pixels from the window's top left, with Shift held or not, at
    /// this time of the server's, in milliseconds.
    Press {
        x: i32,
        y: i32,
        shift: bool,
        time: u32,
    },
    /// The pointer is here, with the first button down; outside the window too.
    Drag {
        x: i32,
        y: i32,
    },
    /// The pointer is here, with no button of note down.
    Move {
        x: i32,
        y: i32,
    },
    /// The pointer left the window.
    Leave,
    /// The first button went up here.
    Release {
        x: i32,
        y: i32,
    },
}

/// What the pointer looks like over the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pointer {
    /// The desktop's usual one.
    Usual,
    /// The page is being dragged: the arrows to every side.
    Dragging,
    /// Over a link: the hand.
    Hand,
    /// Text is being selected: the bar.
    Text,
}

/// The glyph of the arrows to every side in X's cursor font (`XC_fleur`, X11 `cursorfont.h`); its mask is
/// the glyph after it, as for all of them.
const FLEUR: u16 = 52;

/// The pointing hand in the same font (`XC_hand2`).
const HAND: u16 = 60;

/// The bar for text (`XC_xterm`).
const BAR: u16 = 152;

/// Where other programs look for text (X's ICCCM §2.6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owned {
    /// What was selected last: the middle button puts it in.
    Primary,
    /// What was copied last.
    Clipboard,
}

/// The keys the viewer acts on; everything else is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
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
    /// The document's outline, shown or put away.
    Outline,
    /// The list of the document's layers, shown or put away.
    Layers,
    /// The selected text to the clipboard.
    Copy,
    /// A search, begun or ended; its next place, and the one before.
    Find,
    FindNext,
    FindPrevious,
    /// To where the last leap was made from, and there again.
    Back,
    Forward,
    /// The place in this document, kept for the next time or forgotten.
    Keep,
    /// Everything in a book larger on its pages, or smaller.
    LettersLarger,
    LettersSmaller,
    /// The pages of a book light on dark, or as they are written.
    Dark,
    Quit,
}

/// The counters that time to first frame is gated on (docs/plan.md §7).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// Waits for a server reply before the window was mapped.
    pub round_trips_before_map: u32,
    /// Framebuffer images presented.
    pub frames: u32,
}

#[derive(Debug, Clone, Copy)]
struct Atoms {
    wm_protocols: Atom,
    wm_delete_window: Atom,
    net_wm_name: Atom,
    utf8_string: Atom,
}

/// What the ways to hand text to another program are called.
#[derive(Debug, Clone, Copy)]
struct TextAtoms {
    clipboard: Atom,
    targets: Atom,
    /// `text/plain;charset=utf-8`, which newer programs ask for.
    plain: Atom,
}

/// Keysyms (X11 `keysymdef.h`) of the keys the viewer uses.
mod keysym {
    // Values from X11's keysymdef.h: Latin-1 keys are their code points, the rest 0xff__.
    pub(super) const SPACE: u32 = 0x20;
    pub(super) const PLUS: u32 = 0x2b;
    pub(super) const LESS: u32 = 0x3c;
    pub(super) const GREATER: u32 = 0x3e;
    pub(super) const MINUS: u32 = 0x2d;
    pub(super) const ZERO: u32 = 0x30;
    pub(super) const EQUAL: u32 = 0x3d;
    pub(super) const SLASH: u32 = 0x2f;
    pub(super) const CAPITAL_N: u32 = 0x4e;
    pub(super) const C: u32 = 0x63;
    pub(super) const D: u32 = 0x64;
    pub(super) const F: u32 = 0x66;
    pub(super) const L: u32 = 0x6c;
    pub(super) const N: u32 = 0x6e;
    pub(super) const O: u32 = 0x6f;
    pub(super) const Q: u32 = 0x71;
    pub(super) const T: u32 = 0x74;
    pub(super) const BACKSPACE: u32 = 0xff08;
    pub(super) const ESCAPE: u32 = 0xff1b;
    pub(super) const HOME: u32 = 0xff50;
    pub(super) const LEFT: u32 = 0xff51;
    pub(super) const UP: u32 = 0xff52;
    pub(super) const RIGHT: u32 = 0xff53;
    pub(super) const DOWN: u32 = 0xff54;
    pub(super) const PAGE_UP: u32 = 0xff55;
    pub(super) const PAGE_DOWN: u32 = 0xff56;
    pub(super) const END: u32 = 0xff57;
    pub(super) const KP_ADD: u32 = 0xffab;
    pub(super) const KP_SUBTRACT: u32 = 0xffad;
}

/// The keys that mean something with Control held.
fn control_key_of(sym: u32) -> Option<Key> {
    match sym {
        keysym::C => Some(Key::Copy),
        keysym::F => Some(Key::Find),
        _ => None,
    }
}

/// The keys that mean something with Alt held, as in browsers.
fn alt_key_of(sym: u32) -> Option<Key> {
    match sym {
        keysym::LEFT => Some(Key::Back),
        keysym::RIGHT => Some(Key::Forward),
        _ => None,
    }
}

fn key_of(sym: u32) -> Option<Key> {
    use keysym::{
        BACKSPACE, CAPITAL_N, D, DOWN, END, EQUAL, ESCAPE, GREATER, HOME, KP_ADD, KP_SUBTRACT, L,
        LEFT, LESS, MINUS, N, O, PAGE_DOWN, PAGE_UP, PLUS, Q, RIGHT, SLASH, SPACE, T, UP, ZERO,
    };
    Some(match sym {
        PAGE_DOWN | SPACE => Key::NextPage,
        PAGE_UP | BACKSPACE => Key::PreviousPage,
        HOME => Key::FirstPage,
        END => Key::LastPage,
        UP => Key::Up,
        DOWN => Key::Down,
        LEFT => Key::Left,
        RIGHT => Key::Right,
        PLUS | EQUAL | KP_ADD => Key::ZoomIn,
        MINUS | KP_SUBTRACT => Key::ZoomOut,
        ZERO => Key::ZoomFit,
        O => Key::Outline,
        L => Key::Layers,
        SLASH => Key::Find,
        N => Key::FindNext,
        CAPITAL_N => Key::FindPrevious,
        T => Key::Keep,
        GREATER => Key::LettersLarger,
        LESS => Key::LettersSmaller,
        D => Key::Dark,
        Q | ESCAPE => Key::Quit,
        _ => return None,
    })
}

/// The keyboard map, fetched when the first key is pressed (not before the first frame).
#[derive(Debug)]
struct Keymap {
    first: u8,
    per_code: usize,
    syms: Vec<u32>,
}

impl Keymap {
    /// The keysym of `code` in the column for `shifted`, falling back to the first column.
    fn sym(&self, code: u8, shifted: bool) -> Option<u32> {
        let row = usize::from(code.checked_sub(self.first)?).checked_mul(self.per_code)?;
        let column = |c: usize| self.syms.get(row.checked_add(c)?).copied().filter(|s| *s != 0);
        if shifted { column(1).or_else(|| column(0)) } else { column(0) }
    }
}

/// `rects` (x, y, width, height) as X has them, each number the nearest it can say.
fn rectangles(rects: &[(i32, i32, u32, u32)]) -> Vec<Rectangle> {
    let place = |v: i32| i16::try_from(v).unwrap_or(if v < 0 { i16::MIN } else { i16::MAX });
    let side = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
    let one = |&(x, y, width, height): &(i32, i32, u32, u32)| Rectangle {
        x: place(x),
        y: place(y),
        width: side(width),
        height: side(height),
    };
    rects.iter().map(one).collect()
}

/// A colour (0xRRGGBB) that lets through what lies beneath: not at all at 255.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tint {
    pub colour: u32,
    pub opacity: u8,
}

/// An open window.
#[derive(Debug)]
pub struct Display {
    conn: RustConnection,
    root: Window,
    screen: (u16, u16),
    window: Window,
    gc: u32,
    segment: Option<shm::Seg>,
    atoms: Atoms,
    keymap: Option<Keymap>,
    width: u16,
    height: u16,
    mapped: bool,
    pointer: Pointer,
    /// When the user last did something, by the server's clock.
    time: Timestamp,
    /// The text this window owns, by the selection's atom; and the atoms for it, once there was any.
    texts: Vec<(Atom, String)>,
    text_atoms: Option<TextAtoms>,
    /// The colours the window has: the screen's own.
    visual: Visualid,
    /// The window as RENDER draws on it, once something was tinted.
    picture: Option<Picture>,
    counters: Counters,
}

impl Display {
    /// Connects and checks the server can show the framebuffer: one round trip, for the atoms
    /// and the MIT-SHM version together.
    ///
    /// # Errors
    /// [`Error`] if there is no server, or it lacks the format or MIT-SHM 1.2.
    pub fn connect() -> Result<Self, Error> {
        let (conn, screen_num) = RustConnection::connect(None)?;
        let screen = conn.setup().roots.get(screen_num).ok_or(Error::Unsupported("a screen"))?;
        let (root, visual) = (screen.root, screen.root_visual);
        let screen_size = (screen.width_in_pixels, screen.height_in_pixels);
        let format_ok = conn
            .setup()
            .pixmap_formats
            .iter()
            .any(|f| f.depth == DEPTH && f.bits_per_pixel == BITS_PER_PIXEL);
        let visual_ok = screen.allowed_depths.iter().any(|d| d.depth == DEPTH);
        if !format_ok || !visual_ok {
            return Err(Error::Unsupported("24-bit colour in 32-bit pixels"));
        }
        let names: [&[u8]; 4] =
            [b"WM_PROTOCOLS", b"WM_DELETE_WINDOW", b"_NET_WM_NAME", b"UTF8_STRING"];
        let cookies = names.map(|n| conn.intern_atom(false, n));
        let shm_version = conn.shm_query_version()?;
        let mut atoms = [0; 4];
        for (atom, cookie) in atoms.iter_mut().zip(cookies) {
            *atom = cookie?.reply()?.atom;
        }
        let version = shm_version.reply().map_err(|_e| Error::Unsupported("MIT-SHM"))?;
        if (version.major_version, version.minor_version) < SHM_FD_VERSION {
            return Err(Error::Unsupported("MIT-SHM 1.2"));
        }
        let [wm_protocols, wm_delete_window, net_wm_name, utf8_string] = atoms;
        let window = conn.generate_id()?;
        let gc = conn.generate_id()?;
        Ok(Self {
            conn,
            root,
            screen: screen_size,
            window,
            gc,
            segment: None,
            atoms: Atoms { wm_protocols, wm_delete_window, net_wm_name, utf8_string },
            keymap: None,
            width: 0,
            height: 0,
            mapped: false,
            pointer: Pointer::Usual,
            time: x11rb::CURRENT_TIME,
            texts: Vec::new(),
            text_atoms: None,
            visual,
            picture: None,
            counters: Counters { round_trips_before_map: 1, ..Counters::default() },
        })
    }

    /// Creates and maps the window at its final size, with its title. Nothing waits for the
    /// server here.
    ///
    /// # Errors
    /// [`Error::Connection`] if the connection fails.
    pub fn open_window(&mut self, width: u16, height: u16, title: &str) -> Result<(), Error> {
        let events = EventMask::EXPOSURE
            | EventMask::KEY_PRESS
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::POINTER_MOTION
            | EventMask::LEAVE_WINDOW
            | EventMask::STRUCTURE_NOTIFY;
        self.conn.create_window(
            DEPTH,
            self.window,
            self.root,
            0,
            0,
            width.max(1),
            height.max(1),
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new().background_pixel(BACKGROUND).event_mask(events),
        )?;
        self.conn.create_gc(self.gc, self.window, &CreateGCAux::new().graphics_exposures(0))?;
        self.conn.change_property32(
            PropMode::REPLACE,
            self.window,
            self.atoms.wm_protocols,
            AtomEnum::ATOM,
            &[self.atoms.wm_delete_window],
        )?;
        self.conn.change_property8(
            PropMode::REPLACE,
            self.window,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"mainsheet\0Mainsheet\0",
        )?;
        self.set_title(title)?;
        self.conn.map_window(self.window)?;
        self.conn.flush()?;
        self.width = width;
        self.height = height;
        self.mapped = true;
        Ok(())
    }

    /// Changes what the pointer looks like over the window.
    ///
    /// # Errors
    /// [`Error`] if the connection fails.
    pub fn set_pointer(&mut self, pointer: Pointer) -> Result<(), Error> {
        if pointer == self.pointer {
            return Ok(());
        }
        let cursor = match pointer {
            Pointer::Usual => x11rb::NONE,
            Pointer::Dragging => self.glyph_cursor(FLEUR)?,
            Pointer::Hand => self.glyph_cursor(HAND)?,
            Pointer::Text => self.glyph_cursor(BAR)?,
        };
        let change = ChangeWindowAttributesAux::new().cursor(cursor);
        self.conn.change_window_attributes(self.window, &change)?;
        if cursor != x11rb::NONE {
            // The window keeps it.
            self.conn.free_cursor(cursor)?;
        }
        self.pointer = pointer;
        Ok(())
    }

    /// A cursor from the server's own font, black with a white edge.
    fn glyph_cursor(&self, glyph: u16) -> Result<u32, Error> {
        let (font, cursor) = (self.conn.generate_id()?, self.conn.generate_id()?);
        let (black, white) = (0, u16::MAX);
        self.conn.open_font(font, b"cursor")?;
        self.conn.create_glyph_cursor(
            cursor,
            font,
            font,
            glyph,
            glyph.saturating_add(1),
            black,
            black,
            black,
            white,
            white,
            white,
        )?;
        self.conn.close_font(font)?;
        Ok(cursor)
    }

    /// Shares the framebuffer memfd with the server (it maps it read-only).
    ///
    /// # Errors
    /// [`Error::Connection`] if the connection fails.
    pub fn attach_framebuffer(&mut self, fd: OwnedFd) -> Result<(), Error> {
        let segment = self.conn.generate_id()?;
        self.conn.shm_attach_fd(segment, fd, true)?;
        self.segment = Some(segment);
        Ok(())
    }

    /// Sets the window title (`_NET_WM_NAME` as UTF-8, and `WM_NAME`). The caller sanitizes it.
    ///
    /// # Errors
    /// [`Error::Connection`] if the connection fails.
    pub fn set_title(&mut self, title: &str) -> Result<(), Error> {
        let a = self.atoms;
        self.conn.change_property8(
            PropMode::REPLACE,
            self.window,
            a.net_wm_name,
            a.utf8_string,
            title.as_bytes(),
        )?;
        self.conn.change_property8(
            PropMode::REPLACE,
            self.window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            title.as_bytes(),
        )?;
        Ok(())
    }

    /// Shows the framebuffer's first `width × height` pixels (rows of `width × 4` bytes) with
    /// their top left at `(x, y)` in the window.
    ///
    /// # Errors
    /// [`Error::TooLarge`] for sizes X cannot express, [`Error::Connection`] if the connection
    /// fails.
    pub fn present(&mut self, width: u32, height: u32, x: i32, y: i32) -> Result<(), Error> {
        let Some(segment) = self.segment else { return Ok(()) };
        let w = u16::try_from(width).map_err(|_e| Error::TooLarge)?;
        let h = u16::try_from(height).map_err(|_e| Error::TooLarge)?;
        let x = i16::try_from(x).map_err(|_e| Error::TooLarge)?;
        let y = i16::try_from(y).map_err(|_e| Error::TooLarge)?;
        self.conn.shm_put_image(
            self.window,
            self.gc,
            w,
            h,
            0,
            0,
            w,
            h,
            x,
            y,
            DEPTH,
            ImageFormat::Z_PIXMAP.into(),
            false,
            segment,
            0,
        )?;
        self.counters.frames = self.counters.frames.saturating_add(1);
        Ok(())
    }

    /// Fills rectangles `(x, y, width, height)` with `colour` (0xRRGGBB): the viewer's chrome.
    ///
    /// # Errors
    /// [`Error::Connection`] if the connection fails.
    pub fn fill(&mut self, colour: u32, rects: &[(i32, i32, u32, u32)]) -> Result<(), Error> {
        let rects = rectangles(rects);
        self.conn.change_gc(self.gc, &ChangeGCAux::new().foreground(colour))?;
        self.conn.poly_fill_rectangle(self.window, self.gc, &rects)?;
        Ok(())
    }

    /// Lays `tint` over what is in the rectangles, once however many of them a pixel is in.
    ///
    /// # Errors
    /// [`Error::Unsupported`] if the server has no RENDER, or [`Error`] if the connection fails.
    pub fn tint(&mut self, tint: Tint, rects: &[(i32, i32, u32, u32)]) -> Result<(), Error> {
        if rects.is_empty() {
            return Ok(());
        }
        let picture = self.picture()?;
        // One rectangle over all, seen through the others.
        let clip = rectangles(rects);
        self.conn.render_set_picture_clip_rectangles(picture, 0, 0, &clip)?;
        // Colours are multiplied by their opacity (RENDER §8); 257 makes 255 the largest of 16 bits.
        let alpha = u16::from(tint.opacity).saturating_mul(257);
        let part = |shift: u32| {
            let channel = tint.colour.checked_shr(shift).unwrap_or(0) & 0xff;
            let product = channel.saturating_mul(u32::from(tint.opacity)).saturating_mul(257) / 255;
            u16::try_from(product).unwrap_or(u16::MAX)
        };
        let colour = Color { red: part(16), green: part(8), blue: part(0), alpha };
        let all = Rectangle { x: 0, y: 0, width: self.width, height: self.height };
        self.conn.render_fill_rectangles(PictOp::OVER, picture, colour, &[all])?;
        Ok(())
    }

    /// The window as RENDER draws on it, made when it is first needed.
    fn picture(&mut self) -> Result<Picture, Error> {
        if let Some(picture) = self.picture {
            return Ok(picture);
        }
        let missing = |_e| Error::Unsupported("RENDER");
        let formats = self.conn.render_query_pict_formats()?.reply().map_err(missing)?;
        let visual = self.visual;
        let mut visuals = formats.screens.iter().flat_map(|s| &s.depths).flat_map(|d| &d.visuals);
        let format = visuals.find(|v| v.visual == visual).map(|v| v.format);
        let format = format.ok_or(Error::Unsupported("RENDER for its own colours"))?;
        let picture = self.conn.generate_id()?;
        let none = CreatePictureAux::new();
        self.conn.render_create_picture(picture, self.window, format, &none)?;
        Ok(*self.picture.insert(picture))
    }

    /// Has `text` where other programs look for it, until one of them has something else there.
    ///
    /// # Errors
    /// [`Error`] if the connection fails.
    pub fn own(&mut self, which: Owned, text: String) -> Result<(), Error> {
        let atoms = if let Some(atoms) = self.text_atoms {
            atoms
        } else {
            let names: [&[u8]; 3] = [b"CLIPBOARD", b"TARGETS", b"text/plain;charset=utf-8"];
            let mut got = [0; 3];
            for (atom, cookie) in got.iter_mut().zip(names.map(|n| self.conn.intern_atom(false, n)))
            {
                *atom = cookie?.reply()?.atom;
            }
            let [clipboard, targets, plain] = got;
            *self.text_atoms.insert(TextAtoms { clipboard, targets, plain })
        };
        let selection = match which {
            Owned::Primary => AtomEnum::PRIMARY.into(),
            Owned::Clipboard => atoms.clipboard,
        };
        self.conn.set_selection_owner(self.window, selection, self.time)?;
        self.texts.retain(|(owned, _)| *owned != selection);
        self.texts.push((selection, text));
        Ok(())
    }

    /// Hands the text of a selection to the program that asks for it (ICCCM §2.2).
    fn hand_over(&mut self, asked: &SelectionRequestEvent) -> Result<(), Error> {
        let Some(atoms) = self.text_atoms else { return Ok(()) };
        let text = self.texts.iter().find(|(owned, _)| *owned == asked.selection);
        // Programs from before 1990 name no property.
        let property = if asked.property == x11rb::NONE { asked.target } else { asked.property };
        let utf_8 = [self.atoms.utf8_string, atoms.plain];
        let window = asked.requestor;
        let answered = match text {
            Some(_) if asked.target == atoms.targets => {
                let targets = [atoms.targets, self.atoms.utf8_string, atoms.plain];
                self.conn.change_property32(
                    PropMode::REPLACE,
                    window,
                    property,
                    AtomEnum::ATOM,
                    &targets,
                )?;
                true
            }
            Some((_, text)) if utf_8.contains(&asked.target) => {
                let kind = asked.target;
                self.conn.change_property8(
                    PropMode::REPLACE,
                    window,
                    property,
                    kind,
                    text.as_bytes(),
                )?;
                true
            }
            _ => false,
        };
        let answer = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: asked.time,
            requestor: window,
            selection: asked.selection,
            target: asked.target,
            property: if answered { property } else { x11rb::NONE },
        };
        self.conn.send_event(false, window, EventMask::NO_EVENT, answer)?;
        self.conn.flush()?;
        Ok(())
    }

    /// Sends what is buffered to the server.
    ///
    /// # Errors
    /// [`Error::Connection`] if the connection fails.
    pub fn flush(&mut self) -> Result<(), Error> {
        self.conn.flush()?;
        Ok(())
    }

    /// Waits until the server has handled everything sent so far.
    ///
    /// # Errors
    /// [`Error`] if the connection fails.
    pub fn sync(&mut self) -> Result<(), Error> {
        if !self.mapped {
            self.counters.round_trips_before_map =
                self.counters.round_trips_before_map.saturating_add(1);
        }
        self.conn.get_input_focus()?.reply()?;
        Ok(())
    }

    /// The screen's size, from the connection setup (no round trip).
    #[must_use]
    pub fn screen_size(&self) -> (u16, u16) {
        self.screen
    }

    /// The window's size.
    #[must_use]
    pub fn size(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    #[must_use]
    pub fn counters(&self) -> Counters {
        self.counters
    }

    /// The connection's descriptor, to wait on with the helper's.
    #[must_use]
    pub fn fd(&self) -> RawFd {
        self.conn.stream().as_fd().as_raw_fd()
    }

    /// The next event already received, if any. Call until `None` before waiting on
    /// [`Display::fd`]: events may already sit in the connection's buffer.
    ///
    /// # Errors
    /// [`Error`] if the connection fails.
    pub fn next_event(&mut self) -> Result<Option<Event>, Error> {
        while let Some(event) = self.conn.poll_for_event()? {
            if let Some(e) = self.translate(&event)? {
                return Ok(Some(e));
            }
        }
        Ok(None)
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the viewer acts on a handful of the protocol's many events"
    )]
    fn translate(&mut self, event: &XEvent) -> Result<Option<Event>, Error> {
        Ok(match event {
            XEvent::Expose(e) if e.count == 0 => Some(Event::Expose),
            XEvent::ConfigureNotify(e) if (e.width, e.height) != (self.width, self.height) => {
                self.width = e.width;
                self.height = e.height;
                Some(Event::Resized { width: e.width, height: e.height })
            }
            XEvent::ClientMessage(e)
                if e.type_ == self.atoms.wm_protocols
                    && e.data.as_data32().first() == Some(&self.atoms.wm_delete_window) =>
            {
                Some(Event::Close)
            }
            XEvent::ButtonPress(e) => match e.detail {
                1 => {
                    self.time = e.time;
                    let shift = u16::from(e.state) & u16::from(KeyButMask::SHIFT) != 0;
                    let (x, y) = (e.event_x.into(), e.event_y.into());
                    Some(Event::Press { x, y, shift, time: e.time })
                }
                // Buttons 4 and 5 are the wheel's up and down.
                4 => Some(Event::Key(Key::Up)),
                5 => Some(Event::Key(Key::Down)),
                // The thumb's buttons, which go back and forward in browsers.
                8 => Some(Event::Key(Key::Back)),
                9 => Some(Event::Key(Key::Forward)),
                _ => None,
            },
            XEvent::ButtonRelease(e) if e.detail == 1 => {
                self.time = e.time;
                Some(Event::Release { x: e.event_x.into(), y: e.event_y.into() })
            }
            XEvent::MotionNotify(e) => {
                let (x, y) = (e.event_x.into(), e.event_y.into());
                let first = u16::from(e.state) & u16::from(KeyButMask::BUTTON1) != 0;
                Some(if first { Event::Drag { x, y } } else { Event::Move { x, y } })
            }
            XEvent::LeaveNotify(_) => Some(Event::Leave),
            XEvent::KeyPress(e) => {
                let shifted = u16::from(e.state) & u16::from(KeyButMask::SHIFT) != 0;
                self.time = e.time;
                let held = |mask: KeyButMask| u16::from(e.state) & u16::from(mask) != 0;
                // Alt is the first modifier wherever it is one (X11's convention, not its rule).
                let (control, alt) = (held(KeyButMask::CONTROL), held(KeyButMask::MOD1));
                let meaning = match (control, alt) {
                    (true, _) => control_key_of,
                    (false, true) => alt_key_of,
                    (false, false) => key_of,
                };
                let shifted = shifted && !control && !alt;
                self.keysym(e.detail, shifted)?.and_then(meaning).map(Event::Key)
            }
            XEvent::SelectionRequest(e) => {
                self.hand_over(e)?;
                None
            }
            XEvent::SelectionClear(e) => {
                self.texts.retain(|(selection, _)| *selection != e.selection);
                None
            }
            XEvent::MappingNotify(_) => {
                self.keymap = None;
                None
            }
            _ => None,
        })
    }

    fn keysym(&mut self, code: u8, shifted: bool) -> Result<Option<u32>, Error> {
        if self.keymap.is_none() {
            let setup = self.conn.setup();
            let (first, last) = (setup.min_keycode, setup.max_keycode);
            let count = last.saturating_sub(first).saturating_add(1);
            let reply = self.conn.get_keyboard_mapping(first, count)?.reply()?;
            self.keymap = Some(Keymap {
                first,
                per_code: usize::from(reply.keysyms_per_keycode),
                syms: reply.keysyms,
            });
        }
        Ok(self.keymap.as_ref().and_then(|k| k.sym(code, shifted)))
    }
}
