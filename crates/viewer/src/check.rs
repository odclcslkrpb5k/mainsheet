//! The headless check (`--check`): the viewer's own helper supervision, every page rendered once,
//! no window. The laugh-it-off gate runs hostile documents through it, so what it proves is
//! what ships: the lockdown check, deadlines, respawns and poisoning are the viewer's own.

use mainsheet_ipc::{Failure, Refusal};

use crate::document::{self, Ended, OpenError, Outcome};
use crate::helper::Spec;
use crate::view::FRAMEBUFFER_SIDE;

/// Pages checked at most: a hostile file may claim millions, each a render.
const MAX_PAGES: u32 = 200;

/// A page's side in pixels at `dpi`, within the framebuffer.
fn side(points: f64, dpi: u32) -> u32 {
    let px = (points * f64::from(dpi) / 72.0).ceil();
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

fn failure(f: Failure) -> &'static str {
    match f {
        Failure::NoSuchPage => "no-such-page",
        Failure::TooLarge => "too-large",
        Failure::OutOfMemory => "out-of-memory",
        Failure::BadRequest => "bad-request",
        Failure::Unreadable => "unreadable",
    }
}

/// Renders every page (up to [`MAX_PAGES`]) at `dpi` and reports one line each, then a summary.
///
/// # Errors
/// Only when the viewer cannot set up, or has a book before it that another viewer shows; a document's failures are in the report.
pub(crate) fn run(spec: Spec, bytes: Vec<u8>, dpi: u32) -> Result<Vec<String>, Ended> {
    let pending = document::start(spec, &bytes);
    // Sealed into the memfd now: the viewer keeps no second copy of the file.
    drop(bytes);
    let opened = pending.and_then(document::Pending::finish);
    // A program is run to its end, or until it has made more pages than are checked.
    let most = usize::try_from(MAX_PAGES).unwrap_or(0).saturating_add(1);
    let made = opened.and_then(|mut doc| doc.make(most, None).map(|()| doc));
    let mut doc = match made {
        Ok(doc) => doc,
        Err(OpenError::Setup(e)) => return Err(Ended::Said(e)),
        Err(OpenError::Refused(Refusal::Book)) => return Err(Ended::Book),
        Err(e @ (OpenError::Refused(_) | OpenError::Another(_))) => {
            return Ok(vec![format!("open: refused: {e}")]);
        }
        Err(
            e @ (OpenError::Fault(_)
            | OpenError::NotGiven
            | OpenError::CannotAsk(_)
            | OpenError::NoPages(_)),
        ) => {
            return Ok(vec![format!("open: failed: {e}")]);
        }
    };
    let mut lines = vec![format!(
        "open: {} pages{}{}",
        doc.pages(),
        if doc.repaired { ", repaired" } else { "" },
        if doc.encrypted { ", encrypted" } else { "" }
    )];
    let (mut ok, mut failed, mut poisoned) = (0u32, 0u32, 0u32);
    let checked = doc.pages().min(MAX_PAGES);
    let dpi_milli = dpi.saturating_mul(1000);
    for page in 0..checked {
        let (w, h) = doc.size(page);
        let viewport = (0, 0, side(w, dpi), side(h, dpi));
        let number = page.saturating_add(1);
        lines.push(match doc.render(page, dpi_milli, viewport) {
            Outcome::Rendered { width, height, features } => {
                ok = ok.saturating_add(1);
                let features = if features.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", features.join(","))
                };
                format!("page {number}: ok {width}x{height}{features}")
            }
            Outcome::Failed(f) => {
                failed = failed.saturating_add(1);
                format!("page {number}: failed {}", failure(f))
            }
            Outcome::NotYet => {
                failed = failed.saturating_add(1);
                format!("page {number}: not made")
            }
            Outcome::Poisoned(why) => {
                poisoned = poisoned.saturating_add(1);
                format!("page {number}: poisoned: {why}")
            }
        });
    }
    let respawns = doc.respawns();
    let skipped = doc.pages().saturating_sub(checked);
    if let Some(why) = doc.trouble() {
        lines.push(format!("end: {why}"));
    }
    doc.close();
    lines.push(format!(
        "summary: {ok} ok, {failed} failed, {poisoned} poisoned, {skipped} not checked, {respawns} respawns"
    ));
    Ok(lines)
}
