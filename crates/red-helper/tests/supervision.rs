//! Viewer integrity (docs/plan.md §5): the viewer's own helper supervision against a helper that
//! misbehaves in each way a compromised one could. Whatever the helper does, the viewer finishes,
//! within its deadlines, and says what happened; a page that ended a helper is poisoned and the
//! rest still render.

use std::time::Duration;

use mainsheet_ipc::LayerState;
use mainsheet_viewer::{
    Deadlines, Entry, Layer, Link, Spec, check, enlarged, find, layers, links, outline, select,
};

#[expect(clippy::disallowed_types, reason = "a test bounds its own duration")]
type Clock = std::time::Instant;

fn spec() -> Spec {
    let second = Duration::from_secs(1);
    Spec {
        format: "PDF",
        runner: None,
        program: env!("CARGO_BIN_EXE_mainsheet-red-helper").into(),
        arena_mib: 64,
        deadlines: Deadlines {
            ready: second,
            open: second,
            render: second,
            geometry: second,
            slice: second,
        },
    }
}

/// The check report for a red helper in `mode`, with short deadlines.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn report(mode: &str) -> Vec<String> {
    let start = Clock::now();
    let lines = check(spec(), format!("%PDF-red:{mode}").as_bytes(), 72).unwrap();
    assert!(start.elapsed() < Duration::from_secs(15), "{mode}: took {:?}", start.elapsed());
    lines
}

fn has(lines: &[String], text: &str) -> bool {
    lines.iter().any(|l| l.contains(text))
}

#[test]
fn a_well_behaved_red_helper_renders_every_page() {
    let lines = report("good");
    assert_eq!(
        lines.last().unwrap(),
        "summary: 3 ok, 0 failed, 0 poisoned, 0 not checked, 0 respawns"
    );
}

#[test]
fn a_helper_that_is_not_confined_is_never_given_the_go_ahead() {
    let lines = report("unconfined");
    assert_eq!(
        lines,
        ["open: failed: the render helper was not confined: no seccomp filter of its own"]
    );
    let lines = report("wrong-fds");
    assert!(has(&lines, "not confined: descriptors 0b1111"), "{lines:?}");
}

#[test]
fn a_helper_that_never_says_ready_is_killed_at_the_deadline() {
    assert_eq!(report("silent"), ["open: failed: the render helper took too long"]);
    // Filling its stderr pipe blocks it; the viewer reads none of it until the helper is dead.
    assert_eq!(report("spam"), ["open: failed: the render helper took too long"]);
}

#[test]
fn garbage_and_unsolicited_frames_end_the_helper() {
    let lines = report("garbage");
    assert!(has(&lines, "open: failed: the render helper broke the protocol"), "{lines:?}");
    // Sixty-four renders nobody asked for: the first answer read is not the one asked for.
    let lines = report("flood");
    assert!(has(&lines, "page 1: poisoned: the render helper broke the protocol"), "{lines:?}");
}

#[test]
fn a_crash_poisons_its_page_and_the_rest_still_render() {
    let lines = report("crash-on-page-2");
    assert!(has(&lines, "page 1: ok 612x792"), "{lines:?}");
    assert!(
        has(&lines, "page 2: poisoned: the render helper was stopped by its sandbox"),
        "{lines:?}"
    );
    assert!(has(&lines, "page 3: ok 612x792"), "{lines:?}");
    assert!(
        has(&lines, "summary: 2 ok, 0 failed, 1 poisoned, 0 not checked, 1 respawns"),
        "{lines:?}"
    );
    let lines = report("crash-on-open");
    assert_eq!(lines, ["open: failed: the render helper was stopped by its sandbox"]);
}

#[test]
fn a_helper_that_crashes_every_time_is_not_restarted_for_ever() {
    let lines = report("crash-always");
    // Six pages: the first helper and three respawns crash on pages 1 to 4; then the viewer
    // stops starting helpers, and pages 5 and 6 are placeholders without a render.
    assert!(
        has(&lines, "page 4: poisoned: the render helper was stopped by its sandbox"),
        "{lines:?}"
    );
    assert!(has(&lines, "page 5: poisoned: the render helper failed too often"), "{lines:?}");
    assert!(
        has(&lines, "summary: 0 ok, 0 failed, 6 poisoned, 0 not checked, 3 respawns"),
        "{lines:?}"
    );
}

#[test]
fn a_hang_or_a_partial_frame_is_cut_off_at_the_deadline() {
    for mode in ["hang-on-page-2", "trickle"] {
        let lines = report(mode);
        assert!(
            has(&lines, "page 2: poisoned: the render helper took too long"),
            "{mode}: {lines:?}"
        );
        assert!(has(&lines, "page 3: ok"), "{mode}: {lines:?}");
    }
}

#[test]
fn answers_that_do_not_match_the_question_end_the_helper() {
    for mode in ["oversize", "wrong-id"] {
        let lines = report(mode);
        assert!(
            has(&lines, "page 1: poisoned: the render helper broke the protocol"),
            "{mode}: {lines:?}"
        );
    }
}

#[test]
fn a_refusal_is_reported_as_the_documents() {
    assert_eq!(report("refuse"), ["open: refused: the file is damaged beyond repair"]);
}

#[test]
fn a_size_answer_must_be_for_the_page_asked_and_not_empty() {
    for mode in
        ["geometry-wrong-page", "geometry-zero", "geometry-zero-height", "geometry-fails-wrong-id"]
    {
        let lines = report(mode);
        assert!(
            has(&lines, "page 1: poisoned: the render helper broke the protocol"),
            "{mode}: {lines:?}"
        );
    }
    // A size the helper cannot give is not a fault: the page is shown at Letter size.
    let lines = report("geometry-fails");
    assert!(has(&lines, "summary: 3 ok, 0 failed, 0 poisoned"), "{lines:?}");
    assert!(has(&lines, "page 1: ok 612x792"), "{lines:?}");
}

#[test]
fn a_render_the_helper_cannot_do_is_a_failed_page_not_a_fault() {
    let lines = report("fail-render");
    assert!(has(&lines, "page 1: failed too-large"), "{lines:?}");
    assert!(
        has(&lines, "summary: 0 ok, 3 failed, 0 poisoned, 0 not checked, 0 respawns"),
        "{lines:?}"
    );
    let lines = report("fail-wrong-id");
    assert!(has(&lines, "page 1: poisoned: the render helper broke the protocol"), "{lines:?}");
}

#[test]
fn a_helper_started_again_must_see_the_same_document() {
    // The first helper crashes on page 1; every one started after it claims five pages, not
    // three, and is turned away, until the respawns are spent.
    let lines = report("count-changes");
    let mark = std::env::temp_dir().join(format!("mainsheet-red-{}", std::process::id()));
    std::fs::remove_file(mark).unwrap();
    assert!(
        has(&lines, "page 1: poisoned: the render helper was stopped by its sandbox"),
        "{lines:?}"
    );
    assert!(
        has(&lines, "page 2: poisoned: the render helper changed its mind about the page count"),
        "{lines:?}"
    );
    assert!(has(&lines, "page 3: poisoned: the render helper failed too often"), "{lines:?}");
}

#[test]
fn a_lie_about_a_link_is_not_followed() {
    // (Its links are 100 points wide each.) A lie ends the helper and poisons the page: nothing on it is
    // a link after that, the honest one neither.
    let at = |link: u32| (f64::from(link) * 100.0 + 50.0, 5.0);
    let ask = |places: &[(f64, f64)]| links(spec(), b"%PDF-red:good", 0, places).unwrap();
    let honest = Some(Link::Address("http://a/".to_owned()));
    assert_eq!(ask(&[at(5), at(5)]), [honest.clone(), honest]);
    for (link, lie) in [
        (0, "about another page"),
        (1, "to a page that is not there"),
        (2, "an address that ends early"),
        (3, "an address longer than it said"),
    ] {
        assert_eq!(ask(&[at(link), at(5)]), [None, None], "{lie}");
    }
    // Not a lie, but nothing to open; judged here, whatever the helper thinks of it.
    assert_eq!(ask(&[at(4)]), [Some(Link::Elsewhere)]);
}

#[test]
fn a_lie_about_the_outline_is_an_error_or_harmless() {
    let ask = |mode: &str| outline(spec(), format!("%PDF-red:{mode}").as_bytes());
    let one = |depth, place| Entry { depth, title: "One".to_owned(), place };
    assert_eq!(ask("good"), Ok(vec![one(0, Some((1, 5.0)))]));
    // Deeper than there are levels, to a page that is not there.
    assert_eq!(ask("outline-far"), Ok(vec![one(32, None)]));
    for mode in ["outline-of-another", "outline-ends-early"] {
        let why = ask(mode).unwrap_err();
        assert!(why.contains("broke the protocol"), "{mode}: {why}");
    }
    // As many as are ever asked for, or none if that takes too long.
    let start = Clock::now();
    if let Ok(entries) = ask("outline-endless") {
        assert_eq!(entries.len(), 1 << 14);
    }
    assert!(start.elapsed() < Duration::from_secs(5), "took {:?}", start.elapsed());
}

#[test]
fn a_lie_about_the_layers_is_an_error_or_harmless() {
    let ask = |mode: &str| layers(spec(), format!("%PDF-red:{mode}").as_bytes(), &[]);
    // Deeper than there are levels, and a name that turns letters around.
    let state = LayerState::Layer { shown: true, locked: false };
    assert_eq!(ask("good"), Ok(vec![Layer { depth: 32, name: "One".to_owned(), state }]));
    for mode in ["layers-of-another", "layers-end-early"] {
        let why = ask(mode).unwrap_err();
        assert!(why.contains("broke the protocol"), "{mode}: {why}");
    }
    let switched = layers(spec(), b"%PDF-red:good", &[(0, false)]);
    assert!(switched.is_err_and(|why| why.contains("broke the protocol")));
    // As many as are ever asked for, or none if that takes too long.
    let start = Clock::now();
    if let Ok(layers) = ask("layers-endless") {
        assert_eq!(layers.len(), 1 << 12);
    }
    assert!(start.elapsed() < Duration::from_secs(5), "took {:?}", start.elapsed());
}

#[test]
fn a_lie_about_the_text_is_nothing_selected_and_the_rest_is_made_safe() {
    let at = |x: f64| select(spec(), b"%PDF-red:good", 0, (x, 0.0), (0.0, 0.0)).unwrap();
    for (x, lie) in [
        (50.0, "about another page"),
        (150.0, "boxes out of order"),
        (250.0, "a text that ends early"),
    ] {
        assert_eq!(at(x), None, "{lie}");
    }
    let honest = (vec![[0.0, 0.0, 1.0, 1.0]], "plain[31m\nnext".to_owned());
    assert_eq!(at(350.0), Some(honest));
    assert_eq!(find(spec(), b"%PDF-red:good", "x"), Ok(vec![2, 0, 0]));
}

/// The check report for a red runner in `mode`, whose pages go to a red helper.
fn run_report(mode: &str) -> Vec<String> {
    let start = Clock::now();
    let red = spec();
    let spec = Spec { runner: Some(red.program.clone()), ..red };
    let lines = check(spec, format!("%!red:{mode}").as_bytes(), 72).unwrap_or_default();
    assert!(start.elapsed() < Duration::from_secs(15), "{mode}: took {:?}", start.elapsed());
    lines
}

/// Whatever a runner does, what it had made before is shown, and the viewer says what happened.
#[test]
fn a_runner_that_misbehaves_costs_only_the_pages_to_come() {
    assert_eq!(
        run_report("good"),
        [
            "open: 2 pages",
            "page 1: ok 612x792",
            "page 2: ok 612x792",
            "summary: 2 ok, 0 failed, 0 poisoned, 0 not checked, 0 respawns"
        ]
    );
    for (mode, why) in [
        ("too-long", "broke the protocol: a page of no size, or larger than the paper"),
        ("past-the-paper", "broke the protocol: a page of no size, or larger than the paper"),
        ("empty-page", "broke the protocol: a page of no size, or larger than the paper"),
        ("late", "took too long"),
        ("crash", "was stopped by its sandbox"),
        ("size-again", "broke the protocol: Size"),
        ("garbage", "broke the protocol: a spare byte"),
    ] {
        let lines = run_report(mode);
        assert_eq!(lines[..2], ["open: 1 pages", "page 1: ok 612x792"], "{mode}");
        assert!(
            lines[2].starts_with("end: the program's runner ") && lines[2].contains(why),
            "{mode}: {lines:?}"
        );
    }
    let lines = run_report("no-size");
    assert!(has(&lines, "open: failed: the render helper broke the protocol: NotYet"), "{lines:?}");
    assert!(has(&run_report("two-answers"), "summary: 3 ok"));
}

/// Pages that are not as pages are made are not shown, and ones that end their helper cost no more helpers than a
/// document's would.
#[test]
fn a_made_page_is_trusted_no_further_than_a_document() {
    let lines = run_report("three-in-one");
    assert!(has(&lines, "page 1: poisoned: the page is not as pages are made"), "{lines:?}");
    let lines = run_report("crashing-pages");
    assert_eq!(
        lines.iter().filter(|l| l.contains("stopped by its sandbox")).count(),
        3,
        "{lines:?}"
    );
    assert_eq!(lines.iter().filter(|l| l.contains("failed too often")).count(), 3, "{lines:?}");
}

/// The pages of five chapters of two pages each, counted one chapter after another.
#[test]
fn a_chapter_that_cannot_be_counted_costs_one_page() {
    let lines = report("counts");
    assert_eq!(lines.first().unwrap(), "open: 10 pages");
    assert!(has(&lines, "summary: 10 ok, 0 failed, 0 poisoned, 0 not checked, 0 respawns"));
    // The third chapter goes wrong in one way or another; its one page says so, and the chapters behind it are there.
    for (mode, why, respawns) in [
        ("counts-crash", "the render helper was stopped by its sandbox", 1),
        ("counts-hang", "the render helper took too long", 1),
        ("counts-another", "the render helper broke the protocol", 1),
        ("counts-full", "there is too little memory for this chapter", 0),
    ] {
        let lines = report(mode);
        assert_eq!(lines.first().unwrap(), "open: 9 pages", "{mode}: {lines:?}");
        assert!(has(&lines, &format!("page 5: poisoned: {why}")), "{mode}: {lines:?}");
        let rest = format!("8 ok, 0 failed, 1 poisoned, 0 not checked, {respawns} respawns");
        assert!(has(&lines, &rest), "{mode}: {lines:?}");
    }
}

#[test]
fn a_new_helper_is_told_what_was_counted() {
    let lines = report("counts-crash-later");
    assert!(has(&lines, "page 2: poisoned"), "{lines:?}");
    assert!(has(&lines, "summary: 9 ok, 0 failed, 1 poisoned, 0 not checked, 1 respawns"));
}

#[test]
fn counting_is_given_up_after_too_many_faults() {
    let lines = report("counts-crash-always");
    // One for each of the four that ended a helper: the first chapter is no other than those behind it.
    assert_eq!(lines.first().unwrap(), "open: 4 pages");
    assert!(has(&lines, "end: the render helper failed too often"), "{lines:?}");
}

#[test]
fn letters_are_enlarged_only_where_there_are_any() {
    // (Chapters of two pages each; the place asked for is the beginning of a chapter.)
    assert_eq!(enlarged(spec(), b"%PDF-red:counts", 5, 7), Ok((10, 6)));
    // The viewer says so itself, and asks no helper: one would take the question for a broken one. (There are eleven steps.)
    let none = Err("the letters of this document have no such size".to_owned());
    assert_eq!(enlarged(spec(), b"%PDF-red:good", 5, 1), none);
    assert_eq!(enlarged(spec(), b"%PDF-red:counts", 11, 1), none);
}
