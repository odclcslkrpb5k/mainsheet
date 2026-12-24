//! Blend modes (ISO 32000-2 §11.3.5): the colour a source and what lies beneath it make together.
//! The separable modes are `PDFium`'s integer formulas (chromium/8149, `core/fxge/dib/blend.cpp`),
//! the others the standard's, on whole levels as `PDFium` has them (`cfx_scanlinecompositor.cpp`).

/// How a source's colour and its backdrop's combine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

/// How strongly and in what way something is painted: its constant opacity, and its blend mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ink {
    /// 0 to 1 (`/ca` or `/CA`); anything else is clamped, NaN is opaque.
    pub alpha: f64,
    pub blend: Blend,
    /// Whether that opacity and the soft mask say how much is covered, and not how opaque it is
    /// (`/AIS`): it shows only where objects knock out others.
    pub alpha_is_shape: bool,
}

impl Ink {
    /// Opaque, in the Normal mode.
    pub const PLAIN: Self = Self { alpha: 1.0, blend: Blend::Normal, alpha_is_shape: false };

    /// The opacity in 255ths.
    pub(crate) fn level(self) -> u8 {
        let alpha = if self.alpha.is_nan() { 1.0 } else { self.alpha.clamp(0.0, 1.0) };
        u8::try_from(crate::num::round_u32(alpha * f64::from(FULL))).unwrap_or(u8::MAX)
    }
}

/// A channel's largest value.
const FULL: i32 = 255;
/// Where hard and soft light turn from darkening to lightening: the upper half of a byte's values.
const HALF: i32 = 128;
/// How bright each channel looks, in hundredths (§11.3.5.3: 0.30, 0.59, 0.11).
const LUMINANCE: [i32; 3] = [30, 59, 11];
const HUNDRED: i32 = 100;

impl Blend {
    /// The mode a `/BM` name selects; `None` for a name the standard does not give.
    #[must_use]
    pub fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"Normal" | b"Compatible" => Self::Normal,
            b"Multiply" => Self::Multiply,
            b"Screen" => Self::Screen,
            b"Overlay" => Self::Overlay,
            b"Darken" => Self::Darken,
            b"Lighten" => Self::Lighten,
            b"ColorDodge" => Self::ColorDodge,
            b"ColorBurn" => Self::ColorBurn,
            b"HardLight" => Self::HardLight,
            b"SoftLight" => Self::SoftLight,
            b"Difference" => Self::Difference,
            b"Exclusion" => Self::Exclusion,
            b"Hue" => Self::Hue,
            b"Saturation" => Self::Saturation,
            b"Color" => Self::Color,
            b"Luminosity" => Self::Luminosity,
            _ => return None,
        })
    }

    /// B(`back`, `source`): the colour the two make where both are opaque.
    pub(crate) fn mix(self, back: [u8; 3], source: [u8; 3]) -> [u8; 3] {
        let (b, s) = (back.map(i32::from), source.map(i32::from));
        let mixed = match self {
            Self::Normal => s,
            Self::Hue => with_luminance(with_saturation(s, saturation(b)), luminance(b)),
            Self::Saturation => with_luminance(with_saturation(b, saturation(s)), luminance(b)),
            Self::Color => with_luminance(s, luminance(b)),
            Self::Luminosity => with_luminance(b, luminance(s)),
            Self::Multiply
            | Self::Screen
            | Self::Overlay
            | Self::Darken
            | Self::Lighten
            | Self::ColorDodge
            | Self::ColorBurn
            | Self::HardLight
            | Self::SoftLight
            | Self::Difference
            | Self::Exclusion => {
                let ([b0, b1, b2], [s0, s1, s2]) = (b, s);
                [self.channel(b0, s0), self.channel(b1, s1), self.channel(b2, s2)]
            }
        };
        mixed.map(|v| u8::try_from(v.clamp(0, FULL)).unwrap_or(u8::MAX))
    }

    /// One channel of a separable mode, both values 0 to 255.
    fn channel(self, back: i32, source: i32) -> i32 {
        match self {
            Self::Multiply => over_full(source.saturating_mul(back)),
            Self::Screen => screen(back, source),
            Self::Overlay => hard_light(source, back),
            Self::Darken => source.min(back),
            Self::Lighten => source.max(back),
            Self::ColorDodge => {
                let left = FULL.saturating_sub(source);
                back.saturating_mul(FULL).checked_div(left).map_or(FULL, |v| v.min(FULL))
            }
            Self::ColorBurn => {
                let dark = FULL.saturating_sub(back).saturating_mul(FULL).checked_div(source);
                dark.map_or(0, |v| FULL.saturating_sub(v.min(FULL)))
            }
            Self::HardLight => hard_light(back, source),
            Self::SoftLight => soft_light(back, source),
            Self::Difference => back.saturating_sub(source).saturating_abs(),
            Self::Exclusion => back
                .saturating_add(source)
                .saturating_sub(over_full(back.saturating_mul(source).saturating_mul(2))),
            // Not separable: [`Blend::mix`] does them whole.
            Self::Normal | Self::Hue | Self::Saturation | Self::Color | Self::Luminosity => source,
        }
    }
}

/// `v / 255`, toward zero.
fn over_full(v: i32) -> i32 {
    v.checked_div(FULL).unwrap_or(0)
}

fn screen(back: i32, source: i32) -> i32 {
    source.saturating_add(back).saturating_sub(over_full(source.saturating_mul(back)))
}

fn hard_light(back: i32, source: i32) -> i32 {
    let twice = source.saturating_mul(2);
    if source < HALF {
        over_full(twice.saturating_mul(back))
    } else {
        screen(back, twice.saturating_sub(FULL))
    }
}

/// Below this a backdrop counts as dark in soft light: a quarter of a byte's values.
const QUARTER: i32 = 64;

/// The standard's soft light; `PDFium`'s table for its D(x) is this curve to a level.
fn soft_light(back: i32, source: i32) -> i32 {
    let twice = source.saturating_mul(2);
    if source < HALF {
        let dark = FULL.saturating_sub(twice).saturating_mul(back);
        let less = over_full(over_full(dark.saturating_mul(FULL.saturating_sub(back))));
        return back.saturating_sub(less);
    }
    let x = f64::from(back) / f64::from(FULL);
    // D(x) of §11.3.5.2: a cubic for a dark backdrop, then the square root.
    let curve = if back < QUARTER { ((16.0 * x - 12.0) * x + 4.0) * x } else { x.sqrt() };
    let root = crate::num::round_u32(curve * f64::from(FULL));
    let root = i32::try_from(root).unwrap_or(FULL);
    let more = twice.saturating_sub(FULL).saturating_mul(root.saturating_sub(back));
    back.saturating_add(over_full(more))
}

/// How bright a colour is, 0 to 255.
pub(crate) fn brightness(colour: [u8; 3]) -> u8 {
    u8::try_from(luminance(colour.map(i32::from))).unwrap_or(u8::MAX)
}

fn luminance(colour: [i32; 3]) -> i32 {
    let [r, g, b] = colour;
    let [wr, wg, wb] = LUMINANCE;
    let sum = r
        .saturating_mul(wr)
        .saturating_add(g.saturating_mul(wg))
        .saturating_add(b.saturating_mul(wb));
    sum.checked_div(HUNDRED).unwrap_or(0)
}

fn saturation([r, g, b]: [i32; 3]) -> i32 {
    r.max(g).max(b).saturating_sub(r.min(g).min(b))
}

/// `colour` moved to `wanted` luminance, and drawn towards grey as far as brings every channel into
/// range (`SetLum` and `ClipColor`).
fn with_luminance(colour: [i32; 3], wanted: i32) -> [i32; 3] {
    let more = wanted.saturating_sub(luminance(colour));
    let moved = colour.map(|c| c.saturating_add(more));
    let [r, g, b] = moved;
    let (grey, low, high) = (luminance(moved), r.min(g).min(b), r.max(g).max(b));
    // Each channel's distance from grey, by `part / whole`.
    let towards = |colour: [i32; 3], part: i32, whole: i32| {
        colour.map(|c| {
            let far = c.saturating_sub(grey).saturating_mul(part);
            grey.saturating_add(far.checked_div(whole).unwrap_or(0))
        })
    };
    let mut out = moved;
    if low < 0 {
        out = towards(out, grey, grey.saturating_sub(low));
    }
    if high > FULL {
        out = towards(out, FULL.saturating_sub(grey), high.saturating_sub(grey));
    }
    out
}

/// `colour` stretched so that its channels span `wanted` (`SetSat`): its least at 0.
fn with_saturation(colour: [i32; 3], wanted: i32) -> [i32; 3] {
    let [r, g, b] = colour;
    let (low, span) = (r.min(g).min(b), saturation(colour));
    colour.map(|c| c.saturating_sub(low).saturating_mul(wanted).checked_div(span).unwrap_or(0))
}
