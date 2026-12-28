//! Selectors, as far as books use them (Selectors 3), each as its parts from left to right.

use crate::token::{Token, Tokens};
use crate::{Error, owned, push};
use std::fmt::Write;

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
    Attribute(String, Compare, String),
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
    /// Of something that never is, as a mouse that is over it.
    Never,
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
            Condition::Class(_)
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
pub(crate) fn selectors(text: &str, spaces: &Spaces) -> Result<Option<Vec<Selector>>, Error> {
    let mut reading = Reading { tokens: Tokens::new(text).peekable(), spaces };
    let mut all = Vec::new();
    loop {
        let Some(selector) = reading.selector()? else { return Ok(None) };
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
pub(crate) struct Spaces(Vec<(String, Space)>);

impl Spaces {
    /// What stands behind `@namespace`. One without a word of its own is that of all elements, and says nothing new.
    pub(crate) fn add(&mut self, text: &str) -> Result<(), Error> {
        let mut tokens = Tokens::new(text).filter(|token| *token != Token::Space);
        let Some(Token::Ident(word)) = tokens.next() else { return Ok(()) };
        let address = match tokens.next() {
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
        push(&mut self.0, (owned(&word)?, before))
    }

    fn find(&self, word: &str) -> Option<Space> {
        self.0.iter().rev().find(|space| space.0 == word).map(|space| space.1)
    }
}

struct Reading<'a, 's> {
    tokens: std::iter::Peekable<Tokens<'a>>,
    spaces: &'s Spaces,
}

impl Reading<'_, '_> {
    fn skip_space(&mut self) -> bool {
        self.tokens.next_if_eq(&Token::Space).is_some()
    }

    /// Up to a comma or the end.
    fn selector(&mut self) -> Result<Option<Selector>, Error> {
        let (mut parts, mut weight, mut pseudo) = (Vec::new(), Weight::default(), None);
        self.skip_space();
        let mut joint = Joint::First;
        loop {
            let mut conditions = Vec::new();
            let mut is_any = false;
            loop {
                if pseudo.is_some() {
                    // Nothing may stand behind one.
                    break;
                }
                match self.condition()? {
                    Read::Condition(condition) => {
                        weight.add(&condition);
                        push(&mut conditions, condition)?;
                    }
                    Read::Any => is_any = true,
                    Read::Pseudo(which) => {
                        pseudo = Some(which);
                        // It counts as a name.
                        weight.add(&Condition::Tag(String::new()));
                    }
                    Read::Nothing => break,
                    Read::Wrong => return Ok(None),
                }
                // A name stands first.
                let is_first = matches!(conditions.as_slice(), [] | [_]);
                if !is_first && matches!(conditions.last(), Some(Condition::Tag(_))) {
                    return Ok(None);
                }
            }
            let is_empty = conditions.is_empty() && !is_any && pseudo.is_none();
            if is_empty || conditions.len() > MAX_CONDITIONS || parts.len() >= MAX_PARTS {
                return Ok(None);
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

    fn condition(&mut self) -> Result<Read, Error> {
        let is_mine = |token: &Token<'_>| {
            matches!(
                token,
                Token::Ident(_) | Token::Hash(_) | Token::Open('[') | Token::Mark('*' | '.' | ':')
            )
        };
        let Some(token) = self.tokens.next_if(is_mine) else { return Ok(Read::Nothing) };
        Ok(match token {
            Token::Ident(name) => {
                if self.tokens.next_if_eq(&Token::Mark('|')).is_none() {
                    return Ok(Read::Condition(Condition::Tag(owned(&name)?)));
                }
                // `h|p`, with a word for the language.
                let Some(space) = self.spaces.find(&name) else { return Ok(Read::Wrong) };
                let is_html = space == Space::Known("");
                match self.tokens.next() {
                    _ if !is_html => Read::Condition(Condition::Never),
                    Some(Token::Ident(name)) => Read::Condition(Condition::Tag(owned(&name)?)),
                    Some(Token::Mark('*')) => Read::Any,
                    _ => Read::Wrong,
                }
            }
            Token::Hash(name) => Read::Condition(Condition::Id(owned(&name)?)),
            Token::Mark('*') => Read::Any,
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
                return Ok(Some(Condition::Attribute(name, Compare::There, String::new())));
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
        if self.tokens.next() != Some(Token::Close(']')) {
            return Ok(None);
        }
        Ok(Some(Condition::Attribute(name, how, owned(&value)?)))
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
                    Some(Condition::Language(owned(&name)?))
                }
                _ => None,
            },
            "not" => match self.condition()? {
                // (One of its kind within it is none of Selectors 3.)
                Read::Condition(condition) if !matches!(condition, Condition::Not(_)) => {
                    Some(Condition::Not(Box::new(condition)))
                }
                Read::Any => Some(Condition::Never),
                Read::Condition(_) | Read::Pseudo(_) | Read::Nothing | Read::Wrong => None,
            },
            _ => None,
        };
        self.skip_space();
        let is_ended = matches!(self.tokens.next(), Some(Token::Close(')')) | None);
        Ok(condition.filter(|_| is_ended).map_or(Read::Wrong, Read::Condition))
    }

    /// `2n+1`, `odd`, `-n + 3`: up to the bracket (CSS Syntax 3 §6).
    fn nth(&mut self, of_name: bool, from_end: bool) -> Option<Condition> {
        let mut text = String::new();
        while let Some(token) = self.tokens.next_if(|token| *token != Token::Close(')')) {
            match token {
                Token::Number(value, unit) => {
                    // As it was written, but for a sign that says nothing.
                    write!(text, "{value:+}{unit}").ok()?;
                }
                Token::Ident(name) => text.push_str(&name),
                Token::Mark(c @ ('+' | '-')) => text.push(c),
                Token::Space => {}
                _ => return None,
            }
            if text.len() > 64 {
                return None;
            }
        }
        let text = text.to_ascii_lowercase();
        let (step, from) = match text.as_str() {
            "odd" => (2, 1),
            "even" => (2, 0),
            text => match text.split_once('n') {
                None => (0, whole(text)?),
                Some((step, from)) => (
                    match step {
                        "" | "+" => 1,
                        "-" => -1,
                        step => whole(step)?,
                    },
                    if from.is_empty() {
                        0
                    } else {
                        whole(&from.replace("-+", "-").replace("++", "+"))?
                    },
                ),
            },
        };
        Some(Condition::Nth { step, from, of_name, from_end })
    }
}

/// A condition for something that is never there never holds.
fn or_never(condition: Option<Condition>, is_there: bool) -> Option<Condition> {
    condition.map(|condition| if is_there { condition } else { Condition::Never })
}

/// A whole number with a sign, not larger than anything that is counted here.
fn whole(text: &str) -> Option<i32> {
    /// More elements than a chapter can have.
    const MOST: i32 = 1 << 24;
    text.parse::<i32>().ok().map(|number| number.clamp(-MOST, MOST))
}

/// What stands next in a part.
enum Read {
    Condition(Condition),
    Pseudo(Pseudo),
    /// `*`
    Any,
    Nothing,
    Wrong,
}
