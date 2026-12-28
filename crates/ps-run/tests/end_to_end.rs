//! A PostScript file through all three programs: the viewer's own supervision, the confined runner, and the confined
//! render helper on every page the runner makes.

use std::path::PathBuf;
use std::time::Duration;

use mainsheet_viewer::{Deadlines, Spec, check, find, render_png, select};

/// The PDF render helper lies beside the runner once both are built, which the whole workspace's tests see to.
fn spec() -> Spec {
    let runner = PathBuf::from(env!("CARGO_BIN_EXE_mainsheet-ps-run"));
    Spec {
        format: "PostScript",
        program: runner.with_file_name("mainsheet-pdf-render"),
        runner: Some(runner),
        arena_mib: 256,
        // A debug build on a busy machine takes a good deal longer than a release does.
        deadlines: Deadlines {
            render: Duration::from_secs(60),
            slice: Duration::from_secs(60),
            ..Deadlines::default()
        },
    }
}

#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn report(program: &str) -> Vec<String> {
    check(spec(), program.as_bytes(), 72).unwrap()
}

#[test]
fn every_page_is_run_and_drawn() {
    let lines = report(
        "%!PS-Adobe-3.0\n<< /PageSize [200 100] >> setpagedevice 0 0 50 50 rectfill showpage\n\
         << /PageSize [100 300] >> setpagedevice 1 0 0 setrgbcolor 10 10 moveto 90 90 lineto stroke showpage",
    );
    assert_eq!(
        lines,
        [
            "open: 2 pages",
            "page 1: ok 200x100",
            "page 2: ok 100x300",
            "summary: 2 ok, 0 failed, 0 poisoned, 0 not checked, 0 respawns"
        ]
    );
}

#[test]
fn what_went_wrong_is_said() {
    assert_eq!(
        report("%!\n0 0 9 9 rectfill nosuch"),
        [
            "open: 1 pages",
            "page 1: ok 612x792",
            "end: the program stopped at an error: undefined",
            "summary: 1 ok, 0 failed, 0 poisoned, 0 not checked, 0 respawns"
        ]
    );
    let nothing = |why| [format!("open: failed: there is no page to show: {why}")];
    assert_eq!(report("%!\n1 2 add pop"), nothing("the program draws none"));
    assert_eq!(report("%!\n1 0 div"), nothing("the program stopped at an error: undefinedresult"));
    assert_eq!(report("%PDF-1.4"), nothing("this is not a PostScript file"));
    // A page that never ends is ended, and shown.
    let endless = report("%!\n0 0 9 9 rectfill {} loop");
    assert_eq!(endless[2], "end: the program was stopped: a page took too much work");
}

/// Pages without end: no more are made than are looked at.
#[test]
fn pages_without_end_are_not_all_made() {
    let lines = report("%!\n<< /PageSize [9 9] >> setpagedevice {showpage} loop");
    assert_eq!(lines[0], "open: 201 pages");
    assert_eq!(
        lines.last().unwrap(),
        "summary: 200 ok, 0 failed, 0 poisoned, 1 not checked, 0 respawns"
    );
}

#[test]
fn one_page_becomes_an_image() {
    let program = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: -10 -10 10 10\n0 0 5 5 rectfill";
    let image = render_png(spec(), program, 0, 72).unwrap();
    // Width and height stand behind the PNG's mark and the name of its first part.
    assert_eq!(image[16..24], [0, 0, 0, 20, 0, 0, 0, 20]);
    let none = render_png(spec(), program, 1, 72).unwrap_err();
    assert_eq!(none, "there is no page 2: the document has 1");
}

/// A page without text says nothing, wherever it is asked.
#[test]
fn a_page_is_asked_like_any_other() {
    let program = b"%!\n0 0 99 99 rectfill showpage 0 0 9 9 rectfill showpage";
    assert_eq!(find(spec(), program, "x"), Ok(vec![0, 0]));
    assert_eq!(
        select(spec(), program, 1, (0.0, 0.0), (100.0, 100.0)),
        Ok(Some((vec![], String::new())))
    );
}

/// Programs that want all the memory there is. The runner's heap is of a fixed size, and it dies when that does not
/// suffice; so each of these has to come to a limit of the language first, and the page drawn before it is shown.
#[test]
fn what_wants_all_the_memory_meets_a_limit() {
    for (program, limit) in [
        ("/a [] def {/a [a 60000 array] def} loop", "VMerror"),
        ("{16000000 string pop} loop", "VMerror"),
        ("{(a) /FlateDecode filter pop} loop", "VMerror"),
        ("0 0 moveto {1 1 rlineto} loop", "limitcheck"),
        ("0 0 moveto 90000 {1 1 rlineto} repeat {gsave 1 1 rlineto} loop", "limitcheck"),
        ("{0 0 moveto 9999 {7 11 rlineto} repeat gsave clip} loop", "limitcheck"),
        ("[0.1] 0 setdash 0 0 moveto 99999 99999 lineto strokepath", "limitcheck"),
        ("0 0 moveto 99999 {9 99999 99 0 0 0 rcurveto} repeat flattenpath", "limitcheck"),
        (
            "1 setlinecap 99 setlinewidth 0 0 moveto 200000 {9 99 rlineto} repeat strokepath",
            "limitcheck",
        ),
    ] {
        let lines = report(&format!("%!\n0 0 9 9 rectfill {program}"));
        let end = format!("end: the program stopped at an error: {limit}");
        assert_eq!(lines[1..3], ["page 1: ok 612x792".to_owned(), end], "{program}");
    }
}
