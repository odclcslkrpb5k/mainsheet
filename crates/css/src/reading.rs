//! What each kind of value may be, read from the words of a declaration.

use crate::style::{
    Align, BackgroundSize, BorderStyle, Content, ContentPart, Decoration, Display, Family,
    FontSize, FontWeight, ListStyle, MEDIUM, PageBreak, Quotes, Turn, WrittenHeight,
};
use crate::token::Token;
use crate::value::{Address, Length, Unit, Words, Written, whole};
use std::rc::Rc;

pub(crate) const PX_0: Length = Length { number: 0.0, unit: Unit::Px };
pub(crate) const NONE: Written = Written::Length(PX_0);

/// A number that has nothing behind its point, and is in the range.
pub(crate) fn integer(number: f64) -> Option<i32> {
    let is_whole = number.fract() == 0.0 && number.abs() <= f64::from(i32::MAX);
    is_whole.then(|| whole(number))
}

/// The next word as a text: a string, or names up to a comma, with a space between them.
fn name(words: &mut Words<'_>) -> Option<(Rc<str>, bool)> {
    let first = match words.next()? {
        Token::Text(text) => return Some((Rc::from(&**text), true)),
        Token::Ident(first) => first,
        _ => return None,
    };
    let mut name = first.to_string();
    let next = |words: &mut Words<'_>| {
        words.take(|words| match words.next()? {
            Token::Ident(word) => Some(word.to_string()),
            _ => None,
        })
    };
    while let Some(word) = next(words) {
        name.push(' ');
        name.push_str(&word);
    }
    Some((Rc::from(name), false))
}

pub(crate) fn families(words: &mut Words<'_>) -> Option<Rc<[Family]>> {
    let mut families = Vec::new();
    loop {
        let (name, is_quoted) = name(words)?;
        families.push(match name.to_ascii_lowercase().as_str() {
            _ if is_quoted => Family::Named(name),
            "serif" => Family::Serif,
            "sans-serif" => Family::SansSerif,
            "monospace" => Family::Monospace,
            "cursive" => Family::Cursive,
            "fantasy" => Family::Fantasy,
            _ => Family::Named(name),
        });
        if !words.skip(',') {
            return Some(families.into());
        }
    }
}

pub(crate) fn font_size(words: &mut Words<'_>) -> Option<FontSize> {
    // As all readers have them where plain letters have 16 pixels. A step up or down is a sixth.
    let named = words.one_of(&[
        ("xx-small", FontSize::Named(9.0 / 16.0)),
        ("x-small", FontSize::Named(10.0 / 16.0)),
        ("small", FontSize::Named(13.0 / 16.0)),
        ("medium", FontSize::Named(1.0)),
        ("large", FontSize::Named(18.0 / 16.0)),
        ("x-large", FontSize::Named(24.0 / 16.0)),
        ("xx-large", FontSize::Named(32.0 / 16.0)),
        ("xxx-large", FontSize::Named(48.0 / 16.0)),
        ("smaller", FontSize::Times(1.0 / 1.2)),
        ("larger", FontSize::Times(1.2)),
    ]);
    named.or_else(|| match words.whole_size()? {
        Written::Auto => None,
        Written::Length(length) => Some(FontSize::Length(length)),
        Written::Percent(percent) => Some(FontSize::Times(percent / 100.0)),
    })
}

pub(crate) fn font_weight(words: &mut Words<'_>) -> Option<FontWeight> {
    let named = words.one_of(&[
        ("normal", FontWeight::Is(400)),
        ("bold", FontWeight::Is(700)),
        ("bolder", FontWeight::Bolder),
        ("lighter", FontWeight::Lighter),
    ]);
    named.or_else(|| {
        words.take(|words| {
            let weight = u16::try_from(integer(words.number()?)?).ok()?;
            (1..=1000).contains(&weight).then_some(FontWeight::Is(weight))
        })
    })
}

pub(crate) fn font_style(words: &mut Words<'_>) -> Option<bool> {
    words.one_of(&[("normal", false), ("italic", true), ("oblique", true)])
}

pub(crate) fn small_capitals(words: &mut Words<'_>) -> Option<bool> {
    words.one_of(&[("normal", false), ("small-caps", true), ("all-small-caps", true)])
}

pub(crate) fn line_height(words: &mut Words<'_>) -> Option<WrittenHeight> {
    let normal = words.one_of(&[("normal", WrittenHeight::Normal)]);
    normal
        .or_else(|| words.number().filter(|times| *times >= 0.0).map(WrittenHeight::Times))
        .or_else(|| words.whole_size().map(WrittenHeight::Size))
}

pub(crate) fn spacing(words: &mut Words<'_>) -> Option<Length> {
    words.one_of(&[("normal", PX_0)]).or_else(|| words.length())
}

/// A length that is not less than nothing.
pub(crate) fn positive(words: &mut Words<'_>) -> Option<Length> {
    words.take(|words| words.length().filter(|length| length.number >= 0.0))
}

pub(crate) fn border_width(words: &mut Words<'_>) -> Option<Length> {
    let px = |number: f64| Length { number, unit: Unit::Px };
    // As all readers have them.
    words
        .one_of(&[("thin", px(1.0)), ("medium", px(MEDIUM)), ("thick", px(5.0))])
        .or_else(|| positive(words))
}

pub(crate) fn border_style(words: &mut Words<'_>) -> Option<BorderStyle> {
    words.one_of(&[
        ("none", BorderStyle::None),
        ("hidden", BorderStyle::Hidden),
        ("solid", BorderStyle::Solid),
        ("double", BorderStyle::Double),
        ("dotted", BorderStyle::Dotted),
        ("dashed", BorderStyle::Dashed),
        ("groove", BorderStyle::Groove),
        ("ridge", BorderStyle::Ridge),
        ("inset", BorderStyle::Inset),
        ("outset", BorderStyle::Outset),
    ])
}

pub(crate) fn list_style(words: &mut Words<'_>) -> Option<ListStyle> {
    words.one_of(&[
        ("none", ListStyle::None),
        ("disc", ListStyle::Disc),
        ("circle", ListStyle::Circle),
        ("square", ListStyle::Square),
        ("decimal", ListStyle::Decimal),
        ("decimal-leading-zero", ListStyle::DecimalLeadingZero),
        ("lower-roman", ListStyle::LowerRoman),
        ("upper-roman", ListStyle::UpperRoman),
        ("lower-alpha", ListStyle::LowerAlpha),
        ("lower-latin", ListStyle::LowerAlpha),
        ("upper-alpha", ListStyle::UpperAlpha),
        ("upper-latin", ListStyle::UpperAlpha),
        ("lower-greek", ListStyle::LowerGreek),
    ])
}

/// `block flow`, `inline flex`: how it stands among others, and how what is in it does (CSS Display 3 §2).
fn display_in_two(words: &mut Words<'_>) -> Option<Display> {
    let is_inline = words.one_of(&[("block", false), ("inline", true)])?;
    let (within, alone) = words.one_of(&[
        ("flow", (Display::Inline, Display::Block)),
        ("flow-root", (Display::InlineBlock, Display::Block)),
        ("table", (Display::InlineTable, Display::Table)),
        ("flex", (Display::InlineBlock, Display::Block)),
        ("grid", (Display::InlineBlock, Display::Block)),
        ("ruby", (Display::Inline, Display::Block)),
    ])?;
    Some(if is_inline { within } else { alone })
}

pub(crate) fn display(words: &mut Words<'_>) -> Option<Display> {
    if let Some(display) = words.take(display_in_two) {
        return Some(display);
    }
    words.one_of(&[
        ("none", Display::None),
        ("block", Display::Block),
        ("flow-root", Display::Block),
        ("flow", Display::Block),
        // What these lay out in rows and columns stands one below the other (docs/plan-epub.md D2). It is shown, which an older word for the same
        // element may not say: `display: none; display: flex`.
        ("flex", Display::Block),
        ("grid", Display::Block),
        ("-webkit-box", Display::Block),
        ("-webkit-flex", Display::Block),
        ("inline-flex", Display::InlineBlock),
        ("inline-grid", Display::InlineBlock),
        ("-webkit-inline-box", Display::InlineBlock),
        ("-webkit-inline-flex", Display::InlineBlock),
        ("contents", Display::Inline),
        ("ruby", Display::Inline),
        ("ruby-text", Display::Inline),
        ("math", Display::Inline),
        ("inline", Display::Inline),
        ("inline-block", Display::InlineBlock),
        ("list-item", Display::ListItem),
        ("table", Display::Table),
        ("inline-table", Display::InlineTable),
        ("table-row", Display::TableRow),
        ("table-row-group", Display::TableRowGroup),
        ("table-header-group", Display::TableHeaderGroup),
        ("table-footer-group", Display::TableFooterGroup),
        ("table-cell", Display::TableCell),
        ("table-caption", Display::TableCaption),
        ("table-column", Display::TableColumn),
        ("table-column-group", Display::TableColumnGroup),
    ])
}

pub(crate) fn page_break(words: &mut Words<'_>) -> Option<PageBreak> {
    words.one_of(&[
        ("auto", PageBreak::Auto),
        ("avoid", PageBreak::Avoid),
        ("avoid-page", PageBreak::Avoid),
        // Left and right pages are not told apart: there is one at a time.
        ("always", PageBreak::Always),
        ("page", PageBreak::Always),
        ("left", PageBreak::Always),
        ("right", PageBreak::Always),
        ("recto", PageBreak::Always),
        ("verso", PageBreak::Always),
    ])
}

pub(crate) fn vertical_align(words: &mut Words<'_>) -> Option<Align<Written>> {
    let named = words.one_of(&[
        ("baseline", Align::Baseline),
        ("sub", Align::Sub),
        ("super", Align::Super),
        ("top", Align::Top),
        ("text-top", Align::TextTop),
        ("middle", Align::Middle),
        ("bottom", Align::Bottom),
        ("text-bottom", Align::TextBottom),
    ]);
    named.or_else(|| words.size().map(Align::Raised))
}

pub(crate) fn decoration(words: &mut Words<'_>) -> Option<Decoration> {
    let mut all = Decoration::default();
    let mut count = 0u32;
    while !words.is_done() {
        count = count.saturating_add(1);
        if words.one_of(&[("underline", ())]).is_some() {
            all.under = true;
        } else if words.one_of(&[("overline", ())]).is_some() {
            all.over = true;
        } else if words.one_of(&[("line-through", ())]).is_some() {
            all.through = true;
        } else {
            // How a line is drawn is not told apart, nor has it a colour of its own.
            let known = [
                ("none", ()),
                ("blink", ()),
                ("solid", ()),
                ("double", ()),
                ("dotted", ()),
                ("dashed", ()),
                ("wavy", ()),
            ];
            words.one_of(&known).or_else(|| words.paint().map(|_| ()))?;
        }
    }
    (count > 0).then_some(all)
}

pub(crate) fn quotes(words: &mut Words<'_>) -> Option<Quotes> {
    if let Some(quotes) = words.one_of(&[("none", Quotes::None), ("auto", Quotes::Auto)]) {
        return Some(quotes);
    }
    let mut pairs = Vec::new();
    while let Some(Token::Text(open)) = words.next() {
        let Some(Token::Text(close)) = words.next() else { return None };
        pairs.push((Rc::from(&**open), Rc::from(&**close)));
    }
    (!pairs.is_empty()).then(|| Quotes::Pairs(pairs.into()))
}

pub(crate) fn content(words: &mut Words<'_>) -> Option<Content> {
    if words.one_of(&[("none", ()), ("normal", ())]).is_some() {
        return Some(Content::None);
    }
    let mut parts = Vec::new();
    while !words.is_done() {
        if let Some(picture) = words.address() {
            parts.push(ContentPart::Picture(picture));
            continue;
        }
        parts.push(match words.next()? {
            Token::Text(text) => ContentPart::Text(Rc::from(&**text)),
            Token::Function(name) if name.eq_ignore_ascii_case("attr") => {
                let Token::Ident(name) = words.next()? else { return None };
                words.close()?;
                ContentPart::Attribute(Rc::from(&**name))
            }
            Token::Ident(name) => match name.to_ascii_lowercase().as_str() {
                "open-quote" => ContentPart::OpenQuote { is_shown: true },
                "close-quote" => ContentPart::CloseQuote { is_shown: true },
                "no-open-quote" => ContentPart::OpenQuote { is_shown: false },
                "no-close-quote" => ContentPart::CloseQuote { is_shown: false },
                _ => return None,
            },
            _ => return None,
        });
    }
    (!parts.is_empty()).then(|| Content::Parts(parts.into()))
}

#[expect(clippy::option_option, reason = "`none` is a value too")]
pub(crate) fn picture(words: &mut Words<'_>) -> Option<Option<Address>> {
    words.one_of(&[("none", None)]).or_else(|| words.address().map(Some))
}

pub(crate) fn repeat(words: &mut Words<'_>) -> Option<(bool, bool)> {
    let whole = words.one_of(&[("repeat-x", (true, false)), ("repeat-y", (false, true))]);
    whole.or_else(|| {
        let one = |words: &mut Words<'_>| words.one_of(&[("repeat", true), ("no-repeat", false)]);
        let across = one(words)?;
        Some((across, one(words).unwrap_or(across)))
    })
}

pub(crate) fn background_size(words: &mut Words<'_>) -> Option<BackgroundSize<Written>> {
    let named =
        words.one_of(&[("cover", BackgroundSize::Cover), ("contain", BackgroundSize::Contain)]);
    named.or_else(|| {
        let one = |words: &mut Words<'_>| {
            words.one_of(&[("auto", Written::Auto)]).or_else(|| words.whole_size())
        };
        let width = one(words)?;
        Some(BackgroundSize::Is(width, one(words).unwrap_or(Written::Auto)))
    })
}

/// A place across and down: `left`, `top right`, `10px 50%`, `bottom center`.
pub(crate) fn place(words: &mut Words<'_>) -> Option<(Written, Written)> {
    /// Which way a word goes.
    #[derive(Clone, Copy, PartialEq)]
    enum Way {
        Across,
        Down,
        Any,
    }
    let one = |words: &mut Words<'_>| {
        let named = words.one_of(&[
            ("left", (Way::Across, Written::Percent(0.0))),
            ("right", (Way::Across, Written::Percent(100.0))),
            ("top", (Way::Down, Written::Percent(0.0))),
            ("bottom", (Way::Down, Written::Percent(100.0))),
            ("center", (Way::Any, Written::Percent(50.0))),
        ]);
        named
            .map(|(way, size)| (way, size, true))
            .or_else(|| words.size().map(|size| (Way::Any, size, false)))
    };
    words.take(|words| {
        let (way, first, _) = one(words)?;
        let Some((next_way, second, is_word)) = one(words) else {
            let middle = Written::Percent(50.0);
            return Some(if way == Way::Down { (middle, first) } else { (first, middle) });
        };
        match (way, next_way) {
            (Way::Across | Way::Any, Way::Down | Way::Any) => Some((first, second)),
            // Only words may stand the other way round.
            (Way::Down, Way::Across) => Some((second, first)),
            (Way::Down, Way::Any) | (Way::Any, Way::Across) if is_word => Some((second, first)),
            _ => None,
        }
    })
}

/// The steps of a transform in the plane; one in space makes it wrong.
pub(crate) fn transform(words: &mut Words<'_>) -> Option<Rc<[Turn]>> {
    let mut turns = Vec::new();
    if words.one_of(&[("none", ())]).is_some() {
        return Some(turns.into());
    }
    while !words.is_done() {
        let Token::Function(name) = words.next()? else { return None };
        let matrix = |a: f64, b: f64, c: f64, d: f64| Turn::Matrix([a, b, c, d, 0.0, 0.0]);
        turns.push(match name.to_ascii_lowercase().as_str() {
            "matrix" => Turn::Matrix(words.numbers()?),
            "translate" => {
                let x = words.size()?;
                Turn::Move(x, if words.skip(',') { words.size()? } else { NONE })
            }
            "translatex" => Turn::Move(words.size()?, NONE),
            "translatey" => Turn::Move(NONE, words.size()?),
            "scale" => {
                let x = words.number()?;
                matrix(x, 0.0, 0.0, if words.skip(',') { words.number()? } else { x })
            }
            "scalex" => matrix(words.number()?, 0.0, 0.0, 1.0),
            "scaley" => matrix(1.0, 0.0, 0.0, words.number()?),
            "rotate" => {
                let (sin, cos) = angle(words)?.sin_cos();
                matrix(cos, sin, -sin, cos)
            }
            "skew" => {
                let x = angle(words)?.tan();
                matrix(1.0, if words.skip(',') { angle(words)?.tan() } else { 0.0 }, x, 1.0)
            }
            "skewx" => matrix(1.0, 0.0, angle(words)?.tan(), 1.0),
            "skewy" => matrix(1.0, angle(words)?.tan(), 0.0, 1.0),
            _ => return None,
        });
        words.close()?;
    }
    (!turns.is_empty()).then(|| turns.into())
}

/// An angle as an arc of the circle with radius 1.
fn angle(words: &mut Words<'_>) -> Option<f64> {
    let Token::Number(number, unit) = words.next()? else { return None };
    match unit.to_ascii_lowercase().as_str() {
        "deg" => Some(number.to_radians()),
        "rad" => Some(*number),
        "grad" => Some((number * 0.9).to_radians()),
        "turn" => Some((number * 360.0).to_radians()),
        "" if *number == 0.0 => Some(0.0),
        _ => None,
    }
}

pub(crate) fn lines(words: &mut Words<'_>) -> Option<u16> {
    u16::try_from(integer(words.number()?)?).ok().filter(|lines| *lines > 0)
}
