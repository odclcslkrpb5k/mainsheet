//! Selectors, as far as books use them (Selectors 3), each as its parts from left to right.

use crate::token::{Token, Tokens};
use crate::{Error, owned, push};

/// The most parts of a selector. The most seen are 5.
pub(crate) const MAX_PARTS: usize = 16;
/// The most conditions of one part: names, classes, attributes and the like.
const MAX_CONDITIONS: usize = 32;

/// How a part stands to the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Joint {
    /// It is the first.
    First,
    /// Somewhere within it.
    Within,
    /// Right within it.
    Child,
    /// Right behind it, below the same parent.
    Next,
    /// Somewhere behind it, below the same parent.
    Later,
}

/// What an element is asked for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Condition {
    Tag(String),
    Id(String),
    Class(String),
    /// The last is whether capitals are the same as small letters: then what is wanted is in small ones.
    Attribute(String, Compare, String, bool),
    /// Its place among its parent's children, or among those of its name, from the beginning or the end, is one of
    /// `step` · n + `from`, with n from 0.
    Nth {
        step: i32,
        from: i32,
        of_name: bool,
        from_end: bool,
    },
    /// It leads somewhere.
    Link,
    Root,
    /// Nothing is in it.
    Empty,
    Language(String),
    /// Its parent has no other child, or none of its name.
    Only {
        of_name: bool,
    },
    /// Of something that never is, as a mouse that is over it.
    Never,
    /// All conditions of one of these hold (`:is()`); and whether it counts as they do, or not at all (`:where()`).
    AnyOf(Vec<Vec<Condition>>, bool),
    Not(Box<Condition>),
}

/// How the value of an attribute is compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Compare {
    Is,
    There,
    HasWord,
    /// Is it, or begins so with a `-` behind it.
    Dashed,
    Begins,
    Ends,
    Contains,
}

/// What a rule is for that is not an element itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pseudo {
    Before,
    After,
    FirstLine,
    FirstLetter,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Part {
    pub(crate) joint: Joint,
    pub(crate) conditions: Vec<Condition>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Selector {
    pub(crate) parts: Vec<Part>,
    pub(crate) pseudo: Option<Pseudo>,
    /// How much it counts: identifiers, then classes and the like, then names, ten bits each.
    pub(crate) weight: u32,
}

/// The counts that make up a weight; none can carry into the next.
#[derive(Default)]
struct Weight([u32; 3]);

impl Weight {
    fn add(&mut self, condition: &Condition) {
        let [ids, classes, names] = &mut self.0;
        match condition {
            Condition::Id(_) => *ids = ids.saturating_add(1),
            Condition::Tag(_) => *names = names.saturating_add(1),
            // It counts as what is in it.
            Condition::Not(inner) => self.add(inner),
            // As that of them which counts most.
            Condition::AnyOf(list, counts) => {
                let weigh = |all: &Vec<Condition>| {
                    let mut weight = Self::default();
                    for one in all {
                        weight.add(one);
                    }
                    weight.0
                };
                let most = list.iter().map(weigh).max().filter(|_| *counts).unwrap_or_default();
                for (sum, more) in self.0.iter_mut().zip(most) {
                    *sum = sum.saturating_add(more);
                }
            }
            Condition::Class(_)
            | Condition::Only { .. }
            | Condition::Attribute(..)
            | Condition::Nth { .. }
            | Condition::Link
            | Condition::Root
            | Condition::Empty
            | Condition::Language(_)
            | Condition::Never => {
                *classes = classes.saturating_add(1);
            }
        }
    }

    fn whole(&self) -> u32 {
        self.0.iter().fold(0, |sum, count| sum.wrapping_shl(10) | (*count).min(1023))
    }
}

/// The selectors before a `{`, parted by commas. `None` if any of them is wrong or not known: then none counts.
///
/// # Errors
/// [`Error::Limit`] for more than `most`.
pub(crate) fn selectors(
    text: &str,
    spaces: &Spaces,
    most: usize,
) -> Result<Option<Vec<Selector>>, Error> {
    let mut reading = Reading { text, tokens: Ahead::new(text), spaces, depth: 0 };
    let mut all = Vec::new();
    loop {
        let Some(selector) = reading.selector()? else { return Ok(None) };
        if all.len() >= most {
            return Err(Error::Limit("the number of selectors"));
        }
        push(&mut all, selector)?;
        match reading.tokens.next() {
            None => return Ok(Some(all)),
            Some(Token::Mark(',')) => {}
            Some(_) => return Ok(None),
        }
    }
}

/// A language of names.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Space {
    /// What stands before such a name in a chapter's tree.
    Known(&'static str),
    /// None that is told apart there.
    Other,
}

/// The languages of the names that a sheet has words for (`@namespace`).
#[derive(Debug, Default)]
pub(crate) struct Spaces {
    named: Vec<(String, Space)>,
    /// That of names without a word before them, if the sheet says one; else they are of any.
    first: Option<Space>,
}

impl Spaces {
    /// What stands behind `@namespace`.
    pub(crate) fn add(&mut self, text: &str) -> Result<(), Error> {
        let mut tokens = Tokens::new(text).filter(|token| *token != Token::Space);
        let (word, next) = match tokens.next() {
            Some(Token::Ident(word)) => (Some(word), tokens.next()),
            next => (None, next),
        };
        let address = match next {
            Some(Token::Text(address) | Token::Url(address)) => address,
            Some(Token::Function(_)) => match tokens.next() {
                Some(Token::Text(address)) => address,
                _ => return Ok(()),
            },
            _ => return Ok(()),
        };
        let before = match address.as_ref() {
            "http://www.w3.org/1999/xhtml" => Space::Known(""),
            "http://www.idpf.org/2007/ops" => Space::Known("epub:"),
            "http://www.w3.org/XML/1998/namespace" => Space::Known("xml:"),
            _ => Space::Other,
        };
        let Some(word) = word else {
            self.first = Some(before);
            return Ok(());
        };
        push(&mut self.named, (owned(&word)?, before))
    }

    fn find(&self, word: &str) -> Option<Space> {
        self.named.iter().rev().find(|space| space.0 == word).map(|space| space.1)
    }
}

/// Tokens of which the next is seen before it is taken, and where it begins.
struct Ahead<'a> {
    tokens: Tokens<'a>,
    at: usize,
    next: Option<Token<'a>>,
}

impl<'a> Ahead<'a> {
    fn new(text: &'a str) -> Self {
        let mut tokens = Tokens::new(text);
        Self { at: tokens.at(), next: tokens.next(), tokens }
    }

    fn peek(&self) -> Option<&Token<'a>> {
        self.next.as_ref()
    }

    fn next(&mut self) -> Option<Token<'a>> {
        self.at = self.tokens.at();
        std::mem::replace(&mut self.next, self.tokens.next())
    }

    fn next_if(&mut self, is: impl FnOnce(&Token<'a>) -> bool) -> Option<Token<'a>> {
        if self.next.as_ref().is_some_and(is) { self.next() } else { None }
    }

    fn next_if_eq(&mut self, token: &Token<'a>) -> Option<Token<'a>> {
        self.next_if(|next| next == token)
    }
}

struct Reading<'a, 's> {
    text: &'a str,
    tokens: Ahead<'a>,
    spaces: &'s Spaces,
    /// How many `:not(` and the like are open.
    depth: usize,
}

impl Reading<'_, '_> {
    fn skip_space(&mut self) -> bool {
        self.tokens.next_if_eq(&Token::Space).is_some()
    }

    /// Up to a comma or the end.
    fn selector(&mut self) -> Result<Option<Selector>, Error> {
        let (mut parts, mut weight) = (Vec::new(), Weight::default());
        self.skip_space();
        let mut joint = Joint::First;
        loop {
            let Some((conditions, pseudo)) = self.compound()? else { return Ok(None) };
            for condition in &conditions {
                weight.add(condition);
            }
            if pseudo.is_some() {
                // It counts as a name.
                weight.add(&Condition::Tag(String::new()));
            }
            if parts.len() >= MAX_PARTS {
                return Err(Error::Limit("the length of a selector"));
            }
            push(&mut parts, Part { joint, conditions })?;
            let had_space = self.skip_space();
            joint = match self.tokens.peek() {
                None | Some(Token::Mark(',')) => {
                    return Ok(Some(Selector { parts, pseudo, weight: weight.whole() }));
                }
                Some(Token::Mark('>')) => Joint::Child,
                Some(Token::Mark('+')) => Joint::Next,
                Some(Token::Mark('~')) => Joint::Later,
                Some(_) if had_space => Joint::Within,
                Some(_) => return Ok(None),
            };
            if joint != Joint::Within {
                self.tokens.next();
                self.skip_space();
            }
            if pseudo.is_some() {
                return Ok(None);
            }
        }
    }

    /// All that is asked of one element, side by side. `None` if it is wrong, or nothing is asked.
    fn compound(&mut self) -> Result<Option<Compound>, Error> {
        let mut conditions = Vec::new();
        let (mut pseudo, mut is_first, mut names_space) = (None, true, false);
        loop {
            // A name or `*` stands first.
            let is_name =
                matches!(self.tokens.peek(), Some(Token::Ident(_) | Token::Mark('*' | '|')));
            if is_name && !is_first {
                return Ok(None);
            }
            names_space |= is_name;
            match self.condition()? {
                Read::Condition(condition) => push(&mut conditions, condition)?,
                Read::Any => {}
                Read::Pseudo(which) => pseudo = Some(which),
                Read::Nothing if is_first => return Ok(None),
                Read::Nothing => break,
                Read::Wrong => return Ok(None),
            }
            is_first = false;
            if conditions.len() > MAX_CONDITIONS {
                return Err(Error::Limit("the conditions of a selector"));
            }
            if pseudo.is_some() {
                // Nothing may stand behind one.
                break;
            }
        }
        // (A name has looked for itself.)
        if !names_space && !self.is_of_first_space() {
            push(&mut conditions, Condition::Never)?;
        }
        Ok(Some((conditions, pseudo)))
    }

    /// Whether names without a word before them are those of HTML.
    fn is_of_first_space(&self) -> bool {
        matches!(self.spaces.first, None | Some(Space::Known("")))
    }

    /// Behind the `|` of a name.
    fn name_in(&mut self, is_html: bool) -> Result<Read, Error> {
        Ok(match self.tokens.next() {
            Some(Token::Ident(_) | Token::Mark('*')) if !is_html => {
                Read::Condition(Condition::Never)
            }
            Some(Token::Ident(name)) => Read::Condition(Condition::Tag(owned(&name)?)),
            Some(Token::Mark('*')) => Read::Any,
            _ => Read::Wrong,
        })
    }

    fn condition(&mut self) -> Result<Read, Error> {
        let is_mine = |token: &Token<'_>| {
            matches!(
                token,
                Token::Ident(_)
                    | Token::Hash(..)
                    | Token::Open('[')
                    | Token::Mark('*' | '.' | ':' | '|')
            )
        };
        let Some(token) = self.tokens.next_if(is_mine) else { return Ok(Read::Nothing) };
        Ok(match token {
            Token::Ident(name) => {
                if self.tokens.next_if_eq(&Token::Mark('|')).is_none() {
                    return Ok(Read::Condition(if self.is_of_first_space() {
                        Condition::Tag(owned(&name)?)
                    } else {
                        Condition::Never
                    }));
                }
                // `h|p`, with a word for the language.
                let Some(space) = self.spaces.find(&name) else { return Ok(Read::Wrong) };
                self.name_in(space == Space::Known(""))?
            }
            // `#1a` is a colour, and no name.
            Token::Hash(_, false) => Read::Wrong,
            Token::Hash(name, true) => Read::Condition(Condition::Id(owned(&name)?)),
            // `*|p` is of any language, and `|p` of none.
            Token::Mark('*') if self.tokens.next_if_eq(&Token::Mark('|')).is_some() => {
                self.name_in(true)?
            }
            Token::Mark('*') if self.is_of_first_space() => Read::Any,
            Token::Mark('*') => Read::Condition(Condition::Never),
            Token::Mark('|') => self.name_in(false)?,
            Token::Mark('.') => match self.tokens.next() {
                Some(Token::Ident(name)) => Read::Condition(Condition::Class(owned(&name)?)),
                _ => Read::Wrong,
            },
            Token::Open(_) => match self.attribute()? {
                Some(condition) => Read::Condition(condition),
                None => Read::Wrong,
            },
            _ => self.pseudo()?,
        })
    }

    /// Behind `[`.
    fn attribute(&mut self) -> Result<Option<Condition>, Error> {
        self.skip_space();
        let Some(Token::Ident(first)) = self.tokens.next() else { return Ok(None) };
        let mut name = owned(&first)?;
        // An attribute's own name has no `:`. What a tree has under one is of a language that must be said.
        let mut is_there = !name.contains(':');
        if self.tokens.next_if_eq(&Token::Mark('|')).is_some() {
            match self.tokens.next() {
                // `[lang|=fr]`: that was no namespace.
                Some(Token::Mark('=')) => {
                    return self.compared(name, Compare::Dashed).map(|c| or_never(c, is_there));
                }
                Some(Token::Ident(local)) => match self.spaces.find(&name) {
                    None => return Ok(None),
                    // An attribute of HTML has no language of its own.
                    Some(Space::Other | Space::Known("")) => is_there = false,
                    Some(Space::Known(before)) => {
                        name = owned(before)?;
                        name.push_str(&local);
                        is_there = true;
                    }
                },
                _ => return Ok(None),
            }
        }
        self.whole_attribute(name).map(|condition| or_never(condition, is_there))
    }

    /// Behind an attribute's name.
    fn whole_attribute(&mut self, name: String) -> Result<Option<Condition>, Error> {
        self.skip_space();
        let compare = match self.tokens.next() {
            Some(Token::Close(']')) => {
                return Ok(Some(Condition::Attribute(name, Compare::There, String::new(), false)));
            }
            Some(Token::Mark('=')) => return self.compared(name, Compare::Is),
            Some(Token::Mark('~')) => Compare::HasWord,
            Some(Token::Mark('|')) => Compare::Dashed,
            Some(Token::Mark('^')) => Compare::Begins,
            Some(Token::Mark('$')) => Compare::Ends,
            Some(Token::Mark('*')) => Compare::Contains,
            _ => return Ok(None),
        };
        match self.tokens.next() {
            Some(Token::Mark('=')) => self.compared(name, compare),
            _ => Ok(None),
        }
    }

    /// Behind the `=` of an attribute.
    fn compared(&mut self, name: String, how: Compare) -> Result<Option<Condition>, Error> {
        self.skip_space();
        let Some(Token::Ident(value) | Token::Text(value)) = self.tokens.next() else {
            return Ok(None);
        };
        self.skip_space();
        // `[type=a i]`: capitals are as small letters (Selectors 4 §6.3).
        let case = self.tokens.next_if(|token| matches!(token, Token::Ident(_)));
        let is_any_case = match &case {
            None => false,
            Some(Token::Ident(word)) if word.eq_ignore_ascii_case("i") => true,
            Some(Token::Ident(word)) if word.eq_ignore_ascii_case("s") => false,
            Some(_) => return Ok(None),
        };
        self.skip_space();
        if self.tokens.next() != Some(Token::Close(']')) {
            return Ok(None);
        }
        let mut value = owned(&value)?;
        if is_any_case {
            value.make_ascii_lowercase();
        }
        Ok(Some(Condition::Attribute(name, how, value, is_any_case)))
    }

    /// Behind `:`.
    fn pseudo(&mut self) -> Result<Read, Error> {
        let is_double = self.tokens.next_if_eq(&Token::Mark(':')).is_some();
        let nth = |step, from, of_name, from_end| Condition::Nth { step, from, of_name, from_end };
        let name = match self.tokens.next() {
            Some(Token::Ident(name)) => name,
            Some(Token::Function(name)) if !is_double => return self.function(&name),
            _ => return Ok(Read::Wrong),
        };
        let name = name.to_ascii_lowercase();
        Ok(match name.as_str() {
            "before" => Read::Pseudo(Pseudo::Before),
            "after" => Read::Pseudo(Pseudo::After),
            "first-line" => Read::Pseudo(Pseudo::FirstLine),
            "first-letter" => Read::Pseudo(Pseudo::FirstLetter),
            _ if is_double => Read::Wrong,
            "first-child" => Read::Condition(nth(0, 1, false, false)),
            "last-child" => Read::Condition(nth(0, 1, false, true)),
            "first-of-type" => Read::Condition(nth(0, 1, true, false)),
            "last-of-type" => Read::Condition(nth(0, 1, true, true)),
            "only-child" => Read::Condition(Condition::Only { of_name: false }),
            "only-of-type" => Read::Condition(Condition::Only { of_name: true }),
            "link" | "any-link" => Read::Condition(Condition::Link),
            "root" => Read::Condition(Condition::Root),
            "empty" => Read::Condition(Condition::Empty),
            // Nothing is visited, and there is no mouse over it that would change how it looks.
            "visited" | "hover" | "active" | "focus" | "target" | "checked" | "disabled"
            | "enabled" | "focus-within" | "focus-visible" => Read::Condition(Condition::Never),
            _ => Read::Wrong,
        })
    }

    /// `:name(`
    fn function(&mut self, name: &str) -> Result<Read, Error> {
        self.skip_space();
        let name = name.to_ascii_lowercase();
        let condition = match name.as_str() {
            "nth-child" => self.nth(false, false),
            "nth-last-child" => self.nth(false, true),
            "nth-of-type" => self.nth(true, false),
            "nth-last-of-type" => self.nth(true, true),
            "lang" => match self.tokens.next() {
                Some(Token::Ident(name) | Token::Text(name)) => {
                    let mut name = owned(&name)?;
                    name.make_ascii_lowercase();
                    Some(Condition::Language(name))
                }
                _ => None,
            },
            "not" => {
                let list = self.list()?.map(|list| Condition::AnyOf(list, true));
                list.map(|list| Condition::Not(Box::new(list)))
            }
            "is" | "where" => self.list()?.map(|list| Condition::AnyOf(list, name == "is")),
            _ => None,
        };
        self.skip_space();
        let is_ended = matches!(self.tokens.next(), Some(Token::Close(')')) | None);
        Ok(condition.filter(|_| is_ended).map_or(Read::Wrong, Read::Condition))
    }

    /// What one of `:not()` and the like asks for, each of one element alone (Selectors 4 §4).
    fn list(&mut self) -> Result<Option<Vec<Vec<Condition>>>, Error> {
        /// The most of these in each other.
        const MAX_LISTS: usize = 8;
        if self.depth >= MAX_LISTS {
            return Err(Error::Limit("the depth of a selector"));
        }
        self.depth = self.depth.saturating_add(1);
        let (mut list, mut count) = (Vec::new(), 0_usize);
        let read = loop {
            self.skip_space();
            let Some((conditions, None)) = self.compound()? else { break None };
            count = count.saturating_add(conditions.len());
            if count > MAX_CONDITIONS {
                return Err(Error::Limit("the conditions of a selector"));
            }
            push(&mut list, conditions)?;
            self.skip_space();
            if self.tokens.next_if_eq(&Token::Mark(',')).is_none() {
                break Some(list);
            }
        };
        self.depth = self.depth.saturating_sub(1);
        Ok(read)
    }

    /// `2n+1`, `odd`, `-n + 3`: up to the bracket (CSS Syntax 3 §6).
    fn nth(&mut self, of_name: bool, from_end: bool) -> Option<Condition> {
        let from = self.tokens.at;
        // (Nothing in it has brackets.)
        while self.tokens.peek().is_some_and(|token| *token != Token::Close(')')) {
            if matches!(self.tokens.next(), Some(Token::Open(_) | Token::Function(_))) {
                return None;
            }
        }
        // As it is written, for `2.0` is no whole number and `2 n` no step; a comment parts what is beside it.
        let (mut text, mut rest) = (String::new(), self.text.get(from..self.tokens.at)?);
        while let Some((before, behind)) = rest.split_once("/*") {
            text.push_str(before);
            text.push(' ');
            rest = behind.split_once("*/").map_or("", |(_, rest)| rest);
        }
        text.push_str(rest);
        let (step, from) = steps(&text.to_ascii_lowercase())?;
        Some(Condition::Nth { step, from, of_name, from_end })
    }
}

/// A condition for something that is never there never holds.
fn or_never(condition: Option<Condition>, is_there: bool) -> Option<Condition> {
    condition.map(|condition| if is_there { condition } else { Condition::Never })
}

/// `2n+1`, `odd`, `-n + 3` in small letters, as a step and where that begins.
fn steps(text: &str) -> Option<(i32, i32)> {
    /// More elements than a chapter can have.
    const MOST: i32 = 1 << 24;
    let space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C');
    let whole = |sign: &str, digits: &str| -> Option<i32> {
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        // (One that is too long to be read is too large as well.)
        let number = digits.parse::<i32>().unwrap_or(MOST).min(MOST);
        Some(if sign == "-" { number.saturating_neg() } else { number })
    };
    let signed = |text: &str| -> (&'static str, usize) {
        match text.as_bytes().first() {
            Some(b'+') => ("+", 1),
            Some(b'-') => ("-", 1),
            _ => ("", 0),
        }
    };
    let text = text.trim_matches(space);
    match text {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    let (sign, len) = signed(text);
    let text = text.get(len..)?;
    let Some((step, rest)) = text.split_once('n') else { return Some((0, whole(sign, text)?)) };
    let step = whole(sign, if step.is_empty() { "1" } else { step })?;
    let rest = rest.trim_start_matches(space);
    if rest.is_empty() {
        return Some((step, 0));
    }
    let (sign, len) = signed(rest);
    let digits = rest.get(len..).filter(|_| len > 0)?.trim_start_matches(space);
    Some((step, whole(sign, digits)?))
}

/// What is asked of one element, and what of it is meant.
type Compound = (Vec<Condition>, Option<Pseudo>);

/// What stands next in a part.
enum Read {
    Condition(Condition),
    Pseudo(Pseudo),
    /// `*`
    Any,
    Nothing,
    Wrong,
}
