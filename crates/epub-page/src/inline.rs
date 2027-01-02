//! Pictures that stand in an address itself (RFC 2397): `data:image/png;base64,iVBOR…`.

use crate::{Error, spend};
use mainsheet_css::Meter;

/// What such an address holds.
#[derive(Debug)]
pub(crate) struct Inline {
    pub(crate) data: Vec<u8>,
    /// It is said to be a drawing. (All others tell by their first bytes what they are.)
    pub(crate) is_drawing: bool,
}

/// Units of work for each byte of an address.
const BYTE_WORK: u64 = 4;

/// The value of a letter in one of the 64 that stand for six bits each (RFC 4648 §4).
fn six_bits(letter: u8) -> Option<u32> {
    let (first, value) = match letter {
        b'A'..=b'Z' => (b'A', 0),
        b'a'..=b'z' => (b'a', 26),
        b'0'..=b'9' => (b'0', 52),
        b'+' => (b'+', 62),
        b'/' => (b'/', 63),
        _ => return None,
    };
    Some(u32::from(letter.wrapping_sub(first)).saturating_add(value))
}

/// Bytes of which three were written as four letters. `None` if anything else is among them but white space, and `=` at the end.
fn from_letters(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    // (More than it needs, by a third.)
    out.try_reserve_exact(text.len()).ok()?;
    let end = text.iter().rposition(|b| !(b.is_ascii_whitespace() || *b == b'='));
    let letters = text.get(..=end?)?;
    let (mut held, mut bits) = (0_u32, 0_u32);
    for letter in letters.iter().filter(|b| !b.is_ascii_whitespace()) {
        held = held.wrapping_shl(6) | six_bits(*letter)?;
        bits = bits.saturating_add(6);
        if let Some(rest) = bits.checked_sub(8) {
            bits = rest;
            out.push(held.wrapping_shr(rest).to_le_bytes()[0]);
        }
    }
    Some(out)
}

/// Bytes as they are in an address: `%` and two digits stand for one (RFC 3986 §2.1).
pub(crate) fn from_percents(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(text.len()).ok()?;
    let digit = |b: Option<u8>| char::from(b?).to_digit(16);
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        let mut ahead = bytes.clone();
        match (byte, digit(ahead.next()), digit(ahead.next())) {
            (b'%', Some(high), Some(low)) => {
                out.push((high.wrapping_shl(4) | low).to_le_bytes()[0]);
                bytes = ahead;
            }
            _ => out.push(byte),
        }
    }
    Some(out)
}

/// What an address holds itself, if it is such a one. What that costs depends on its length alone.
pub(crate) fn inline(address: &str, meter: &mut Meter) -> Result<Option<Inline>, Error> {
    /// What such an address begins with, in capitals or not.
    const SCHEME: &str = "data:";
    let address = address.trim_start();
    if !address.get(..SCHEME.len()).is_some_and(|start| start.eq_ignore_ascii_case(SCHEME)) {
        return Ok(None);
    }
    let length = u64::try_from(address.len()).unwrap_or(u64::MAX);
    spend(meter, length.saturating_mul(BYTE_WORK))?;
    let rest = address.get(SCHEME.len()..).unwrap_or_default();
    let Some((kind, data)) = rest.split_once(',') else { return Ok(None) };
    let kind = kind.to_ascii_lowercase();
    let mut words = kind.split(';').map(str::trim);
    let is_drawing = words.next() == Some("image/svg+xml");
    let data = from_percents(data);
    let data = if words.next_back() == Some("base64") {
        data.and_then(|data| from_letters(&data))
    } else {
        data
    };
    Ok(data.map(|data| Inline { data, is_drawing }))
}
