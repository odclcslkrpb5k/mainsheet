//! Paths made from paths: they cover what the thing itself covers.

use mainsheet_raster::{
    Budget, Cap, Clip, Dash, FillRule, Ink, Join, Paint, Path, Pixmap, Point, Rgb, Segment,
    StrokeStyle, Transform, contains, flattened, intersection, stroked,
};
use proptest::prelude::*;

/// An allowance that nothing here uses up, but for the tests that say so.
const PLENTY: u64 = 1 << 40;
/// A page of this many dots, twelve to a pixel, as 1200 dpi are to a screen's 100.
const SIDE: f64 = 960.0;
const DOTS: f64 = 12.0;

fn point() -> impl Strategy<Value = Point> {
    (-100.0..SIDE + 100.0, -100.0..SIDE + 100.0).prop_map(|(x, y)| Point::new(x, y))
}

fn path() -> impl Strategy<Value = Path> {
    let outline = (
        point(),
        proptest::collection::vec((point(), point(), point(), any::<bool>()), 1..5),
        any::<bool>(),
    );
    proptest::collection::vec(outline, 1..3).prop_map(|outlines| {
        let mut path = Path::new();
        for (start, segments, closed) in outlines {
            path.move_to(start);
            for (a, b, c, curved) in segments {
                if curved {
                    path.curve_to(a, b, c);
                } else {
                    path.line_to(a);
                }
            }
            if closed {
                path.close();
            }
        }
        path
    })
}

fn rule() -> impl Strategy<Value = FillRule> {
    prop_oneof![Just(FillRule::NonZero), Just(FillRule::EvenOdd)]
}

/// How far `p` is from the nearest line of `path`.
fn distance(path: &Path, p: Point) -> f64 {
    let mut nearest = f64::INFINITY;
    let (mut start, mut last) = (Point::default(), Point::default());
    let mut line = |a: Point, b: Point| {
        let along = b - a;
        let t = (p - a).dot(along) / along.dot(along).max(1e-9);
        nearest = nearest.min((a + along * t.clamp(0.0, 1.0) - p).length());
    };
    for segment in path.segments() {
        match *segment {
            Segment::MoveTo(q) => {
                line(last, start);
                (start, last) = (q, q);
            }
            Segment::LineTo(q) | Segment::CurveTo(_, _, q) => {
                line(last, q);
                last = q;
            }
            Segment::Close => line(last, start),
        }
    }
    line(last, start);
    nearest
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 400, ..ProptestConfig::default() })]

    /// A point is in the intersection if it is in each of the paths; but for those next to an edge.
    #[test]
    fn an_intersection_is_what_all_have(
        paths in proptest::collection::vec((path(), rule()), 1..4),
        points in proptest::collection::vec(point(), 40),
    ) {
        let mut budget = Budget::new(PLENTY);
        let all: Vec<(&Path, FillRule)> = paths.iter().map(|(p, r)| (p, *r)).collect();
        let both = intersection(&all, 1.0, &mut budget).unwrap();
        for p in points {
            let flat: Vec<Path> = paths.iter().map(|(q, _)| flattened(q, 1.0, &mut budget).unwrap()).collect();
            if flat.iter().any(|q| distance(q, p) < 0.01) {
                continue;
            }
            let expected = all.iter().all(|(q, r)| contains(q, *r, p, 1.0, &mut budget).unwrap());
            for rule in [FillRule::NonZero, FillRule::EvenOdd] {
                prop_assert_eq!(contains(&both, rule, p, 1.0, &mut budget).unwrap(), expected, "{:?}", p);
            }
        }
    }

    /// The outline of a stroke, filled, is the stroke.
    #[test]
    fn a_stroke_and_its_outline_look_the_same(
        path in path(), width in 0.0f64..12.0, cap in 0usize..3, join in 0usize..3, dashed in any::<bool>(),
        (a, c, d) in (4.0f64..20.0, -9.0f64..9.0, 4.0f64..20.0),
    ) {
        let style = StrokeStyle {
            width,
            cap: [Cap::Butt, Cap::Round, Cap::Square][cap],
            join: [Join::Miter, Join::Round, Join::Bevel][join],
            miter_limit: 5.0,
            dash: dashed.then(|| Dash { array: vec![9.0, 4.0], phase: 3.0 }),
        };
        let ctm = Transform::new(a, 0.0, c, d, 0.0, 0.0);
        let back = ctm.invert().unwrap();
        let mut user = Path::new();
        for segment in path.segments() {
            match *segment {
                Segment::MoveTo(p) => user.move_to(back.apply(p)),
                Segment::LineTo(p) => user.line_to(back.apply(p)),
                Segment::CurveTo(p, q, r) => user.curve_to(back.apply(p), back.apply(q), back.apply(r)),
                Segment::Close => user.close(),
            }
        }
        let mut budget = Budget::new(PLENTY);
        let to_pixels = Transform::new(1.0 / DOTS, 0.0, 0.0, 1.0 / DOTS, 0.0, 0.0);
        let clip = Clip::none();
        let paint = Paint { colour: Rgb::BLACK, ink: Ink::PLAIN, clip: &clip };
        let mut line = Pixmap::new(80, 80, Rgb::WHITE).unwrap();
        mainsheet_raster::stroke(&mut line, &user, &ctm.then(&to_pixels), &style, &paint, &mut budget).unwrap();
        let outline = stroked(&user, &ctm, &style, DOTS, &mut budget).unwrap();
        let mut area = Pixmap::new(80, 80, Rgb::WHITE).unwrap();
        mainsheet_raster::fill(&mut area, &outline, &to_pixels, FillRule::NonZero, &paint, &mut budget).unwrap();
        let far = line.data().iter().zip(area.data()).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        prop_assert_eq!(far, 0);
    }
}

/// Two rectangles make one rectangle, however many edges lie on each other, and nothing makes nothing.
#[test]
fn rectangles_make_a_rectangle() {
    let rect = |x: f64, y: f64, w: f64, h: f64| {
        let mut path = Path::new();
        path.rect(x, y, w, h);
        path
    };
    let mut budget = Budget::new(PLENTY);
    let (a, b, apart) =
        (rect(0.0, 0.0, 10.0, 10.0), rect(5.0, -5.0, 5.0, 10.0), rect(50.0, 0.0, 5.0, 5.0));
    let nonzero = FillRule::NonZero;
    let both = intersection(&[(&a, nonzero), (&b, FillRule::EvenOdd)], 1.0, &mut budget).unwrap();
    assert_eq!(both, rect(5.0, 0.0, 5.0, 5.0));
    assert!(
        intersection(&[(&a, nonzero), (&apart, nonzero)], 1.0, &mut budget).unwrap().is_empty()
    );
    assert!(
        intersection(&[(&a, nonzero), (&Path::new(), nonzero)], 1.0, &mut budget)
            .unwrap()
            .is_empty()
    );
    let mut nowhere = a.clone();
    nowhere.line_to(Point::new(f64::NAN, 0.0));
    assert!(intersection(&[(&nowhere, nonzero)], 1.0, &mut budget).unwrap().is_empty());
}

/// Work is paid for: a path that crosses itself everywhere stops when the budget is used up.
#[test]
fn work_is_paid_for() {
    let mut star = Path::new();
    star.move_to(Point::new(0.0, 0.0));
    for n in 0..20_000 {
        let n = f64::from(n);
        star.line_to(Point::new((n * 7919.0) % 1000.0, (n * 104_729.0) % 997.0));
    }
    let mut budget = Budget::new(1 << 24);
    let paths = [(&star, FillRule::EvenOdd), (&star, FillRule::NonZero)];
    assert!(intersection(&paths, 1.0, &mut budget).is_err());
    assert_eq!(budget.remaining(), 0);
    let style =
        StrokeStyle { cap: Cap::Round, join: Join::Round, width: 90.0, ..StrokeStyle::default() };
    let mut budget = Budget::new(1 << 20);
    assert!(stroked(&star, &Transform::IDENTITY, &style, 1.0, &mut budget).is_err());
    assert!(flattened(&star, 1.0, &mut Budget::new(1000)).is_err());
}

/// What comes out has a most, whatever work is left: a dashed line across a large sheet would be gigabytes.
#[test]
fn a_result_does_not_grow_without_end() {
    let mut line = Path::new();
    line.move_to(Point::new(0.0, 0.0));
    line.line_to(Point::new(1e6, 1e6));
    let dash = Some(Dash { array: vec![1.0], phase: 0.0 });
    let style = StrokeStyle { dash, ..StrokeStyle::default() };
    let mut budget = Budget::new(PLENTY);
    assert!(stroked(&line, &Transform::IDENTITY, &style, 1.0, &mut budget).is_err());
    let mut curves = line.clone();
    for _ in 0..1000 {
        curves.curve_to(Point::new(1e8, 0.0), Point::new(0.0, 1e8), Point::new(0.0, 0.0));
    }
    assert!(flattened(&curves, 1.0, &mut budget).is_err());
    assert!(budget.remaining() > PLENTY / 2, "it was not the work");
}
