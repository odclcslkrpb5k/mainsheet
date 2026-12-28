//! What an outsider found in the painter before its first release (2026-12-28), each once.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

#[path = "../../xps-syntax/tests/common/mod.rs"]
mod common;

use common::zips::file;
use common::{MS, Parts, page};
use mainsheet_xps_page::{Document, Error, Rendered, SyntaxError, Viewport};

/// The page of `common::page`: 100 wide and 200 high, at one pixel a unit.
const WHOLE: Viewport = Viewport { x: 0, y: 0, width: 100, height: 200 };
const ALL: &str = "Data='M 0,0 H 100 V 200 H 0 z'";
const BLACK: [u8; 3] = [0; 3];
const WHITE: [u8; 3] = [255; 3];

fn sans() -> Vec<u8> {
    let path =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../fonts/liberation/LiberationSans-Regular.ttf");
    #[expect(clippy::disallowed_methods, reason = "a test reads a committed font")]
    let font = std::fs::read(path).unwrap();
    font
}

fn attempt(content: &str) -> Result<Rendered, Error> {
    let mut parts = Parts::new(MS, &[&page(content)]);
    parts.others.push(file("f.ttf", &sans()));
    Document::open(&parts.write())?.render(0, 96.0, WHOLE)
}

fn draw(content: &str) -> Rendered {
    attempt(content).unwrap()
}

fn colour(drawn: &Rendered, x: u32, y: u32) -> [u8; 3] {
    drawn.pixmap.pixel(x, y).unwrap().0
}

fn is_empty(drawn: &Rendered) -> bool {
    drawn.pixmap.data().iter().all(|v| *v == u8::MAX)
}

fn resources(resource: &str, content: &str) -> String {
    format!(
        "<FixedPage.Resources><ResourceDictionary>{resource}</ResourceDictionary></FixedPage.Resources>{content}"
    )
}

fn glyphs(more: &str) -> String {
    format!(
        "<Glyphs OriginX='30' OriginY='90' FontRenderingEmSize='60' Fill='#000000' FontUri='/f.ttf' {more}/>"
    )
}

/// What drawing `more` uses of a resource costs beyond one, for each.
fn cost_of_each(resource: &str, using: &str) -> u64 {
    /// One, and ten more that show what each adds.
    const USES: usize = 11;
    let once = draw(&resources(resource, using)).work;
    let often = draw(&resources(resource, &using.repeat(USES))).work;
    (often - once) / (u64::try_from(USES).unwrap() - 1)
}

#[test]
fn a_glyph_the_font_has_not_is_a_box_and_is_named() {
    let whole = draw(&glyphs("Indices='36'"));
    assert!(!whole.features.font_missing);
    let missing = draw(&glyphs("Indices='65535'"));
    assert!(missing.features.font_missing);
    assert!(!is_empty(&missing));
}

#[test]
fn a_brush_pressed_flat_has_the_colour_of_all_of_it() {
    let half = "<Canvas><Path Data='M 0,0 H 5 V 10 H 0 z' Fill='#000000'/><Path Data='M 5,0 H 10 V 10 H 5 z' Fill='#FFFFFF'/></Canvas>";
    let visual = |more: &str| {
        format!(
            "<Path {ALL}><Path.Fill><VisualBrush ViewboxUnits='Absolute' ViewportUnits='Absolute' {more}><VisualBrush.Visual>{half}</VisualBrush.Visual></VisualBrush></Path.Fill></Path>"
        )
    };
    let is_grey = |content: &str| {
        let [red, green, blue] = colour(&draw(content), 50, 100);
        assert!((120..=135).contains(&red) && red == green && green == blue, "{red}: {content}");
    };
    is_grey(&visual("Viewbox='0,0,10,10' Viewport='0,0,0,0'"));
    is_grey(&visual("Viewbox='0,0,10,10' Viewport='0,0,10,10' Transform='0,0,0,0,5,5'"));
    is_grey(&format!(
        "<Path {ALL}><Path.Fill><LinearGradientBrush MappingMode='Absolute' StartPoint='0,0' EndPoint='9,9' Transform='1,1,1,1,0,0'><LinearGradientBrush.GradientStops><GradientStop Offset='0' Color='#000000'/><GradientStop Offset='1' Color='#FFFFFF'/></LinearGradientBrush.GradientStops></LinearGradientBrush></Path.Fill></Path>"
    ));
    // A part without a size is the colour at that point.
    let at = |x: u32| {
        colour(&draw(&visual(&format!("Viewbox='{x},5,0,0' Viewport='0,0,100,200'"))), 50, 100)
    };
    assert_eq!((at(2), at(7)), (BLACK, WHITE));
}

#[test]
fn what_is_used_again_is_paid_again() {
    let points = "1,1 2,2 3,3 4,1 ".repeat(1000);
    // Neither filled nor stroked: nothing of it is seen, and all of it is read.
    let geometry = format!(
        "<PathGeometry x:Key='g'><PathFigure StartPoint='0,0' IsFilled='false'><PolyLineSegment Points='{points}' IsStroked='false'/></PathFigure></PathGeometry>"
    );
    let each = cost_of_each(&geometry, "<Path Data='{StaticResource g}' Fill='#000000'/>");
    assert!(each > 100_000, "{each}");
    let each = cost_of_each(&geometry, "<Canvas Clip='{StaticResource g}'/>");
    assert!(each > 100_000, "{each}");
    let stops = "<GradientStop Offset='0.5' Color='#123456'/>".repeat(1000);
    let gradient = format!(
        "<LinearGradientBrush x:Key='b' MappingMode='Absolute' StartPoint='0,0' EndPoint='9,9'><LinearGradientBrush.GradientStops>{stops}</LinearGradientBrush.GradientStops></LinearGradientBrush>"
    );
    let small = "<Path Data='M 0,0 H 1 V 1 z' Fill='{StaticResource b}'/>";
    let each = cost_of_each(&gradient, small);
    assert!(each > 100_000, "{each}");
    // The dashes of a path in a drawing that is used as a brush.
    let dashes = "1 1 ".repeat(10_000);
    let brush = format!(
        "<VisualBrush x:Key='b' Viewbox='0,0,1,1' Viewport='0,0,1,1' ViewboxUnits='Absolute' ViewportUnits='Absolute'><VisualBrush.Visual><Path Data='M 0,0 H 1' Stroke='#000000' StrokeDashArray='{dashes}'/></VisualBrush.Visual></VisualBrush>"
    );
    let each = cost_of_each(&brush, small);
    assert!(each > 100_000, "{each}");
}

#[test]
fn runs_of_letters_have_a_bound() {
    let refused = |more: &str| {
        let found = attempt(&glyphs(more)).err();
        assert!(matches!(found, Some(Error::Syntax(SyntaxError::Refused(_)))), "{found:?}");
    };
    // A cluster of more glyphs than are named, and one within another.
    refused("Indices='(1:4294967295)5' UnicodeString='ab'");
    refused("Indices='(1:2)5' UnicodeString='ab'");
    refused("Indices='(1:2)5;(1:1)6' UnicodeString='ab'");
    assert!(attempt(&glyphs("Indices='(1:2)5;6' UnicodeString='ab'")).is_ok());
    // The standard's bound holds for letters that are only in the text too, with a font or without.
    let long = "a".repeat(5001);
    let limit = |content: String| {
        let found = attempt(&content).err();
        assert!(matches!(found, Some(Error::Syntax(SyntaxError::Limit(_)))), "{found:?}");
    };
    limit(glyphs(&format!("UnicodeString='{long}'")));
    limit(glyphs(&format!("UnicodeString='{long}'")).replace("/f.ttf", "/none.ttf"));
}

#[test]
fn what_is_painted_apart_has_a_share_of_the_memory() {
    // Of 4 MB each, 200 in each other are more than 512.
    let deep = |count: usize| {
        let content = format!(
            "{}<Path Data='M 0,0 H 9 V 9 z' Fill='#000000'/>{}",
            "<Canvas Opacity='0.5'>".repeat(count),
            "</Canvas>".repeat(count)
        );
        let content =
            page(&content).replace("Width='100' Height='200'", "Width='1000' Height='1000'");
        let data = Parts::new(MS, &[&content]).write();
        let large = Viewport { x: 0, y: 0, width: 1000, height: 1000 };
        Document::open(&data).unwrap().render(0, 96.0, large).err()
    };
    assert_eq!(deep(3), None);
    assert!(matches!(deep(200), Some(Error::Syntax(SyntaxError::Limit(_)))));
}

#[test]
fn one_line_that_is_not_stroked_is_not_stroked() {
    let figure = |is_stroked: bool| {
        draw(&format!(
            "<Path Stroke='#000000' StrokeThickness='10'><Path.Data><PathGeometry><PathFigure StartPoint='10,50'><PolyLineSegment Points='90,50' IsStroked='{is_stroked}'/></PathFigure></PathGeometry></Path.Data></Path>"
        ))
    };
    assert_eq!(colour(&figure(true), 50, 50), BLACK);
    assert!(is_empty(&figure(false)));
}

#[test]
fn dashes_too_fine_to_see_make_a_line_fainter() {
    let line = |dashes: &str| {
        let drawn = draw(&format!(
            "<Path Data='M 0,50 H 100' Stroke='#000000' StrokeThickness='20' StrokeDashArray='{dashes}'/>"
        ));
        colour(&drawn, 50, 50)
    };
    // A quarter of it is dash: a quarter of black on white.
    let [grey, ..] = line("0.001 0.003");
    assert!((190..=193).contains(&grey), "{grey}");
    // Dashes without length and without caps are nothing.
    assert_eq!(line("0 0.0009"), WHITE);
}

#[test]
fn a_mask_does_not_cut_a_stroke_off() {
    // A sharp corner whose miter is cut off at its limit: its two corners lie further out than the limit
    // itself, and furthest where it points at a corner of the page.
    let stroke = "<Path Data='M -200,-138 L -20,40 L -198,-140' Stroke='#000000' StrokeThickness='100' StrokeMiterLimit='2'";
    let plain = draw(&format!("{stroke}/>"));
    let masked = draw(&format!(
        "{stroke}><Path.OpacityMask><SolidColorBrush Color='#FF000000'/></Path.OpacityMask></Path>"
    ));
    assert!(plain.pixmap.data() == masked.pixmap.data());
}

#[test]
fn tiles_drawn_one_by_one_leave_no_seams() {
    // Larger than the page, and so not made as a picture first; their sides lie within pixels.
    let drawn = draw(&format!(
        "<Path {ALL}><Path.Fill><VisualBrush TileMode='Tile' Viewbox='0,0,10,10' Viewport='-250.6,-400.4,301,501' ViewboxUnits='Absolute' ViewportUnits='Absolute'><VisualBrush.Visual><Path Data='M -9,-9 H 19 V 19 H -9 z' Fill='#000000'/></VisualBrush.Visual></VisualBrush></Path.Fill></Path>"
    ));
    assert!(drawn.pixmap.data().iter().all(|v| *v == 0));
}

#[test]
fn letters_on_their_side_lean_down_at_their_right_edge() {
    // An I on its side is a bar from the left to the right... of which the end that was the letter's right edge, now its
    // upper one, goes back to what was the letter's foot: to the right.
    let left_of = |drawn: &Rendered, y: u32| (0..100).find(|x| colour(drawn, *x, y)[0] < 128);
    let drawn =
        draw(&glyphs("UnicodeString='H' IsSideways='true' StyleSimulations='ItalicSimulation'"));
    let rows: Vec<(u32, u32)> = (0..200).filter_map(|y| Some((y, left_of(&drawn, y)?))).collect();
    let (top, bottom) = (rows.first().unwrap(), rows.last().unwrap());
    assert!(top.1 > bottom.1, "{top:?} {bottom:?}");
}

#[test]
fn a_small_path_painted_apart_is_all_there() {
    // Filled and stroked, and half opaque: its layer is as large as both, and no larger. The stroke is 10 units to each side, and
    // round at the corners: a miter could reach further.
    let square = |opacity: &str| {
        draw(&format!(
            "<Path Data='M 40,40 H 60 V 60 H 40 z' Fill='#000000' Stroke='#000000' StrokeThickness='20' StrokeLineJoin='Round' Opacity='{opacity}'/>"
        ))
    };
    let (half, whole) = (square("0.5"), square("1"));
    for (x, y) in [(31, 31), (68, 31), (50, 50), (31, 68), (68, 68), (28, 50), (72, 50)] {
        let [at, ..] = colour(&half, x, y);
        let expected = if colour(&whole, x, y) == BLACK { 127 } else { 255 };
        assert!(at.abs_diff(expected) <= 1, "{x},{y}: {at}");
    }
    // A layer of the whole page would cost more than its 20,000 pixels on top of what the opaque one does.
    let more = half.work - whole.work;
    assert!(more < 20_000, "{more}");
}
