//! What stands before the items of a list, and the marks of quotations.

use mainsheet_css::ListStyle;

/// An item's number as its list writes it, without what follows; a mark for lists that do not count.
pub(crate) fn number(style: ListStyle, number: i32) -> String {
    let letters = |first: char, count: u32| letters(number, first, count);
    let written = match style {
        ListStyle::None => return String::new(),
        ListStyle::Disc => return "\u{2022}".to_owned(),
        ListStyle::Circle => return "\u{25E6}".to_owned(),
        ListStyle::Square => return "\u{25AA}".to_owned(),
        ListStyle::Decimal => None,
        ListStyle::DecimalLeadingZero => Some(number)
            .filter(|number| (0..10).contains(number))
            .map(|number| format!("0{number}")),
        ListStyle::LowerRoman => roman(number).map(|roman| roman.to_ascii_lowercase()),
        ListStyle::UpperRoman => roman(number),
        ListStyle::LowerAlpha => letters('a', 26),
        ListStyle::UpperAlpha => letters('A', 26),
        ListStyle::LowerGreek => letters('\u{3B1}', 24),
    };
    // What cannot be written so has figures.
    written.unwrap_or_else(|| number.to_string())
}

/// `a` to `z`, then `aa`, `ab` and so on.
fn letters(number: i32, first: char, count: u32) -> Option<String> {
    let mut rest = u32::try_from(number).ok().filter(|number| *number > 0)?;
    let mut out = Vec::new();
    while rest > 0 {
        rest = rest.wrapping_sub(1);
        let letter = rest.checked_rem(count)?;
        // In Greek there are two of the letter s, and only one counts.
        let letter =
            if first == '\u{3B1}' && letter >= 17 { letter.saturating_add(1) } else { letter };
        out.push(char::from_u32(u32::from(first).saturating_add(letter))?);
        rest = rest.checked_div(count)?;
    }
    Some(out.iter().rev().collect())
}

fn roman(number: i32) -> Option<String> {
    /// The signs and what they count, the largest first.
    const SIGNS: [(i32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    // Above 3,999 there are no signs that all know.
    let mut rest = Some(number).filter(|number| (1..4000).contains(number))?;
    let mut out = String::new();
    for (value, sign) in SIGNS {
        while rest >= value {
            rest = rest.saturating_sub(value);
            out.push_str(sign);
        }
    }
    Some(out)
}

/// The marks that a language puts around a quotation, and around one within (Unicode's CLDR, for those of most books).
pub(crate) fn quotes(language: &str) -> [(&'static str, &'static str); 2] {
    let language = language.split('-').next().unwrap_or_default().to_ascii_lowercase();
    match language.as_str() {
        "de" | "cs" | "sk" | "sl" | "is" | "bg" | "lt" => [("„", "“"), ("‚", "‘")],
        "pl" | "hu" | "ro" | "hr" => [("„", "”"), ("«", "»")],
        "fr" | "it" | "es" | "pt" | "ca" | "el" => [("«", "»"), ("“", "”")],
        "ru" | "uk" | "be" => [("«", "»"), ("„", "“")],
        "no" | "nb" | "nn" => [("«", "»"), ("‘", "’")],
        "da" | "sv" | "fi" | "he" => [("”", "”"), ("’", "’")],
        "ja" | "zh" => [("「", "」"), ("『", "』")],
        _ => [("“", "”"), ("‘", "’")],
    }
}
