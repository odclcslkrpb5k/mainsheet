//! The layers of a document, to show and hide: `mainsheet-ask --layers`. The list comes on stdin, a line each: how
//! deep, how it is (`shown`, `hidden`, or either with `always` before it; nothing for a heading), and the name,
//! with tabs between; then a line with a dot. The number of one to switch, from 0, goes to stdout, and the list
//! comes again, as things are then.

use std::io::BufRead;

use paranoid_ui::{
    App, Id, Key, List, ListRow, Options, Program, Proxy, Size, UiError, Window, WindowId, run,
};

/// What a level is set in by.
const INDENT: &str = "    ";

/// The room the list asks for, in pixels: some 60 letters by 18 lines.
const ROOM: Size = Size::new(420, 400);

/// The most lines a list has: twice what the viewer sends.
const MOST: usize = 1 << 13;

/// Everything that can happen.
#[derive(Clone)]
enum Message {
    /// The list, as it is now.
    Now(Vec<ListRow>),
    /// This row is to be switched.
    Switch(usize),
    /// The selected one is.
    SwitchSelected,
    Close,
}

struct Layers {
    window: WindowId,
    list: Id<List<Message>>,
}

impl App for Layers {
    type Message = Message;

    fn update(
        &mut self,
        program: &mut Program<Message>,
        _from: Option<WindowId>,
        message: Message,
    ) -> Result<(), UiError> {
        let Some(ui) = program.window(self.window) else { return Ok(()) };
        let row = match message {
            Message::Now(rows) => {
                return ui.update_view(self.list, |list| list.set_rows(rows));
            }
            Message::Switch(row) => Some(row),
            Message::SwitchSelected => ui.view(self.list)?.selected(),
            Message::Close => None,
        };
        // A viewer that does not listen any more has ended.
        if row.is_none_or(|row| crate::answer(&format!("{row}\n")).is_err()) {
            program.quit();
        }
        Ok(())
    }
}

fn row(line: &str) -> Option<ListRow> {
    let mut parts = line.splitn(3, '\t');
    let (depth, state, name) = (parts.next()?, parts.next()?, parts.next()?);
    let row = ListRow::new(format!("{}{name}", INDENT.repeat(depth.parse().ok()?)));
    Some(if state.is_empty() { row.bold() } else { row.detail(state) })
}

/// Hands on each list that comes on stdin, until nothing more can.
fn listen(proxy: &Proxy<Message>) {
    let mut rows: Vec<ListRow> = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line == "." {
            let mut whole = std::mem::take(&mut rows);
            // Rows are the same ones, however they are now.
            for (key, row) in (0u64..).zip(&mut whole) {
                *row = std::mem::take(row).key(key);
            }
            if proxy.send(Message::Now(whole)).is_err() {
                break;
            }
        } else if let Some(row) = row(&line).filter(|_| rows.len() < MOST) {
            rows.push(row);
        } else {
            break;
        }
    }
}

/// Shows the layers of the document `name` until its window is closed.
///
/// # Errors
/// Why it could not.
pub(crate) fn show(name: &str) -> Result<(), String> {
    let window = Window::new(format!("Layers — {name}"));
    run(Options::new("mainsheet"), move |program| {
        let opened = program.open(window, |ui| {
            let list = List::new().on_activate(Message::Switch).at_one_click();
            let list = ui.add_view(ui.root(), list, ROOM)?;
            ui.on_key(|key, _| {
                let space = (key == Key::Char(' ')).then_some(Message::SwitchSelected);
                space.or_else(|| (key == Key::Escape).then_some(Message::Close))
            });
            ui.focus(list)?;
            Ok(list)
        })?;
        let (window, list) = opened.ok_or(UiError::Gone)?;
        let proxy = program.proxy();
        std::thread::spawn(move || listen(&proxy));
        Ok(Layers { window, list })
    })
    .map_err(|e| format!("cannot open a window: {e}"))
}
