//! Borders of boxes, on whole pixels of the device, so that thin ones are sharp.

use super::{Onto, Place, Sides, meant};
use crate::paragraph::is_drawn;
use mainsheet_css::{BorderStyle, Colour, Px, Style};
use mainsheet_raster::{Exhausted, Path, Point, Transform};

/// One side of a border, in pixels of the device.
#[derive(Debug, Clone, Copy)]
struct Side {
    width: f64,
    kind: BorderStyle,
    colour: Colour,
}

/// From where to where within a border a stripe of it goes, for each side: 0 is the edge of the box.
type Stripe = ([f64; 4], [f64; 4]);

/// A colour so many hundredths of the way nearer to white: borders that look carved are lit from the left above.
fn lighter(colour: Colour, by: u32) -> Colour {
    let up = |channel: u8| {
        let more = u32::from(u8::MAX.saturating_sub(channel)).saturating_mul(by);
        // (Rounded.)
        let more = more.saturating_add(50) / 100;
        channel.saturating_add(u8::try_from(more).unwrap_or(u8::MAX))
    };
    Colour { red: up(colour.red), green: up(colour.green), blue: up(colour.blue), ..colour }
}

/// The colour of a side (above, right, below, left) of a box that lies deeper than what is around it, or higher.
fn shaded(colour: Colour, side: usize, is_deeper: bool) -> Colour {
    /// How much lighter than is said the side in the shadow is painted, and the lit one, in hundredths: as Chrome has them.
    const SHADOW: u32 = 20;
    const LIGHT: u32 = 87;
    let is_first = side == 0 || side == 3;
    lighter(colour, if is_first == is_deeper { SHADOW } else { LIGHT })
}

/// The stripes that a side is painted as, and their colours. `part` gives a stripe of each side's width.
fn stripes(one: Side, side: usize, widths: [f64; 4]) -> Vec<(Stripe, Colour)> {
    let none = [0.0; 4];
    let whole = (none, widths);
    let third = widths.map(|width| (width / 3.0).round().max(1.0).min(width));
    let middle = widths.map(|width| (width / 2.0).ceil());
    let rest = |from: [f64; 4]| {
        let mut ends = widths;
        for (end, by) in ends.iter_mut().zip(from) {
            *end -= by;
        }
        ends
    };
    let halves = |is_deeper: bool| {
        vec![
            ((none, middle), shaded(one.colour, side, is_deeper)),
            ((middle, widths), shaded(one.colour, side, !is_deeper)),
        ]
    };
    match one.kind {
        // (Thinner than three pixels there is no room between two lines.)
        BorderStyle::Double if one.width >= 3.0 => {
            vec![((none, third), one.colour), ((rest(third), widths), one.colour)]
        }
        BorderStyle::Inset => vec![(whole, shaded(one.colour, side, true))],
        BorderStyle::Outset => vec![(whole, shaded(one.colour, side, false))],
        BorderStyle::Groove => halves(true),
        BorderStyle::Ridge => halves(false),
        BorderStyle::None
        | BorderStyle::Hidden
        | BorderStyle::Solid
        | BorderStyle::Double
        | BorderStyle::Dotted
        | BorderStyle::Dashed => vec![(whole, one.colour)],
    }
}

/// The borders of a box that are there, above, right, below and left. `sides` are in pixels of the device.
pub(super) fn paint(
    [left, top, right, bottom]: Sides,
    style: &Style,
    has: [bool; 4],
    place: Place,
    onto: &mut Onto<'_>,
) -> Result<(), Exhausted> {
    let scale = place.to_device.a;
    let of = |has: bool, kind: BorderStyle, width: Px, said| {
        let width = if has && is_drawn(kind) { width.pixels() } else { 0.0 };
        // (One that is there is seen, however small the page is.)
        let width = if width > 0.0 { (width * scale).floor().max(1.0) } else { 0.0 };
        Side { width, kind, colour: meant(said, style) }
    };
    let [on_top, on_right, on_bottom, on_left] = has;
    let all = [
        of(on_top, style.border_top_style, style.border_top_width, style.border_top_color),
        of(on_right, style.border_right_style, style.border_right_width, style.border_right_color),
        of(
            on_bottom,
            style.border_bottom_style,
            style.border_bottom_width,
            style.border_bottom_color,
        ),
        of(on_left, style.border_left_style, style.border_left_width, style.border_left_color),
    ];
    let widths = all.map(|side| side.width);
    // The corners of a ring so far within the box.
    let ring = |[up, on_right, down, on_left]: [f64; 4]| {
        let ((x0, x1), (y0, y1)) = ((left + on_left, right - on_right), (top + up, bottom - down));
        [Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)]
    };
    // What has one colour is filled as one shape: else there would be a seam where two sides meet.
    let mut shapes: Vec<(Colour, Path)> = Vec::new();
    for (side, one) in all.into_iter().enumerate() {
        if one.width <= 0.0 || one.colour.alpha == 0 {
            continue;
        }
        for ((from, to), colour) in stripes(one, side, widths) {
            let corner = |ring: [Point; 4], at: usize| ring.into_iter().cycle().nth(at);
            let (outer, inner, next) = (ring(from), ring(to), side.saturating_add(1));
            let (Some(a), Some(b), Some(c), Some(d)) = (
                corner(outer, side),
                corner(outer, next),
                corner(inner, next),
                corner(inner, side),
            ) else {
                continue;
            };
            if !shapes.iter().any(|(known, _)| *known == colour) {
                shapes.push((colour, Path::new()));
            }
            let Some((_, path)) = shapes.iter_mut().find(|(known, _)| *known == colour) else {
                continue;
            };
            if matches!(one.kind, BorderStyle::Dashed | BorderStyle::Dotted) {
                dashes([a, b, c, d], one.width, one.kind == BorderStyle::Dotted, path);
            } else {
                quad([a, b, c, d], path);
            }
        }
    }
    let flat = Place { to_device: Transform::IDENTITY, ..place };
    for (colour, path) in shapes {
        onto.fill(&path, flat, colour)?;
    }
    Ok(())
}

fn quad([a, b, c, d]: [Point; 4], path: &mut Path) {
    path.move_to(a);
    path.line_to(b);
    path.line_to(c);
    path.line_to(d);
    path.close();
}

/// A border of pieces: squares, or three times as long as they are wide, with as much between them as is left over.
fn dashes([a, b, c, d]: [Point; 4], width: f64, is_dotted: bool, path: &mut Path) {
    /// How many pieces one border has at most: a page is no longer than this many of the narrowest.
    const MOST: u32 = 2000;
    let (length, long) = ((b - a).length(), if is_dotted { width } else { width * 3.0 });
    let fits = (length / long / 2.0).floor().clamp(0.0, f64::from(MOST));
    // (Where there is no room for two it is one line.)
    let long = if fits > 0.0 { long } else { length };
    let step = if fits > 0.0 { (length - long) / fits } else { length };
    let part =
        |from: Point, to: Point, at: f64| from + (to - from) * (at / length.max(f64::MIN_POSITIVE));
    for at in (0..=MOST).map(f64::from).take_while(|at| *at <= fits) {
        let from = (at * step).min(length);
        let to = (from + long).min(length);
        quad([part(a, b, from), part(a, b, to), part(d, c, to), part(d, c, from)], path);
    }
}
