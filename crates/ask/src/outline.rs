//! The outline of a document as a list to choose from: `mainsheet-ask --outline`. The entries come on
//! stdin, a line each: how deep, the page's number or nothing, and the title, with tabs between. The
//! number of a chosen entry, from 0, goes to stdout, a line for each choice, while the window stays.

use std::io::Read;

use paranoid_ui::{
    App, Key, List, ListRow, Options, Program, Size, UiError, Window, WindowId, run,
};

/// The most that is read: 16 Ki entries of 200 characters, each of 4 bytes at most, and their numbers.
const MOST: u64 = 16 << 20;

/// What a level is set in by.
const INDENT: &str = "    ";

/// The room the list asks for, in pixels: some 60 letters by 25 lines.
const ROOM: Size = Size::new(420, 560);

/// Everything that can happen.
#[derive(Clone, Copy)]
enum Message {
    /// This entry was chosen.
    Go(usize),
    Close,
}

struct Outline;

impl App for Outline {
    type Message = Message;

    fn update(
        &mut self,
        program: &mut Program<Message>,
        _from: Option<WindowId>,
        message: Message,
    ) -> Result<(), UiError> {
        match message {
            // A viewer that does not listen any more has ended.
            Message::Go(entry) if crate::answer(&format!("{entry}\n")).is_ok() => {}
            Message::Go(_) | Message::Close => program.quit(),
        }
        Ok(())
    }
}

fn row(line: &str) -> Option<ListRow> {
    let mut parts = line.splitn(3, '\t');
    let (depth, page, title) = (parts.next()?, parts.next()?, parts.next()?);
    let row = ListRow::new(format!("{}{title}", INDENT.repeat(depth.parse().ok()?)));
    Some(if page.is_empty() { row } else { row.detail(page) })
}

/// Shows the outline of the document `name` until its window is closed.
///
/// # Errors
/// Why it could not.
pub(crate) fn show(name: &str) -> Result<(), String> {
    let mut told = String::new();
    std::io::stdin().lock().take(MOST).read_to_string(&mut told).map_err(|e| e.to_string())?;
    let rows: Option<Vec<ListRow>> = told.lines().map(row).collect();
    let rows = rows.ok_or("the entries are not as they should be")?;
    let window = Window::new(format!("Contents — {name}"));
    run(Options::new("mainsheet"), move |program| {
        let opened = program.open(window, |ui| {
            let mut list = List::new().on_select(Message::Go).on_activate(Message::Go);
            let _nothing_is_open_yet = list.set_rows(rows);
            let list = ui.add_view(ui.root(), list, ROOM)?;
            ui.on_key(|key, _| (key == Key::Escape).then_some(Message::Close));
            ui.focus(list)?;
            Ok(())
        })?;
        opened.map(|_| Outline).ok_or(UiError::Gone)
    })
    .map_err(|e| format!("cannot open a window: {e}"))
}
