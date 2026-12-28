//! Brushes that are more than a colour (ECMA-388 §13), as they are written.

use crate::colour::{Tint, tint};
use crate::{Error, READ_WORK};
use mainsheet_raster::{
    Along, Area, Budget, Channels, Gradient, Path, Point, Repeat, Segment, Spread, Transform,
};
use mainsheet_xps_syntax::values;
use mainsheet_xps_syntax::{Attribute, NodeId, Tree};

/// A side of a drawing's picture in whole pixels: one at least, and no more than any memory holds.
pub(crate) fn whole(side: f64) -> u32 {
    // (Sides of more pixels than this are never made: far more than can be seen.)
    const MOST: f64 = 1e9;
    let rounded = side.round().clamp(1.0, MOST);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "1 to a thousand million, as just seen to; a number that is none becomes 0"
    )]
    let side = rounded as u32;
    side.max(1)
}

/// Whether each tile begins and ends at whole pixels of the device, and upright, so that the pixels of a picture made for it
/// are the page's own.
pub(crate) fn is_even(to_device: &Transform, [left, top, wide, high]: [f64; 4]) -> bool {
    /// How far from a whole pixel is no part of one that can be seen.
    const NEAR: f64 = 1.0 / 256.0;
    let is_whole = |v: f64| (v - v.round()).abs() <= NEAR;
    let is_upright = to_device.b.abs() + to_device.c.abs() <= f64::EPSILON;
    let corner = to_device.apply(Point::new(left, top));
    is_upright
        && [corner.x, corner.y, to_device.a * wide, to_device.d * high].into_iter().all(is_whole)
}

/// A rectangle as it lies on the device, its sides moved to the nearest edges of pixels; `None` if it stands there turned.
pub(crate) fn on_pixels(rectangle: &Path, to_device: &Transform) -> Option<Path> {
    if to_device.b.abs() + to_device.c.abs() > f64::EPSILON {
        return None;
    }
    let mut corners = rectangle.segments().iter().filter_map(|segment| match *segment {
        Segment::MoveTo(p) | Segment::LineTo(p) => Some(to_device.apply(p)),
        Segment::CurveTo(..) | Segment::Close => None,
    });
    let first = corners.next()?;
    let opposite = corners.nth(1)?;
    let (left, top) = (first.x.round(), first.y.round());
    let mut out = Path::new();
    out.rect(left, top, opposite.x.round() - left, opposite.y.round() - top);
    Some(out)
}

/// Units of work for a stop of a gradient, besides its text: put in its order, and its light worked out.
const STOP_WORK: usize = 150;

/// A gradient (§13.5 and §13.6), and whether one of its colours is by a profile.
///
/// # Errors
/// [`Error::Exhausted`] when the budget runs out.
pub(crate) fn gradient(
    tree: &Tree,
    brush: NodeId,
    budget: &mut Budget,
) -> Result<(Gradient, bool), Error> {
    let get = |attribute| tree.attribute(brush, attribute).unwrap_or_default();
    let point = |attribute| {
        let (x, y) = values::point(get(attribute)).unwrap_or_default();
        Point::new(x, y)
    };
    let number = |attribute| values::number(get(attribute)).unwrap_or(0.0);
    let along = if tree.attribute(brush, Attribute::StartPoint).is_some() {
        Along::Line { start: point(Attribute::StartPoint), end: point(Attribute::EndPoint) }
    } else {
        Along::Ellipse {
            centre: point(Attribute::Center),
            origin: point(Attribute::GradientOrigin),
            radii: Point::new(number(Attribute::RadiusX), number(Attribute::RadiusY)),
        }
    };
    let spread = match get(Attribute::SpreadMethod).trim() {
        "Reflect" => Spread::Reflect,
        "Repeat" => Spread::Repeat,
        _ => Spread::Pad,
    };
    let mut stops: Vec<(f64, Channels)> = Vec::new();
    let mut by_profile = false;
    // The stops stand in a property, which stands in the brush.
    for (stop, _) in tree.children(brush).flat_map(|(property, _)| tree.children(property)) {
        let text = tree.weight(stop).saturating_mul(READ_WORK);
        budget.spend_usize(text.saturating_add(STOP_WORK))?;
        let said = tree.attribute(stop, Attribute::Offset).and_then(values::number);
        let color = tree.attribute(stop, Attribute::Color).and_then(values::color);
        let (Some(place), Some(color)) = (said, color) else { continue };
        let (Tint { colour, opacity }, is_by_profile) = tint(&color);
        by_profile |= is_by_profile;
        let [red, green, blue] = colour.0.map(|channel| f64::from(channel) / 255.0);
        stops.push((place, [red, green, blue, opacity]));
    }
    let is_linear = get(Attribute::ColorInterpolationMode).trim() == "ScRgbLinearInterpolation";
    Ok((Gradient::new(along, spread, &stops, is_linear), by_profile))
}

/// Which part of a picture or drawing fills which place, and how that is repeated (§13.4).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tiling {
    /// Left, top, width and height.
    pub(crate) viewbox: [f64; 4],
    pub(crate) viewport: [f64; 4],
    pub(crate) repeat: Repeat,
}

/// The part of a picture that a viewbox says. One without a side shows what lies on that line, or at that point (§18.7.2), and
/// is given a very small one, in units.
fn part_of([left, top, width, height]: [f64; 4]) -> [f64; 4] {
    /// A hundredth of a unit is 1/9600 inch: less than any screen shows, and enough to reckon with.
    const NEXT_TO_NOTHING: f64 = 0.01;
    [left, top, width.max(NEXT_TO_NOTHING), height.max(NEXT_TO_NOTHING)]
}

impl Tiling {
    /// `None` for one whose place has no width or no height: it has one colour everywhere (§18.7.1).
    pub(crate) fn of(tree: &Tree, brush: NodeId) -> Option<Self> {
        let get = |attribute| tree.attribute(brush, attribute).unwrap_or_default();
        let viewbox = part_of(values::rectangle(get(Attribute::Viewbox))?);
        let viewport @ [_, _, wide, high] = values::rectangle(get(Attribute::Viewport))?;
        if wide <= 0.0 || high <= 0.0 {
            return None;
        }
        let repeat = match get(Attribute::TileMode).trim() {
            "Tile" => Repeat::Tile,
            "FlipX" => Repeat::Flip { across: true, down: false },
            "FlipY" => Repeat::Flip { across: false, down: true },
            "FlipXY" => Repeat::Flip { across: true, down: true },
            _ => Repeat::None,
        };
        Some(Self { viewbox, viewport, repeat })
    }

    /// The part that a brush shows, once, all over `place`; `known` is what it says, if its own place has a size.
    pub(crate) fn filling(
        tree: &Tree,
        brush: NodeId,
        known: Option<Self>,
        place: [f64; 4],
    ) -> Self {
        let viewbox = known.map_or_else(
            || {
                let text = tree.attribute(brush, Attribute::Viewbox).unwrap_or_default();
                part_of(values::rectangle(text).unwrap_or_default())
            },
            |known| known.viewbox,
        );
        Self { viewbox, viewport: place, repeat: Repeat::None }
    }

    /// Takes the viewbox to a picture of this many pixels.
    pub(crate) fn to_picture(self, width: u32, height: u32) -> Transform {
        let [left, top, wide, high] = self.viewbox;
        let (across, down) = (f64::from(width) / wide, f64::from(height) / high);
        Transform::new(across, 0.0, 0.0, down, -left * across, -top * down)
    }

    /// The places of the tiles that can be seen in `area`, which `back` takes to the brush's space, each as a path; and what
    /// takes the viewbox there.
    pub(crate) fn tiles(
        self,
        area: Area,
        back: &Transform,
    ) -> impl Iterator<Item = (Path, Transform)> {
        let [left, top, wide, high] = self.viewport;
        let (x0, y0) = (f64::from(area.x), f64::from(area.y));
        let (x1, y1) = (x0 + f64::from(area.width), y0 + f64::from(area.height));
        let corners =
            [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| back.apply(Point::new(x, y)));
        let reach = |of: fn(Point) -> f64, begin: f64, side: f64| {
            let places = corners.map(|corner| (of(corner) - begin) / side);
            let least = places.iter().copied().fold(f64::INFINITY, f64::min).floor();
            let most = places.iter().copied().fold(f64::NEG_INFINITY, f64::max).floor();
            if self.repeat == Repeat::None {
                (least.max(0.0), most.min(0.0))
            } else {
                (least, most)
            }
        };
        let (first, last) = (reach(|p| p.x, left, wide), reach(|p| p.y, top, high));
        // Counted in whole numbers that a float holds exactly; there are few, or the budget ends them.
        let count = move |(least, most): (f64, f64)| {
            std::iter::successors(Some(least), |at| Some(at + 1.0))
                .take_while(move |at| *at <= most)
        };
        count(last).flat_map(move |row| count(first).map(move |column| self.tile(column, row)))
    }

    fn tile(self, column: f64, row: f64) -> (Path, Transform) {
        let [left, top, wide, high] = self.viewport;
        let [box_left, box_top, width, height] = self.viewbox;
        let is_odd = |at: f64| (at / 2.0).fract().abs() > 0.25;
        let (flips_x, flips_y) = match self.repeat {
            Repeat::Flip { across, down } => (across && is_odd(column), down && is_odd(row)),
            Repeat::None | Repeat::Tile => (false, false),
        };
        let (across, below) = (left + column * wide, top + row * high);
        let mut place = Path::new();
        place.rect(across, below, wide, high);
        // Mirrored, it begins at its other side and goes back.
        let side = |begin: f64, long: f64, from: f64, of: f64, flips: bool| {
            let scale = if flips { -long / of } else { long / of };
            (scale, if flips { begin + long } else { begin } - from * scale)
        };
        let (scale_x, move_x) = side(across, wide, box_left, width, flips_x);
        let (scale_y, move_y) = side(below, high, box_top, height, flips_y);
        (place, Transform::new(scale_x, 0.0, 0.0, scale_y, move_x, move_y))
    }
}
