#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::string_slice,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]
#![forbid(unsafe_code)]
//! PDF page content (docs/plan.md §4, M2): content streams interpreted into the raster core.
//!
//! M2 draws paths: construction, fills, strokes, dashes, clips, the graphics state, device
//! colour, and form `XObject`s. M4 adds text, and M5 sampled images with their masks. Anything else a page uses is recorded as a [`Feature`]: it is
//! skipped, and the accuracy check knows not to judge that page yet.
//!
//! A page's work is bounded twice over: the content lexer draws on a [`ContentMeter`] for every
//! byte it reads, and every operator, segment, cell and pixel draws on a raster [`Budget`].
//! When either runs out, rendering stops and the page so far is returned, marked
//! [`Feature::Exhausted`].
//!
//! [`ContentMeter`]: mainsheet_pdf_syntax::ContentMeter
//! [`Budget`]: mainsheet_raster::Budget

mod cmap;
mod colour;
mod exercise;
mod features;
mod finding;
mod fonts;
mod image;
mod interp;
mod jbig2;
mod jpeg;
mod jpx;
mod layers;
mod links;
mod outline;
mod predefined;
mod reading;
mod resources;
mod shading;
mod standin;
mod strings;

pub use exercise::{exercise_shading, exercise_tiling, exercise_transparency};
pub use features::{Feature, Features};
pub use finding::{Bounds, PageText, Unit};
pub use interp::{
    Options, RenderError, Rendered, Viewport, page_extent, render_page, render_switched,
};
pub use layers::{Layer, Listed, Switched, layers};
pub use links::{Links, Target};
pub use outline::{Entry, outline};
