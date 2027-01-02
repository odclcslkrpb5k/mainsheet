//! What stands in lines, measured once, before it is known how wide they are: each letter with how far it moves the next, where
//! a line may end, and which way the text goes.

use crate::ends::line_ends;
use crate::fonts::{Fonts, FontsId, Used};
use crate::{BoxId, Boxes, Error, Item, StyleId, Styled, push, spend};
use mainsheet_css::{Direction, Em, Meter, Px, Style, WhiteSpace};
use paranoid_font::{Char, Fuel, Shaping};
use paranoid_unicode::{Break, Levels, is_ignorable, is_mark, script};
use std::collections::BTreeMap;

/// Widths are added up in parts of this many to a [`Px`]'s one, which are those of an [`Em`], so that a line of many letters is as wide as they are.
pub(crate) const FINE: i64 = 1024;
/// A tabulator goes to the next multiple of so many spaces.
const TAB: i64 = 8;
/// Letters are shaped in runs of no more than this.
const MAX_RUN: usize = 500;
/// The most of what stands in the lines of one box: letters, and where elements begin and end.
const MAX_UNITS: usize = 1 << 20;
/// How small the capitals are that stand for small letters, as browsers have them.
const SMALL: f64 = 0.7;
/// Units of work for each thing in a line, over and over: put in, and looked at for its font, its run and its end.
const UNIT_WORK: u64 = 200;
/// Units of work for a unit of a font's fuel: what the dearest take, in nanoseconds.
const FUEL_WORK: u64 = 64;
/// Units of work to look for a letter in one font.
const LOOK_WORK: u64 = 300;
/// No letter counts as wider than so many times its size, nor as less wide than so many times that to the left.
const MAX_WIDTH: i64 = 32;

/// What stands in a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A letter, and at which byte of the boxes' text.
    Letter(char, u32),
    /// An element begins or ends: with its margin, border and padding on that side.
    Open,
    Close,
    Break,
    Atom(BoxId),
    Float(BoxId),
    Placed(BoxId),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Unit {
    pub(crate) kind: Kind,
    /// Of the element that it is in; of one that begins or ends, its own.
    pub(crate) style: StyleId,
    /// How far it moves what comes next, in [`FINE`] parts. For an atom that is known later.
    pub(crate) wide: i64,
    /// Whether a line may end before it.
    pub(crate) end: Break,
    pub(crate) level: u8,
}

impl Unit {
    /// Whether it takes no room at the end of a line: a space, what stands elsewhere, and an element that begins or ends there with
    /// nothing on that side.
    pub(crate) fn hangs(&self) -> bool {
        match self.kind {
            Kind::Letter(..) => self.is_space(),
            Kind::Open | Kind::Close => self.wide == 0,
            Kind::Float(_) | Kind::Placed(_) => true,
            Kind::Break | Kind::Atom(_) => false,
        }
    }

    /// Whether it is a space that is not shown at the end of a line.
    pub(crate) fn is_space(&self) -> bool {
        matches!(
            self.kind,
            Kind::Letter(
                ' ' | '\t' | '\u{1680}' | '\u{2000}'..='\u{2006}' | '\u{2008}'..='\u{200A}',
                _,
            )
        )
    }
}

/// Letters that follow each other and are set in one font.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Run {
    /// From which unit to before which.
    pub(crate) from: usize,
    pub(crate) to: usize,
    pub(crate) font: Used,
    /// The size of its letters: smaller than the style's for capitals that stand for small letters.
    pub(crate) size: Em,
    pub(crate) script: [u8; 4],
    /// They are capitals that stand for small letters.
    pub(crate) is_small: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Paragraph {
    /// It is longer than any, and its end is left out.
    pub(crate) is_cut: bool,
    pub(crate) units: Vec<Unit>,
    /// In their order, and none within another.
    pub(crate) runs: Vec<Run>,
    /// The level of the text as a whole: 1 if it goes from right to left.
    pub(crate) base: u8,
    /// How wide the hyphen is that is shown if a line ends behind one that is only there for that, by its unit.
    pub(crate) hyphens: BTreeMap<usize, i64>,
}

/// The fonts of a chapter as its text asks for them, each answer kept.
#[derive(Debug)]
pub(crate) struct Letters<'f> {
    pub(crate) fonts: Fonts<'f>,
    of_style: BTreeMap<StyleId, FontsId>,
    /// For the letters of ASCII, by the list of fonts; and for all others.
    plain: BTreeMap<FontsId, [Option<Used>; 128]>,
    others: BTreeMap<(FontsId, char), Option<Used>>,
}

impl<'f> Letters<'f> {
    pub(crate) fn new(fonts: Fonts<'f>) -> Self {
        Self { fonts, of_style: BTreeMap::new(), plain: BTreeMap::new(), others: BTreeMap::new() }
    }

    pub(crate) fn list(
        &mut self,
        id: StyleId,
        style: &Style,
        meter: &mut Meter,
    ) -> Result<FontsId, Error> {
        if let Some(&list) = self.of_style.get(&id) {
            return Ok(list);
        }
        let list = self.fonts.choose(style, meter)?;
        self.of_style.insert(id, list);
        Ok(list)
    }

    /// The fonts of a style that was met before.
    pub(crate) fn known(&self, id: StyleId) -> Option<FontsId> {
        self.of_style.get(&id).copied()
    }

    /// The font of a letter.
    fn of(&mut self, list: FontsId, c: char, meter: &mut Meter) -> Result<Option<Used>, Error> {
        let plain = usize::try_from(u32::from(c)).ok().filter(|at| *at < 128);
        let kept = match plain {
            Some(at) => self.plain.get(&list).and_then(|all| *all.get(at)?),
            None => self.others.get(&(list, c)).copied().flatten(),
        };
        if kept.is_some() {
            return Ok(kept);
        }
        let count = u64::try_from(self.fonts.count(list)).unwrap_or(u64::MAX);
        spend(meter, count.saturating_mul(LOOK_WORK))?;
        let found = self.fonts.font_of(list, c);
        if let Some(at) = plain {
            if let Some(slot) = self.plain.entry(list).or_insert([None; 128]).get_mut(at) {
                *slot = found;
            }
        } else {
            self.others.insert((list, c), found);
        }
        Ok(found)
    }
}

/// What is needed to measure, whichever box it is.
pub(crate) struct Measure<'m, 'f> {
    pub(crate) boxes: &'m Boxes,
    pub(crate) styled: &'m Styled,
    pub(crate) letters: &'m mut Letters<'f>,
    pub(crate) meter: &'m mut Meter,
}

/// A length in [`FINE`] parts.
pub(crate) fn fine(px: Px) -> i64 {
    i64::from(px.parts()).saturating_mul(FINE)
}

/// What an element has on one side: margin, border and padding. `width` is what percent are of; nothing if that is not known.
pub(crate) fn edge(style: &Style, is_left: bool, width: Option<Px>) -> Px {
    let (margin, padding, border) = if is_left {
        (style.margin_left, style.padding_left, border_left(style))
    } else {
        (style.margin_right, style.padding_right, border_right(style))
    };
    let of = |size: mainsheet_css::Size| size.of(width).unwrap_or_default().parts();
    Px::from_parts(of(margin).saturating_add(of(padding)).saturating_add(border.parts()))
}

pub(crate) fn is_drawn(style: mainsheet_css::BorderStyle) -> bool {
    !matches!(style, mainsheet_css::BorderStyle::None | mainsheet_css::BorderStyle::Hidden)
}

pub(crate) fn border_left(style: &Style) -> Px {
    if is_drawn(style.border_left_style) { style.border_left_width } else { Px::default() }
}

pub(crate) fn border_right(style: &Style) -> Px {
    if is_drawn(style.border_right_style) { style.border_right_width } else { Px::default() }
}

impl Paragraph {
    /// Measures what stands in the lines of a box of the style `own`. What is directly in the box looks as `shown` says.
    ///
    /// # Errors
    /// When the work is used up, or the memory, or there is too much in one box.
    pub(crate) fn new(
        items: &[Item],
        (own, shown): (StyleId, StyleId),
        width: Option<Px>,
        measure: &mut Measure<'_, '_>,
    ) -> Result<Self, Error> {
        let base = u8::from(measure.styled.style_of(own).direction == Direction::Rtl);
        let mut all = Self { base, ..Self::default() };
        all.take(items, own, width, measure)?;
        if own != shown {
            for unit in all.units.iter_mut().filter(|unit| unit.style == own) {
                unit.style = shown;
            }
        }
        let count = u64::try_from(all.units.len()).unwrap_or(u64::MAX);
        spend(measure.meter, count.saturating_mul(UNIT_WORK))?;
        all.find_ends(measure)?;
        all.find_levels(own, measure)?;
        all.find_runs(measure)?;
        for at in 0..all.runs.len() {
            all.shape(at, measure)?;
        }
        all.space(measure);
        Ok(all)
    }

    fn take(
        &mut self,
        items: &[Item],
        own: StyleId,
        width: Option<Px>,
        measure: &mut Measure<'_, '_>,
    ) -> Result<(), Error> {
        for item in items {
            let (kind, style, wide) = match item {
                Item::Text { style, start, len, .. } => {
                    self.text(measure.boxes.text(*start, *len), *start, *style)?;
                    continue;
                }
                Item::Open { style, goes_on, .. } | Item::Close { style, goes_on } => {
                    let is_open = matches!(item, Item::Open { .. });
                    let looks = measure.styled.style_of(*style);
                    // It begins on the left, if it goes from left to right.
                    let is_left = is_open == (looks.direction == Direction::Ltr);
                    let wide = if *goes_on { Px::default() } else { edge(looks, is_left, width) };
                    (if is_open { Kind::Open } else { Kind::Close }, *style, fine(wide))
                }
                Item::Break { style } => (Kind::Break, *style, 0),
                Item::Atom(id) => (Kind::Atom(*id), measure.style_of(*id, own), 0),
                Item::Float(id) => (Kind::Float(*id), measure.style_of(*id, own), 0),
                Item::Placed(id) => (Kind::Placed(*id), measure.style_of(*id, own), 0),
            };
            self.add(kind, style, wide)?;
        }
        Ok(())
    }

    fn text(&mut self, text: &str, start: u32, style: StyleId) -> Result<(), Error> {
        for (at, c) in text.char_indices() {
            let at = u32::try_from(at).unwrap_or(u32::MAX).saturating_add(start);
            self.add(Kind::Letter(c, at), style, 0)?;
        }
        Ok(())
    }

    fn add(&mut self, kind: Kind, style: StyleId, wide: i64) -> Result<(), Error> {
        if self.units.len() >= MAX_UNITS {
            // (The rest of it is not shown, and that is told.)
            self.is_cut = true;
            return Ok(());
        }
        push(&mut self.units, Unit { kind, style, wide, end: Break::No, level: self.base })
    }

    /// Where a line may end: before which unit.
    fn find_ends(&mut self, measure: &mut Measure<'_, '_>) -> Result<(), Error> {
        let (mut text, mut places) = (Vec::new(), Vec::new());
        for (at, unit) in self.units.iter().enumerate() {
            let c = match unit.kind {
                Kind::Letter(c, _) => c,
                Kind::Atom(_) => '\u{FFFC}',
                Kind::Break => '\n',
                Kind::Open | Kind::Close | Kind::Float(_) | Kind::Placed(_) => continue,
            };
            push(&mut text, c)?;
            push(&mut places, at)?;
        }
        let ends = line_ends(&text, measure.meter)?;
        // The letter before, and how it may be broken.
        let mut before: Option<(char, StyleId)> = None;
        for ((end, at), c) in ends.into_iter().zip(places).zip(text) {
            let Some(style) = self.units.get(at).map(|unit| unit.style) else { continue };
            let last = before.replace((c, style));
            let Some((last, last_style)) = last else { continue };
            let end = if end == Break::Must {
                // (That is its own unit, and ends the line by itself.)
                Break::May
            } else {
                measure.end((last, last_style), (c, style), end)
            };
            // An element that begins with the letter goes to the next line with it.
            let is_open =
                |at: &usize| self.units.get(*at).is_some_and(|unit| unit.kind == Kind::Open);
            let first = (0..at).rev().take_while(is_open).last().unwrap_or(at);
            if let Some(unit) = self.units.get_mut(first) {
                unit.end = end;
            }
        }
        Ok(())
    }

    /// Which way each letter goes, if any goes from right to left.
    fn find_levels(&mut self, own: StyleId, measure: &mut Measure<'_, '_>) -> Result<(), Error> {
        /// No letter before this one goes from right to left: Hebrew's are the first.
        const FIRST: char = '\u{590}';
        let is_plain = |unit: &Unit| !matches!(unit.kind, Kind::Letter(FIRST.., _));
        if self.base == 0 && self.units.iter().all(is_plain) && measure.goes_one_way(&self.units) {
            return Ok(());
        }
        // An element that goes another way than what is around it keeps to itself (HTML's `dir`).
        let (mut text, mut places) = (Vec::new(), Vec::new());
        let mut open = Vec::new();
        push(&mut open, measure.styled.style_of(own).direction)?;
        for (at, unit) in self.units.iter().enumerate() {
            let c = match unit.kind {
                Kind::Letter(c, _) => Some(c),
                Kind::Atom(_) => Some('\u{FFFC}'),
                Kind::Break => Some('\u{2029}'),
                Kind::Open => {
                    let way = measure.styled.style_of(unit.style).direction;
                    let around = open.last().copied().unwrap_or(way);
                    push(&mut open, way)?;
                    let sign = if way == Direction::Rtl { '\u{2067}' } else { '\u{2066}' };
                    (way != around).then_some(sign)
                }
                Kind::Close => {
                    // (One that was broken off by a block may have been opened before.)
                    let way = if open.len() > 1 { open.pop() } else { None };
                    (way.is_some() && way != open.last().copied()).then_some('\u{2069}')
                }
                Kind::Float(_) | Kind::Placed(_) => None,
            };
            if let Some(c) = c {
                push(&mut text, c)?;
                push(&mut places, at)?;
            }
        }
        // Each line that is ended by hand is a text of its own.
        let count = u64::try_from(text.len()).unwrap_or(u64::MAX);
        spend(measure.meter, count.saturating_mul(paranoid_unicode::LEVELS_WORK))?;
        let (mut from, mut last) = (0usize, self.base);
        for part in text.split_inclusive(|c| *c == '\u{2029}') {
            let levels = Levels::new(part, Some(self.base)).map_err(|_e| Error::OutOfMemory)?;
            for (&level, at) in levels.of.iter().zip(places.iter().skip(from)) {
                // (Signs that show nothing have no level of their own, and go with what is before them.)
                last = if level == REMOVED { last } else { level };
                if let Some(unit) = self.units.get_mut(*at) {
                    unit.level = last;
                }
            }
            from = from.saturating_add(part.len());
        }
        // Where an element ends goes with the letter before, and where one begins with the one behind.
        let mut last = self.base;
        for unit in &mut self.units {
            match unit.kind {
                Kind::Close => unit.level = last,
                Kind::Open
                | Kind::Letter(..)
                | Kind::Break
                | Kind::Atom(_)
                | Kind::Float(_)
                | Kind::Placed(_) => last = unit.level,
            }
        }
        for unit in self.units.iter_mut().rev() {
            match unit.kind {
                Kind::Open => unit.level = last,
                Kind::Close
                | Kind::Letter(..)
                | Kind::Break
                | Kind::Atom(_)
                | Kind::Float(_)
                | Kind::Placed(_) => last = unit.level,
            }
        }
        Ok(())
    }

    /// Finds letters that follow each other in one font, script and direction. Elements may begin and end within, if they have
    /// nothing on that side.
    fn find_runs(&mut self, measure: &mut Measure<'_, '_>) -> Result<(), Error> {
        let mut last: Option<(StyleId, FontsId, Em, bool)> = None;
        let mut open: Option<(Run, FontsId, u8)> = None;
        let mut count = 0usize;
        for (at, unit) in self.units.iter().enumerate() {
            let Kind::Letter(c, _) = unit.kind else {
                let is_passed = match unit.kind {
                    Kind::Open | Kind::Close => unit.wide == 0,
                    Kind::Float(_) | Kind::Placed(_) => true,
                    Kind::Letter(..) | Kind::Break | Kind::Atom(_) => false,
                };
                if !is_passed && let Some((run, ..)) = open.take() {
                    push(&mut self.runs, run)?;
                }
                continue;
            };
            let (_, fonts, size, has_small) = match last {
                Some(known) if known.0 == unit.style => known,
                _ => {
                    let style = measure.styled.style_of(unit.style);
                    let fonts = measure.letters.list(unit.style, style, measure.meter)?;
                    (unit.style, fonts, style.font_size, style.has_small_capitals)
                }
            };
            last = Some((unit.style, fonts, size, has_small));
            let is_small = has_small && c.is_lowercase();
            let size = if is_small { Em::new(size.pixels() * SMALL) } else { size };
            let own = script(c);
            let is_common = matches!(&own, b"zyyy" | b"zinh" | b"zzzz");
            // A mark stays with its letter, if the font has it.
            if let Some((run, old, level)) = &mut open
                && (*old, run.size, run.is_small, *level) == (fonts, size, is_small, unit.level)
                && count < MAX_RUN
                && (is_common || run.script == own || run.script == NONE)
            {
                let goes = c == ' ' || measure.letters.fonts.goes_along(run.font, c);
                if goes
                    || measure.letters.of(fonts, shown(c, is_small), measure.meter)?
                        == Some(run.font)
                {
                    run.to = at.saturating_add(1);
                    if !is_common {
                        run.script = own;
                    }
                    count = count.saturating_add(1);
                    continue;
                }
            }
            if let Some((run, ..)) = open.take() {
                push(&mut self.runs, run)?;
            }
            count = 1;
            let Some(font) = measure.letters.of(fonts, shown(c, is_small), measure.meter)? else {
                continue;
            };
            let script = if is_common { NONE } else { own };
            let run = Run { from: at, to: at.saturating_add(1), font, size, script, is_small };
            open = Some((run, fonts, unit.level));
        }
        if let Some((run, ..)) = open {
            push(&mut self.runs, run)?;
        }
        Ok(())
    }

    /// Finds how wide the letters of a run are.
    fn shape(&mut self, at: usize, measure: &mut Measure<'_, '_>) -> Result<(), Error> {
        let Some(&run) = self.runs.get(at) else { return Ok(()) };
        let Some(face) = measure.letters.fonts.face(run.font.font) else { return Ok(()) };
        let Some(units) = self.units.get_mut(run.from..run.to) else { return Ok(()) };
        let mut text = Vec::new();
        let (mut level, mut is_apart) = (0, false);
        for (at, unit) in units.iter().enumerate() {
            let Kind::Letter(c, _) = unit.kind else { continue };
            level = unit.level;
            is_apart |= measure.styled.style_of(unit.style).letter_spacing != Em::default();
            // (A letter may have two capitals.)
            let capitals = run.is_small.then(|| capitals(c)).into_iter().flatten();
            let own = (!run.is_small).then_some(c);
            for c in own.into_iter().chain(capitals) {
                push(&mut text, Char { c, cluster: at, apart: false })?;
            }
        }
        let how = shaping(run.script, level, !is_apart);
        let allowed = measure.meter.left() / FUEL_WORK;
        let mut fuel = Fuel::new(allowed);
        let glyphs = face.shape(&text, how, &mut fuel);
        let used = allowed.saturating_sub(fuel.remaining()).saturating_add(1);
        spend(measure.meter, used.saturating_mul(FUEL_WORK))?;
        let glyphs = glyphs.map_err(|error| match error {
            paranoid_font::Error::OutOfMemory => Error::OutOfMemory,
            paranoid_font::Error::Exhausted
            | paranoid_font::Error::Truncated
            | paranoid_font::Error::Malformed
            | paranoid_font::Error::Unsupported
            | paranoid_font::Error::TooDeep => Error::Styles(mainsheet_css::Error::WorkLimit),
        })?;
        let em = i64::from(face.units_per_em().max(1));
        let size = run.size.parts();
        let most = size.saturating_mul(MAX_WIDTH);
        for glyph in glyphs {
            let wide = i64::from(glyph.advance).saturating_mul(size);
            let wide = wide.checked_div(em).unwrap_or(0).clamp(most.saturating_neg(), most);
            if let Some(unit) = units.get_mut(glyph.cluster) {
                unit.wide = unit.wide.saturating_add(wide);
            }
        }
        Ok(())
    }

    /// Adds what styles want between letters and words, and takes the width from what shows nothing.
    fn space(&mut self, measure: &Measure<'_, '_>) {
        let mut hyphens = BTreeMap::new();
        for run in &self.runs {
            let fonts = &measure.letters.fonts;
            let Some(face) = fonts.face(run.font.font) else { continue };
            let of = |c: char| {
                let wide = i64::from(face.advance(face.glyph(c)?));
                wide.saturating_mul(run.size.parts()).checked_div(face.units_per_em().max(1).into())
            };
            let units = self.units.get_mut(run.from..run.to).unwrap_or_default();
            for (at, unit) in units.iter_mut().enumerate() {
                let Kind::Letter(c, _) = unit.kind else { continue };
                let style = measure.styled.style_of(unit.style);
                match c {
                    // Shown only where a line ends.
                    '\u{AD}' => {
                        unit.wide = 0;
                        let wide = of('\u{2010}').or_else(|| of('-')).unwrap_or(0);
                        hyphens.insert(run.from.saturating_add(at), wide);
                        continue;
                    }
                    '\t' => unit.wide = of(' ').unwrap_or(0).saturating_mul(TAB),
                    _ if is_ignorable(c) || c.is_control() => {
                        unit.wide = 0;
                        continue;
                    }
                    _ => {}
                }
                if !is_mark(c) {
                    unit.wide = unit.wide.saturating_add(style.letter_spacing.parts());
                }
                if matches!(c, ' ' | '\u{A0}') {
                    unit.wide = unit.wide.saturating_add(style.word_spacing.parts());
                }
            }
        }
        self.hyphens = hyphens;
    }
}

/// The level of a sign that shows nothing (`paranoid_unicode::Levels`).
const REMOVED: u8 = u8::MAX;
/// The script of letters that are of any, as long as nothing else is known.
const NONE: [u8; 4] = *b"zyyy";

/// How letters are shaped, here and when they are painted.
pub(crate) fn shaping(script: [u8; 4], level: u8, has_ligatures: bool) -> Shaping {
    Shaping {
        script: if script == NONE { *b"latn" } else { script },
        backward: !level.is_multiple_of(2),
        ligatures: has_ligatures,
        kerning: true,
        small_capitals: false,
        vertical: false,
    }
}

/// Whether what is between two letters can be made wider to fill a line: spaces, and what is around the signs of Chinese and Japanese, which stand
/// without spaces.
pub(crate) fn opens(c: char, next: Option<char>) -> bool {
    if next.is_some_and(is_mark) {
        return false;
    }
    matches!(c, ' ' | '\u{A0}') || is_ideograph(c) || next.is_some_and(is_ideograph)
}

/// Signs as wide as they are high: Chinese and Japanese ones with their punctuation.
fn is_ideograph(c: char) -> bool {
    matches!(
        c,
        '\u{2E80}'..='\u{312F}'
            | '\u{3190}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FE30}'..='\u{FE4F}'
            | '\u{FF01}'..='\u{FF60}'
            | '\u{20000}'..='\u{3FFFF}'
    )
}

/// The capitals that stand for a small letter: more than one for a few.
pub(crate) fn capitals(c: char) -> impl Iterator<Item = char> {
    c.to_uppercase()
}

/// The letter whose font is looked for.
fn shown(c: char, is_small: bool) -> char {
    if is_small { c.to_uppercase().next().unwrap_or(c) } else { c }
}

impl Measure<'_, '_> {
    fn style_of(&self, id: BoxId, own: StyleId) -> StyleId {
        self.boxes.get(id).map_or(own, |block| block.style)
    }

    /// Whether no element goes from right to left.
    fn goes_one_way(&self, units: &[Unit]) -> bool {
        let mut opens = units.iter().filter(|unit| unit.kind == Kind::Open);
        opens.all(|unit| self.styled.style_of(unit.style).direction == Direction::Ltr)
    }

    /// Whether a line may end between two letters, as their styles have it.
    fn end(&self, before: (char, StyleId), now: (char, StyleId), end: Break) -> Break {
        let (last, this) = (self.styled.style_of(before.1), self.styled.style_of(now.1));
        let keeps =
            |style: &Style| matches!(style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre);
        if keeps(last) && keeps(this) {
            return Break::No;
        }
        let is_letter = |c: char| !c.is_whitespace() && !is_mark(c) && !is_ignorable(c);
        if this.breaks_all_words && last.breaks_all_words && is_letter(before.0) && is_letter(now.0)
        {
            return Break::May;
        }
        end
    }
}
