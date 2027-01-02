//! The place in a document, kept from one time to the next.

#![expect(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    reason = "a test reads the file that is written"
)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use mainsheet_viewer::Keeper;

/// A folder that is not there yet, and goes with the test.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let name = format!("mainsheet-keeper-{name}-{}", std::process::id());
        Self(std::env::temp_dir().join(name))
    }

    fn keeper(&self) -> Keeper {
        Keeper::new(Some(self.0.join("mainsheet")))
    }

    fn text(&self) -> Option<String> {
        std::fs::read_to_string(self.0.join("mainsheet/places")).ok()
    }

    fn write(&self, text: &str) {
        std::fs::create_dir_all(self.0.join("mainsheet")).unwrap();
        std::fs::write(self.0.join("mainsheet/places"), text).unwrap();
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ignored = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn nothing_is_written_unless_it_is_asked_for() {
    let folder = Folder::new("unasked");
    let mut keeper = folder.keeper();
    assert_eq!(keeper.look(b"a document"), None);
    keeper.shown((3, None)).unwrap();
    keeper.end().unwrap();
    assert!(!keeper.is_on());
    assert!(!folder.0.exists());
}

#[test]
fn a_document_opens_where_it_was_left() {
    let folder = Folder::new("left");
    let mut keeper = folder.keeper();
    keeper.begin(b"a document", (3, None)).unwrap();
    keeper.shown((4, None)).unwrap();
    keeper.shown((6, None)).unwrap();

    let mut again = folder.keeper();
    // Of the same size, and different in its last byte or its first.
    assert_eq!(again.look(b"a documenT"), None);
    assert_eq!(again.look(b"A document"), None);
    assert!(!again.is_on());
    assert_eq!(again.look(b"a document"), Some((6, None)));
    assert!(again.is_on());

    again.end().unwrap();
    assert_eq!(folder.keeper().look(b"a document"), None);
    assert_eq!(folder.text().unwrap(), "mainsheet places 1\n", "nothing is left of it");
}

#[test]
fn the_file_says_no_more_than_it_must_and_to_nobody_else() {
    let folder = Folder::new("modes");
    folder.keeper().begin(b"a document", (3, None)).unwrap();
    let text = folder.text().unwrap();
    let line = text.lines().nth(1).unwrap();
    let parts: Vec<&str> = line.split(' ').collect();
    assert_eq!((parts[0], parts[1].len(), parts[2], parts.len()), ("10", 16, "4", 3), "{text}");
    let mode = |path: &str| std::fs::metadata(folder.0.join(path)).unwrap().permissions().mode();
    assert_eq!(mode("mainsheet/places") & 0o777, 0o600);
    assert_eq!(mode("mainsheet") & 0o777, 0o700);
    assert_eq!(std::fs::read_dir(folder.0.join("mainsheet")).unwrap().count(), 1);
}

#[test]
fn the_document_opened_longest_ago_makes_room() {
    let folder = Folder::new("room");
    for i in 0u32..201 {
        folder.keeper().begin(&i.to_le_bytes(), (i, None)).unwrap();
    }
    assert_eq!(folder.keeper().look(&0u32.to_le_bytes()), None);
    assert_eq!(folder.keeper().look(&1u32.to_le_bytes()), Some((1, None)));
    assert_eq!(folder.keeper().look(&200u32.to_le_bytes()), Some((200, None)));
}

#[test]
fn what_cannot_be_read_in_the_file_is_passed_over() {
    let folder = Folder::new("strange");
    folder.keeper().begin(b"a document", (3, None)).unwrap();
    let good = folder.text().unwrap().lines().nth(1).unwrap().to_owned();
    let strange = ["", "x y z", "10 ffff 0", "10 ffff 99999999999", "10 ffff", "\u{202e}"];
    for line in strange.iter().map(|s| (*s).to_owned()).chain([format!("{good} 5 6")]) {
        folder.write(&format!("mainsheet places 1\n{line}\n{good}\n"));
        assert_eq!(folder.keeper().look(b"a document"), Some((3, None)), "{line:?}");
    }
    // Of another program or form, no text at all, or far too long: nothing in it counts.
    for text in [format!("mainsheet places 2\n{good}\n"), good.clone(), String::new()] {
        folder.write(&text);
        assert_eq!(folder.keeper().look(b"a document"), None, "{text:?}");
    }
    folder.write(&format!("mainsheet places 1\n{}{good}\n", "\n".repeat(1 << 20)));
    assert_eq!(folder.keeper().look(b"a document"), None);
}

#[test]
fn where_nothing_can_be_written_it_says_so() {
    assert!(Keeper::new(None).begin(b"a document", (3, None)).is_err());
    let folder = Folder::new("file");
    std::fs::write(&folder.0, "a file where the folder should be").unwrap();
    let mut keeper = folder.keeper();
    assert!(
        keeper.begin(b"a document", (3, None)).unwrap_err().starts_with("cannot keep the place: ")
    );
    assert!(!keeper.is_on());
    std::fs::remove_file(&folder.0).unwrap();
}

/// The size of a book's letters is kept with the page, which would be another without it; and that its pages are dark.
#[test]
fn the_look_of_a_book_is_kept_with_the_page() {
    let folder = Folder::new("letters");
    let mut keeper = folder.keeper();
    keeper.begin(b"a book", (6, Some((5, false)))).unwrap();
    assert_eq!(folder.keeper().look(b"a book"), Some((6, Some((5, false)))));
    keeper.shown((9, Some((2, true)))).unwrap();
    assert_eq!(folder.keeper().look(b"a book"), Some((9, Some((2, true)))));
}
