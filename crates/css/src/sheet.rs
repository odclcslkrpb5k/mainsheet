//! A style sheet: its rules, and what stands beside them (CSS Syntax 3 §5, CSS 2.1 §4).

use crate::property::{self, Said};
use crate::selector::{Selector, Spaces, selectors};
use crate::token::{Token, Tokens};
use crate::{Error, Meter, owned, push, spend, units};

/// The most bytes of a sheet. The largest seen has 76 KB; and `border:0;` becomes 75 times as much in memory.
const MAX_SHEET: usize = 1 << 20;
/// The most brackets in each other: no rule known here has more than four.
const MAX_DEPTH: usize = 64;
/// Units of work for each byte: made into a token, of which a rule's are made up to four times over, and copied.
const BYTE_WORK: u64 = 60;

/// `name: value`, the name in small letters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    pub name: String,
    /// As it is written, without `!important`.
    pub value: String,
    pub is_important: bool,
}

/// Another sheet that counts before this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    pub address: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Rule {
    pub(crate) selectors: Vec<Selector>,
    pub(crate) declarations: Vec<Declaration>,
}

/// A style sheet, with what is for another medium left out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sheet {
    pub(crate) rules: Vec<Rule>,
    /// What each `@font-face` says.
    pub fonts: Vec<Vec<Declaration>>,
    pub imports: Vec<Import>,
}

impl Sheet {
    /// Reads a sheet, for a screen of the size of a page in CSS pixels.
    ///
    /// # Errors
    /// Any [`Error`]: a sheet that is not read to its end is not to be used.
    pub fn read(text: &str, page: (f64, f64), meter: &mut Meter) -> Result<Self, Error> {
        if text.len() > MAX_SHEET {
            return Err(Error::Limit("the size of a style sheet"));
        }
        spend(meter, units(text.len(), BYTE_WORK))?;
        let mut sheet = Self::default();
        // A mark of the byte order may stand first, and is no part of it.
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        sheet.rules(text, page, &mut Spaces::default(), true)?;
        Ok(sheet)
    }

    /// What a `style` attribute says. Its addresses will say the number.
    ///
    /// # Errors
    /// Any [`Error`].
    pub fn attribute(text: &str, number: u32, meter: &mut Meter) -> Result<Vec<Said>, Error> {
        if text.len() > MAX_SHEET {
            return Err(Error::Limit("the size of a style sheet"));
        }
        spend(meter, units(text.len(), BYTE_WORK))?;
        property::said(&declarations(text)?, number)
    }

    /// The declarations of each rule.
    pub fn blocks(&self) -> impl Iterator<Item = &[Declaration]> {
        self.rules.iter().map(|rule| rule.declarations.as_slice())
    }

    /// The rules of a sheet, or within a `@media`. (Those lie in each other as deep as brackets may.)
    fn rules(
        &mut self,
        text: &str,
        page: (f64, f64),
        spaces: &mut Spaces,
        mut may_import: bool,
    ) -> Result<(), Error> {
        let mut tokens = Tokens::new(text);
        loop {
            let from = tokens.at();
            let Some(token) = tokens.next() else { return Ok(()) };
            match token {
                Token::Space => {}
                Token::At(name) => {
                    let (words, block) = rest_of_rule(text, &mut tokens, true)?;
                    let name = name.to_ascii_lowercase();
                    match (name.as_str(), block) {
                        ("charset", None) => {}
                        ("namespace", None) => {
                            may_import = false;
                            spaces.add(words)?;
                        }
                        ("import", None) if may_import => {
                            if let Some(import) = import(words, page)? {
                                push(&mut self.imports, import)?;
                            }
                        }
                        ("media", Some(block)) => {
                            may_import = false;
                            if is_for_page(words, page) {
                                self.rules(block, page, spaces, false)?;
                            }
                        }
                        ("font-face", Some(block)) => {
                            may_import = false;
                            push(&mut self.fonts, declarations(block)?)?;
                        }
                        _ => may_import = false,
                    }
                }
                // As HTML's comments: some have them around the sheet.
                Token::Mark('<')
                    if text.get(from..).is_some_and(|rest| rest.starts_with("<!--")) =>
                {
                    tokens.go_to(from.saturating_add(4));
                }
                Token::Ident(ref name)
                    if name == "--"
                        && text.get(from..).is_some_and(|rest| rest.starts_with("-->")) =>
                {
                    tokens.next();
                }
                _ => {
                    may_import = false;
                    // What was read belongs to the selectors.
                    tokens.go_to(from);
                    let (words, block) = rest_of_rule(text, &mut tokens, false)?;
                    let (Some(block), Some(selectors)) = (block, selectors(words, spaces)?) else {
                        continue;
                    };
                    let declarations = declarations(block)?;
                    if !declarations.is_empty() {
                        push(&mut self.rules, Rule { selectors, declarations })?;
                    }
                }
            }
        }
    }
}

/// The brackets that are open.
#[derive(Default)]
struct Open(Vec<char>);

impl Open {
    /// Whether the token stands in no bracket, and neither opens nor closes one.
    fn is_outside(&mut self, token: &Token<'_>) -> Result<bool, Error> {
        let close = match token {
            Token::Open('(') | Token::Function(_) => ')',
            Token::Open('[') => ']',
            Token::Open(_) => '}',
            Token::Close(c) => {
                // One that closes nothing means nothing.
                if self.0.last() == Some(c) {
                    self.0.pop();
                    return Ok(false);
                }
                return Ok(self.0.is_empty());
            }
            _ => return Ok(self.0.is_empty()),
        };
        if self.0.len() >= MAX_DEPTH {
            return Err(Error::Limit("the depth of brackets in a style sheet"));
        }
        push(&mut self.0, close)?;
        Ok(false)
    }
}

/// What stands before a rule's `{`, and what is in it up to its `}`; without a block if it ends with a `;` (as only one with
/// an `@` does) or with the sheet.
fn rest_of_rule<'a>(
    text: &'a str,
    tokens: &mut Tokens<'a>,
    ends_with_semicolon: bool,
) -> Result<(&'a str, Option<&'a str>), Error> {
    let from = tokens.at();
    let mut open = Open::default();
    loop {
        let at = tokens.at();
        let words = || text.get(from..at).unwrap_or_default();
        let Some(token) = tokens.next() else { return Ok((words(), None)) };
        if token == Token::Open('{') && open.0.is_empty() {
            let begin = tokens.at();
            push(&mut open.0, '}')?;
            loop {
                let end = tokens.at();
                let Some(token) = tokens.next() else {
                    return Ok((words(), text.get(begin..)));
                };
                open.is_outside(&token)?;
                if open.0.is_empty() {
                    return Ok((words(), text.get(begin..end)));
                }
            }
        }
        if open.is_outside(&token)? && token == Token::Mark(';') && ends_with_semicolon {
            return Ok((words(), None));
        }
    }
}

/// The declarations of a block. One that is wrong is left out, up to the next `;`.
fn declarations(text: &str) -> Result<Vec<Declaration>, Error> {
    let mut found = Vec::new();
    let mut tokens = Tokens::new(text).placed();
    loop {
        let Some((_, token)) = tokens.next() else { return Ok(found) };
        let name = match token {
            Token::Space | Token::Mark(';') => continue,
            Token::Ident(name) => Some(name),
            _ => None,
        };
        // Up to the end of this one; and where its value begins, and an `!` that `important` stands behind.
        let (mut open, mut value, mut mark) = (Open::default(), None, None);
        let mut is_right = name.is_some();
        let mut end = text.len();
        for (at, token) in tokens.by_ref() {
            if open.is_outside(&token)? {
                if token == Token::Mark(';') {
                    end = at;
                    break;
                }
                match (value, &token) {
                    (None, Token::Mark(':')) => value = Some(at.saturating_add(1)),
                    (Some(_), Token::Mark('!')) => mark = Some((at, false)),
                    (Some(_), Token::Ident(word)) if word.eq_ignore_ascii_case("important") => {
                        mark = mark.filter(|mark| !mark.1).map(|(at, _)| (at, true));
                    }
                    (_, Token::Space) => {}
                    (None, _) | (Some(_), Token::Bad) => is_right = false,
                    // Something behind it: then it was none.
                    (Some(_), _) => mark = mark.filter(|mark| !mark.1),
                }
            }
        }
        let (Some(name), Some(value), true) = (name, value, is_right) else { continue };
        let is_important = matches!(mark, Some((_, true)));
        let end = mark.filter(|mark| mark.1).map_or(end, |mark| mark.0);
        let value = text.get(value..end).unwrap_or_default().trim();
        if value.is_empty() {
            continue;
        }
        let mut name = owned(&name)?;
        name.make_ascii_lowercase();
        push(&mut found, Declaration { name, value: owned(value)?, is_important })?;
    }
}

/// Behind `@import`: an address, and for what media.
fn import(words: &str, page: (f64, f64)) -> Result<Option<Import>, Error> {
    let mut tokens = Tokens::new(words);
    let mut next = || tokens.find(|token| *token != Token::Space);
    let address = match next() {
        Some(Token::Text(address) | Token::Url(address)) => owned(&address)?,
        Some(Token::Function(name)) if name.eq_ignore_ascii_case("url") => {
            let Some(Token::Text(address)) = next() else { return Ok(None) };
            if next() != Some(Token::Close(')')) {
                return Ok(None);
            }
            owned(&address)?
        }
        _ => return Ok(None),
    };
    let media = words.get(tokens.at()..).unwrap_or_default();
    Ok(is_for_page(media, page).then_some(Import { address }))
}

/// Whether a list of media has ours: a screen of the size of a page in CSS pixels, without a mouse or a script.
/// (Media Queries 3.)
#[must_use]
pub fn is_for_page(list: &str, page: (f64, f64)) -> bool {
    list.trim().is_empty() || list.split(',').any(|query| fits(query, page).unwrap_or(false))
}

/// Whether one of the list is ours; `None` if it is wrong, or asks for what is not known.
fn fits(query: &str, (width, height): (f64, f64)) -> Option<bool> {
    let mut tokens = Tokens::new(query).filter(|token| *token != Token::Space).peekable();
    let is_word = |token: &Token<'_>, word: &str| matches!(token, Token::Ident(name) if name.eq_ignore_ascii_case(word));
    let is_not = tokens.next_if(|token| is_word(token, "not")).is_some();
    if !is_not {
        tokens.next_if(|token| is_word(token, "only"));
    }
    let mut fits = true;
    let mut is_first = true;
    while let Some(token) = tokens.next() {
        if !is_first {
            if !is_word(&token, "and") {
                return None;
            }
            if tokens.next()? != Token::Open('(') {
                return None;
            }
        } else if let Token::Ident(kind) = &token {
            fits &= kind.eq_ignore_ascii_case("all") || kind.eq_ignore_ascii_case("screen");
            is_first = false;
            continue;
        } else if token != Token::Open('(') {
            return None;
        }
        is_first = false;
        let Token::Ident(feature) = tokens.next()? else { return None };
        let value = match tokens.next()? {
            Token::Close(')') => None,
            Token::Mark(':') => {
                let value = tokens.next()?;
                if tokens.next()? != Token::Close(')') {
                    return None;
                }
                Some(value)
            }
            _ => return None,
        };
        let pixels = |value: &Option<Token<'_>>| match value {
            Some(Token::Number(number, unit)) => match unit.to_ascii_lowercase().as_str() {
                "px" => Some(*number),
                "em" | "rem" => Some(number * 16.0),
                "in" => Some(number * 96.0),
                "cm" => Some(number * 96.0 / 2.54),
                "pt" => Some(number * 4.0 / 3.0),
                "" if *number == 0.0 => Some(0.0),
                _ => None,
            },
            _ => None,
        };
        fits &= match feature.to_ascii_lowercase().as_str() {
            "min-width" | "min-device-width" => width >= pixels(&value)?,
            "max-width" | "max-device-width" => width <= pixels(&value)?,
            "min-height" | "min-device-height" => height >= pixels(&value)?,
            "max-height" | "max-device-height" => height <= pixels(&value)?,
            "orientation" => match value? {
                Token::Ident(word) if word.eq_ignore_ascii_case("portrait") => height >= width,
                Token::Ident(word) if word.eq_ignore_ascii_case("landscape") => height < width,
                _ => return None,
            },
            "color" => true,
            "monochrome" => false,
            _ => return None,
        };
    }
    (!is_first).then_some(fits != is_not)
}
