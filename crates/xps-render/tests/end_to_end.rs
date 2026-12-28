//! The real helper, started, locked down and asked by the real viewer code.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

#[path = "../../xps-syntax/tests/common/mod.rs"]
mod common;

use std::path::PathBuf;

use common::{MS, Parts, page};
use mainsheet_viewer::{Deadlines, Spec, check, render_png};

fn spec() -> Spec {
    Spec {
        format: "XPS",
        program: PathBuf::from(env!("CARGO_BIN_EXE_mainsheet-xps-render")),
        runner: None,
        arena_mib: 2048,
        deadlines: Deadlines::default(),
    }
}

fn lines(bytes: &[u8]) -> Vec<String> {
    check(spec(), bytes, 96).unwrap()
}

#[test]
fn pages_are_drawn_through_the_confined_helper() {
    let square = page("<Path Data='M 10,10 H 60 V 60 H 10 z' Fill='#112233'/>");
    let bad = page("<Path Data='M 10,10' Fill='red'/>");
    let mut parts = Parts::new(MS, &[&square, &bad, &square, &square]);
    // The last one is listed and not there.
    parts.others.pop();
    let found = lines(&parts.write());
    assert_eq!(
        found,
        [
            "open: 4 pages",
            "page 1: ok 100x200",
            "page 2: failed unreadable",
            "page 3: ok 100x200",
            "page 4: failed unreadable",
            "summary: 2 ok, 2 failed, 0 poisoned, 0 not checked, 0 respawns",
        ]
    );
    let png = render_png(spec(), &parts.write(), 0, 96).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
}

#[test]
fn other_files_are_named_for_what_they_are_not() {
    let mut parts = Parts::new(MS, &[&page("")]);
    assert_eq!(
        lines(b"PK\x03\x04"),
        ["open: refused: the file could be read as another document too, and is not shown"]
    );
    parts.relationships = parts.relationships.replace("fixedrepresentation", "other");
    assert_eq!(lines(&parts.write()), ["open: refused: this is not an XPS file"]);
    let mut parts = Parts::new(MS, &[&page("")]);
    parts.sequence = parts.sequence.replace("1.fdoc", "2.fdoc");
    assert_eq!(lines(&parts.write()), ["open: refused: the file is damaged beyond repair"]);
    // What says it is a PDF is no XPS document too.
    let both = [b"PK\x03\x04 %PDF-1.7 ".as_slice(), &parts.write()].concat();
    assert_eq!(lines(&both), ["open: refused: this is not an XPS file"]);
}
