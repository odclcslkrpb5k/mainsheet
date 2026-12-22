//! `JBIG2Decode` image data (ISO 32000-2 §7.4.7), decoded by `mainsheet-jbig2` into plain rows of
//! bits, so that images, stencils and masks need nothing more of their own.
//!
//! The decoder is allowed what the page's budget has left, and the page pays what it did whatever
//! came of it. Its bitmaps are bounded together, dictionaries included, before each is made.

use mainsheet_jbig2::{Error, Limits, decode_metered};
use mainsheet_pdf_syntax::{Decoded, Dict, Document, FilterError, ImageCodec, ImageData, Object};
use mainsheet_raster::{Budget, Exhausted};

/// Largest bitmap, in pixels: 2^26, as for a JPEG (a 600 dpi scan of an A3 sheet).
const MAX_PIXELS: u64 = 1 << 26;
/// Most memory the bitmaps of one decode may take together: 128 MiB, as for a JPEG.
const MAX_BYTES: u64 = 128 << 20;

/// `image`, with its JBIG2 data decoded if that is what it holds; `dict` is the image's, for its
/// size.
pub(crate) fn settle(
    doc: &Document<'_>,
    dict: &Dict,
    image: ImageData,
    budget: &mut Budget,
) -> Result<ImageData, Exhausted> {
    let params = match image.codec {
        Some((ImageCodec::Jbig2, params)) => params,
        other => return Ok(ImageData { data: image.data, codec: other }),
    };
    let side = |full: &[u8], short: &[u8]| {
        let value = dict.get(full).or_else(|| dict.get(short))?;
        doc.resolve(value).ok()?.as_int().and_then(|n| u32::try_from(n).ok())
    };
    let done = |data, problem| Ok(ImageData { data: Decoded { data, problem }, codec: None });
    let (Some(width), Some(height)) = (side(b"Width", b"W"), side(b"Height", b"H")) else {
        return done(Vec::new(), Some(FilterError::DamagedImage));
    };
    let globals = match params.get(b"JBIG2Globals").and_then(|g| doc.resolve(g).ok()) {
        Some(Object::Stream(stream)) => doc.stream_data(&stream).data,
        _ => Vec::new(),
    };
    budget.spend_usize(globals.len() / 64)?;
    let limits =
        Limits { max_pixels: MAX_PIXELS, max_bytes: MAX_BYTES, max_work: budget.remaining() };
    let mut work = 0;
    let decoded = decode_metered(&globals, &image.data.data, width, height, limits, &mut work);
    budget.spend(work)?;
    match decoded {
        Ok(page) => {
            // PDF has black as 0. The bits past a row's width turn too: nothing reads them.
            let mut data = page.data;
            for byte in &mut data {
                *byte = !*byte;
            }
            let damaged = (!page.complete).then_some(FilterError::DamagedImage);
            done(data, image.data.problem.or(damaged))
        }
        Err(Error::WorkLimit) => Err(Exhausted),
        Err(Error::TooLarge | Error::OutOfMemory | Error::Unsupported(_)) => {
            done(Vec::new(), Some(FilterError::Unsupported))
        }
        Err(Error::Corrupt(_)) => done(Vec::new(), Some(FilterError::DamagedImage)),
    }
}
