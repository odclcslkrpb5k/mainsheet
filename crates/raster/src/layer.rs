//! Transparent layers: a [`Pixmap`] of its own, painted into and then composited onto another,
//! once through a shape (a tiling pattern's cells, ISO 32000-2 §8.7.3) or whole at a place.

use crate::canvas::{Clip, Pixmap};
use crate::coverage::{Span, Spans};
use crate::num::u32_to_i32;
use crate::shade::Inside;
use crate::{Budget, Exhausted};

/// The device pixels a layer stands for: its top left corner and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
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

/// Composites `layer`, whose top left pixel lies at device pixel `(x, y)`, onto `inside` at
/// opacity `alpha`, seen through `clip`.
///
/// # Errors
/// [`Exhausted`] when the budget runs out; what was painted until then stays.
pub fn paint_layer(
    pixmap: &mut Pixmap,
    inside: &Inside<'_>,
    layer: &Pixmap,
    (x, y): (i32, i32),
    alpha: f64,
    clip: &Clip,
    budget: &mut Budget,
) -> Result<(), Exhausted> {
    let spans = inside.spans(pixmap, clip, budget)?;
    pixmap.paint_image(&spans, alpha, clip, 0, budget, |px, py| {
        layer.sample(px.saturating_sub(x), py.saturating_sub(y))
    })
}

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
    let spans = (top..bottom).map(|y| Span { y, x, len, alpha: u8::MAX }).collect();
    pixmap.paint_image(&Spans { spans }, 1.0, &Clip::none(), 0, budget, |px, py| {
        layer.sample(px.saturating_sub(x), py.saturating_sub(y))
    })
}
