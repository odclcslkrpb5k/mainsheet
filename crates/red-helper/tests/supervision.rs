//! Viewer integrity (docs/plan.md §5): the viewer's own helper supervision against a helper that
//! misbehaves in each way a compromised one could. Whatever the helper does, the viewer finishes,
//! within its deadlines, and says what happened; a page that ended a helper is poisoned and the
//! rest still render.

use std::time::Duration;

use mainsheet_viewer::{Deadlines, Spec, check};

#[expect(clippy::disallowed_types, reason = "a test bounds its own duration")]
type Clock = std::time::Instant;

/// The check report for a red helper in `mode`, with short deadlines.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn report(mode: &str) -> Vec<String> {
    let second = Duration::from_secs(1);
    let spec = Spec {
        program: env!("CARGO_BIN_EXE_mainsheet-red-helper").into(),
        arena_mib: 64,
        deadlines: Deadlines { ready: second, open: second, render: second, geometry: second },
    };
    let start = Clock::now();
    let lines = check(spec, format!("%PDF-red:{mode}").as_bytes(), 72).unwrap();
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
