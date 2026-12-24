//! Pixel comparison against the oracles (claude-notes/accuracy.md, docs/plan.md §8).
//!
//! Two renders of a page are compared over their common area (the oracles' sizes may differ by
//! a pixel). Edges, where any of the renders changes sharply between neighbours, are masked
//! after growing them by one pixel: anti-aliasing differs between renderers by design, and an
//! edge a pixel away is not a different picture. Everywhere else a pixel differs when its
//! CIEDE2000 distance exceeds [`DELTA_E`]; two renders match when at most [`MATCH_FRACTION`]
//! of the unmasked pixels differ. Where edges would hide nearly all of a page, as in a photo drawn
//! small, nothing is masked: a comparison of nothing says that all is well.
//!
//! Small text is all edge, so the mask hides it whole: a page of wrong letters would match. So the
//! page is also cut into boxes about a letter's stem and gap across, and the mean colours of each
//! box compared, with nothing masked: anti-aliasing moves ink within a box or by a little to the
//! next, while a missing word, another letter or a lost colour changes the means.

/// A colour difference a viewer would notice side by side.
pub(crate) const DELTA_E: f64 = 3.0;
/// The fraction of unmasked pixels allowed to differ in a match.
pub(crate) const MATCH_FRACTION: f64 = 0.001;
/// A step between neighbouring pixels, in any channel, that makes an edge.
const EDGE_STEP: u8 = 16;
/// The least part of a page a mask must leave to be compared: one in this many pixels.
const LEAST_LEFT: usize = 10;

/// A box's side in pixels: wide enough to even out what renderers differ by, which is counted in
/// pixels whatever the resolution (`PDFium` puts small glyphs on whole ones), and at 150 dpi and
/// more narrower than a letter of 9-point text.
const BOX: usize = 8;
/// A difference of mean colour, in any channel, that makes a box differ: what a black edge moved by
/// a pixel and a quarter makes (a pixel is 255 / 8, 32). Two renderers may well put an edge a pixel
/// apart; another letter, or none, changes a box by 60 to 150.
const BOX_STEP: u64 = 40;
/// A box is inked when either image's mean is this far below white in some channel.
const BOX_INK: u64 = 5;
/// The part of the inked boxes allowed to differ in a match.
pub(crate) const INK_FRACTION: f64 = 0.01;

/// An RGB image.
#[derive(Debug, Clone)]
pub(crate) struct Image {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) data: Vec<u8>,
}

impl Image {
    /// A binary PPM (P6, maxval 255).
    pub(crate) fn from_ppm(bytes: &[u8]) -> Option<Self> {
        let mut fields = Vec::new();
        let mut pos = 0usize;
        while fields.len() < 4 {
            while bytes.get(pos).is_some_and(u8::is_ascii_whitespace) {
                pos = pos.checked_add(1)?;
            }
            let start = pos;
            while bytes.get(pos).is_some_and(|b| !b.is_ascii_whitespace()) {
                pos = pos.checked_add(1)?;
            }
            fields.push(std::str::from_utf8(bytes.get(start..pos)?).ok()?);
        }
        let [magic, w, h, max] = <[&str; 4]>::try_from(fields).ok()?;
        if magic != "P6" || max != "255" {
            return None;
        }
        let (width, height) = (w.parse::<usize>().ok()?, h.parse::<usize>().ok()?);
        let len = width.checked_mul(height)?.checked_mul(3)?;
        let data = bytes.get(pos.checked_add(1)?..)?.get(..len)?.to_vec();
        Some(Self { width, height, data })
    }

    pub(crate) fn pixel_at(&self, x: usize, y: usize) -> [u8; 3] {
        let at =
            y.checked_mul(self.width).and_then(|r| r.checked_add(x)).and_then(|i| i.checked_mul(3));
        at.and_then(|i| self.data.get(i..i.checked_add(3)?))
            .and_then(|p| <[u8; 3]>::try_from(p).ok())
            .unwrap_or([255, 255, 255])
    }
}

/// How two renders differ.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Difference {
    /// Differing pixels over unmasked pixels.
    pub(crate) fraction: f64,
    /// The largest difference outside the mask.
    pub(crate) max_delta_e: f64,
    /// Boxes whose mean colours differ, over the boxes with any ink: nothing masked.
    pub(crate) ink: f64,
}

impl Difference {
    pub(crate) fn matches(&self) -> bool {
        self.fraction <= MATCH_FRACTION && self.ink <= INK_FRACTION
    }
}

/// The edge mask of the common area of `images`: true where any image has an edge within one
/// pixel.
pub(crate) fn edge_mask(images: &[&Image], width: usize, height: usize) -> Vec<bool> {
    let len = width.saturating_mul(height);
    let mut edge = vec![false; len];
    let step = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).any(|(p, q)| p.abs_diff(q) > EDGE_STEP);
    for image in images {
        for y in 0..height {
            for x in 0..width {
                let p = image.pixel_at(x, y);
                let right =
                    x.saturating_add(1) < width && step(p, image.pixel_at(x.saturating_add(1), y));
                let down =
                    y.saturating_add(1) < height && step(p, image.pixel_at(x, y.saturating_add(1)));
                if right || down {
                    let i = y.saturating_mul(width).saturating_add(x);
                    if let Some(e) = edge.get_mut(i) {
                        *e = true;
                    }
                    // The neighbour across the step is on the edge too.
                    let j = if right { i.saturating_add(1) } else { i.saturating_add(width) };
                    if let Some(e) = edge.get_mut(j) {
                        *e = true;
                    }
                }
            }
        }
    }
    // Grow by one pixel in every direction.
    let mut grown = edge.clone();
    for y in 0..height {
        for x in 0..width {
            if !edge.get(y.saturating_mul(width).saturating_add(x)).copied().unwrap_or(false) {
                continue;
            }
            for (dx, dy) in
                [(-1i64, -1i64), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)]
            {
                let (Some(nx), Some(ny)) = (
                    x.checked_add_signed(isize::try_from(dx).unwrap_or(0)),
                    y.checked_add_signed(isize::try_from(dy).unwrap_or(0)),
                ) else {
                    continue;
                };
                if nx < width
                    && ny < height
                    && let Some(g) = grown.get_mut(ny.saturating_mul(width).saturating_add(nx))
                {
                    *g = true;
                }
            }
        }
    }
    let left = grown.iter().filter(|&&masked| !masked).count();
    if left < len / LEAST_LEFT {
        grown.fill(false);
    }
    grown
}

/// The part of the inked boxes, [`BOX`] pixels a side, whose mean colours differ between `a` and
/// `b`. What is left over at the right and bottom, less than a box, is not compared.
fn ink_difference(a: &Image, b: &Image, width: usize, height: usize) -> f64 {
    let area = u64::try_from(BOX * BOX).unwrap_or(u64::MAX);
    let mean = |image: &Image, left: usize, top: usize| {
        let mut sum = [0u64; 3];
        for y in top..top.saturating_add(BOX) {
            for x in left..left.saturating_add(BOX) {
                for (s, c) in sum.iter_mut().zip(image.pixel_at(x, y)) {
                    *s = s.saturating_add(u64::from(c));
                }
            }
        }
        sum.map(|s| s / area)
    };
    let (mut inked, mut differing) = (0u64, 0u64);
    for top in (0..=height.saturating_sub(BOX)).step_by(BOX) {
        for left in (0..=width.saturating_sub(BOX)).step_by(BOX) {
            let (p, q) = (mean(a, left, top), mean(b, left, top));
            if p.iter().chain(&q).any(|c| *c < 255 - BOX_INK) {
                inked = inked.saturating_add(1);
                if p.iter().zip(&q).any(|(p, q)| p.abs_diff(*q) > BOX_STEP) {
                    differing = differing.saturating_add(1);
                }
            }
        }
    }
    if inked == 0 { 0.0 } else { to_f64(differing) / to_f64(inked) }
}

/// How `a` and `b` differ outside `mask` (all three over the same `width` × `height`), and in
/// boxes without it.
pub(crate) fn difference(
    a: &Image,
    b: &Image,
    mask: &[bool],
    (width, height): (usize, usize),
) -> Difference {
    let mut counted = 0u64;
    let mut differing = 0u64;
    let mut max_delta_e = 0.0f64;
    for y in 0..height {
        for x in 0..width {
            if mask.get(y.saturating_mul(width).saturating_add(x)).copied().unwrap_or(true) {
                continue;
            }
            counted = counted.saturating_add(1);
            let (p, q) = (a.pixel_at(x, y), b.pixel_at(x, y));
            if p == q {
                continue;
            }
            let de = delta_e(p, q);
            max_delta_e = max_delta_e.max(de);
            if de > DELTA_E {
                differing = differing.saturating_add(1);
            }
        }
    }
    let fraction = if counted == 0 { 0.0 } else { to_f64(differing) / to_f64(counted) };
    Difference { fraction, max_delta_e, ink: ink_difference(a, b, width, height) }
}

fn to_f64(v: u64) -> f64 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "pixel counts are far below 2^53"
    )]
    let f = v as f64;
    f
}

/// The CIEDE2000 distance between two sRGB colours.
pub(crate) fn delta_e(p: [u8; 3], q: [u8; 3]) -> f64 {
    if p == q { 0.0 } else { ciede2000(lab(p), lab(q)) }
}

/// sRGB (D65) to CIELAB. Every constant here is from a standard, not a choice of ours:
/// - 0.04045, 12.92, 0.055, 1.055 and 2.4 undo sRGB's transfer curve (IEC 61966-2-1);
/// - the 3×3 matrix takes linear sRGB to CIE XYZ under its D65 white (the same standard);
/// - 0.95047 and 1.08883 are D65 white's X and Z (Y is 1), so white maps to L* 100, a* = b* = 0;
/// - 216/24389 (= (6/29)³) and 24389/27 (= (29/3)³) are CIE's exact forms of the 0.008856 and
///   903.3 where L*'s cube root meets its linear toe, and 116, 16, 500, 200 scale L*, a*, b*.
#[expect(clippy::many_single_char_names, reason = "the colour science's own names")]
fn lab(rgb: [u8; 3]) -> [f64; 3] {
    let lin = rgb.map(|c| {
        let c = f64::from(c) / 255.0;
        if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    let [r, g, b] = lin;
    let x = (0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47;
    let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b;
    let z = (0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b) / 1.088_83;
    let f =
        |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// The CIEDE2000 colour difference (Sharma, Wu and Dalal, 2005).
#[expect(clippy::many_single_char_names, reason = "the formula's own names")]
fn ciede2000([l1, a1, b1]: [f64; 3], [l2, a2, b2]: [f64; 3]) -> f64 {
    use std::f64::consts::PI;
    let deg = |r: f64| r * 180.0 / PI;
    let rad = |d: f64| d * PI / 180.0;
    let c1 = a1.hypot(b1);
    let c2 = a2.hypot(b2);
    let c_bar = f64::midpoint(c1, c2);
    let c7 = c_bar.powi(7);
    let g = 0.5 * (1.0 - (c7 / (c7 + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = (a1 * (1.0 + g), a2 * (1.0 + g));
    let (c1p, c2p) = (a1p.hypot(b1), a2p.hypot(b2));
    let hue =
        |b: f64, a: f64| if b == 0.0 && a == 0.0 { 0.0 } else { deg(b.atan2(a)).rem_euclid(360.0) };
    let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let dh = if c1p * c2p == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let d_big_h = 2.0 * (c1p * c2p).sqrt() * (rad(dh) / 2.0).sin();
    let l_bar = f64::midpoint(l1, l2);
    let c_bar_p = f64::midpoint(c1p, c2p);
    let h_bar = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        f64::midpoint(h1p, h2p)
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * rad(h_bar - 30.0).cos()
        + 0.24 * rad(2.0 * h_bar).cos()
        + 0.32 * rad(3.0 * h_bar + 6.0).cos()
        - 0.20 * rad(4.0 * h_bar - 63.0).cos();
    let d_theta = 30.0 * (-((h_bar - 275.0) / 25.0).powi(2)).exp();
    let c7p = c_bar_p.powi(7);
    let rc = 2.0 * (c7p / (c7p + 25f64.powi(7))).sqrt();
    let l50 = (l_bar - 50.0).powi(2);
    let sl = 1.0 + 0.015 * l50 / (20.0 + l50).sqrt();
    let sc = 1.0 + 0.045 * c_bar_p;
    let sh = 1.0 + 0.015 * c_bar_p * t;
    let rt = -(2.0 * rad(d_theta)).sin() * rc;
    let (l, c, h) = (dl / sl, dc / sc, d_big_h / sh);
    (l * l + c * c + h * h + rt * c * h).sqrt()
}

#[cfg(test)]
mod tests {
    use super::{Image, difference, edge_mask};
    use super::{ciede2000, lab};

    /// Two pictures of noise, wholly edges, are compared all the same.
    #[test]
    fn a_page_that_is_all_edges_is_not_masked() {
        let noise = |seed: usize| Image {
            width: 40,
            height: 40,
            data: (0..4800usize)
                .map(|n| u8::from((n / 3 * 7919 + seed).is_multiple_of(3)) * 255)
                .collect(),
        };
        let (a, b) = (noise(0), noise(1));
        let mask = edge_mask(&[&a, &b], 40, 40);
        assert!(difference(&a, &b, &mask, (40, 40)).fraction > 0.5);
    }

    /// Lines of "text": strokes three pixels wide, a letter every eight, at `shift`; `skip` drops
    /// the letters of one line.
    fn lines(shift: usize, skip: Option<usize>) -> Image {
        let ink =
            |x: usize, y: usize| (y % 16) < 10 && ((x + shift) % 8) < 3 && skip != Some(y / 16);
        let data = (0..160 * 160usize)
            .flat_map(|n| [if ink(n % 160, n / 160) { 0 } else { 255u8 }; 3])
            .collect();
        Image { width: 160, height: 160, data }
    }

    /// The mask hides small text whole; the boxes see a line of it missing, and mind neither the
    /// same text again nor a page with nothing on it.
    #[test]
    fn missing_text_is_seen_though_the_mask_hides_it() {
        let (whole, less) = (lines(0, None), lines(0, Some(4)));
        let mask = edge_mask(&[&whole, &less], 160, 160);
        let d = difference(&whole, &less, &mask, (160, 160));
        assert!(d.fraction <= super::MATCH_FRACTION, "masked: {}", d.fraction);
        assert!(d.ink > 0.04 && !d.matches(), "{}", d.ink);
        assert!(difference(&whole, &whole, &mask, (160, 160)).matches());
        let blank = Image { width: 160, height: 160, data: vec![255; 160 * 160 * 3] };
        assert!(difference(&blank, &blank, &mask, (160, 160)).matches());
    }

    #[test]
    fn ciede2000_matches_published_test_data() {
        // Sharma, Wu and Dalal (2005), table 1: pairs 1, 7, 17 and 25.
        let cases = [
            ([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
            ([50.0, 0.0, 0.0], [50.0, -1.0, 2.0], 2.3669),
            ([50.0, 2.5, 0.0], [73.0, 25.0, -18.0], 27.1492),
            ([60.2574, -34.0099, 36.2677], [60.4626, -34.1751, 39.4387], 1.2644),
        ];
        for (a, b, want) in cases {
            let got = ciede2000(a, b);
            assert!((got - want).abs() < 1e-4, "{a:?} {b:?}: {got} != {want}");
        }
    }

    #[test]
    fn white_is_l_100_and_black_is_l_0() {
        let w = lab([255, 255, 255]);
        assert!((w[0] - 100.0).abs() < 0.01 && w[1].abs() < 0.01 && w[2].abs() < 0.01, "{w:?}");
        assert!(lab([0, 0, 0])[0].abs() < 1e-9);
    }
}
