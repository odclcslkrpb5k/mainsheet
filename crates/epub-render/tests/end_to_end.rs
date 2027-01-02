//! The real helper, started, locked down and asked by the real viewer code.

#![expect(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests: a failure is a panic")]

#[expect(dead_code, reason = "not all of it is used here")]
#[path = "../../epub-syntax/tests/common/mod.rs"]
mod common;

use std::path::PathBuf;

use common::{CONTAINER, PACKAGE, Parts, book, container, item, package, root};
use mainsheet_viewer::{Deadlines, Spec, check, render_png};

fn spec() -> Spec {
    Spec {
        format: "EPUB",
        program: PathBuf::from(env!("CARGO_BIN_EXE_mainsheet-epub-render")),
        runner: None,
        arena_mib: 2048,
        deadlines: Deadlines::default(),
    }
}

fn lines(bytes: &[u8]) -> Vec<String> {
    check(spec(), bytes, 96).unwrap()
}

/// A book whose chapters have these bodies.
fn of_chapters(bodies: &[&str]) -> Vec<u8> {
    let (mut items, mut order) = (String::new(), String::new());
    let mut parts: Parts = vec![(CONTAINER.into(), container(&root(PACKAGE)).into())];
    for (number, body) in bodies.iter().enumerate() {
        let name = format!("c{number}.xhtml");
        items += &item(&format!("c{number}"), &name, "");
        order = format!("{order}<itemref idref=\"c{number}\"/>");
        let chapter =
            format!("<html xmlns='http://www.w3.org/1999/xhtml'><head/><body>{body}</body></html>");
        parts.push((format!("OEBPS/{name}"), chapter.into()));
    }
    parts.insert(
        1,
        (PACKAGE.into(), package("", &items, &format!("<spine>{order}</spine>")).into()),
    );
    book(&parts)
}

#[test]
fn pages_of_all_chapters_are_numbered_through() {
    let long = "<p>Words that fill a line, and more of them.</p>".repeat(60);
    let broken = "<p>a</p><p>b</q>";
    let found = lines(&of_chapters(&["<p>a</p>", &long, broken, "<img src='gone.png'/>"]));
    assert_eq!(
        found,
        [
            "open: 6 pages",
            "page 1: ok 576x864",
            "page 2: ok 576x864",
            "page 3: ok 576x864",
            "page 4: ok 576x864",
            "page 5: ok 576x864 [text-missing]",
            "page 6: ok 576x864",
            "summary: 6 ok, 0 failed, 0 poisoned, 0 not checked, 0 respawns",
        ]
    );
    let png = render_png(spec(), &of_chapters(&["<p>a</p>", &long]), 2, 96).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
}

#[test]
fn other_files_are_named_for_what_they_are_not() {
    assert_eq!(
        lines(b"PK\x03\x04"),
        ["open: refused: the file could be read as another document too, and is not shown"]
    );
    let both = [b"PK\x03\x04 %PDF-1.7 ".as_slice(), &of_chapters(&["<p>a</p>"])].concat();
    assert_eq!(lines(&both), ["open: refused: this is not an EPUB file"]);
}
