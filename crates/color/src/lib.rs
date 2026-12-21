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
//! Colour for untrusted documents (docs/plan.md §3, M5 stage 3).
//!
//! CMYK is shown as `PDFium` shows it, through its built-in Adobe-like table (owner, 2026-12-21),
//! not by ISO 32000-2's §10.4.2.4 formula: [`cmyk_to_rgb`].

pub mod cie;
mod cmyk_table;
mod exercise;
pub mod function;
pub mod icc;
mod srgb_table;

pub use exercise::{exercise, exercise_icc};

use cmyk_table::CMYK;

/// Grid points along each ink in the CMYK table.
const LEVELS: i32 = 9;
/// Fixed-point bits of a component scaled from 0..=255 (`value << 8`): `PDFium`'s arithmetic.
const FIX: u32 = 8;
/// Bits from a fixed-point component to a grid index: 256 · 255 spans 8 steps of 2^13.
const STEP: u32 = 13;
/// Half a step, so a component rounds to the nearest grid point.
const HALF_STEP: i32 = 1 << (STEP - 1);
/// The divisor `PDFium` applies to each ink's correction: (rate · difference) / 32 keeps 8
/// fractional bits ((2^13 · 2^8) / 2^5 = 2^16 over 2^8).
const RATE_DIVISOR: i32 = 32;

/// CMYK components (0 to 1; out of range is clamped, not a number is 0) as sRGB bytes, as `PDFium`
/// converts a CMYK colour without a profile (`fxge::AdobeCmykToStandardRgbF` at chromium/8149):
/// each component rounded to a byte, then the table's nearest grid point corrected along each
/// ink by its neighbour, in `PDFium`'s fixed point.
#[must_use]
pub fn cmyk_to_rgb(c: f64, m: f64, y: f64, k: f64) -> [u8; 3] {
    cmyk_bytes_to_rgb(byte(c), byte(m), byte(y), byte(k))
}

/// [`cmyk_to_rgb`] for components already bytes (0 to 255), as an 8-bit CMYK image's samples
/// are (`fxge::AdobeCmykToStandardRgb`).
#[must_use]
pub fn cmyk_bytes_to_rgb(c: u8, m: u8, y: u8, k: u8) -> [u8; 3] {
    let fix = |v: u8| i32::from(v) << FIX;
    let (fc, fm, fy, fk) = (fix(c), fix(m), fix(y), fix(k));
    // Each ink's nearest grid point, and the neighbour on the side its value lies (the other
    // side at the last point).
    let near = |f: i32| f.wrapping_add(HALF_STEP) >> STEP;
    let neighbour = |f: i32, at: i32| {
        let below = f >> STEP;
        if below != at {
            below
        } else if below == LEVELS.wrapping_sub(1) {
            below.wrapping_sub(1)
        } else {
            below.wrapping_add(1)
        }
    };
    let (ci, mi, yi, ki) = (near(fc), near(fm), near(fy), near(fk));
    let start = entry(ci, mi, yi, ki);
    let mut sum = start.map(|v| i32::from(v) << FIX);
    let mut correct = |f: i32, at: i32, other: [u8; 3]| {
        let rate = f.wrapping_sub(at << STEP).wrapping_mul(at.wrapping_sub(neighbour(f, at)));
        for ((s, &a), &b) in sum.iter_mut().zip(&start).zip(&other) {
            let difference = i32::from(a).wrapping_sub(i32::from(b));
            *s = s.wrapping_add(difference.wrapping_mul(rate).wrapping_div(RATE_DIVISOR));
        }
    };
    correct(fc, ci, entry(neighbour(fc, ci), mi, yi, ki));
    correct(fm, mi, entry(ci, neighbour(fm, mi), yi, ki));
    correct(fy, yi, entry(ci, mi, neighbour(fy, yi), ki));
    correct(fk, ki, entry(ci, mi, yi, neighbour(fk, ki)));
    // PDFium keeps the low byte of what is left (a cast to uint8_t), after clamping below zero.
    sum.map(|s| u8::try_from((s.max(0) >> FIX) & 0xff).unwrap_or(0))
}

/// The table's colour at grid point (c, m, y, k), each 0 to 8.
fn entry(c: i32, m: i32, y: i32, k: i32) -> [u8; 3] {
    let index = c
        .wrapping_mul(LEVELS * LEVELS * LEVELS)
        .wrapping_add(m.wrapping_mul(LEVELS * LEVELS))
        .wrapping_add(y.wrapping_mul(LEVELS))
        .wrapping_add(k);
    usize::try_from(index).ok().and_then(|i| CMYK.get(i)).copied().unwrap_or([0, 0, 0])
}

/// A component as a byte, as `PDFium` rounds it: in single precision, plus the float just below
/// one half (`kRoundingOffset`), truncated. Clamped to 0..=1 first; not a number is 0.
fn byte(v: f64) -> u8 {
    // The float that precedes 0.5: PDFium's offset, so its rounding matches FXSYS_roundf.
    const ROUNDING_OFFSET: f32 = 0.499_999_97;
    let clamped = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "PDFium's single-precision rounding, copied: f64 to f32 rounds to nearest, and \
                  float-to-int `as` truncates a value already within 0..=255.5"
    )]
    let rounded = ((clamped as f32) * 255.0 + ROUNDING_OFFSET) as u8;
    rounded
}
