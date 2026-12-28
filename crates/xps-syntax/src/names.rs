//! References to parts, brought to the one form in which names are compared.

use crate::Error;

/// The part that `reference`, in the part `base`, stands for: its name without the first `/`, visible ASCII, with
/// `%XX` for bytes outside ASCII only. (Capitals are left: names are compared without them.)
///
/// `None` if it leads out of the document, or is no name a part can have.
///
/// # Errors
/// [`Error::OutOfMemory`].
pub fn resolve(base: &str, reference: &str) -> Result<Option<String>, Error> {
    let reference = reference.split_once('#').map_or(reference, |(name, _)| name);
    if reference.starts_with("//") || has_scheme(reference) || reference.is_empty() {
        return Ok(None);
    }
    let mut out = String::new();
    // A byte outside ASCII becomes three, and the base stands before it.
    let others = reference.bytes().filter(|b| !b.is_ascii()).count();
    let most = others
        .saturating_mul(2)
        .saturating_add(reference.len())
        .saturating_add(base.len())
        .saturating_add(1);
    out.try_reserve_exact(most).map_err(|_e| Error::OutOfMemory)?;
    let rest = if let Some(rest) = reference.strip_prefix('/') {
        rest
    } else {
        out.push_str(base.rsplit_once('/').map_or("", |(folder, _)| folder));
        reference
    };
    let mut parts = rest.split('/').peekable();
    while let Some(part) = parts.next() {
        let before = out.len();
        if !out.is_empty() {
            out.push('/');
        }
        let begun = out.len();
        if !write_part(&mut out, part) {
            return Ok(None);
        }
        match out.get(begun..) {
            // An empty part, in the middle or at the end; and a name that ends in a folder.
            None | Some("") => return Ok(None),
            Some("." | "..") if parts.peek().is_none() => return Ok(None),
            Some(".") => out.truncate(before),
            Some("..") => {
                out.truncate(before);
                if out.is_empty() {
                    return Ok(None);
                }
                out.truncate(out.rfind('/').unwrap_or(0));
            }
            Some(_) => {}
        }
    }
    Ok(Some(out))
}

/// Whether it begins as `http:` does.
pub(crate) fn has_scheme(reference: &str) -> bool {
    let end = reference.find([':', '/', '?']);
    let scheme = end.filter(|&end| reference.get(end..).is_some_and(|rest| rest.starts_with(':')));
    let Some(scheme) = scheme.and_then(|end| reference.get(..end)) else { return false };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
}

/// Writes one part of a name in the common form; false if no name has such a part.
fn write_part(out: &mut String, part: &str) -> bool {
    let mut bytes = part.bytes();
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'%' {
            let mut digit = || bytes.next().and_then(|b| char::from(b).to_digit(16));
            let (Some(high), Some(low)) = (digit(), digit()) else { return false };
            let value = high.saturating_mul(16).saturating_add(low);
            u8::try_from(value).unwrap_or(0)
        } else {
            byte
        };
        match byte {
            0x80.. => {
                out.push('%');
                for digit in [byte >> 4, byte & 15] {
                    out.push(char::from_digit(digit.into(), 16).unwrap_or('0'));
                }
            }
            b'/' | b'\\' | b'%' | b'?' | 0..b' ' | 0x7F => return false,
            _ => out.push(char::from(byte)),
        }
    }
    true
}
