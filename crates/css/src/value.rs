//! What a declaration may say: lengths, colours and words, as they are written and as they come out.

use crate::names::COLOURS;
use crate::token::{Token, Tokens};
use crate::{Error, push};
use std::rc::Rc;

/// A length in 1/64 of a CSS pixel: the whole numbers that all is laid out with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Px(i32);

impl Px {
    /// Parts of a pixel: finer than a page can show at four times its size, and as Chrome counts.
    pub const PARTS: i32 = 64;
    /// No single length is longer: a million pixels, or 260 metres.
    pub const MOST: Self = Self(1_000_000 * Self::PARTS);

    /// So many pixels, to the nearest part, and none longer than [`Px::MOST`].
    #[must_use]
    pub fn new(pixels: f64) -> Self {
        let most = f64::from(Self::MOST.0);
        let parts = (pixels * f64::from(Self::PARTS)).round().clamp(-most, most);
        Self(whole(parts))
    }

    /// The same, to the next part towards nothing: as browsers turn percent into lengths, so that what is to fit side by side does.
    #[must_use]
    pub fn cut(pixels: f64) -> Self {
        /// What a product that should be whole may be less than that.
        const SLACK: f64 = 1e-6;
        let parts = pixels * f64::from(Self::PARTS);
        let parts = (parts + SLACK.copysign(parts)).trunc();
        Self::new(parts / f64::from(Self::PARTS))
    }

    /// So many whole pixels.
    #[must_use]
    pub const fn from_whole(pixels: u16) -> Self {
        #[expect(
            clippy::as_conversions,
            reason = "`i32::from` is not for constants yet, and none is lost"
        )]
        Self((pixels as i32).saturating_mul(Self::PARTS))
    }

    #[must_use]
    pub fn from_parts(parts: i32) -> Self {
        Self(parts).clamp(Self(-Self::MOST.0), Self::MOST)
    }

    #[must_use]
    pub const fn parts(self) -> i32 {
        self.0
    }

    #[must_use]
    pub fn pixels(self) -> f64 {
        f64::from(self.0) / f64::from(Self::PARTS)
    }
}

/// The size of letters, or what is between them, in 1/65536 of a CSS pixel: what is a little wrong with it is wrong with every
/// letter of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Em(i64);

impl Em {
    /// Parts of a pixel.
    pub const PARTS: i64 = 65_536;

    /// So many pixels, to the nearest part, and none longer than [`Px::MOST`].
    #[must_use]
    pub fn new(pixels: f64) -> Self {
        /// The same number as [`Em::PARTS`].
        const PARTS: f64 = 65_536.0;
        let most = Px::MOST.pixels();
        let pixels = pixels.clamp(-most, most);
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "held to what an `i64` has room for; what is no number is nothing"
        )]
        Self((pixels * PARTS).round() as i64)
    }

    #[must_use]
    pub const fn parts(self) -> i64 {
        self.0
    }

    #[must_use]
    pub fn pixels(self) -> f64 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "no size has more than 37 bits, and an `f64` has room for 53"
        )]
        let pixels = self.0 as f64 / 65_536.0;
        pixels
    }
}

impl From<Px> for Em {
    fn from(px: Px) -> Self {
        Self::new(px.pixels())
    }
}

/// A length, a part of something else, or as it comes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Size {
    Auto,
    Fixed(Px),
    /// In percent of what the property says.
    Percent(f64),
}

impl Size {
    pub const NONE: Self = Self::Fixed(Px(0));

    /// The length, if what the percent are of is known.
    #[must_use]
    pub fn of(self, whole: Option<Px>) -> Option<Px> {
        match self {
            Self::Auto => None,
            Self::Fixed(px) => Some(px),
            Self::Percent(percent) => Some(Px::cut(whole?.pixels() * percent / 100.0)),
        }
    }
}

/// What a length is measured by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Px,
    Em,
    /// The height of a small x, and the width of a zero.
    Ex,
    Ch,
    Rem,
    /// A hundredth of the page's width, and of its height.
    Vw,
    Vh,
}

/// A length as it is written.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Length {
    pub number: f64,
    pub unit: Unit,
}

/// A size as it is written.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Written {
    Auto,
    Length(Length),
    Percent(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colour {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
    /// 255 covers all.
    pub alpha: u8,
}

impl Colour {
    /// What text has that nothing is said of, and nothing at all.
    pub const BLACK: Self = Self { red: 0, green: 0, blue: 0, alpha: 255 };
    pub const CLEAR: Self = Self { red: 0, green: 0, blue: 0, alpha: 0 };

    fn from_u32(colour: u32, alpha: u8) -> Self {
        let [_, red, green, blue] = colour.to_be_bytes();
        Self { red, green, blue, alpha }
    }
}

/// A colour, or that of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    Text,
    Is(Colour),
}

/// The address of a file as it is written, and in which sheet: it counts from there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub sheet: u32,
    pub text: Rc<str>,
}

/// The colour that a text names, if it is one and nothing else.
#[must_use]
pub fn colour(text: &str) -> Option<Colour> {
    let words = words(text).ok()?;
    let mut words = Words::new(&words, 0);
    words.colour().filter(|_| words.is_done())
}

/// The words of a value, one after the other.
pub(crate) struct Words<'v> {
    rest: &'v [Token<'v>],
    /// The sheet that they stand in.
    pub(crate) sheet: u32,
}

/// The words of a value.
///
/// # Errors
/// [`Error::Limit`] if they are more than any value has: what it says is not passed over in silence.
pub(crate) fn words(text: &str) -> Result<Vec<Token<'_>>, Error> {
    /// The ranges of a font for the East are some hundred, of two words or three each with their commas.
    const MOST: usize = 4096;
    let mut words = Vec::new();
    for token in Tokens::new(text).filter(|token| *token != Token::Space) {
        if words.len() >= MOST {
            return Err(Error::Limit("the length of a value in a style sheet"));
        }
        push(&mut words, token)?;
    }
    Ok(words)
}

impl<'v> Words<'v> {
    pub(crate) fn new(words: &'v [Token<'v>], sheet: u32) -> Self {
        Self { rest: words, sheet }
    }

    pub(crate) fn next(&mut self) -> Option<&'v Token<'v>> {
        let (first, rest) = self.rest.split_first()?;
        self.rest = rest;
        Some(first)
    }

    pub(crate) fn is_done(&self) -> bool {
        self.rest.is_empty()
    }

    pub(crate) fn skip(&mut self, mark: char) -> bool {
        let is_there = self.rest.first() == Some(&Token::Mark(mark));
        if is_there {
            self.next();
        }
        is_there
    }

    /// What `read` makes of the next words; if nothing, they are still there.
    pub(crate) fn take<T>(&mut self, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let before = self.rest;
        let found = read(self);
        if found.is_none() {
            self.rest = before;
        }
        found
    }

    /// The next word, if it is one of a list: in small letters.
    pub(crate) fn one_of<T: Clone>(&mut self, list: &[(&str, T)]) -> Option<T> {
        self.take(|words| {
            let Token::Ident(word) = words.next()? else { return None };
            list.iter()
                .find(|(name, _)| word.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
        })
    }

    pub(crate) fn number(&mut self) -> Option<f64> {
        self.take(|words| match words.next()? {
            Token::Number(number, unit) if unit.is_empty() => Some(*number),
            _ => None,
        })
    }

    /// A number behind the comma that parts it from the one before.
    pub(crate) fn numbers<const N: usize>(&mut self) -> Option<[f64; N]> {
        let mut all = [0.0; N];
        for (at, number) in all.iter_mut().enumerate() {
            if at > 0 {
                self.skip(',');
            }
            *number = self.number()?;
        }
        Some(all)
    }

    pub(crate) fn close(&mut self) -> Option<()> {
        // (The end of the sheet closes it too.)
        matches!(self.next(), None | Some(Token::Close(')'))).then_some(())
    }

    pub(crate) fn length(&mut self) -> Option<Length> {
        self.take(|words| {
            let Token::Number(number, unit) = words.next()? else { return None };
            let px = |number: f64| Some(Length { number, unit: Unit::Px });
            let by = |unit: Unit| Some(Length { number: *number, unit });
            // An inch has 96 pixels, 72 points, 6 picas and 2.54 centimetres.
            match unit.to_ascii_lowercase().as_str() {
                "px" => px(*number),
                "pt" => px(number * 96.0 / 72.0),
                "pc" => px(number * 96.0 / 6.0),
                "in" => px(number * 96.0),
                "cm" => px(number * 96.0 / 2.54),
                "mm" => px(number * 96.0 / 25.4),
                "q" => px(number * 96.0 / 101.6),
                "em" => by(Unit::Em),
                "ex" => by(Unit::Ex),
                "ch" => by(Unit::Ch),
                "rem" => by(Unit::Rem),
                "vw" => by(Unit::Vw),
                "vh" => by(Unit::Vh),
                "" if *number == 0.0 => px(0.0),
                _ => None,
            }
        })
    }

    /// A length or percent.
    pub(crate) fn size(&mut self) -> Option<Written> {
        let percent = self.take(|words| match words.next()? {
            Token::Number(number, unit) if unit == "%" => Some(Written::Percent(*number)),
            _ => None,
        });
        percent.or_else(|| self.length().map(Written::Length))
    }

    /// One that is not less than nothing.
    pub(crate) fn whole_size(&mut self) -> Option<Written> {
        self.take(|words| {
            words.size().filter(|size| match size {
                Written::Auto => true,
                Written::Length(Length { number, .. }) | Written::Percent(number) => *number >= 0.0,
            })
        })
    }

    pub(crate) fn address(&mut self) -> Option<Address> {
        self.take(|words| {
            let text = match words.next()? {
                Token::Url(text) => text,
                Token::Function(name) if name.eq_ignore_ascii_case("url") => {
                    let Token::Text(text) = words.next()? else { return None };
                    words.close()?;
                    text
                }
                _ => return None,
            };
            Some(Address { sheet: words.sheet, text: Rc::from(&**text) })
        })
    }

    pub(crate) fn paint(&mut self) -> Option<Paint> {
        self.one_of(&[("currentcolor", Paint::Text)]).or_else(|| self.colour().map(Paint::Is))
    }

    pub(crate) fn colour(&mut self) -> Option<Colour> {
        self.take(|words| match words.next()? {
            Token::Ident(name) => {
                let name = name.to_ascii_lowercase();
                if name == "transparent" {
                    return Some(Colour::CLEAR);
                }
                let at = COLOURS.binary_search_by(|colour| colour.0.cmp(&name)).ok()?;
                COLOURS.get(at).map(|colour| Colour::from_u32(colour.1, 255))
            }
            Token::Hash(digits, _) => of_digits(digits),
            Token::Function(name) => {
                let colour = match name.to_ascii_lowercase().as_str() {
                    "rgb" | "rgba" => words.rgb()?,
                    "hsl" | "hsla" => words.hsl()?,
                    _ => return None,
                };
                Some(colour)
            }
            _ => None,
        })
    }

    /// A number, or percent of `whole`.
    fn part(&mut self, whole: f64) -> Option<f64> {
        match self.next()? {
            Token::Number(number, unit) if unit.is_empty() => Some(*number),
            Token::Number(number, unit) if unit == "%" => Some(number / 100.0 * whole),
            _ => None,
        }
    }

    /// How much a colour covers, at its end, and the end itself.
    fn alpha(&mut self) -> Option<u8> {
        let alpha = if self.skip(',') || self.skip('/') { self.part(1.0)? } else { 1.0 };
        self.close()?;
        Some(byte(alpha * 255.0))
    }

    fn rgb(&mut self) -> Option<Colour> {
        let red = byte(self.part(255.0)?);
        self.skip(',');
        let green = byte(self.part(255.0)?);
        self.skip(',');
        let blue = byte(self.part(255.0)?);
        Some(Colour { red, green, blue, alpha: self.alpha()? })
    }

    /// By the hue in degrees, how much of it, and how light (CSS Color 3 §4.2.4).
    fn hsl(&mut self) -> Option<Colour> {
        let hue = match self.next()? {
            Token::Number(number, unit) if unit.is_empty() || unit.eq_ignore_ascii_case("deg") => {
                *number
            }
            _ => return None,
        };
        self.skip(',');
        let full = self.part(1.0)?.clamp(0.0, 1.0);
        self.skip(',');
        let light = self.part(1.0)?.clamp(0.0, 1.0);
        let one = |turn: f64| {
            // In twelfths of the circle, from 0 to 12.
            let k = (turn + hue / 30.0).rem_euclid(12.0);
            let far = full * light.min(1.0 - light);
            byte((light - far * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)) * 255.0)
        };
        Some(Colour { red: one(0.0), green: one(8.0), blue: one(4.0), alpha: self.alpha()? })
    }
}

/// A number without what is behind its point, held to the range. (What is no number is 0.)
pub(crate) fn whole(number: f64) -> i32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "`as` holds it to the range"
    )]
    let whole = number as i32;
    whole
}

fn byte(value: f64) -> u8 {
    u8::try_from(whole(value.round().clamp(0.0, 255.0))).unwrap_or(0)
}

/// `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`.
fn of_digits(digits: &str) -> Option<Colour> {
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let number = u32::from_str_radix(digits, 16).ok()?;
    let spread = |number: u32| {
        // Each digit stands for two of it.
        [12, 8, 4, 0].iter().fold(0u32, |all, shift| {
            let digit = number.wrapping_shr(*shift) & 0xF;
            all.wrapping_shl(8) | digit.wrapping_shl(4) | digit
        })
    };
    let with_alpha = |number: u32| {
        let [.., alpha] = number.to_be_bytes();
        Colour::from_u32(number.wrapping_shr(8), alpha)
    };
    match digits.len() {
        3 => Some(Colour::from_u32(spread(number), 255)),
        4 => Some(with_alpha(spread(number))),
        6 => Some(Colour::from_u32(number, 255)),
        8 => Some(with_alpha(number)),
        _ => None,
    }
}
