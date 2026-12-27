//! The raster core's behaviour: exact coverage, fill rules, strokes, dashes, clips, the budget,
//! and numbers no document should hold.

use mainsheet_raster::{
    Budget, Cap, Clip, Dash, Exhausted, FillRule, Ink, Join, Paint, Path, Pixmap, Point, Rgb,
    Segment, StrokeStyle, Transform, fill, stroke,
};

// A budget no test here can spend: these tests are about pixels, not the budget.
const BIG: u64 = 1 << 40;

#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn blank(w: u32, h: u32) -> Pixmap {
    Pixmap::new(w, h, Rgb::WHITE).unwrap()
}

fn black(clip: &Clip) -> Paint<'_> {
    Paint { colour: Rgb::BLACK, ink: Ink::PLAIN, clip }
}

/// 255 minus the red channel: how much black a pixel got.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn ink(p: &Pixmap, x: u32, y: u32) -> u8 {
    255 - p.pixel(x, y).unwrap().0[0]
}

fn total_ink(p: &Pixmap) -> u64 {
    p.data().chunks(3).filter_map(|px| px.first()).map(|r| u64::from(255 - r)).sum()
}

/// The painted area in pixels, counting partial coverage.
fn area(p: &Pixmap) -> f64 {
    f64::from(u32::try_from(total_ink(p)).unwrap_or(u32::MAX)) / 255.0
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Path {
    let mut path = Path::new();
    path.rect(x, y, w, h);
    path
}

#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn fill_path(p: &mut Pixmap, path: &Path, rule: FillRule) {
    fill(p, path, &Transform::IDENTITY, rule, &black(&Clip::none()), &mut Budget::new(BIG))
        .unwrap();
}

#[test]
fn a_pixel_aligned_rectangle_covers_exactly_its_pixels() {
    let mut p = blank(10, 10);
    fill_path(&mut p, &rect(2.0, 3.0, 4.0, 5.0), FillRule::NonZero);
    for y in 0..10 {
        for x in 0..10 {
            let inside = (2..6).contains(&x) && (3..8).contains(&y);
            assert_eq!(ink(&p, x, y), if inside { 255 } else { 0 }, "pixel {x},{y}");
        }
    }
}

#[test]
fn a_half_pixel_edge_gives_half_coverage() {
    let mut p = blank(10, 10);
    fill_path(&mut p, &rect(2.5, 2.0, 3.0, 1.0), FillRule::NonZero);
    assert_eq!(ink(&p, 2, 2), 128);
    assert_eq!(ink(&p, 3, 2), 255);
    assert_eq!(ink(&p, 5, 2), 128);
    assert_eq!(ink(&p, 6, 2), 0);
}

#[test]
fn coverage_is_area_for_a_diagonal() {
    // The triangle (0,0) (8,0) (0,8): area 32, every pixel's coverage its exact share.
    let mut path = Path::new();
    path.move_to(Point::new(0.0, 0.0));
    path.line_to(Point::new(8.0, 0.0));
    path.line_to(Point::new(0.0, 8.0));
    path.close();
    let mut p = blank(8, 8);
    fill_path(&mut p, &path, FillRule::NonZero);
    let area = area(&p);
    assert!((area - 32.0).abs() < 0.1, "area {area}");
    // Diagonal pixels are half covered.
    assert_eq!(ink(&p, 3, 4), 128);
}

#[test]
fn direction_does_not_matter_and_fill_rules_differ_on_overlaps() {
    // Two overlapping squares drawn the same way: non-zero fills the overlap, even-odd does not.
    let mut path = rect(0.0, 0.0, 6.0, 6.0);
    path.rect(3.0, 3.0, 6.0, 6.0);
    let mut nz = blank(10, 10);
    fill_path(&mut nz, &path, FillRule::NonZero);
    let mut eo = blank(10, 10);
    fill_path(&mut eo, &path, FillRule::EvenOdd);
    assert_eq!(ink(&nz, 4, 4), 255);
    assert_eq!(ink(&eo, 4, 4), 0);
    assert_eq!(ink(&eo, 1, 1), 255);
    // A square drawn backwards inside another cancels it under non-zero.
    let mut path = rect(0.0, 0.0, 8.0, 8.0);
    path.rect(6.0, 2.0, -4.0, 4.0);
    let mut hole = blank(10, 10);
    fill_path(&mut hole, &path, FillRule::NonZero);
    assert_eq!(ink(&hole, 4, 4), 0);
    assert_eq!(ink(&hole, 1, 1), 255);
}

#[test]
fn a_circle_has_the_area_of_a_circle() {
    // 4/3 · (√2 − 1): the Bézier control distance that best approximates a quarter circle.
    let k = 0.552_284_749_8 * 10.0;
    let (cx, cy, r) = (16.0, 16.0, 10.0);
    let mut path = Path::new();
    path.move_to(Point::new(cx + r, cy));
    path.curve_to(Point::new(cx + r, cy + k), Point::new(cx + k, cy + r), Point::new(cx, cy + r));
    path.curve_to(Point::new(cx - k, cy + r), Point::new(cx - r, cy + k), Point::new(cx - r, cy));
    path.curve_to(Point::new(cx - r, cy - k), Point::new(cx - k, cy - r), Point::new(cx, cy - r));
    path.curve_to(Point::new(cx + k, cy - r), Point::new(cx + r, cy - k), Point::new(cx + r, cy));
    path.close();
    let mut p = blank(32, 32);
    fill_path(&mut p, &path, FillRule::NonZero);
    let area = area(&p);
    // Within 1%: the polygon lies within the flattening tolerance of the curve.
    assert!((area - std::f64::consts::PI * r * r).abs() < 3.0, "area {area}");
}

#[test]
fn geometry_off_the_left_still_winds_what_is_to_its_right() {
    // A rectangle from far left to the middle: everything left of x = 5 is inside.
    let mut p = blank(10, 4);
    fill_path(&mut p, &rect(-1e9, 0.0, 1e9 + 5.0, 4.0), FillRule::NonZero);
    assert_eq!(ink(&p, 0, 1), 255);
    assert_eq!(ink(&p, 4, 1), 255);
    assert_eq!(ink(&p, 5, 1), 0);
}

#[test]
fn transforms_apply_to_fills() {
    // A unit square scaled by 4 and moved by (2, 2), with y flipped as on a page.
    let ctm = Transform::new(4.0, 0.0, 0.0, -4.0, 2.0, 10.0);
    let mut p = blank(10, 10);
    fill(
        &mut p,
        &rect(0.0, 0.0, 1.0, 1.0),
        &ctm,
        FillRule::NonZero,
        &black(&Clip::none()),
        &mut Budget::new(BIG),
    )
    .unwrap();
    assert_eq!(ink(&p, 2, 6), 255);
    assert_eq!(ink(&p, 5, 9), 255);
    assert_eq!(ink(&p, 6, 6), 0);
    assert_eq!(ink(&p, 2, 5), 0);
}

#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn stroked(path: &Path, style: &StrokeStyle, w: u32, h: u32) -> Pixmap {
    let mut p = blank(w, h);
    stroke(&mut p, path, &Transform::IDENTITY, style, &black(&Clip::none()), &mut Budget::new(BIG))
        .unwrap();
    p
}

fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(x0, y0));
    path.line_to(Point::new(x1, y1));
    path
}

#[test]
fn a_stroke_is_as_wide_as_its_line_width() {
    let style = StrokeStyle { width: 4.0, ..StrokeStyle::default() };
    let p = stroked(&line(2.0, 10.0, 18.0, 10.0), &style, 20, 20);
    // Butt caps: x 2..18, y 8..12.
    assert_eq!(ink(&p, 2, 8), 255);
    assert_eq!(ink(&p, 17, 11), 255);
    assert_eq!(ink(&p, 1, 10), 0);
    assert_eq!(ink(&p, 18, 10), 0);
    assert_eq!(ink(&p, 10, 7), 0);
    assert_eq!(ink(&p, 10, 12), 0);
    assert_eq!(total_ink(&p), 16 * 4 * 255);
}

#[test]
fn caps_extend_as_specified() {
    let square = StrokeStyle { width: 4.0, cap: Cap::Square, ..StrokeStyle::default() };
    let p = stroked(&line(4.0, 10.0, 16.0, 10.0), &square, 20, 20);
    assert_eq!(total_ink(&p), 16 * 4 * 255);
    assert_eq!(ink(&p, 2, 10), 255);
    assert_eq!(ink(&p, 17, 10), 255);
    let round = StrokeStyle { width: 4.0, cap: Cap::Round, ..StrokeStyle::default() };
    let p = stroked(&line(4.0, 10.0, 16.0, 10.0), &round, 20, 20);
    let area = area(&p);
    let want = 12.0 * 4.0 + std::f64::consts::PI * 4.0;
    assert!((area - want).abs() < 0.5, "area {area}, want {want}");
}

#[test]
fn a_zero_length_subpath_with_round_caps_is_a_dot() {
    let style = StrokeStyle { width: 6.0, cap: Cap::Round, ..StrokeStyle::default() };
    let p = stroked(&line(10.0, 10.0, 10.0, 10.0), &style, 20, 20);
    let area = area(&p);
    assert!((area - std::f64::consts::PI * 9.0).abs() < 0.5, "area {area}");
    let butt = StrokeStyle { width: 6.0, ..StrokeStyle::default() };
    assert_eq!(total_ink(&stroked(&line(10.0, 10.0, 10.0, 10.0), &butt, 20, 20)), 0);
}

fn corner() -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(4.0, 30.0));
    path.line_to(Point::new(20.0, 10.0));
    path.line_to(Point::new(36.0, 30.0));
    path
}

#[test]
fn joins_differ_at_a_corner() {
    let ink_for = |join, limit| {
        let style = StrokeStyle { width: 6.0, join, miter_limit: limit, ..StrokeStyle::default() };
        total_ink(&stroked(&corner(), &style, 40, 40))
    };
    let (miter, round, bevel) =
        (ink_for(Join::Miter, 10.0), ink_for(Join::Round, 10.0), ink_for(Join::Bevel, 10.0));
    assert!(miter > round && round > bevel, "miter {miter}, round {round}, bevel {bevel}");
    // Below the miter ratio of this corner, a miter join is a bevel.
    assert_eq!(ink_for(Join::Miter, 1.0), bevel);
}

#[test]
fn a_dash_pattern_alternates_on_and_off() {
    let style = StrokeStyle {
        width: 2.0,
        dash: Some(Dash { array: vec![4.0, 2.0], phase: 0.0 }),
        ..StrokeStyle::default()
    };
    let p = stroked(&line(0.0, 5.0, 24.0, 5.0), &style, 24, 10);
    let row: Vec<bool> = (0..24).map(|x| ink(&p, x, 4) > 128).collect();
    let want: Vec<bool> = (0..24).map(|x| x % 6 < 4).collect();
    assert_eq!(row, want);
    // The phase shifts the pattern.
    let phased = StrokeStyle { dash: Some(Dash { array: vec![4.0, 2.0], phase: 1.0 }), ..style };
    let p = stroked(&line(0.0, 5.0, 24.0, 5.0), &phased, 24, 10);
    let row: Vec<bool> = (0..24).map(|x| ink(&p, x, 4) > 128).collect();
    let want: Vec<bool> = (0..24).map(|x| (x + 1) % 6 < 4).collect();
    assert_eq!(row, want);
}

#[test]
fn zero_length_dashes_with_round_caps_are_dots() {
    let style = StrokeStyle {
        width: 2.0,
        cap: Cap::Round,
        dash: Some(Dash { array: vec![0.0, 6.0], phase: 0.0 }),
        ..StrokeStyle::default()
    };
    let p = stroked(&line(3.0, 5.0, 27.0, 5.0), &style, 30, 10);
    // Dots at 3, 9, 15, 21, 27.
    let area = area(&p);
    assert!((area - 5.0 * std::f64::consts::PI).abs() < 0.5, "area {area}");
}

#[test]
fn bad_dash_patterns_draw_solid() {
    let solid = total_ink(&stroked(&line(0.0, 5.0, 24.0, 5.0), &StrokeStyle::default(), 24, 10));
    for array in [vec![], vec![0.0, 0.0], vec![-1.0, 2.0], vec![f64::NAN, 1.0]] {
        let style = StrokeStyle {
            dash: Some(Dash { array: array.clone(), phase: 0.0 }),
            ..StrokeStyle::default()
        };
        assert_eq!(
            total_ink(&stroked(&line(0.0, 5.0, 24.0, 5.0), &style, 24, 10)),
            solid,
            "{array:?}"
        );
    }
}

#[test]
fn a_hairline_is_one_pixel_wide() {
    let style = StrokeStyle { width: 0.0, ..StrokeStyle::default() };
    let p = stroked(&line(0.0, 5.5, 20.0, 5.5), &style, 20, 10);
    assert_eq!(total_ink(&p), 20 * 255);
}

#[test]
fn a_stroke_scales_with_the_transform() {
    // Width 1 in user space, scaled by 4: four pixels wide.
    let style = StrokeStyle::default();
    let mut p = blank(20, 20);
    let ctm = Transform::new(4.0, 0.0, 0.0, 4.0, 0.0, 0.0);
    stroke(
        &mut p,
        &line(0.5, 2.5, 4.5, 2.5),
        &ctm,
        &style,
        &black(&Clip::none()),
        &mut Budget::new(BIG),
    )
    .unwrap();
    assert_eq!(total_ink(&p), 16 * 4 * 255);
}

#[test]
fn a_clip_limits_what_shows() {
    let mut budget = Budget::new(BIG);
    let clip = Clip::none()
        .intersect_path(
            10,
            10,
            &rect(0.0, 0.0, 5.0, 10.0),
            &Transform::IDENTITY,
            FillRule::NonZero,
            &mut budget,
        )
        .unwrap();
    let mut p = blank(10, 10);
    fill(
        &mut p,
        &rect(2.0, 2.0, 6.0, 6.0),
        &Transform::IDENTITY,
        FillRule::NonZero,
        &black(&clip),
        &mut budget,
    )
    .unwrap();
    assert_eq!(ink(&p, 3, 3), 255);
    assert_eq!(ink(&p, 6, 3), 0);
    // Clips intersect: a second clip narrows the first.
    let narrower = clip
        .intersect_path(
            10,
            10,
            &rect(4.0, 0.0, 6.0, 10.0),
            &Transform::IDENTITY,
            FillRule::NonZero,
            &mut budget,
        )
        .unwrap();
    let mut p = blank(10, 10);
    fill(
        &mut p,
        &rect(0.0, 0.0, 10.0, 10.0),
        &Transform::IDENTITY,
        FillRule::NonZero,
        &black(&narrower),
        &mut budget,
    )
    .unwrap();
    assert_eq!(total_ink(&p), 10 * 255);
    // A clip that misses everything shows nothing.
    let none = clip
        .intersect_path(
            10,
            10,
            &rect(7.0, 0.0, 2.0, 10.0),
            &Transform::IDENTITY,
            FillRule::NonZero,
            &mut budget,
        )
        .unwrap();
    assert!(none.is_empty());
}

/// Black over a 10 × 10 pixmap, through `path` as a clip.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn through(path: &Path) -> Pixmap {
    let mut budget = Budget::new(BIG);
    let clip = Clip::none()
        .intersect_path(10, 10, path, &Transform::IDENTITY, FillRule::NonZero, &mut budget)
        .unwrap();
    let mut p = blank(10, 10);
    let page = rect(0.0, 0.0, 10.0, 10.0);
    fill(&mut p, &page, &Transform::IDENTITY, FillRule::NonZero, &black(&clip), &mut budget)
        .unwrap();
    p
}

#[test]
fn a_rectangle_clip_shows_every_pixel_it_touches() {
    // From (1.25, 2.5) to (6.75, 7.25): pixels 1 to 6 and 2 to 7, all of them completely.
    let p = through(&rect(1.25, 2.5, 5.5, 4.75));
    for y in 0..10 {
        for x in 0..10 {
            let shown = (1..7).contains(&x) && (2..8).contains(&y);
            assert_eq!(ink(&p, x, y), if shown { 255 } else { 0 }, "{x} {y}");
        }
    }
}

#[test]
fn a_shape_that_starts_where_the_clip_does_keeps_its_first_pixels() {
    // Wherever along the page: some places come out a rounding error left of the clip.
    for x in 0..300u32 {
        let at = f64::from(x);
        let clip = Clip::none()
            .intersect_path(
                310,
                60,
                &rect(at, 0.0, 10.0, 60.0),
                &Transform::IDENTITY,
                FillRule::NonZero,
                &mut Budget::new(BIG),
            )
            .unwrap();
        let mut p = blank(310, 60);
        let shape = rect(at, 1.0, 5.0, 58.0);
        fill(
            &mut p,
            &shape,
            &Transform::IDENTITY,
            FillRule::NonZero,
            &black(&clip),
            &mut Budget::new(BIG),
        )
        .unwrap();
        for y in 1..59 {
            assert_eq!(ink(&p, x, y), 255, "column {x}, row {y}");
        }
    }
}

#[test]
fn a_rounding_error_does_not_make_a_clip_touch_another_pixel() {
    let p = through(&rect(2.000_000_01, 2.0, 4.0, 3.999_999_99));
    assert_eq!((ink(&p, 2, 3), ink(&p, 5, 3), ink(&p, 6, 3)), (255, 255, 0));
    // A gap that survives single precision counts.
    let p = through(&rect(2.0, 2.0, 4.001, 4.0));
    assert_eq!(ink(&p, 6, 3), 255);
}

#[test]
fn a_clip_that_is_no_rectangle_keeps_soft_edges() {
    let mut half = Path::new();
    half.move_to(Point::new(0.0, 0.0));
    half.line_to(Point::new(4.5, 0.0));
    half.line_to(Point::new(4.5, 9.0));
    half.line_to(Point::new(0.0, 10.0));
    half.close();
    assert_eq!(ink(&through(&half), 4, 4), 128);
}

#[test]
fn a_mask_clip_inside_a_rectangle_clip_is_their_intersection() {
    let mut budget = Budget::new(BIG);
    let outer = Clip::none()
        .intersect_path(
            10,
            10,
            &rect(0.0, 0.0, 5.0, 10.0),
            &Transform::IDENTITY,
            FillRule::NonZero,
            &mut budget,
        )
        .unwrap();
    let mut triangle = Path::new();
    triangle.move_to(Point::new(0.0, 0.0));
    triangle.line_to(Point::new(10.0, 0.0));
    triangle.line_to(Point::new(0.0, 10.0));
    triangle.close();
    let inner = outer
        .intersect_path(10, 10, &triangle, &Transform::IDENTITY, FillRule::NonZero, &mut budget)
        .unwrap();
    let mut p = blank(10, 10);
    fill(
        &mut p,
        &rect(0.0, 0.0, 10.0, 10.0),
        &Transform::IDENTITY,
        FillRule::NonZero,
        &black(&inner),
        &mut budget,
    )
    .unwrap();
    assert_eq!(ink(&p, 1, 1), 255);
    assert_eq!(ink(&p, 6, 1), 0, "outside the rectangle");
    assert_eq!(ink(&p, 0, 9), 128, "on the triangle's diagonal");
    assert_eq!(ink(&p, 4, 8), 0, "outside the triangle");
}

#[test]
fn constant_opacity_blends() {
    let clip = Clip::none();
    let paint = Paint { colour: Rgb::BLACK, ink: Ink { alpha: 0.5, ..Ink::PLAIN }, clip: &clip };
    let mut p = blank(4, 4);
    fill(
        &mut p,
        &rect(0.0, 0.0, 4.0, 4.0),
        &Transform::IDENTITY,
        FillRule::NonZero,
        &paint,
        &mut Budget::new(BIG),
    )
    .unwrap();
    assert_eq!(ink(&p, 1, 1), 128);
}

#[test]
fn the_budget_stops_work() {
    let mut p = blank(100, 100);
    let mut budget = Budget::new(50);
    let r = fill(
        &mut p,
        &rect(0.0, 0.0, 100.0, 100.0),
        &Transform::IDENTITY,
        FillRule::NonZero,
        &black(&Clip::none()),
        &mut budget,
    );
    assert_eq!(r, Err(Exhausted));
    assert_eq!(budget.remaining(), 0);
}

#[test]
fn numbers_no_document_should_hold_draw_nothing_or_something_but_never_fail() {
    let weird =
        [f64::NAN, f64::INFINITY, -f64::INFINITY, f64::MAX, -f64::MAX, 1e300, -1e300, 1e-300, 0.0];
    let mut p = blank(16, 16);
    let clip = Clip::none();
    for &a in &weird {
        for &b in &weird {
            let mut path = Path::new();
            path.move_to(Point::new(a, 3.0));
            path.curve_to(Point::new(b, a), Point::new(1.0, b), Point::new(8.0, 8.0));
            path.line_to(Point::new(b, 2.0));
            path.close();
            let ctm = Transform::new(a, 0.0, 0.0, b, 1.0, 1.0);
            let mut budget = Budget::new(1 << 18);
            let _outcome = fill(&mut p, &path, &ctm, FillRule::EvenOdd, &black(&clip), &mut budget);
            let style = StrokeStyle {
                width: a,
                miter_limit: b,
                dash: Some(Dash { array: vec![a, b], phase: a }),
                cap: Cap::Round,
                join: Join::Round,
            };
            let mut budget = Budget::new(1 << 18);
            let _outcome =
                stroke(&mut p, &path, &Transform::IDENTITY, &style, &black(&clip), &mut budget);
            let _outcome = stroke(&mut p, &path, &ctm, &style, &black(&clip), &mut budget);
        }
    }
}

#[test]
fn a_fine_dash_on_a_long_line_runs_out_of_budget_instead_of_time() {
    let style = StrokeStyle {
        dash: Some(Dash { array: vec![0.1, 0.1], phase: 0.0 }),
        ..StrokeStyle::default()
    };
    let mut p = blank(100, 100);
    let mut budget = Budget::new(1 << 20);
    let r = stroke(
        &mut p,
        &line(0.0, 50.0, 1e6, 50.0),
        &Transform::IDENTITY,
        &style,
        &black(&Clip::none()),
        &mut budget,
    );
    assert_eq!(r, Err(Exhausted));
}

#[test]
fn a_dash_finer_than_a_tenth_of_a_pixel_is_drawn_solid() {
    let solid = total_ink(&stroked(&line(0.0, 5.0, 24.0, 5.0), &StrokeStyle::default(), 24, 10));
    let style = StrokeStyle {
        dash: Some(Dash { array: vec![0.04, 0.05], phase: 0.0 }),
        ..StrokeStyle::default()
    };
    assert_eq!(total_ink(&stroked(&line(0.0, 5.0, 24.0, 5.0), &style, 24, 10)), solid);
}

#[test]
fn a_huge_curve_off_the_page_costs_almost_nothing() {
    let mut path = Path::new();
    path.move_to(Point::new(-1e12, -1e12));
    path.curve_to(Point::new(1e12, -2e12), Point::new(-1e12, -3e12), Point::new(1e12, -1e12));
    path.close();
    let mut p = blank(100, 100);
    let mut budget = Budget::new(1 << 20);
    fill(
        &mut p,
        &path,
        &Transform::IDENTITY,
        FillRule::NonZero,
        &black(&Clip::none()),
        &mut budget,
    )
    .unwrap();
    assert!(budget.remaining() > (1 << 20) - 100, "spent {}", (1 << 20) - budget.remaining());
}

#[test]
fn a_default_path_is_drawable() {
    // The interpreter takes the path with mem::take after each paint: the path left behind must
    // draw like a new one.
    let mut path = Path::default();
    path.rect(0.0, 0.0, 2.0, 2.0);
    let mut p = blank(4, 4);
    fill_path(&mut p, &path, FillRule::NonZero);
    assert_eq!(total_ink(&p), 4 * 255);
}

#[test]
fn a_pixmap_too_large_for_memory_is_refused() {
    assert!(Pixmap::new(u32::MAX, u32::MAX, Rgb::WHITE).is_none());
}

#[test]
fn ppm_output_has_the_header_and_pixels() {
    let p = blank(2, 1);
    assert_eq!(p.to_ppm(), b"P6\n2 1\n255\n\xff\xff\xff\xff\xff\xff".to_vec());
}

// Geometry.

#[test]
fn transforms_compose_in_the_order_cm_gives() {
    // Every entry nonzero and distinct, and small integers, so the products are exact.
    let first = Transform::new(2.0, 3.0, 5.0, 7.0, 11.0, 13.0);
    let second = Transform::new(17.0, 19.0, 23.0, 29.0, 31.0, 37.0);
    let p = Point::new(41.0, 43.0);
    assert_eq!(first.then(&second).apply(p), second.apply(first.apply(p)));
}

#[test]
fn singular_values_are_the_stretches_of_the_transform() {
    // Their product is |det| = |2·4 − 1·(−3)| = 11, and their squares sum to the sum of the
    // squared entries, 4 + 1 + 9 + 16 = 30: two equations that fix both.
    let (big, small) = Transform::new(2.0, 1.0, -3.0, 4.0, 0.0, 0.0).singular_values();
    assert!(big >= small);
    assert!((big * small - 11.0).abs() < 1e-9, "product {}", big * small);
    assert!((big * big + small * small - 30.0).abs() < 1e-9);
}

#[test]
fn points_and_transforms_know_when_they_are_not_finite() {
    assert!(Point::new(1.0, 2.0).is_finite());
    assert!(!Point::new(f64::NAN, 0.0).is_finite());
    assert!(!Point::new(0.0, f64::INFINITY).is_finite());
    assert!(Transform::IDENTITY.is_finite());
    assert!(!Transform::new(1.0, 0.0, 0.0, 1.0, f64::NAN, 0.0).is_finite());
    assert_eq!(Point::new(3.0, 4.0).with_length(10.0), Some(Point::new(6.0, 8.0)));
    assert_eq!(Point::new(0.0, 0.0).with_length(1.0), None);
    assert_eq!(Point::new(f64::INFINITY, 0.0).with_length(1.0), None);
}

#[test]
fn a_path_starts_and_closes_its_subpaths() {
    let (a, b, c) = (Point::new(1.0, 1.0), Point::new(5.0, 1.0), Point::new(5.0, 5.0));
    let mut path = Path::new();
    assert!(path.is_empty());
    path.close();
    assert!(path.is_empty(), "nothing to close");
    path.line_to(a); // no current point: the line starts the subpath where it goes
    path.line_to(b);
    path.close();
    path.close(); // already closed
    path.line_to(c); // drawing continues from the closed subpath's start
    assert_eq!(
        path.segments(),
        [
            Segment::MoveTo(a),
            Segment::LineTo(a),
            Segment::LineTo(b),
            Segment::Close,
            Segment::MoveTo(a),
            Segment::LineTo(c),
        ]
    );
    assert!(path.is_finite());
    path.line_to(Point::new(f64::NAN, 0.0));
    assert!(!path.is_finite());
}

// Clipping and culling, judged by what they cost and by agreeing with a bigger render.

/// Clips a 1000×1000 page to `path` under `ctm` with a budget of `units`.
fn clip_to(path: &Path, ctm: &Transform, units: u64) -> Result<Clip, Exhausted> {
    Clip::none().intersect_path(1000, 1000, path, ctm, FillRule::NonZero, &mut Budget::new(units))
}

fn polygon(points: &[(f64, f64)], close: bool) -> Path {
    let mut path = Path::new();
    for (i, &(x, y)) in points.iter().enumerate() {
        if i == 0 {
            path.move_to(Point::new(x, y));
        } else {
            path.line_to(Point::new(x, y));
        }
    }
    if close {
        path.close();
    }
    path
}

#[test]
fn a_rectangle_clip_needs_no_mask() {
    // An axis-aligned rectangle, in each form `re` and a hand-drawn rectangle take and under a
    // page rotation, becomes an analytic clip: one budget unit, where a mask over this page
    // would cost thousands.
    let corners = [(100.0, 100.0), (100.0, 900.0), (900.0, 900.0), (900.0, 100.0)];
    let mut sideways = corners;
    sideways.rotate_left(1);
    let mut back_to_start = corners.to_vec();
    back_to_start.push(corners[0]);
    let mut moved_on = rect(100.0, 100.0, 800.0, 800.0);
    moved_on.move_to(Point::new(5.0, 5.0));
    let paths = [
        rect(100.0, 100.0, 800.0, 800.0),
        polygon(&corners, false),
        polygon(&corners, true),
        polygon(&sideways, true),
        polygon(&back_to_start, true),
        // Points on the way along a side, one said twice, and a start that is no corner.
        polygon(
            &[
                (100.0, 100.0),
                (300.0, 100.0),
                (500.0, 100.0),
                (900.0, 100.0),
                (900.0, 100.0),
                (900.0, 900.0),
                (100.0, 900.0),
                (100.0, 500.0),
            ],
            true,
        ),
        polygon(
            &[(500.0, 100.0), (900.0, 100.0), (900.0, 900.0), (100.0, 900.0), (100.0, 100.0)],
            true,
        ),
        polygon(
            &[
                (500.0, 100.0),
                (900.0, 100.0),
                (900.0, 900.0),
                (100.0, 900.0),
                (100.0, 100.0),
                (500.0, 100.0),
            ],
            false,
        ),
        moved_on,
    ];
    let rotated = Transform::new(0.0, 1.0, -1.0, 0.0, 1000.0, 0.0);
    for (i, path) in paths.iter().enumerate() {
        for ctm in [Transform::IDENTITY, rotated] {
            assert!(clip_to(path, &ctm, 1).is_ok(), "path {i} under {ctm:?}");
        }
    }
    // A shape that is not a rectangle is a mask, which one unit cannot pay for.
    let triangle = polygon(&[(0.0, 0.0), (1000.0, 0.0), (0.0, 1000.0)], true);
    assert!(clip_to(&triangle, &Transform::IDENTITY, 1).is_err());
    // Nor is a side that goes past its corner and back, or a second rectangle.
    let spur = [(100.0, 100.0), (950.0, 100.0), (900.0, 100.0), (900.0, 900.0), (100.0, 900.0)];
    assert!(clip_to(&polygon(&spur, true), &Transform::IDENTITY, 1).is_err());
    let mut two = rect(100.0, 100.0, 800.0, 800.0);
    two.rect(0.0, 0.0, 50.0, 50.0);
    assert!(clip_to(&two, &Transform::IDENTITY, 1).is_err());
}

#[test]
fn only_rectangles_become_rectangle_clips() {
    // A right trapezoid has three sides along the axes. From every corner and in both
    // directions it must clip to itself, not to its bounding box: pixel (7, 1) is in the box
    // but outside the slanted side. So must a rectangle whose fifth point leaves its corners.
    let trapezoid = [(0.0, 0.0), (0.0, 8.0), (8.0, 8.0), (4.0, 0.0)];
    let mut orders = Vec::new();
    for start in 0..4 {
        let mut order = trapezoid;
        order.rotate_left(start);
        orders.push((order.to_vec(), (7, 1)));
        order.reverse();
        orders.push((order.to_vec(), (7, 1)));
    }
    orders.push((vec![(0.0, 0.0), (0.0, 8.0), (8.0, 8.0), (8.0, 0.0), (4.0, 4.0)], (4, 1)));
    for (points, (x, y)) in orders {
        let clip = Clip::none()
            .intersect_path(
                10,
                10,
                &polygon(&points, true),
                &Transform::IDENTITY,
                FillRule::NonZero,
                &mut Budget::new(BIG),
            )
            .unwrap();
        let mut p = blank(10, 10);
        fill(
            &mut p,
            &rect(0.0, 0.0, 10.0, 10.0),
            &Transform::IDENTITY,
            FillRule::NonZero,
            &black(&clip),
            &mut Budget::new(BIG),
        )
        .unwrap();
        assert_eq!(ink(&p, 1, 6), 255, "{points:?} inside");
        assert_eq!(ink(&p, x, y), 0, "{points:?} at ({x}, {y})");
    }
}

#[test]
fn a_zero_width_clip_shows_nothing() {
    let clip = clip_to(&rect(5.5, 0.0, 0.0, 10.0), &Transform::IDENTITY, BIG).unwrap();
    assert!(clip.is_empty());
}

#[test]
fn a_clip_inside_a_mask_clip_is_their_intersection() {
    // Two overlapping discs: the lens between them shows, the rest of each does not.
    let disc = |cx: f64| {
        let mut path = Path::new();
        let k = 0.552_284_749_8 * 6.0; // the circle's Bézier control distance, as in the fixtures
        path.move_to(Point::new(cx + 6.0, 10.0));
        path.curve_to(
            Point::new(cx + 6.0, 10.0 + k),
            Point::new(cx + k, 16.0),
            Point::new(cx, 16.0),
        );
        path.curve_to(
            Point::new(cx - k, 16.0),
            Point::new(cx - 6.0, 10.0 + k),
            Point::new(cx - 6.0, 10.0),
        );
        path.curve_to(Point::new(cx - 6.0, 10.0 - k), Point::new(cx - k, 4.0), Point::new(cx, 4.0));
        path.curve_to(
            Point::new(cx + k, 4.0),
            Point::new(cx + 6.0, 10.0 - k),
            Point::new(cx + 6.0, 10.0),
        );
        path.close();
        path
    };
    let mut budget = Budget::new(BIG);
    let clip = Clip::none()
        .intersect_path(20, 20, &disc(7.0), &Transform::IDENTITY, FillRule::NonZero, &mut budget)
        .unwrap()
        .intersect_path(20, 20, &disc(13.0), &Transform::IDENTITY, FillRule::NonZero, &mut budget)
        .unwrap();
    let mut p = blank(20, 20);
    fill(
        &mut p,
        &rect(0.0, 0.0, 20.0, 20.0),
        &Transform::IDENTITY,
        FillRule::NonZero,
        &black(&clip),
        &mut budget,
    )
    .unwrap();
    assert_eq!(ink(&p, 9, 9), 255, "in both discs");
    assert_eq!(ink(&p, 3, 9), 0, "in the left disc only");
    assert_eq!(ink(&p, 16, 9), 0, "in the right disc only");
}

/// Draws with `draw` on a 64×64 pixmap and, moved by 64 each way, on a 192×192 one: the small
/// render must be the big one's middle. Geometry beyond the small page is clipped, culled and
/// cut differently in the two, so a difference is a clipping or culling mistake.
fn the_crop_agrees(name: &str, draw: impl Fn(&mut Pixmap, &Transform)) {
    let mut small = blank(64, 64);
    draw(&mut small, &Transform::IDENTITY);
    let mut big = blank(192, 192);
    draw(&mut big, &Transform::new(1.0, 0.0, 0.0, 1.0, 64.0, 64.0));
    let mut differ = 0;
    for y in 0..64 {
        for x in 0..64 {
            if ink(&small, x, y).abs_diff(ink(&big, x + 64, y + 64)) > 1 {
                differ += 1;
            }
        }
    }
    assert_eq!(differ, 0, "{name}: {differ} pixels differ");
    assert!(total_ink(&small) > 0, "{name}: draws something");
}

#[test]
fn geometry_across_the_page_edges_draws_as_part_of_a_bigger_page() {
    // A pentagram with its points off the page: its edges cross the sides.
    let star: Vec<(f64, f64)> = (0..5)
        .map(|i| {
            let a = f64::from(i * 2) * std::f64::consts::TAU / 5.0;
            (32.0 + 60.0 * a.cos(), 32.0 + 60.0 * a.sin())
        })
        .collect();
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        the_crop_agrees(&format!("star {rule:?}"), |p, ctm| {
            let clip = Clip::none();
            fill(p, &polygon(&star, true), ctm, rule, &black(&clip), &mut Budget::new(BIG))
                .unwrap();
        });
    }
    // Wide strokes of curves lying just off each side, 3 pixels out: the pen reaches 2 pixels
    // in. Each curve runs out along the side and back, so its chord would draw nothing.
    let style = StrokeStyle { width: 10.0, ..StrokeStyle::default() };
    let hairpins = [
        ((-3.0, 10.0), (-3.0, 60.0)),
        ((67.0, 10.0), (67.0, 60.0)),
        ((10.0, -3.0), (60.0, -3.0)),
        ((10.0, 67.0), (60.0, 67.0)),
    ];
    for ((x0, y0), (x1, y1)) in hairpins {
        the_crop_agrees(&format!("hairpin at ({x0}, {y0})"), |p, ctm| {
            let mut path = Path::new();
            path.move_to(Point::new(x0, y0));
            path.curve_to(Point::new(x1, y1), Point::new(x1, y1), Point::new(x0, y0));
            let clip = Clip::none();
            stroke(p, &path, ctm, &style, &black(&clip), &mut Budget::new(BIG)).unwrap();
        });
    }
}

/// The budget `fill` or `stroke` of `path` spends on a 100×100 page.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn cost(path: &Path, ctm: &Transform, style: Option<&StrokeStyle>) -> u64 {
    let mut p = blank(100, 100);
    let mut budget = Budget::new(BIG);
    let clip = Clip::none();
    match style {
        Some(style) => stroke(&mut p, path, ctm, style, &black(&clip), &mut budget).unwrap(),
        None => fill(&mut p, path, ctm, FillRule::NonZero, &black(&clip), &mut budget).unwrap(),
    }
    BIG - budget.remaining()
}

fn curve(p0: (f64, f64), c1: (f64, f64), c2: (f64, f64), p3: (f64, f64)) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(p0.0, p0.1));
    path.curve_to(Point::new(c1.0, c1.1), Point::new(c2.0, c2.1), Point::new(p3.0, p3.1));
    path.close();
    path
}

#[test]
fn huge_curves_off_any_side_of_the_page_cost_almost_nothing() {
    // Each would flatten into the most steps a curve may have (4096); off the page it is its
    // chord instead.
    let off = [
        curve((1e12, 50.0), (1e12, 1e12), (2e12, -1e12), (2e12, 50.0)),
        curve((-1e12, 50.0), (-1e12, 1e12), (-2e12, -1e12), (-2e12, 50.0)),
        curve((50.0, 1e12), (1e12, 1e12), (-1e12, 2e12), (50.0, 2e12)),
        curve((50.0, -1e12), (1e12, -1e12), (-1e12, -2e12), (50.0, -2e12)),
    ];
    for path in &off {
        let spent = cost(path, &Transform::IDENTITY, None);
        assert!(spent < 100, "{:?}: spent {spent}", path.segments());
    }
    // A stroke's margin is its pen's reach, here 5 px times the miter limit (10) plus 2: a
    // curve 75 px off the page is beyond it.
    let style = StrokeStyle { width: 10.0, ..StrokeStyle::default() };
    let beyond = [
        curve((175.0, 50.0), (175.0, 1e6), (275.0, -1e6), (275.0, 50.0)),
        curve((50.0, 175.0), (1e6, 175.0), (-1e6, 275.0), (50.0, 275.0)),
    ];
    for path in &beyond {
        let spent = cost(path, &Transform::IDENTITY, Some(&style));
        assert!(spent < 1000, "{:?}: spent {spent}", path.segments());
    }
}

#[test]
fn a_curve_through_a_point_at_infinity_is_its_chord() {
    // Finite in user space; one control point overflows to infinity in device space.
    let path = curve((1.0, 1.0), (1e308, 5.0), (1.0, 9.0), (1.0, 9.0));
    let spent = cost(&path, &Transform::new(10.0, 0.0, 0.0, 10.0, 0.0, 0.0), None);
    assert!(spent < 3000, "spent {spent}");
}

#[test]
fn a_point_too_far_away_drops_its_segments() {
    // The triangle's two edges to the far point are dropped (beyond 1e150 px); the third edge
    // is horizontal and covers nothing.
    let mut p = blank(100, 100);
    fill_path(
        &mut p,
        &polygon(&[(10.0, 10.0), (90.0, 10.0), (50.0, 1e200)], true),
        FillRule::NonZero,
    );
    assert_eq!(total_ink(&p), 0);
}

#[test]
fn painting_costs_only_the_pixels_painted() {
    // One pixel column on a page 4096 wide: the empty rest of each row costs nothing.
    let mut p = blank(4096, 4);
    let mut budget = Budget::new(200);
    fill(
        &mut p,
        &rect(0.0, 0.0, 1.0, 4.0),
        &Transform::IDENTITY,
        FillRule::NonZero,
        &black(&Clip::none()),
        &mut budget,
    )
    .unwrap();
    assert_eq!(total_ink(&p), 4 * 255);
}

#[test]
fn a_staircase_fills_exactly_its_own_pixels() {
    // Row 0 ends at x = 4 where row 1 starts, with the same coverage: the two runs must stay
    // on their own rows.
    let mut path = rect(0.0, 0.0, 4.0, 1.0);
    path.rect(4.0, 1.0, 4.0, 1.0);
    let mut p = blank(8, 2);
    fill_path(&mut p, &path, FillRule::NonZero);
    let rows: Vec<Vec<u8>> = (0..2).map(|y| (0..8).map(|x| ink(&p, x, y)).collect()).collect();
    assert_eq!(rows, [[255, 255, 255, 255, 0, 0, 0, 0], [0, 0, 0, 0, 255, 255, 255, 255]]);
}

// Strokes.

#[test]
fn a_lone_move_draws_nothing_even_with_round_caps() {
    let mut path = Path::new();
    path.move_to(Point::new(5.0, 5.0));
    let style = StrokeStyle { width: 4.0, cap: Cap::Round, ..StrokeStyle::default() };
    assert_eq!(total_ink(&stroked(&path, &style, 10, 10)), 0);
}

#[test]
fn a_line_that_turns_back_gets_its_round_join() {
    // Out along y = 10 to x = 20 and back to x = 5: the round join caps the turn.
    let mut path = line(0.0, 10.0, 20.0, 10.0);
    path.line_to(Point::new(5.0, 10.0));
    let style = StrokeStyle { width: 6.0, join: Join::Round, ..StrokeStyle::default() };
    let p = stroked(&path, &style, 30, 20);
    assert!(ink(&p, 21, 10) > 200, "the join reaches past the turn: {}", ink(&p, 21, 10));
}

#[test]
fn a_dash_phase_can_reach_past_the_first_entry() {
    let style = StrokeStyle {
        width: 2.0,
        dash: Some(Dash { array: vec![4.0, 2.0], phase: 5.0 }),
        ..StrokeStyle::default()
    };
    let p = stroked(&line(0.0, 5.0, 24.0, 5.0), &style, 24, 10);
    let row: Vec<bool> = (0..24).map(|x| ink(&p, x, 4) > 128).collect();
    let want: Vec<bool> = (0..24).map(|x| (x + 5) % 6 < 4).collect();
    assert_eq!(row, want);
    // A phase of exactly the first dash starts in the gap: no dot at the start.
    let style = StrokeStyle {
        width: 2.0,
        cap: Cap::Round,
        dash: Some(Dash { array: vec![2.0, 6.0], phase: 2.0 }),
        ..StrokeStyle::default()
    };
    let p = stroked(&line(0.0, 5.0, 24.0, 5.0), &style, 24, 10);
    assert_eq!(ink(&p, 0, 4), 0);
    // Phase 5 on 1 on, 8 off: 4 of the gap are left, so the next dash starts at 4.
    let style = StrokeStyle {
        width: 2.0,
        dash: Some(Dash { array: vec![1.0, 8.0], phase: 5.0 }),
        ..StrokeStyle::default()
    };
    let p = stroked(&line(0.0, 5.0, 24.0, 5.0), &style, 24, 10);
    assert_eq!((ink(&p, 3, 4), ink(&p, 4, 4)), (0, 255));
}

#[test]
fn a_dash_too_fine_after_the_transform_is_drawn_solid() {
    // A period of 0.9 user units is 0.09 px at a tenth of the scale.
    let small = Transform::new(0.1, 0.0, 0.0, 0.1, 0.0, 0.0);
    let draw = |style: &StrokeStyle| {
        let mut p = blank(24, 10);
        let clip = Clip::none();
        stroke(
            &mut p,
            &line(0.0, 50.0, 240.0, 50.0),
            &small,
            style,
            &black(&clip),
            &mut Budget::new(BIG),
        )
        .unwrap();
        total_ink(&p)
    };
    let dashed = StrokeStyle {
        dash: Some(Dash { array: vec![0.4, 0.5], phase: 0.0 }),
        ..StrokeStyle::default()
    };
    assert_eq!(draw(&dashed), draw(&StrokeStyle::default()));
}

#[test]
fn a_stroke_that_cannot_be_measured_draws_nothing_and_costs_nothing() {
    let path = line(0.0, 5.0, 10.0, 5.0);
    let clip = Clip::none();
    let infinite = StrokeStyle { width: f64::INFINITY, ..StrokeStyle::default() };
    let flat = Transform::new(0.0, 0.0, 0.0, 0.0, 5.0, 5.0);
    for (style, ctm) in [(&infinite, Transform::IDENTITY), (&StrokeStyle::default(), flat)] {
        let mut p = blank(10, 10);
        let mut budget = Budget::new(BIG);
        stroke(&mut p, &path, &ctm, style, &black(&clip), &mut budget).unwrap();
        assert_eq!(total_ink(&p), 0, "{style:?} under {ctm:?}");
        assert_eq!(budget.remaining(), BIG, "{style:?} under {ctm:?}");
    }
}

#[test]
fn a_hairline_under_uneven_scaling_takes_the_mean_scale() {
    // Width 0 under 4× in x and 1× in y: the line is 1 / ((4 + 1) / 2) = 2/5 unit wide, so a
    // horizontal one is 0.4 pixels thick and 24 px long.
    let style = StrokeStyle { width: 0.0, ..StrokeStyle::default() };
    let mut p = blank(24, 10);
    let clip = Clip::none();
    let ctm = Transform::new(4.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    stroke(&mut p, &line(0.0, 5.0, 6.0, 5.0), &ctm, &style, &black(&clip), &mut Budget::new(BIG))
        .unwrap();
    let area = area(&p);
    assert!((area - 9.6).abs() < 0.5, "area {area}");
    // Under 100× and 1×, a vertical one is two pixels thick, not ten.
    let mut p = blank(24, 10);
    let ctm = Transform::new(100.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    stroke(&mut p, &line(0.1, 0.0, 0.1, 10.0), &ctm, &style, &black(&clip), &mut Budget::new(BIG))
        .unwrap();
    let area = self::area(&p);
    assert!((area - 19.8).abs() < 0.5, "area {area}");
}

#[test]
fn a_line_closed_on_itself_is_no_darker_than_an_open_one() {
    let open = line(5.0, 5.5, 25.0, 5.5);
    let mut closed = line(5.0, 5.5, 25.0, 5.5);
    closed.close();
    let style = StrokeStyle { width: 1.0, ..StrokeStyle::default() };
    let slant = line(5.0, 5.0, 25.0, 9.0);
    let mut slant_closed = line(5.0, 5.0, 25.0, 9.0);
    slant_closed.close();
    assert_eq!(
        total_ink(&stroked(&open, &style, 30, 12)),
        total_ink(&stroked(&closed, &style, 30, 12))
    );
    let (one, both) = (stroked(&slant, &style, 30, 12), stroked(&slant_closed, &style, 30, 12));
    assert_eq!(total_ink(&one), total_ink(&both));
    // Round joins reach out like round caps.
    let round = StrokeStyle { width: 4.0, join: Join::Round, ..StrokeStyle::default() };
    let capped = StrokeStyle { width: 4.0, cap: Cap::Round, ..StrokeStyle::default() };
    assert_eq!(
        total_ink(&stroked(&closed, &round, 30, 12)),
        total_ink(&stroked(&open, &capped, 30, 12))
    );
}

#[test]
fn a_dash_that_would_start_where_the_line_ends_is_none() {
    // 20 on, 20 off along 40: one dash, and no cap at the end.
    let dash = Dash { array: vec![20.0, 20.0], phase: 0.0 };
    let style =
        StrokeStyle { width: 4.0, cap: Cap::Square, dash: Some(dash), ..StrokeStyle::default() };
    let p = stroked(&line(10.0, 10.0, 50.0, 10.0), &style, 60, 20);
    assert_eq!(ink(&p, 20, 10), 255);
    assert_eq!(ink(&p, 51, 10), 0);
    // A line of no length has its dot still.
    let p = stroked(&line(10.0, 10.0, 10.0, 10.0), &style, 60, 20);
    assert_eq!(ink(&p, 10, 10), 255);
}

#[test]
fn placing_a_layer_pays_for_its_rows_and_for_nothing_where_none_shows() {
    let layer = Pixmap::transparent(10, 200).unwrap();
    let spent = |at| {
        let mut target = Pixmap::transparent(10, 200).unwrap();
        let mut budget = Budget::new(BIG);
        mainsheet_raster::place_layer(&mut target, &layer, at, &mut budget).unwrap();
        BIG - budget.remaining()
    };
    for beside in [(-10, 0), (10, 0), (0, -200), (0, 200)] {
        assert_eq!(spent(beside), 0, "{beside:?}");
    }
    // One column shows, of 200 rows and of 50: a row costs more than its one pixel.
    let (whole, part) = (spent((-9, 0)), spent((-9, 150)));
    assert!(whole >= 200 * 8 && part >= 50 * 8, "{whole} {part}");
}

#[test]
fn a_pixmap_begins_as_its_background() {
    // Grey ones are filled in one go, coloured ones pixel by pixel.
    for colour in [Rgb::WHITE, Rgb([7, 7, 7]), Rgb([7, 7, 8]), Rgb([1, 2, 1]), Rgb([200, 30, 30])] {
        let pixmap = Pixmap::new(3, 2, colour).unwrap();
        assert_eq!(pixmap.data(), colour.0.repeat(6), "{colour:?}");
    }
}
