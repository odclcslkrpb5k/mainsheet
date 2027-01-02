//! Headless rendering to an image file (`--render`): one page through the confined helper, the
//! pixels read back by the viewer, and written as PNG or PPM. For thumbnails and for any program
//! that wants a page as an image without running a PDF parser itself.

use std::path::PathBuf;

use mainsheet_ipc::Failure;

use crate::document::{self, Ended, Outcome};
use crate::helper::Spec;
use crate::image;
use crate::view::FRAMEBUFFER_SIDE;

/// How large to render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scale {
    /// At this many dots per inch.
    Dpi(u32),
    /// With the longer side this many pixels: a thumbnail's size.
    Size(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImageFormat {
    Png,
    Ppm,
}

/// What to render, and where to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Request {
    /// The page, from 0.
    pub(crate) page: u32,
    pub(crate) scale: Scale,
    pub(crate) format: ImageFormat,
    /// The file to write; `None` for stdout.
    pub(crate) output: Option<PathBuf>,
}

/// Pixels for `points` at `dpi_milli`, within the framebuffer.
fn side(points: f64, dpi_milli: u32) -> u32 {
    let px = (points * f64::from(dpi_milli) / 72_000.0).ceil();
    if px >= f64::from(FRAMEBUFFER_SIDE) {
        FRAMEBUFFER_SIDE
    } else if px >= 1.0 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked above to be within 1..FRAMEBUFFER_SIDE"
        )]
        let p = px as u32;
        p
    } else {
        1
    }
}

/// The resolution, in thousandths of a dpi, that gives a page of `size` points `scale`.
fn dpi_milli(size: (f64, f64), scale: Scale) -> u32 {
    match scale {
        Scale::Dpi(dpi) => dpi.saturating_mul(1000),
        Scale::Size(pixels) => {
            let longer = size.0.max(size.1).max(1.0);
            // Rounded down, so the longer side comes out at `pixels`, not one more.
            let dpi = (f64::from(pixels) * 72_000.0 / longer).floor();
            if dpi >= f64::from(u32::MAX) {
                u32::MAX
            } else if dpi >= 1.0 {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "checked above to be within 1..u32::MAX"
                )]
                let d = dpi as u32;
                d
            } else {
                1
            }
        }
    }
}

/// Renders `request.page` of `bytes` and returns the image file's bytes, with the features the
/// page used that are not drawn yet.
///
/// # Errors
/// Why there is no image: the document refused, the page missing, the render failed.
pub(crate) fn run(
    spec: Spec,
    bytes: Vec<u8>,
    request: &Request,
) -> Result<(Vec<u8>, Vec<&'static str>), Ended> {
    let pending = document::start(spec, &bytes);
    // Sealed into the memfd now: the viewer keeps no second copy of the file.
    drop(bytes);
    let opened = pending.and_then(document::Pending::finish);
    let mut doc = opened.map_err(|e| Ended::of(&e, None))?;
    let needed = usize::try_from(request.page).unwrap_or(usize::MAX).saturating_add(1);
    doc.make(needed, None).map_err(|e| e.to_string())?;
    let pages = doc.pages();
    if request.page >= pages {
        doc.close();
        return Err(Ended::Said(format!(
            "there is no page {}: the document has {pages}",
            request.page.saturating_add(1)
        )));
    }
    let size = doc.size(request.page);
    let dpi = dpi_milli(size, request.scale);
    let viewport = (0, 0, side(size.0, dpi), side(size.1, dpi));
    let result = match doc.render(request.page, dpi, viewport) {
        Outcome::Rendered { width, height, features } => doc
            .read_pixels(width, height)
            .map_err(|e| format!("cannot read the rendered page: {e}"))
            .and_then(|bgrx| {
                let file = match request.format {
                    ImageFormat::Png => image::png(width, height, &bgrx),
                    ImageFormat::Ppm => image::ppm(width, height, &bgrx),
                };
                file.map(|f| (f, features)).ok_or_else(|| "cannot encode the image".to_owned())
            }),
        Outcome::Failed(Failure::TooLarge) => Err("the page is too large to render".to_owned()),
        Outcome::Failed(Failure::OutOfMemory) => {
            Err("not enough memory to render the page".to_owned())
        }
        Outcome::Failed(Failure::Unreadable) => {
            Err("the page is not as its format has it, or takes too much work".to_owned())
        }
        Outcome::Failed(why) => Err(format!("the page could not be rendered ({why:?})")),
        Outcome::NotYet => Err("the page was not made".to_owned()),
        Outcome::Poisoned(why) => Err(format!("the page could not be rendered: {why}")),
    };
    doc.close();
    result.map_err(Ended::Said)
}
