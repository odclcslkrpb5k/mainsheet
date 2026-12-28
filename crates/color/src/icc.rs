//! ICC profiles of the matrix-and-curve kind (ICC.1:2010 §F.3, "matrix/TRC"): RGB profiles with
//! three colorants and three tone curves, and grey profiles with one curve. They are what most
//! RGB and grey `ICCBased` colour in documents uses (sRGB, Adobe RGB, camera and display
//! profiles). Table-based profiles (`A2B0` tables, mostly CMYK print profiles) are not read:
//! the caller falls back to the device space with as many components (owner, 2026-12-21).
//!
//! `PDFium` (the colour truth) converts through lcms2 into lcms2's own sRGB profile with
//! perceptual intent; a matrix-and-curve profile has no perceptual tables, so that is its
//! colorimetric conversion: each channel through its curve, the colorants into the D50
//! connection space, then the inverse of the sRGB profile's D50 colorants and the sRGB curve.
//! This does the same in single precision, where lcms2 works in fixed point: results agree with
//! `PDFium`'s within a level (the colour probe, M5 stage 3).
//!
//! The parser reads only what it uses, every read checked, and stops at anything it does not
//! understand: [`Profile::parse`] is `None` for any profile it cannot convert exactly so.

#![expect(
    clippy::many_single_char_names,
    reason = "the colour science's names: matrix entries, the curves' parameters g a b c d e f"
)]

/// The header: 128 bytes, then the tag count.
const HEADER: usize = 128;
/// Bytes of a tag table entry: signature, offset, size.
const TAG_ENTRY: usize = 12;
/// The most tags read: real profiles have under 30; more is not a profile this reads.
const MAX_TAGS: usize = 256;
/// The most entries a sampled tone curve may have (ICC allows 2^32; 4096 is far past any real
/// display profile's, and bounds the work of reading one).
const MAX_CURVE_POINTS: usize = 4096;

/// A tone curve: device value (0 to 1) to linear (0 to 1).
#[derive(Debug, Clone, PartialEq)]
enum Curve {
    Identity,
    Gamma(f32),
    /// Samples at equal steps over 0..=1, linearly interpolated.
    Sampled(Vec<f32>),
    /// ICC parametric curve type 0 to 4, with its parameters (g a b c d e f, as given).
    Parametric(u16, [f32; 7]),
}

impl Curve {
    fn apply(&self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        let y = match self {
            Self::Identity => x,
            Self::Gamma(g) => x.powf(*g),
            Self::Sampled(points) => {
                let last = points.len().saturating_sub(1);
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_precision_loss,
                    reason = "a count of at most 4096 points: exact as a float"
                )]
                let pos = x * last as f32;
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "pos is within 0..=last: truncation is the floor"
                )]
                let i = (pos as usize).min(last.saturating_sub(1));
                let (a, b) = (
                    points.get(i).copied().unwrap_or(0.0),
                    points.get(i.saturating_add(1)).copied().unwrap_or(1.0),
                );
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_precision_loss,
                    reason = "an index of at most 4096: exact as a float"
                )]
                let frac = pos - i as f32;
                a + (b - a) * frac
            }
            Self::Parametric(kind, [g, a, b, c, d, e, f]) => match kind {
                0 => x.powf(*g),
                1 => {
                    if x >= -b / a {
                        (a * x + b).max(0.0).powf(*g)
                    } else {
                        0.0
                    }
                }
                2 => {
                    if x >= -b / a {
                        (a * x + b).max(0.0).powf(*g) + c
                    } else {
                        *c
                    }
                }
                3 => {
                    if x >= *d {
                        (a * x + b).max(0.0).powf(*g)
                    } else {
                        c * x
                    }
                }
                _ => {
                    if x >= *d {
                        (a * x + b).max(0.0).powf(*g) + e
                    } else {
                        c * x + f
                    }
                }
            },
        };
        if y.is_nan() { 0.0 } else { y.clamp(0.0, 1.0) }
    }
}

/// A profile this converts.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile(Model);

/// What a profile holds.
#[derive(Debug, Clone, PartialEq)]
enum Model {
    /// RGB: the colorants (columns of the matrix to D50 XYZ) and each channel's curve.
    Rgb { colorants: [[f32; 3]; 3], curves: Box<[Curve; 3]> },
    /// Grey: the curve to luminance.
    Gray { curve: Curve },
}

/// The sRGB profile's colorants in the D50 connection space (lcms2's `cmsCreate_sRGBProfile`:
/// the sRGB primaries Bradford-adapted from D65), as rows of the matrix from linear sRGB to XYZ.
const SRGB_TO_D50: [[f32; 3]; 3] = [
    [0.436_074_7, 0.385_064_9, 0.143_080_4],
    [0.222_504_5, 0.716_878_6, 0.060_616_9],
    [0.013_932_2, 0.097_104_5, 0.714_173_3],
];

/// The D50 white of the connection space.
const D50: [f32; 3] = [0.9642, 1.0, 0.8249];

impl Profile {
    /// The profile in `data`, if it is one this converts: an ICC header of the right size
    /// class, a display, input or colour space class, an RGB or grey data space with an XYZ
    /// connection space, and the colorant and curve tags of the matrix-and-curve model.
    #[must_use]
    pub fn parse(data: &[u8]) -> Option<Self> {
        let declared = usize::try_from(be32(data, 0)?).ok()?;
        if declared < HEADER || declared > data.len() || data.get(36..40)? != b"acsp" {
            return None;
        }
        let data = data.get(..declared)?;
        let space = data.get(16..20)?;
        if data.get(20..24)? != b"XYZ " {
            return None;
        }
        let tags = Tags::read(data)?;
        match space {
            b"RGB " => {
                let colorants = [tags.xyz(*b"rXYZ")?, tags.xyz(*b"gXYZ")?, tags.xyz(*b"bXYZ")?];
                let curves = [tags.curve(*b"rTRC")?, tags.curve(*b"gTRC")?, tags.curve(*b"bTRC")?];
                Some(Self(Model::Rgb { colorants, curves: Box::new(curves) }))
            }
            b"GRAY" => Some(Self(Model::Gray { curve: tags.curve(*b"kTRC")? })),
            _ => None,
        }
    }

    /// Components (3 or 1).
    #[must_use]
    pub fn components(&self) -> usize {
        match self.0 {
            Model::Rgb { .. } => 3,
            Model::Gray { .. } => 1,
        }
    }

    /// Device bytes (one per component) to sRGB bytes.
    #[must_use]
    pub fn to_srgb(&self, device: &[u8]) -> [u8; 3] {
        let v = |i: usize| f32::from(device.get(i).copied().unwrap_or(0)) / 255.0;
        let xyz = match &self.0 {
            Model::Rgb { colorants, curves } => {
                let [cr, cg, cb] = &**curves;
                let lin = [cr.apply(v(0)), cg.apply(v(1)), cb.apply(v(2))];
                let [r, g, b] = colorants;
                [0, 1, 2].map(|k| {
                    r.get(k).copied().unwrap_or(0.0) * lin[0]
                        + g.get(k).copied().unwrap_or(0.0) * lin[1]
                        + b.get(k).copied().unwrap_or(0.0) * lin[2]
                })
            }
            Model::Gray { curve } => {
                let y = curve.apply(v(0));
                D50.map(|w| w * y)
            }
        };
        let linear = solve(SRGB_TO_D50, xyz);
        linear.map(srgb_byte)
    }

    /// A colour's components (0 to 1) to sRGB bytes, as `PDFium` gives a fill colour to lcms2:
    /// each component truncated to a byte first.
    #[must_use]
    pub fn colour_to_srgb(&self, comps: &[f32]) -> [u8; 3] {
        let mut device = [0u8; 3];
        for (d, &c) in device.iter_mut().zip(comps) {
            let scaled = if c.is_nan() { 0.0 } else { (c * 255.0).clamp(0.0, 255.0) };
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "PDFium's static_cast<uint8_t> of a value clamped to 0..=255: truncated"
            )]
            let byte = scaled as u8;
            *d = byte;
        }
        self.to_srgb(&device)
    }
}

/// Steps of linear light in [`Quick`]'s table: 2^14, so that one is at most a fifth of a level, in the darkest colours.
const LIGHT_STEPS: usize = 1 << 14;

/// A [`Profile`] worked out for whole pictures: each byte's share of the three linear lights, and each light's byte. Its
/// colours are those of [`Profile::to_srgb`] or one level from them.
#[derive(Debug, Clone)]
pub struct Quick {
    /// For each channel and byte, how much red, green and blue light it gives, in steps.
    shares: Box<[[[f32; 3]; 256]; 3]>,
    bytes: Vec<u8>,
}

impl Quick {
    /// `None` for a grey profile, for which a table of 256 greys does.
    #[must_use]
    pub fn new(profile: &Profile) -> Option<Self> {
        let Model::Rgb { colorants, curves } = &profile.0 else { return None };
        let mut shares = Box::new([[[0.0; 3]; 256]; 3]);
        for ((share, colorant), curve) in shares.iter_mut().zip(colorants).zip(&**curves) {
            for (value, share) in (0u8..=u8::MAX).zip(share) {
                let light = curve.apply(f32::from(value) / 255.0);
                *share =
                    solve(SRGB_TO_D50, colorant.map(|part| part * light)).map(|part| part * STEPS);
            }
        }
        let steps = u16::try_from(LIGHT_STEPS).unwrap_or(u16::MAX);
        let bytes = (0..=steps).map(|step| srgb_byte(f32::from(step) / STEPS)).collect();
        Some(Self { shares, bytes })
    }

    #[must_use]
    pub fn to_srgb(&self, device: [u8; 3]) -> [u8; 3] {
        // Half a step, so that cutting off rounds.
        let mut light = [0.5f32; 3];
        for (share, value) in self.shares.iter().zip(device) {
            let share = share.get(usize::from(value)).copied().unwrap_or_default();
            for (sum, part) in light.iter_mut().zip(share) {
                *sum += part;
            }
        }
        light.map(|light| {
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "0 to the number of steps, as just seen to; a number that is none becomes 0"
            )]
            let step = light.clamp(0.0, STEPS) as usize;
            self.bytes.get(step).copied().unwrap_or(u8::MAX)
        })
    }
}

/// [`LIGHT_STEPS`] as a float.
const STEPS: f32 = 16_384.0;

/// Linear light, 0 to 1, as a byte of sRGB.
fn srgb_byte(light: f32) -> u8 {
    let scaled = (srgb_oetf(light.clamp(0.0, 1.0)) * 255.0).round();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a rounded value within 0..=255"
    )]
    let byte = scaled as u8;
    byte
}

/// The sRGB transfer curve, linear to encoded (IEC 61966-2-1).
fn srgb_oetf(c: f32) -> f32 {
    if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// `m · x = b` for `x`, by Cramer's rule (the sRGB colorant matrix is well conditioned).
fn solve(m: [[f32; 3]; 3], b: [f32; 3]) -> [f32; 3] {
    let det = |m: [[f32; 3]; 3]| {
        let [[a, b, c], [d, e, f], [g, h, i]] = m;
        a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
    };
    let d = det(m);
    if d.abs() < f32::EPSILON {
        return [0.0; 3];
    }
    [0, 1, 2].map(|col| {
        let mut replaced = m;
        for (row, &value) in replaced.iter_mut().zip(&b) {
            if let Some(slot) = row.get_mut(col) {
                *slot = value;
            }
        }
        det(replaced) / d
    })
}

/// A big-endian u32 at `at`.
fn be32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

/// A big-endian u16 at `at`.
fn be16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

/// An s15Fixed16Number at `at`.
fn s15f16(data: &[u8], at: usize) -> Option<f32> {
    let raw = i32::from_be_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?);
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "a 32-bit fixed-point value as a float: rounded to nearest, as lcms2 reads it"
    )]
    let v = raw as f32 / 65536.0;
    Some(v)
}

/// The tag table: each tag's data, by signature.
struct Tags<'a> {
    data: &'a [u8],
    entries: Vec<([u8; 4], usize, usize)>,
}

impl<'a> Tags<'a> {
    fn read(data: &'a [u8]) -> Option<Self> {
        let count = usize::try_from(be32(data, HEADER)?).ok()?;
        if count > MAX_TAGS {
            return None;
        }
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let at = HEADER.checked_add(4)?.checked_add(i.checked_mul(TAG_ENTRY)?)?;
            let sig: [u8; 4] = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
            let offset = usize::try_from(be32(data, at.checked_add(4)?)?).ok()?;
            let size = usize::try_from(be32(data, at.checked_add(8)?)?).ok()?;
            if offset.checked_add(size)? > data.len() {
                return None;
            }
            entries.push((sig, offset, size));
        }
        Some(Self { data, entries })
    }

    /// The data of tag `sig`.
    fn get(&self, sig: [u8; 4]) -> Option<&'a [u8]> {
        let &(_, offset, size) = self.entries.iter().find(|(s, _, _)| *s == sig)?;
        self.data.get(offset..offset.checked_add(size)?)
    }

    /// An `XYZType` tag (`XYZ `, reserved, then X Y Z as `s15Fixed16`).
    fn xyz(&self, sig: [u8; 4]) -> Option<[f32; 3]> {
        let t = self.get(sig)?;
        if t.get(..4)? != b"XYZ " {
            return None;
        }
        Some([s15f16(t, 8)?, s15f16(t, 12)?, s15f16(t, 16)?])
    }

    /// A tone curve: `curv` (identity, a gamma, or samples) or `para` (types 0 to 4).
    fn curve(&self, sig: [u8; 4]) -> Option<Curve> {
        let t = self.get(sig)?;
        match t.get(..4)? {
            b"curv" => {
                let count = usize::try_from(be32(t, 8)?).ok()?;
                match count {
                    0 => Some(Curve::Identity),
                    1 => Some(Curve::Gamma(f32::from(be16(t, 12)?) / 256.0)),
                    n if n <= MAX_CURVE_POINTS => {
                        let mut points = Vec::with_capacity(n);
                        for i in 0..n {
                            let at = 12usize.checked_add(i.checked_mul(2)?)?;
                            points.push(f32::from(be16(t, at)?) / 65535.0);
                        }
                        Some(Curve::Sampled(points))
                    }
                    _ => None,
                }
            }
            b"para" => {
                let kind = be16(t, 8)?;
                let wanted = match kind {
                    0 => 1,
                    1 => 3,
                    2 => 4,
                    3 => 5,
                    4 => 7,
                    _ => return None,
                };
                let mut params = [0f32; 7];
                for (i, slot) in params.iter_mut().enumerate().take(wanted) {
                    *slot = s15f16(t, 12usize.checked_add(i.checked_mul(4)?)?)?;
                }
                Some(Curve::Parametric(kind, params))
            }
            _ => None,
        }
    }
}
