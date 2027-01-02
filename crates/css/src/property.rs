//! What each property may say. A value that is not one of these is left out, and what was said before it counts.

use crate::reading::{
    NONE, background_size, border_style, border_width, content, decoration, display, families,
    font_size, font_style, font_weight, integer, line_height, lines, list_style, page_break,
    picture, place, positive, quotes, repeat, small_capitals, spacing, transform, vertical_align,
};
use crate::sheet::Declaration;
use crate::style::{
    BackgroundSize, BorderStyle, CaptionSide, Clear, Direction, Float, FontWeight, ListStyle,
    MEDIUM, Position, Property, Set, Spacing, TextAlign, TextTransform, WhiteSpace, Wide,
    WrittenHeight,
};
use crate::value::{Colour, Length, Paint, Unit, Words, Written, words};
use crate::{Error, push};

/// A property's value, and whether it counts before those that are not marked so.
#[derive(Debug, Clone, PartialEq)]
pub struct Said {
    pub set: Set,
    pub is_important: bool,
}

type Four<T> = [fn(T) -> Set; 4];

const MARGINS: Four<Written> =
    [Set::MarginTop, Set::MarginRight, Set::MarginBottom, Set::MarginLeft];
const PADDINGS: Four<Written> =
    [Set::PaddingTop, Set::PaddingRight, Set::PaddingBottom, Set::PaddingLeft];
const WIDTHS: Four<Length> =
    [Set::BorderTopWidth, Set::BorderRightWidth, Set::BorderBottomWidth, Set::BorderLeftWidth];
const STYLES: Four<BorderStyle> =
    [Set::BorderTopStyle, Set::BorderRightStyle, Set::BorderBottomStyle, Set::BorderLeftStyle];
const COLOURS: Four<Paint> =
    [Set::BorderTopColor, Set::BorderRightColor, Set::BorderBottomColor, Set::BorderLeftColor];

/// The declarations of a rule, as they are known.
pub(crate) fn said(declarations: &[Declaration], sheet: u32) -> Result<Vec<Said>, Error> {
    let mut said = Vec::new();
    for declaration in declarations {
        read(declaration, sheet, &mut said)?;
    }
    Ok(said)
}

/// Adds what a declaration says to `said`: nothing, if it is not known or wrong; several, if it stands for several.
fn read(declaration: &Declaration, sheet: u32, said: &mut Vec<Said>) -> Result<(), Error> {
    let tokens = words(&declaration.value)?;
    let mut words = Words::new(&tokens, sheet);
    let name = declaration.name.as_str();
    let mut sets = Vec::new();
    let wide = words.one_of(&[
        ("inherit", Wide::Inherit),
        ("initial", Wide::Initial),
        ("unset", Wide::Unset),
        // (As if the book said nothing: that differs where the rules that count without any say something.)
        ("revert", Wide::Unset),
        ("revert-layer", Wide::Unset),
    ]);
    let is_read = match wide {
        Some(wide) if name == "all" => push(&mut sets, Set::All(wide)).map(Some)?,
        Some(wide) => {
            for property in properties(name) {
                push(&mut sets, Set::As(*property, wide))?;
            }
            Some(())
        }
        None => shorthand(name, &mut words, &mut sets).or_else(|| {
            text(name, &mut words).or_else(|| shape(name, &mut words)).map(|set| sets.push(set))
        }),
    };
    // What is behind the value makes it wrong.
    if is_read.is_none() || !words.is_done() {
        return Ok(());
    }
    for set in sets {
        push(said, Said { set, is_important: declaration.is_important })?;
    }
    Ok(())
}

/// The properties of text, one value each.
fn text(name: &str, words: &mut Words<'_>) -> Option<Set> {
    Some(match name {
        "color" => match words.paint()? {
            // Its own colour is that of what it is in.
            Paint::Text => Set::As(Property::Color, Wide::Inherit),
            Paint::Is(colour) => Set::Color(colour),
        },
        "font-family" => Set::FontFamily(families(words)?),
        "font-size" => Set::FontSize(font_size(words)?),
        "font-weight" => Set::FontWeight(font_weight(words)?),
        "font-style" => Set::Italic(font_style(words)?),
        "font-variant" | "font-variant-caps" => Set::SmallCaps(small_capitals(words)?),
        "line-height" => Set::LineHeight(line_height(words)?),
        "letter-spacing" => Set::LetterSpacing(Spacing(spacing(words)?)),
        "word-spacing" => Set::WordSpacing(Spacing(spacing(words)?)),
        "text-align" => Set::TextAlign(words.one_of(&[
            ("start", TextAlign::Start),
            ("end", TextAlign::End),
            ("left", TextAlign::Left),
            ("right", TextAlign::Right),
            ("center", TextAlign::Center),
            ("-webkit-center", TextAlign::CenterAll),
            ("justify", TextAlign::Justify),
        ])?),
        "text-indent" => Set::TextIndent(words.size()?),
        "text-transform" => Set::TextTransform(words.one_of(&[
            ("none", TextTransform::None),
            ("capitalize", TextTransform::Capitalize),
            ("uppercase", TextTransform::Uppercase),
            ("lowercase", TextTransform::Lowercase),
        ])?),
        "white-space" => Set::WhiteSpace(words.one_of(&[
            ("normal", WhiteSpace::Normal),
            ("pre", WhiteSpace::Pre),
            ("nowrap", WhiteSpace::Nowrap),
            ("pre-wrap", WhiteSpace::PreWrap),
            ("break-spaces", WhiteSpace::PreWrap),
            ("pre-line", WhiteSpace::PreLine),
        ])?),
        "word-wrap" | "overflow-wrap" => Set::BreakLong(words.one_of(&[
            ("normal", false),
            ("break-word", true),
            ("anywhere", true),
        ])?),
        "word-break" => {
            let all = [
                ("normal", false),
                ("keep-all", false),
                ("break-word", false),
                ("break-all", true),
            ];
            Set::BreakAll(words.one_of(&all)?)
        }
        "direction" => {
            Set::Direction(words.one_of(&[("ltr", Direction::Ltr), ("rtl", Direction::Rtl)])?)
        }
        "list-style-type" => Set::ListStyle(list_style(words)?),
        "list-style-position" => {
            Set::ListInside(words.one_of(&[("inside", true), ("outside", false)])?)
        }
        "visibility" => Set::Visible(words.one_of(&[
            ("visible", true),
            ("hidden", false),
            ("collapse", false),
        ])?),
        "border-collapse" => {
            Set::BorderCollapse(words.one_of(&[("collapse", true), ("separate", false)])?)
        }
        "border-spacing" => {
            let across = positive(words)?;
            Set::BorderSpacing((across, positive(words).unwrap_or(across)))
        }
        "caption-side" => Set::CaptionSide(
            words.one_of(&[("top", CaptionSide::Top), ("bottom", CaptionSide::Bottom)])?,
        ),
        "orphans" => Set::Orphans(lines(words)?),
        "widows" => Set::Widows(lines(words)?),
        "quotes" => Set::Quotes(quotes(words)?),
        "text-decoration" | "text-decoration-line" => Set::TextDecoration(decoration(words)?),
        "vertical-align" => Set::VerticalAlign(vertical_align(words)?),
        "content" => Set::Content(content(words)?),
        _ => return None,
    })
}

/// The properties of boxes, one value each.
fn shape(name: &str, words: &mut Words<'_>) -> Option<Set> {
    if let Some(set) = side(name, words) {
        return Some(set);
    }
    let auto = |words: &mut Words<'_>| words.one_of(&[("auto", Written::Auto)]);
    let most = |words: &mut Words<'_>| {
        words.one_of(&[("none", Written::Auto)]).or_else(|| words.whole_size())
    };
    let least =
        |words: &mut Words<'_>| words.one_of(&[("auto", NONE)]).or_else(|| words.whole_size());
    Some(match name {
        "display" => Set::Display(display(words)?),
        "position" => Set::Position(words.one_of(&[
            ("static", Position::Static),
            ("relative", Position::Relative),
            ("absolute", Position::Absolute),
            ("fixed", Position::Fixed),
        ])?),
        "float" => Set::Float(words.one_of(&[
            ("none", Float::None),
            ("left", Float::Left),
            ("right", Float::Right),
        ])?),
        "clear" => Set::Clear(words.one_of(&[
            ("none", Clear::None),
            ("left", Clear::Left),
            ("right", Clear::Right),
            ("both", Clear::Both),
        ])?),
        "width" => Set::Width(auto(words).or_else(|| words.whole_size())?),
        "height" => Set::Height(auto(words).or_else(|| words.whole_size())?),
        "min-width" => Set::MinWidth(least(words)?),
        "min-height" => Set::MinHeight(least(words)?),
        "max-width" => Set::MaxWidth(most(words)?),
        "max-height" => Set::MaxHeight(most(words)?),
        "box-sizing" | "-webkit-box-sizing" => {
            Set::BorderBox(words.one_of(&[("border-box", true), ("content-box", false)])?)
        }
        "background-color" => Set::BackgroundColor(words.paint()?),
        "background-image" => Set::BackgroundImage(picture(words)?),
        "background-repeat" => Set::BackgroundRepeat(repeat(words)?),
        "background-position" => Set::BackgroundPosition(place(words)?),
        "background-size" => Set::BackgroundSize(background_size(words)?),
        "overflow" => Set::Clipped(words.one_of(&[
            ("visible", false),
            ("hidden", true),
            ("clip", true),
            // Nothing is moved on a page: what does not fit is not hidden, for nobody could get to it.
            ("auto", false),
            ("scroll", false),
        ])?),
        "page-break-before" | "break-before" => Set::BreakBefore(page_break(words)?),
        "page-break-after" | "break-after" => Set::BreakAfter(page_break(words)?),
        "page-break-inside" | "break-inside" => Set::BreakInside(page_break(words)?),
        "z-index" => Set::ZIndex(match words.one_of(&[("auto", ())]) {
            Some(()) => None,
            None => Some(integer(words.number()?)?),
        }),
        "transform" | "-webkit-transform" => Set::Transform(transform(words)?),
        "transform-origin" | "-webkit-transform-origin" => Set::TransformOrigin(place(words)?),
        "table-layout" => Set::FixedTable(words.one_of(&[("fixed", true), ("auto", false)])?),
        _ => return None,
    })
}

/// The properties that there is one of for each side.
fn side(name: &str, words: &mut Words<'_>) -> Option<Set> {
    let auto =
        |words: &mut Words<'_>| words.one_of(&[("auto", Written::Auto)]).or_else(|| words.size());
    Some(match name {
        "margin-top" => Set::MarginTop(auto(words)?),
        "margin-right" => Set::MarginRight(auto(words)?),
        "margin-bottom" => Set::MarginBottom(auto(words)?),
        "margin-left" => Set::MarginLeft(auto(words)?),
        "padding-top" => Set::PaddingTop(words.whole_size()?),
        "padding-right" => Set::PaddingRight(words.whole_size()?),
        "padding-bottom" => Set::PaddingBottom(words.whole_size()?),
        "padding-left" => Set::PaddingLeft(words.whole_size()?),
        "top" => Set::Top(auto(words)?),
        "right" => Set::Right(auto(words)?),
        "bottom" => Set::Bottom(auto(words)?),
        "left" => Set::Left(auto(words)?),
        "border-top-width" => Set::BorderTopWidth(border_width(words)?),
        "border-right-width" => Set::BorderRightWidth(border_width(words)?),
        "border-bottom-width" => Set::BorderBottomWidth(border_width(words)?),
        "border-left-width" => Set::BorderLeftWidth(border_width(words)?),
        "border-top-style" => Set::BorderTopStyle(border_style(words)?),
        "border-right-style" => Set::BorderRightStyle(border_style(words)?),
        "border-bottom-style" => Set::BorderBottomStyle(border_style(words)?),
        "border-left-style" => Set::BorderLeftStyle(border_style(words)?),
        "border-top-color" => Set::BorderTopColor(words.paint()?),
        "border-right-color" => Set::BorderRightColor(words.paint()?),
        "border-bottom-color" => Set::BorderBottomColor(words.paint()?),
        "border-left-color" => Set::BorderLeftColor(words.paint()?),
        _ => return None,
    })
}

/// The properties that stand for several.
fn shorthand(name: &str, words: &mut Words<'_>, sets: &mut Vec<Set>) -> Option<()> {
    match name {
        "margin" => four(words, sets, MARGINS, |words| {
            words.one_of(&[("auto", Written::Auto)]).or_else(|| words.size())
        }),
        "padding" => four(words, sets, PADDINGS, Words::whole_size),
        "border-width" => four(words, sets, WIDTHS, border_width),
        "border-style" => four(words, sets, STYLES, border_style),
        "border-color" => four(words, sets, COLOURS, Words::paint),
        "border" => border(words, sets, &[0, 1, 2, 3]),
        "border-top" => border(words, sets, &[0]),
        "border-right" => border(words, sets, &[1]),
        "border-bottom" => border(words, sets, &[2]),
        "border-left" => border(words, sets, &[3]),
        "font" => font(words, sets),
        "list-style" => list(words, sets),
        "background" => background(words, sets),
        _ => None,
    }
}

/// All properties that a name stands for.
fn properties(name: &str) -> &'static [Property] {
    use Property as P;
    match name {
        "margin" => &[P::MarginTop, P::MarginRight, P::MarginBottom, P::MarginLeft],
        "padding" => &[P::PaddingTop, P::PaddingRight, P::PaddingBottom, P::PaddingLeft],
        "border-width" => {
            &[P::BorderTopWidth, P::BorderRightWidth, P::BorderBottomWidth, P::BorderLeftWidth]
        }
        "border-style" => {
            &[P::BorderTopStyle, P::BorderRightStyle, P::BorderBottomStyle, P::BorderLeftStyle]
        }
        "border-color" => {
            &[P::BorderTopColor, P::BorderRightColor, P::BorderBottomColor, P::BorderLeftColor]
        }
        "border" => &[
            P::BorderTopWidth,
            P::BorderRightWidth,
            P::BorderBottomWidth,
            P::BorderLeftWidth,
            P::BorderTopStyle,
            P::BorderRightStyle,
            P::BorderBottomStyle,
            P::BorderLeftStyle,
            P::BorderTopColor,
            P::BorderRightColor,
            P::BorderBottomColor,
            P::BorderLeftColor,
        ],
        "border-top" => &[P::BorderTopWidth, P::BorderTopStyle, P::BorderTopColor],
        "border-right" => &[P::BorderRightWidth, P::BorderRightStyle, P::BorderRightColor],
        "border-bottom" => &[P::BorderBottomWidth, P::BorderBottomStyle, P::BorderBottomColor],
        "border-left" => &[P::BorderLeftWidth, P::BorderLeftStyle, P::BorderLeftColor],
        "font" => {
            &[P::Italic, P::SmallCaps, P::FontWeight, P::FontSize, P::LineHeight, P::FontFamily]
        }
        "list-style" => &[P::ListStyle, P::ListInside],
        "background" => &[
            P::BackgroundColor,
            P::BackgroundImage,
            P::BackgroundRepeat,
            P::BackgroundPosition,
            P::BackgroundSize,
        ],
        name => single(name),
    }
}

/// The property of a name that stands for one.
fn single(name: &str) -> &'static [Property] {
    use Property as P;
    /// The names of all, with what they are.
    const NAMES: &[(&str, &[Property])] = &[
        ("color", &[P::Color]),
        ("font-family", &[P::FontFamily]),
        ("font-size", &[P::FontSize]),
        ("font-weight", &[P::FontWeight]),
        ("font-style", &[P::Italic]),
        ("font-variant", &[P::SmallCaps]),
        ("font-variant-caps", &[P::SmallCaps]),
        ("line-height", &[P::LineHeight]),
        ("letter-spacing", &[P::LetterSpacing]),
        ("word-spacing", &[P::WordSpacing]),
        ("text-align", &[P::TextAlign]),
        ("text-indent", &[P::TextIndent]),
        ("text-transform", &[P::TextTransform]),
        ("white-space", &[P::WhiteSpace]),
        ("word-wrap", &[P::BreakLong]),
        ("overflow-wrap", &[P::BreakLong]),
        ("word-break", &[P::BreakAll]),
        ("direction", &[P::Direction]),
        ("list-style-type", &[P::ListStyle]),
        ("list-style-position", &[P::ListInside]),
        ("visibility", &[P::Visible]),
        ("border-collapse", &[P::BorderCollapse]),
        ("border-spacing", &[P::BorderSpacing]),
        ("caption-side", &[P::CaptionSide]),
        ("orphans", &[P::Orphans]),
        ("widows", &[P::Widows]),
        ("quotes", &[P::Quotes]),
        ("text-decoration", &[P::TextDecoration]),
        ("text-decoration-line", &[P::TextDecoration]),
        ("vertical-align", &[P::VerticalAlign]),
        ("content", &[P::Content]),
        ("display", &[P::Display]),
        ("position", &[P::Position]),
        ("float", &[P::Float]),
        ("clear", &[P::Clear]),
        ("margin-top", &[P::MarginTop]),
        ("margin-right", &[P::MarginRight]),
        ("margin-bottom", &[P::MarginBottom]),
        ("margin-left", &[P::MarginLeft]),
        ("padding-top", &[P::PaddingTop]),
        ("padding-right", &[P::PaddingRight]),
        ("padding-bottom", &[P::PaddingBottom]),
        ("padding-left", &[P::PaddingLeft]),
        ("border-top-width", &[P::BorderTopWidth]),
        ("border-right-width", &[P::BorderRightWidth]),
        ("border-bottom-width", &[P::BorderBottomWidth]),
        ("border-left-width", &[P::BorderLeftWidth]),
        ("border-top-style", &[P::BorderTopStyle]),
        ("border-right-style", &[P::BorderRightStyle]),
        ("border-bottom-style", &[P::BorderBottomStyle]),
        ("border-left-style", &[P::BorderLeftStyle]),
        ("border-top-color", &[P::BorderTopColor]),
        ("border-right-color", &[P::BorderRightColor]),
        ("border-bottom-color", &[P::BorderBottomColor]),
        ("border-left-color", &[P::BorderLeftColor]),
        ("width", &[P::Width]),
        ("height", &[P::Height]),
        ("min-width", &[P::MinWidth]),
        ("min-height", &[P::MinHeight]),
        ("max-width", &[P::MaxWidth]),
        ("max-height", &[P::MaxHeight]),
        ("box-sizing", &[P::BorderBox]),
        ("-webkit-box-sizing", &[P::BorderBox]),
        ("background-color", &[P::BackgroundColor]),
        ("background-image", &[P::BackgroundImage]),
        ("background-repeat", &[P::BackgroundRepeat]),
        ("background-position", &[P::BackgroundPosition]),
        ("background-size", &[P::BackgroundSize]),
        ("overflow", &[P::Clipped]),
        ("page-break-before", &[P::BreakBefore]),
        ("break-before", &[P::BreakBefore]),
        ("page-break-after", &[P::BreakAfter]),
        ("break-after", &[P::BreakAfter]),
        ("page-break-inside", &[P::BreakInside]),
        ("break-inside", &[P::BreakInside]),
        ("top", &[P::Top]),
        ("right", &[P::Right]),
        ("bottom", &[P::Bottom]),
        ("left", &[P::Left]),
        ("z-index", &[P::ZIndex]),
        ("transform", &[P::Transform]),
        ("-webkit-transform", &[P::Transform]),
        ("transform-origin", &[P::TransformOrigin]),
        ("-webkit-transform-origin", &[P::TransformOrigin]),
        ("table-layout", &[P::FixedTable]),
    ];
    NAMES.iter().find(|entry| entry.0 == name).map_or(&[], |entry| entry.1)
}

/// One to four values: for all sides; upright and across; above, across, below; or from the top on clockwise.
fn four<'v, T: Copy>(
    words: &mut Words<'v>,
    sets: &mut Vec<Set>,
    sides: Four<T>,
    read: impl Fn(&mut Words<'v>) -> Option<T>,
) -> Option<()> {
    let top = read(words)?;
    let right = read(words).unwrap_or(top);
    let bottom = read(words).unwrap_or(top);
    let left = read(words).unwrap_or(right);
    sets.extend(sides.into_iter().zip([top, right, bottom, left]).map(|(set, value)| set(value)));
    Some(())
}

/// A border's width, style and colour in any order; what is not said is as at first.
fn border(words: &mut Words<'_>, sets: &mut Vec<Set>, sides: &[usize]) -> Option<()> {
    let (mut width, mut style, mut colour) = (None, None, None);
    while !words.is_done() {
        if let (None, Some(read)) = (width, border_width(words)) {
            width = Some(read);
        } else if let (None, Some(read)) = (style, border_style(words)) {
            style = Some(read);
        } else if let (None, Some(read)) = (colour, words.paint()) {
            colour = Some(read);
        } else {
            return None;
        }
    }
    if (width, style, colour) == (None, None, None) {
        return None;
    }
    for side in sides {
        sets.push(WIDTHS.get(*side)?(width.unwrap_or(Length { number: MEDIUM, unit: Unit::Px })));
        sets.push(STYLES.get(*side)?(style.unwrap_or(BorderStyle::None)));
        sets.push(COLOURS.get(*side)?(colour.unwrap_or(Paint::Text)));
    }
    Some(())
}

/// `italic small-caps bold 12px/1.5 Name, serif`: the size and the names must be there.
fn font(words: &mut Words<'_>, sets: &mut Vec<Set>) -> Option<()> {
    let (mut italic, mut capitals, mut weight) = (None, None, None);
    let size = loop {
        if words.one_of(&[("normal", ())]).is_some() {
            continue;
        }
        if let (None, Some(read)) = (italic, font_style(words)) {
            italic = Some(read);
        } else if let (None, Some(read)) = (capitals, small_capitals(words)) {
            capitals = Some(read);
        } else if let (None, Some(read)) = (weight, font_weight(words)) {
            weight = Some(read);
        } else {
            break font_size(words)?;
        }
    };
    let height = if words.skip('/') { line_height(words)? } else { WrittenHeight::Normal };
    sets.extend([
        Set::Italic(italic.unwrap_or(false)),
        Set::SmallCaps(capitals.unwrap_or(false)),
        Set::FontWeight(weight.unwrap_or(FontWeight::Is(400))),
        Set::FontSize(size),
        Set::LineHeight(height),
        Set::FontFamily(families(words)?),
    ]);
    Some(())
}

fn list(words: &mut Words<'_>, sets: &mut Vec<Set>) -> Option<()> {
    let (mut style, mut inside) = (None, None);
    while !words.is_done() {
        if let (None, Some(read)) = (style, list_style(words)) {
            style = Some(read);
        } else if let (None, Some(read)) =
            (inside, words.one_of(&[("inside", true), ("outside", false)]))
        {
            inside = Some(read);
        } else {
            // A picture for a mark: it is not shown, and the mark is.
            words.address()?;
        }
    }
    sets.push(Set::ListStyle(style.unwrap_or(ListStyle::Disc)));
    sets.push(Set::ListInside(inside.unwrap_or(false)));
    Some(())
}

fn background(words: &mut Words<'_>, sets: &mut Vec<Set>) -> Option<()> {
    let (mut colour, mut image, mut repeats, mut position, mut size) =
        (None, None, None, None, None);
    while !words.is_done() {
        if let (None, Some(read)) = (colour, words.paint()) {
            colour = Some(read);
        } else if let (None, Some(read)) = (&image, picture(words)) {
            image = Some(read);
        } else if let (None, Some(read)) = (repeats, repeat(words)) {
            repeats = Some(read);
        } else if let (None, Some(read)) = (position, place(words)) {
            position = Some(read);
            if words.skip('/') {
                size = Some(background_size(words)?);
            }
        } else {
            // It is fastened to the page or to the text: on a page that is the same.
            words.one_of(&[("scroll", ()), ("fixed", ()), ("local", ())])?;
        }
    }
    sets.extend([
        Set::BackgroundColor(colour.unwrap_or(Paint::Is(Colour::CLEAR))),
        Set::BackgroundImage(image.flatten()),
        Set::BackgroundRepeat(repeats.unwrap_or((true, true))),
        Set::BackgroundPosition(position.unwrap_or((Written::Percent(0.0), Written::Percent(0.0)))),
        Set::BackgroundSize(size.unwrap_or(BackgroundSize::Is(Written::Auto, Written::Auto))),
    ]);
    Some(())
}
