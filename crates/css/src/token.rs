//! The tokens of a style sheet (CSS Syntax 3 §4).

use std::borrow::Cow;

/// A token. Names and texts have their escapes undone.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Token<'a> {
    Ident(Cow<'a, str>),
    /// A name with `(` right behind it.
    Function(Cow<'a, str>),
    /// `@` and a name.
    At(Cow<'a, str>),
    /// `#` and letters as names have them; and whether they are a name, which does not begin with a digit.
    Hash(Cow<'a, str>, bool),
    Text(Cow<'a, str>),
    /// `url(…)` without quotes.
    Url(Cow<'a, str>),
    /// A number and what stands right behind it: a unit, `%`, or nothing.
    Number(f64, Cow<'a, str>),
    /// White space. (A comment is nothing at all: `a/**/b` is two names side by side.)
    Space,
    /// `(`, `[` or `{`; and `)`, `]` or `}`.
    Open(char),
    Close(char),
    /// Any other character: `:`, `;`, `,`, `>`, and what means nothing.
    Mark(char),
    /// A text or an address that was not ended as it must be.
    Bad,
}

/// The tokens of a text, with the place where each begins.
#[derive(Debug, Clone)]
pub(crate) struct Tokens<'a> {
    text: &'a str,
    at: usize,
}

/// No number is larger: a page is not, and nothing that is worked out from it runs over.
const MOST_NUMBER: f64 = 1e12;

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C')
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || !c.is_ascii()
}

fn is_name(c: char) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == '-'
}

impl<'a> Tokens<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        let mut tokens = Self { text, at: 0 };
        tokens.comments();
        tokens
    }

    /// Goes behind the comments that stand here, so that a token begins where the next is looked for.
    fn comments(&mut self) {
        while let Some(comment) = self.rest().strip_prefix("/*") {
            let len = comment.find("*/").map_or(comment.len(), |end| end.saturating_add(2));
            self.at = self.at.saturating_add(len).saturating_add(2);
        }
    }

    /// Where the next token begins.
    pub(crate) fn at(&self) -> usize {
        self.at
    }

    /// Goes on at another place.
    pub(crate) fn go_to(&mut self, at: usize) {
        self.at = at;
    }

    /// Each token with the place where it begins.
    pub(crate) fn placed(mut self) -> impl Iterator<Item = (usize, Token<'a>)> {
        std::iter::from_fn(move || {
            let at = self.at;
            self.next().map(|token| (at, token))
        })
    }

    fn rest(&self) -> &'a str {
        self.text.get(self.at..).unwrap_or_default()
    }

    /// The character `ahead` of the next one.
    fn peek(&self, ahead: usize) -> Option<char> {
        self.rest().chars().nth(ahead)
    }

    fn skip(&mut self, c: char) {
        self.at = self.at.saturating_add(c.len_utf8());
    }

    /// The longest stretch from here on of characters that `is` holds for.
    fn stretch(&mut self, is: impl Fn(char) -> bool) -> &'a str {
        let rest = self.rest();
        let len = rest.find(|c| !is(c)).unwrap_or(rest.len());
        self.at = self.at.saturating_add(len);
        rest.get(..len).unwrap_or_default()
    }

    /// Whether what stands `ahead` is an escape: a `\` and no line end.
    fn is_escape(&self, ahead: usize) -> bool {
        self.peek(ahead) == Some('\\')
            && !matches!(self.peek(ahead.saturating_add(1)), Some('\n' | '\r' | '\x0C'))
    }

    /// Whether a name begins `ahead` (§4.3.9).
    fn begins_name(&self, ahead: usize) -> bool {
        match self.peek(ahead) {
            Some('-') => {
                let next = ahead.saturating_add(1);
                self.peek(next).is_some_and(|c| c == '-' || is_name_start(c))
                    || self.is_escape(next)
            }
            Some(c) => is_name_start(c) || self.is_escape(ahead),
            None => false,
        }
    }

    /// Whether a number begins here (§4.3.10).
    fn begins_number(&self) -> bool {
        let digit = |ahead: usize| self.peek(ahead).is_some_and(|c| c.is_ascii_digit());
        match self.peek(0) {
            Some('+' | '-') => digit(1) || (self.peek(1) == Some('.') && digit(2)),
            Some('.') => digit(1),
            Some(c) => c.is_ascii_digit(),
            None => false,
        }
    }

    /// The character that an escape stands for, behind its `\` (§4.3.7).
    fn escaped(&mut self) -> char {
        let digits = {
            let rest = self.rest();
            let count = rest.chars().take(6).take_while(char::is_ascii_hexdigit).count();
            rest.get(..count).unwrap_or_default()
        };
        if digits.is_empty() {
            let Some(c) = self.peek(0) else { return char::REPLACEMENT_CHARACTER };
            self.skip(c);
            return c;
        }
        self.at = self.at.saturating_add(digits.len());
        // One white space ends it, and belongs to it.
        if self.rest().starts_with("\r\n") {
            self.at = self.at.saturating_add(2);
        } else if let Some(c) = self.peek(0).filter(|c| is_space(*c)) {
            self.skip(c);
        }
        let code = u32::from_str_radix(digits, 16).unwrap_or(0);
        char::from_u32(code).filter(|c| *c != '\0').unwrap_or(char::REPLACEMENT_CHARACTER)
    }

    fn name(&mut self) -> Cow<'a, str> {
        let mut name = Cow::Borrowed(self.stretch(is_name));
        while self.is_escape(0) {
            self.skip('\\');
            let c = self.escaped();
            name.to_mut().push(c);
            let more = self.stretch(is_name);
            name.to_mut().push_str(more);
        }
        name
    }

    /// A text behind its first quote (§4.3.5).
    fn text(&mut self, quote: char) -> Token<'a> {
        let part = |c: char| c != quote && !matches!(c, '\\' | '\n' | '\r' | '\x0C');
        let mut text = Cow::Borrowed(self.stretch(part));
        loop {
            match self.peek(0) {
                // (At the end of the sheet it counts as ended.)
                None => return Token::Text(text),
                Some(c) if c == quote => {
                    self.skip(c);
                    return Token::Text(text);
                }
                Some('\\') => {
                    self.skip('\\');
                    match self.peek(0) {
                        // A line end that is escaped is not there.
                        Some('\r') if self.peek(1) == Some('\n') => {
                            self.at = self.at.saturating_add(2);
                        }
                        Some(c @ ('\n' | '\r' | '\x0C')) => self.skip(c),
                        None => {}
                        Some(_) => {
                            let c = self.escaped();
                            text.to_mut().push(c);
                        }
                    }
                }
                Some(_) => return Token::Bad,
            }
            let more = self.stretch(part);
            text.to_mut().push_str(more);
        }
    }

    /// An address without quotes, behind `url(` (§4.3.6).
    fn url(&mut self) -> Token<'a> {
        self.stretch(is_space);
        let part = |c: char| {
            !matches!(c, ')' | '"' | '\'' | '(' | '\\') && !is_space(c) && !c.is_control()
        };
        let mut url = Cow::Borrowed(self.stretch(part));
        while self.is_escape(0) {
            self.skip('\\');
            let c = self.escaped();
            url.to_mut().push(c);
            let more = self.stretch(part);
            url.to_mut().push_str(more);
        }
        self.stretch(is_space);
        match self.peek(0) {
            None => return Token::Url(url),
            Some(')') => {
                self.skip(')');
                return Token::Url(url);
            }
            Some(_) => {}
        }
        // What is left of a wrong one goes too.
        loop {
            self.stretch(|c| !matches!(c, ')' | '\\'));
            let escapes = self.is_escape(0);
            let Some(c) = self.peek(0) else { return Token::Bad };
            self.skip(c);
            if c == ')' {
                return Token::Bad;
            }
            if escapes {
                self.escaped();
            }
        }
    }

    fn number(&mut self) -> Token<'a> {
        let from = self.at;
        if let Some(sign @ ('+' | '-')) = self.peek(0) {
            self.skip(sign);
        }
        self.stretch(|c| c.is_ascii_digit());
        let digit =
            |tokens: &Self, ahead: usize| tokens.peek(ahead).is_some_and(|c| c.is_ascii_digit());
        if self.peek(0) == Some('.') && digit(self, 1) {
            self.skip('.');
            self.stretch(|c| c.is_ascii_digit());
        }
        if matches!(self.peek(0), Some('e' | 'E')) {
            let sign = matches!(self.peek(1), Some('+' | '-'));
            if digit(self, if sign { 2 } else { 1 }) {
                self.at = self.at.saturating_add(if sign { 2 } else { 1 });
                self.stretch(|c| c.is_ascii_digit());
            }
        }
        let text = self.text.get(from..self.at).unwrap_or_default();
        let value = text.parse::<f64>().unwrap_or(0.0).clamp(-MOST_NUMBER, MOST_NUMBER);
        if self.begins_name(0) {
            return Token::Number(value, self.name());
        }
        if self.peek(0) == Some('%') {
            self.skip('%');
            return Token::Number(value, Cow::Borrowed("%"));
        }
        Token::Number(value, Cow::Borrowed(""))
    }

    fn named(&mut self) -> Token<'a> {
        let name = self.name();
        if self.peek(0) != Some('(') {
            return Token::Ident(name);
        }
        self.skip('(');
        // With a quote behind it an address is a function like others.
        let begins = self.rest().trim_start_matches(is_space).chars().next();
        if name.eq_ignore_ascii_case("url") && !matches!(begins, Some('"' | '\'')) {
            return self.url();
        }
        Token::Function(name)
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        let token = self.token();
        self.comments();
        token
    }
}

impl<'a> Tokens<'a> {
    fn token(&mut self) -> Option<Token<'a>> {
        let c = self.peek(0)?;
        if is_space(c) {
            // (With comments in it, it is one all the same.)
            while self.peek(0).is_some_and(is_space) {
                self.stretch(is_space);
                self.comments();
            }
            return Some(Token::Space);
        }
        if self.begins_number() {
            return Some(self.number());
        }
        if self.begins_name(0) {
            return Some(self.named());
        }
        let begins = self.begins_name(1);
        self.skip(c);
        Some(match c {
            '"' | '\'' => self.text(c),
            '#' if self.peek(0).is_some_and(is_name) || self.is_escape(0) => {
                let is_name = self.begins_name(0);
                Token::Hash(self.name(), is_name)
            }
            '@' if begins => Token::At(self.name()),
            '(' | '[' | '{' => Token::Open(c),
            ')' | ']' | '}' => Token::Close(c),
            c => Token::Mark(c),
        })
    }
}
