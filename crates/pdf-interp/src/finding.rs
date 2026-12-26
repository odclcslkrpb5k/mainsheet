//! What is asked of a page's text: what lies between two places, where a word is, and which part of the
//! page that covers.

use std::ops::Range;

use mainsheet_pdf_syntax::{Document, Page};
use mainsheet_raster::Point;

use crate::layers::Switched;
use crate::reading::Letter;

/// Places one search finds on a page, at most.
const MAX_FOUND: usize = 1 << 14;

/// Boxes that show one part of the text, at most: a page has some hundred lines.
const MAX_BOXES: usize = 1 << 12;

/// A line is level (or upright) if it strays less than this part of its length from it: half a degree.
const LEVEL: f64 = 0.01;

/// The text of a page.
#[derive(Debug, Default)]
pub struct PageText {
    letters: Vec<Letter>,
}

/// What a selection is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Letters,
    Words,
    Lines,
}

/// A part of the page: its least x and y, then its greatest, in points from the top left as shown.
pub type Bounds = [f64; 4];

impl PageText {
    /// Reads `page`, at the cost of no more than a page drawn at the default resolution.
    #[must_use]
    pub fn of(doc: &Document<'_>, page: &Page) -> Self {
        Self::switched(doc, page, &Switched::default())
    }

    /// The same, with the layers that were `switched` as they are now.
    #[must_use]
    pub fn switched(doc: &Document<'_>, page: &Page, switched: &Switched) -> Self {
        Self { letters: crate::interp::read_page(doc, page, switched) }
    }

    /// How many letters it has, spaces and line ends included.
    #[must_use]
    pub fn len(&self) -> usize {
        self.letters.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.letters.is_empty()
    }

    /// What the letters `part` say, a line's end between lines.
    #[must_use]
    pub fn text(&self, part: Range<usize>) -> String {
        self.letters.get(part).unwrap_or_default().iter().map(|l| l.says).collect()
    }

    /// The letters between two places of the page, in points from its top left as shown, in the order they
    /// are read: whole words or lines if `unit` says so.
    #[must_use]
    pub fn between(&self, from: (f64, f64), to: (f64, f64), unit: Unit) -> Range<usize> {
        let point = |(x, y): (f64, f64)| self.nearest(Point::new(x, y));
        let (Some(from), Some(to)) = (point(from), point(to)) else { return 0..0 };
        let reach = |(letter, second_half): (usize, bool)| match unit {
            Unit::Letters => {
                let place = if second_half { letter.saturating_add(1) } else { letter };
                place..place
            }
            Unit::Words => {
                // A word's letters, or else a run of the same kind: blanks, or signs.
                let kind = |l: &Letter| (l.says.is_alphanumeric(), l.says.is_whitespace());
                let own = self.letters.get(letter).map(kind);
                self.around(letter, |l| l.says != '\n' && Some(kind(l)) == own)
            }
            Unit::Lines => self.around(letter, |l| l.says != '\n'),
        };
        let (a, b) = (reach(from), reach(to));
        a.start.min(b.start)..a.end.max(b.end)
    }

    /// The letters about `letter` as far as `belongs` holds.
    fn around(&self, letter: usize, belongs: impl Fn(&Letter) -> bool) -> Range<usize> {
        let (before, after) = self.letters.split_at_checked(letter).unwrap_or_default();
        let before = before.iter().rev().take_while(|l| belongs(l)).count();
        let after = after.iter().take_while(|l| belongs(l)).count();
        letter.saturating_sub(before)..letter.saturating_add(after)
    }

    /// The letter nearest to `p`, and whether `p` is nearer to its end than to its beginning.
    fn nearest(&self, p: Point) -> Option<(usize, bool)> {
        let mut best: Option<(f64, usize, bool)> = None;
        for (index, letter) in self.letters.iter().enumerate() {
            if letter.says == '\n' {
                continue;
            }
            let length = letter.along.length();
            let way = letter.along.with_length(1.0).unwrap_or(Point::new(1.0, 0.0));
            let up = letter.high - letter.low;
            let height = up.length();
            let on = (p - letter.at).dot(way);
            let above = up.with_length(1.0).map_or(0.0, |u| (p - letter.low).dot(u));
            let outside = |v: f64, end: f64| if v < 0.0 { -v } else { (v - end).max(0.0) };
            let distance = outside(on, length).hypot(outside(above, height));
            if best.is_none_or(|(least, _, _)| distance < least) {
                best = Some((distance, index, on > length / 2.0));
            }
        }
        best.map(|(_, index, second_half)| (index, second_half))
    }

    /// The parts of the page that the letters `part` cover: a box for each line that is level or upright,
    /// one for each letter of any other.
    #[must_use]
    pub fn bounds(&self, part: Range<usize>) -> Vec<Bounds> {
        let mut boxes: Vec<Bounds> = Vec::new();
        for line in self.letters.get(part).unwrap_or_default().split(|l| l.says == '\n') {
            let level = line.iter().all(|l| {
                let Point { x, y } = l.along;
                x.abs().min(y.abs()) <= LEVEL * x.abs().max(y.abs())
            });
            let around = |letters: &[Letter]| {
                let corners = letters.iter().flat_map(Letter::corners);
                corners.fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |[a, b, c, d], p| {
                    [a.min(p.x), b.min(p.y), c.max(p.x), d.max(p.y)]
                })
            };
            let size = if level { line.len().max(1) } else { 1 };
            boxes.extend(line.chunks(size).map(around));
            if boxes.len() >= MAX_BOXES {
                boxes.truncate(MAX_BOXES);
                break;
            }
        }
        boxes
    }

    /// Where `wanted` is, in the order of the page: whatever the case, the kind of quotes, and how lines and
    /// spaces fall. A word broken at a line's end is found with its hyphen and without.
    #[must_use]
    pub fn find(&self, wanted: &str) -> Vec<Range<usize>> {
        let mut words = Vec::new();
        for word in wanted.split_whitespace() {
            if !words.is_empty() {
                words.push(' ');
            }
            words.extend(word.chars().flat_map(alike));
        }
        let wanted = words;
        if wanted.is_empty() {
            return Vec::new();
        }
        let page = self.even();
        let mut found: Vec<Range<usize>> = Vec::new();
        let mut rest = page.as_slice();
        while let Some((_, after)) = rest.split_first()
            && found.len() < MAX_FOUND
        {
            rest = if let Some((range, left)) = matched(rest, &wanted) {
                found.push(range);
                left
            } else {
                after
            };
        }
        found
    }

    /// The page as it is searched: each letter made even with those that count as the same, and blanks in a
    /// row one.
    fn even(&self) -> Vec<Even> {
        let mut page: Vec<Even> = Vec::with_capacity(self.letters.len());
        for (index, letter) in self.letters.iter().enumerate() {
            if letter.says.is_whitespace() {
                let ends_line = letter.says == '\n';
                match page.last_mut().filter(|l| l.says == ' ') {
                    Some(blank) => blank.ends_line |= ends_line,
                    None => page.push(Even { says: ' ', index, ends_line }),
                }
            } else {
                page.extend(alike(letter.says).map(|says| Even { says, index, ends_line: false }));
            }
        }
        page
    }
}

/// A letter as it is compared, and where it is in the page's letters.
#[derive(Debug, Clone, Copy)]
struct Even {
    says: char,
    index: usize,
    /// A blank with a line's end in it.
    ends_line: bool,
}

/// If `page` begins with `wanted`: the letters that are it, and what follows.
fn matched<'p>(page: &'p [Even], wanted: &[char]) -> Option<(Range<usize>, &'p [Even])> {
    let start = page.first()?.index;
    let mut rest = page;
    let mut wanted = wanted.iter().peekable();
    loop {
        let (here, after) = rest.split_first()?;
        let ends_line = |rest: &[Even]| rest.first().is_some_and(|l| l.ends_line);
        let past_blank = |rest: &'p [Even]| rest.split_first().map_or(rest, |(_, after)| after);
        if Some(&here.says) == wanted.peek().copied() {
            wanted.next();
            let Some(next) = wanted.peek() else {
                return Some((start..here.index.saturating_add(1), after));
            };
            // The line's end after a hyphen is not in what was typed.
            let skip = here.says == '-' && ends_line(after) && **next != ' ';
            rest = if skip { past_blank(after) } else { after };
        } else if here.says == '-' && ends_line(after) && here.index != start {
            // A hyphen that only breaks the word.
            rest = past_blank(after);
        } else {
            return None;
        }
    }
}

/// `letter` as it is compared: small, plain quotes and hyphens; nothing for a hyphen that does not show.
fn alike(letter: char) -> impl Iterator<Item = char> {
    let letter = match letter {
        '\u{2018}' | '\u{2019}' => '\'',
        '\u{201c}' | '\u{201d}' => '"',
        // The soft hyphen shows, and is kept in a page, where a line ends after it.
        '\u{ad}' | '\u{2010}' | '\u{2011}' => '-',
        other => other,
    };
    letter.to_lowercase()
}
