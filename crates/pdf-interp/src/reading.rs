//! What the fonts of a PDF say of their letters: which they are, and how high. The page's content is run as it is to draw it, but
//! nothing is painted (`Interp::reading`); letters become words and lines in `mainsheet-text`.

use std::collections::BTreeMap;

use mainsheet_cmap::ToUnicode;
use mainsheet_font::encoding::{self, Base};
use mainsheet_pdf_syntax::{Dict, Document, Object};
use mainsheet_text::apart;

/// What a font's letters reach above and below the line, in parts of its size, where it does not say.
const USUAL_REACH: (f64, f64) = (-0.2, 0.8);

/// What a font's codes say, and how high its letters are.
#[derive(Debug)]
pub(crate) struct Meaning {
    said: ToUnicode,
    /// For a font of one-byte codes, what each stands for by its glyph's name.
    named: Vec<Vec<char>>,
    /// The lowest and highest its letters reach, in parts of its size.
    pub(crate) reach: (f64, f64),
    /// How large its letters are, in parts of its size: 1 but for a Type 3 font, whose matrix may say
    /// anything.
    pub(crate) scale: f64,
}

impl Meaning {
    /// What `font` says of itself; `own` names the glyph its program has for a code.
    pub(crate) fn of(
        doc: &Document<'_>,
        font: &Dict,
        (base, differences): &(Option<Base>, BTreeMap<u8, Vec<u8>>),
        own: impl Fn(u8) -> Option<Vec<u8>>,
    ) -> Self {
        let said = font.get(b"ToUnicode").and_then(|t| doc.resolve(t).ok());
        let said = match &said {
            Some(Object::Stream(s)) => ToUnicode::parse(&doc.stream_data(s).data),
            // The codes are characters (`Identity-H`).
            Some(named) if named.as_name().is_some() => ToUnicode::identity(),
            _ => ToUnicode::default(),
        };
        let simple = font.name(b"Subtype") != Some(b"Type0");
        let named = (0..=255u8)
            .filter(|_| simple)
            .map(|code| {
                let name = differences.get(&code).cloned();
                let of_base = |b: Base| b.glyph(code).map(|n| n.as_bytes().to_vec());
                let name = name.or_else(|| base.and_then(of_base)).or_else(|| own(code));
                name.or_else(|| of_base(Base::WinAnsi)).map_or_default(|n| spelled(&n))
            })
            .collect();
        let own_matrix = (font.name(b"Subtype") == Some(b"Type3")).then(|| drawn_reach(doc, font));
        let (reach, scale) = match own_matrix.flatten() {
            Some((low, high)) => ((low, high), high - low),
            None => (reach(doc, font), 1.0),
        };
        Self { said, named, reach, scale }
    }

    /// The letters `code` stands for: U+FFFD if nobody knows.
    /// `usual` guesses for a font that is not in the document.
    pub(crate) fn letters(&self, code: u32, usual: impl Fn(u32) -> Option<u32>) -> Vec<char> {
        let said = self.said.letters(code);
        let letters = said
            .filter(|l| l.iter().all(|c| !c.is_control()))
            .or_else(|| usize::try_from(code).ok().and_then(|c| self.named.get(c)).cloned());
        let letters = letters.or_else(|| Some(vec![char::from_u32(usual(code)?)?]));
        let letters = letters.filter(|l| !l.is_empty());
        let unknown = || vec![char::REPLACEMENT_CHARACTER];
        letters.unwrap_or_else(unknown).into_iter().flat_map(apart).collect()
    }
}

/// The letters a glyph's name stands for: `f_i` is two (the Adobe Glyph List's rules).
fn spelled(name: &[u8]) -> Vec<char> {
    let name = String::from_utf8_lossy(name);
    let base = name.split('.').next().unwrap_or_default();
    base.split('_').filter_map(encoding::unicode).filter_map(char::from_u32).collect()
}

/// How far below and above the line the glyphs of the Type 3 font `font` reach: its box through its matrix.
fn drawn_reach(doc: &Document<'_>, font: &Dict) -> Option<(f64, f64)> {
    let numbers = |key: &[u8]| -> Option<Vec<f64>> {
        let array = doc.resolve(font.get(key)?).ok()?;
        array.as_array()?.iter().map(Object::as_number).collect()
    };
    let (area, matrix) = (numbers(b"FontBBox")?, numbers(b"FontMatrix")?);
    let [_, y0, _, y1] = <[f64; 4]>::try_from(area).ok()?;
    let [_, _, _, up, _, _] = <[f64; 6]>::try_from(matrix).ok()?;
    let (low, high) = ((y0 * up).min(y1 * up), (y0 * up).max(y1 * up));
    (high - low > 0.0 && (high - low).is_finite()).then_some((low, high))
}

/// How far below and above the line the letters of `font` reach, in parts of its size.
fn reach(doc: &Document<'_>, font: &Dict) -> (f64, f64) {
    let resolved = |o: &Object| doc.resolve(o).ok();
    let get = |dict: &Dict, key: &[u8]| dict.get(key).and_then(resolved);
    let own = if font.name(b"Subtype") == Some(b"Type0") {
        let below = get(font, b"DescendantFonts");
        let first = below.as_ref().and_then(Object::as_array).and_then(<[Object]>::first).cloned();
        first.and_then(|f| resolved(&f))
    } else {
        Some(Object::Dict(font.clone()))
    };
    let descriptor = own.as_ref().and_then(Object::as_dict).and_then(|d| get(d, b"FontDescriptor"));
    let number = |key: &[u8]| get(descriptor.as_ref()?.as_dict()?, key)?.as_number();
    let (low, high) = USUAL_REACH;
    // Some writers have the sign wrong, and some say 0.
    let sound = |v: Option<f64>, usual: f64| {
        let v = v.map(|v| v.abs() / 1000.0).filter(|v| (0.1..=1.5).contains(v));
        v.unwrap_or(usual)
    };
    (-sound(number(b"Descent"), -low), sound(number(b"Ascent"), high))
}
