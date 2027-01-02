//! Pages painted: what of a chapter is on them, where and in which colours.

#![expect(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests: a failure is a panic")]

mod common;

use common::styled;
use mainsheet_css::{Meter, Px};
use mainsheet_epub_page::{
    Boxes, Cuts, Flow, FontFiles, Look, Painter, Picture, Pictures, Room, Styled,
};
use mainsheet_raster::{Budget, Exhausted, Pixmap, Rgb, Samples};

/// More work than any of these pages takes.
const PLENTY: u64 = 1 << 32;
/// How wide and high a page is, and how much is free around it.
const PAGE: (u16, u16) = (100, 60);
const MARGIN: u16 = 10;

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 128, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255; 3];

/// One picture for all: red on the left, blue on the right.
struct Two(mainsheet_raster::Picture);

impl Two {
    fn new() -> Self {
        Self(mainsheet_raster::Picture::new(2, 1, Samples::Rgb, [RED, BLUE].concat()).unwrap())
    }
}

impl Pictures for Two {
    fn size(&mut self, _picture: &Picture) -> Option<(u32, u32)> {
        Some(self.0.size())
    }

    fn get(
        &mut self,
        _picture: &Picture,
        _wanted: (u32, u32),
    ) -> Option<&mut mainsheet_raster::Picture> {
        Some(&mut self.0)
    }
}

#[expect(clippy::unwrap_in_result, reason = "a chapter that cannot be laid out is a failure")]
/// The pages of a chapter, `scale` times as large, and what painting them took.
fn paint(body: &str, scale: f64, budget: u64) -> Result<(Vec<Pixmap>, u64), Exhausted> {
    let meter = &mut Meter::new(PLENTY);
    let head = "<style>body, p, ul, pre { margin: 0 } body { line-height: 20px }</style>";
    let (tree, looks): (_, Styled) = styled(head, body, &[]);
    let boxes = Boxes::new(&tree, &looks, meter).unwrap();
    let files = FontFiles::default();
    let (width, height) = (Px::from_whole(PAGE.0), Px::from_whole(PAGE.1));
    let page = Room { width, height, is_held: true };
    let size = |_: &Picture| Some((Px::from_whole(20), Px::from_whole(10)));
    let flow = Flow::new((&boxes, &looks), &files, &size, page, meter).unwrap();
    let cuts =
        Cuts::new(&flow, (&boxes, &looks), (height, (Px::default(), Px::MOST)), meter).unwrap();
    let (pages, _) = cuts.pages(meter).unwrap();
    let mut painter = Painter::new(&flow, &boxes, &looks, &files);
    let mut budget = Budget::new(budget);
    let before = budget.remaining();
    let margin = f64::from(MARGIN) * scale;
    let look = Look { scale, left: margin, top: margin };
    let whole = |side: u16| {
        (1..4000u32).find(|all| f64::from(*all) >= f64::from(side + 2 * MARGIN) * scale)
    };
    let mut all = Vec::new();
    for page in pages {
        let mut pixmap =
            Pixmap::new(whole(PAGE.0).unwrap(), whole(PAGE.1).unwrap(), Rgb(WHITE)).unwrap();
        painter.page(page, look, &mut pixmap, &mut Two::new(), &mut budget)?;
        all.push(pixmap);
    }
    Ok((all, before - budget.remaining()))
}

/// The only page of a chapter.
fn page(body: &str) -> Pixmap {
    let mut pages = paint(body, 1.0, PLENTY).unwrap().0;
    assert_eq!(pages.len(), 1);
    pages.remove(0)
}

/// The colour at a place that counts from where the page's text begins.
fn at(pixmap: &Pixmap, x: i32, y: i32) -> [u8; 3] {
    let index = |v: i32| usize::try_from(v + i32::from(MARGIN)).unwrap();
    let start = index(y) * usize::try_from(pixmap.width()).unwrap() + index(x);
    pixmap.data().as_chunks::<3>().0[start]
}

/// From where to where there is a colour like this one: left, top, right, bottom, counted as in [`at`]. `None` if nowhere.
fn bounds(pixmap: &Pixmap, is: impl Fn([u8; 3]) -> bool) -> Option<[i32; 4]> {
    let width = usize::try_from(pixmap.width()).unwrap();
    let mut all: Option<[i32; 4]> = None;
    for (number, colour) in pixmap.data().as_chunks::<3>().0.iter().enumerate() {
        if is(*colour) {
            let place = |v: usize| i32::try_from(v).unwrap() - i32::from(MARGIN);
            let (x, y) = (place(number % width), place(number / width));
            let [left, top, right, bottom] = all.unwrap_or([x, y, x + 1, y + 1]);
            all = Some([left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)]);
        }
    }
    all
}

/// Whether a colour has much red in it, or green, or blue, and little else.
fn is_like(wanted: [u8; 3]) -> impl Fn([u8; 3]) -> bool {
    move |seen| seen.iter().zip(wanted).all(|(seen, wanted)| seen.abs_diff(wanted) < 60)
}

#[test]
fn the_ground_of_a_page_is_all_of_one_colour() {
    let seen = page("<style>body { background: #0000ff; margin: 5px }</style><p>a</p>");
    for (x, y) in [(-10, -10), (109, 69), (50, 50)] {
        assert_eq!(at(&seen, x, y), BLUE);
    }
    // That of the outermost element goes before, and then the body has its own.
    let seen = page(
        "<style>html { background: #008000 } body { background: #0000ff }</style><p>\u{A0}</p>",
    );
    assert_eq!((at(&seen, -10, -10), at(&seen, 50, 10)), (GREEN, BLUE));
}

#[test]
fn borders_are_sharp_lines() {
    let style = "height: 20px; background: #f00; border: 4px double #00f";
    let seen = page(&format!("<div style='{style}'></div>"));
    let column: Vec<_> = (0..5).map(|y| at(&seen, 50, y)).collect();
    assert_eq!(column, [BLUE, RED, RED, BLUE, RED]);
    let corner: Vec<_> = (0..5).map(|d| at(&seen, d, d)).collect();
    assert_eq!(corner, [BLUE, RED, RED, BLUE, RED], "no seam where two sides meet");
    // On a page that is half as large again a line of one pixel is one still, and no wider.
    let body = "<div style='height: 20px; border-bottom: 1px solid #00f'></div>";
    let seen = paint(body, 1.5, PLENTY).unwrap().0.remove(0);
    // (The box begins at 10 and is 20 high, and 1.5 times that is 45; `at` adds the margin.)
    assert_eq!(
        [34, 35, 36, 37].map(|y| at(&seen, 50, y)).iter().filter(|c| **c == BLUE).count(),
        1
    );
    assert_eq!(
        bounds(&seen, |colour| colour != WHITE).map(|[_, top, _, bottom]| bottom - top),
        Some(1)
    );
    // A line of less than a pixel is one.
    let seen = page("<div style='height: 20px; border-bottom: 0.3px solid #00f'></div>");
    assert_eq!([19, 20, 21].map(|y| at(&seen, 50, y)), [WHITE, BLUE, WHITE]);
    // Carved ones are lit from the left above.
    let seen = page("<div style='height: 20px; border: 2px inset gray'></div>");
    assert_eq!((at(&seen, 50, 0), at(&seen, 50, 23)), ([153; 3], [238; 3]));
    let seen = page("<div style='height: 20px; border: 10px dashed #00f'></div>");
    let row: Vec<bool> = (0..100).map(|x| at(&seen, x, 5) == BLUE).collect();
    assert!(row[0] && row[99] && row.contains(&false), "{row:?}");
}

#[test]
fn letters_stand_where_they_were_measured() {
    let seen = page("<p style='text-align: right; color: #f00'>HH</p>");
    let [left, top, right, bottom] = bounds(&seen, is_like(RED)).unwrap();
    // (An H has a little free on both sides.)
    assert!((97..=100).contains(&right), "{right}");
    assert!((76..=80).contains(&left), "{left}");
    assert!(top > 2 && (14..=16).contains(&bottom), "{top} {bottom}");
    // Spaces that were made wider are so here.
    let text = "<p style='text-align: justify; color: #f00'>HHH HH HH HHHHHHHH</p>";
    let [_, _, right, _] = bounds(&page(text), is_like(RED)).unwrap();
    assert!((97..=100).contains(&right), "{right}");
}

#[test]
fn what_is_hidden_is_not_painted() {
    let seen = page("<p style='visibility: hidden; background: #f00'>HH</p>");
    assert_eq!(bounds(&seen, |colour| colour != WHITE), None);
}

#[test]
fn elements_in_a_line_have_grounds_and_lines() {
    let seen = page("<p>H <span style='background: #00f; color: #00f'>HH</span></p>");
    let [left, top, right, bottom] = bounds(&seen, |colour| colour == BLUE).unwrap();
    // (As high as the letters can be, not as the line is.)
    assert!(left > 14 && right < 42 && top >= 0 && bottom <= 20 && bottom - top > 15);
    // The line is of the colour of the element that wants it, and below its letters.
    let seen = page("<p><u style='color: #f00'><i style='color: #00f'>HH</i></u></p>");
    let [left, _, right, bottom] = bounds(&seen, |colour| colour == RED).unwrap();
    let [.., under] = bounds(&seen, is_like(BLUE)).unwrap();
    assert!(left == 0 && right > 20 && bottom > under, "{left} {right} {bottom} {under}");
}

#[test]
fn each_line_is_on_its_page() {
    let body = "<p style='color: #f00'>H<br/>H<br/>H</p><p style='color: #00f'>H</p>";
    let (pages, _) = paint(body, 1.0, PLENTY).unwrap();
    assert_eq!(pages.len(), 2);
    let seen = |page: usize, colour| bounds(&pages[page], is_like(colour)).is_some();
    assert_eq!([seen(0, RED), seen(0, BLUE)], [true, false]);
    assert_eq!([seen(1, RED), seen(1, BLUE)], [false, true]);
    // Where cells beside each other have their lines at other heights, one that goes over the edge is not begun there.
    let cell = |down: u16, colour: &str| {
        let lines = "H<br/>".repeat(5);
        format!(
            "<td style='padding: {down}px 0 0; vertical-align: top; color: {colour}'>{lines}</td>"
        )
    };
    let cells = [cell(0, "#00f"), cell(10, "#f00")].concat();
    let body = format!("<table style='border-spacing: 0'><tr>{cells}</tr></table>");
    let (pages, _) = paint(&body, 1.0, PLENTY).unwrap();
    let [.., blue] = bounds(&pages[0], is_like(BLUE)).unwrap();
    let [.., red] = bounds(&pages[0], is_like(RED)).unwrap();
    assert!(blue > 50 && red < 50, "{blue} {red}");
}

#[test]
fn a_tables_head_is_painted_again() {
    let row = "<tr><td>H</td></tr>";
    let style =
        "<style>thead { color: #f00 } table { border-spacing: 0 } td { padding: 0 }</style>";
    let head = "<thead><tr><td style='line-height: 12px'>H</td></tr></thead>";
    let body = format!("{style}<table>{head}<tbody>{}</tbody></table>", row.repeat(5));
    let (pages, _) = paint(&body, 1.0, PLENTY).unwrap();
    assert!(pages.len() > 1);
    for page in &pages {
        let [_, top, _, bottom] = bounds(page, is_like(RED)).unwrap();
        assert!(top >= 0 && bottom <= 12, "{top} {bottom}");
        let black = bounds(page, is_like([0; 3])).unwrap();
        assert!(black[1] >= 12, "what follows stands below it: {black:?}");
    }
}

#[test]
fn pictures_are_painted_before_and_behind() {
    let seen = page("<p style='line-height: 10px'><img src='a'/></p>");
    assert_eq!(bounds(&seen, |colour| colour != WHITE), Some([0, 0, 20, 10]));
    assert_eq!((at(&seen, 1, 5), at(&seen, 18, 5)), (RED, BLUE));
    // Behind a box: as large as is said, where is said, again and again or once.
    let style = "height: 20px; background: url(a) 50% 0 / 40px 20px";
    let seen = page(&format!("<div style='{style} no-repeat'></div>"));
    assert_eq!([29, 31, 68, 71].map(|x| at(&seen, x, 10)), [WHITE, RED, BLUE, WHITE]);
    let seen = page(&format!("<div style='{style}'></div>"));
    assert_eq!(
        [2, 28, 31, 68, 71, 98].map(|x| is_like(BLUE)(at(&seen, x, 10))),
        [false, true, false, true, false, true]
    );
}

#[test]
fn marks_of_lists_are_drawn() {
    let list = |kind: &str| {
        let style = format!("color: #f00; padding-left: 40px; list-style: {kind}");
        let seen = page(&format!("<ul style='{style}'><li>\u{A0}</li></ul>"));
        let around = bounds(&seen, is_like(RED)).unwrap();
        let middle = [0, 1].map(|side| i32::midpoint(around[side], around[side + 2]));
        (around, at(&seen, middle[0], middle[1]))
    };
    let (around, middle) = list("square");
    assert_eq!((around[2], around[2] - around[0]), (32, around[3] - around[1]));
    assert_eq!(middle, RED);
    assert!(!is_like(RED)(list("circle").1));
    // A number is written, and its point stands a space before the text.
    let (around, _) = list("decimal");
    assert!((33..=36).contains(&around[2]), "{around:?}");
}

#[test]
fn painting_is_paid_for() {
    let text = "<p>Words to paint, and more of them.</p>";
    let (_, one) = paint(&text.repeat(5), 1.0, PLENTY).unwrap();
    let (_, many) = paint(&text.repeat(50), 1.0, PLENTY).unwrap();
    assert!(many > 5 * one / 2 && many < 20 * one, "{one} {many}");
    assert!(paint(text, 1.0, one / 50).is_err());
    let (_, large) = paint(&text.repeat(5), 4.0, PLENTY).unwrap();
    assert!(large > one);
}

/// What is painted beside its place takes all with it that is in it, and nothing else; also of many.
#[test]
fn shifts_add_up_and_cost_little() {
    let inner = "<p style='position: relative; top: 3px; background: #00f'>\u{A0}</p>";
    let body = format!(
        "<div style='position: relative; left: 7px; background: #f00; height: 30px'>{inner}</div>
         <p style='background: #008000; height: 10px'></p>"
    );
    let seen = page(&body);
    assert_eq!(bounds(&seen, |colour| colour == BLUE), Some([7, 3, 107, 23]));
    assert_eq!((at(&seen, 8, 1), at(&seen, 1, 1)), (RED, WHITE));
    assert_eq!(bounds(&seen, |colour| colour == GREEN), Some([0, 30, 100, 40]));
    // A box in itself two hundred times, and as many again beside it.
    let many = |count: usize| {
        let (open, close) = ("<div style='position: relative; left: 1px'>", "</div>");
        let body = format!("{}{}<p>H</p>", open.repeat(count), close.repeat(count));
        paint(&(body + &"<div style='position: relative'></div>".repeat(count * 9)), 1.0, PLENTY)
    };
    let (one, two) = (many(20).unwrap().1, many(200).unwrap().1);
    assert!(two < one + 30_000, "{one} {two}");
}
