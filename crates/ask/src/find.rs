//! What to find in a document: `mainsheet-ask --find`. Each line on stdout is a wish of the user's: `find` and
//! the words, `next`, or `previous`. Each line on stdin says how it goes, and is shown as it is.

use std::io::BufRead;

use paranoid_ui::{
    App, Button, Entry, Id, Key, Label, Options, Program, Proxy, Row, UiError, Window, WindowId,
    run,
};

/// The room for what is to be found, in letters: a few words.
const COLUMNS: u16 = 32;

/// The most of it, in bytes: as much as the viewer passes on.
const MOST: usize = 1024;

/// Everything that can happen.
#[derive(Clone)]
enum Message {
    /// Look for what is in the entry, or for its next place if that was found.
    Find,
    Previous,
    /// How it goes.
    Said(String),
    Close,
}

struct Find {
    window: WindowId,
    entry: Id<Entry<Message>>,
    status: Id<Label>,
    /// What was looked for last.
    last: String,
}

impl App for Find {
    type Message = Message;

    fn update(
        &mut self,
        program: &mut Program<Message>,
        _from: Option<WindowId>,
        message: Message,
    ) -> Result<(), UiError> {
        let Some(ui) = program.window(self.window) else { return Ok(()) };
        let wish = match message {
            Message::Said(how) => return ui.set_text(self.status, &how),
            Message::Close => {
                program.quit();
                return Ok(());
            }
            Message::Find | Message::Previous => {
                let wanted = ui.get(self.entry)?.text().trim();
                if wanted.is_empty() {
                    return Ok(());
                }
                if wanted != self.last {
                    wanted.clone_into(&mut self.last);
                    format!("find {wanted}\n")
                } else if let Message::Previous = message {
                    "previous\n".to_owned()
                } else {
                    "next\n".to_owned()
                }
            }
        };
        // A viewer that does not listen any more has ended.
        if crate::answer(&wish).is_err() {
            program.quit();
        }
        Ok(())
    }
}

/// Hands on what comes on stdin, until nothing more can.
fn listen(proxy: &Proxy<Message>) {
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if proxy.send(Message::Said(line)).is_err() {
            break;
        }
    }
}

/// Asks what to find in the document `name` until the window is closed.
///
/// # Errors
/// Why it could not.
pub(crate) fn show(name: &str) -> Result<(), String> {
    let window = Window::new(format!("Find — {name}")).fixed();
    run(Options::new("mainsheet"), move |program| {
        let opened = program.open(window, |ui| {
            let row = ui.add(ui.root(), Row::new())?;
            let entry = Entry::new().columns(COLUMNS).max_bytes(MOST).on_submit(Message::Find);
            let entry = ui.add_expanding(row, entry)?;
            ui.add(row, Button::new("Next", Message::Find))?;
            ui.add(row, Button::new("Previous", Message::Previous))?;
            // Something, or the line for it would have no height.
            let status = ui.add(ui.root(), Label::new(" "))?;
            ui.on_key(|key, _| (key == Key::Escape).then_some(Message::Close));
            ui.focus(entry)?;
            Ok((entry, status))
        })?;
        let (window, (entry, status)) = opened.ok_or(UiError::Gone)?;
        let proxy = program.proxy();
        std::thread::spawn(move || listen(&proxy));
        Ok(Find { window, entry, status, last: String::new() })
    })
    .map_err(|e| format!("cannot open a window: {e}"))
}
