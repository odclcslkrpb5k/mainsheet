//! Where a line may end: as Unicode's annex 14 has it, but for some pairs of signs that browsers part, or keep together,
//! otherwise. Books are written for what browsers do. The pairs were found by asking Chrome about all of ASCII's
//! (docs/plan-epub.md §13).

use crate::{Error, spend};
use mainsheet_css::Meter;
use paranoid_unicode::{Break, line_breaks};

/// Units of work for a character: a look into a table, and some twenty rules.
const CHARACTER_WORK: u64 = 20;

/// For each character, whether a line may end before it, or must.
///
/// # Errors
/// When the work is used up, or the memory.
pub fn line_ends(text: &[char], meter: &mut Meter) -> Result<Vec<Break>, Error> {
    let count = u64::try_from(text.len()).unwrap_or(u64::MAX);
    spend(meter, count.saturating_mul(CHARACTER_WORK))?;
    let mut ends = line_breaks(text).map_err(|_e| Error::OutOfMemory)?;
    let mut before = [None; 2];
    for (end, &c) in ends.iter_mut().zip(text) {
        if let [first, Some(last)] = before
            && let Some(may) = pair(first, last, c)
        {
            *end = if may { Break::May } else { Break::No };
        }
        before = [before[1], Some(c)];
    }
    Ok(ends)
}

/// Whether a line may end between two signs of ASCII, where that is not as the annex has it. `first` stands before both.
fn pair(first: Option<char>, last: char, next: char) -> Option<bool> {
    if !last.is_ascii_graphic() || !next.is_ascii_graphic() {
        return None;
    }
    let is_after_word = first.is_some_and(|c| c.is_ascii_alphanumeric());
    let may = match last {
        // `1990-2000`, but not `-5`.
        '-' => (next.is_ascii_digit() && is_after_word) || "\"'-|".contains(next),
        '?' => "-|".contains(next),
        '"' | '#' | '&' | '*' | '=' | '>' | '~' => "(<[{".contains(next),
        '%' | ')' | ',' | '+' | '.' | ':' | ';' | '\\' | ']' => next == '<',
        _ => false,
    };
    if may {
        return Some(true);
    }
    let may_not = match last {
        // (An address of a page is not parted at its strokes.)
        '/' => true,
        '!' | '|' | '}' => !"(<[{".contains(next),
        '$' => "$%+\\([{".contains(next),
        ',' | '.' | ':' | ';' => "$%+\\".contains(next) || next.is_ascii_digit(),
        '%' | ')' | '+' | '\\' | ']' => "$%+\\".contains(next),
        '-' => next == '$',
        _ => false,
    };
    may_not.then_some(false)
}
