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
//! `mainsheet-ask`: asks for a document's password in a window of its own (docs/plan.md §4). A viewer
//! starts it, when a document turns out to need one, as
//!
//!   mainsheet-ask --parent PID --name NAME [--again]
//!
//! and reads the password from its stdout, UTF-8 with nothing after it. `--again` says that the one
//! before did not open the document. NAME is the file's, already made safe to show; nothing else of the
//! document comes here.
//!
//! It is a program of its own because of what a window with text takes: the toolkit reads the desktop's
//! fonts, and links image decoders. The viewers stay free of both, and as fast to start as without.
//!
//! With `--outline` before the rest it shows the document's outline instead, and says what is chosen there
//! (`outline.rs`); with `--find` it asks what to find, again and again (`find.rs`); and with `--layers` it lists
//! the document's layers, and says which is to be shown or hidden (`layers.rs`).
//!
//! Exit status: 0 with a password, or once one of the other windows is closed; 1 when the user closed the window
//! without one; 2 for bad arguments; 3 when there could be no window.

mod find;
mod layers;
mod outline;

use std::process::ExitCode;

use mainsheet_sandbox::sys;
use paranoid_ui::{
    App, Button, Entry, Id, Key, Label, Options, Program, Row, UiError, Window, WindowId, run,
};

/// Exit codes (see the module documentation).
const EXIT_CLOSED: u8 = 1;
const EXIT_ARGUMENTS: u8 = 2;
const EXIT_NO_WINDOW: u8 = 3;

/// The widest a file's name is asked to be shown, in pixels, before it is shortened in the middle: a
/// line of some 60 letters.
const NAME_WIDTH: u16 = 420;

/// The one stdout path: the password or the entry chosen, to whoever asked.
#[expect(clippy::disallowed_methods, reason = "the program's one output")]
fn answer(password: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    out.write_all(password.as_bytes())?;
    out.flush()
}

/// The one stderr path: why there was no window.
#[expect(clippy::disallowed_methods, reason = "the program's one error output")]
fn warn(line: &str) {
    use std::io::Write;
    let mut err = std::io::stderr().lock();
    let _ignored = writeln!(err, "mainsheet-ask: {line}");
}

struct Args {
    parent: u32,
    name: String,
    wanted: Wanted,
}

/// What the window is for.
#[derive(Clone, Copy)]
enum Wanted {
    Password { again: bool },
    Outline,
    Find,
    Layers,
}

fn arguments() -> Option<Args> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (parent, name, wanted) =
        match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            ["--parent", parent, "--name", name] => {
                (*parent, *name, Wanted::Password { again: false })
            }
            ["--parent", parent, "--name", name, "--again"] => {
                (*parent, *name, Wanted::Password { again: true })
            }
            ["--outline", "--parent", parent, "--name", name] => (*parent, *name, Wanted::Outline),
            ["--find", "--parent", parent, "--name", name] => (*parent, *name, Wanted::Find),
            ["--layers", "--parent", parent, "--name", name] => (*parent, *name, Wanted::Layers),
            _ => return None,
        };
    Some(Args { parent: parent.parse().ok()?, name: name.to_owned(), wanted })
}

/// Everything that can happen.
#[derive(Clone, Copy)]
enum Message {
    /// The document is to be opened with what is in the entry.
    Open,
    /// It is not to be opened.
    Cancel,
}

struct Ask {
    password: Id<Entry<Message>>,
    /// Set once the answer is given.
    given: std::rc::Rc<std::cell::Cell<bool>>,
}

impl App for Ask {
    type Message = Message;

    fn update(
        &mut self,
        program: &mut Program<Message>,
        from: Option<WindowId>,
        message: Message,
    ) -> Result<(), UiError> {
        if let Message::Cancel = message {
            program.quit();
            return Ok(());
        }
        let Some(ui) = from.and_then(|id| program.window(id)) else { return Ok(()) };
        let password = ui.get(self.password)?.text();
        // No password at all was tried before anybody was asked.
        if password.is_empty() {
            return Ok(());
        }
        self.given.set(answer(password).is_ok());
        program.quit();
        Ok(())
    }
}

fn main() -> ExitCode {
    let Some(Args { parent, name, wanted }) = arguments() else {
        warn("usage: mainsheet-ask [--outline|--find|--layers] --parent PID --name NAME [--again]");
        return ExitCode::from(EXIT_ARGUMENTS);
    };
    // It goes when the viewer does, even one that went before this line; and what is typed here stays
    // out of core dumps and other programs' reach.
    if sys::kill_with_parent().is_err() || sys::parent_pid() != parent {
        return ExitCode::from(EXIT_CLOSED);
    }
    if let Err(e) = sys::set_not_dumpable() {
        warn(&format!("cannot keep the password out of core dumps: {e:?}"));
        return ExitCode::from(EXIT_NO_WINDOW);
    }
    let shown = match wanted {
        Wanted::Password { again } => return password(&name, again),
        Wanted::Outline => outline::show(&name),
        Wanted::Find => find::show(&name),
        Wanted::Layers => layers::show(&name),
    };
    match shown {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            warn(&e);
            ExitCode::from(EXIT_NO_WINDOW)
        }
    }
}

/// Asks for the password of the document `name`; `again` if one was tried already.
fn password(name: &str, again: bool) -> ExitCode {
    let name = name.to_owned();
    let given = std::rc::Rc::new(std::cell::Cell::new(false));
    let theirs = std::rc::Rc::clone(&given);
    let ran = run(Options::new("mainsheet"), move |program| {
        let opened = program.open(Window::new("Password — Mainsheet").fixed(), |ui| {
            let root = ui.root();
            ui.add(root, Label::new(name).bold().shortened(NAME_WIDTH))?;
            ui.add(
                root,
                Label::new(if again {
                    "That password did not open it. Try another."
                } else {
                    "This document is encrypted and needs a password."
                }),
            )?;
            let row = ui.add(root, Row::new())?;
            ui.add(row, Label::new("Password"))?;
            let entry = Entry::new().secret().on_submit(Message::Open);
            let password = ui.add_expanding(row, entry)?;
            let row = ui.add(root, Row::new())?;
            // Pushes the buttons to the right.
            ui.add_expanding(row, Label::default())?;
            ui.add(row, Button::new("Open", Message::Open))?;
            ui.add(row, Button::new("Cancel", Message::Cancel))?;
            ui.on_key(|key, _| (key == Key::Escape).then_some(Message::Cancel));
            ui.focus(password)?;
            Ok(Ask { password, given: theirs })
        })?;
        opened.map(|(_, ask)| ask).ok_or(UiError::Gone)
    });
    match ran {
        Ok(()) if given.get() => ExitCode::SUCCESS,
        Ok(()) => ExitCode::from(EXIT_CLOSED),
        Err(e) => {
            warn(&format!("cannot open a window: {e}"));
            ExitCode::from(EXIT_NO_WINDOW)
        }
    }
}
