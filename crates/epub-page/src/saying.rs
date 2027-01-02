//! What a page says and where it leads: its letters, for selecting and searching, and its links. The page is gone over as it is to paint it,
//! but nothing is painted.

use crate::flow::{Area, Fragment, Line, Mark, Stretch};
use crate::paint::Painter;
use crate::places::Places;
use crate::walk::{Place, Sides, Visit, Window, pixels};
use mainsheet_css::Style;
use mainsheet_raster::{Budget, Exhausted, Point};
use mainsheet_text::{Letter, PageText, Reader};

/// The most links that are met on a page, as for PDF: far more than fit on one.
const MAX_LINKS: usize = 1 << 16;

/// Where a link can be met: its least x and y, then its greatest, in points from the page's top left; and its number in the chapter.
#[derive(Debug, Clone, Copy)]
struct Met {
    area: [f64; 4],
    link: usize,
}

/// What a page says.
#[derive(Debug, Default)]
pub struct Said {
    pub text: PageText,
    links: Vec<Met>,
}

impl Said {
    /// The link at a place, in points from the page's top left: its number in the chapter.
    #[must_use]
    pub fn link_at(&self, x: f64, y: f64) -> Option<usize> {
        let met = self.links.iter().rfind(|met| {
            let [left, top, right, bottom] = met.area;
            (left..=right).contains(&x) && (top..=bottom).contains(&y)
        });
        met.map(|met| met.link)
    }
}

/// Goes over a page to find that out. Its places are in points.
pub(crate) struct Saying<'s, 'a> {
    pub(crate) painter: &'s mut Painter<'a>,
    pub(crate) places: &'s Places,
    pub(crate) budget: &'s mut Budget,
    /// The paper, in points: what is beside it is not seen.
    paper: (f64, f64),
    /// Each letter with its byte in the text.
    letters: Vec<(u32, Vec<char>, Letter)>,
    links: Vec<Met>,
}

impl<'s, 'a> Saying<'s, 'a> {
    pub(crate) fn new(
        painter: &'s mut Painter<'a>,
        places: &'s Places,
        budget: &'s mut Budget,
        paper: (f64, f64),
    ) -> Self {
        Self { painter, places, budget, paper, letters: Vec::new(), links: Vec::new() }
    }

    pub(crate) fn done(mut self) -> Said {
        // They are read as the book has them, and not as they are painted: what stands in a box within a line comes in its place.
        self.letters.sort_by_key(|(byte, ..)| *byte);
        let mut reader = Reader::default();
        for (_, says, letter) in &self.letters {
            reader.glyph(says, *letter);
        }
        Said { text: PageText::new(reader.finish()), links: self.links }
    }

    /// A part of the page that leads somewhere. What goes on from the last one is one with it.
    fn meet(&mut self, link: usize, area: [f64; 4]) {
        /// What may lie between two letters of a word, in points: nothing but what rounding leaves.
        const SLACK: f64 = 0.1;
        let [left, top, right, bottom] = area;
        if let Some(last) = self.links.last_mut().filter(|last| last.link == link)
            && (last.area[1], last.area[3]) == (top, bottom)
            && left <= last.area[2] + SLACK
            && right >= last.area[0] - SLACK
        {
            last.area = [last.area[0].min(left), top, last.area[2].max(right), bottom];
        } else if self.links.len() < MAX_LINKS {
            self.links.push(Met { area, link });
        }
    }

    fn stretch(
        &mut self,
        stretch: &Stretch,
        style: &Style,
        (mut x, y): (f64, f64),
        place: Place,
    ) -> Result<(), Exhausted> {
        let boxes = self.painter.boxes;
        let text = boxes.text(stretch.start, stretch.end.saturating_sub(stretch.start));
        let shaped = self.painter.shaped(stretch, text, style, self.budget)?;
        let Some((glyphs, wider)) = shaped else { return Ok(()) };
        let fonts = &self.painter.letters.fonts;
        let Some(face) = fonts.face(stretch.font.font) else { return Ok(()) };
        let unit = stretch.size.pixels() / f64::from(face.units_per_em().max(1));
        let heights = fonts.heights(stretch.font.font, stretch.size);
        let (above, below) = (heights.above.pixels(), heights.below.pixels());
        let letters: Vec<(usize, char)> = text.char_indices().collect();
        let size = stretch.size.pixels() * place.to_device.a;
        // The letters that have glyphs of their own.
        let mut begun: Vec<usize> = glyphs.iter().map(|glyph| glyph.cluster).collect();
        begun.sort_unstable();
        // All glyphs of a letter together, and with them letters that have none of their own: those of a ligature.
        for of_one in glyphs.chunk_by(|a, b| a.cluster == b.cluster) {
            let Some(first) = of_one.first() else { continue };
            let Some(Some(more)) = wider.get(first.cluster) else { continue };
            let wide: f64 = of_one.iter().map(|glyph| f64::from(glyph.advance) * unit).sum();
            let next = begun.partition_point(|at| *at <= first.cluster);
            let end = begun.get(next).copied().unwrap_or(letters.len());
            let said = letters.get(first.cluster..end).unwrap_or_default();
            let point = |x: f64, y: f64| place.to_device.apply(Point::new(x, y));
            let (at, along) = (point(x, y), Point::new(wide * place.to_device.a, 0.0));
            let (low, high) = (point(x, y + below), point(x, y - above));
            let says: Vec<char> = said.iter().map(|(_, c)| *c).collect();
            x += wide + more;
            let byte = said.first().and_then(|(byte, _)| u32::try_from(*byte).ok());
            let byte = stretch.start.saturating_add(byte.unwrap_or(0));
            // One is seen if its middle is.
            let middle = (at.x + along.x / 2.0, f64::midpoint(low.y, high.y));
            let is_in = |[left, top, right, bottom]: Sides| {
                (left..=right).contains(&middle.0) && (top..=bottom).contains(&middle.1)
            };
            if !is_in([0.0, 0.0, self.paper.0, self.paper.1]) || !place.seen.is_none_or(is_in) {
                continue;
            }
            self.letters.push((byte, says, Letter { says: ' ', at, along, low, high, size }));
            if let Some(link) = self.places.link_at(byte) {
                self.meet(link, [high.x, high.y, low.x + along.x, low.y]);
            }
        }
        Ok(())
    }
}

impl Visit for Saying<'_, '_> {
    fn spend(&mut self, units: usize) -> Result<(), Exhausted> {
        self.budget.spend_usize(units)
    }

    /// A box that is in a link, or is one itself.
    fn area(&mut self, area: &Area, place: Place, window: &Window) -> Result<(), Exhausted> {
        let node = self.painter.boxes.get(area.of).and_then(|block| block.node);
        let Some(link) = node.and_then(|node| self.places.link_of(node)) else { return Ok(()) };
        let bottom = area.top.saturating_add(area.height);
        if window.meets(place.stand.down(area.top), place.stand.down(bottom)) {
            let (left, right) = (area.x.pixels(), area.x.pixels() + area.width.pixels());
            let from = place.to_device.apply(Point::new(left, pixels(area.top)));
            let to = place.to_device.apply(Point::new(right, pixels(bottom)));
            self.meet(link, [from.x, from.y, to.x, to.y]);
        }
        Ok(())
    }

    fn line(&mut self, of: &Fragment, line: &Line, place: Place) -> Result<(), Exhausted> {
        let base = pixels(line.top) + line.base.pixels();
        let styled = self.painter.styled;
        for stretch in of.stretches.get(line.stretches.clone()).unwrap_or_default() {
            let style = styled.style_of(stretch.style);
            if style.is_visible {
                let y = base - stretch.raise.pixels() + stretch.shift.1.pixels();
                let x = stretch.x.pixels() + stretch.shift.0.pixels();
                self.stretch(stretch, style, (x, y), place)?;
            }
        }
        Ok(())
    }

    /// (It is no text of the book.)
    fn mark(&mut self, _mark: &Mark, _place: Place) -> Result<(), Exhausted> {
        Ok(())
    }
}
