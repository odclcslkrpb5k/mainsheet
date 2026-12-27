//! Numbers as PDF has them: with a point, and never with an exponent, which PDF does not know.

use mainsheet_raster::Point;

/// The largest number written. A page is some ten thousand dots across, so what lies further out is not seen; and with
/// four decimals it is far from where a double loses whole units (2^53, about 9e15).
const FARTHEST: f64 = 1e9;

/// Writes `value` with at most `DECIMALS` decimals and a space behind it. What is not a number is 0.
fn put<const DECIMALS: u32>(out: &mut Vec<u8>, value: f64) {
    let unit = 10i64.saturating_pow(DECIMALS);
    let bounded = if value.is_nan() { 0.0 } else { value.clamp(-FARTHEST, FARTHEST) };
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "a power of ten up to 10^10 is exact"
    )]
    let scaled = (bounded * unit as f64).round();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "at most 1e16, which an i64 holds"
    )]
    let whole = scaled as i64;
    if whole < 0 {
        out.push(b'-');
    }
    let size = whole.unsigned_abs();
    let unit = unit.unsigned_abs();
    put_digits(out, size.checked_div(unit).unwrap_or(0));
    let mut rest = size.checked_rem(unit).unwrap_or(0);
    if rest != 0 {
        out.push(b'.');
        let mut place = unit;
        while rest != 0 {
            place = place.checked_div(10).unwrap_or(1).max(1);
            out.push(digit(rest.checked_div(place).unwrap_or(0)));
            rest = rest.checked_rem(place).unwrap_or(0);
        }
    }
    out.push(b' ');
}

/// The last digit of `value`.
fn digit(value: u64) -> u8 {
    b'0'.saturating_add(u8::try_from(value % 10).unwrap_or(0))
}

fn put_digits(out: &mut Vec<u8>, value: u64) {
    /// Digits of the largest `u64`.
    const MOST: usize = 20;
    let mut digits = [b'0'; MOST];
    let (mut rest, mut used) = (value, 0usize);
    for slot in digits.iter_mut().rev() {
        *slot = digit(rest);
        used = used.saturating_add(1);
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    out.extend(digits.iter().skip(MOST.saturating_sub(used)));
}

/// A place, to a hundredth of a dot.
pub(crate) fn put_point(out: &mut Vec<u8>, p: Point) {
    put::<2>(out, p.x);
    put::<2>(out, p.y);
}

/// A length, to a ten-thousandth.
pub(crate) fn put_number(out: &mut Vec<u8>, value: f64) {
    put::<4>(out, value);
}

/// Steps to a dot of [`on_grid`]: a power of two, so that sums of them are exact in binary; and a thousand dashes are
/// together no more than half a dot off.
const STEPS: f64 = 1024.0;

/// The longest dash or gap, in dots: some 20 metres.
const LONGEST: f64 = 1e6;

/// `value`, a length, to the nearest step that [`put_exact`] writes exactly.
pub(crate) fn on_grid(value: f64) -> f64 {
    (value.clamp(0.0, LONGEST) * STEPS).round() / STEPS
}

/// A sum of lengths from [`on_grid`], exactly: 1/1024 has ten decimals.
pub(crate) fn put_exact(out: &mut Vec<u8>, value: f64) {
    put::<10>(out, value.min(LONGEST));
}

/// A part of a whole, as in a colour or a matrix, to a millionth.
pub(crate) fn put_ratio(out: &mut Vec<u8>, value: f64) {
    put::<6>(out, value);
}

pub(crate) fn put_int(out: &mut Vec<u8>, value: i64) {
    if value < 0 {
        out.push(b'-');
    }
    put_digits(out, value.unsigned_abs());
    out.push(b' ');
}
