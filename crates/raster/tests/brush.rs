//! Brushes as XPS has them (ECMA-388 §13, §18.3, §18.7), asked pixel by pixel, with colours worked out by hand.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

use mainsheet_raster::{
    Along, Brush, Budget, Channels, Clip, Exhausted, FillRule, Gradient, Ink, Path, Picture,
    Pixmap, Point, Repeat, Rgb, Samples, Spread, Tiles, Transform, Within, paint_with,
};

const RED: Channels = [1.0, 0.0, 0.0, 1.0];
const BLUE: Channels = [0.0, 0.0, 1.0, 1.0];

/// A strip of so many pixels, one high, painted all over with a brush.
fn strip(width: u32, brush: Brush<'_>, to_device: &Transform) -> Pixmap {
    let mut pixmap = Pixmap::new(width, 1, Rgb::WHITE).unwrap();
    paint(&mut pixmap, brush, to_device, &mut Budget::new(1 << 24)).unwrap();
    pixmap
}

fn paint(
    pixmap: &mut Pixmap,
    brush: Brush<'_>,
    to_device: &Transform,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let mut all = Path::new();
    all.rect(0.0, 0.0, pixmap.width().into(), pixmap.height().into());
    let within = Within::Fill { path: &all, ctm: &Transform::IDENTITY, rule: FillRule::NonZero };
    paint_with(pixmap, &within, (brush, to_device), Ink::PLAIN, &Clip::none(), budget)
}

fn row(pixmap: &Pixmap, y: u32) -> Vec<[u8; 3]> {
    (0..pixmap.width()).map(|x| pixmap.pixel(x, y).unwrap().0).collect()
}

/// The row of a gradient from red at 0 to blue at 10, over places −10 to 20.
fn along(spread: Spread, stops: &[(f64, Channels)], is_linear: bool) -> Vec<[u8; 3]> {
    let line = Along::Line { start: Point::new(0.0, 0.0), end: Point::new(10.0, 0.0) };
    let gradient = Gradient::new(line, spread, stops, is_linear);
    let to_device = Transform::new(1.0, 0.0, 0.0, 1.0, 10.0, 0.0);
    row(&strip(30, Brush::Gradient(&gradient), &to_device), 0)
}

/// Red and blue, blue by this part.
fn between(part: f64) -> [u8; 3] {
    [1.0 - part, 0.0, part].map(|v: f64| {
        let bytes = (v * 255.0 + 0.5).floor();
        (0..=u8::MAX).find(|b| f64::from(*b) >= bytes).unwrap()
    })
}

#[test]
fn a_gradient_is_worked_out_at_the_middle_of_each_pixel() {
    let two = [(0.0, RED), (1.0, BLUE)];
    let pad = along(Spread::Pad, &two, false);
    let repeat = along(Spread::Repeat, &two, false);
    let reflect = along(Spread::Reflect, &two, false);
    for i in 0..10u32 {
        let part = (f64::from(i) + 0.5) / 10.0;
        let at =
            |list: &[[u8; 3]], from: u32| *list.get(usize::try_from(from + i).unwrap()).unwrap();
        assert_eq!(
            (at(&pad, 0), at(&pad, 10), at(&pad, 20)),
            (between(0.0), between(part), between(1.0))
        );
        assert_eq!(
            (at(&repeat, 0), at(&repeat, 10), at(&repeat, 20)),
            (between(part), between(part), between(part))
        );
        let back = between(1.0 - part);
        assert_eq!(
            (at(&reflect, 0), at(&reflect, 10), at(&reflect, 20)),
            (back, between(part), back)
        );
    }
}

#[test]
fn stops_are_put_in_order_first() {
    let plain = along(Spread::Pad, &[(0.0, RED), (1.0, BLUE)], false);
    assert_eq!(along(Spread::Pad, &[(1.0, BLUE), (0.0, RED)], false), plain);
    // Past 0 and 1 they count for what is between: here they lie on the same line.
    let far = [(-1.0, [2.0, 0.0, -1.0, 1.0]), (2.0, [-1.0, 0.0, 2.0, 1.0])];
    assert_eq!(along(Spread::Pad, &far, false), plain);
    // Of three at one place, the one in the middle is nothing; the first holds up to there, the last from there on.
    let green = [0.0, 1.0, 0.0, 1.0];
    let step = along(Spread::Pad, &[(0.5, RED), (0.5, green), (0.5, BLUE)], false);
    assert!(
        step.iter().take(15).all(|c| *c == between(0.0))
            && step.iter().skip(15).all(|c| *c == between(1.0)),
        "{step:?}"
    );
    // At the end itself the first of two holds before it, and the second from it on.
    let ends = along(Spread::Pad, &[(0.0, green), (0.0, RED), (1.0, RED), (1.0, BLUE)], false);
    assert_eq!(
        (ends.first(), ends.get(10), ends.get(19), ends.last()),
        (Some(&[0, 255, 0]), Some(&[255, 0, 0]), Some(&[255, 0, 0]), Some(&[0, 0, 255]))
    );
    // One alone is everywhere, wherever it stands; none at all is nothing.
    for place in [-3.0, 0.0, 0.4, 7.0] {
        assert!(
            along(Spread::Repeat, &[(place, BLUE)], false).iter().all(|c| *c == [0, 0, 255]),
            "{place}"
        );
    }
    assert!(along(Spread::Pad, &[], false).iter().all(|c| *c == [255; 3]));
}

#[test]
fn colours_mix_in_linear_light_if_asked() {
    let (black, white) = ([0.0, 0.0, 0.0, 1.0], [1.0; 4]);
    let light = along(Spread::Pad, &[(0.0, black), (1.0, white)], true);
    // 0.55 of the light is 0.7673 of sRGB's scale: 1.055·0.55^(1/2.4) − 0.055.
    assert_eq!(light.get(15), Some(&[196; 3]));
    // Dark enough, the curve is a line: 0.0005 of the light is 0.0005·12.92 of the scale.
    assert_eq!((light.first(), light.last()), (Some(&[0; 3]), Some(&[255; 3])));
}

/// What a pixel remembers of the one before it must not show: there and back through nine stops, 400 times in 2000 pixels
/// and then slowly, each colour is the byte nearest to the one worked out alone.
#[test]
fn each_pixel_is_worked_out_as_if_it_were_alone() {
    let place = |i: u8| f64::from(i) / 8.0;
    // Colours that jump about: multiples of 5 and 3 of eighths, cut to one.
    let of = |i: u8, by: u8| f64::from(i.wrapping_mul(by) % 9) / 8.0;
    let stops: Vec<(f64, Channels)> =
        (0..9).map(|i| (place(i), [of(i, 5), of(i, 2), of(i, 7), 1.0])).collect();
    for (is_linear, length) in [(false, 5.0), (true, 5.0), (false, 1900.0), (true, 1900.0)] {
        let line = Along::Line { start: Point::new(0.0, 0.0), end: Point::new(length, 0.0) };
        // The stops' colours are given in sRGB, and mixed in light.
        let gradient = Gradient::new(line, Spread::Reflect, &stops, is_linear);
        let shown = strip(2000, Brush::Gradient(&gradient), &Transform::IDENTITY);
        let light =
            |v: f64| if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        let back =
            |v: f64| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        for (x, pixel) in (0u32..).zip(row(&shown, 0)) {
            let along = (f64::from(x) + 0.5) / length;
            let along = 1.0 - (along.rem_euclid(2.0) - 1.0).abs();
            let pair = stops.windows(2).find(|pair| along <= pair[1].0).unwrap();
            let part = (along - pair[0].0) / (pair[1].0 - pair[0].0);
            for (channel, byte) in pixel.into_iter().enumerate() {
                let (from, to) = (pair[0].1[channel], pair[1].1[channel]);
                let value = if is_linear {
                    back(light(from) + (light(to) - light(from)) * part)
                } else {
                    from + (to - from) * part
                };
                let off = (f64::from(byte) - value * 255.0).abs();
                assert!(off <= 0.5001, "{is_linear} {length} {x} {channel}: {byte}, {value}");
            }
        }
    }
}

#[test]
fn opacity_changes_beside_the_colour() {
    // From blue that is not there to red that is: half way, half of a colour half way between, on white.
    let hidden = [0.0, 0.0, 1.0, 0.0];
    let found = along(Spread::Pad, &[(0.0, hidden), (1.0, RED)], false);
    let [red, green, blue] = *found.get(15).unwrap();
    // At 0.55: opacity 140, colour 140, 0, 115.
    let over = |c: u32| (c * 140 + 255 * 115) / 255;
    let near = |a: u8, b: u32| u32::from(a).abs_diff(b) <= 1;
    assert!(
        near(red, over(140)) && near(green, over(0)) && near(blue, over(115)),
        "{red} {green} {blue}"
    );
}

/// The place along a gradient of ellipses at a point, read from its colour.
fn ellipse(
    centre: (f64, f64),
    origin: (f64, f64),
    radii: (f64, f64),
    spread: Spread,
    at: (f64, f64),
) -> [u8; 3] {
    let point = |(x, y): (f64, f64)| Point::new(x, y);
    let along =
        Along::Ellipse { centre: point(centre), origin: point(origin), radii: point(radii) };
    let gradient = Gradient::new(along, spread, &[(0.0, RED), (1.0, BLUE)], false);
    // The middle of the one pixel is the place that is asked for.
    let to_device = Transform::new(1.0, 0.0, 0.0, 1.0, 0.5 - at.0, 0.5 - at.1);
    *row(&strip(1, Brush::Gradient(&gradient), &to_device), 0).first().unwrap()
}

#[test]
fn of_ellipses_the_smallest_that_holds_a_place_counts() {
    use Spread::{Pad, Reflect, Repeat};
    let middle = (0.0, 0.0);
    let round = |at| ellipse(middle, middle, (10.0, 10.0), Pad, at);
    assert_eq!(
        (round((0.0, 0.0)), round((3.0, 4.0)), round((0.0, 30.0))),
        (between(0.0), between(0.5), between(1.0))
    );
    assert_eq!(ellipse(middle, middle, (10.0, 20.0), Pad, (0.0, 5.0)), between(0.25));
    // Begun at the left edge of the circle: at the right edge it is whole, and between as far as it has come.
    let edge = |at, spread| ellipse(middle, (-10.0, 0.0), (10.0, 10.0), spread, at);
    assert_eq!((edge((10.0, 0.0), Pad), edge((0.0, 0.0), Pad)), (between(1.0), between(0.5)));
    // Left of its beginning there is nothing: the last colour then, or in a mirrored one the first.
    assert_eq!((edge((-11.0, 0.0), Pad), edge((-11.0, 0.0), Repeat)), (between(1.0), between(1.0)));
    assert_eq!(edge((-11.0, 0.0), Reflect), between(0.0));
    // Begun outside, circles overlap, and two may have their edge on one place. From (−20, 0) towards a circle of 10 about
    // (0, 0): that of size s stands at 20s − 20, 10s wide. On the axis at −8 the right edge gets there at 30s = 12.
    let cone = |at, spread| ellipse(middle, (-20.0, 0.0), (10.0, 10.0), spread, at);
    assert_eq!(cone((-8.0, 0.0), Pad), between(0.4));
    // Further on than the whole one's edge, and mirrored: 30s = 45, s = 1.5, which is half way back.
    assert_eq!(cone((25.0, 0.0), Reflect), between(0.5));
    assert_eq!(cone((0.0, 40.0), Repeat), between(1.0));
    // Without width it is nowhere.
    assert_eq!(ellipse(middle, middle, (0.0, 10.0), Pad, (0.0, 0.0)), between(1.0));
}

#[test]
fn a_line_without_length_is_past_its_end() {
    let line = Along::Line { start: Point::new(5.0, 5.0), end: Point::new(5.0, 5.0) };
    let gradient = Gradient::new(line, Spread::Pad, &[(0.0, RED), (1.0, BLUE)], false);
    let pixmap = strip(4, Brush::Gradient(&gradient), &Transform::IDENTITY);
    assert_eq!(row(&pixmap, 0), [between(1.0); 4]);
}

/// Four pixels in a row: black, grey of a third, grey of two thirds, white.
fn four() -> Picture {
    Picture::new(4, 1, Samples::Grey, vec![0, 85, 170, 255]).unwrap()
}

/// The greys of a strip painted with the four pixels, each as large as one of the strip's.
fn tiled(width: u32, moved: f64, scale: f64, repeat: (Repeat, bool)) -> Vec<u8> {
    let mut picture = four();
    let to_device = Transform::new(scale, 0.0, 0.0, 1.0, moved, 0.0);
    let whole = [0.0, 0.0, 4.0, 1.0];
    let tiles =
        Tiles::new(&mut picture, whole, whole, repeat, &to_device, &mut Budget::new(1 << 20))
            .unwrap();
    let pixmap = strip(width, Brush::Tiles(&tiles), &to_device);
    row(&pixmap, 0).iter().map(|c| *c.first().unwrap()).collect()
}

#[test]
fn a_picture_is_laid_pixel_on_pixel() {
    let across = Repeat::Flip { across: true, down: false };
    let down = Repeat::Flip { across: false, down: true };
    let tile = [0, 85, 170, 255];
    let back = [255, 170, 85, 0];
    let thrice = |a: [u8; 4], b: [u8; 4], c: [u8; 4]| [a, b, c].concat();
    assert_eq!(tiled(12, 4.0, 1.0, (Repeat::Tile, false)), thrice(tile, tile, tile));
    assert_eq!(tiled(12, 4.0, 1.0, (across, false)), thrice(back, tile, back));
    assert_eq!(tiled(12, 4.0, 1.0, (down, false)), thrice(tile, tile, tile));
    // Once only, and white paper on either side.
    assert_eq!(tiled(12, 4.0, 1.0, (Repeat::None, false)), thrice([255; 4], tile, [255; 4]));
}

#[test]
fn between_pixels_a_picture_is_smooth() {
    // Moved by half a pixel, every one is the mean of two; and at the edge what is beyond it is the edge again.
    assert_eq!(tiled(4, 0.5, 1.0, (Repeat::Tile, false)), [0, 43, 128, 213]);
    // For a drawing that is a tile by itself, it is the other side.
    assert_eq!(tiled(4, 0.5, 1.0, (Repeat::Tile, true)), [128, 43, 128, 213]);
    // Twice as large, places a quarter and three quarters of the way.
    let large = tiled(8, 0.0, 2.0, (Repeat::Tile, false));
    assert_eq!(large, [0, 21, 64, 106, 149, 191, 234, 255]);
}

#[test]
fn made_smaller_a_picture_is_averaged() {
    // A chessboard whose fields are pixels, at a sixteenth of its size: grey everywhere, whatever pixel is looked at.
    let data = (0..64 * 64).map(|i| if (i / 64 + i % 64) % 2 == 0 { 255 } else { 0 }).collect();
    let mut picture = Picture::new(64, 64, Samples::Grey, data).unwrap();
    let to_device = Transform::new(1.0 / 16.0, 0.0, 0.0, 1.0 / 16.0, 0.0, 0.0);
    let whole = [0.0, 0.0, 64.0, 64.0];
    let mut budget = Budget::new(1 << 20);
    let tiles =
        Tiles::new(&mut picture, whole, whole, (Repeat::None, false), &to_device, &mut budget)
            .unwrap();
    let pixmap = strip(4, Brush::Tiles(&tiles), &to_device);
    assert_eq!(row(&pixmap, 0), [[128; 3]; 4]);
    // Every pixel of it was looked at, and that was charged.
    assert!(budget.remaining() < (1 << 20) - 64 * 64, "{}", budget.remaining());
    let few = Tiles::new(
        &mut picture,
        whole,
        whole,
        (Repeat::None, false),
        &to_device,
        &mut Budget::new(4000),
    );
    // The smaller copies are kept, so that the second time costs no more than a look.
    assert!(few.is_ok());
    assert_eq!(picture.bytes(), 64 * 64 + 32 * 32 + 16 * 16 + 8 * 8 + 4 * 4);
    let mut picture = Picture::new(64, 64, Samples::Grey, vec![0; 64 * 64]).unwrap();
    let mut budget = Budget::new(4000);
    let how = (Repeat::None, false);
    let few = Tiles::new(&mut picture, whole, whole, how, &to_device, &mut budget);
    assert_eq!(few.err(), Some(Exhausted));
    // An odd side: three black and two white, at a fifth, are two fifths of white. The last one is half a pair.
    let mut five = Picture::new(5, 1, Samples::Grey, vec![0, 0, 0, 255, 255]).unwrap();
    let to_device = Transform::new(0.2, 0.0, 0.0, 1.0, 0.0, 0.0);
    let whole = [0.0, 0.0, 5.0, 1.0];
    let tiles = Tiles::new(
        &mut five,
        whole,
        whole,
        (Repeat::Tile, true),
        &to_device,
        &mut Budget::new(1 << 20),
    )
    .unwrap();
    let [grey, ..] = *row(&strip(1, Brush::Tiles(&tiles), &to_device), 0).first().unwrap();
    assert!((85..=128).contains(&grey), "{grey}");
}

#[test]
fn a_part_of_a_picture_may_be_all_or_more() {
    let mut picture = four();
    let mut with = |viewbox: [f64; 4]| {
        let viewport = [0.0, 0.0, 4.0, 1.0];
        let how = (Repeat::Tile, false);
        let tiles = Tiles::new(
            &mut picture,
            viewbox,
            viewport,
            how,
            &Transform::IDENTITY,
            &mut Budget::new(1 << 20),
        )
        .unwrap();
        let pixmap = strip(4, Brush::Tiles(&tiles), &Transform::IDENTITY);
        row(&pixmap, 0).iter().map(|c| *c.first().unwrap()).collect::<Vec<_>>()
    };
    // The two in the middle, twice as large.
    assert_eq!(with([1.0, 0.0, 2.0, 1.0]), [64, 106, 149, 191]);
    // Twice as much as there is: every other one, and past the edge nothing.
    let [first, second, third, fourth] = with([0.0, 0.0, 8.0, 1.0]).try_into().unwrap();
    assert!((40..=46).contains(&first) && (210..=216).contains(&second), "{first} {second}");
    assert_eq!((third, fourth), (255, 255));
}

#[test]
fn what_is_not_there_does_not_colour_its_neighbours() {
    // Red, and beside it nothing at all, whose colour is written as black: between them fainter red, and not darker.
    let mut picture = Picture::new(2, 1, Samples::Rgba, vec![255, 0, 0, 255, 0, 0, 0, 0]).unwrap();
    let whole = [0.0, 0.0, 2.0, 1.0];
    let to_device = Transform::new(1.0, 0.0, 0.0, 1.0, -0.5, 0.0);
    let tiles = Tiles::new(
        &mut picture,
        whole,
        whole,
        (Repeat::None, false),
        &to_device,
        &mut Budget::new(1 << 20),
    )
    .unwrap();
    let pixmap = strip(1, Brush::Tiles(&tiles), &to_device);
    let [red, green, blue] = *row(&pixmap, 0).first().unwrap();
    assert_eq!((red, green), (255, blue));
    assert!((126..=129).contains(&green), "{green}");
}

#[test]
fn every_kind_of_samples_shows_the_same() {
    // Two pixels, each kind in its own bytes: a grey, and one half of it through which the paper is seen.
    let shown = |samples, data: &[u8]| {
        let mut picture = Picture::new(2, 1, samples, data.to_vec()).unwrap();
        let whole = [0.0, 0.0, 2.0, 1.0];
        let how = (Repeat::None, false);
        // As it is, and at half its size.
        [1.0, 0.5].map(|scale| {
            let to_device = Transform::new(scale, 0.0, 0.0, 1.0, 0.0, 0.0);
            let mut budget = Budget::new(1 << 20);
            let tiles =
                Tiles::new(&mut picture, whole, whole, how, &to_device, &mut budget).unwrap();
            row(&strip(2, Brush::Tiles(&tiles), &to_device), 0)
        })
    };
    let grey = |v: u8| [v; 3];
    let whole = [vec![grey(100), grey(200)], vec![grey(150), grey(255)]];
    assert_eq!(shown(Samples::Grey, &[100, 200]), whole);
    assert_eq!(shown(Samples::Rgb, &[100, 100, 100, 200, 200, 200]), whole);
    assert_eq!(shown(Samples::GreyAlpha, &[100, 255, 200, 255]), whole);
    assert_eq!(shown(Samples::Rgba, &[100, 100, 100, 255, 200, 200, 200, 255]), whole);
    // 51 of 255 is a fifth: a fifth of black over white.
    let [first, _] = shown(Samples::GreyAlpha, &[100, 255, 0, 51]);
    assert_eq!(first, [grey(100), grey(204)]);
    let [first, _] = shown(Samples::Rgba, &[100, 100, 100, 255, 0, 0, 0, 51]);
    assert_eq!(first, [grey(100), grey(204)]);
}

#[test]
fn pictures_have_as_many_pixels_as_they_say() {
    assert!(Picture::new(2, 2, Samples::Rgb, vec![0; 11]).is_none());
    assert!(Picture::new(0, 0, Samples::Grey, vec![]).is_none());
    assert!(Picture::new(u32::MAX, u32::MAX, Samples::Rgba, vec![0; 4]).is_none());
    let mut layer = Pixmap::transparent(2, 1).unwrap();
    let within = [Brush::Plain(Rgb([10, 20, 30]))];
    let mut half = Path::new();
    half.rect(0.0, 0.0, 1.0, 1.0);
    let place = Within::Fill { path: &half, ctm: &Transform::IDENTITY, rule: FillRule::NonZero };
    let brush = (*within.first().unwrap(), &Transform::IDENTITY);
    paint_with(&mut layer, &place, brush, Ink::PLAIN, &Clip::none(), &mut Budget::new(1000))
        .unwrap();
    let picture = Picture::of(&layer).unwrap();
    assert_eq!(picture.size(), (2, 1));
}

#[test]
fn a_brush_pressed_flat_paints_nothing() {
    let line = Along::Line { start: Point::new(0.0, 0.0), end: Point::new(1.0, 0.0) };
    let gradient = Gradient::new(line, Spread::Pad, &[(0.0, RED)], false);
    let flat = Transform::new(1.0, 1.0, 1.0, 1.0, 0.0, 0.0);
    assert_eq!(row(&strip(2, Brush::Gradient(&gradient), &flat), 0), [[255; 3]; 2]);
    // And too little work is an error.
    let mut pixmap = Pixmap::new(100, 100, Rgb::WHITE).unwrap();
    let mut budget = Budget::new(20_000);
    let result = paint(&mut pixmap, Brush::Gradient(&gradient), &Transform::IDENTITY, &mut budget);
    assert_eq!(result, Err(Exhausted));
}

#[test]
fn a_picture_is_the_same_painted_whole_or_pixel_by_pixel() {
    // What is painted in one go is made a row at a time, and what is one pixel by itself.
    const SIDE: u32 = 24;
    let data = |count: u32| -> Vec<u8> {
        (0..SIDE * SIDE * count).map(|i| u8::try_from(i * 7919 / 13 % 256).unwrap()).collect()
    };
    let all = f64::from(SIDE);
    let (as_it_is, larger, smaller) = (
        Transform::new(1.0, 0.0, 0.0, 1.0, 0.0, 0.0),
        Transform::new(1.7, 0.0, 0.0, 2.3, 3.4, -5.2),
        Transform::new(0.6, 0.0, 0.0, 0.4, 2.2, 1.9),
    );
    let mirrored = Transform::new(-0.9, 0.0, 0.0, 1.1, 20.0, 0.5);
    let far_smaller = Transform::new(0.2, 0.0, 0.0, 0.7, 0.3, 0.3);
    let both = Repeat::Flip { across: true, down: true };
    for (samples, count) in
        [(Samples::Grey, 1), (Samples::GreyAlpha, 2), (Samples::Rgb, 3), (Samples::Rgba, 4)]
    {
        for to_device in [as_it_is, larger, smaller, mirrored, far_smaller] {
            for (repeat, viewbox) in [
                (Repeat::None, [0.0, 0.0, all, all]),
                (Repeat::Tile, [3.0, 2.0, 11.0, 13.0]),
                (both, [-4.0, 5.0, all, 30.0]),
            ] {
                let mut picture = Picture::new(SIDE, SIDE, samples, data(count)).unwrap();
                let viewport = [1.0, 2.0, 15.0, 17.0];
                let how = (repeat, false);
                let mut budget = Budget::new(1 << 30);
                let tiles =
                    Tiles::new(&mut picture, viewbox, viewport, how, &to_device, &mut budget)
                        .unwrap();
                let mut paint = |pixmap: &mut Pixmap, [x, y, wide, high]: [f64; 4]| {
                    let mut path = Path::new();
                    path.rect(x, y, wide, high);
                    let ctm = Transform::IDENTITY;
                    let within = Within::Fill { path: &path, ctm: &ctm, rule: FillRule::NonZero };
                    let brush = (Brush::Tiles(&tiles), &to_device);
                    paint_with(pixmap, &within, brush, Ink::PLAIN, &Clip::none(), &mut budget)
                        .unwrap();
                };
                let mut whole = Pixmap::new(SIDE, SIDE, Rgb::WHITE).unwrap();
                paint(&mut whole, [0.0, 0.0, all, all]);
                let mut single = Pixmap::new(SIDE, SIDE, Rgb::WHITE).unwrap();
                for y in 0..SIDE {
                    for x in 0..SIDE {
                        paint(&mut single, [x.into(), y.into(), 1.0, 1.0]);
                    }
                }
                let near = |(a, b): (&u8, &u8)| a.abs_diff(*b) <= 1;
                assert!(
                    whole.data().iter().zip(single.data()).all(near),
                    "{samples:?} {to_device:?} {repeat:?}"
                );
            }
        }
    }
}

#[test]
fn what_lies_beside_a_part_of_a_picture_does_not_show() {
    // The left half is black, the right half white; of the left half a tile is made much smaller than a pixel.
    let data = (0..64 * 64).map(|i| if i % 64 < 32 { 0 } else { 255 }).collect();
    let mut picture = Picture::new(64, 64, Samples::Grey, data).unwrap();
    let (part, place) = ([0.0, 0.0, 32.0, 32.0], [0.0, 0.0, 0.25, 0.25]);
    let how = (Repeat::Tile, false);
    let mut budget = Budget::new(1 << 20);
    let tiles =
        Tiles::new(&mut picture, part, place, how, &Transform::IDENTITY, &mut budget).unwrap();
    let [darkest, ..] =
        *row(&strip(3, Brush::Tiles(&tiles), &Transform::IDENTITY), 0).get(1).unwrap();
    assert!(darkest < 20, "{darkest}");
}

#[test]
fn a_picture_squeezed_one_way_stays_sharp_the_other() {
    // Eight rows, black and white in turn, and forty pixels long: at a sixth of its length each row is still its own.
    let data = (0..40 * 8).map(|i| if i / 40 % 2 == 0 { 0 } else { 255 }).collect();
    let mut picture = Picture::new(40, 8, Samples::Grey, data).unwrap();
    let whole = [0.0, 0.0, 40.0, 8.0];
    let to_device = Transform::new(1.0 / 6.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    let mut budget = Budget::new(1 << 20);
    let how = (Repeat::None, false);
    let tiles = Tiles::new(&mut picture, whole, whole, how, &to_device, &mut budget).unwrap();
    let mut pixmap = Pixmap::new(6, 8, Rgb::WHITE).unwrap();
    let mut all = Path::new();
    all.rect(0.0, 0.0, 6.0, 8.0);
    let within = Within::Fill { path: &all, ctm: &Transform::IDENTITY, rule: FillRule::NonZero };
    let brush = (Brush::Tiles(&tiles), &to_device);
    paint_with(&mut pixmap, &within, brush, Ink::PLAIN, &Clip::none(), &mut budget).unwrap();
    let rows: Vec<u8> = (0..8).map(|y| *row(&pixmap, y).get(2).unwrap().first().unwrap()).collect();
    assert!(
        rows.iter().zip([0u8, 255].iter().cycle()).all(|(a, b)| a.abs_diff(*b) <= 1),
        "{rows:?}"
    );
}
