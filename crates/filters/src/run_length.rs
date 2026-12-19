//! `RunLengthDecode` (ISO 32000-2 §7.4.5).

use crate::{Decoded, Error, Output};

/// A length byte L: 0..=127 copies the next L + 1 bytes, 129..=255 repeats the next byte
/// 257 - L times, 128 ends the data.
pub(crate) fn decode(input: &[u8], limit: usize) -> Decoded {
    let mut out = Output::new(limit);
    let mut i = 0usize;
    while let Some(&length) = input.get(i) {
        i = i.saturating_add(1);
        let result = match length {
            128 => return out.finish(None),
            0..=127 => {
                let n = usize::from(length).saturating_add(1);
                let end = i.saturating_add(n);
                let Some(literal) = input.get(i..end) else {
                    let rest = input.get(i..).unwrap_or_default();
                    let kept = out.extend(rest);
                    return out.finish(Some(kept.err().unwrap_or(Error::MissingEnd)));
                };
                i = end;
                out.extend(literal)
            }
            _ => {
                let n = 257usize.saturating_sub(usize::from(length));
                let Some(&byte) = input.get(i) else {
                    return out.finish(Some(Error::MissingEnd));
                };
                i = i.saturating_add(1);
                out.extend([byte; 128].get(..n.min(128)).unwrap_or_default())
            }
        };
        if let Err(e) = result {
            return out.finish(Some(e));
        }
    }
    out.finish(Some(Error::MissingEnd))
}
