//! The conversions between reals and integers, each in one place with its reason.
//!
//! They cut a number off with `as` and set right what that got wrong, rather than call `floor` or `round`: on the
//! processors this is built for those are calls into the C library, and a page of text makes a million of them.

/// `v` rounded down to an `i32`, saturating; NaN is 0. Callers clip first, so saturation only
/// guards against a mistake.
pub(crate) fn floor_i32(v: f64) -> i32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "float-to-int `as` saturates and maps NaN to 0, which is the intent"
    )]
    let cut = v as i32;
    // Cut towards zero, which is up for what lies below it.
    if f(cut) > v { cut.saturating_sub(1) } else { cut }
}

/// `v` rounded down, as far as whole numbers of 64 bits go; NaN is 0.
pub(crate) fn floor(v: f64) -> f64 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "float-to-int `as` saturates and maps NaN to 0; a whole number cut from a float is one a float holds"
    )]
    let cut = v as i64 as f64;
    if cut > v { cut - 1.0 } else { cut }
}

/// `v` rounded up to a `u32`, saturating at both ends; NaN is 0.
pub(crate) fn ceil_u32(v: f64) -> u32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "float-to-int `as` saturates (negative to 0) and maps NaN to 0, which is the intent"
    )]
    let cut = v as u32;
    if f64::from(cut) < v { cut.saturating_add(1) } else { cut }
}

/// `v` rounded to the nearest `u32`, a half up, saturating at both ends; NaN is 0.
pub(crate) fn round_u32(v: f64) -> u32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "float-to-int `as` saturates (negative to 0) and maps NaN to 0, which is the intent"
    )]
    let cut = v as u32;
    // The rest is exact.
    if v - f64::from(cut) >= 0.5 { cut.saturating_add(1) } else { cut }
}

/// A colour in 0..=255 (anything else clamped, NaN as 0), rounded, a half up.
pub(crate) fn level_to_u8(v: f32) -> u8 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "float-to-int `as` saturates and maps NaN to 0, which is the intent"
    )]
    let level = (v + 0.5) as u8;
    level
}

/// A coverage in 0..=1 (anything else clamped, NaN as 0) as 0..=255.
pub(crate) fn unit_to_u8(v: f32) -> u8 {
    let scaled = v.clamp(0.0, 1.0) * 255.0;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..=255 above; float-to-int `as` saturates and maps NaN to 0"
    )]
    let cut = scaled as u8;
    // The rest is exact; a half goes up.
    if scaled - f32::from(cut) >= 0.5 { cut.saturating_add(1) } else { cut }
}

/// An `i32` as `f64`, exactly.
pub(crate) fn f(i: i32) -> f64 {
    f64::from(i)
}

/// A `u32` as `i32`, saturating.
pub(crate) fn u32_to_i32(u: u32) -> i32 {
    i32::try_from(u).unwrap_or(i32::MAX)
}

/// An `f64` as `f32` (cell areas and covers are well inside `f32`'s range).
pub(crate) fn narrow(v: f64) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "values are bounded by the pixel grid; rounding to f32 is the intent"
    )]
    let n = v as f32;
    n
}
