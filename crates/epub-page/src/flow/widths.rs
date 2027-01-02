//! How narrow a box can be, and how wide it would like to be: asked only of what takes its width from what is in it.

use super::{Making, Pads, add, px, stated_width};
use crate::paragraph::{Kind, Paragraph, Unit};
use crate::{BoxId, Error, Inside, Item, StyleId, spend};
use mainsheet_css::{Px, Size};
use paranoid_unicode::Break;
use std::collections::BTreeMap;

/// Units of work for a box.
const BOX_WORK: u64 = 400;

/// The answers, each found once.
#[derive(Debug, Default)]
pub(super) struct Widths(BTreeMap<BoxId, (Px, Px)>);

impl Making<'_, '_> {
    /// The least and the greatest width of what is in a box.
    pub(super) fn widths(&mut self, id: BoxId) -> Result<(Px, Px), Error> {
        if let Some(&known) = self.widths.0.get(&id) {
            return Ok(known);
        }
        spend(self.measure.meter, BOX_WORK)?;
        let none = (Px::default(), Px::default());
        let Some(block) = self.measure.boxes.get(id) else { return Ok(none) };
        let style = self.measure.styled.style_of(block.style);
        let found = match &block.inside {
            Inside::Lines(items) => self.line_widths(items, block.style)?,
            Inside::Blocks(blocks) => {
                let mut all = none;
                for inner in blocks {
                    let (least, most) = self.outer(*inner)?;
                    all = (all.0.max(least), all.1.max(most));
                }
                all
            }
            Inside::Picture(picture) => {
                let (width, _) = self.picture(style, picture, None);
                // One that may be made smaller to fit asks for nothing.
                let gives = |size| matches!(size, Size::Percent(_));
                let least =
                    if gives(style.width) || gives(style.max_width) { none.0 } else { width };
                (least, width)
            }
            // (With its borders and padding: what those are depends on its cells.)
            Inside::Table(table) => self.table_widths(id, table)?,
        };
        self.widths.0.insert(id, found);
        Ok(found)
    }

    /// The same of a box with its margins, borders and paddings.
    pub(super) fn outer(&mut self, id: BoxId) -> Result<(Px, Px), Error> {
        let (least, most) = self.widths(id)?;
        let Some(block) = self.measure.boxes.get(id).filter(|block| !block.is_nameless) else {
            return Ok((least, most));
        };
        let style = self.measure.styled.style_of(block.style);
        let pads = Pads::new(style, None);
        let of = |size: Size| size.of(None).unwrap_or_default();
        let margins = add(of(style.margin_left), of(style.margin_right));
        if let Inside::Table(_) = block.inside {
            return Ok((add(least, margins), add(most, margins)));
        }
        let beside = add(pads.across(), margins);
        let is_fixed = matches!(style.width, Size::Fixed(_));
        let (least, most) = if is_fixed && !matches!(block.inside, Inside::Picture(_)) {
            let stated = stated_width(style, Px::default(), pads).unwrap_or_default();
            (stated, stated)
        } else {
            let limit = if let Size::Fixed(limit) = style.max_width { limit } else { Px::MOST };
            (least.min(limit), most.min(limit))
        };
        Ok((add(least, beside), add(most, beside)))
    }

    fn line_widths(&mut self, items: &[Item], own: StyleId) -> Result<(Px, Px), Error> {
        let paragraph = Paragraph::new(items, (own, own), None, &mut self.measure)?;
        // What stands since the last place where a line may end, and since the last where it must: as far as the last ink, and with
        // the spaces behind it.
        let (mut word, mut line) = (Ink::default(), Ink::default());
        let (mut least, mut most, mut floats) = (0, 0, 0i64);
        if let Size::Fixed(indent) = self.measure.styled.style_of(own).text_indent {
            let indent = crate::paragraph::fine(indent);
            (word, line) = (Ink { ink: indent, all: indent }, Ink { ink: indent, all: indent });
        }
        for unit in &paragraph.units {
            if unit.end != Break::No {
                least = least.max(word.ink);
                word = Ink::default();
            }
            let wide = match unit.kind {
                Kind::Atom(id) => {
                    let (narrow, wide) = self.outer(id)?;
                    let (narrow, wide) =
                        (crate::paragraph::fine(narrow), crate::paragraph::fine(wide));
                    word.go(narrow, unit, false);
                    line.go(wide, unit, false);
                    continue;
                }
                Kind::Float(id) => {
                    let (narrow, wide) = self.outer(id)?;
                    least = least.max(crate::paragraph::fine(narrow));
                    floats = floats.saturating_add(crate::paragraph::fine(wide));
                    continue;
                }
                Kind::Break => {
                    least = least.max(word.ink);
                    most = most.max(line.ink);
                    (word, line) = (Ink::default(), Ink::default());
                    continue;
                }
                Kind::Letter(..) | Kind::Open | Kind::Close => unit.wide,
                Kind::Placed(_) => continue,
            };
            let is_kept = self.is_kept(unit);
            word.go(wide, unit, is_kept);
            line.go(wide, unit, is_kept);
        }
        let most = most.max(line.ink).saturating_add(floats);
        // (To the next part up, so that what fits by this does fit.)
        let up = |fine: i64| px(fine.saturating_add(crate::paragraph::FINE / 2));
        Ok((up(least.max(word.ink)), up(most)))
    }
}

/// How far a line goes: to the end of its last ink, and with the spaces behind that.
#[derive(Debug, Clone, Copy, Default)]
struct Ink {
    ink: i64,
    all: i64,
}

impl Ink {
    fn go(&mut self, wide: i64, unit: &Unit, is_kept: bool) {
        if unit.is_space() && !is_kept && self.all == 0 {
            return;
        }
        self.all = self.all.saturating_add(wide);
        if !unit.hangs() {
            self.ink = self.all;
        }
    }
}
