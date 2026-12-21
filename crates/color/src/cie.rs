//! The CIE-based spaces as `PDFium` converts them (chromium/8149, `cpdf_colorspace.cpp`,
//! ported in single precision): Lab, and `CalRGB` through its white point, gamma and matrix.
//! Both go through `PDFium`'s sRGB transfer curve, sampled in two tables
//! ([`crate::srgb_table`]). `CalGray` is drawn as `DeviceGray` by `PDFium` (its gamma unused),
//! so it needs nothing here but [`white_point`].
//!
//! The results are components in 0..=1; a caller rounds them to bytes as `PDFium` does for the
//! use (`roundf(v · 255)` for a fill colour, a truncation for an image's Lab samples).

#![expect(
    clippy::many_single_char_names,
    reason = "the colour science's and PDFium's names: matrix entries a to i, X Y Z, L* a* b*"
)]

use crate::srgb_table::{SRGB_HIGH, SRGB_LOW};

/// The steps of the transfer curve's input: 1/1023.
const CURVE_STEPS: f32 = 1023.0;
/// Below this step the curve is sampled at every step; from it, every fourth.
const CURVE_SPLIT: i32 = 192;

/// `RGB_Conversion`: a linear component (clamped to 0..=1) through the sampled sRGB curve.
#[must_use]
pub fn srgb_encode(v: f32) -> f32 {
    let clamped = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "C++'s static_cast<int>, truncating a value already within 0..=1023"
    )]
    let scale = ((clamped * CURVE_STEPS) as i32).max(0);
    let byte = if scale < CURVE_SPLIT {
        usize::try_from(scale).ok().and_then(|i| SRGB_LOW.get(i))
    } else {
        // Every fourth step from 192: entry scale / 4 - 48.
        scale
            .checked_div(4)
            .and_then(|s| s.checked_sub(48))
            .and_then(|s| usize::try_from(s).ok())
            .and_then(|i| SRGB_HIGH.get(i))
    };
    f32::from(byte.copied().unwrap_or(0)) / 255.0
}

/// `XYZ_to_sRGB`: XYZ to linear sRGB by `PDFium`'s fixed matrix (its own rounding of the
/// standard's), then the curve.
#[must_use]
pub fn xyz_to_srgb(x: f32, y: f32, z: f32) -> [f32; 3] {
    let r = 3.2410 * x - 1.5374 * y - 0.4986 * z;
    let g = -0.9692 * x + 1.8760 * y + 0.0416 * z;
    let b = 0.0556 * x - 0.2040 * y + 1.0570 * z;
    [srgb_encode(r), srgb_encode(g), srgb_encode(b)]
}

/// A 3 × 3 matrix in `PDFium`'s layout: rows a b c / d e f / g h i.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Matrix([f32; 9]);

impl Matrix {
    /// `Matrix_3by3::Inverse`: by cofactors; the zero matrix when the determinant is below
    /// single precision's epsilon.
    fn inverse(self) -> Self {
        let [a, b, c, d, e, f, g, h, i] = self.0;
        let det = a * (e * i - f * h) - b * (i * d - f * g) + c * (d * h - e * g);
        if det.abs() < f32::EPSILON {
            return Self([0.0; 9]);
        }
        Self([
            (e * i - f * h) / det,
            -(b * i - c * h) / det,
            (b * f - c * e) / det,
            -(d * i - f * g) / det,
            (a * i - c * g) / det,
            -(a * f - c * d) / det,
            (d * h - e * g) / det,
            -(a * h - b * g) / det,
            (a * e - b * d) / det,
        ])
    }

    /// `Matrix_3by3::Multiply`: `self · m`.
    fn multiply(self, m: Self) -> Self {
        let [a, b, c, d, e, f, g, h, i] = self.0;
        let [ma, mb, mc, md, me, mf, mg, mh, mi] = m.0;
        Self([
            a * ma + b * md + c * mg,
            a * mb + b * me + c * mh,
            a * mc + b * mf + c * mi,
            d * ma + e * md + f * mg,
            d * mb + e * me + f * mh,
            d * mc + e * mf + f * mi,
            g * ma + h * md + i * mg,
            g * mb + h * me + i * mh,
            g * mc + h * mf + i * mi,
        ])
    }

    /// `Matrix_3by3::TransformVector`: `self · v`.
    fn transform(self, v: [f32; 3]) -> [f32; 3] {
        let [a, b, c, d, e, f, g, h, i] = self.0;
        let [x, y, z] = v;
        [a * x + b * y + c * z, d * x + e * y + f * z, g * x + h * y + i * z]
    }
}

/// `XYZ_to_sRGB_WhitePoint`: XYZ to sRGB through the matrix whose white is `white` (sRGB's
/// primaries scaled to it, with no chromatic adaptation), then the curve.
#[must_use]
pub fn xyz_to_srgb_white(xyz: [f32; 3], white: [f32; 3]) -> [f32; 3] {
    // sRGB's primaries' chromaticities: red (0.64, 0.33), green (0.30, 0.60), blue (0.15, 0.06).
    const RX: f32 = 0.64;
    const RY: f32 = 0.33;
    const GX: f32 = 0.30;
    const GY: f32 = 0.60;
    const BX: f32 = 0.15;
    const BY: f32 = 0.06;
    let primaries = Matrix([RX, GX, BX, RY, GY, BY, 1.0 - RX - RY, 1.0 - GX - GY, 1.0 - BX - BY]);
    let [sr, sg, sb] = primaries.inverse().transform(white);
    let scaled = primaries.multiply(Matrix([sr, 0.0, 0.0, 0.0, sg, 0.0, 0.0, 0.0, sb]));
    scaled.inverse().transform(xyz).map(srgb_encode)
}

/// `GetWhitePoint`'s test: three numbers, X above zero, Y exactly 1, Z above zero. A space
/// whose white point fails it does not load in `PDFium`.
#[must_use]
pub fn white_point(values: &[f32]) -> Option<[f32; 3]> {
    let [x, y, z] = <[f32; 3]>::try_from(values).ok()?;
    #[expect(clippy::float_cmp, reason = "PDFium's test is Y == 1.0f exactly")]
    let one = y == 1.0;
    (x > 0.0 && one && z > 0.0).then_some([x, y, z])
}

/// `CPDF_LabCS::GetRGB`: L*, a*, b* to sRGB, against `PDFium`'s fixed white (0.957, 1,
/// 1.0889); the space's own white point is checked when it loads but not used here.
#[must_use]
pub fn lab_to_rgb(l: f32, a: f32, b: f32) -> [f32; 3] {
    // The CIE's linear segment below (6/29)^3, as PDFium writes it.
    const KNEE: f32 = 0.2069;
    const SLOPE: f32 = 0.128_42;
    const OFFSET: f32 = 0.1379;
    let m = (l + 16.0) / 116.0;
    let lx = m + a / 500.0;
    let n = m - b / 200.0;
    let f = |t: f32| if t < KNEE { SLOPE * (t - OFFSET) } else { t * t * t };
    let x = if lx < KNEE { 0.957 * SLOPE * (lx - OFFSET) } else { 0.957 * lx * lx * lx };
    let z = if n < KNEE { 1.0889 * SLOPE * (n - OFFSET) } else { 1.0889 * n * n * n };
    xyz_to_srgb(x, f(m), z)
}

/// A `CalRGB` space (§8.6.5.3), as `PDFium` loads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CalRgb {
    /// The white point, valid by [`white_point`].
    pub white: [f32; 3],
    /// Each component's exponent, when the space has `/Gamma`.
    pub gamma: Option<[f32; 3]>,
    /// The linear components to XYZ, column by column (`/Matrix`), when the space has one;
    /// otherwise the components are XYZ.
    pub matrix: Option<[f32; 9]>,
}

impl CalRgb {
    /// `CPDF_CalRGB::GetRGB`.
    #[must_use]
    pub fn to_rgb(&self, abc: [f32; 3]) -> [f32; 3] {
        let [mut a, mut b, mut c] = abc;
        if let Some([ga, gb, gc]) = self.gamma {
            a = a.powf(ga);
            b = b.powf(gb);
            c = c.powf(gc);
        }
        let xyz = match self.matrix {
            Some(m) => {
                let [m0, m1, m2, m3, m4, m5, m6, m7, m8] = m;
                [m0 * a + m3 * b + m6 * c, m1 * a + m4 * b + m7 * c, m2 * a + m5 * b + m8 * c]
            }
            None => [a, b, c],
        };
        xyz_to_srgb_white(xyz, self.white)
    }
}
