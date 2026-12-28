//! Pages as they are drawn: places, areas and colours worked out by hand from the standard's rules.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

#[path = "../../xps-syntax/tests/common/mod.rs"]
mod common;

use common::zips::file;
use common::{MS, Parts, page};
use mainsheet_xps_page::{Document, Error, Features, Rendered, SyntaxError, Viewport};

/// The page of `common::page`: 100 wide and 200 high, at one pixel a unit.
const WHOLE: Viewport = Viewport { x: 0, y: 0, width: 100, height: 200 };

/// The plain font of the tests, whose measures are Helvetica's: a space is 0.278 of the em, and A 0.667.
fn sans() -> Vec<u8> {
    let path =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../fonts/liberation/LiberationSans-Regular.ttf");
    #[expect(clippy::disallowed_methods, reason = "a test reads a committed font")]
    let font = std::fs::read(path).unwrap();
    font
}

/// The same with its first 32 bytes mixed with the number in its name, whose bytes count from the last.
fn scrambled() -> Vec<u8> {
    let key: Vec<u8> = (0..16u8).map(|i| i * 0x11).rev().collect();
    let mut font = sans();
    font.iter_mut().take(32).zip(key.iter().cycle()).for_each(|(byte, key)| *byte ^= key);
    font
}
/// Its name, whose number is the key: 00, 11, 22 and so on.
const SCRAMBLED: &str = "00112233-4455-6677-8899-aabbccddeeff.odttf";

fn draw_at(content: &str, dpi: f64, viewport: Viewport) -> Result<Rendered, Error> {
    let mut parts = Parts::new(MS, &[&page(content)]);
    parts.others.push(file("f.ttf", &sans()));
    parts.others.push(file(SCRAMBLED, &scrambled()));
    parts.others.push(file("broken.ttf", b"no font at all"));
    let data = parts.write();
    Document::open(&data)?.render(0, dpi, viewport)
}

fn draw(content: &str) -> Rendered {
    draw_at(content, 96.0, WHOLE).unwrap()
}

fn colour(drawn: &Rendered, x: u32, y: u32) -> [u8; 3] {
    drawn.pixmap.pixel(x, y).unwrap().0
}

/// How much ink there is, in pixels of black.
fn ink(drawn: &Rendered) -> f64 {
    drawn.pixmap.data().iter().map(|v| 255.0 - f64::from(*v)).sum::<f64>() / (255.0 * 3.0)
}

/// Left, top, right and bottom of all that is not white.
fn bounds(drawn: &Rendered) -> (u32, u32, u32, u32) {
    let (mut found, mut any) = ((u32::MAX, u32::MAX, 0, 0), false);
    for y in 0..drawn.pixmap.height() {
        for x in 0..drawn.pixmap.width() {
            // Fainter than this is the soft edge of what lies beside it.
            if colour(drawn, x, y).iter().any(|v| *v < 128) {
                found = (found.0.min(x), found.1.min(y), found.2.max(x + 1), found.3.max(y + 1));
                any = true;
            }
        }
    }
    assert!(any, "nothing was drawn");
    found
}

const WHITE: [u8; 3] = [255; 3];
const RED: [u8; 3] = [255, 0, 0];

#[test]
fn a_shape_is_where_its_matrices_put_it() {
    let square = "Data='M 0,0 H 10 V 10 H 0 z' Fill='#FF0000'";
    let drawn = draw(&format!(
        "<Canvas RenderTransform='2,0,0,2,10,20'><Path RenderTransform='1,0,0,1,5,0' {square}/></Canvas>"
    ));
    // Moved by 5 first, and then made twice as large and moved by 10 and 20.
    let red = |x: u32, y: u32| colour(&drawn, x, y) == RED;
    assert!(
        red(20, 20) && red(39, 39) && !red(19, 20) && !red(40, 39) && !red(20, 19) && !red(20, 40)
    );
    // A matrix that leaves nothing of it draws nothing.
    assert_eq!(
        ink(&draw(&format!("<Canvas RenderTransform='1,1,1,1,0,0'><Path {square}/></Canvas>"))),
        0.0
    );
    // At twice the resolution, the part from 40, 40 on.
    let viewport = Viewport { x: 40, y: 40, width: 10, height: 10 };
    let part =
        draw_at(&format!("<Path RenderTransform='1,0,0,1,15,15' {square}/>"), 192.0, viewport)
            .unwrap();
    assert_eq!((colour(&part, 0, 0), colour(&part, 9, 9)), (RED, RED));
    assert_eq!(draw_at("", 0.0, WHOLE).err(), Some(Error::TooLarge));
}

#[test]
fn size_is_told_in_points() {
    let data = Parts::new(MS, &[&page("")]).write();
    let document = Document::open(&data).unwrap();
    assert_eq!((document.pages(), document.size(0)), (1, Ok((75.0, 150.0))));
    assert!(document.size(1).is_err());
}

#[test]
fn clips_narrow_each_other_and_have_soft_edges() {
    let all = "<Path Data='M 0,0 H 100 V 200 H 0 z' Fill='#000000'/>";
    let clipped = draw(&format!(
        "<Canvas Clip='M 10,10 H 30 V 30 H 10 z'><Canvas Clip='M 20.5,0 H 90 V 90 H 20.5 z'>{all}</Canvas></Canvas>"
    ));
    // 9.5 by 20.
    assert!((ink(&clipped) - 190.0).abs() < 0.5, "{}", ink(&clipped));
    assert_eq!(colour(&clipped, 25, 15), [0; 3]);
    // The even-odd rule unless another is said: a square within a square is a hole.
    let hole = "M 10,10 H 50 V 50 H 10 z M 20,20 H 40 V 40 H 20 z";
    assert!((ink(&draw(&format!("<Path Data='{hole}' Fill='#000000'/>"))) - 1200.0).abs() < 0.5);
    assert!((ink(&draw(&format!("<Path Data='F1 {hole}' Fill='#000000'/>"))) - 1600.0).abs() < 0.5);
}

#[test]
fn what_is_one_thing_is_as_opaque_as_one() {
    // A square with a stroke of the same colour, half opaque: where the two overlap it is no darker.
    let square =
        "Data='M 20,20 H 60 V 60 H 20 z' Fill='#000000' Stroke='#000000' StrokeThickness='10'";
    let drawn = draw(&format!("<Path {square} Opacity='0.5'/>"));
    assert_eq!(
        (colour(&drawn, 22, 40), colour(&drawn, 40, 40), colour(&drawn, 17, 40)),
        ([127; 3], [127; 3], [127; 3])
    );
    // Two in a canvas, the same; each by itself, darker where both are.
    let two = "<Path Data='M 0,0 H 40 V 40 H 0 z' Fill='#000000' {}/><Path Data='M 20,0 H 60 V 40 H 20 z' Fill='#000000' {}/>";
    let together = draw(&format!("<Canvas Opacity='0.5'>{}</Canvas>", two.replace("{}", "")));
    assert_eq!((colour(&together, 10, 10), colour(&together, 30, 10)), ([127; 3], [127; 3]));
    let each = draw(&two.replace("{}", "Opacity='0.5'"));
    assert_eq!((colour(&each, 10, 10), colour(&each, 30, 10)), ([127; 3], [63; 3]));
    // An opacity in the colour, and one in the brush, go on top.
    let brush = "<Path Data='M 0,0 H 9 V 9 z' Opacity='0.5'><Path.Fill><SolidColorBrush Color='#80000000' Opacity='0.5'/></Path.Fill></Path>";
    let [grey, ..] = colour(&draw(brush), 7, 2);
    assert!((222..=224).contains(&grey), "{grey}");
}

#[test]
fn masks_count_by_their_opacity() {
    // From nothing at the left to all at 100: half of it at 50.
    let mask = |owner: &str| {
        format!(
            "<{owner}.OpacityMask><LinearGradientBrush MappingMode='Absolute' StartPoint='0,0' EndPoint='100,0'><LinearGradientBrush.GradientStops>\
             <GradientStop Offset='0' Color='#00FFFFFF'/><GradientStop Offset='1' Color='#FFFFFFFF'/></LinearGradientBrush.GradientStops>\
             </LinearGradientBrush></{owner}.OpacityMask>"
        )
    };
    let data = "Data='M 0,0 H 100 V 50 H 0 z' Fill='#000000'";
    let alone = draw(&format!("<Path {data}>{}</Path>", mask("Path")));
    let within = draw(&format!("<Canvas>{}<Path {data}/></Canvas>", mask("Canvas")));
    let stroked = draw(&format!("<Path {data} Stroke='#000000'>{}</Path>", mask("Path")));
    for (name, drawn) in [("alone", &alone), ("within", &within), ("stroked", &stroked)] {
        let shown: Vec<_> =
            [2, 50, 97].iter().map(|x| *colour(drawn, *x, 25).first().unwrap()).collect();
        let near = |at: usize, wanted: u8| shown.get(at).unwrap().abs_diff(wanted) <= 2;
        assert!(near(0, 249) && near(1, 126) && near(2, 6), "{name}: {shown:?}");
    }
    // The mask lies as the element does, and not as the page.
    let moved =
        draw(&format!("<Path RenderTransform='1,0,0,1,50,0' {data}>{}</Path>", mask("Path")));
    assert!(colour(&moved, 99, 25).first().unwrap().abs_diff(128) <= 2);
}

/// A brush that is a drawing of this place, which fills 20 by 20 pixels, in the upper left of which is a red square.
fn drawing(more: &str) -> String {
    format!(
        "<VisualBrush Viewbox='0,0,10,10' Viewport='0,0,20,20' ViewboxUnits='Absolute' ViewportUnits='Absolute' {more}>\
         <VisualBrush.Visual><Path Data='M 0,0 H 5 V 5 H 0 z' Fill='#FF0000'/></VisualBrush.Visual></VisualBrush>"
    )
}

#[test]
fn a_drawing_is_a_brush() {
    let with = |more: &str| {
        draw(&format!(
            "<Path Data='M 0,0 H 60 V 60 H 0 z'><Path.Fill>{}</Path.Fill></Path>",
            drawing(more)
        ))
    };
    let at =
        |drawn: &Rendered, places: [(u32, u32); 4]| places.map(|(x, y)| colour(drawn, x, y) == RED);
    // The middle of the upper left of the first tile, of the one beside it, of the one below, and the lower right of the first.
    let places = [(5, 5), (25, 5), (5, 25), (15, 15)];
    assert_eq!(at(&with(""), places), [true, false, false, false]);
    assert_eq!(at(&with("TileMode='Tile'"), places), [true, true, true, false]);
    // Mirrored across, the one beside has its square at the right.
    assert_eq!(at(&with("TileMode='FlipX'"), places), [true, false, true, false]);
    assert_eq!(
        at(&with("TileMode='FlipX'"), [(35, 5), (45, 5), (35, 25), (35, 15)]),
        [true, true, true, false]
    );
    assert_eq!(at(&with("TileMode='FlipY'"), places), [true, true, false, false]);
    assert_eq!(
        at(&with("TileMode='FlipXY'"), [(35, 35), (45, 45), (25, 25), (35, 5)]),
        [true, true, false, true]
    );
    // The brush's own matrix moves it, and its opacity is the drawing's.
    assert_eq!(at(&with("Transform='1,0,0,1,20,0'"), places), [false, true, false, false]);
    assert_eq!(colour(&with("Opacity='0.5'"), 5, 5), [255, 127, 127]);
}

#[test]
fn a_drawing_larger_than_the_page_is_drawn_in_its_places() {
    // Tiles of 20,000 by 20,000, of which one corner shows: the same picture as if they were small.
    let brush = drawing("TileMode='FlipXY' Transform='1000,0,0,1000,0,0'");
    let fill = |matrix: &str| {
        let data = "Data='M 0,0 H 100 V 200 H 0 z'";
        draw(&format!(
            "<Path {data}><Path.Fill>{}</Path.Fill></Path>",
            brush.replace("1000,0,0,1000,0,0", matrix)
        ))
    };
    // The edge of the square, 10,000 from the corner, in the middle of the page; and its mirror image, 30,000 from it.
    for matrix in ["1000,0,0,1000,-9950,-9900", "1000,0,0,1000,-29950,-29900"] {
        let drawn = fill(matrix);
        let first = matrix.contains("-9950");
        let red =
            [(10, 10), (90, 10), (10, 190), (90, 190)].map(|(x, y)| colour(&drawn, x, y) == RED);
        assert_eq!(red, [first, false, false, !first], "{matrix}");
    }
}

#[test]
fn drawings_in_brushes_in_each_other_have_a_bottom() {
    // Each of these resources is a drawing filled with the one before.
    let nested = |count: usize| {
        let list: Vec<_> = (0..count)
            .map(|i| {
                let fill = if i == 0 {
                    "#FF0000".to_owned()
                } else {
                    format!("{{StaticResource b{}}}", i - 1)
                };
                drawing(&format!("x:Key='b{i}'")).replace("#FF0000", &fill)
            })
            .collect();
        let resources = format!(
            "<FixedPage.Resources><ResourceDictionary>{}</ResourceDictionary></FixedPage.Resources>",
            list.concat()
        );
        let path = format!(
            "<Path Data='M 0,0 H 60 V 60 H 0 z' Fill='{{StaticResource b{}}}'/>",
            count - 1
        );
        draw_at(&format!("{resources}{path}"), 96.0, WHOLE).map(|_| ())
    };
    assert_eq!(nested(16), Ok(()));
    assert_eq!(
        nested(17),
        Err(Error::Syntax(SyntaxError::Limit("drawings in brushes in each other")))
    );
    // Two uses of each: 2^16 drawings, which the page's work ends.
    let list: Vec<_> = (0..16)
        .map(|i| {
            let fill = if i == 0 {
                "#FF0000".to_owned()
            } else {
                format!("{{StaticResource b{}}}", i - 1)
            };
            let path = format!("<Path Data='M 0,0 H 5 V 5 H 0 z' Fill='{fill}'/>");
            let two = format!("<Canvas>{}</Canvas>", path.repeat(16));
            drawing(&format!("x:Key='b{i}'"))
                .replace("<Path Data='M 0,0 H 5 V 5 H 0 z' Fill='#FF0000'/>", &two)
        })
        .collect();
    let resources = format!(
        "<FixedPage.Resources><ResourceDictionary>{}</ResourceDictionary></FixedPage.Resources>",
        list.concat()
    );
    let page =
        format!("{resources}<Path Data='M 0,0 H 60 V 60 H 0 z' Fill='{{StaticResource b15}}'/>");
    assert_eq!(draw_at(&page, 96.0, WHOLE).err(), Some(Error::Exhausted));
}

fn text(font: &str, more: &str) -> String {
    format!(
        "<Glyphs FontUri='/{font}' FontRenderingEmSize='100' OriginX='10' OriginY='100' Fill='#000000' {more}/>"
    )
}

#[test]
fn letters_stand_on_their_line() {
    // `H` of this font, in 2048ths of the em: from 168 to 1311 across, and 1409 high.
    let drawn = draw(&text("f.ttf", "UnicodeString='H'"));
    assert_eq!(bounds(&drawn), (18, 31, 74, 100));
    assert_eq!(drawn.features, Features::default());
    // Scrambled it is the same.
    assert_eq!(bounds(&draw(&text(SCRAMBLED, "UnicodeString='H'"))), (18, 31, 74, 100));
    // Written from the right, it ends where the run begins: the advance is 1479.
    let right = "UnicodeString='H' BidiLevel='1'";
    let moved = text("f.ttf", right).replace("OriginX='10'", "OriginX='90'");
    assert_eq!(bounds(&draw(&moved)), (26, 31, 82, 100));
    // On its side, turned to the left about the middle of its top: at 1479/2 across, and 1491 up (`OS/2` has 1491 and −431).
    let side = draw(&text("f.ttf", "UnicodeString='H' IsSideways='true'"));
    assert_eq!(bounds(&side), (14, 72, 83, 128));
}

#[test]
fn indices_say_which_and_where() {
    let left = |more: &str| bounds(&draw(&text("f.ttf", more))).0;
    let usual = left("UnicodeString='H'");
    // A space first, of its own width or of another: 0.278 of the em, or 20 hundredths.
    assert_eq!(left("UnicodeString=' H'"), usual + 28);
    assert_eq!(left("UnicodeString=' H' Indices=',20'"), usual + 20);
    // Moved along the line, and up.
    assert_eq!(left("UnicodeString='H' Indices=',,15'"), usual + 15);
    assert_eq!(bounds(&draw(&text("f.ttf", "UnicodeString='H' Indices=',,,15'"))).3, 85);
    // By its number, whatever the text says; and without any text. (`H` is glyph 43 of this font.)
    let by_number = |more: &str| bounds(&draw(&text("f.ttf", more)));
    assert_eq!(by_number("UnicodeString='i' Indices='43'"), by_number("UnicodeString='H'"));
    assert_eq!(by_number("Indices='43'"), by_number("UnicodeString='H'"));
    // A cluster of two letters and one glyph, and then the third letter, 50 on.
    let cluster = by_number("UnicodeString='fiH' Indices='(2:1)3,50'");
    assert_eq!(cluster.0, usual + 50);
    // One letter with two glyphs: spaces both, 10 and 20 wide.
    assert_eq!(by_number("UnicodeString='aH' Indices='(1:2)3,10;3,20'").0, usual + 30);
}

#[test]
fn letters_are_made_bold_and_slanted_as_the_standard_says() {
    let plain = draw(&text("f.ttf", "UnicodeString='H'"));
    // Bolder by 1 on every side, and moved up and right by as much: left and bottom stay where they were.
    let bold = draw(&text("f.ttf", "UnicodeString='H' StyleSimulations='BoldSimulation'"));
    assert_eq!(bounds(&bold), (18, 29, 76, 100));
    assert!(ink(&bold) > ink(&plain) * 1.1);
    // The next one stands 2 further on.
    let second =
        |more: &str| bounds(&draw(&text("f.ttf", &format!("UnicodeString=' H' {more}")))).0;
    assert_eq!(second("StyleSimulations='BoldSimulation'"), second("") + 2);
    // Leaning by 20 degrees: at the top of 68.8 it is 25 further to the right; at the bottom where it was.
    let slanted = draw(&text("f.ttf", "UnicodeString='H' StyleSimulations='ItalicSimulation'"));
    assert_eq!(bounds(&slanted), (18, 31, 99, 100));
    assert!((ink(&slanted) - ink(&plain)).abs() < 1.0);
}

#[test]
fn letters_without_a_font_are_boxes() {
    for font in ["none.ttf", "broken.ttf", "f.ttf#1", "f.ttf#x"] {
        let drawn = draw(&text(font, "UnicodeString='H'"));
        assert!(drawn.features.font_missing, "{font}");
        // Half an em wide with room on both sides, and 0.7 high; a line of 4 about its edge.
        assert_eq!(bounds(&drawn), (13, 28, 57, 102), "{font}");
        assert_eq!(colour(&drawn, 35, 65), WHITE);
    }
    let two = draw(&text("none.ttf", "UnicodeString='ab' Indices=',30;,20'"));
    assert_eq!(bounds(&two), (13, 28, 57, 102));
}

#[test]
fn a_figure_may_have_sides_that_are_not_stroked() {
    let figure = |closed: bool, gaps: [bool; 3]| {
        let sides: Vec<_> = ["60,20", "60,60", "20,60"]
            .iter()
            .zip(gaps)
            .map(|(to, is_stroked)| {
                format!("<PolyLineSegment Points='{to}' IsStroked='{is_stroked}'/>")
            })
            .collect();
        let data = format!(
            "<PathGeometry><PathFigure StartPoint='20,20' IsClosed='{closed}'>{}</PathFigure></PathGeometry>",
            sides.concat()
        );
        draw(&format!(
            "<Path Stroke='#000000' StrokeThickness='2' StrokeStartLineCap='Square' StrokeEndLineCap='Square'><Path.Data>{data}</Path.Data></Path>"
        ))
    };
    let near = |drawn: &Rendered, wanted: f64| {
        assert!((ink(drawn) - wanted).abs() < 0.5, "{} and not {wanted}", ink(drawn));
    };
    // Three sides of 40 by 2 with two whole corners, and a square end of 1 by 2 at either end.
    near(&figure(false, [true; 3]), 244.0);
    // Without the middle: only the ends of the whole figure have caps.
    near(&figure(false, [true, false, true]), 160.0 + 4.0);
    near(&figure(false, [false, true, false]), 80.0);
    // Closed: all round, corners and all; without one side, the other three are one line, flat at its ends.
    near(&figure(true, [true; 3]), 42.0 * 42.0 - 38.0 * 38.0);
    near(&figure(true, [true, false, true]), 3.0 * 80.0);
    near(&figure(true, [false, false, false]), 80.0);
    // What is not filled is stroked all the same.
    let hollow = "<Path Fill='#000000'><Path.Data><PathGeometry><PathFigure StartPoint='20,20' IsFilled='false'><PolyLineSegment Points='60,20 60,60'/></PathFigure></PathGeometry></Path.Data></Path>";
    assert_eq!(ink(&draw(hollow)), 0.0);
}

#[test]
fn arcs_are_parts_of_ellipses() {
    let area = |arc: &str| ink(&draw(&format!("<Path Fill='#000000' Data='M 30,50 A {arc} z'/>")));
    let half_disc = std::f64::consts::PI * 400.0 / 2.0;
    // Half a circle, either way round; with radii too small for it, the same.
    for arc in ["20,20 0 0 1 70,50", "20,20 0 1 0 70,50", "1,1 0 0 1 70,50"] {
        assert!((area(arc) - half_disc).abs() < 3.0, "{arc}: {}", area(arc));
    }
    // A quarter of a circle, less or more: the triangle cut off or not.
    let (circle, triangle) = (std::f64::consts::PI * 400.0, 200.0);
    let small = circle / 4.0 - triangle;
    assert!((area("20,20 0 0 1 50,70") - small).abs() < 3.0);
    assert!((area("20,20 0 1 1 50,70") - (circle - small)).abs() < 3.0);
    // Half an ellipse turned upright: 20 across and 10 the other way.
    assert!((area("10,20 90 0 1 70,50") - half_disc / 2.0).abs() < 3.0);
    // Without a radius it is a line.
    assert_eq!(area("0,5 0 0 1 70,50"), 0.0);
}

#[test]
fn colours_of_all_three_kinds_are_shown() {
    let of = |color: &str| {
        let drawn = draw(&format!("<Path Data='M 0,0 H 50 V 50 H 0 z' Fill='{color}'/>"));
        (colour(&drawn, 20, 20), drawn.features.special_colour)
    };
    assert_eq!(of("#336699"), ([0x33, 0x66, 0x99], false));
    // Half of the light is 188 on sRGB's scale; what is more than white is white.
    assert_eq!(of("sc#0.5,2,-1"), ([188, 255, 0], false));
    // By a profile: three channels are RGB, four CMYK, which PDFium's table (mainsheet-color) turns into this green.
    assert_eq!(of("ContextColor /p.icc 1,1,0.2,0"), ([255, 51, 0], true));
    assert_eq!(of("ContextColor /p.icc 1,0.2,0,1,0.5"), ([120, 130, 11], true));
}

#[test]
fn a_page_that_takes_too_much_is_not_drawn() {
    let dashes =
        "<Path Stroke='#000000' StrokeDashArray='1 1' StrokeThickness='0.2' Data='M 0,9 H 100'/>"
            .repeat(100);
    let data = Parts::new(MS, &[&page(&dashes)]).write();
    let within = |work| Document::open(&data).unwrap().render_within(0, 96.0, WHOLE, work);
    assert_eq!(within(1 << 16).err(), Some(Error::Exhausted));
    assert!(within(1 << 24).is_ok());
    assert!(matches!(
        draw_at("<Path Fill='red'/>", 96.0, WHOLE),
        Err(Error::Syntax(SyntaxError::Refused(_)))
    ));
}
