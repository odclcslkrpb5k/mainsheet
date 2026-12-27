//! Numbers: from text and to text, and between the kinds, each conversion in one place with its reason.

use crate::object::Object;

/// An integer as a real, to the nearest one there is.
#[must_use]
pub fn real(v: i32) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "reals are single precision; the nearest one is what the language says (§3.3.2)"
    )]
    let r = v as f32;
    r
}

/// A real as the integer it is cut off to; `None` if there is no such integer.
#[must_use]
pub fn cut(v: f32) -> Option<i32> {
    /// 2^31: the least real above every integer.
    const PAST: f32 = 2_147_483_648.0;
    if !(-PAST..PAST).contains(&v) {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "checked above to be within an i32"
    )]
    let i = v as i32;
    Some(i)
}

/// A double as the nearest single, which every result becomes.
#[must_use]
pub fn single(v: f64) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "reals are single precision; too large a one becomes infinite, which callers refuse"
    )]
    let r = v as f32;
    r
}

/// An unsigned count as an integer, the greatest one if it is larger.
#[must_use]
pub fn count(v: u32) -> i32 {
    i32::try_from(v).unwrap_or(i32::MAX)
}

/// The number that `text` spells (§3.2.2): an integer, a real, or one with a radix such as `16#FF`; `None` if it is
/// none, and so a name. An integer that is too large becomes a real.
#[must_use]
pub fn parse(text: &[u8]) -> Option<Object> {
    let (digits, negative) = match text.split_first()? {
        (b'-', rest) => (rest, true),
        (b'+', rest) => (rest, false),
        _ => (text, false),
    };
    // Most words are names: seen at the first letter.
    if !matches!(digits.first(), Some(b'0'..=b'9' | b'.')) {
        return None;
    }
    if digits.iter().all(u8::is_ascii_digit) {
        let value = digits.iter().try_fold(0i64, |all, d| {
            all.checked_mul(10)?.checked_add(i64::from(d.saturating_sub(b'0')))
        });
        let value = value.map(|v| if negative { v.saturating_neg() } else { v });
        if let Some(int) = value.and_then(|v| i32::try_from(v).ok()) {
            return Some(Object::Int(int));
        }
    } else if let Some(at) = digits.iter().position(|b| *b == b'#') {
        return radix(digits.get(..at)?, digits.get(at.checked_add(1)?..)?)
            .filter(|_| digits.len() == text.len());
    } else if !is_real(digits) {
        return None;
    }
    let value: f64 = std::str::from_utf8(text).ok()?.parse().ok()?;
    let value = single(value);
    value.is_finite().then_some(Object::Real(value))
}

/// Digits with a point, an exponent or both. (Rust's own reading of a real allows words too.)
fn is_real(digits: &[u8]) -> bool {
    let cut = digits.iter().position(|b| matches!(b, b'e' | b'E'));
    let (mantissa, exponent) = match cut {
        Some(at) => (digits.get(..at), at.checked_add(1).and_then(|at| digits.get(at..))),
        None => (Some(digits), None),
    };
    let mantissa = mantissa.unwrap_or_default();
    let points = mantissa.split(|b| *b == b'.').count();
    let is_whole = mantissa.iter().all(|b| b.is_ascii_digit() || *b == b'.');
    let has_digits = mantissa.iter().any(u8::is_ascii_digit);
    let exponent_fits = cut.is_none()
        || exponent.is_some_and(|e| {
            let e = e.strip_prefix(b"-").or(e.strip_prefix(b"+")).unwrap_or(e);
            !e.is_empty() && e.iter().all(u8::is_ascii_digit)
        });
    points <= 2 && is_whole && has_digits && exponent_fits
}

/// `digits` to the base that `base` spells, 2 to 36, as the 32 bits they are.
fn radix(base: &[u8], digits: &[u8]) -> Option<Object> {
    let base: u32 = std::str::from_utf8(base).ok()?.parse().ok()?;
    if !(2..=36).contains(&base) || digits.is_empty() {
        return None;
    }
    let value = digits.iter().try_fold(0u32, |all, d| {
        all.checked_mul(base)?.checked_add(char::from(*d).to_digit(base)?)
    })?;
    Some(Object::Int(value.cast_signed()))
}

/// A real as `cvs` writes it: six digits that count, without zeros at the end, and always with a point or an
/// exponent, so that it reads back as a real.
#[must_use]
pub fn text(v: f32) -> String {
    /// Digits that count, as Adobe's interpreters and Ghostscript write them.
    const DIGITS: usize = 6;
    if v == 0.0 {
        return "0.0".to_owned();
    }
    // One digit before the point and five after, and the exponent, which says where the point goes.
    let written = format!("{:.*e}", DIGITS.saturating_sub(1), v);
    let Some((mantissa, exponent)) = written.split_once('e') else { return written };
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let trim = |s: &str| s.trim_end_matches('0').trim_end_matches('.').to_owned();
    // As C's %g does: plain from a ten-thousandth up to six digits before the point.
    if !(-4..6).contains(&exponent) {
        let sign = if exponent < 0 { '-' } else { '+' };
        return format!("{}e{sign}{:02}", trim(mantissa), exponent.unsigned_abs());
    }
    let after = usize::try_from(5i32.saturating_sub(exponent)).unwrap_or(0);
    let plain = format!("{v:.after$}");
    let plain = if plain.contains('.') { trim(&plain) } else { plain };
    if plain.contains('.') { plain } else { format!("{plain}.0") }
}
