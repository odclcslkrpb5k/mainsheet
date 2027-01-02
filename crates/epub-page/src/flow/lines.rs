//! Lines: how much goes into each, how high it is, and where in it everything stands (CSS 2.1 §9.4.2, §10.8).

use super::{At, Down, Fragment, FragmentId, Line, Making, Own, Stretch, add, half, less, px};
use crate::fonts::Heights;
use crate::paragraph::{FINE, Kind, Paragraph, Run, Unit, fine};
use crate::{BoxId, Error, Item, StyleId, push, spend};
use mainsheet_css::{Align, Em, LineHeight, Px, Style, TextAlign, WhiteSpace};
use paranoid_unicode::{Break, Levels};
use std::collections::BTreeMap;

/// Units of work for each thing in a line, once more: where it stands.
const PLACE_WORK: u64 = 60;
/// A line may be wider than its room by so much, which is what widths are rounded by.
const SLACK: i64 = FINE;

/// How letters of a style stand in a line, from where they stand.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Metric {
    /// What the line has to keep free above and below.
    up: Px,
    down: Px,
    /// The letters themselves.
    font: Heights,
    size: Em,
    /// Half as high as a small x: what `middle` is measured by.
    middle: Px,
}

/// How high an element stands.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Raise {
    By(Px),
    /// At the top or the bottom of the line, wherever those come to be.
    Top,
    Bottom,
}

/// An element that is open where a line begins, or is come to.
#[derive(Debug, Clone, Copy)]
struct Open {
    style: StyleId,
    raise: Raise,
}

/// How much of a paragraph goes into a line.
#[derive(Debug, Clone, Copy)]
struct Fit {
    /// Before which unit the next line begins.
    end: usize,
    /// How far its last ink goes, with the first line's indent.
    ink: i64,
    /// The paragraph ends here, or has to be broken.
    is_last: bool,
    has_hyphen: bool,
}

/// The heights of a line that is being put together.
#[derive(Debug, Clone, Copy, Default)]
struct Heightening {
    up: Px,
    down: Px,
    /// The highest of what stands at its top, and at its bottom.
    top: Px,
    bottom: Px,
}

impl Heightening {
    fn take(&mut self, (up, down): (Px, Px), raise: Raise) {
        match raise {
            Raise::By(by) => {
                self.up = self.up.max(add(up, by));
                self.down = self.down.max(less(down, by));
            }
            Raise::Top => self.top = self.top.max(add(up, down)),
            Raise::Bottom => self.bottom = self.bottom.max(add(up, down)),
        }
    }

    /// Above and below where the line's letters stand.
    fn done(self) -> (Px, Px) {
        let down = self.down.max(less(self.top, self.up));
        (self.up.max(less(self.bottom, down)), down)
    }
}

/// What a box of lines is while it is filled.
struct Filling<'i> {
    of: BoxId,
    own: StyleId,
    style: &'i Style,
    paragraph: Paragraph,
    /// The boxes that stand in its lines, by their units.
    atoms: BTreeMap<usize, Own>,
    /// Floats that were laid out, by their units; and whether each has its place.
    floats: BTreeMap<usize, (BoxId, Own, bool)>,
    open: Vec<Open>,
    room: (Px, Px),
}

impl Making<'_, '_> {
    /// Fills lines with what is in a box.
    pub(super) fn lines(
        &mut self,
        of: BoxId,
        (items, own): (&[Item], StyleId),
        room: (Px, Px),
        at: &mut At,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        let mut paragraph = Paragraph::new(items, own, Some(room.1), &mut self.measure)?;
        let style = self.measure.styled.style_of(own);
        if !paragraph.units.iter().any(|unit| self.is_ink(unit)) {
            // There is no line: what floats stands where one would be.
            let y = at.y.saturating_add(at.margins.sum());
            for unit in &paragraph.units {
                if let Kind::Float(id) = unit.kind {
                    self.float(id, room, y, out)?;
                }
            }
            return Ok(());
        }
        at.settle();
        let mut atoms = BTreeMap::new();
        for (number, unit) in paragraph.units.iter_mut().enumerate() {
            if let Kind::Atom(id) = unit.kind {
                let own = self.own(id, room.1)?;
                unit.wide = fine(own.width);
                atoms.insert(number, own);
            }
        }
        let mut filling = Filling {
            of,
            own,
            style,
            paragraph,
            atoms,
            floats: BTreeMap::new(),
            open: Vec::new(),
            room,
        };
        let mut start = 0;
        while let Some(begun) = filling.begin(start, self) {
            start = self.line(&mut filling, (begun, start == 0), at, out)?;
        }
        Ok(())
    }

    /// Whether something makes a line, and does not only belong to where one would be.
    fn is_ink(&self, unit: &Unit) -> bool {
        match unit.kind {
            Kind::Letter(..) => !unit.is_space() || self.is_kept(unit),
            Kind::Break | Kind::Atom(_) => true,
            Kind::Open | Kind::Close => unit.wide != 0,
            Kind::Float(_) | Kind::Placed(_) => false,
        }
    }

    /// Whether spaces are shown as they are written there.
    pub(super) fn is_kept(&self, unit: &Unit) -> bool {
        let style = self.measure.styled.style_of(unit.style);
        matches!(style.white_space, WhiteSpace::Pre | WhiteSpace::PreWrap)
    }

    /// Fills one line from a unit on, and says from which the next one goes on.
    fn line(
        &mut self,
        filling: &mut Filling<'_>,
        (start, is_first): (usize, bool),
        at: &mut At,
        out: &mut Fragment,
    ) -> Result<usize, Error> {
        let strut = self.metric(filling.own)?;
        let indent = if is_first {
            filling.style.text_indent.of(Some(filling.room.1)).unwrap_or_default()
        } else {
            Px::default()
        };
        let mut probe = add(strut.up, strut.down);
        let (fit, band, height) = loop {
            let (fit, band) = self.fill(filling, (start, indent), (probe, at), out)?;
            let height = self.heights(filling, (start, fit.end), strut)?;
            let (up, down) = height.done();
            let high = add(up, down);
            if high <= probe {
                break (fit, band, height);
            }
            // It is higher than was thought: is there still room beside what floats?
            let y = (at.y, Down::from(high.parts()));
            let real = self.floats.band(y, filling.room, self.measure.meter)?;
            if real == band {
                break (fit, band, height);
            }
            probe = high;
        };
        let (up, down) = height.done();
        self.put(filling, (start, fit), (band, indent), (at.y, up, down), out)?;
        at.go_down(add(up, down).parts().into());
        // Floats that had no room beside the line stand below it.
        let waiting: Vec<(Own, BoxId)> = filling
            .floats
            .range_mut(..fit.end)
            .filter(|(_, float)| !float.2)
            .map(|(_, float)| {
                float.2 = true;
                (float.1, float.0)
            })
            .collect();
        for (own, id) in waiting {
            self.put_float(id, own, filling.room, at.y, out)?;
        }
        Ok(fit.end)
    }

    /// Finds how much goes into a line, and the room it has: if nothing does, further down, where there is more.
    fn fill(
        &mut self,
        filling: &mut Filling<'_>,
        (start, indent): (usize, Px),
        (probe, at): (Px, &mut At),
        out: &mut Fragment,
    ) -> Result<(Fit, (Px, Px)), Error> {
        let probe = Down::from(probe.parts());
        let mut band = self.floats.band((at.y, probe), filling.room, self.measure.meter)?;
        'lower: loop {
            let mut place = Place { at: fine(indent), ink: fine(indent) };
            let mut last: Option<Fit> = None;
            let count = filling.paragraph.units.len();
            let mut number = start;
            while let Some(&unit) = filling.paragraph.units.get(number) {
                spend(self.measure.meter, PLACE_WORK)?;
                let room = fine(less(band.1, band.0)).saturating_add(SLACK);
                if unit.end != Break::No && number > start {
                    let hyphen = filling.hyphen(number);
                    let ink = place.ink.saturating_add(hyphen.unwrap_or(0));
                    if hyphen.is_none() || ink <= room {
                        let has_hyphen = hyphen.is_some();
                        last = Some(Fit { end: number, ink, is_last: false, has_hyphen });
                    }
                }
                let next = number.saturating_add(1);
                match unit.kind {
                    Kind::Break => {
                        let fit =
                            Fit { end: next, ink: place.ink, is_last: true, has_hyphen: false };
                        return Ok((fit, band));
                    }
                    Kind::Float(id) => {
                        if !filling.floats.contains_key(&number) {
                            let own = self.own(id, filling.room.1)?;
                            let has_room = place.ink.saturating_add(fine(own.width)) <= room;
                            // None stands higher than one that comes before it: once one waits, all behind it do.
                            let last = filling.floats.last_key_value();
                            let waits = last.is_some_and(|(_, float)| !float.2);
                            let is_put = !waits && (has_room || place.ink == fine(indent));
                            filling.floats.insert(number, (id, own, is_put));
                            if is_put {
                                self.put_float(id, own, filling.room, at.y, out)?;
                                let y = (at.y, probe);
                                band = self.floats.band(y, filling.room, self.measure.meter)?;
                            }
                        }
                        number = next;
                        continue;
                    }
                    Kind::Letter(..)
                    | Kind::Open
                    | Kind::Close
                    | Kind::Atom(_)
                    | Kind::Placed(_) => {}
                }
                place.go(&unit);
                let room = fine(less(band.1, band.0)).saturating_add(SLACK);
                if place.ink > room {
                    if let Some(last) = last {
                        return Ok((last, band));
                    }
                    // Nothing fits beside what floats: is there more room further down?
                    let whole = (filling.room.0, add(filling.room.0, filling.room.1));
                    if (band.0 > whole.0 || band.1 < whole.1)
                        && let Some(lower) = self.floats.next(at.y)
                    {
                        at.y = lower;
                        band = self.floats.band((at.y, probe), filling.room, self.measure.meter)?;
                        continue 'lower;
                    }
                    if let Some(cut) = self.cut(filling, (start, number), (indent, room)) {
                        return Ok((cut, band));
                    }
                }
                number = next;
            }
            let fit = Fit { end: count, ink: place.ink, is_last: true, has_hyphen: false };
            return Ok((fit, band));
        }
    }

    /// Breaks a word that is longer than its line, if it may be: before the unit that went too far, or before the last letter that
    /// can begin a line.
    fn cut(
        &self,
        filling: &Filling<'_>,
        (start, number): (usize, usize),
        (indent, room): (Px, i64),
    ) -> Option<Fit> {
        let units = &filling.paragraph.units;
        let may = |unit: &Unit| {
            let style = self.measure.styled.style_of(unit.style);
            let keeps = matches!(style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre);
            let breaks = self.held.is_some() || (style.breaks_long_words && !keeps);
            let Kind::Letter(c, _) = unit.kind else { return false };
            breaks && !paranoid_unicode::is_mark(c) && !paranoid_unicode::is_ignorable(c)
        };
        let begins = |at: &usize| units.get(*at).is_some_and(may);
        let first = start.saturating_add(1);
        let end = (first..=number).rev().find(begins)?;
        let mut place = Place { at: fine(indent), ink: fine(indent) };
        for unit in units.get(start..end).unwrap_or_default() {
            place.go(unit);
        }
        // (If not even the first letter fits it stands there by itself.)
        (place.ink <= room || end == first).then_some(Fit {
            end,
            ink: place.ink,
            is_last: false,
            has_hyphen: false,
        })
    }

    /// Puts a float that is laid out where there is room for it.
    fn put_float(
        &mut self,
        id: BoxId,
        own: Own,
        room: (Px, Px),
        y: Down,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        let Some(block) = self.measure.boxes.get(id) else { return Ok(()) };
        let style = self.measure.styled.style_of(block.style);
        self.place_float(style, own, room, y, out)
    }

    /// How letters of a style stand in a line.
    fn metric(&mut self, id: StyleId) -> Result<Metric, Error> {
        if let Some(&known) = self.metrics.get(&id) {
            return Ok(known);
        }
        let style = self.measure.styled.style_of(id);
        let list = self.measure.letters.list(id, style, self.measure.meter)?;
        let fonts = &self.measure.letters.fonts;
        let first = fonts.first(list);
        let font =
            first.map_or_else(Heights::default, |used| fonts.heights(used.font, style.font_size));
        let (up, down) = leaded(font, style);
        let small = first.and_then(|used| {
            let face = fonts.face(used.font)?;
            let part = f64::from(face.metrics().x_height) / f64::from(face.units_per_em().max(1));
            Some(Px::new(part * style.font_size.pixels()))
        });
        let middle = half(small.unwrap_or_default());
        let found = Metric { up, down, font, size: style.font_size, middle };
        self.metrics.insert(id, found);
        Ok(found)
    }

    /// How much higher an element stands than what it is in.
    fn raise(&mut self, own: StyleId, around: Open, height: (Px, Px)) -> Result<Raise, Error> {
        /// How many times smaller than the letters around it a sign above or below goes up or down, as browsers have it.
        const SUPER: f64 = 3.0;
        const SUB: f64 = 5.0;
        let outer = self.metric(around.style)?;
        let part = |times: f64| Px::new((outer.size.pixels() / times + 1.0).floor());
        let style = self.measure.styled.style_of(own);
        let by = match style.vertical_align {
            Align::Baseline => Px::default(),
            Align::Super => part(SUPER),
            Align::Sub => less(Px::default(), part(SUB)),
            Align::Raised(size) => {
                let whole = self.metric(own)?;
                size.of(Some(add(whole.up, whole.down))).unwrap_or_default()
            }
            // Its middle to the middle of a small x.
            Align::Middle => add(outer.middle, half(less(height.1, height.0))),
            Align::TextTop => less(outer.font.above, height.0),
            Align::TextBottom => less(height.1, outer.font.below),
            Align::Top => return Ok(Raise::Top),
            Align::Bottom => return Ok(Raise::Bottom),
        };
        Ok(match around.raise {
            Raise::By(outer) => Raise::By(add(outer, by)),
            // (What stands in something at the top goes with it.)
            other @ (Raise::Top | Raise::Bottom) => other,
        })
    }

    /// How high a line is. The elements that are open at its end stay so.
    fn heights(
        &mut self,
        filling: &Filling<'_>,
        (start, end): (usize, usize),
        strut: Metric,
    ) -> Result<Heightening, Error> {
        let mut all = Heightening { up: strut.up, down: strut.down, ..Heightening::default() };
        let mut open = filling.open.clone();
        for one in &open {
            let own = self.metric(one.style)?;
            all.take((own.up, own.down), one.raise);
        }
        let root = Open { style: filling.own, raise: Raise::By(Px::default()) };
        for number in start..end {
            let Some(&unit) = filling.paragraph.units.get(number) else { break };
            let around = open.last().copied().unwrap_or(root);
            match unit.kind {
                Kind::Open => {
                    let own = self.metric(unit.style)?;
                    let raise = self.raise(unit.style, around, (own.up, own.down))?;
                    all.take((own.up, own.down), raise);
                    push(&mut open, Open { style: unit.style, raise })?;
                }
                Kind::Close => {
                    open.pop();
                }
                Kind::Atom(_) => {
                    let Some(own) = filling.atoms.get(&number) else { continue };
                    let height = own.stands();
                    let raise = self.raise(unit.style, around, height)?;
                    all.take(height, raise);
                }
                Kind::Letter(..) | Kind::Break | Kind::Float(_) | Kind::Placed(_) => {}
            }
        }
        // Letters of a font that is not the style's first may be higher, if the style leaves that to the font.
        for run in filling.runs(start, end) {
            let Some(unit) = filling.paragraph.units.get(run.from) else { continue };
            let style = self.measure.styled.style_of(unit.style);
            let fonts = &self.measure.letters.fonts;
            let list = self.measure.letters.known(unit.style);
            let is_first =
                list.and_then(|list| fonts.first(list)).is_some_and(|f| f.font == run.font.font);
            if !is_first && style.line_height == LineHeight::Normal {
                let (up, down) = leaded(fonts.heights(run.font.font, run.size), style);
                all.up = all.up.max(up);
                all.down = all.down.max(down);
            }
        }
        Ok(all)
    }

    /// Puts what is in a line where it stands.
    fn put(
        &mut self,
        filling: &mut Filling<'_>,
        (start, fit): (usize, Fit),
        ((left, right), indent): ((Px, Px), Px),
        (top, up, down): (Down, Px, Px),
        out: &mut Fragment,
    ) -> Result<(), Error> {
        let ink_end = filling.ink_end(start, fit.end);
        let is_backward = filling.paragraph.base == 1;
        let align = match filling.style.text_align {
            TextAlign::Start if is_backward => TextAlign::Right,
            TextAlign::End if is_backward => TextAlign::Left,
            TextAlign::Start => TextAlign::Left,
            TextAlign::End => TextAlign::Right,
            other @ (TextAlign::Left
            | TextAlign::Right
            | TextAlign::Center
            | TextAlign::Justify) => other,
        };
        let free = fine(less(right, left)).saturating_sub(fit.ink).max(0);
        let mut wider = 0;
        let mut before = match align {
            TextAlign::Right => free,
            TextAlign::Center => free / 2,
            TextAlign::Left | TextAlign::Start | TextAlign::End | TextAlign::Justify => 0,
        };
        if align == TextAlign::Justify {
            let gaps = filling.gaps(start, ink_end);
            if fit.is_last || gaps == 0 {
                before = if is_backward { free } else { 0 };
            } else {
                wider = free.checked_div(gaps).unwrap_or(0);
            }
        }
        // (The indent is where the text begins: on the right, if it goes from there.)
        let mut x = fine(left).saturating_add(before);
        if !is_backward {
            x = x.saturating_add(fine(indent));
        }
        let first = out.stretches.len();
        let raises = self.raises(filling, (start, fit.end))?;
        let mut writer = Writer { open: None, out: &mut out.stretches };
        for number in filling.order(start, ink_end)? {
            let Some(unit) = filling.paragraph.units.get(number) else { continue };
            let raise = number.checked_sub(start).and_then(|at| raises.get(at)).copied();
            let raise = raise.unwrap_or(Raise::By(Px::default()));
            let wide = match unit.kind {
                Kind::Letter('\t', _) => tab(x.saturating_sub(fine(left)), unit.wide),
                Kind::Letter(' ' | '\u{A0}', _) => unit.wide.saturating_add(wider),
                Kind::Letter(..) | Kind::Open | Kind::Close | Kind::Break | Kind::Atom(_) => {
                    unit.wide
                }
                Kind::Float(_) | Kind::Placed(_) => 0,
            };
            if let Kind::Atom(_) = unit.kind
                && let Some(own) = filling.atoms.get(&number)
            {
                let (above, below) = own.stands();
                let down_by = match raise {
                    Raise::By(by) => less(less(up, above), by),
                    Raise::Top => Px::default(),
                    Raise::Bottom => less(add(up, down), add(above, below)),
                };
                if let Some(fragment) = own.fragment {
                    let place = (px(x), top.saturating_add(down_by.parts().into()), fragment);
                    push::<(Px, Down, FragmentId)>(&mut out.inner, place)?;
                }
            }
            if let Kind::Letter(c, byte) = unit.kind
                && let Some(run) = filling.run(number)
            {
                let by = match raise {
                    Raise::By(by) => by,
                    Raise::Top => less(up, self.metric(unit.style)?.up),
                    Raise::Bottom => less(self.metric(unit.style)?.down, down),
                };
                writer.letter(&Letter { run, unit, byte: (byte, c), x, wide, raise: by, wider })?;
            }
            x = x.saturating_add(wide);
        }
        writer.end()?;
        if fit.has_hyphen
            && let Some(last) = out.stretches.get_mut(first..).and_then(<[Stretch]>::last_mut)
        {
            last.has_hyphen = true;
        }
        let base = top.saturating_add(up.parts().into());
        out.first_base = out.first_base.or(Some(base));
        out.last_base = Some(base);
        let stretches = first..out.stretches.len();
        let height = add(up, down);
        push(&mut out.lines, Line { of: filling.of, top, height, base: up, stretches })
    }

    /// How high each unit of a line stands. What is open at its end stays so for the next.
    fn raises(
        &mut self,
        filling: &mut Filling<'_>,
        (start, end): (usize, usize),
    ) -> Result<Vec<Raise>, Error> {
        let root = Open { style: filling.own, raise: Raise::By(Px::default()) };
        let mut all = Vec::new();
        for number in start..end {
            let Some(&unit) = filling.paragraph.units.get(number) else { break };
            let around = filling.open.last().copied().unwrap_or(root);
            let raise = match unit.kind {
                Kind::Open => {
                    let own = self.metric(unit.style)?;
                    let raise = self.raise(unit.style, around, (own.up, own.down))?;
                    push(&mut filling.open, Open { style: unit.style, raise })?;
                    raise
                }
                Kind::Close => {
                    filling.open.pop();
                    around.raise
                }
                Kind::Atom(_) => {
                    let height =
                        filling.atoms.get(&number).map_or_else(Default::default, Own::stands);
                    self.raise(unit.style, around, height)?
                }
                Kind::Letter(..) | Kind::Break | Kind::Float(_) | Kind::Placed(_) => around.raise,
            };
            push(&mut all, raise)?;
        }
        Ok(all)
    }
}

/// What a line of a font has to keep free above and below, at the height that the style wants.
fn leaded(font: Heights, style: &Style) -> (Px, Px) {
    let letters = add(font.above, font.below);
    let height = match style.line_height {
        LineHeight::Normal => add(letters, Px::new(font.gap.pixels().round())),
        LineHeight::Times(times) => Px::new(style.font_size.pixels() * times),
        LineHeight::Fixed(height) => height,
    };
    // Half of what is left above, in whole pixels, as browsers have it.
    let lead = Px::new((less(height, letters).pixels() / 2.0).floor());
    let up = add(font.above, lead);
    (up, less(height, up))
}

/// How far a tabulator goes from a place in the line, if one is `wide`.
fn tab(at: i64, wide: i64) -> i64 {
    wide.saturating_sub(at.checked_rem_euclid(wide).unwrap_or(0))
}

/// How far a line is filled.
#[derive(Debug, Clone, Copy)]
struct Place {
    at: i64,
    ink: i64,
}

impl Place {
    fn go(&mut self, unit: &Unit) {
        let wide =
            if let Kind::Letter('\t', _) = unit.kind { tab(self.at, unit.wide) } else { unit.wide };
        self.at = self.at.saturating_add(wide);
        // (Spaces hang over the end, kept ones too.)
        if !unit.hangs() {
            self.ink = self.at;
        }
    }
}

impl Own {
    /// Above and below where it stands: on its last line's letters, or on its bottom.
    fn stands(&self) -> (Px, Px) {
        let px = |down: Down| Px::from_parts(i32::try_from(down).unwrap_or(i32::MAX));
        let base = self.base.unwrap_or(self.height);
        (px(base), px(self.height.saturating_sub(base)))
    }
}

impl Filling<'_> {
    /// From which unit on a line begins: spaces at its beginning are not shown, unless they are kept. `None` at the end.
    fn begin(&self, start: usize, making: &Making<'_, '_>) -> Option<usize> {
        let units = self.paragraph.units.get(start..)?;
        if !units.iter().any(|unit| making.is_ink(unit) || matches!(unit.kind, Kind::Float(_))) {
            return None;
        }
        let is_shown = |unit: &Unit| !unit.is_space() || making.is_kept(unit);
        Some(start.saturating_add(units.iter().position(is_shown)?))
    }

    /// How wide the hyphen is that is shown if a line ends before a unit, if one is.
    fn hyphen(&self, number: usize) -> Option<i64> {
        let units = self.paragraph.units.get(..number)?;
        let last = units.iter().rposition(|unit| !matches!(unit.kind, Kind::Open | Kind::Close))?;
        self.paragraph.hyphens.get(&last).copied()
    }

    /// Where the last ink of a line ends: what is behind it hangs over and is not shown.
    fn ink_end(&self, start: usize, end: usize) -> usize {
        let units = self.paragraph.units.get(start..end).unwrap_or_default();
        let hangs = |unit: &&Unit| unit.hangs() || unit.kind == Kind::Break;
        let behind = units.iter().rev().take_while(hangs).count();
        end.saturating_sub(behind)
    }

    /// How many spaces can be made wider.
    fn gaps(&self, start: usize, end: usize) -> i64 {
        let units = self.paragraph.units.get(start..end).unwrap_or_default();
        let is_gap = |unit: &&Unit| matches!(unit.kind, Kind::Letter(' ' | '\u{A0}', _));
        i64::try_from(units.iter().filter(is_gap).count()).unwrap_or(i64::MAX)
    }

    /// The units of a line from left to right.
    fn order(&self, start: usize, end: usize) -> Result<Vec<usize>, Error> {
        let base = self.paragraph.base;
        let units = self.paragraph.units.get(start..end).unwrap_or_default();
        let mut order = Vec::new();
        order.try_reserve_exact(units.len()).map_err(|_e| Error::OutOfMemory)?;
        if base == 0 && units.iter().all(|unit| unit.level == 0) {
            order.extend(start..end);
            return Ok(order);
        }
        let of = units.iter().map(|unit| unit.level).collect();
        let found = Levels { base, of }.order().map_err(|_e| Error::OutOfMemory)?;
        order.extend(found.into_iter().map(|at| at.saturating_add(start)));
        Ok(order)
    }

    /// The runs that have a part in a line.
    fn runs(&self, start: usize, end: usize) -> impl Iterator<Item = &Run> {
        let first = self.paragraph.runs.partition_point(|run| run.to <= start);
        let runs = self.paragraph.runs.get(first..).unwrap_or_default();
        runs.iter().take_while(move |run| run.from < end)
    }

    /// The run that a letter is in.
    fn run(&self, number: usize) -> Option<Run> {
        self.runs(number, number.saturating_add(1)).next().copied()
    }
}

/// A letter in its place.
struct Letter<'u> {
    run: Run,
    unit: &'u Unit,
    /// Which byte of the text it begins with, and itself.
    byte: (u32, char),
    x: i64,
    wide: i64,
    raise: Px,
    wider: i64,
}

/// Puts letters together that stand side by side and are alike.
struct Writer<'o> {
    /// The stretch that is not ended: from which unit its run is, and where it ends.
    open: Option<(Stretch, usize, i64)>,
    out: &'o mut Vec<Stretch>,
}

impl Writer<'_> {
    fn letter(&mut self, letter: &Letter<'_>) -> Result<(), Error> {
        let Letter { run, unit, byte: (start, c), x, wide, raise, wider } = *letter;
        let len = u32::try_from(c.len_utf8()).unwrap_or(0);
        let end = start.saturating_add(len);
        let right = x.saturating_add(wide);
        if let Some((open, from, until)) = &mut self.open
            && (open.style, *from, open.raise, *until) == (unit.style, run.from, raise, x)
            && (open.end == start || open.start == end)
        {
            (open.start, open.end) = (open.start.min(start), open.end.max(end));
            *until = right;
            return Ok(());
        }
        self.end()?;
        let stretch = Stretch {
            style: unit.style,
            font: run.font,
            size: run.size,
            script: run.script,
            is_small: run.is_small,
            level: unit.level,
            start,
            end,
            x: px(x),
            width: Px::default(),
            raise,
            wider: px(wider),
            has_hyphen: false,
        };
        self.open = Some((stretch, run.from, right));
        Ok(())
    }

    fn end(&mut self) -> Result<(), Error> {
        let Some((mut stretch, _, until)) = self.open.take() else { return Ok(()) };
        stretch.width = less(px(until), stretch.x);
        push(self.out, stretch)
    }
}
