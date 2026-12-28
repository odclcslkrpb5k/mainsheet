//! Strokes as XPS has them (ECMA-388 §18.6). What is painted is measured by its area and by single pixels, both worked
//! out by hand.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

use mainsheet_raster::{
    Brush, Budget, Clip, End, Exhausted, FillRule, Ink, Join, Nib, Paint, Path, Pixmap, Point, Rgb,
    Stretch, StrokeStyle, Transform, Within, fill, paint_with, stroke,
};

/// Pixels a side.
const SIZE: u32 = 100;

/// `M` and `L` places, and `Z` for `None`.
fn path(places: &[Option<(f64, f64)>]) -> Path {
    let mut path = Path::new();
    let mut is_open = false;
    for place in places {
        match place {
            Some((x, y)) if is_open => path.line_to(Point::new(*x, *y)),
            Some((x, y)) => {
                path.move_to(Point::new(*x, *y));
                is_open = true;
            }
            None => {
                path.close();
                is_open = false;
            }
        }
    }
    path
}

/// Paints in black.
fn paint(pixmap: &mut Pixmap, within: &Within<'_>, budget: &mut Budget) -> Result<(), Exhausted> {
    let brush = (Brush::Plain(Rgb::BLACK), &Transform::IDENTITY);
    paint_with(pixmap, within, brush, Ink::PLAIN, &Clip::none(), budget)
}

fn draw(path: &Path, nib: &Nib, ctm: &Transform, ends: (bool, bool)) -> Pixmap {
    let mut pixmap = Pixmap::new(SIZE, SIZE, Rgb::WHITE).unwrap();
    let parts = [Stretch { path, starts: ends.0, ends: ends.1 }];
    let within = Within::Stroke { parts: &parts, ctm, nib };
    paint(&mut pixmap, &within, &mut Budget::new(1 << 24)).unwrap();
    pixmap
}

/// How many pixels are covered, parts of pixels by their part.
fn area(pixmap: &Pixmap) -> f64 {
    pixmap.data().chunks(3).map(|p| 255.0 - f64::from(p.first().copied().unwrap())).sum::<f64>()
        / 255.0
}

fn area_of(places: &[Option<(f64, f64)>], nib: &Nib) -> f64 {
    area(&draw(&path(places), nib, &Transform::IDENTITY, (true, true)))
}

#[track_caller]
fn assert_near(found: f64, wanted: f64) {
    // Each pixel of an edge is rounded to a 255th.
    assert!((found - wanted).abs() < 0.6, "{found} and not {wanted}");
}

const ACROSS: [Option<(f64, f64)>; 2] = [Some((30.0, 50.0)), Some((70.0, 50.0))];

fn nib(width: f64) -> Nib {
    Nib { width, ..Nib::default() }
}

#[test]
fn a_line_is_as_wide_as_it_is() {
    assert_near(area_of(&ACROSS, &nib(10.0)), 400.0);
    assert_near(area_of(&ACROSS, &nib(1.0)), 40.0);
    // Thinner than a pixel it is fainter, and never drawn thicker; without width it is nothing.
    assert_near(area_of(&ACROSS, &nib(0.25)), 10.0);
    for width in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_near(area_of(&ACROSS, &nib(width)), 0.0);
    }
    let half = Transform::new(0.5, 0.0, 0.0, 0.5, 0.0, 0.0);
    assert_near(area(&draw(&path(&ACROSS), &nib(1.0), &half, (true, true))), 10.0);
}

#[test]
fn start_and_end_have_caps_of_their_own() {
    let line = 400.0;
    let half_disc = std::f64::consts::PI * 25.0 / 2.0;
    for (end, more) in
        [(End::Flat, 0.0), (End::Square, 50.0), (End::Triangle, 25.0), (End::Round, half_disc)]
    {
        assert_near(area_of(&ACROSS, &Nib { start: end, ..nib(10.0) }), line + more);
        assert_near(area_of(&ACROSS, &Nib { end, ..nib(10.0) }), line + more);
        // Not where the figure goes on without being stroked, nor on a dash's end if there are no dashes.
        let both = Nib { start: end, end, dash_end: End::Square, ..nib(10.0) };
        let cut = |ends| area(&draw(&path(&ACROSS), &both, &Transform::IDENTITY, ends));
        assert_near(cut((false, false)), line);
        assert_near(cut((true, false)), line + more);
        assert_near(cut((false, true)), line + more);
    }
    let square = draw(
        &path(&ACROSS),
        &Nib { start: End::Square, ..nib(10.0) },
        &Transform::IDENTITY,
        (true, true),
    );
    assert_eq!(square.pixel(27, 50), Some(Rgb::BLACK));
    assert_eq!(square.pixel(72, 50), Some(Rgb::WHITE));
    let pointed = draw(
        &path(&ACROSS),
        &Nib { end: End::Triangle, ..nib(10.0) },
        &Transform::IDENTITY,
        (true, true),
    );
    assert_eq!(pointed.pixel(73, 50), Some(Rgb::BLACK));
    assert_eq!(pointed.pixel(73, 54), Some(Rgb::WHITE));
}

#[test]
fn a_miter_is_cut_off_and_not_dropped() {
    // A right angle: two arms of 30 by 10, and what is outside the corner. In half widths the whole miter reaches √2.
    let corner = [Some((20.0, 50.0)), Some((50.0, 50.0)), Some((50.0, 20.0))];
    // The arms overlap in a quarter of the square at the corner: 600 − 25; the bevel adds 12.5, the whole miter 25.
    let with = |limit: f64| area_of(&corner, &Nib { miter_limit: limit, ..nib(10.0) });
    assert_near(area_of(&corner, &Nib { join: Join::Bevel, ..nib(10.0) }), 587.5);
    assert_near(with(10.0), 600.0);
    assert_near(with(1.5), 600.0);
    // Cut at 5 from the corner: the tip that is lost is √50 − 5 high and twice as wide.
    let lost = (50.0f64.sqrt() - 5.0).powi(2);
    assert_near(with(1.0), 600.0 - lost);
    let between = (50.0f64.sqrt() - 6.0).powi(2);
    assert_near(with(1.2), 600.0 - between);
    assert_near(
        area_of(&corner, &Nib { join: Join::Round, ..nib(10.0) }),
        575.0 + std::f64::consts::PI * 6.25,
    );
    // One that turns right back: 40 by 10, and on as far as the limit allows.
    let back = [Some((20.0, 50.0)), Some((60.0, 50.0)), Some((30.0, 50.0))];
    assert_near(area_of(&back, &Nib { miter_limit: 3.0, ..nib(10.0) }), 400.0 + 150.0);
    assert_near(area_of(&back, &Nib { join: Join::Bevel, ..nib(10.0) }), 400.0);
}

#[test]
fn a_part_without_length_blunts_the_corner() {
    let nib = nib(10.0);
    let corner = [Some((20.0, 50.0)), Some((50.0, 50.0)), Some((50.0, 50.0)), Some((50.0, 20.0))];
    let lost = (50.0f64.sqrt() - 5.0).powi(2);
    assert_near(area_of(&corner, &nib), 600.0 - lost);
    // A closed square, whether its last side is written or not: 40 a side, all corners whole.
    let square = [Some((30.0, 30.0)), Some((70.0, 30.0)), Some((70.0, 70.0)), Some((30.0, 70.0))];
    let ring = 50.0 * 50.0 - 30.0 * 30.0;
    let open: Vec<_> = square.iter().copied().chain([None]).collect();
    assert_near(area_of(&open, &nib), ring);
    let written: Vec<_> = square.iter().copied().chain([square[0], None]).collect();
    assert_near(area_of(&written, &nib), ring);
    // And if by rounding it ends beside its start.
    let nearly: Vec<_> =
        square.iter().copied().chain([Some((30.0 + 1e-9, 30.0 - 1e-9)), None]).collect();
    assert_near(area_of(&nearly, &nib), ring);
}

#[test]
fn figures_without_length_are_their_caps() {
    let point = [Some((50.0, 50.0)), Some((50.0, 50.0))];
    let with = |start, end| area_of(&point, &Nib { start, end, ..nib(10.0) });
    assert_near(with(End::Flat, End::Flat), 0.0);
    assert_near(with(End::Square, End::Flat), 50.0);
    assert_near(with(End::Triangle, End::Triangle), 50.0);
    assert_near(with(End::Square, End::Triangle), 75.0);
    let closed = [Some((50.0, 50.0)), Some((50.0, 50.0)), None];
    assert_near(area_of(&closed, &nib(10.0)), std::f64::consts::PI * 25.0);
}

#[test]
fn dashes_have_their_own_ends() {
    // 40 long: a dash of 10, a gap of 5, a dash of 10, a gap of 5, a dash of 10.
    let dashed =
        |dash_end, start, end| Nib { dashes: vec![10.0, 5.0], dash_end, start, end, ..nib(4.0) };
    assert_near(area_of(&ACROSS, &dashed(End::Flat, End::Flat, End::Flat)), 120.0);
    // Four ends of dashes, and the two of the line.
    assert_near(area_of(&ACROSS, &dashed(End::Square, End::Flat, End::Flat)), 120.0 + 4.0 * 8.0);
    assert_near(
        area_of(&ACROSS, &dashed(End::Triangle, End::Square, End::Flat)),
        120.0 + 4.0 * 4.0 + 8.0,
    );
    assert_near(area_of(&ACROSS, &dashed(End::Flat, End::Flat, End::Square)), 128.0);
    // Begun in the gap, 10 to 15 of the pattern: nothing at the start, 5 to 15, 20 to 30, 35 to 40.
    let offset = Nib { offset: 10.0, ..dashed(End::Flat, End::Square, End::Square) };
    assert_near(area_of(&ACROSS, &offset), 25.0 * 4.0 + 8.0);
    // Backwards by a period is where it was.
    let turned = Nib { offset: -30.0, ..dashed(End::Flat, End::Flat, End::Flat) };
    assert_near(area_of(&ACROSS, &turned), 120.0);
    // Dots: dashes without length are their caps, one each 10 from 0 to 30; where the line ends another would begin.
    let dots = Nib { dashes: vec![0.0, 10.0], dash_end: End::Triangle, ..nib(4.0) };
    assert_near(area_of(&ACROSS, &dots), 4.0 + 3.0 * 8.0);
    // Nothing but gaps of no length, or an odd one alone: a whole line.
    for dashes in [vec![0.0, 0.0], vec![5.0], vec![]] {
        assert_near(area_of(&ACROSS, &Nib { dashes, ..nib(4.0) }), 160.0);
    }
}

#[test]
fn dashes_go_round_corners_and_rings() {
    let square =
        [Some((30.0, 30.0)), Some((70.0, 30.0)), Some((70.0, 70.0)), Some((30.0, 70.0)), None];
    // 160 round: dashes of 30 and gaps of 10 begin at the first corner, which every gap comes before.
    let dashed = Nib { dashes: vec![30.0, 10.0], dash_end: End::Square, ..nib(4.0) };
    let found = draw(&path(&square), &dashed, &Transform::IDENTITY, (true, true));
    // Four dashes of 30 by 4 with a square of 2 by 4 at either end; no corner is turned within one.
    // (At a corner, a square end lies half in the corner's own square, and where two sides meet nothing overlaps.)
    assert_near(area(&found), 4.0 * (120.0 + 16.0));
    // Over the corner: half a dash back, each corner is turned within a dash and is whole.
    let over = Nib { offset: 15.0, dash_end: End::Flat, ..dashed };
    assert_near(area_of(&square, &over), 4.0 * 120.0);
}

#[test]
fn curves_are_joined_smoothly() {
    // A circle of four curves: a ring of radius 20 and width 4.
    let mut circle = Path::new();
    // How far a curve's control points lie along the sides, for a quarter of a circle of radius 1.
    let k = 0.552_284_749_830_793_4 * 20.0;
    circle.move_to(Point::new(70.0, 50.0));
    circle.curve_to(Point::new(70.0, 50.0 + k), Point::new(50.0 + k, 70.0), Point::new(50.0, 70.0));
    circle.curve_to(Point::new(50.0 - k, 70.0), Point::new(30.0, 50.0 + k), Point::new(30.0, 50.0));
    circle.curve_to(Point::new(30.0, 50.0 - k), Point::new(50.0 - k, 30.0), Point::new(50.0, 30.0));
    circle.curve_to(Point::new(50.0 + k, 30.0), Point::new(70.0, 50.0 - k), Point::new(70.0, 50.0));
    circle.close();
    let ring = std::f64::consts::PI * (22.0f64.powi(2) - 18.0f64.powi(2));
    let found = area(&draw(&circle, &nib(4.0), &Transform::IDENTITY, (true, true)));
    // The pieces of a curve meet under small angles, and a pixel that two of them touch gets a little more than its
    // part. PDF's strokes are made of the same pieces.
    let mut pdf = Pixmap::new(SIZE, SIZE, Rgb::WHITE).unwrap();
    let paint = Paint { colour: Rgb::BLACK, ink: Ink::PLAIN, clip: &Clip::none() };
    let style = StrokeStyle { width: 4.0, ..StrokeStyle::default() };
    stroke(&mut pdf, &circle, &Transform::IDENTITY, &style, &paint, &mut Budget::new(1 << 24))
        .unwrap();
    assert_near(found, area(&pdf));
    assert!((found - ring).abs() < 0.01 * ring, "{found} {ring}");
}

#[test]
fn work_is_bounded() {
    let long = path(&[Some((-1e9, 50.0)), Some((1e9, 50.0))]);
    let across = path(&[Some((0.0, 50.0)), Some((100.0, 50.0))]);
    let mut pixmap = Pixmap::new(SIZE, SIZE, Rgb::WHITE).unwrap();
    let mut with = |line: &Path, count: usize, dashes: Vec<f64>| {
        let parts = vec![Stretch { path: line, starts: true, ends: true }; count];
        let nib = Nib { dashes, ..nib(1.0) };
        let within = Within::Stroke { parts: &parts, ctm: &Transform::IDENTITY, nib: &nib };
        paint(&mut pixmap, &within, &mut Budget::new(1 << 20))
    };
    assert_eq!(with(&across, 1000, vec![0.1, 0.1]), Err(Exhausted));
    // Dashes that are not on the page are not gone through, however many they are.
    assert_eq!(with(&long, 1, vec![0.1, 0.1]), Ok(()));
    // Too fine to see: a line without gaps, at once.
    assert_eq!(with(&across, 1000, vec![0.01, 0.01]), Ok(()));
}

#[test]
fn a_shape_is_filled_and_stroked_as_one() {
    // A square with a hole, the hole running the other way; and the whole of it turned round, and mirrored.
    let outer =
        [Some((30.0, 30.0)), Some((70.0, 30.0)), Some((70.0, 70.0)), Some((30.0, 70.0)), None];
    let hole =
        [Some((40.0, 40.0)), Some((40.0, 60.0)), Some((60.0, 60.0)), Some((60.0, 40.0)), None];
    let right: Vec<_> = outer.iter().chain(&hole).copied().collect();
    let turned = |list: &[Option<(f64, f64)>]| {
        list.iter().rev().copied().flatten().map(Some).chain([None]).collect::<Vec<_>>()
    };
    let wrong: Vec<_> = turned(&outer).into_iter().chain(turned(&hole)).collect();
    let mirror = Transform::new(-1.0, 0.0, 0.0, 1.0, 100.0, 0.0);
    for places in [right, wrong] {
        for ctm in [Transform::IDENTITY, mirror] {
            let mut pixmap = Pixmap::new(SIZE, SIZE, Rgb::WHITE).unwrap();
            let path = path(&places).clockwise(&ctm);
            let within = Within::Both { path: &path, ctm: &ctm, nib: &nib(4.0) };
            paint(&mut pixmap, &within, &mut Budget::new(1 << 24)).unwrap();
            // Two wider on every side, and the hole two narrower.
            assert_near(area(&pixmap), 44.0 * 44.0 - 16.0 * 16.0);
        }
    }
    // Curves come out as they were: turned round, nothing of the picture changes.
    let mut curved = Path::new();
    curved.move_to(Point::new(20.0, 50.0));
    curved.curve_to(Point::new(25.0, 95.0), Point::new(60.0, 80.0), Point::new(80.0, 60.0));
    curved.line_to(Point::new(50.0, 10.0));
    let shown = |path: &Path| {
        let mut pixmap = Pixmap::new(SIZE, SIZE, Rgb::WHITE).unwrap();
        let paint = Paint { colour: Rgb::BLACK, ink: Ink::PLAIN, clip: &Clip::none() };
        fill(
            &mut pixmap,
            path,
            &Transform::IDENTITY,
            FillRule::NonZero,
            &paint,
            &mut Budget::new(1 << 24),
        )
        .unwrap();
        area(&pixmap)
    };
    let (one, other) =
        (curved.clone().clockwise(&Transform::IDENTITY), curved.clone().clockwise(&mirror));
    assert_ne!(one, other);
    assert_near(shown(&one), shown(&curved));
    assert_near(shown(&other), shown(&curved));
}

#[test]
fn a_clip_has_the_edge_of_a_shape() {
    let shown = |x0: f64, x1: f64, ctm: &Transform| {
        let mut budget = Budget::new(1 << 24);
        let mut rect = Path::new();
        rect.rect(x0, 20.0, x1 - x0, 10.0);
        let clip = Clip::none()
            .intersect_shape((SIZE, SIZE), &rect, ctm, FillRule::EvenOdd, &mut budget)
            .unwrap();
        let mut pixmap = Pixmap::new(SIZE, SIZE, Rgb::WHITE).unwrap();
        let mut all = Path::new();
        all.rect(0.0, 0.0, 100.0, 100.0);
        let paint = Paint { colour: Rgb::BLACK, ink: Ink::PLAIN, clip: &clip };
        fill(&mut pixmap, &all, &Transform::IDENTITY, FillRule::NonZero, &paint, &mut budget)
            .unwrap();
        area(&pixmap)
    };
    // A quarter of a pixel is a quarter, and not a whole one.
    assert_near(shown(10.25, 20.0, &Transform::IDENTITY), 97.5);
    assert_near(shown(10.0, 20.0, &Transform::IDENTITY), 100.0);
    // An edge that is off the device needs no care, and one that is nowhere shows nothing.
    assert_near(shown(-5.25, 1e9, &Transform::IDENTITY), 1000.0);
    assert_near(shown(30.0, 30.0, &Transform::IDENTITY), 0.0);
    let turned = Transform::new(0.6, 0.8, -0.8, 0.6, 50.0, 0.0);
    assert_near(shown(10.0, 20.0, &turned), 100.0);
}
