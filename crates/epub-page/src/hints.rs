//! What HTML's own attributes say of how an element looks (HTML §15.3): each counts as a rule before all of the book's.

use mainsheet_css::{
    Align, BorderStyle, Clear, Direction, Float, FontSize, Length, ListStyle, Paint, Set,
    TextAlign, Unit, WhiteSpace, Written, colour,
};
use mainsheet_epub_syntax::{NodeId, Tree};

/// What a table says for all of its cells.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Cells {
    /// Whether each has a line around it.
    has_border: bool,
    /// The room within each, in pixels.
    padding: Option<f64>,
}

impl Cells {
    pub(crate) fn of(tree: &Tree, table: NodeId) -> Self {
        let has_border =
            tree.attribute(table, "border").is_some_and(|border| border_of(border) > 0.0);
        let padding = tree.attribute(table, "cellpadding").and_then(whole);
        Self { has_border, padding }
    }
}

fn px(number: f64) -> Length {
    Length { number, unit: Unit::Px }
}

/// The digits that a value begins with, and what is behind them.
fn number(value: &str) -> Option<(f64, &str)> {
    let value = value.trim_ascii_start();
    let value = value.strip_prefix('+').unwrap_or(value);
    let end = value.find(|c: char| !c.is_ascii_digit()).unwrap_or(value.len());
    let (digits, rest) = value.split_at_checked(end)?;
    // A point and more digits: only a number that has one is read again.
    let more = rest.strip_prefix('.').map_or(0, |rest| {
        rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len()).saturating_add(1)
    });
    let (text, rest) = value.split_at_checked(digits.len().saturating_add(more))?;
    if digits.is_empty() {
        return None;
    }
    let number =
        text.trim_end_matches('.').parse::<f64>().ok().filter(|number| number.is_finite())?;
    Some((number, rest))
}

/// A whole number of pixels.
fn whole(value: &str) -> Option<f64> {
    number(value).map(|(number, _)| number.trunc())
}

/// A size in pixels, or in percent if that stands right behind it.
fn size(value: &str) -> Option<Written> {
    let (number, rest) = number(value)?;
    Some(if rest.starts_with('%') { Written::Percent(number) } else { Written::Length(px(number)) })
}

/// How wide a border is: what is no number says that there is one.
fn border_of(value: &str) -> f64 {
    whole(value).unwrap_or(1.0)
}

fn borders(width: f64, style: BorderStyle, out: &mut Vec<Set>) {
    out.extend([
        Set::BorderTopWidth(px(width)),
        Set::BorderRightWidth(px(width)),
        Set::BorderBottomWidth(px(width)),
        Set::BorderLeftWidth(px(width)),
        Set::BorderTopStyle(style),
        Set::BorderRightStyle(style),
        Set::BorderBottomStyle(style),
        Set::BorderLeftStyle(style),
    ]);
}

/// What an element's attributes say. `cells` is what the table says that it is in.
pub(crate) fn hints(tree: &Tree, node: NodeId, name: &str, cells: Cells, out: &mut Vec<Set>) {
    out.clear();
    if matches!(name, "td" | "th") {
        if cells.has_border {
            borders(1.0, BorderStyle::Inset, out);
        }
        if let Some(padding) = cells.padding {
            let padding = Written::Length(px(padding));
            out.extend([
                Set::PaddingTop(padding),
                Set::PaddingRight(padding),
                Set::PaddingBottom(padding),
                Set::PaddingLeft(padding),
            ]);
        }
    }
    if name == "svg" && !tree.attributes(node).any(|(name, _)| matches!(name, "width" | "height")) {
        // A drawing that does not say how large it is fills its room.
        out.push(Set::Width(Written::Percent(100.0)));
    }
    for (attribute, value) in tree.attributes(node) {
        let value = value.trim_ascii();
        let word = || value.to_ascii_lowercase();
        match attribute {
            "dir" => match word().as_str() {
                "ltr" => out.push(Set::Direction(Direction::Ltr)),
                "rtl" => out.push(Set::Direction(Direction::Rtl)),
                _ => {}
            },
            "align" => align(name, &word(), out),
            "valign" if is_of_table(name) => out.extend(match word().as_str() {
                "top" => Some(Set::VerticalAlign(Align::Top)),
                "middle" => Some(Set::VerticalAlign(Align::Middle)),
                "bottom" => Some(Set::VerticalAlign(Align::Bottom)),
                "baseline" => Some(Set::VerticalAlign(Align::Baseline)),
                _ => None,
            }),
            "bgcolor" if name == "body" || name == "table" || is_of_table(name) => {
                out.extend(colour(value).map(|colour| Set::BackgroundColor(Paint::Is(colour))));
            }
            "text" if name == "body" => out.extend(colour(value).map(Set::Color)),
            "width" | "height" => sides(name, attribute == "width", value, out),
            "nowrap" if matches!(name, "td" | "th") => {
                out.push(Set::WhiteSpace(WhiteSpace::Nowrap));
            }
            "clear" if name == "br" => out.extend(match word().as_str() {
                "left" => Some(Set::Clear(Clear::Left)),
                "right" => Some(Set::Clear(Clear::Right)),
                "all" | "both" => Some(Set::Clear(Clear::Both)),
                _ => None,
            }),
            "border" => border(name, value, out),
            "cellspacing" if name == "table" => {
                out.extend(whole(value).map(|space| Set::BorderSpacing((px(space), px(space)))));
            }
            "hspace" | "vspace" if name == "img" => around(attribute == "hspace", value, out),
            "type" if matches!(name, "ol" | "ul" | "li") => {
                out.extend(kind(value).map(Set::ListStyle));
            }
            "color" if matches!(name, "font" | "hr") => out.extend(colour(value).map(Set::Color)),
            "size" if name == "font" => out.extend(letters(value).map(Set::FontSize)),
            "size" if name == "hr" => out.extend(size(value).map(Set::Height)),
            "noshade" if name == "hr" => borders(1.0, BorderStyle::Solid, out),
            _ => {}
        }
    }
}

fn is_of_table(name: &str) -> bool {
    matches!(name, "tr" | "td" | "th" | "thead" | "tbody" | "tfoot" | "col" | "colgroup")
}

fn align(name: &str, word: &str, out: &mut Vec<Set>) {
    match (name, word) {
        ("img" | "table", "left") => out.push(Set::Float(Float::Left)),
        ("img" | "table", "right") => out.push(Set::Float(Float::Right)),
        ("table" | "hr", "center") => {
            out.extend([Set::MarginLeft(Written::Auto), Set::MarginRight(Written::Auto)]);
        }
        ("hr", "left") => {
            out.extend([
                Set::MarginLeft(Written::Length(px(0.0))),
                Set::MarginRight(Written::Auto),
            ]);
        }
        ("hr", "right") => {
            out.extend([
                Set::MarginLeft(Written::Auto),
                Set::MarginRight(Written::Length(px(0.0))),
            ]);
        }
        ("img", "top") => out.push(Set::VerticalAlign(Align::Top)),
        ("img", "middle" | "center") => out.push(Set::VerticalAlign(Align::Middle)),
        ("caption", "bottom") => out.push(Set::CaptionSide(mainsheet_css::CaptionSide::Bottom)),
        ("img" | "table" | "hr" | "caption", _) => {}
        (_, "left") => out.push(Set::TextAlign(TextAlign::Left)),
        (_, "right") => out.push(Set::TextAlign(TextAlign::Right)),
        ("div" | "td" | "th" | "tr" | "tbody" | "thead" | "tfoot", "center" | "middle") => {
            out.push(Set::TextAlign(TextAlign::CenterAll));
        }
        (_, "center" | "middle") => out.push(Set::TextAlign(TextAlign::Center)),
        (_, "justify") => out.push(Set::TextAlign(TextAlign::Justify)),
        _ => {}
    }
}

fn sides(name: &str, is_width: bool, value: &str, out: &mut Vec<Set>) {
    let has = match name {
        "table" | "td" | "th" | "img" | "svg" | "object" | "video" => true,
        "hr" | "col" | "colgroup" => is_width,
        "tr" | "thead" | "tbody" | "tfoot" => !is_width,
        _ => false,
    };
    // Nothing is no width: but a picture may say so.
    let is_none = |size: &Written| matches!(size, Written::Percent(number) | Written::Length(Length { number, .. }) if *number == 0.0);
    let Some(size) = size(value).filter(|size| has && (name == "img" || !is_none(size))) else {
        return;
    };
    out.push(if is_width { Set::Width(size) } else { Set::Height(size) });
}

fn border(name: &str, value: &str, out: &mut Vec<Set>) {
    match name {
        "table" => {
            let width = border_of(value);
            if width > 0.0 {
                borders(width, BorderStyle::Outset, out);
            }
        }
        "img" => {
            if let Some(width) = whole(value).filter(|width| *width > 0.0) {
                borders(width, BorderStyle::Solid, out);
            }
        }
        _ => {}
    }
}

fn around(is_across: bool, value: &str, out: &mut Vec<Set>) {
    let Some(size) = size(value) else { return };
    out.extend(if is_across {
        [Set::MarginLeft(size), Set::MarginRight(size)]
    } else {
        [Set::MarginTop(size), Set::MarginBottom(size)]
    });
}

/// How a list is counted: here capitals are told from small letters.
fn kind(value: &str) -> Option<ListStyle> {
    match value {
        "1" => Some(ListStyle::Decimal),
        "a" => Some(ListStyle::LowerAlpha),
        "A" => Some(ListStyle::UpperAlpha),
        "i" => Some(ListStyle::LowerRoman),
        "I" => Some(ListStyle::UpperRoman),
        _ => match value.to_ascii_lowercase().as_str() {
            "none" => Some(ListStyle::None),
            "disc" => Some(ListStyle::Disc),
            "circle" => Some(ListStyle::Circle),
            "square" => Some(ListStyle::Square),
            _ => None,
        },
    }
}

/// The size of letters in seven steps, of which the third is the common one; with a sign it goes from there.
fn letters(value: &str) -> Option<FontSize> {
    let (sign, digits) = match value.strip_prefix('-') {
        Some(digits) => (-1.0, digits),
        None => (if value.starts_with('+') { 1.0 } else { 0.0 }, value),
    };
    let number = whole(digits)?;
    let step = if sign == 0.0 { number } else { 3.0 + sign * number };
    // The names from `x-small` to `xxx-large`, of letters of 16 pixels.
    let pixels = match step {
        ..2.0 => 10.0,
        ..3.0 => 13.0,
        ..4.0 => 16.0,
        ..5.0 => 18.0,
        ..6.0 => 24.0,
        ..7.0 => 32.0,
        _ => 48.0,
    };
    Some(FontSize::Named(pixels / 16.0))
}
