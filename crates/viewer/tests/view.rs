//! Navigation and layout: pages fit the window, zoomed pages render only what shows, and no
//! page size a helper reports can make the arithmetic go wrong.

use mainsheet_viewer::{
    Action, FRAMEBUFFER_SIDE, Layout, Leap, MARGIN, Place, Trail, View, describe, opening_window,
    sanitize,
};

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
    // Zero-width and invisible format characters go too.
    assert_eq!(sanitize("a\u{200b}b\u{2028}c\u{2060}d\u{feff}e", 100), "abcde");
}

/// The fitted scale of a Letter page in an 800 × 600 window: the height decides.
fn letter_fit() -> f64 {
    (584.0_f64 / 792.0).min(784.0 / 612.0)
}

#[test]
fn a_fitted_page_is_exactly_its_size_at_the_fitted_scale() {
    let view = View::new(1, (800, 600));
    let l = view.layout(LETTER);
    assert_eq!((l.viewport.0, l.viewport.1, l.viewport.3), (0, 0, 584));
    assert_eq!(f64::from(l.viewport.2), (612.0 * letter_fit()).ceil());
    assert_eq!(f64::from(l.dpi_milli), (letter_fit() * 72_000.0).ceil());
    // A landscape page in a portrait window fits its width instead.
    let view = View::new(1, (600, 800));
    let l = view.layout((792.0, 612.0));
    assert_eq!(l.viewport.2, 584);
    // Resizing changes the fit.
    let mut view = View::new(3, (800, 600));
    view.resize((800, 1000));
    assert_eq!(view.layout(LETTER).viewport.3, 984);
    assert_eq!(view.pages(), 3);
}

#[test]
fn a_wide_page_opens_as_wide_as_the_screen_allows() {
    // A banner 2000 × 200 points on a 1920 × 1080 screen: 90% of the width decides.
    let (w, _) = opening_window((2000.0, 200.0), (1920, 1080));
    assert_eq!(f64::from(w), (1920.0_f64 * 0.9).ceil());
}

#[test]
fn a_page_beyond_the_largest_possible_is_taken_as_the_largest() {
    // PDF pages are at most 200 inches times a user unit of 75: 1,080,000 points.
    let l = View::new(1, (800, 600)).layout((1e9, 1e9));
    assert_eq!(f64::from(l.dpi_milli), (584.0 / 1_080_000.0 * 72_000.0_f64).ceil());
}

#[test]
fn each_scroll_step_moves_a_tenth_of_the_window() {
    let mut view = View::new(2, (800, 600));
    for _ in 0..4 {
        view.act(Action::ZoomIn, LETTER);
    }
    let start = view.layout(LETTER).viewport;
    view.act(Action::Down, LETTER);
    let down = view.layout(LETTER).viewport;
    assert!((i64::from(down.1) - i64::from(start.1) - 60).abs() <= 1, "{start:?} then {down:?}");
    view.act(Action::Up, LETTER);
    assert!((i64::from(view.layout(LETTER).viewport.1) - i64::from(start.1)).abs() <= 1);
    view.act(Action::Right, LETTER);
    let right = view.layout(LETTER).viewport;
    assert!((i64::from(right.0) - i64::from(start.0) - 80).abs() <= 1, "{start:?} then {right:?}");
    view.act(Action::Left, LETTER);
    assert!((i64::from(view.layout(LETTER).viewport.0) - i64::from(start.0)).abs() <= 1);
    assert_eq!(view.page(), 0, "scrolling inside a page does not turn it");
}

#[test]
fn scrolling_past_the_top_shows_the_end_of_the_page_before() {
    let mut view = View::new(2, (800, 600));
    view.act(Action::NextPage, LETTER);
    for _ in 0..4 {
        view.act(Action::ZoomIn, LETTER);
    }
    let mut steps = 0;
    while view.page() == 1 && steps < 1000 {
        view.act(Action::Up, LETTER);
        steps += 1;
    }
    assert_eq!(view.page(), 0);
    let full = (792.0 * letter_fit() * 1.25_f64.powi(4)).ceil();
    let l = view.layout(LETTER);
    assert!((f64::from(l.viewport.1) - (full - 600.0)).abs() <= 2.0, "{l:?} of {full}");
    // On the first page, going up stays there.
    for _ in 0..1000 {
        view.act(Action::Up, LETTER);
    }
    assert_eq!(view.page(), 0);
    assert_eq!(view.layout(LETTER).viewport.1, 0);
}

#[test]
fn fitted_left_and_right_turn_pages() {
    let mut view = View::new(3, (800, 600));
    view.act(Action::Right, LETTER);
    assert_eq!(view.page(), 1);
    view.act(Action::Left, LETTER);
    assert_eq!(view.page(), 0);
    view.act(Action::Left, LETTER);
    assert_eq!(view.page(), 0);
    // On the last page, going down stays.
    view.act(Action::LastPage, LETTER);
    view.act(Action::Down, LETTER);
    assert_eq!(view.page(), 2);
}

#[test]
fn zooming_a_zoomed_page_keeps_the_same_spot_in_the_middle() {
    let mut view = View::new(1, (800, 600));
    for _ in 0..3 {
        view.act(Action::ZoomIn, LETTER);
    }
    for _ in 0..5 {
        view.act(Action::Down, LETTER);
        view.act(Action::Right, LETTER);
    }
    // The point of the page under the window's middle, as a fraction of the page.
    let middle = |v: &View, zoom: i32| {
        let l = v.layout(LETTER);
        let scale = letter_fit() * 1.25_f64.powi(zoom);
        (
            (f64::from(l.viewport.0) + 400.0) / (612.0 * scale),
            (f64::from(l.viewport.1) + 300.0) / (792.0 * scale),
        )
    };
    let before = middle(&view, 3);
    view.act(Action::ZoomIn, LETTER);
    let after = middle(&view, 4);
    assert!(
        (before.0 - after.0).abs() < 0.005 && (before.1 - after.1).abs() < 0.005,
        "{before:?} then {after:?}"
    );
    view.act(Action::ZoomOut, LETTER);
    let back = middle(&view, 3);
    assert!(
        (before.0 - back.0).abs() < 0.005 && (before.1 - back.1).abs() < 0.005,
        "{before:?} then {back:?}"
    );
}

#[test]
fn a_page_just_wider_than_the_room_inside_the_margins_scrolls() {
    // 630 × 584 points in 800 × 600: fitted at 1 px a point (the height decides), one zoom step
    // makes it 788 px wide: within the window (800) but not within the room inside its margins
    // (784), so it scrolls rather than fits.
    let page = (630.0, 584.0);
    let mut view = View::new(2, (800, 600));
    view.act(Action::ZoomIn, page);
    let l = view.layout(page);
    assert_eq!((l.viewport.0, l.viewport.2, l.dest.0), (0, 800, 0), "{l:?}");
    view.act(Action::Right, page);
    assert_eq!(view.page(), 0, "in scrolling mode, does not turn the page");
    // Zooming again keeps the middle: the window's middle was over 400 / 788 of the width.
    let mut view = View::new(1, (800, 600));
    view.act(Action::ZoomIn, page);
    view.act(Action::ZoomIn, page);
    let x = view.layout(page).viewport.0;
    let full = 630.0 * 1.25_f64.powi(2);
    let want = (400.0 / 787.5 - 0.5 * 800.0 / full) * full;
    assert!((f64::from(x) - want).abs() <= 2.0, "{x} against {want}");
}

#[test]
fn a_page_note_separates_what_is_missing_from_what_was_drawn_differently() {
    assert_eq!(describe(&[]), None);
    assert_eq!(
        describe(&["image", "annotations"]).as_deref(),
        Some("not drawn yet: image, annotations")
    );
    // A substitute font is drawn: it is not "not drawn yet".
    assert_eq!(describe(&["font-substituted"]).as_deref(), Some("substitute fonts"));
    assert_eq!(
        describe(&["image", "font-substituted", "exhausted"]).as_deref(),
        Some("not drawn yet: image; substitute fonts; stopped at its work allowance")
    );
    assert_eq!(
        describe(&["damaged", "font-missing"]).as_deref(),
        Some("not drawn yet: font-missing; damaged, drawn as far as it could be read")
    );
}

#[test]
fn a_dragged_page_stays_under_the_pointer_to_the_pixel() {
    let mut view = View::new(1, (800, 600));
    for _ in 0..6 {
        view.act(Action::ZoomIn, LETTER);
    }
    let corner = |v: &View| (v.layout(LETTER).viewport.0, v.layout(LETTER).viewport.1);
    let start = corner(&view);
    let hold = view.hold(LETTER);
    // There by many steps, whole pixels each: up and to the left shows more of the right and bottom.
    for step in 0..=100 {
        view.drag(hold, (-step, -2 * step), LETTER);
        let step = u32::try_from(step).unwrap();
        assert_eq!(corner(&view), (start.0 + step, start.1 + 2 * step), "after {step}");
    }
    view.drag(hold, (0, 0), LETTER);
    assert_eq!(corner(&view), start, "and back");
}

#[test]
fn a_drag_ends_at_the_pages_edges_and_never_turns_it() {
    let mut view = View::new(3, (800, 600));
    view.act(Action::NextPage, LETTER);
    for _ in 0..6 {
        view.act(Action::ZoomIn, LETTER);
    }
    let hold = view.hold(LETTER);
    view.drag(hold, (i32::MAX, i32::MAX), LETTER);
    assert_eq!((view.layout(LETTER).viewport.0, view.layout(LETTER).viewport.1), (0, 0));
    view.drag(hold, (i32::MIN, i32::MIN), LETTER);
    let end = view.layout(LETTER).viewport;
    let scale = letter_fit() * 1.25_f64.powi(6);
    assert_eq!(f64::from(end.0 + end.2), (612.0 * scale).ceil());
    assert_eq!(f64::from(end.1 + end.3), (792.0 * scale).ceil());
    assert_eq!(view.page(), 1);
}

#[test]
fn a_side_that_fits_is_not_dragged() {
    let mut view = View::new(1, (800, 600));
    assert!(!view.can_pan(LETTER));
    let before = view.layout(LETTER);
    view.drag(view.hold(LETTER), (50, 50), LETTER);
    assert_eq!(view.layout(LETTER), before);
    // One step in, only the height is too much for the window.
    view.act(Action::ZoomIn, LETTER);
    assert!(view.can_pan(LETTER));
    let before = view.layout(LETTER);
    view.drag(view.hold(LETTER), (-50, -50), LETTER);
    let after = view.layout(LETTER);
    assert_eq!((after.viewport.0, after.dest), (before.viewport.0, before.dest));
    assert_eq!(after.viewport.1, before.viewport.1 + 50);
}

#[test]
fn the_zoom_is_in_percent_of_the_printed_size() {
    // A Letter page at 96 pixels an inch is 1056 high; so much window, and the margins, is 100%.
    let mut view = View::new(1, (2000, 1056 + 2 * MARGIN));
    assert_eq!(view.percent(LETTER), 100);
    view.act(Action::ZoomIn, LETTER);
    assert_eq!(view.percent(LETTER), 125);
    view.act(Action::ZoomOut, LETTER);
    view.act(Action::ZoomOut, LETTER);
    assert_eq!(view.percent(LETTER), 80);
    // The largest page there is, in the smallest window: not nothing.
    assert_eq!(View::new(1, (1, 1)).percent((1e9, 1e9)), 1);
}

#[test]
fn a_place_in_the_window_is_a_place_on_the_page() {
    // Fitted: 984 px high, 8 px from the top, in the middle across.
    let mut view = View::new(2, (800, 1000));
    let Layout { viewport, dest, .. } = view.layout(LETTER);
    let scale = 984.0 / 792.0;
    let (left, top) = dest;
    let (x, y) = view.point((left + 100, top + 200), LETTER).unwrap();
    assert!((x - 100.5 / scale).abs() < 1e-9 && (y - 200.5 / scale).abs() < 1e-9, "{x}, {y}");
    let right = left + i32::try_from(viewport.2).unwrap();
    for beside in [(left - 1, 500), (right, 500), (400, top - 1), (400, 992), (-5, -5)] {
        assert_eq!(view.point(beside, LETTER), None, "{beside:?}");
    }
    assert!(
        view.point((left, top), LETTER).is_some() && view.point((right - 1, 991), LETTER).is_some()
    );
    // Zoomed and scrolled: counted from the viewport's corner.
    for _ in 0..4 {
        view.act(Action::ZoomIn, LETTER);
    }
    let corner = view.layout(LETTER).viewport;
    let (x, y) = view.point((0, 0), LETTER).unwrap();
    let scale = scale * 1.25_f64.powi(4);
    assert!((x - (f64::from(corner.0) + 0.5) / scale).abs() < 1e-9, "{x}");
    assert!((y - (f64::from(corner.1) + 0.5) / scale).abs() < 1e-9, "{y}");
}

#[test]
fn a_jump_puts_the_place_at_the_top_or_as_near_as_it_can_be() {
    let mut view = View::new(3, (800, 600));
    view.jump(2, 300.0, LETTER);
    assert_eq!((view.page(), view.layout(LETTER).viewport.1), (2, 0), "all of a fitted page shows");
    for _ in 0..4 {
        view.act(Action::ZoomIn, LETTER);
    }
    let scale = letter_fit() * 1.25_f64.powi(4);
    view.jump(1, 300.0, LETTER);
    let top = view.layout(LETTER).viewport.1;
    assert_eq!(view.page(), 1);
    assert!((f64::from(top) - 300.0 * scale).abs() <= 1.0, "{top}");
    view.jump(0, 791.0, LETTER);
    let l = view.layout(LETTER);
    assert!((f64::from(l.viewport.1 + 600) - (792.0 * scale).ceil()).abs() <= 1.0, "{l:?}");
    // Down from there turns the page, as at any page's end.
    view.act(Action::Down, LETTER);
    assert_eq!(view.page(), 1);
    // No page, no number.
    let before = view.clone();
    view.jump(3, 0.0, LETTER);
    assert_eq!(view, before);
    view.jump(1, f64::NAN, LETTER);
    assert_eq!(view.layout(LETTER).viewport.1, 0);
}

#[test]
fn a_part_of_the_page_is_where_it_shows() {
    // Fitted at 100%: a Letter page with 8 px around it, 4/3 px a point.
    let mut view = View::new(2, (816 + 2 * MARGIN, 1056 + 2 * MARGIN));
    let part = [72.0, 72.0, 144.0, 90.0];
    assert_eq!(view.area(part, LETTER), Some((8 + 96, 8 + 96, 96, 24)));
    // Rounded outwards, cut at the page's edges, and nothing past them.
    assert_eq!(view.area([0.5, 0.5, 1.0, 1.0], LETTER), Some((8, 8, 2, 2)));
    assert_eq!(view.area([600.0, 780.0, 700.0, 800.0], LETTER), Some((808, 1048, 16, 16)));
    for nothing in [[700.0, 0.0, 800.0, 10.0], [10.0, 10.0, 10.0, 20.0], [f64::NAN; 4]] {
        assert_eq!(view.area(nothing, LETTER), None, "{nothing:?}");
    }
    // Zoomed: counted from the viewport's corner, and cut to it.
    for _ in 0..4 {
        view.act(Action::ZoomIn, LETTER);
    }
    let whole = view.area([0.0, 0.0, 612.0, 792.0], LETTER);
    assert_eq!(whole, Some((0, 0, 816 + 2 * MARGIN, 1056 + 2 * MARGIN)));
}

#[test]
fn a_place_beside_the_page_is_its_nearest_edge() {
    let view = View::new(1, (816 + 2 * MARGIN, 1056 + 2 * MARGIN));
    let near = |at, want: (f64, f64)| {
        let got = view.nearest(at, LETTER);
        assert!((got.0 - want.0).abs() < 0.01 && (got.1 - want.1).abs() < 0.01, "{at:?}: {got:?}");
    };
    near((-50, 5000), (0.0, 792.0));
    near((5000, -5), (612.0, 0.0));
    near((8 + 96, 8 + 96), (72.375, 72.375));
}

#[test]
fn what_was_found_is_brought_into_sight_and_not_moved_if_it_is() {
    let mut view = View::new(3, (800, 600));
    let place = [300.0, 400.0, 340.0, 412.0];
    view.reveal(1, place, LETTER);
    assert_eq!((view.page(), view.layout(LETTER).viewport.1), (1, 0), "a fitted page shows all");
    for _ in 0..6 {
        view.act(Action::ZoomIn, LETTER);
    }
    view.reveal(2, place, LETTER);
    let scale = letter_fit() * 1.25_f64.powi(6);
    let l = view.layout(LETTER);
    // In the middle: 320 and 406 points.
    assert!((f64::from(l.viewport.0) + 400.0 - 320.0 * scale).abs() <= 1.0, "{l:?}");
    assert!((f64::from(l.viewport.1) + 300.0 - 406.0 * scale).abs() <= 1.0, "{l:?}");
    let before = view.clone();
    view.reveal(2, [310.0, 420.0, 350.0, 432.0], LETTER);
    assert_eq!(view, before, "in sight already");
    view.reveal(2, [0.0, 0.0, 10.0, 10.0], LETTER);
    assert_eq!((view.layout(LETTER).viewport.0, view.layout(LETTER).viewport.1), (0, 0));
    let before = view.clone();
    view.reveal(3, place, LETTER);
    assert_eq!(view, before, "no such page");
}

#[test]
fn a_selection_past_the_edge_pulls_the_page_and_faster_further_out() {
    let mut view = View::new(1, (800, 600));
    for _ in 0..8 {
        view.act(Action::ZoomIn, LETTER);
    }
    let start = |view: &View| {
        let (x, y, _, _) = view.layout(LETTER).viewport;
        (i64::from(x), i64::from(y))
    };
    let (x, y) = start(&view);
    let by = |at: (i32, i32)| view.pulled(at, LETTER).map(|v| (start(&v).0 - x, start(&v).1 - y));
    // Within the window, up to a pixel from its edges, nothing moves.
    assert_eq!((by((1, 1)), by((798, 598)), by((400, 300))), (None, None, None));
    // At the edge itself it does: a pointer cannot leave a window that fills the screen.
    assert_eq!((by((0, 300)), by((400, 0))), (Some((-8, 0)), Some((0, -8))));
    assert_eq!((by((799, 300)), by((400, 599))), (Some((8, 0)), Some((0, 8))));
    // Four pixels further, one more; both ways at once; and 60 at most.
    assert_eq!((by((-4, 300)), by((400, 607))), (Some((-9, 0)), Some((0, 10))));
    assert_eq!(by((i32::MIN, i32::MAX)), Some((-60, 60)));
    // To the page's end and no further, and never to another page.
    let mut steps = 0;
    while let Some(next) = view.pulled((400, 5000), LETTER) {
        view = next;
        steps += 1;
        assert!(steps < 1000, "it never ends");
    }
    let (_, y, _, height) = view.layout(LETTER).viewport;
    view.act(Action::Up, LETTER);
    view.act(Action::Down, LETTER);
    let (_, end, _, _) = view.layout(LETTER).viewport;
    assert!(height == 600 && y.abs_diff(end) <= 1, "{y} is not the end, {end}");
    // A page that fits has nothing to bring in.
    assert_eq!(View::new(3, (800, 1000)).pulled((-50, 2000), LETTER), None);
}

/// The place at the top of each page.
fn tops(pages: u32) -> Vec<Place> {
    let mut view = View::new(pages, (800, 1000));
    let place = |page| {
        view.jump(page, 0.0, LETTER);
        view.place()
    };
    (0..pages).map(place).collect()
}

#[test]
fn a_leap_is_gone_back_from_and_made_again() {
    let [a, b, c, d] = *tops(4).as_slice() else { panic!("four pages") };
    let mut trail = Trail::default();
    assert_eq!((trail.back(a), trail.forward(a)), (None, None));
    trail.leapt(a, b, Leap::Single);
    trail.leapt(b, b, Leap::Single); // to where it was: none
    // Pages were turned since: back from where that led to, to where the leap was made.
    trail.leapt(c, d, Leap::Single);
    assert_eq!((trail.back(d), trail.back(c), trail.back(a)), (Some(c), Some(a), None));
    assert_eq!((trail.forward(a), trail.forward(c), trail.forward(d)), (Some(c), Some(d), None));
    // A new leap from the middle leaves nothing ahead.
    assert_eq!(trail.back(d), Some(c));
    trail.leapt(c, a, Leap::Single);
    assert_eq!((trail.forward(a), trail.back(a)), (None, Some(c)));
}

#[test]
fn an_outline_gone_through_is_one_leap() {
    let [a, b, c, d] = *tops(4).as_slice() else { panic!("four pages") };
    let mut trail = Trail::default();
    trail.leapt(a, b, Leap::OneOfARow);
    trail.leapt(b, c, Leap::OneOfARow);
    trail.leapt(c, d, Leap::OneOfARow);
    assert_eq!((trail.back(d), trail.back(a)), (Some(a), None));
    // A page turned between two of them, or another leap, ends the row.
    let mut trail = Trail::default();
    trail.leapt(a, b, Leap::OneOfARow);
    trail.leapt(c, d, Leap::OneOfARow);
    trail.leapt(d, a, Leap::Single);
    trail.leapt(a, b, Leap::OneOfARow);
    let back = [trail.back(b), trail.back(a), trail.back(d), trail.back(c), trail.back(a)];
    assert_eq!(back, [Some(a), Some(d), Some(c), Some(a), None]);
}

#[test]
fn only_so_many_leaps_are_kept() {
    let places = tops(150);
    let mut trail = Trail::default();
    for pair in places.windows(2) {
        trail.leapt(pair[0], pair[1], Leap::Single);
    }
    let mut now = places[149];
    let mut back = 0;
    while let Some(place) = trail.back(now) {
        now = place;
        back += 1;
    }
    assert_eq!((back, now), (100, places[49]));
}

#[test]
fn a_place_is_returned_to_as_it_was() {
    let mut view = View::new(3, (800, 600));
    for _ in 0..6 {
        view.act(Action::ZoomIn, LETTER);
    }
    view.act(Action::Down, LETTER);
    let (place, before) = (view.place(), view.clone());
    view.act(Action::LastPage, LETTER);
    assert_ne!(view, before);
    view.return_to(place);
    assert_eq!(view, before);
}
