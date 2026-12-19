//! The conversions between reals and integers, each in one place with its reason.

/// `v` rounded down to an `i32`, saturating; NaN is 0. Callers clip first, so saturation only
/// guards against a mistake.
pub(crate) fn floor_i32(v: f64) -> i32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "float-to-int `as` saturates and maps NaN to 0, which is the intent"
    )]
    let i = v.floor() as i32;
    i
}

/// `v` rounded to the nearest `u32`, saturating at both ends; NaN is 0.
pub(crate) fn round_u32(v: f64) -> u32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "float-to-int `as` saturates (negative to 0) and maps NaN to 0, which is the intent"
    )]
    let i = v.round() as u32;
    i
}

/// A coverage in 0..=1 (anything else clamped, NaN as 0) as 0..=255.
pub(crate) fn unit_to_u8(v: f32) -> u8 {
    let scaled = (v.clamp(0.0, 1.0) * 255.0).round();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..=255 above; float-to-int `as` saturates and maps NaN to 0"
    )]
    let b = scaled as u8;
    b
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
