//! Lines: how much goes into each, how high it is, and where in it everything stands (CSS 2.1 §9.4.2, §10.8).

use super::{
    At, Down, Fragment, FragmentId, Line, Making, Own, Span, Stretch, add, half, less, px, shifted,
};
use crate::fonts::Heights;
use crate::pages::is_seen;
use crate::paragraph::{FINE, Kind, Paragraph, Run, Unit, fine, opens};
use crate::{BoxId, Error, Item, StyleId, push, spend};
use mainsheet_css::{
    Align, Decoration, Direction, Em, LineHeight, Position, Px, Size, Style, TextAlign, WhiteSpace,
};
use paranoid_unicode::{Break, Levels};
use std::collections::BTreeMap;

/// Units of work for each thing in a line, once more: where it stands.
const PLACE_WORK: u64 = 60;
/// For an element that is open where a line begins: each line has it again, goes over it four times, and keeps it if it is seen itself.
const OPEN_WORK: u64 = 120;
/// The most lines of a chapter, of some 200 bytes each: a book of 10,000 pages has half as many.
const MAX_LINES: usize = 1 << 20;
/// The most elements in lines with a background, a border or a line at their letters, each counted in every line that it is in: of 48 bytes.
const MAX_SPANS: usize = 1 << 21;
/// Spaces are made wider by no more than three quarters of the letters' size to fill a line: one that would need more is
/// set as text that is not justified (docs/plan-epub.md D2).
const WIDEST_QUARTERS: i64 = 3;
/// What is painted where it stands.
const NOWHERE: (Px, Px) = (Px::from_whole(0), Px::from_whole(0));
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

/// How high a unit stands, and how far beside its place it is painted.
type Stand = (Raise, (Px, Px));

/// An element that is open where a line begins, or is come to.
#[derive(Debug, Clone, Copy)]
struct Open {
    style: StyleId,
    raise: Raise,
    /// How far beside its place it is painted, with all that it is in.
    shift: (Px, Px),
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
        let mut paragraph = Paragraph::new(items, (own, own), Some(room.1), &mut self.measure)?;
        self.flow.is_cut |= paragraph.is_cut;
        let style = self.measure.styled.style_of(own);
        if !paragraph.units.iter().any(|unit| self.is_ink(unit)) {
            // There is no line: what floats stands where one would be.
            let y = at.y.saturating_add(at.margins.sum());
            if at.first.is_some() {
                return self.beside(&paragraph.units, room, y, out);
            }
            // Where that is, is not known yet.
            for unit in &paragraph.units {
                if let Kind::Float(id) = unit.kind {
                    push(&mut self.pending, (id, room))?;
                }
            }
            let others: Vec<Unit> = paragraph.units;
            let others: Vec<Unit> =
                others.into_iter().filter(|unit| !matches!(unit.kind, Kind::Float(_))).collect();
            return self.beside(&others, room, y, out);
        }
        self.settle(at, out)?;
        let mut atoms = BTreeMap::new();
        // (A picture as high as the page leaves the room below the letters of its line free: those of the elements in it too.)
        let (held, mut below) = (self.held, self.strut(own)?.1);
        for unit in paragraph.units.iter().filter(|unit| matches!(unit.kind, Kind::Open)) {
            below = below.max(self.strut(unit.style)?.1);
        }
        for (number, unit) in paragraph.units.iter_mut().enumerate() {
            if let Kind::Atom(id) = unit.kind {
                self.held = held.map(|held| less(held, below.max(Px::default())));
                let own = self.own(id, room.1);
                self.held = held;
                let own = own?;
                unit.wide = fine(own.width);
                atoms.insert(number, own);
            }
        }
        // A first line that looks otherwise is measured by itself: it has the same units.
        let node = self.measure.boxes.get(of).and_then(|block| block.node);
        let first_line = node.and_then(|node| self.measure.styled.first_line(node));
        let mut others = None;
        if let Some(first) = first_line {
            let shown = (own, first);
            let mut line = Paragraph::new(items, shown, Some(room.1), &mut self.measure)?;
            for (unit, atom) in line.units.iter_mut().zip(&paragraph.units) {
                if let Kind::Atom(_) = unit.kind {
                    unit.wide = atom.wide;
                }
            }
            others = Some(std::mem::replace(&mut paragraph, line));
        }
        let mut filling = Filling {
            of,
            own: first_line.unwrap_or(own),
            style,
            paragraph,
            atoms,
            floats: BTreeMap::new(),
            open: Vec::new(),
            room,
        };
        let mut start = 0;
        while let Some(begun) = filling.begin(start, self) {
            filling.hide_spaces(begun, self);
            start = self.line(&mut filling, (begun, start == 0), at, out)?;
            if let Some(others) = others.take() {
                (filling.paragraph, filling.own) = (others, own);
            }
        }
        let rest = filling.paragraph.units.get(start..).unwrap_or_default();
        self.beside(rest, room, at.y, out)
    }

    /// Takes what stands in no line: floats, and boxes that stand by themselves.
    fn beside(
        &mut self,
        units: &[Unit],
        room: (Px, Px),
        y: Down,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        for unit in units {
            match unit.kind {
                Kind::Float(id) => self.float(id, room, y, out)?,
                Kind::Placed(id) => push(&mut self.waiting, (id, room.0, y))?,
                Kind::Letter(..) | Kind::Open | Kind::Close | Kind::Break | Kind::Atom(_) => {}
            }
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
                // (Behind nothing but hidden spaces no line ends.)
                if unit.end != Break::No && number > start && place.at > fine(indent) {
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
                        && let Some(lower) = self.floats.next(at.y, self.measure.meter)?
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

    /// What a line of a style keeps free above and below where its letters stand, whatever is in it.
    pub(super) fn strut(&mut self, id: StyleId) -> Result<(Px, Px), Error> {
        self.metric(id).map(|metric| (metric.up, metric.down))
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
        let count = u64::try_from(filling.open.len()).unwrap_or(u64::MAX);
        spend(self.measure.meter, count.saturating_mul(OPEN_WORK))?;
        let mut all = Heightening { up: strut.up, down: strut.down, ..Heightening::default() };
        let mut open = filling.open.clone();
        for one in &open {
            let own = self.metric(one.style)?;
            all.take((own.up, own.down), one.raise);
        }
        let root = Open { style: filling.own, raise: Raise::By(Px::default()), shift: NOWHERE };
        for number in start..end {
            let Some(&unit) = filling.paragraph.units.get(number) else { break };
            let around = open.last().copied().unwrap_or(root);
            match unit.kind {
                Kind::Open => {
                    let own = self.metric(unit.style)?;
                    let raise = self.raise(unit.style, around, (own.up, own.down))?;
                    all.take((own.up, own.down), raise);
                    push(&mut open, Open { style: unit.style, raise, shift: NOWHERE })?;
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
        let (mut x, wider) = filling.aligned((start, ink_end), fit, (left, right), indent);
        let first = out.stretches.len();
        let mut spans = Spans::new(&filling.open);
        let raises = self.raises(filling, (start, fit.end))?;
        spans.find(filling, (start, fit.end), &raises)?;
        let mut writer = Writer { open: None, out: &mut out.stretches };
        for number in filling.order(start, ink_end)? {
            let Some(unit) = filling.paragraph.units.get(number) else { continue };
            let raise = number.checked_sub(start).and_then(|at| raises.get(at)).copied();
            let (raise, shift) = raise.unwrap_or((Raise::By(Px::default()), NOWHERE));
            let expands = number.saturating_add(1) < ink_end && filling.is_gap(number);
            let more = if expands { wider } else { 0 };
            let wide = match unit.kind {
                Kind::Letter('\t', _) => tab(x.saturating_sub(fine(left)), unit.wide),
                Kind::Letter(..) => unit.wide.saturating_add(more),
                Kind::Open | Kind::Close | Kind::Break | Kind::Atom(_) => unit.wide,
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
                    let place = (
                        add(px(x), shift.0),
                        top.saturating_add(add(down_by, shift.1).parts().into()),
                        fragment,
                    );
                    push::<(Px, Down, FragmentId)>(&mut out.inner, place)?;
                }
            }
            if let Kind::Letter(c, byte) = unit.kind
                && !(c == ' ' && unit.wide == 0)
                && let Some(run) = filling.run(number)
            {
                let by = self.lift(raise, unit.style, (up, down))?;
                writer.letter(&Letter {
                    run,
                    unit,
                    byte: (byte, c),
                    x,
                    wide,
                    raise: by,
                    wider,
                    shift,
                })?;
            }
            if let Kind::Placed(id) = unit.kind {
                push(&mut self.waiting, (id, px(x), top))?;
            }
            spans.go(number, unit, (x, wide));
            x = x.saturating_add(wide);
        }
        writer.end()?;
        // Those behind the last ink stand there.
        for number in ink_end..fit.end {
            if let Some(Kind::Placed(id)) =
                filling.paragraph.units.get(number).map(|unit| unit.kind)
            {
                push(&mut self.waiting, (id, px(x), top))?;
            }
        }
        let spans = self.put_spans(spans.done(), filling.room.1, (up, down), out)?;
        if fit.has_hyphen
            && let Some(last) = out.stretches.get_mut(first..).and_then(<[Stretch]>::last_mut)
        {
            last.has_hyphen = true;
        }
        let base = top.saturating_add(up.parts().into());
        out.first_base = out.first_base.or(Some(base));
        out.last_base = Some(base);
        let stretches = first..out.stretches.len();
        self.lines = self.lines.saturating_add(1);
        if self.lines > MAX_LINES {
            return Err(Error::Limit("the lines of a chapter"));
        }
        let height = add(up, down);
        push(&mut out.lines, Line { of: filling.of, top, height, base: up, stretches, spans })
    }

    /// Puts the elements of a line that are seen themselves where they stand.
    fn put_spans(
        &mut self,
        all: Vec<InLine>,
        room: Px,
        (up, down): (Px, Px),
        out: &mut Fragment,
    ) -> Result<std::ops::Range<usize>, Error> {
        let first = out.spans.len();
        for InLine { open, from, until, begins, ends, .. } in all {
            let style = self.measure.styled.style_of(open.style);
            let has_rules = style.text_decoration != Decoration::default();
            if !(is_seen(style) || has_rules) || until < from {
                continue;
            }
            // Its margins are not of it. It begins on the left, if it goes from left to right.
            let (on_left, on_right) =
                if style.direction == Direction::Ltr { (begins, ends) } else { (ends, begins) };
            let margin = |is_there: bool, size: Size| {
                let size = size.of(Some(room)).filter(|_| is_there);
                fine(size.unwrap_or_default())
            };
            let from = from.saturating_add(margin(on_left, style.margin_left));
            let until = until.saturating_sub(margin(on_right, style.margin_right));
            let raise = self.lift(open.raise, open.style, (up, down))?;
            let width = less(px(until), px(from));
            let (style, shift) = (open.style, open.shift);
            self.spans = self.spans.saturating_add(1);
            if self.spans > MAX_SPANS {
                return Err(Error::Limit("the elements that are seen in lines"));
            }
            push(&mut out.spans, Span { style, x: px(from), width, raise, begins, ends, shift })?;
        }
        Ok(first..out.spans.len())
    }

    /// How much higher than the line's letters something stands, now that it is known how high the line is.
    fn lift(&mut self, raise: Raise, id: StyleId, (up, down): (Px, Px)) -> Result<Px, Error> {
        Ok(match raise {
            Raise::By(by) => by,
            Raise::Top => less(up, self.metric(id)?.up),
            Raise::Bottom => less(self.metric(id)?.down, down),
        })
    }

    /// How high each unit of a line stands. What is open at its end stays so for the next.
    fn raises(
        &mut self,
        filling: &mut Filling<'_>,
        (start, end): (usize, usize),
    ) -> Result<Vec<Stand>, Error> {
        let root = Open { style: filling.own, raise: Raise::By(Px::default()), shift: NOWHERE };
        let mut all = Vec::new();
        for number in start..end {
            let Some(&unit) = filling.paragraph.units.get(number) else { break };
            let around = filling.open.last().copied().unwrap_or(root);
            let raise = match unit.kind {
                Kind::Open => {
                    let own = self.metric(unit.style)?;
                    let raise = self.raise(unit.style, around, (own.up, own.down))?;
                    let style = self.measure.styled.style_of(unit.style);
                    let (right, down) = if style.position == Position::Relative {
                        shifted(style, Some(filling.room.1))
                    } else {
                        NOWHERE
                    };
                    let shift = (add(around.shift.0, right), add(around.shift.1, down));
                    push(&mut filling.open, Open { style: unit.style, raise, shift })?;
                    (raise, shift)
                }
                Kind::Close => {
                    filling.open.pop();
                    (around.raise, around.shift)
                }
                Kind::Atom(_) => {
                    let height =
                        filling.atoms.get(&number).map_or_else(Default::default, Own::stands);
                    (self.raise(unit.style, around, height)?, around.shift)
                }
                Kind::Letter(..) | Kind::Break | Kind::Float(_) | Kind::Placed(_) => {
                    (around.raise, around.shift)
                }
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
        if !units.iter().any(|unit| making.is_ink(unit)) {
            return None;
        }
        let is_shown = |unit: &Unit| !unit.is_space() || making.is_kept(unit);
        Some(start.saturating_add(units.iter().position(is_shown)?))
    }

    /// Spaces behind the beginning of an element, at the beginning of a line, are not shown either.
    fn hide_spaces(&mut self, start: usize, making: &Making<'_, '_>) {
        for unit in self.paragraph.units.get_mut(start..).unwrap_or_default() {
            match unit.kind {
                Kind::Letter(' ', _) if !making.is_kept(unit) => unit.wide = 0,
                Kind::Open | Kind::Close | Kind::Float(_) | Kind::Placed(_) => {}
                Kind::Letter(..) | Kind::Break | Kind::Atom(_) => break,
            }
        }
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

    /// From where a line goes on to the right, and how much wider its spaces are made.
    fn aligned(
        &self,
        (start, end): (usize, usize),
        fit: Fit,
        (left, right): (Px, Px),
        indent: Px,
    ) -> (i64, i64) {
        let is_backward = self.paragraph.base == 1;
        let align = match self.style.text_align {
            TextAlign::Start if is_backward => TextAlign::Right,
            TextAlign::End if is_backward => TextAlign::Left,
            TextAlign::Start => TextAlign::Left,
            TextAlign::End => TextAlign::Right,
            TextAlign::CenterAll => TextAlign::Center,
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
            TextAlign::Left
            | TextAlign::Start
            | TextAlign::End
            | TextAlign::Justify
            | TextAlign::CenterAll => 0,
        };
        if align == TextAlign::Justify {
            let gaps = self.gaps(start, end);
            if fit.is_last || gaps == 0 {
                before = if is_backward { free } else { 0 };
            } else {
                wider = free.checked_div(gaps).unwrap_or(0);
                let widest = self.style.font_size.parts().saturating_mul(WIDEST_QUARTERS) / 4;
                if wider > widest {
                    // (Words are not divided here, so some lines have few: torn apart they are harder to read.)
                    (wider, before) = (0, if is_backward { free } else { 0 });
                }
            }
        }
        // (The indent is where the text begins: on the right, if it goes from there.)
        let mut x = fine(left).saturating_add(before);
        if !is_backward {
            x = x.saturating_add(fine(indent));
        }
        (x, wider)
    }

    /// How many places of a line can be made wider: none is behind its last letter.
    fn gaps(&self, start: usize, end: usize) -> i64 {
        let count = (start..end.saturating_sub(1)).filter(|at| self.is_gap(*at)).count();
        i64::try_from(count).unwrap_or(i64::MAX)
    }

    /// Whether what is behind a unit can be made wider to fill a line.
    fn is_gap(&self, number: usize) -> bool {
        let mut units = self.paragraph.units.get(number..).unwrap_or_default().iter();
        let Some(Unit { kind: Kind::Letter(c, _), wide, .. }) = units.next() else { return false };
        if *c == ' ' && *wide == 0 {
            return false;
        }
        let next = units.find_map(|unit| match unit.kind {
            Kind::Letter(c, _) => Some(Some(c)),
            Kind::Break | Kind::Atom(_) => Some(None),
            Kind::Open | Kind::Close | Kind::Float(_) | Kind::Placed(_) => None,
        });
        opens(*c, next.flatten())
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
    shift: (Px, Px),
}

/// Puts letters together that stand side by side and are alike.
struct Writer<'o> {
    /// The stretch that is not ended: from which unit its run is, and where it ends.
    open: Option<(Stretch, usize, i64)>,
    out: &'o mut Vec<Stretch>,
}

impl Writer<'_> {
    fn letter(&mut self, letter: &Letter<'_>) -> Result<(), Error> {
        let Letter { run, unit, byte: (start, c), x, wide, raise, wider, shift } = *letter;
        if c == '\t' {
            // How far it goes is known here only, and there is nothing to see of it: none is within a stretch.
            return self.end();
        }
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
            shift,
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

/// An element in a line, and how far it goes from left to right.
#[derive(Debug, Clone, Copy)]
struct InLine {
    open: Open,
    from: i64,
    until: i64,
    /// Whether it begins and ends in this line.
    begins: bool,
    ends: bool,
    /// The element that it is in, if that is in the line too.
    within: Option<usize>,
}

/// The elements of a line, the outer ones first.
#[derive(Debug, Default)]
struct Spans {
    all: Vec<InLine>,
    /// Which of them each unit is in directly, from the line's first on.
    of: Vec<Option<usize>>,
    first: usize,
}

impl Spans {
    /// Those that are open where a line begins.
    fn new(open: &[Open]) -> Self {
        let one = |(at, open): (usize, &Open)| InLine {
            open: *open,
            from: i64::MAX,
            until: i64::MIN,
            begins: false,
            ends: false,
            within: at.checked_sub(1),
        };
        Self { all: open.iter().enumerate().map(one).collect(), ..Self::default() }
    }

    /// Finds what the units of a line are in.
    fn find(
        &mut self,
        filling: &Filling<'_>,
        (start, end): (usize, usize),
        raises: &[Stand],
    ) -> Result<(), Error> {
        self.first = start;
        let mut open: Vec<usize> = (0..self.all.len()).collect();
        for (number, &(raise, shift)) in (start..end).zip(raises) {
            let Some(unit) = filling.paragraph.units.get(number) else { break };
            if unit.kind == Kind::Open {
                let own = InLine {
                    open: Open { style: unit.style, raise, shift },
                    from: i64::MAX,
                    until: i64::MIN,
                    begins: true,
                    ends: false,
                    within: open.last().copied(),
                };
                push(&mut open, self.all.len())?;
                push(&mut self.all, own)?;
            }
            push(&mut self.of, open.last().copied())?;
            if unit.kind == Kind::Close
                && let Some(one) = open.pop().and_then(|at| self.all.get_mut(at))
            {
                one.ends = true;
            }
        }
        Ok(())
    }

    /// Takes a unit in its place into what it is in.
    fn go(&mut self, number: usize, unit: &Unit, (x, wide): (i64, i64)) {
        let at = number.checked_sub(self.first).and_then(|at| *self.of.get(at)?);
        let Some(one) = at.and_then(|at| self.all.get_mut(at)) else { return };
        if !matches!(unit.kind, Kind::Float(_) | Kind::Placed(_)) {
            one.from = one.from.min(x);
            one.until = one.until.max(x.saturating_add(wide));
        }
    }

    /// All of them, each as far as what is in it goes.
    fn done(mut self) -> Vec<InLine> {
        for at in (0..self.all.len()).rev() {
            let Some(&InLine { from, until, within, .. }) = self.all.get(at) else { continue };
            if let Some(outer) = within.and_then(|at| self.all.get_mut(at)) {
                outer.from = outer.from.min(from);
                outer.until = outer.until.max(until);
            }
        }
        self.all
    }
}
