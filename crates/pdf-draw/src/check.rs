//! The raster check: our render of every page against both oracles' (docs/plan.md §8).
//!
//! One line per page, worst verdict over the resolutions:
//!
//!   ok          we match both oracles
//!   triage      we match one oracle only (the line says which); the oracles' disagreement, or
//!               ours with one of them, is judged against ISO 32000-2
//!   FAIL        we match neither
//!   skip        the page uses something not drawn yet (the line names it); not judged
//!   no-verdict  no oracle rendered the page
//!   ok-refused  no oracle could open the document, and neither could we
//!
//! For every page that is not `ok` or `skip`, a strip (ours | `MuPDF` | `PDFium` | where we
//! differ from `MuPDF`) is written as a PNG next to the renders, to look at.

use std::path::Path;

use crate::compare::{DELTA_E, Difference, Image, difference, edge_mask};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Verdict {
    Ok,
    Refused,
    Skip,
    Unjudged,
    Triage,
    Fail,
}

impl Verdict {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Refused => "ok-refused",
            Self::Skip => "skip",
            Self::Unjudged => "no-verdict",
            Self::Triage => "triage",
            Self::Fail => "FAIL",
        }
    }
}

/// Whether either oracle rendered the document `name`.
pub(crate) fn any_oracle_succeeded(root: &Path, name: &str) -> bool {
    let status = crate::read(&root.join(name).join("status")).unwrap_or_default();
    String::from_utf8_lossy(&status).lines().any(|l| l.contains(" ok "))
}

fn load(path: &Path) -> Option<Image> {
    Image::from_ppm(&crate::read(path).ok()?)
}

fn short(d: &Difference) -> String {
    format!("{:.4}/{:.1}/{:.4}", d.fraction, d.max_delta_e, d.ink)
}

/// Judges one page at one resolution; writes a strip when it is not a match with both.
pub(crate) fn judge(root: &Path, name: &str, page: usize, dpi: &str) -> (Verdict, String) {
    let file = format!("page-{page}.ppm");
    let dir = root.join(name);
    let ours = load(&dir.join("mainsheet").join(dpi).join(&file));
    // An oracle that failed may have left a partial render: only a successful one counts.
    let status = crate::read(&dir.join("status")).unwrap_or_default();
    let succeeded = |oracle: &str| {
        String::from_utf8_lossy(&status).lines().any(|l| l.starts_with(&format!("{oracle} ok ")))
    };
    let oracle = |name: &str| {
        if succeeded(name) { load(&dir.join(name).join(dpi).join(&file)) } else { None }
    };
    let (mupdf, pdfium) = (oracle("mupdf"), oracle("pdfium"));
    let Some(ours) = ours else { return (Verdict::Fail, format!("{dpi}: no render of ours")) };
    let oracles: Vec<(&str, &Image)> = [("mupdf", mupdf.as_ref()), ("pdfium", pdfium.as_ref())]
        .into_iter()
        .filter_map(|(n, i)| Some((n, i?)))
        .collect();
    if oracles.is_empty() {
        return (Verdict::Unjudged, format!("{dpi}: no oracle render"));
    }
    let width = oracles.iter().map(|(_, i)| i.width).chain([ours.width]).min().unwrap_or(0);
    let height = oracles.iter().map(|(_, i)| i.height).chain([ours.height]).min().unwrap_or(0);
    let all: Vec<&Image> = oracles.iter().map(|(_, i)| *i).chain([&ours]).collect();
    let mask = edge_mask(&all, width, height);
    let mut matched = Vec::new();
    let mut details = Vec::new();
    for (oracle, image) in &oracles {
        let d = difference(&ours, image, &mask, (width, height));
        details.push(format!("{oracle} {}", short(&d)));
        if d.matches() {
            matched.push(*oracle);
        }
    }
    if let (Some(m), Some(p)) = (mupdf.as_ref(), pdfium.as_ref()) {
        details.push(format!("oracles {}", short(&difference(m, p, &mask, (width, height)))));
    }
    let verdict = match (matched.len(), oracles.len()) {
        (n, total) if n == total => Verdict::Ok,
        (0, _) => Verdict::Fail,
        _ => {
            details.push(format!("matches {}", matched.join(",")));
            Verdict::Triage
        }
    };
    if verdict != Verdict::Ok {
        let reference = mupdf.as_ref().or(pdfium.as_ref()).unwrap_or(&ours);
        let strip = strip(
            &[&ours, mupdf.as_ref().unwrap_or(&ours), pdfium.as_ref().unwrap_or(&ours)],
            reference,
            &ours,
            &mask,
            width,
            height,
        );
        let png = crate::png::encode(width.saturating_mul(4), height, &strip);
        let _written = std::fs::write(dir.join(format!("strip-{dpi}-page-{page}.png")), png);
    }
    (verdict, format!("{dpi}: {}", details.join(" ")))
}

/// Four panels side by side: the three renders, and the difference (red where ours differs
/// from the reference outside the mask, grey on the mask, a faint copy elsewhere).
fn strip(
    panels: &[&Image; 3],
    reference: &Image,
    ours: &Image,
    mask: &[bool],
    width: usize,
    height: usize,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(width.saturating_mul(height).saturating_mul(12));
    for y in 0..height {
        for panel in panels {
            for x in 0..width {
                out.extend_from_slice(&panel.pixel_at(x, y));
            }
        }
        for x in 0..width {
            let masked =
                mask.get(y.saturating_mul(width).saturating_add(x)).copied().unwrap_or(true);
            let (p, q) = (ours.pixel_at(x, y), reference.pixel_at(x, y));
            let px = if masked {
                [200, 200, 200]
            } else if crate::compare::delta_e(p, q) > DELTA_E {
                [255, 0, 0]
            } else {
                q.map(|c| 191u8.saturating_add(c / 4))
            };
            out.extend_from_slice(&px);
        }
    }
    out
}
