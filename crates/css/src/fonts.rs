//! The fonts that a book brings: what an `@font-face` says of one.

use crate::sheet::Declaration;
use crate::token::Token;
use crate::value::{Address, Words, whole, words};
use crate::{Error, push};
use std::ops::RangeInclusive;
use std::rc::Rc;

/// A font's file, and what it is for.
#[derive(Debug, Clone, PartialEq)]
pub struct FontFace {
    pub family: Rc<str>,
    /// From 1 to 1000; more than one if the font can be of any between.
    pub weight: RangeInclusive<u16>,
    pub is_italic: bool,
    /// The first that can be read is the one.
    pub files: Vec<Address>,
    /// The characters it is for, in order; if there are none, for all it has.
    pub characters: Vec<RangeInclusive<u32>>,
}

impl FontFace {
    /// `None` if it has no name or no file.
    ///
    /// # Errors
    /// [`Error::OutOfMemory`].
    pub fn read(declarations: &[Declaration], sheet: u32) -> Result<Option<Self>, Error> {
        let mut font = Self {
            family: Rc::from(""),
            weight: 400..=400,
            is_italic: false,
            files: Vec::new(),
            characters: Vec::new(),
        };
        for Declaration { name, value, .. } in declarations {
            let tokens = words(value)?;
            let mut words = Words::new(&tokens, sheet);
            match name.as_str() {
                "font-family" => font.family = family(&tokens),
                "font-weight" => font.weight = weight(&mut words).unwrap_or(400..=400),
                "font-style" => {
                    font.is_italic =
                        words.one_of(&[("italic", true), ("oblique", true)]).unwrap_or(false);
                }
                "src" => font.files = files(&mut words)?,
                "unicode-range" => font.characters = characters(value)?,
                _ => {}
            }
        }
        Ok(Some(font).filter(|font| !font.family.is_empty() && !font.files.is_empty()))
    }
}

/// A text, or names with a space between them.
fn family(tokens: &[Token<'_>]) -> Rc<str> {
    let mut name = String::new();
    for token in tokens {
        let (Token::Text(word) | Token::Ident(word)) = token else { return Rc::from("") };
        if !name.is_empty() {
            name.push(' ');
        }
        name.push_str(word);
    }
    Rc::from(name)
}

fn weight(words: &mut Words<'_>) -> Option<RangeInclusive<u16>> {
    let mut one = || {
        let named = words.one_of(&[("normal", 400.0), ("bold", 700.0)]);
        let weight = named.or_else(|| words.number())?;
        u16::try_from(whole(weight.clamp(1.0, 1000.0))).ok()
    };
    let least = one()?;
    Some(least..=one().unwrap_or(least).max(least))
}

/// The addresses of a list. A font that the reader itself should have (`local`) is none of the book's.
fn files(words: &mut Words<'_>) -> Result<Vec<Address>, Error> {
    let mut files = Vec::new();
    while !words.is_done() {
        if let Some(address) = words.address() {
            push(&mut files, address)?;
        }
        // Up to the next comma: its kind, which its first bytes tell better.
        while !words.is_done() && !words.skip(',') {
            words.next();
        }
    }
    Ok(files)
}

/// `U+26, U+0-7F, U+4??`
fn characters(text: &str) -> Result<Vec<RangeInclusive<u32>>, Error> {
    /// More than any font needs.
    const MOST: usize = 1024;
    let mut ranges = Vec::new();
    for range in text.split(',').take(MOST) {
        let Some(range) =
            range.trim().strip_prefix(['U', 'u']).and_then(|rest| rest.strip_prefix('+'))
        else {
            continue;
        };
        let (first, last) = range.split_once('-').unwrap_or((range, range));
        let hex = |digits: &str, any: &str| u32::from_str_radix(&digits.replace('?', any), 16).ok();
        if let (Some(first), Some(last)) = (hex(first, "0"), hex(last, "F")) {
            push(&mut ranges, first..=last)?;
        }
    }
    // In order, and none within another or beside it: so one look by halves tells whether a character is in any.
    ranges.retain(|range: &RangeInclusive<u32>| !range.is_empty());
    ranges.sort_unstable_by_key(|range| *range.start());
    let mut joined: Vec<RangeInclusive<u32>> = Vec::new();
    for range in ranges {
        match joined.last_mut() {
            Some(last) if *range.start() <= last.end().saturating_add(1) => {
                *last = *last.start()..=*last.end().max(range.end());
            }
            _ => push(&mut joined, range)?,
        }
    }
    Ok(joined)
}
