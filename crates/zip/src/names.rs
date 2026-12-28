//! What an entry may be called, and when two names are one.

use crate::{Entry, Error, Meter};
use std::cmp::Ordering;

/// The order of names: capitals are the same as small letters, and `/` comes before all else, so that what
/// is in a folder stands right behind the folder's own name.
pub(crate) fn order(a: &[u8], b: &[u8]) -> Ordering {
    let rank = |c: &u8| if *c == b'/' { 0 } else { c.to_ascii_lowercase() };
    a.iter().map(rank).cmp(b.iter().map(rank))
}

/// Whether a name is one that all readers take for the same.
pub(crate) fn check(name: &[u8]) -> Result<(), Error> {
    if !name.iter().all(|&c| matches!(c, b' '..=b'~') && c != b'\\') {
        return Err(Error::Refused("a name with other characters than visible ASCII"));
    }
    // A folder's name ends with a slash.
    let path = name.strip_suffix(b"/").unwrap_or(name);
    if path.split(|&c| c == b'/').any(|part| matches!(part, b"" | b"." | b"..")) {
        return Err(Error::Refused("a name with an empty part, or a . or .. in it"));
    }
    // `%XX` stands for a byte outside ASCII, which has no other way to be written.
    let mut rest = name;
    while let Some(at) = rest.iter().position(|&c| c == b'%') {
        rest = rest.get(at.saturating_add(1)..).unwrap_or_default();
        let digit = |c: Option<&u8>| c.and_then(|&c| char::from(c).to_digit(16));
        if digit(rest.first()).is_none_or(|high| high < 8) || digit(rest.get(1)).is_none() {
            return Err(Error::Refused("a % in a name that is not for a byte outside ASCII"));
        }
    }
    Ok(())
}

/// Puts the entries in the order of their names, and refuses two that name one thing, and a name that is
/// a file's and a folder's.
pub(crate) fn sort_and_check(entries: &mut [Entry<'_>], meter: &mut Meter) -> Result<(), Error> {
    // Each name is compared about as often as the number of entries has binary digits.
    let digits = u64::from(usize::BITS.saturating_sub(entries.len().leading_zeros()));
    let letters = entries.iter().fold(0usize, |sum, entry| sum.saturating_add(entry.name.len()));
    meter.spend_for(letters, digits.saturating_add(4))?;
    for entry in entries.iter() {
        check(entry.name)?;
    }
    entries.sort_unstable_by(|a, b| order(a.name, b.name));
    for (before, after) in entries.iter().zip(entries.iter().skip(1)) {
        may_both_be(before.name, after.name)?;
    }
    Ok(())
}

/// Two names that stand one behind the other: neither the same, nor the first a folder of the second.
pub(crate) fn may_both_be(before: &[u8], after: &[u8]) -> Result<(), Error> {
    let start = after.get(..before.len()).unwrap_or(after);
    if order(before, start) != Ordering::Equal {
        return Ok(());
    }
    match after.get(before.len()) {
        None => Err(Error::Refused("two entries of one name")),
        Some(b'/') => Err(Error::Refused("a name that is a file's and a folder's")),
        Some(_) => Ok(()),
    }
}
