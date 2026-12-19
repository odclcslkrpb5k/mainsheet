//! Navigation and layout: pages fit the window, zoomed pages render only what shows, and no
//! page size a helper reports can make the arithmetic go wrong.

use mainsheet_viewer::{Action, FRAMEBUFFER_SIDE, Layout, MARGIN, View, opening_window, sanitize};

const LETTER: (f64, f64) = (612.0, 792.0);

#[test]
fn a_page_opens_at_its_printed_size_when_the_screen_has_room() {
    // 96 px per inch: 8.5 × 11 inches is 816 × 1056, plus the margins.
    assert_eq!(opening_window(LETTER, (3840, 2160)), (816 + 2 * MARGIN, 1056 + 2 * MARGIN));
    // On a smaller screen it shrinks to 90% of the height.
    let (w, h) = opening_window(LETTER, (1920, 1080));
    assert_eq!(h, 972);
    assert!(
        (f64::from(w - 2 * MARGIN) / f64::from(h - 2 * MARGIN) - 612.0 / 792.0).abs() < 0.01,
        "{w}x{h}"
    );
}

#[test]
fn a_fitted_page_is_centred_and_whole() {
    let view = View::new(3, (800, 1000));
    let Layout { dpi_milli, viewport, dest } = view.layout(LETTER);
    // Fits the height: (1000 − 16) / 792 px per point.
    let scale = 984.0 / 792.0;
    assert_eq!(f64::from(dpi_milli), (scale * 72_000.0_f64).ceil());
    assert_eq!((viewport.0, viewport.1), (0, 0));
    assert_eq!(viewport.3, 984);
    assert_eq!(dest.1, 8);
    assert_eq!(dest.0, i32::try_from((800 - viewport.2) / 2).unwrap());
}

#[test]
fn pages_turn_within_the_document() {
    let mut view = View::new(3, (800, 1000));
    view.act(Action::PreviousPage, LETTER);
    assert_eq!(view.page(), 0);
    for _ in 0..5 {
        view.act(Action::NextPage, LETTER);
    }
    assert_eq!(view.page(), 2);
    view.act(Action::FirstPage, LETTER);
    assert_eq!(view.page(), 0);
    view.act(Action::LastPage, LETTER);
    assert_eq!(view.page(), 2);
    // Fitted, the arrows turn pages too.
    view.act(Action::Up, LETTER);
    assert_eq!(view.page(), 1);
}

#[test]
fn a_zoomed_page_renders_only_the_window_and_scrolls_to_its_end() {
    let mut view = View::new(2, (800, 600));
    for _ in 0..6 {
        view.act(Action::ZoomIn, LETTER);
    }
    let first = view.layout(LETTER);
    assert_eq!(
        (first.viewport.2, first.viewport.3),
        (800, 600),
        "the window's size, not the page's"
    );
    assert_eq!(first.dest, (0, 0));
    for _ in 0..1000 {
        view.act(Action::Right, LETTER);
    }
    let right = view.layout(LETTER);
    assert!(right.viewport.0 > first.viewport.0, "scrolled right");
    // Scrolling down to the end, then once more, turns the page.
    let mut steps = 0;
    while view.page() == 0 && steps < 1000 {
        view.act(Action::Down, LETTER);
        steps += 1;
    }
    assert_eq!(view.page(), 1);
    let top = view.layout(LETTER);
    assert_eq!(top.viewport.1, 0, "the next page starts at its top");
    view.act(Action::ZoomFit, LETTER);
    let fitted = view.layout(LETTER);
    assert_eq!((fitted.viewport.0, fitted.viewport.1), (0, 0));
}

#[test]
fn the_viewport_never_exceeds_the_framebuffer() {
    let mut view = View::new(1, (20_000, 20_000));
    for _ in 0..30 {
        view.act(Action::ZoomIn, LETTER);
    }
    let l = view.layout(LETTER);
    assert!(l.viewport.2 <= FRAMEBUFFER_SIDE && l.viewport.3 <= FRAMEBUFFER_SIDE, "{l:?}");
}

#[test]
fn any_page_size_a_helper_reports_gives_a_sane_layout() {
    let view = View::new(1, (800, 600));
    for size in [
        (0.0, 0.0),
        (-5.0, 10.0),
        (f64::NAN, 100.0),
        (f64::INFINITY, f64::INFINITY),
        (1e300, 1e-300),
        (4_294_967.295, 4_294_967.295),
    ] {
        let mut v = view.clone();
        let l = v.layout(size);
        assert!(l.dpi_milli >= 1 && l.viewport.2 >= 1 && l.viewport.3 >= 1, "{size:?}: {l:?}");
        assert!(
            l.viewport.2 <= FRAMEBUFFER_SIDE && l.viewport.3 <= FRAMEBUFFER_SIDE,
            "{size:?}: {l:?}"
        );
        for action in [Action::ZoomIn, Action::Down, Action::Right, Action::ZoomOut, Action::Up] {
            v.act(action, size);
            let after = v.layout(size);
            assert!(after.viewport.2 >= 1, "{size:?} after {action:?}");
        }
    }
}

#[test]
fn shown_text_loses_controls_and_direction_overrides() {
    let name = "invoice\u{202e}fdp.exe\u{1b}[31m\nnext";
    assert_eq!(sanitize(name, 100), "invoicefdp.exe[31mnext");
    assert_eq!(sanitize("abcdef", 3), "abc");
}
