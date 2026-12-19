//! Simple-font encodings and glyph names (ISO 32000-2 §9.6.5, Annex D): which glyph a one-byte
//! code selects, by name, and what Unicode value a glyph name stands for.

use crate::tables;

/// A predefined encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base {
    Standard,
    /// CFF's predefined encoding 1.
    Expert,
    WinAnsi,
    MacRoman,
    MacExpert,
    /// The built-in encoding of the Symbol font.
    Symbol,
    /// The built-in encoding of the `ZapfDingbats` font.
    ZapfDingbats,
}

impl Base {
    /// The encoding a PDF `/Encoding` or `/BaseEncoding` name selects.
    #[must_use]
    pub fn named(name: &[u8]) -> Option<Self> {
        match name {
            b"StandardEncoding" => Some(Self::Standard),
            b"WinAnsiEncoding" => Some(Self::WinAnsi),
            b"MacRomanEncoding" => Some(Self::MacRoman),
            b"MacExpertEncoding" => Some(Self::MacExpert),
            _ => None,
        }
    }

    fn table(self) -> &'static [&'static str; 256] {
        match self {
            Self::Standard => &tables::STANDARD,
            Self::Expert => &tables::EXPERT,
            Self::WinAnsi => &tables::WIN_ANSI,
            Self::MacRoman => &tables::MAC_ROMAN,
            Self::MacExpert => &tables::MAC_EXPERT,
            Self::Symbol => &tables::SYMBOL,
            Self::ZapfDingbats => &tables::ZAPF_DINGBATS,
        }
    }

    /// The glyph name `code` selects; `None` for a code the encoding leaves undefined.
    #[must_use]
    pub fn glyph(self, code: u8) -> Option<&'static str> {
        self.table().get(usize::from(code)).copied().filter(|n| !n.is_empty())
    }

    /// The code that selects glyph `name` in this encoding, if any.
    #[must_use]
    pub fn code_of(self, name: &str) -> Option<u8> {
        let index = self.table().iter().position(|n| *n == name)?;
        u8::try_from(index).ok()
    }
}

/// The Unicode value glyph `name` stands for, by the Adobe Glyph List specification: a name in
/// the list, or `uniXXXX`, or `uXXXX` to `uXXXXXX`. A suffix after a full stop (`a.sc`) is
/// ignored, and of a ligature's parts (`f_i`) the first is taken.
#[must_use]
pub fn unicode(name: &str) -> Option<u32> {
    let base = name.split('.').next().unwrap_or(name);
    let first = base.split('_').next().unwrap_or(base);
    if let Ok(i) = tables::AGL.binary_search_by(|(n, _)| (*n).cmp(first)) {
        return tables::AGL.get(i).map(|&(_, u)| u);
    }
    let hex = |digits: &str| -> Option<u32> {
        if !digits.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase()) {
            return None;
        }
        u32::from_str_radix(digits, 16)
            .ok()
            .filter(|&u| !(0xD800..=0xDFFF).contains(&u) && u <= 0x10_FFFF)
    };
    if let Some(digits) = first.strip_prefix("uni") {
        return (digits.len() == 4).then(|| hex(digits)).flatten();
    }
    if let Some(digits) = first.strip_prefix('u') {
        return (4..=6).contains(&digits.len()).then(|| hex(digits)).flatten();
    }
    None
}
