//! `ASCIIHexDecode` and `ASCII85Decode` (ISO 32000-2 §7.4.2, §7.4.3).

use crate::{Decoded, Error, Output};

fn is_white(b: u8) -> bool {
    matches!(b, 0 | b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => b.checked_sub(b'0'),
        b'a'..=b'f' => b.checked_sub(b'a').and_then(|v| v.checked_add(10)),
        b'A'..=b'F' => b.checked_sub(b'A').and_then(|v| v.checked_add(10)),
        _ => None,
    }
}

/// Hex digit pairs, whitespace ignored, `>` ends the data; an odd final digit is followed by 0.
pub(crate) fn decode_hex(input: &[u8], limit: usize) -> Decoded {
    let mut out = Output::new(limit);
    let mut high: Option<u8> = None;
    let flush = |out: &mut Output, high: Option<u8>| match high {
        Some(h) => out.push(h.wrapping_shl(4)),
        None => Ok(()),
    };
    for (at, &b) in input.iter().enumerate() {
        if is_white(b) {
            continue;
        }
        if b == b'>' {
            let problem = flush(&mut out, high).err();
            return out.finish(problem);
        }
        let Some(v) = hex_value(b) else { return out.finish(Some(Error::BadInput { at })) };
        match high.take() {
            None => high = Some(v),
            Some(h) => {
                if let Err(e) = out.push(h.wrapping_shl(4) | v) {
                    return out.finish(Some(e));
                }
            }
        }
    }
    let problem = flush(&mut out, high).err().or(Some(Error::MissingEnd));
    out.finish(problem)
}

/// Base-85 groups of five characters `!`..=`u`, `z` for four zero bytes, whitespace ignored,
/// `~>` ends the data. A final group of n < 5 characters gives n - 1 bytes. A leading `<~`
/// (which some writers include) is skipped.
pub(crate) fn decode_85(input: &[u8], limit: usize) -> Decoded {
    let mut out = Output::new(limit);
    let body = input.strip_prefix(b"<~").unwrap_or(input);
    let offset = input.len().saturating_sub(body.len());
    let mut group = [0u8; 5];
    let mut filled = 0usize;
    for (i, &b) in body.iter().enumerate() {
        let at = i.saturating_add(offset);
        if is_white(b) {
            continue;
        }
        if b == b'~' {
            // The end marker; `~` anywhere else is invalid, and a lone `~` at the end is tolerated.
            let ends = matches!(body.get(i.saturating_add(1)), Some(b'>') | None);
            if !ends {
                return out.finish(Some(Error::BadInput { at }));
            }
            let problem = final_group(&mut out, group, filled, at).err();
            return out.finish(problem);
        }
        if b == b'z' && filled == 0 {
            if let Err(e) = out.extend(&[0; 4]) {
                return out.finish(Some(e));
            }
            continue;
        }
        let Some(digit) = b.checked_sub(b'!').filter(|&d| d < 85) else {
            return out.finish(Some(Error::BadInput { at }));
        };
        if let Some(slot) = group.get_mut(filled) {
            *slot = digit;
        }
        filled = filled.saturating_add(1);
        if filled == 5 {
            match group_value(group) {
                Some(v) => {
                    if let Err(e) = out.extend(&v.to_be_bytes()) {
                        return out.finish(Some(e));
                    }
                }
                None => return out.finish(Some(Error::BadInput { at })),
            }
            filled = 0;
        }
    }
    let problem =
        final_group(&mut out, group, filled, input.len()).err().or(Some(Error::MissingEnd));
    out.finish(problem)
}

fn group_value(digits: [u8; 5]) -> Option<u32> {
    digits.into_iter().try_fold(0u32, |acc, d| acc.checked_mul(85)?.checked_add(u32::from(d)))
}

/// A trailing group of 2..=4 characters, padded with `u` (84), gives one byte fewer than it has
/// characters. A single character is invalid.
fn final_group(out: &mut Output, group: [u8; 5], filled: usize, at: usize) -> Result<(), Error> {
    match filled {
        0 => Ok(()),
        1 => Err(Error::BadInput { at }),
        _ => {
            let mut padded = [84u8; 5];
            for (slot, &d) in padded.iter_mut().zip(group.iter().take(filled)) {
                *slot = d;
            }
            let value = group_value(padded).ok_or(Error::BadInput { at })?;
            let bytes = value.to_be_bytes();
            out.extend(bytes.get(..filled.saturating_sub(1)).unwrap_or_default())
        }
    }
}
