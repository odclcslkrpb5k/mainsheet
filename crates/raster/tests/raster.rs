//! The raster core's behaviour: exact coverage, fill rules, strokes, dashes, clips, the budget,
//! and numbers no document should hold.

use mainsheet_raster::{
    Budget, Cap, Clip, Dash, Exhausted, FillRule, Join, Paint, Path, Pixmap, Point, Rgb,
    StrokeStyle, Transform, fill, stroke,
};

// A budget no test here can spend: these tests are about pixels, not the budget.
const BIG: u64 = 1 << 40;

#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn blank(w: u32, h: u32) -> Pixmap {
    Pixmap::new(w, h, Rgb::WHITE).unwrap()
}

fn black(clip: &Clip) -> Paint<'_> {
    Paint { colour: Rgb::BLACK, alpha: 1.0, clip }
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

#[test]
fn a_partial_clip_edge_is_anti_aliased() {
    let mut budget = Budget::new(BIG);
    let clip = Clip::none()
        .intersect_path(
            10,
            10,
            &rect(0.0, 0.0, 4.5, 10.0),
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
        &black(&clip),
        &mut budget,
    )
    .unwrap();
    assert_eq!(ink(&p, 4, 0), 128);
}

#[test]
fn a_rectangle_clip_and_a_mask_clip_agree() {
    // The same fractional rectangle, once as a rectangle (no mask) and once rotated a quarter
    // turn about its centre, which keeps it a rectangle but makes its path go the other way.
    let mut budget = Budget::new(BIG);
    let area = rect(1.25, 2.5, 5.5, 4.75);
    let as_rect = Clip::none()
        .intersect_path(10, 10, &area, &Transform::IDENTITY, FillRule::NonZero, &mut budget)
        .unwrap();
    let mut circle_ish = Path::new();
    circle_ish.move_to(Point::new(1.25, 2.5));
    circle_ish.line_to(Point::new(6.75, 2.5));
    circle_ish.line_to(Point::new(6.75, 7.25));
    circle_ish.line_to(Point::new(4.0, 7.25));
    circle_ish.line_to(Point::new(1.25, 7.25));
    circle_ish.close();
    let as_mask = Clip::none()
        .intersect_path(10, 10, &circle_ish, &Transform::IDENTITY, FillRule::NonZero, &mut budget)
        .unwrap();
    let paint = |clip: &Clip| {
        let mut p = blank(10, 10);
        fill(
            &mut p,
            &rect(0.0, 0.0, 10.0, 10.0),
            &Transform::IDENTITY,
            FillRule::NonZero,
            &black(clip),
            &mut Budget::new(BIG),
        )
        .unwrap();
        p
    };
    assert_eq!(paint(&as_rect).data(), paint(&as_mask).data());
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
    let paint = Paint { colour: Rgb::BLACK, alpha: 0.5, clip: &clip };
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
