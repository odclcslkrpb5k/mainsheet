//! The values of attributes, by the patterns of ECMA-388's schema (annex A.3), and by nothing looser: what a
//! reader would have to guess at is an error of the page.
//!
//! White space counts as the schema has it: any run of it is one space, and none matters at the ends.

use crate::schema::Type;

/// The largest number there may be, either way. It keeps every product of a few of them finite.
const LARGEST: f64 = 1e12;
/// The most points of one attribute's figures. The most seen in an ordinary file is 5,002.
const MAX_POINTS: usize = 100_000;
/// The most glyphs of one element. The most seen in an ordinary file is 255.
pub const MAX_GLYPHS: usize = 5_000;
/// The highest level of nested text directions (ECMA-388 §12.1; the Unicode algorithm's own bound).
const MAX_BIDI: u32 = 61;

/// A place: across, and down.
pub type Point = (f64, f64);

/// Reads a value from its beginning.
#[derive(Debug, Clone, Copy)]
struct Cursor<'a> {
    rest: &'a str,
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        Self { rest: text.trim_matches(is_space) }
    }

    /// Passes a run of white space, and says whether there was one.
    fn space(&mut self) -> bool {
        let rest = self.rest.trim_start_matches(is_space);
        let any = rest.len() < self.rest.len();
        self.rest = rest;
        any
    }

    fn take(&mut self, wanted: char) -> Option<()> {
        self.rest = self.rest.strip_prefix(wanted)?;
        Some(())
    }

    /// A comma, with white space about it or not.
    fn comma(&mut self) -> Option<()> {
        self.space();
        self.take(',')?;
        self.space();
        Some(())
    }

    fn end<T>(self, value: T) -> Option<T> {
        self.rest.is_empty().then_some(value)
    }

    /// Passes digits, and says whether there were any.
    fn digits(&mut self) -> bool {
        let rest = self.rest.trim_start_matches(|c: char| c.is_ascii_digit());
        let any = rest.len() < self.rest.len();
        self.rest = rest;
        any
    }

    /// `12`, `12.5` or `.5`: neither `12.` nor nothing.
    fn unsigned(&mut self) -> Option<()> {
        let whole = self.digits();
        if self.take('.').is_some() { self.digits().then_some(()) } else { whole.then_some(()) }
    }

    /// What was passed since `before`, as a number.
    fn since(&self, before: &'a str) -> Option<f64> {
        let len = before.len().checked_sub(self.rest.len())?;
        let value = decimal(before.get(..len)?);
        (value.abs() <= LARGEST).then_some(value)
    }

    fn exponent(&mut self) -> Option<()> {
        if self.take('e').or_else(|| self.take('E')).is_some() {
            let _sign = self.take('-').or_else(|| self.take('+'));
            return self.digits().then_some(());
        }
        Some(())
    }

    fn number(&mut self) -> Option<f64> {
        let before = self.rest;
        let _sign = self.take('-').or_else(|| self.take('+'));
        self.unsigned()?;
        self.exponent()?;
        self.since(before)
    }

    /// A number that is written without a minus.
    fn positive(&mut self) -> Option<f64> {
        (!self.rest.starts_with('-')).then(|| self.number())?
    }

    /// A number without an exponent, as colours have them.
    fn decimal(&mut self) -> Option<f64> {
        let before = self.rest;
        let _sign = self.take('-');
        self.unsigned()?;
        self.since(before)
    }

    fn point(&mut self) -> Option<Point> {
        let x = self.number()?;
        self.comma()?;
        Some((x, self.number()?))
    }

    /// `0` or `1`.
    fn flag(&mut self) -> Option<bool> {
        if self.take('0').is_some() {
            return Some(false);
        }
        self.take('1').map(|()| true)
    }

    fn whole(&mut self) -> Option<u32> {
        let before = self.rest;
        self.digits();
        before.get(..before.len().checked_sub(self.rest.len())?)?.parse().ok()
    }
}

/// The most digits of a number that count: a float holds no more than 17, and 19 are never too many for 64 bits.
const DIGITS: u32 = 19;
/// Two to the 32nd.
const HIGH: f64 = 4_294_967_296.0;
/// Powers of ten up to this one, and whole numbers up to 2^53, are held exactly: one division or multiplication of the two
/// is then rounded once, and gives what std's `parse` would.
const EXACT_POWER: i32 = 22;

/// The value of a number that is written right. (Not by std's `parse`, which takes a hundred times as long for some
/// numbers of many digits: a page could be made of them. Digits past the 19th are left out, less than a float tells.)
fn decimal(text: &str) -> f64 {
    let (text, exponent) = text.split_once(['e', 'E']).unwrap_or((text, ""));
    let (mut digits, mut kept, mut power, mut is_part) = (0u64, 0u32, 0i32, false);
    for byte in text.bytes() {
        match byte {
            b'.' => is_part = true,
            b'0'..=b'9' => {
                if kept < DIGITS {
                    digits = digits
                        .saturating_mul(10)
                        .saturating_add(u64::from(byte.saturating_sub(b'0')));
                    // Zeros at the front count for nothing.
                    kept = kept.saturating_add(u32::from(digits > 0));
                    power = power.saturating_sub(i32::from(is_part));
                } else {
                    power = power.saturating_add(i32::from(!is_part));
                }
            }
            _ => {}
        }
    }
    let written = exponent.bytes().filter(u8::is_ascii_digit).fold(0i32, |sum, digit| {
        sum.saturating_mul(10).saturating_add(i32::from(digit.saturating_sub(b'0')))
    });
    let power = power.saturating_add(if exponent.starts_with('-') {
        written.saturating_neg()
    } else {
        written
    });
    let half = |part: u64| f64::from(u32::try_from(part & u64::from(u32::MAX)).unwrap_or(0));
    let whole = half(digits >> 32) * HIGH + half(digits);
    // A number of 19 digits is nothing below this power, and too large above it.
    let step = |power: i32| 10f64.powi(power.min(EXACT_POWER));
    let value = if digits == 0 || power < -60 {
        0.0
    } else if power < 0 {
        let small = power.saturating_neg();
        whole
            / step(small)
            / step(small.saturating_sub(EXACT_POWER).max(0))
            / step(small.saturating_sub(2 * EXACT_POWER).max(0))
    } else {
        whole * 10f64.powi(power.min(60))
    };
    if text.starts_with('-') { -value } else { value }
}

/// `N` numbers with commas between them.
fn list<const N: usize>(
    text: &str,
    read: impl Fn(usize, &mut Cursor<'_>) -> Option<f64>,
) -> Option<[f64; N]> {
    let mut cursor = Cursor::new(text);
    let mut out = [0.0; N];
    for (i, place) in out.iter_mut().enumerate() {
        if i > 0 {
            cursor.comma()?;
        }
        *place = read(i, &mut cursor)?;
    }
    cursor.end(out)
}

/// A number.
#[must_use]
pub fn number(text: &str) -> Option<f64> {
    list::<1>(text, |_, c| c.number()).map(|[value]| value)
}

/// `x,y`.
#[must_use]
pub fn point(text: &str) -> Option<Point> {
    list::<2>(text, |_, c| c.number()).map(|[x, y]| (x, y))
}

/// The six numbers of a matrix, as [ECMA-388 §14.4.1] has them: `x' = a·x + c·y + e`, `y' = b·x + d·y + f`.
#[must_use]
pub fn matrix(text: &str) -> Option<[f64; 6]> {
    list(text, |_, c| c.number())
}

/// A place and a size, neither part of which is negative: `x,y,width,height`.
#[must_use]
pub fn rectangle(text: &str) -> Option<[f64; 4]> {
    list(text, |i, c| if i < 2 { c.number() } else { c.positive() })
}

/// Points with white space between them, given to `each`; how many there were.
pub fn points(text: &str, mut each: impl FnMut(Point)) -> Option<usize> {
    let mut cursor = Cursor::new(text);
    let mut count = 0usize;
    loop {
        each(cursor.point()?);
        count = count.saturating_add(1);
        if !cursor.space() {
            return cursor.end(count);
        }
    }
}

/// The lengths of dashes and of the gaps between them, two by two, given to `each`; how many there were.
pub fn dashes(text: &str, mut each: impl FnMut(f64)) -> Option<usize> {
    let mut cursor = Cursor::new(text);
    let mut count = 0usize;
    loop {
        each(cursor.positive()?);
        count = count.saturating_add(1);
        if !cursor.space() {
            return cursor.end(count).filter(|count| count.is_multiple_of(2));
        }
    }
}

/// The most channels a colour of a profile may have (ECMA-388 §15.1.5).
pub const MAX_CHANNELS: usize = 8;

/// A colour, as it is written.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color<'a> {
    /// Opacity, red, green, blue; 0 to 255, in sRGB.
    Srgb([u8; 4]),
    /// Opacity, red, green, blue; in scRGB, where 0 to 1 is what a screen shows and more may be asked for.
    ScRgb([f64; 4]),
    /// By a profile that is a part of the document.
    Profile { profile: &'a str, opacity: f64, channels: [f64; MAX_CHANNELS], count: usize },
}

/// `#RRGGBB`, `#AARRGGBB`, `sc#r,g,b`, `sc#a,r,g,b`, or `ContextColor profile a,c,c,c...`.
#[must_use]
pub fn color(text: &str) -> Option<Color<'_>> {
    let mut cursor = Cursor::new(text);
    if cursor.take('#').is_some() {
        return hex(cursor.rest);
    }
    if let Some(rest) = cursor.rest.strip_prefix("sc#") {
        let (first, count) = decimals(Cursor { rest: rest.trim_start_matches(is_space) })?;
        let [a, b, c, d, ..] = first;
        return match count {
            3 => Some(Color::ScRgb([1.0, a, b, c])),
            4 => Some(Color::ScRgb([a, b, c, d])),
            _ => None,
        };
    }
    cursor.rest = cursor.rest.strip_prefix("ContextColor")?;
    cursor.space().then_some(())?;
    let (profile, rest) = cursor.rest.split_once(is_space)?;
    let ([opacity, channels @ ..], count) =
        decimals(Cursor { rest: rest.trim_start_matches(is_space) })?;
    // One of the numbers is the opacity.
    let count = count.checked_sub(1).filter(|count| (3..=MAX_CHANNELS).contains(count))?;
    Some(Color::Profile { profile, opacity, channels, count })
}

fn hex(digits: &str) -> Option<Color<'static>> {
    if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    Some(Color::Srgb((if digits.len() == 6 { value | 0xFF00_0000 } else { value }).to_be_bytes()))
}

/// Up to nine numbers, and how many.
fn decimals(mut cursor: Cursor<'_>) -> Option<([f64; 9], usize)> {
    let mut out = [0.0; 9];
    let mut count = 0usize;
    for place in &mut out {
        if count > 0 {
            if cursor.rest.is_empty() {
                break;
            }
            cursor.comma()?;
        }
        *place = cursor.decimal()?;
        count = count.saturating_add(1);
    }
    cursor.end((out, count))
}

/// The name in `{StaticResource name}`.
#[must_use]
pub fn reference(text: &str) -> Option<&str> {
    let rest = Cursor::new(text).rest.strip_prefix("{StaticResource")?.strip_suffix('}')?;
    let name = rest.trim_start_matches(is_space);
    (name.len() < rest.len() && !name.is_empty() && !name.contains(is_space)).then_some(name)
}

/// Whether a value is meant as a reference: no other value of those attributes begins so.
#[must_use]
pub(crate) fn is_reference(text: &str) -> bool {
    Cursor::new(text).rest.starts_with('{')
}

/// A picture's part, and that of its colour profile if it has one: `{ColorConvertedBitmap picture profile}`.
#[must_use]
pub fn picture(text: &str) -> Option<(&str, Option<&str>)> {
    let text = Cursor::new(text).rest;
    let Some(rest) = text.strip_prefix('{') else {
        return (!text.is_empty()).then_some((text, None));
    };
    let mut words = rest.strip_suffix('}')?.split(is_space).filter(|word| !word.is_empty());
    let all = [words.next()?, words.next()?, words.next()?];
    let ["ColorConvertedBitmap", picture, profile] = all else { return None };
    words.next().is_none().then_some((picture, Some(profile)))
}

/// The text of a `UnicodeString`. One that begins with `{` must begin with `{}`, which is no part of it.
#[must_use]
pub fn unicode(text: &str) -> Option<&str> {
    if text.starts_with('{') { text.strip_prefix("{}") } else { Some(text) }
}

/// One of the glyphs of `Indices` (ECMA-388 §12.1.3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glyph {
    /// If a cluster begins here: how many UTF-16 units and how many glyphs it has.
    pub cluster: Option<(u32, u32)>,
    /// Its number in the font, if given.
    pub index: Option<u16>,
    /// How far on the next one stands, in hundredths of the font's size.
    pub advance: Option<f64>,
    /// How far it is moved from its place, along the line and up, in the same.
    pub offset: Point,
}

/// The glyphs of an `Indices` value, given to `each`; how many there were.
pub fn indices(text: &str, mut each: impl FnMut(Glyph)) -> Option<usize> {
    let mut cursor = Cursor::new(text);
    let mut count = 0usize;
    loop {
        each(glyph(&mut cursor)?);
        count = count.saturating_add(1);
        if cursor.take(';').is_none() {
            return cursor.end(count);
        }
    }
}

/// Whether an `Indices` value names any glyph by its number.
pub(crate) fn names_glyph(text: &str) -> bool {
    let mut any = false;
    indices(text, |glyph| any |= glyph.index.is_some());
    any
}

fn glyph(cursor: &mut Cursor<'_>) -> Option<Glyph> {
    let mut out = Glyph { cluster: None, index: None, advance: None, offset: (0.0, 0.0) };
    if cursor.take('(').is_some() {
        let units = cursor.whole().filter(|&n| n > 0)?;
        let glyphs =
            if cursor.take(':').is_some() { cursor.whole().filter(|&n| n > 0)? } else { 1 };
        cursor.take(')')?;
        out.cluster = Some((units, glyphs));
    }
    if cursor.rest.starts_with(|c: char| c.is_ascii_digit()) {
        out.index = Some(u16::try_from(cursor.whole()?).ok()?);
    } else if out.cluster.is_some() {
        return None;
    }
    let has_number =
        |cursor: &Cursor<'_>| !(cursor.rest.is_empty() || cursor.rest.starts_with([',', ';']));
    if cursor.take(',').is_none() {
        return Some(out);
    }
    if has_number(cursor) {
        out.advance = Some(cursor.positive()?);
    }
    let mut offset = [0.0; 2];
    for place in &mut offset {
        if cursor.take(',').is_none() {
            break;
        }
        if has_number(cursor) {
            *place = cursor.number()?;
        }
    }
    out.offset = offset.into();
    Some(out)
}

/// Which points a path that crosses itself has inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillRule {
    EvenOdd,
    NonZero,
}

/// A step of a path. All places are whole ones: what was written as a way from the last place is worked out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Move(Point),
    Line(Point),
    Quadratic(Point, Point),
    Cubic(Point, Point, Point),
    Arc { radii: Point, turned: f64, is_large: bool, is_clockwise: bool, to: Point },
    Close,
}

/// Where the reading of a path is.
struct Pen<F> {
    each: F,
    at: Point,
    /// Where the figure began, and a closed one ends.
    begun: Point,
    /// Whether the last figure was closed: what follows begins another, there.
    is_closed: bool,
    /// The second control point of the curve before, if it was one of `C` or `S`.
    control: Option<Point>,
    steps: usize,
}

impl<F: FnMut(Step)> Pen<F> {
    /// A place as written, made whole.
    fn whole(&self, (x, y): Point, relative: bool) -> Point {
        if relative { (self.at.0 + x, self.at.1 + y) } else { (x, y) }
    }

    fn step(&mut self, step: Step, to: Point) -> Option<()> {
        if std::mem::take(&mut self.is_closed) && !matches!(step, Step::Move(_)) {
            (self.each)(Step::Move(self.begun));
        }
        (self.each)(step);
        self.at = to;
        self.control = None;
        self.steps = self.steps.saturating_add(1);
        // (Ways from the last place could add up to more than one number may be.)
        (self.steps <= MAX_POINTS && to.0.abs() <= LARGEST && to.1.abs() <= LARGEST).then_some(())
    }

    /// One set of what `command` takes, which is there or not at all.
    fn segment(&mut self, command: char, cursor: &mut Cursor<'_>) -> Option<()> {
        let relative = command.is_ascii_lowercase();
        let mut next = |pen: &Self| cursor.point().map(|p| pen.whole(p, relative));
        match command.to_ascii_uppercase() {
            'L' => {
                let to = next(self)?;
                self.step(Step::Line(to), to)
            }
            'H' => {
                let x = cursor.number()?;
                let to = (if relative { self.at.0 + x } else { x }, self.at.1);
                self.step(Step::Line(to), to)
            }
            'V' => {
                let y = cursor.number()?;
                let to = (self.at.0, if relative { self.at.1 + y } else { y });
                self.step(Step::Line(to), to)
            }
            'Q' => {
                let control = next(self)?;
                cursor.space().then_some(())?;
                let to = cursor.point().map(|p| self.whole(p, relative))?;
                self.step(Step::Quadratic(control, to), to)
            }
            'C' => {
                let first = next(self)?;
                self.curve(first, relative, cursor)
            }
            'S' => {
                // The curve goes on as the last one ended: its first control point is that one's second, mirrored.
                let (x, y) = self.at;
                let first = self.control.map_or(self.at, |(cx, cy)| (2.0 * x - cx, 2.0 * y - cy));
                let second = next(self)?;
                self.end_curve(first, second, relative, cursor)
            }
            'A' => {
                let radii = cursor.point()?;
                cursor.space().then_some(())?;
                let turned = cursor.number()?;
                cursor.space().then_some(())?;
                let is_large = cursor.flag()?;
                cursor.space().then_some(())?;
                let is_clockwise = cursor.flag()?;
                cursor.space().then_some(())?;
                let to = cursor.point().map(|p| self.whole(p, relative))?;
                self.step(Step::Arc { radii, turned, is_large, is_clockwise, to }, to)
            }
            _ => None,
        }
    }

    fn curve(&mut self, first: Point, relative: bool, cursor: &mut Cursor<'_>) -> Option<()> {
        cursor.space().then_some(())?;
        let second = cursor.point().map(|p| self.whole(p, relative))?;
        self.end_curve(first, second, relative, cursor)
    }

    fn end_curve(
        &mut self,
        first: Point,
        second: Point,
        relative: bool,
        cursor: &mut Cursor<'_>,
    ) -> Option<()> {
        cursor.space().then_some(())?;
        let to = cursor.point().map(|p| self.whole(p, relative))?;
        self.step(Step::Cubic(first, second, to), to)?;
        self.control = Some(second);
        Some(())
    }
}

/// The figures of a path in short form (ECMA-388 §11.2.3): `F1 M 0,0 L 5,5 Z`, given to `each` step by step, and
/// the fill rule if one is said.
pub fn figures(text: &str, each: impl FnMut(Step)) -> Option<Option<FillRule>> {
    let mut cursor = Cursor::new(text);
    let rule = if cursor.take('F').is_some() {
        cursor.space();
        Some(if cursor.flag()? { FillRule::NonZero } else { FillRule::EvenOdd })
    } else {
        None
    };
    let origin = (0.0, 0.0);
    let mut pen =
        Pen { each, at: origin, begun: origin, is_closed: false, control: None, steps: 0 };
    cursor.space();
    // Nothing comes before the first move.
    cursor.rest.starts_with(['M', 'm']).then_some(())?;
    while let Some(command) = cursor.rest.chars().next() {
        cursor.take(command)?;
        match command {
            'Z' | 'z' => {
                let begun = pen.begun;
                pen.step(Step::Close, begun)?;
                pen.is_closed = true;
            }
            'M' | 'm' => {
                cursor.space();
                let to = pen.whole(cursor.point()?, command == 'm');
                pen.step(Step::Move(to), to)?;
                pen.begun = to;
            }
            _ => {
                cursor.space();
                pen.segment(command, &mut cursor)?;
                // More of the same, until the next letter.
                loop {
                    let spaced = cursor.space();
                    if cursor.rest.is_empty()
                        || cursor.rest.starts_with(|c: char| c.is_ascii_alphabetic())
                    {
                        break;
                    }
                    spaced.then_some(())?;
                    pen.segment(command, &mut cursor)?;
                }
            }
        }
        cursor.space();
    }
    Some(rule)
}

/// Whether a value is what its attribute takes.
pub(crate) fn check(kind: Type, text: &str) -> bool {
    let word = Cursor::new(text).rest;
    let number_from = |least: f64| number(word).is_some_and(|value| value >= least);
    let numbers = |multiple: usize| {
        points(word, |_| {}).is_some_and(|n| n <= MAX_POINTS && n.is_multiple_of(multiple))
    };
    match kind {
        Type::Text | Type::Uri => true,
        Type::Unicode => unicode(text).is_some(),
        Type::Number => number(word).is_some(),
        Type::NotNegative => number_from(0.0),
        Type::AtLeastOne => number_from(1.0),
        Type::Share => number(word).is_some_and(|value| (0.0..=1.0).contains(&value)),
        Type::Point => point(word).is_some(),
        Type::Extent => list::<2>(word, |_, c| c.positive()).is_some(),
        Type::Points => numbers(1),
        Type::PointPairs => numbers(2),
        Type::PointTriples => numbers(3),
        Type::Dashes => dashes(word, |_| {}).is_some(),
        Type::Box => rectangle(word).is_some(),
        Type::Margins => list::<4>(word, |_, c| c.positive()).is_some(),
        Type::Matrix => matrix(word).is_some(),
        Type::Color => color(word).is_some(),
        Type::Figures => !word.starts_with('F') && figures(word, |_| {}).is_some(),
        Type::Reference => reference(word).is_some(),
        Type::MatrixOrReference => matrix(word).is_some() || reference(word).is_some(),
        Type::ColorOrReference => color(word).is_some() || reference(word).is_some(),
        Type::GeometryOrReference => reference(word).is_some() || figures(word, |_| {}).is_some(),
        Type::CaretStops => word.bytes().all(|b| b.is_ascii_hexdigit()),
        Type::Indices => indices(word, |_| {}).is_some_and(|n| n <= MAX_GLYPHS),
        Type::BidiLevel => {
            let mut cursor = Cursor::new(word);
            cursor.whole().is_some_and(|level| level <= MAX_BIDI && cursor.rest.is_empty())
        }
        Type::Picture => picture(word).is_some(),
        Type::Name => {
            let letter = |c: char| c.is_alphabetic() || c == '_' || !c.is_ascii();
            word.starts_with(letter) && word.chars().all(|c| letter(c) || c.is_numeric())
        }
        Type::Bool => matches!(word, "true" | "false"),
        Type::Absolute => word == "Absolute",
        Type::EdgeMode => word == "Aliased",
        Type::FillRule => matches!(word, "EvenOdd" | "NonZero"),
        Type::Cap => matches!(word, "Flat" | "Round" | "Square" | "Triangle"),
        Type::Join => matches!(word, "Miter" | "Bevel" | "Round"),
        Type::ColorMode => matches!(word, "ScRgbLinearInterpolation" | "SRgbLinearInterpolation"),
        Type::Spread => matches!(word, "Pad" | "Reflect" | "Repeat"),
        Type::Sweep => matches!(word, "Clockwise" | "Counterclockwise"),
        Type::TileMode => matches!(word, "None" | "Tile" | "FlipX" | "FlipY" | "FlipXY"),
        Type::Simulations => {
            matches!(word, "None" | "ItalicSimulation" | "BoldSimulation" | "BoldItalicSimulation")
        }
    }
}
