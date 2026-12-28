//! Transparent layers: a [`Pixmap`] of its own, painted into and then composited onto another,
//! once through a shape (a tiling pattern's cells, ISO 32000-2 §8.7.3) or whole at a place.

use crate::blend::brightness;
use crate::canvas::{Clip, Pixmap, Rgb, Texel};
use crate::coverage::{PixelBox, Span, Spans};
use crate::num::u32_to_i32;
use crate::shade::Inside;
use crate::{Budget, Exhausted, Ink};

/// The device pixels a layer stands for: its top left corner and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Area {
    /// The smallest that has both in it.
    #[must_use]
    pub fn with(&self, other: &Self) -> Self {
        let side = |from: i32, long: u32, other: i32, other_long: u32| {
            let end = |from: i32, long: u32| from.saturating_add(u32_to_i32(long));
            let begin = from.min(other);
            let end = end(from, long).max(end(other, other_long));
            (begin, u32::try_from(end.saturating_sub(begin)).unwrap_or(0))
        };
        let (x, width) = side(self.x, self.width, other.x, other.width);
        let (y, height) = side(self.y, self.height, other.y, other.height);
        Self { x, y, width, height }
    }
}

/// The pixels that painting `inside` through `clip` could touch; `None` if there are none.
///
/// # Errors
/// [`Exhausted`] when the budget runs out.
pub fn visible_area(
    pixmap: &Pixmap,
    inside: &Inside<'_>,
    clip: &Clip,
    budget: &mut Budget,
) -> Result<Option<Area>, Exhausted> {
    let b = inside.bounds(pixmap, clip, budget)?;
    let side = |lo: i32, hi: i32| u32::try_from(hi.saturating_sub(lo)).unwrap_or(0);
    let (width, height) = (side(b.x0, b.x1), side(b.y0, b.y1));
    Ok((!b.is_empty()).then_some(Area { x: b.x0, y: b.y0, width, height }))
}

/// Composites `layer`, whose top left pixel lies at device pixel `(x, y)`, onto `inside` in
/// `ink`, seen through `clip`.
///
/// # Errors
/// [`Exhausted`] when the budget runs out; what was painted until then stays.
pub fn paint_layer(
    pixmap: &mut Pixmap,
    inside: &Inside<'_>,
    layer: &Pixmap,
    (x, y): (i32, i32),
    ink: Ink,
    clip: &Clip,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let spans = inside.spans(pixmap, clip, budget)?;
    pixmap.paint_image(&spans, ink, clip, 0, budget, |px, py| {
        layer.texel(px.saturating_sub(x), py.saturating_sub(y))
    })
}

/// Composites a group's `layer`, lifted from `pixmap`, back onto it in `ink`, seen through `clip`.
///
/// # Errors
/// [`Exhausted`] when the budget runs out; what was painted until then stays.
pub fn paint_group(
    pixmap: &mut Pixmap,
    layer: &Pixmap,
    ink: Ink,
    clip: &Clip,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let spans = Spans::covering(&layer.area());
    pixmap.paint_image(&spans, ink, clip, 0, budget, |x, y| layer.texel(x, y))
}

/// `clip` narrowed by a soft mask whose group is `layer` (nothing, if it is `None`) on a pixmap like
/// `pixmap`: how much shows is the group's opacity or, with `paper`, its brightness when laid on
/// that; and of that what `levels` makes. Outside the layer the group is empty, and the paper bare.
///
/// # Errors
/// [`Exhausted`] when the budget runs out.
pub fn clip_to_mask(
    pixmap: &Pixmap,
    clip: &Clip,
    layer: Option<&Pixmap>,
    paper: Option<Rgb>,
    levels: &[u8; 256],
    budget: &mut Budget,
) -> Result<Clip, Exhausted> {
    let shown = |x: i32, y: i32| {
        let level = match (layer, paper) {
            (Some(layer), Some(paper)) => brightness(layer.sample_on(x, y, paper)),
            (Some(layer), None) => layer.sample(x, y).1,
            (None, Some(paper)) => brightness(paper.0),
            (None, None) => 0,
        };
        levels.get(usize::from(level)).copied().unwrap_or(0)
    };
    let empty = paper.map_or(0, |p| brightness(p.0));
    let all = clip.bounds().map_or(pixmap.area(), |b| b.intersect(&pixmap.area()));
    // Where the group is empty and that shows nothing, there is nothing to work out, unless what is
    // hidden there still knocks out what was painted before.
    let area = match (levels.get(usize::from(empty)), layer) {
        _ if pixmap.minds_shape() => all,
        (Some(0), Some(layer)) => all.intersect(&layer.area()),
        (Some(0), None) => PixelBox { x0: 0, y0: 0, x1: 0, y1: 0 },
        _ => all,
    };
    let (width, height) = pixmap.reach();
    let spans = Spans::covering(&area);
    let seen = clip.intersect_samples(width, height, &spans, budget, |x, y| {
        Texel::solid([0; 3], shown(x, y))
    })?;
    Ok(if pixmap.minds_shape() { seen.outlined_by(clip) } else { seen })
}

/// Budget for each row of a layer placed, besides its pixels: its span is made and walked.
const ROW_COST: u64 = 8;

/// Composites the whole of `layer` with its top left pixel at `(x, y)`.
///
/// # Errors
/// [`Exhausted`] when the budget runs out; what was painted until then stays.
pub fn place_layer(
    pixmap: &mut Pixmap,
    layer: &Pixmap,
    (x, y): (i32, i32),
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let top = y.max(0);
    let bottom = y.saturating_add(u32_to_i32(layer.height())).min(u32_to_i32(pixmap.height()));
    let len = u32_to_i32(layer.width());
    if x >= u32_to_i32(pixmap.width()) || x.saturating_add(len) <= 0 || top >= bottom {
        return Ok(());
    }
    // A span is made for each row, however few of its pixels show.
    budget.spend(u64::from(top.abs_diff(bottom)).saturating_mul(ROW_COST))?;
    let spans = (top..bottom).map(|y| Span { y, x, len, alpha: u8::MAX }).collect();
    pixmap.paint_image(&Spans { spans }, Ink::PLAIN, &Clip::none(), 0, budget, |px, py| {
        layer.texel(px.saturating_sub(x), py.saturating_sub(y))
    })
}
