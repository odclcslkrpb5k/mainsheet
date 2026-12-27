//! Words out of bytes (PostScript Language Reference, §3.2). It looks at what lies before it and says what the next
//! word is and how far it goes, and allocates nothing but the text of a string: where the bytes come from, and what
//! becomes of the words, is for others.

use crate::error::Error;

/// A word.
#[derive(Debug, Clone, PartialEq)]
pub enum Word<'a> {
    /// A number or the name of something to execute: which, [`crate::number::parse`] tells.
    Plain(&'a [u8]),
    /// `/name`.
    Literal(&'a [u8]),
    /// `//name`: its value, looked up at once.
    Immediate(&'a [u8]),
    /// `(...)`, `<...>` or `<~...~>`, as the bytes it stands for.
    String(Vec<u8>),
    /// `{`.
    Open,
    /// `}`.
    Close,
}

/// What lies ahead.
#[derive(Debug, Clone, PartialEq)]
pub enum Ahead<'a> {
    /// A word, and the bytes up to its end.
    Word(Word<'a>, usize),
    /// Nothing but space and comments; so many bytes of it that need not be looked at again.
    Nothing(usize),
    /// The bytes end in the middle of a word. More may follow; so many before it are done with.
    Cut(usize),
}

#[must_use]
pub fn is_space(b: u8) -> bool {
    matches!(b, 0 | b'\t' | b'\n' | 0x0C | b'\r' | b' ')
}

fn is_special(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn is_regular(b: u8) -> bool {
    !is_space(b) && !is_special(b)
}

/// The next word of `bytes`; `ended` says that nothing follows them.
///
/// # Errors
/// [`Error::Syntax`] for what is no word, such as a `)` alone.
pub fn next(bytes: &[u8], ended: bool) -> Result<Ahead<'_>, Error> {
    let mut start = 0usize;
    loop {
        let rest = bytes.get(start..).unwrap_or_default();
        let Some(space) = rest.iter().position(|b| !is_space(*b)) else {
            return Ok(Ahead::Nothing(bytes.len()));
        };
        start = start.saturating_add(space);
        let rest = rest.get(space..).unwrap_or_default();
        if rest.first() != Some(&b'%') {
            break;
        }
        match rest.iter().position(|b| matches!(b, b'\n' | b'\r')) {
            Some(end) => start = start.saturating_add(end),
            None if ended => return Ok(Ahead::Nothing(bytes.len())),
            None => return Ok(Ahead::Cut(start)),
        }
    }
    let rest = bytes.get(start..).unwrap_or_default();
    let word = match rest {
        [b'<' | b'>' | b'/'] if !ended => None,
        [b'{', ..] => Some((Word::Open, 1)),
        [b'}', ..] => Some((Word::Close, 1)),
        [b'[' | b']', ..] => Some((Word::Plain(rest.get(..1).unwrap_or_default()), 1)),
        [b'<', b'<', ..] | [b'>', b'>', ..] => {
            Some((Word::Plain(rest.get(..2).unwrap_or_default()), 2))
        }
        [b'<', b'~', ..] => base85(rest, ended)?,
        [b'<', ..] => hexadecimal(rest, ended)?,
        [b')' | b'>', ..] => return Err(Error::Syntax),
        [b'(', ..] => text(rest, ended)?,
        [b'/', b'/', name @ ..] => {
            regular(name, ended).map(|n| (Word::Immediate(n), n.len().saturating_add(2)))
        }
        [b'/', name @ ..] => {
            regular(name, ended).map(|n| (Word::Literal(n), n.len().saturating_add(1)))
        }
        _ => regular(rest, ended).map(|n| (Word::Plain(n), n.len())),
    };
    Ok(match word {
        Some((word, len)) => Ahead::Word(word, start.saturating_add(len)),
        None if ended => return Err(Error::Syntax),
        None => Ahead::Cut(start),
    })
}

/// The regular characters `bytes` begins with, if their end is there.
fn regular(bytes: &[u8], ended: bool) -> Option<&[u8]> {
    match bytes.iter().position(|b| !is_regular(*b)) {
        Some(end) => bytes.get(..end),
        None => ended.then_some(bytes),
    }
}

type Found<'a> = Option<(Word<'a>, usize)>;

/// A string in parentheses, which it may hold in pairs, with its escapes read.
fn text(bytes: &[u8], ended: bool) -> Result<Found<'_>, Error> {
    let mut out = Vec::new();
    let mut open = 0u32;
    let mut rest = bytes;
    let at = |rest: &[u8]| bytes.len().saturating_sub(rest.len());
    while let Some((byte, after)) = rest.split_first() {
        rest = after;
        match byte {
            b'(' => {
                open = open.saturating_add(1);
                if open == 1 {
                    continue;
                }
                out.push(b'(');
            }
            b')' => {
                open = open.saturating_sub(1);
                if open == 0 {
                    return Ok(Some((Word::String(out), at(rest))));
                }
                out.push(b')');
            }
            // However a line ends in the file, it is a newline in the string.
            b'\r' => {
                rest = rest.strip_prefix(b"\n").unwrap_or(rest);
                out.push(b'\n');
            }
            b'\\' => rest = escape(rest, &mut out),
            _ => out.push(*byte),
        }
    }
    if ended { Err(Error::Syntax) } else { Ok(None) }
}

/// What a backslash before `rest` stands for goes into `out`; the bytes after it come back.
fn escape<'a>(rest: &'a [u8], out: &mut Vec<u8>) -> &'a [u8] {
    let Some((byte, after)) = rest.split_first() else { return rest };
    let plain = match byte {
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        b'b' => 0x08,
        b'f' => 0x0C,
        // A line that goes on: nothing at all.
        b'\n' => return after,
        b'\r' => return after.strip_prefix(b"\n").unwrap_or(after),
        b'0'..=b'7' => {
            let digits = rest.iter().take(3).take_while(|b| matches!(b, b'0'..=b'7'));
            let (mut value, mut count) = (0u32, 0usize);
            for digit in digits {
                value =
                    value.saturating_mul(8).saturating_add(u32::from(digit.saturating_sub(b'0')));
                count = count.saturating_add(1);
            }
            // The high bit of three digits too large is dropped.
            out.push(u8::try_from(value & 0xFF).unwrap_or(0));
            return rest.get(count..).unwrap_or_default();
        }
        other => *other,
    };
    out.push(plain);
    after
}

/// A string of hexadecimal digits; one that is missing at the end is 0.
fn hexadecimal(bytes: &[u8], ended: bool) -> Result<Found<'_>, Error> {
    let Some(end) = bytes.iter().position(|b| *b == b'>') else {
        return if ended { Err(Error::Syntax) } else { Ok(None) };
    };
    let mut out = Vec::new();
    let mut half: Option<u32> = None;
    for byte in bytes.get(1..end).unwrap_or_default() {
        if is_space(*byte) {
            continue;
        }
        let digit = char::from(*byte).to_digit(16).ok_or(Error::Syntax)?;
        match half.take() {
            None => half = Some(digit),
            Some(high) => out.push(pair(high, digit)),
        }
    }
    if let Some(high) = half {
        out.push(pair(high, 0));
    }
    Ok(Some((Word::String(out), end.saturating_add(1))))
}

/// The byte of two hexadecimal digits.
pub(crate) fn pair(high: u32, low: u32) -> u8 {
    u8::try_from((high << 4 | low) & 0xFF).unwrap_or(0)
}

/// A string in base 85.
fn base85(bytes: &[u8], ended: bool) -> Result<Found<'_>, Error> {
    let Some(end) = bytes.windows(2).position(|w| w == b"~>") else {
        return if ended { Err(Error::Syntax) } else { Ok(None) };
    };
    let mut decoder = crate::decode::Base85::default();
    let mut out = Vec::new();
    let end = end.saturating_add(2);
    let inside = bytes.get(2..end).unwrap_or_default();
    let step = decoder.step(inside, &mut out, usize::MAX);
    if step.state == crate::decode::State::Ended {
        Ok(Some((Word::String(out), end)))
    } else {
        Err(Error::Syntax)
    }
}
