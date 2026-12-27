//! Pages read back: by the reader that will draw them, and as text.

use std::rc::Rc;

use mainsheet_color::cmyk_to_rgb;
use mainsheet_pdf_interp::{Options, render_page};
use mainsheet_pdf_syntax::{Document, Limits};
use mainsheet_ps_page::{
    Clip, ClipStep, Colour, Counted, Drawing, Full, Glyph, GlyphId, Ink, Ledger, Page, Paper, Pen,
    Picture, Samples, Sheet, Turn,
};
use mainsheet_raster::{
    Budget, Cap, Clip as Seen, Dash, FillRule, Ink as Mode, Join, Paint, Path, Pixmap, Point, Rgb,
    StrokeStyle, Transform,
};
use proptest::prelude::*;

/// Paper with room for so many bytes.
#[derive(Debug)]
struct Sheets(Vec<u8>, usize);

impl Paper for Sheets {
    fn put(&mut self, bytes: &[u8]) -> bool {
        let fits = self.0.len() + bytes.len() <= self.1;
        if fits {
            self.0.extend_from_slice(bytes);
        }
        fits
    }
    fn room(&self) -> u64 {
        u64::try_from(self.1 - self.0.len()).unwrap_or(0)
    }
    fn cut(&mut self, length: u64) {
        self.0.truncate(usize::try_from(length).unwrap_or(0));
    }
}

/// Far more than any page here takes.
const PLENTY: usize = 64 << 20;
/// A small page, 100 by 80 points: that many pixels at 72 dpi.
const SIZE: (u32, u32) = (100, 80);
const SHEET: Sheet = Sheet { area: [0.0, 0.0, 100.0, 80.0], turn: Turn::None };

fn page() -> Page<Sheets> {
    Page::new(Sheets(Vec::new(), PLENTY))
}

fn text(page: &Page<Sheets>) -> String {
    String::from_utf8_lossy(&page.paper().0).into_owned()
}

#[expect(clippy::unwrap_used, reason = "a page that cannot be read fails the test")]
fn drawn(page: &mut Page<Sheets>, sheet: &Sheet) -> Pixmap {
    let length = page.finish(sheet).unwrap();
    let bytes = &page.paper().0;
    assert_eq!(u64::try_from(bytes.len()).unwrap(), length);
    let doc = Document::open(bytes, Limits::default()).unwrap();
    let pages = doc.pages().unwrap();
    assert_eq!(pages.len(), 1);
    let options = Options { dpi: 72.0, ..Options::default() };
    let rendered = render_page(&doc, pages.first().unwrap(), &options).unwrap();
    assert!(rendered.features.is_empty(), "{:?}", rendered.features);
    rendered.pixmap
}

fn square(x: f64, y: f64, side: f64) -> Path {
    let mut path = Path::new();
    path.rect(x, y, side, side);
    path
}

#[expect(clippy::unwrap_used, reason = "the ledger has room for all paths there are")]
fn step(path: Path, even_odd: bool) -> Rc<ClipStep> {
    let path = Rc::new(Counted::new(path, &Ledger::new(usize::MAX)).unwrap());
    Rc::new(ClipStep { path, even_odd })
}

/// One thing painted, with all it is painted with.
#[derive(Debug, Clone)]
struct Op {
    path: Path,
    /// Which of the clips.
    clip: usize,
    colour: Colour,
    even_odd: bool,
    /// A line and its matrix, or an area.
    pen: Option<(Pen, Transform)>,
    /// Or some letters in a row: which, their size, and how much further apart than their widths say.
    text: Option<(Vec<usize>, f64, f64)>,
}

/// Dots. Odd ones: a pixel's edge lies on none of them (at 72 dpi one in fifty does), so that it is not up to the last
/// bit of a sum which pixels a clip takes in.
fn dot() -> impl Strategy<Value = f64> {
    (-200i32..950).prop_map(|v| f64::from(v * 2 + 1))
}

fn point() -> impl Strategy<Value = Point> {
    (dot(), dot()).prop_map(|(x, y)| Point::new(x, y))
}

fn path() -> impl Strategy<Value = Path> {
    let outline = (
        proptest::collection::vec((point(), point(), point(), any::<bool>()), 1..5),
        any::<bool>(),
    );
    proptest::collection::vec(outline, 1..3).prop_map(|outlines| {
        let mut path = Path::new();
        for (segments, closed) in outlines {
            for (n, (a, b, c, curved)) in segments.into_iter().enumerate() {
                if n == 0 {
                    path.move_to(a);
                }
                if curved {
                    path.curve_to(a, b, c);
                } else {
                    path.line_to(b);
                }
            }
            if closed {
                path.close();
            }
        }
        path
    })
}

fn colour() -> impl Strategy<Value = Colour> {
    // Eighths, which all the forms a colour goes through hold exactly; and few, so that some come twice in a row.
    let part = || (0u8..=8).prop_map(|v| f32::from(v) / 8.0);
    prop_oneof![
        part().prop_map(Colour::Gray),
        [part(), part(), part()].prop_map(Colour::Rgb),
        [part(), part(), part(), part()].prop_map(Colour::Cmyk),
    ]
}

fn pen() -> impl Strategy<Value = (Pen, Transform)> {
    let matrix = prop_oneof![
        (1i32..40).prop_map(|s| Transform::new(f64::from(s), 0.0, 0.0, f64::from(s), 7.0, 3.0)),
        (1i32..40, 1i32..40, -20i32..20).prop_map(|(a, d, c)| Transform::new(
            f64::from(a),
            0.0,
            f64::from(c),
            -f64::from(d),
            500.0,
            9.0
        )),
    ];
    let dash = proptest::collection::vec(1u8..20, 0..3);
    (0u8..12, 0u8..3, 0u8..3, 1u8..12, dash, 0u8..9, matrix).prop_map(
        |(width, cap, join, miter, dash, phase, m)| {
            let dash = Rc::new(dash.into_iter().map(f64::from).collect());
            let (width, miter, phase) = (f64::from(width), f64::from(miter), f64::from(phase));
            (Pen { width, cap, join, miter, dash, phase }, m)
        },
    )
}

fn op() -> impl Strategy<Value = Op> {
    let text = (
        proptest::collection::vec(0usize..3, 1..6),
        0.05f64..0.5,
        prop_oneof![Just(0.0), -200.0f64..200.0],
    );
    (
        path(),
        0usize..5,
        colour(),
        any::<bool>(),
        proptest::option::of(pen()),
        proptest::option::of(text),
    )
        .prop_map(|(path, clip, colour, even_odd, pen, text)| Op {
            path,
            clip,
            colour,
            even_odd,
            pen,
            text,
        })
}

fn rule(even_odd: bool) -> FillRule {
    if even_odd { FillRule::EvenOdd } else { FillRule::NonZero }
}

fn rgb(colour: Colour) -> Rgb {
    let byte = |v: f32| (0..=u8::MAX).find(|b| f32::from(*b) + 0.5 > v * 255.0).unwrap_or(u8::MAX);
    match colour {
        Colour::Gray(v) => Rgb([byte(v); 3]),
        Colour::Rgb(v) => Rgb(v.map(byte)),
        Colour::Pattern { .. } => Rgb::BLACK,
        Colour::Cmyk([c, m, y, k]) => Rgb(cmyk_to_rgb(c.into(), m.into(), y.into(), k.into())),
    }
}

/// Dots to pixels at 72 dpi, whose rows go down.
fn device() -> Transform {
    Transform::new(0.06, 0.0, 0.0, -0.06, 0.0, f64::from(SIZE.1))
}

/// What `op` looks like, worked out from nothing but itself.
#[expect(clippy::unwrap_used, reason = "the allowance is more than anything here takes")]
fn paint(pixmap: &mut Pixmap, op: &Op, clips: &[Clip]) {
    let mut budget = Budget::new(1 << 40);
    let mut seen = Seen::none();
    for step in clips.get(op.clip).unwrap().iter() {
        let rule = rule(step.even_odd);
        seen = seen
            .intersect_path(SIZE.0, SIZE.1, step.path.path(), &device(), rule, &mut budget)
            .unwrap();
    }
    let paint = Paint { colour: rgb(op.colour), ink: Mode::PLAIN, clip: &seen };
    if op.text.is_some() {
        for (letter, matrix) in letters_of(op) {
            let whole = matrix.then(&device());
            let path = letter_path(letter);
            mainsheet_raster::fill(pixmap, &path, &whole, FillRule::NonZero, &paint, &mut budget)
                .unwrap();
        }
        return;
    }
    let Some((pen, matrix)) = &op.pen else {
        return mainsheet_raster::fill(
            pixmap,
            &op.path,
            &device(),
            rule(op.even_odd),
            &paint,
            &mut budget,
        )
        .unwrap();
    };
    let inverse = matrix.invert().unwrap();
    let mut path = Path::new();
    for segment in op.path.segments() {
        use mainsheet_raster::Segment::{Close, CurveTo, LineTo, MoveTo};
        match *segment {
            MoveTo(p) => path.move_to(inverse.apply(p)),
            LineTo(p) => path.line_to(inverse.apply(p)),
            CurveTo(a, b, c) => path.curve_to(inverse.apply(a), inverse.apply(b), inverse.apply(c)),
            Close => path.close(),
        }
    }
    let style = StrokeStyle {
        width: pen.width,
        cap: [Cap::Butt, Cap::Round, Cap::Square].into_iter().nth(pen.cap.into()).unwrap(),
        join: [Join::Miter, Join::Round, Join::Bevel].into_iter().nth(pen.join.into()).unwrap(),
        miter_limit: pen.miter,
        dash: Some(Dash { array: pen.dash.to_vec(), phase: pen.phase }),
    };
    mainsheet_raster::stroke(pixmap, &path, &matrix.then(&device()), &style, &paint, &mut budget)
        .unwrap();
}

/// Clips that go on from each other, that part, and that let nothing through.
fn clips(a: Path, b: Path, c: Path) -> Vec<Clip> {
    let (a, b, c) = (step(a, false), step(b, true), step(c, false));
    vec![
        Clip::default(),
        Rc::new(vec![Rc::clone(&a)]),
        Rc::new(vec![Rc::clone(&a), b]),
        Rc::new(vec![a, c]),
        Rc::new(vec![step(Path::new(), false)]),
    ]
}

/// How far a letter of the test goes, in thousandths of its size.
const ADVANCE: f64 = 600.0;

/// A letter: a square, a triangle or a ring with a hole.
fn letter_path(letter: usize) -> Path {
    let mut path = Path::new();
    match letter {
        0 => path.rect(50.0, 0.0, 500.0, 500.0),
        1 => {
            path.move_to(Point::new(0.0, 0.0));
            path.line_to(Point::new(550.0, 20.0));
            path.curve_to(
                Point::new(500.0, 700.0),
                Point::new(300.0, 900.0),
                Point::new(200.0, 600.0),
            );
            path.close();
        }
        _ => {
            path.rect(50.0, -200.0, 500.0, 800.0);
            path.rect(450.0, -100.0, -300.0, 600.0);
        }
    }
    path
}

/// The letters of `op` and where each goes: upright, or turned by the points of its path.
fn letters_of(op: &Op) -> Vec<(usize, Transform)> {
    let Some((letters, size, apart)) = &op.text else { return Vec::new() };
    let start = op.path.current().unwrap_or_default();
    let (sin, cos) = if op.even_odd { (0.6, 0.8) } else { (0.0, 1.0) };
    let mut along = 0.0;
    let mut all = Vec::new();
    for letter in letters {
        let (x, y) = (start.x + cos * along, start.y + sin * along);
        all.push((*letter, Transform::new(size * cos, size * sin, -size * sin, size * cos, x, y)));
        along += (ADVANCE + apart) * size;
    }
    all
}

/// A byte of a pixel may differ by this much: places are written to a hundredth of a dot, 0.0006 of a pixel, on each of
/// the edges in it; and letters stand within a quarter of a dot, 0.015 of a pixel.
const NEAR: u8 = 10;

/// Bytes that may differ by more for each dashed curve: a dash that ends just before or just behind a corner of the
/// flattened curve ends in one direction or the other, and a curve has dozens of dashes. 32 pixels; the page has 8,000.
const SLIVERS: usize = 32 * 3;

fn is_dashed_curve(op: &Op) -> bool {
    let curved =
        op.path.segments().iter().any(|s| matches!(s, mainsheet_raster::Segment::CurveTo(..)));
    curved && op.pen.as_ref().is_some_and(|(pen, _)| !pen.dash.is_empty())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    /// Whatever was painted before, and with whatever: a page is what each operation by itself says.
    #[test]
    fn nothing_is_painted_with_a_stale_state(
        ops in proptest::collection::vec(op(), 1..12),
        (a, b, c) in (path(), path(), path()),
    ) {
        let clips = clips(a, b, c);
        let mut page = page();
        let mut expected = Pixmap::new(SIZE.0, SIZE.1, Rgb::WHITE).unwrap();
        for op in &ops {
            let ink = Ink { colour: op.colour, clip: &clips[op.clip] };
            match &op.pen {
                _ if op.text.is_some() => {
                    for (letter, matrix) in letters_of(op) {
                        let glyph = Glyph {
                            drawing: Drawing::Outline(letter_path(letter)),
                            advance: ADVANCE,
                            text: Some('x'),
                        };
                        let id = GlyphId { font: 7, glyph: u32::try_from(letter).unwrap() };
                        page.show(id, &glyph, 1000.0, &matrix, ink);
                    }
                }
                Some((pen, matrix)) => page.stroke(&op.path, pen, matrix, ink),
                None => page.fill(&op.path, op.even_odd, ink),
            }
            paint(&mut expected, op, &clips);
        }
        let got = drawn(&mut page, &SHEET);
        prop_assert_eq!((got.width(), got.height()), SIZE);
        let far = got.data().iter().zip(expected.data()).filter(|(a, b)| a.abs_diff(**b) > NEAR).count();
        let knife_edges = ops.iter().filter(|op| is_dashed_curve(op)).count() * SLIVERS;
        prop_assert!(far <= knife_edges, "{} bytes: {}", far, text(&page));
    }
}

/// Only what differs is written; to widen the clip the state is begun anew.
#[test]
fn the_differences_are_written() {
    let mut page = page();
    let (all, narrow) = (Clip::default(), Rc::new(vec![step(square(1.0, 1.0, 9.0), false)]));
    let gray = Colour::Gray(0.5);
    page.fill(&square(0.0, 0.0, 2.0), false, Ink { colour: gray, clip: &all });
    page.fill(&square(0.0, 0.0, 2.0), true, Ink { colour: gray, clip: &narrow });
    assert_eq!(page.clip_cost(&narrow), 0);
    assert_eq!(page.clip_cost(&all), 0);
    page.fill(&square(0.0, 0.0, 2.0), false, Ink { colour: gray, clip: &all });
    assert_eq!(page.clip_cost(&narrow), 6, "five segments and the clip itself");
    page.finish(&SHEET).unwrap();
    let shape = |x: u8, far: u8| format!("{x} {x} m\n{far} {x} l\n{far} {far} l\n{x} {far} l\nh\n");
    let square = shape(0, 2);
    let clip = shape(1, 10);
    let expected = format!(
        "stream\n0.06 0 0 0.06 0 0 cm\nq\n0.5 g\n{square}f\n{clip}W n\n{square}f*\nQ q\n0.5 g\n{square}f\nQ\n\nendstream"
    );
    assert!(text(&page).contains(&expected), "{}", text(&page));
}

/// Numbers have no exponent, however small or large, and what is not a number is not on the page.
#[test]
fn numbers_are_plain() {
    let mut page = page();
    let clip = Clip::default();
    let ink = Ink { colour: Colour::Rgb([1e-9, f32::NAN, 7.0]), clip: &clip };
    let mut path = Path::new();
    path.move_to(Point::new(1e-7, -1e-7));
    path.line_to(Point::new(1e300, -1e300));
    path.line_to(Point::new(-0.005, 1_234.565_1));
    page.fill(&path, false, ink);
    path.line_to(Point::new(f64::INFINITY, 0.0));
    page.fill(&path, true, ink);
    let turned = Transform::new(1.0, 1e-9, -1e-9, 3.0, 0.0, 0.0);
    page.stroke(&square(5.0, 5.0, 5.0), &Pen::default(), &turned, ink);
    page.finish(&SHEET).unwrap();
    let text = text(&page);
    assert!(
        text.contains("0 0 1 rg\n0 0 m\n1000000000 -1000000000 l\n-0.01 1234.57 l\nf\n"),
        "{text}"
    );
    assert!(!text.contains("f*"), "a path with a point nowhere is not drawn: {text}");
    let drawing = text.split("stream").nth(1).unwrap();
    assert!(
        !drawing.contains("NaN") && !drawing.contains("inf") && !drawing.contains("e-"),
        "{drawing}"
    );
}

/// Under a matrix that flattens everything a stroke draws nothing, but it was painted.
#[test]
fn a_stroke_without_an_inverse_is_nothing() {
    let mut page = page();
    let clip = Clip::default();
    let ink = Ink { colour: Colour::Gray(0.0), clip: &clip };
    for flat in [[0.0; 4], [1.0, 2.0, 2.0, 4.0], [f64::NAN, 0.0, 0.0, 1.0]] {
        let [a, b, c, d] = flat;
        assert!(!page.has_marks());
        page.stroke(
            &square(100.0, 100.0, 500.0),
            &Pen::default(),
            &Transform::new(a, b, c, d, 0.0, 0.0),
            ink,
        );
        assert!(page.has_marks());
        let blank = drawn(&mut page, &SHEET);
        assert!(blank.data().iter().all(|b| *b == u8::MAX));
        page.begin();
    }
}

/// A path longer than a part of the page is still one path, and what is collected stays small.
#[test]
fn a_long_path_goes_out_in_parts() {
    let mut page = page();
    let clip = Clip::default();
    // A comb of 40,000 teeth between two bars, about a megabyte: solid when it is one path.
    let mut path = Path::new();
    path.move_to(Point::new(0.0, 0.0));
    for tooth in 0..40_000 {
        let x = f64::from(tooth) / 40.0;
        path.line_to(Point::new(x, 1000.0));
        path.line_to(Point::new(x, 500.0));
    }
    path.line_to(Point::new(1000.0, 0.0));
    page.fill(&path, false, Ink { colour: Colour::Gray(0.0), clip: &clip });
    let pixmap = drawn(&mut page, &SHEET);
    assert_eq!(pixmap.pixel(30, 65), Some(Rgb::BLACK), "in the solid lower half");
    assert_eq!(pixmap.pixel(80, 65), Some(Rgb::WHITE));
    let parts = text(&page).matches("/Length").count();
    assert!((3..10).contains(&parts), "{parts}");
}

/// The page lies where its area says, and is turned.
#[test]
fn a_page_has_a_place_and_a_turn() {
    let clip = Clip::default();
    let ink = Ink { colour: Colour::Gray(0.0), clip: &clip };
    // A square of 10 points in the lower left corner of an area that does not begin at nothing.
    let area = [-20.0, 30.5, 80.0, 90.5];
    for (turn, size, corner) in [
        (Turn::None, (100, 60), (5, 55)),
        (Turn::Quarter, (60, 100), (5, 5)),
        (Turn::Half, (100, 60), (95, 5)),
        (Turn::ThreeQuarters, (60, 100), (55, 95)),
    ] {
        let mut page = page();
        page.fill(&square(-20.0 / 0.06, 30.5 / 0.06, 10.0 / 0.06), false, ink);
        let pixmap = drawn(&mut page, &Sheet { area, turn });
        assert_eq!((pixmap.width(), pixmap.height()), size);
        assert_eq!(pixmap.pixel(corner.0, corner.1), Some(Rgb::BLACK), "{turn:?}");
        let dark = pixmap.data().chunks(3).filter(|p| p[0] < 128).count();
        assert_eq!(dark, 100, "{turn:?}");
    }
}

/// When there is no room the page says so, and is a page all the same, with what found room before; and the next one
/// begins empty.
#[test]
fn a_full_page_is_still_a_page() {
    let clip = Clip::default();
    let ink = Ink { colour: Colour::Gray(0.0), clip: &clip };
    // Room for some of the parts of 256 KiB and what ends a page; and for less than that.
    for room in [1_500, 300_000, 700_000, 1_000_000] {
        let mut page = Page::new(Sheets(Vec::new(), room));
        page.fill(&square(0.0, 0.0, 1000.0), false, ink);
        for n in 0..60_000 {
            page.fill(&square(f64::from(n % 700), 50.0, 5.0), false, ink);
            if page.is_full() {
                break;
            }
        }
        assert!(page.is_full(), "{room}");
        // It would find room, but what should lie beneath it is missing.
        page.fill(&square(1200.0, 1000.0, 200.0), false, ink);
        let pixmap = drawn(&mut page, &SHEET);
        let corner = pixmap.pixel(30, 30);
        assert_eq!(corner == Some(Rgb::BLACK), room > 1_500, "{room}");
        assert_eq!(pixmap.pixel(78, 14), Some(Rgb::WHITE), "{room}");
        page.begin();
        assert!(!page.is_full() && !page.has_marks());
    }
    let mut none = Page::new(Sheets(Vec::new(), 200));
    assert_eq!(none.finish(&SHEET), Err(Full));
}

/// A page can be finished, and its drawing go on on the next one.
#[test]
fn a_drawing_goes_on() {
    let narrow: Clip = Rc::new(vec![step(square(0.0, 0.0, 500.0), false)]);
    let ink = Ink { colour: Colour::Rgb([1.0, 0.0, 0.0]), clip: &narrow };
    let mut page = page();
    page.fill(&square(0.0, 0.0, 200.0), false, ink);
    let first = drawn(&mut page, &SHEET);
    page.go_on();
    assert!(page.has_marks());
    page.fill(&square(400.0, 400.0, 900.0), false, ink);
    let second = drawn(&mut page, &SHEET);
    // Twelve pixels to 200 dots; the page is 80 high.
    let red = |p: &Pixmap, x, y| p.pixel(x, y) == Some(Rgb([255, 0, 0]));
    assert!(red(&first, 5, 75) && !red(&first, 27, 53));
    assert!(
        red(&second, 5, 75) && red(&second, 27, 53) && !red(&second, 40, 40),
        "clipped as before"
    );
}

/// All paths count together, and one that is let go counts no more.
#[test]
fn paths_are_counted_while_they_are_held() {
    // A rectangle has five segments.
    let ledger = Ledger::new(12);
    let mut one = Counted::new(square(0.0, 0.0, 1.0), &ledger).unwrap();
    let two = Counted::new(square(0.0, 0.0, 1.0), &ledger).unwrap();
    assert_eq!(ledger.used(), 10);
    assert_eq!(Counted::new(square(0.0, 0.0, 1.0), &ledger).err(), Some(Full));
    assert_eq!(ledger.used(), 10);
    one.change(|p| p.line_to(Point::new(9.0, 9.0))).unwrap();
    assert_eq!(ledger.used(), 12, "a line after a closed subpath begins another");
    assert_eq!(one.change(|p| p.line_to(Point::new(9.0, 9.0))), Err(Full));
    assert!(Counted::new(Path::new(), &ledger).is_ok(), "an empty one is no more");
    drop(two);
    assert_eq!(ledger.used(), 8);
    assert_eq!(one.path().len(), 8);
}

/// A phase that lies where a dash ends begins no dash there, whatever the scale.
#[test]
fn a_dash_begins_where_the_program_says() {
    let clip = Clip::default();
    let ink = Ink { colour: Colour::Gray(0.0), clip: &clip };
    for (dash, phase, written) in [
        (vec![0.1], 0.1, "[1.3408203125 ] 1.3408203125 d"),
        (vec![2.0], 6.0, "[26.8154296875 ] 26.8154296875 d"),
        (vec![2.0, 1.0], -1.0, "[26.8154296875 13.4072265625 ] 67.0380859375 d"),
        (vec![2.0, 1.0], 2.5, "[26.8154296875 13.4072265625 ] 33.51953125 d"),
        (vec![0.0, 0.0], 1.0, "[] 0 d"),
        (vec![1.0, -1.0, 5.0], 0.0, "[] 0 d"),
        (vec![f64::NAN], 0.0, "[] 0 d"),
        (vec![1e30], 0.0, "[1000000 ] 0 d"),
    ] {
        let mut page = page();
        let pen = Pen { dash: Rc::new(dash.clone()), phase, ..Pen::default() };
        // No round number, as a scale on the program's part gives.
        let scale = 13.4077;
        page.stroke(
            &square(5.0, 5.0, 50.0),
            &pen,
            &Transform::new(scale, 0.0, 0.0, scale, 0.0, 0.0),
            ink,
        );
        page.finish(&SHEET).unwrap();
        assert!(text(&page).contains(written), "{dash:?} {phase}: {}", text(&page));
    }
}

fn letter(n: usize, text: char) -> Glyph {
    Glyph { drawing: Drawing::Outline(letter_path(n)), advance: ADVANCE, text: Some(text) }
}

/// Letters that follow each other are one line, and what is between them is said there.
#[test]
fn a_line_of_text_is_a_line() {
    let clip = Clip::default();
    let ink = Ink { colour: Colour::Gray(0.0), clip: &clip };
    let mut page = page();
    let (a, b) = (letter(0, 'a'), letter(1, 'b'));
    let mut show = |glyph: &Glyph, n: u32, x: f64, y: f64| {
        let at = Transform::new(0.2, 0.0, 0.0, 0.2, x, y);
        page.show(GlyphId { font: 1, glyph: n }, glyph, 1000.0, &at, ink);
    };
    show(&a, 10, 100.0, 50.0);
    show(&b, 11, 220.0, 50.0);
    // Forty units closer; a new line; and nothing for the same letter in the same place twice but the letter.
    show(&a, 10, 332.0, 50.0);
    show(&a, 10, 100.0, 20.0);
    page.finish(&SHEET).unwrap();
    let text = text(&page);
    let expected = "0 g\nBT\n/F0 1 Tf\n200 0 0 200 100 50 Tm\n[<0001>40 <00>]TJ\n200 0 0 200 100 20 Tm\n[<00>]TJ\nET\nQ\n";
    assert!(text.contains(expected), "{text}");
    assert_eq!(text.matches(" d1\n").count(), 2, "each letter is written once");
    assert!(text.contains("/Widths [600 600 ]") && text.contains("<00> <0061>\n<01> <0062>\n"));
}

/// More letters than a font of a page has codes, over several pages: each page has those it shows.
#[test]
fn a_page_has_as_many_fonts_as_it_needs() {
    let clip = Clip::default();
    let ink = Ink { colour: Colour::Gray(0.0), clip: &clip };
    let mut page = page();
    let glyph = letter(0, 'a');
    for count in [600u32, 3] {
        page.begin();
        for n in 0..count {
            let at = Transform::new(
                0.02,
                0.0,
                0.0,
                0.02,
                f64::from(n % 60) * 20.0,
                f64::from(n / 60) * 30.0,
            );
            page.show(GlyphId { font: 1, glyph: n }, &glyph, 1000.0, &at, ink);
        }
        let pixmap = drawn(&mut page, &SHEET);
        // The last letter's square, at 1181 to 1190 dots of the tenth row, or on the first page of three at 41.
        let last = f64::from((count - 1) % 60) * 20.0 + 6.0;
        let at = pixmap.pixel(if last > 1000.0 { 71 } else { 2 }, if count > 60 { 63 } else { 79 });
        assert_ne!(at, Some(Rgb::WHITE), "{count}");
        let text = text(&page);
        assert_eq!(
            u32::try_from(text.matches("/Subtype /Type3").count()).unwrap(),
            count.div_ceil(256)
        );
        assert_eq!(u32::try_from(text.matches(" d1\n").count()).unwrap(), count);
    }
}

/// A glyph is drawn once, with strokes and clips and other glyphs in it, and shown wherever, on any page.
#[test]
fn a_drawn_glyph_is_whole_in_itself() {
    let (clip, narrow) = (Clip::default(), Rc::new(vec![step(square(0.0, 0.0, 300.0), false)]));
    let red = Colour::Rgb([1.0, 0.0, 0.0]);
    let mut page = page();
    page.begin_glyph();
    assert!(page.is_in_glyph());
    // Its colour is the text's, whatever it says; half of the square is clipped away.
    page.fill(&square(0.0, 0.0, 600.0), false, Ink { colour: Colour::Gray(0.5), clip: &narrow });
    page.show(
        GlyphId { font: 9, glyph: 0 },
        &letter(0, 'a'),
        1000.0,
        &Transform::new(0.2, 0.0, 0.0, 0.2, 400.0, 400.0),
        Ink { colour: Colour::Gray(0.5), clip: &clip },
    );
    let drawing = Drawing::Operators(page.end_glyph());
    assert!(!page.has_marks() && !page.is_in_glyph());
    let glyph = Glyph { drawing, advance: 600.0, text: None };
    for _ in 0..2 {
        page.begin();
        let at = Transform::new(1.0, 0.0, 0.0, 1.0, 100.0, 100.0);
        page.show(
            GlyphId { font: 1, glyph: 0 },
            &glyph,
            1000.0,
            &at,
            Ink { colour: red, clip: &clip },
        );
        let pixmap = drawn(&mut page, &SHEET);
        // 100 to 400 dots are the pixels 6 to 24, from below; the letter in it lies at 510 to 610, 30 to 36.
        let seen = |x: u32, y: u32| pixmap.pixel(x, 79 - y);
        assert_eq!(
            [seen(10, 10), seen(28, 10), seen(33, 33)],
            [Some(Rgb([255, 0, 0])), Some(Rgb::WHITE), Some(Rgb([255, 0, 0]))]
        );
    }
    page.begin_glyph();
    assert!(page.end_glyph().is_empty(), "nothing was drawn");
}

/// An image is as long as it says, whatever comes: more is passed over, and less is filled up with what shows nothing.
#[test]
fn an_image_is_as_long_as_it_says() {
    let clip = Clip::default();
    let ink = Ink { colour: Colour::Rgb([1.0, 0.0, 0.0]), clip: &clip };
    // Two by two pixels over the whole page.
    let at = Transform::new(100.0 / 0.06, 0.0, 0.0, 80.0 / 0.06, 0.0, 0.0);
    let picture = |samples: Samples, bits: u8| Picture {
        width: 2,
        height: 2,
        bits,
        samples,
        decode: Vec::new(),
        smooth: false,
        mask: None,
        is_jpeg: false,
    };
    let (red, white, black) = (Rgb([255, 0, 0]), Rgb::WHITE, Rgb::BLACK);
    for (picture, data, corners) in [
        (picture(Samples::Gray, 8), &[0, 255, 255, 0][..], [black, white, white, black]),
        (picture(Samples::Gray, 8), &[0, 255, 255, 0, 9, 9, 9], [black, white, white, black]),
        (picture(Samples::Gray, 8), &[0], [black, white, white, white]),
        (picture(Samples::Mask { painted: true }, 1), &[0x80], [red, white, white, white]),
        (picture(Samples::Mask { painted: false }, 1), &[0x40], [red, white, white, white]),
        (
            picture(Samples::Indexed { components: 1, table: vec![255, 0] }, 1),
            &[0x40, 0x80],
            [white, black, black, white],
        ),
    ] {
        let mut page = page();
        assert!(page.begin_image(&picture, &at, ink));
        for piece in data.chunks(3) {
            page.samples(piece);
        }
        page.end_image();
        page.fill(&square(0.0, 0.0, 100.0), false, ink);
        let pixmap = drawn(&mut page, &SHEET);
        let seen = [(20, 10), (80, 10), (20, 60), (80, 60)].map(|(x, y)| pixmap.pixel(x, y));
        assert_eq!(seen, corners.map(Some), "{picture:?}");
        assert_eq!(pixmap.pixel(2, 78), Some(red), "what follows is drawn");
    }
}

/// One that the paper has no room for makes the page full, and leaves it a page.
#[test]
fn an_image_too_large_is_not_begun() {
    let clip = Clip::default();
    let ink = Ink { colour: Colour::Gray(0.0), clip: &clip };
    let mut page = Page::new(Sheets(Vec::new(), 10_000));
    page.fill(&square(0.0, 0.0, 500.0), false, ink);
    let picture = Picture {
        width: 1000,
        height: 1000,
        bits: 8,
        samples: Samples::Gray,
        decode: Vec::new(),
        smooth: false,
        mask: None,
        is_jpeg: false,
    };
    assert!(!page.begin_image(&picture, &Transform::new(9.0, 0.0, 0.0, 9.0, 0.0, 0.0), ink));
    assert!(page.is_full() && page.image_left() == 0);
    drawn(&mut page, &SHEET);
}

/// A mask of one by one is a rectangle, as thin as it is: lines are drawn so, and one of a third of a pixel is not black.
#[test]
fn a_mask_of_one_dot_is_a_rectangle() {
    let clip = Clip::default();
    let ink = Ink { colour: Colour::Gray(0.0), clip: &clip };
    for (painted, byte, is_drawn) in
        [(true, 0x80, true), (true, 0, false), (false, 0x7F, true), (false, 0xFF, false)]
    {
        let mut page = page();
        let samples = Samples::Mask { painted };
        let picture = Picture {
            width: 1,
            height: 1,
            bits: 1,
            samples,
            decode: Vec::new(),
            smooth: false,
            mask: None,
            is_jpeg: false,
        };
        // 50 pixels long and a third high, within the row of pixels 40 from below.
        assert!(page.begin_image(
            &picture,
            &Transform::new(833.3, 0.0, 0.0, 5.55, 166.6, 672.0),
            ink
        ));
        page.samples(&[byte]);
        page.end_image();
        let pixmap = drawn(&mut page, &SHEET);
        let shade = pixmap.pixel(30, 39).unwrap().0[0];
        assert_eq!((150..200).contains(&shade), is_drawn, "{painted} {byte}: {shade}");
        assert_eq!(
            (pixmap.pixel(30, 38), pixmap.pixel(30, 40)),
            (Some(Rgb::WHITE), Some(Rgb::WHITE))
        );
    }
}
