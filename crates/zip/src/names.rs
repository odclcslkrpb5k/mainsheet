//! What an entry may be called, and when two names are one.

use crate::{Entry, Error, Meter, Rules};
use std::cmp::Ordering;

/// The characters of a name as they count. In a package `%XX` for one of ASCII is that character (ECMA-376 part 2 has a
/// space be written so, and many write it as it is); a byte outside ASCII stays as it is written.
fn characters(rules: Rules, name: &[u8]) -> impl Iterator<Item = u8> {
    let mut rest = name;
    std::iter::from_fn(move || {
        let (&first, after) = rest.split_first()?;
        rest = after;
        if rules == Rules::Opc
            && first == b'%'
            && let Some(byte @ ..0x80) = escaped(after)
        {
            rest = after.get(2..).unwrap_or_default();
            return Some(byte);
        }
        Some(first)
    })
}

/// The byte that two digits at the beginning of `text` stand for.
fn escaped(text: &[u8]) -> Option<u8> {
    let digit = |at: usize| text.get(at).and_then(|&c| char::from(c).to_digit(16));
    u8::try_from(digit(0)?.checked_mul(16)?.checked_add(digit(1)?)?).ok()
}

/// The order of names: capitals are the same as small letters, and `/` comes before all else, so that what
/// is in a folder stands right behind the folder's own name.
pub(crate) fn order(rules: Rules, a: &[u8], b: &[u8]) -> Ordering {
    let rank = |c: u8| if c == b'/' { 0 } else { c.to_ascii_lowercase() };
    characters(rules, a).map(rank).cmp(characters(rules, b).map(rank))
}

/// Whether a name is one that all readers take for the same.
pub(crate) fn check(rules: Rules, name: &[u8]) -> Result<(), Error> {
    match rules {
        Rules::Opc => check_ascii(name)?,
        Rules::Epub => check_utf8(name)?,
    }
    // A folder's name ends with a slash.
    let path = name.strip_suffix(b"/").unwrap_or(name);
    // (Of an empty part, `.` and `..`, and of any other that ends so: some systems leave out dots and spaces there.)
    if path.split(|&c| c == b'/').any(|part| part.last().is_none_or(|c| matches!(c, b'.' | b' '))) {
        return Err(Error::Refused(
            "a name with a part that is empty, or ends with a dot or a space",
        ));
    }
    if rules == Rules::Opc { check_escapes(name) } else { Ok(()) }
}

/// UTF-8 without what nobody sees or some systems read otherwise: control characters, and `\` and `:`, which make
/// other paths there. (EPUB 3.3 §4.2.3 forbids these and more, `"*<>?|` among them; those change nothing here.)
fn check_utf8(name: &[u8]) -> Result<(), Error> {
    let name = str::from_utf8(name).map_err(|_e| Error::Refused("a name that is no UTF-8"))?;
    if name.chars().any(|c| c.is_control() || matches!(c, '\\' | ':')) {
        return Err(Error::Refused("a name with a control character, \\ or :"));
    }
    Ok(())
}

fn check_ascii(name: &[u8]) -> Result<(), Error> {
    // A semicolon and a number behind a name are a version to some readers, who leave them out.
    if !name.iter().all(|&c| matches!(c, b' '..=b'~') && !matches!(c, b'\\' | b';')) {
        return Err(Error::Refused(
            "a name with other characters than visible ASCII, or with \\ or ;",
        ));
    }
    Ok(())
}

/// `%XX` stands for a byte outside ASCII, or for a character that may not stand for itself: not for one that may, and
/// not for one that would change what the name is.
fn check_escapes(name: &[u8]) -> Result<(), Error> {
    let mut rest = name;
    while let Some(at) = rest.iter().position(|&c| c == b'%') {
        rest = rest.get(at.saturating_add(1)..).unwrap_or_default();
        let is_right = escaped(rest).is_some_and(|byte| match byte {
            0x80.. => true,
            ..b' ' | 0x7F | b'/' | b'\\' | b'%' | b';' | b'-' | b'.' | b'_' | b'~' => false,
            byte => !byte.is_ascii_alphanumeric(),
        });
        // Nor a space at the end of a part.
        let ends = matches!(rest.get(2), None | Some(b'/'));
        if !is_right || (ends && escaped(rest) == Some(b' ')) {
            return Err(Error::Refused(
                "a % in a name that stands for what needs none, or may not be there",
            ));
        }
    }
    Ok(())
}

/// Puts the entries in the order of their names, and refuses two that name one thing, and a name that is
/// a file's and a folder's.
pub(crate) fn sort_and_check(
    entries: &mut [Entry<'_>],
    rules: Rules,
    meter: &mut Meter,
) -> Result<(), Error> {
    // Each name is compared about as often as the number of entries has binary digits.
    let digits = u64::from(usize::BITS.saturating_sub(entries.len().leading_zeros()));
    let letters = entries.iter().fold(0usize, |sum, entry| sum.saturating_add(entry.name.len()));
    meter.spend_for(letters, digits.saturating_add(4))?;
    for entry in entries.iter() {
        check(rules, entry.name)?;
    }
    entries.sort_unstable_by(|a, b| order(rules, a.name, b.name));
    for (before, after) in entries.iter().zip(entries.iter().skip(1)) {
        may_both_be(rules, before.name, after.name)?;
    }
    Ok(())
}

/// Two names that stand one behind the other: neither the same, nor the first a folder of the second.
pub(crate) fn may_both_be(rules: Rules, before: &[u8], after: &[u8]) -> Result<(), Error> {
    let mut rest = characters(rules, after);
    let is_start =
        characters(rules, before).all(|c| rest.next().is_some_and(|d| c.eq_ignore_ascii_case(&d)));
    match rest.next() {
        _ if !is_start => Ok(()),
        None => Err(Error::Refused("two entries of one name")),
        Some(b'/') => Err(Error::Refused("a name that is a file's and a folder's")),
        Some(_) => Ok(()),
    }
}
