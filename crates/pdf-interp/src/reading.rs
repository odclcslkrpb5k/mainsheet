//! Reading a page: what its text says and where each letter stands, for selecting and searching. The
//! page's content is run as it is to draw it, but nothing is painted (`Interp::reading`).
//!
//! A PDF says where glyphs go, not what the words and lines are. Letters are kept in the order they are
//! shown, which is nearly always the order they are read in, and a space or a line's end is put between
//! two of them where the distance says so.

use std::collections::BTreeMap;

use mainsheet_cmap::ToUnicode;
use mainsheet_font::encoding::{self, Base};
use mainsheet_pdf_syntax::{Dict, Document, Object};
use mainsheet_raster::Point;

/// Letters kept of one page: a dense one has some ten thousand.
const MAX_LETTERS: usize = 1 << 18;

/// The gap between two letters that makes a space, in parts of the letters' size. (A space is a quarter
/// or more in nearly every font; letters set wide apart are closer than this.)
const SPACE: f64 = 0.15;

/// How far letters may overlap in one word: kerning, and accents set over their letter.
const OVERLAP: f64 = 0.5;

/// How far off the line a letter may stand and still be on it: an index or an exponent.
const OFF_LINE: f64 = 0.5;

/// How far apart two of the same letter are that are one, shown twice to look bold.
const TWICE: f64 = 0.15;

/// How far back a letter shown twice is looked for: a line's length, and a bound on the work.
const LINE_LETTERS: usize = 256;

/// Two directions are one if the cosine of the angle between them is at least this: about 8 degrees.
const SAME_WAY: f64 = 0.99;

/// What a font's letters reach above and below the line, in parts of its size, where it does not say.
const USUAL_REACH: (f64, f64) = (-0.2, 0.8);

/// A letter of a page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Letter {
    pub(crate) says: char,
    /// Where it stands on its line, and how far it goes along it, in points as shown.
    pub(crate) at: Point,
    pub(crate) along: Point,
    /// Its lowest and its highest place, straight below and above `at`.
    pub(crate) low: Point,
    pub(crate) high: Point,
    /// The font's size as shown, which `low` and `high` need not agree with.
    pub(crate) size: f64,
}

impl Letter {
    /// Its corners, around.
    pub(crate) fn corners(&self) -> [Point; 4] {
        let Self { along, low, high, .. } = *self;
        [low, low + along, high + along, high]
    }
}

/// The letters of a page as they are met.
#[derive(Debug, Default)]
pub(crate) struct Reader {
    pub(crate) letters: Vec<Letter>,
    /// Which way the line goes: of length 1.
    way: Option<Point>,
    /// The last glyph that was kept, with the last of its letters; spaces that were put in do not count.
    last: Option<Letter>,
    /// Where the line that is being read begins in `letters`.
    line: usize,
}

/// What lies between two glyphs.
enum Gap {
    None,
    /// So wide, in parts of the letters' size.
    Space(f64),
    Line,
}

impl Reader {
    /// A glyph that says `letters`, placed as `glyph` (whose letter does not matter).
    pub(crate) fn glyph(&mut self, letters: &[char], glyph: Letter) {
        let finite = glyph.corners().iter().all(|p| p.is_finite()) && glyph.size.is_finite();
        if !finite || self.letters.len().saturating_add(letters.len()) >= MAX_LETTERS {
            return;
        }
        let way = glyph.along.with_length(1.0).or(self.way).unwrap_or(Point::new(1.0, 0.0));
        let blank = letters.iter().all(|c| c.is_whitespace());
        let from_right = blank || letters.first().is_some_and(|c| is_from_right(*c));
        let from_right =
            from_right && self.letters.iter().rev().take(2).any(|l| is_from_right(l.says));
        match self.gap(&glyph, way, from_right) {
            Gap::None => {}
            _ if blank && self.letters.is_empty() => {}
            // Shown before, on this line: the second time only made it bold.
            Gap::Line if self.is_repeated(letters, &glyph) => return,
            Gap::Space(ems) => {
                let close = self.last.is_some_and(|l| is_ideograph(l.says)) && ems < 1.0;
                let close = close && letters.first().is_some_and(|c| is_ideograph(*c));
                if !blank && !close && !self.ends_blank() {
                    self.put(' ', &glyph);
                }
            }
            Gap::Line => {
                self.put('\n', &glyph);
                self.end_line();
            }
        }
        // The glyph's letters share its width.
        let share = 1.0 / f64::from(u32::try_from(letters.len().max(1)).unwrap_or(1));
        let step = glyph.along * share;
        let mut next = Letter { along: step, ..glyph };
        for &letter in letters {
            self.letters.push(Letter { says: letter, ..next });
            next =
                Letter { at: next.at + step, low: next.low + step, high: next.high + step, ..next };
        }
        self.way = Some(way);
        self.last = Some(Letter { says: letters.last().copied().unwrap_or(' '), ..glyph });
    }

    /// The letters, once the page has been read.
    pub(crate) fn finish(mut self) -> Vec<Letter> {
        self.end_line();
        self.letters
    }

    /// Puts what is written from the right in the order it is read in: many writers place such letters from
    /// the left, as they would any others, and some from the right.
    fn end_line(&mut self) {
        let line = self.letters.get_mut(self.line..).unwrap_or_default();
        let mut rest = line;
        while let Some(start) = rest.iter().position(|l| is_from_right(l.says)) {
            let (_, run) = rest.split_at_mut_checked(start).unwrap_or_default();
            let length = run.iter().position(|l| !is_from_right(l.says) && !l.says.is_whitespace());
            let (run, after) =
                run.split_at_mut_checked(length.unwrap_or(run.len())).unwrap_or_default();
            // Without the blanks at its end.
            let end =
                run.iter().rposition(|l| is_from_right(l.says)).map_or(0, |i| i.saturating_add(1));
            let words = run.get_mut(..end).unwrap_or_default();
            if let (Some(first), Some(last), Some(way)) = (words.first(), words.last(), self.way)
                && (last.at - first.at).dot(way) > 0.0
            {
                words.reverse();
            }
            rest = after;
        }
        self.line = self.letters.len();
    }

    /// Puts a space or a line's end after the last glyph; a space reaches to `next`.
    fn put(&mut self, letter: char, next: &Letter) {
        let Some(last) = self.last else { return };
        let end = |p: Point| p + last.along;
        let along = if letter == ' ' { next.at - end(last.at) } else { Point::new(0.0, 0.0) };
        // Straight on, whatever an index's height is.
        let way = self.way.unwrap_or(along);
        let along = way * along.dot(way);
        let (at, low, high) = (end(last.at), end(last.low), end(last.high));
        self.letters.push(Letter { says: letter, at, along, low, high, size: last.size });
    }

    fn ends_blank(&self) -> bool {
        self.letters.last().is_none_or(|l| l.says.is_whitespace())
    }

    fn gap(&self, glyph: &Letter, way: Point, from_right: bool) -> Gap {
        let (Some(last), Some(line)) = (self.last, self.way) else { return Gap::None };
        let size = last.size.max(glyph.size);
        let away = glyph.at - (last.at + last.along);
        let (on, off) = (away.dot(line), away.cross(line));
        // From its other end to where the last begins, for what is placed from the right.
        let before = (last.at - (glyph.at + glyph.along)).dot(line);
        let on = if from_right && on < 0.0 && before >= -OVERLAP * size { before } else { on };
        if way.dot(line) < SAME_WAY || off.abs() > OFF_LINE * size || on < -OVERLAP * size {
            Gap::Line
        } else if on > SPACE * size {
            Gap::Space(on / size)
        } else {
            Gap::None
        }
    }

    fn is_repeated(&self, letters: &[char], glyph: &Letter) -> bool {
        let Some(first) = letters.first() else { return false };
        let near = TWICE * glyph.size;
        self.letters
            .iter()
            .rev()
            .take(LINE_LETTERS)
            .take_while(|l| l.says != '\n')
            .any(|l| l.says == *first && (l.at - glyph.at).length() <= near)
    }
}

/// Whether `letter` belongs to a script written from the right: Hebrew, Arabic and their neighbours, and
/// the shapes of their letters.
fn is_from_right(letter: char) -> bool {
    matches!(letter, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}')
}

/// Whether `letter` is of a script written without spaces: Chinese and Japanese, their punctuation and
/// their wide forms.
pub(crate) fn is_ideograph(letter: char) -> bool {
    matches!(letter, '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}'
        | '\u{20000}'..='\u{3ffff}')
}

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

/// A ligature's letters, or the letter itself: who looks for "find" does not type "ﬁnd".
fn apart(letter: char) -> impl Iterator<Item = char> {
    let parts: &[char] = match letter {
        'ﬀ' => &['f', 'f'],
        'ﬁ' => &['f', 'i'],
        'ﬂ' => &['f', 'l'],
        'ﬃ' => &['f', 'f', 'i'],
        'ﬄ' => &['f', 'f', 'l'],
        'ﬅ' | 'ﬆ' => &['s', 't'],
        _ => &[],
    };
    parts.iter().copied().chain(parts.is_empty().then_some(letter))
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
