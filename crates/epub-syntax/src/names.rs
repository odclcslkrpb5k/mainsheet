//! Names of parts: when two are one, and which part an address in the book means.

use crate::{Error, add, owned};
use paranoid_unicode::{combining_class, decompose};

/// What stands for `/` in a key: less than any character of a name, which has no control characters, so that what is in a
/// folder stands right behind the folder's own name.
const SLASH: char = '\0';

/// What two names have in common that differ only in capitals, or in how an accent is written (EPUB 3.3 §4.2.3): the
/// letters without capitals and taken apart, their marks in Unicode's order.
pub(crate) fn key(name: &str) -> Result<String, Error> {
    if name.is_ascii() {
        let mut key = owned(name)?;
        key.make_ascii_lowercase();
        return Ok(key.replace('/', "\0"));
    }
    let mut key = String::new();
    // The marks since the last letter, each with its class and its place among them.
    let mut marks: Vec<(u8, usize, char)> = Vec::new();
    // To capitals and back: so that the two small sigmas are one, and the sharp s two of the other.
    for c in name.chars().flat_map(char::to_uppercase).flat_map(char::to_lowercase) {
        let c = if c == '/' { SLASH } else { c };
        apart(c, &mut |c| {
            let class = combining_class(c);
            if class == 0 {
                settle(&mut marks, &mut key)?;
                return add(&mut key, c);
            }
            let place = marks.len();
            crate::push(&mut marks, (class, place, c))
        })?;
    }
    settle(&mut marks, &mut key)?;
    Ok(key)
}

/// Puts marks in their order behind their letter.
fn settle(marks: &mut Vec<(u8, usize, char)>, key: &mut String) -> Result<(), Error> {
    marks.sort_unstable();
    marks.drain(..).try_for_each(|(_, _, mark)| add(key, mark))
}

/// The most steps in which Unicode takes a character apart: `ṩ` takes two, some Greek letters three.
const MAX_STEPS: usize = 4;

/// Gives the characters that `c` is made of, one after the other.
fn apart(c: char, give: &mut impl FnMut(char) -> Result<(), Error>) -> Result<(), Error> {
    // The first of two is taken apart again, the second never can be. (Unicode, 3.7.)
    let mut seconds = ['\0'; MAX_STEPS];
    let (mut first, mut count) = (c, 0usize);
    while let Some((one, other)) = decompose(first) {
        first = one;
        if let Some(other) = other {
            let Some(place) = seconds.get_mut(count) else { break };
            *place = other;
            count = count.saturating_add(1);
        }
    }
    give(first)?;
    seconds.iter().take(count).rev().try_for_each(|&second| give(second))
}

/// The most bytes of an address. The longest seen has some 200.
const MAX_ADDRESS: usize = 4096;

/// The part that an address means in a part of the folder `folder` (without a `/` at its end; empty for the root), and
/// what stands behind its `#`. `None` for one that means nothing in the book: on the network, too long, or no text.
///
/// `..` never leads out of the book: at its root it leads nowhere, as in browsers.
///
/// # Errors
/// [`Error::OutOfMemory`].
pub fn resolve<'r>(folder: &str, address: &'r str) -> Result<Option<(String, &'r str)>, Error> {
    let address = address.trim_matches([' ', '\t', '\r', '\n']);
    if address.len() > MAX_ADDRESS || has_scheme(address) || address.starts_with("//") {
        return Ok(None);
    }
    let (path, fragment) = address.split_once('#').unwrap_or((address, ""));
    let path = path.split_once('?').map_or(path, |(path, _)| path);
    let mut name = owned(if path.starts_with('/') { "" } else { folder })?;
    for part in path.split('/') {
        let Some(part) = decoded(part)? else { return Ok(None) };
        match part.as_str() {
            "" | "." => {}
            ".." => name.truncate(name.rfind('/').unwrap_or(0)),
            part => {
                if !name.is_empty() {
                    add(&mut name, '/')?;
                }
                name.try_reserve(part.len()).map_err(|_e| Error::OutOfMemory)?;
                name.push_str(part);
            }
        }
    }
    Ok(Some((name, fragment)))
}

/// Whether an address begins with a scheme, as `http:` is one (RFC 3986 §3.1).
fn has_scheme(address: &str) -> bool {
    let Some((scheme, _)) = address.split_once(':') else { return false };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// A part of a path with its `%XX` as what they stand for; `None` if that is no text, or a `/`, or what no name has.
fn decoded(part: &str) -> Result<Option<String>, Error> {
    if !part.contains(['%', '\\']) {
        return Ok(Some(owned(part)?));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(part.len()).map_err(|_e| Error::OutOfMemory)?;
    let mut rest = part.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        rest = after;
        let digit = |at: usize| after.get(at).and_then(|&c| char::from(c).to_digit(16));
        let byte = digit(0).zip(digit(1)).filter(|_| first == b'%');
        let byte =
            byte.and_then(|(high, low)| u8::try_from(high.checked_mul(16)?.checked_add(low)?).ok());
        if byte.is_some() {
            rest = after.get(2..).unwrap_or_default();
        }
        out.push(byte.unwrap_or(first));
    }
    let text = String::from_utf8(out).ok();
    Ok(text.filter(|text| !text.contains(|c: char| c.is_control() || matches!(c, '/' | '\\'))))
}

/// The folder a part is in.
pub(crate) fn folder(name: &str) -> &str {
    name.rsplit_once('/').map_or("", |(folder, _)| folder)
}
