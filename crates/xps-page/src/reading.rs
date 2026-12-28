//! What a page says and where it leads: its letters, for selecting and searching, and its links. The page is gone through as it
//! is to draw it, but nothing is painted. Drawings within brushes are left out: they are no place a link may lead to or from
//! (ECMA-388 §16.2.1), and their letters are part of a picture.

use crate::fonts::Fonts;
use crate::shapes::{Shape, transform};
use crate::text::{Run, Stand};
use crate::{Error, POINTS_PER_INCH, READ_WORK, UNITS_PER_INCH};
use mainsheet_raster::{Budget, Path, Point, Segment, Transform};
use mainsheet_text::{Letter, PageText, Reader, apart};
use mainsheet_xps_syntax::{Attribute, Element, NodeId, Package, Page, PartId, Tree, values};

/// Units of work for an element, besides what is in it.
const ELEMENT_WORK: u64 = 200;
/// The most links of a page, as for PDF: far more than fit on one.
const MAX_LINKS: usize = 1 << 16;
/// How far beside a line it can still be met, in points: half the width of the thinnest that a pointer finds.
const ROOM: f64 = 1.0;

/// A part of the page: its least x and y, then its greatest, in points from the top left.
type Area = [f64; 4];

/// Nothing yet.
const NOWHERE: Area = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];

fn with(area: Area, p: Point) -> Area {
    let [left, top, right, bottom] = area;
    [left.min(p.x), top.min(p.y), right.max(p.x), bottom.max(p.y)]
}

fn common(a: Area, b: Area) -> Area {
    let ([a0, a1, a2, a3], [b0, b1, b2, b3]) = (a, b);
    [a0.max(b0), a1.max(b1), a2.min(b2), a3.min(b3)]
}

/// The box around a path, by its corners and control points.
fn around(path: &Path, to_page: &Transform, area: Area) -> Area {
    path.segments().iter().fold(area, |area, segment| {
        let points: &[Point] = match segment {
            Segment::MoveTo(p) | Segment::LineTo(p) => &[*p],
            Segment::CurveTo(a, b, p) => &[*a, *b, *p],
            Segment::Close => &[],
        };
        points.iter().fold(area, |area, p| with(area, to_page.apply(*p)))
    })
}

/// A link: where it can be met, and what it says of where it leads, in which part.
#[derive(Debug, Clone)]
pub(crate) struct Link {
    area: Area,
    pub(crate) from: PartId,
    pub(crate) reference: String,
}

/// What a page says.
#[derive(Debug, Default)]
pub struct Said {
    pub text: PageText,
    pub(crate) links: Vec<Link>,
}

impl Said {
    /// The topmost link at a place, in points from the page's top left.
    #[must_use]
    pub fn link_at(&self, x: f64, y: f64) -> Option<usize> {
        self.links.iter().rposition(|link| {
            let [left, top, right, bottom] = link.area;
            (left..=right).contains(&x) && (top..=bottom).contains(&y)
        })
    }
}

/// Goes through a page.
pub(crate) fn read(
    package: &Package<'_>,
    page: &Page,
    fonts: &mut Fonts,
    budget: &mut Budget,
) -> Result<Said, Error> {
    let scale = POINTS_PER_INCH / UNITS_PER_INCH;
    let to_page = Transform::new(scale, 0.0, 0.0, scale, 0.0, 0.0);
    let everywhere = [f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY];
    let mut walk = Walk {
        package,
        tree: &page.tree,
        fonts,
        budget,
        reader: Reader::default(),
        links: Vec::new(),
    };
    walk.content(page.root, &to_page, everywhere, None)?;
    Ok(Said { text: PageText::new(walk.reader.finish()), links: walk.links })
}

struct Walk<'w, 'a> {
    package: &'w Package<'a>,
    tree: &'w Tree,
    fonts: &'w mut Fonts,
    budget: &'w mut Budget,
    reader: Reader,
    links: Vec<Link>,
}

/// The link of an element or of a canvas around it: what it says, and in which part.
type Leads<'w> = Option<(PartId, &'w str)>;

impl<'w> Walk<'w, '_> {
    /// `seen` is the box within which something shows.
    fn content(
        &mut self,
        node: NodeId,
        to_page: &Transform,
        seen: Area,
        leads: Leads<'w>,
    ) -> Result<(), Error> {
        let tree = self.tree;
        for (child, element) in tree.children(node) {
            if !matches!(element, Element::Canvas | Element::Path | Element::Glyphs) {
                continue;
            }
            self.budget.spend(ELEMENT_WORK)?;
            self.budget.spend_usize(tree.weight(child).saturating_mul(READ_WORK))?;
            let own = transform(tree, child, Attribute::RenderTransform, self.budget)?
                .unwrap_or(Transform::IDENTITY);
            let to_page = own.then(to_page);
            if to_page.invert().is_none() {
                continue;
            }
            let own = tree.attribute(child, Attribute::FixedPageNavigateUri);
            let leads = own.and_then(|uri| Some((tree.part(child)?, uri))).or(leads);
            let seen = match tree.value(child, Attribute::Clip) {
                None => seen,
                Some(value) => {
                    let shape = Shape::of(tree, value, self.budget)?;
                    common(seen, around(&shape.fill, &to_page, NOWHERE))
                }
            };
            if element == Element::Canvas {
                self.content(child, &to_page, seen, leads)?;
                continue;
            }
            let area = if element == Element::Glyphs {
                self.glyphs(child, &to_page)?
            } else if leads.is_some() {
                self.path(child, &to_page)?
            } else {
                continue;
            };
            self.link(common(area, seen), leads)?;
        }
        Ok(())
    }

    fn link(&mut self, area: Area, leads: Leads<'_>) -> Result<(), Error> {
        let Some((from, reference)) = leads else { return Ok(()) };
        let [left, top, right, bottom] = area;
        if left > right || top > bottom || self.links.len() >= MAX_LINKS {
            return Ok(());
        }
        // Copied for each element of a canvas.
        self.budget.spend_usize(reference.len())?;
        self.links.push(Link { area, from, reference: reference.to_owned() });
        Ok(())
    }

    fn path(&mut self, node: NodeId, to_page: &Transform) -> Result<Area, Error> {
        let Some(data) = self.tree.value(node, Attribute::Data) else { return Ok(NOWHERE) };
        let shape = Shape::of(self.tree, data, self.budget)?;
        let mut area = around(&shape.fill, to_page, NOWHERE);
        if self.tree.value(node, Attribute::Stroke).is_some() {
            let thick = self.tree.attribute(node, Attribute::StrokeThickness);
            let half = thick.and_then(values::number).unwrap_or(1.0) / 2.0;
            let scale = to_page.a.hypot(to_page.b).max(to_page.c.hypot(to_page.d));
            let room = (half * scale).max(ROOM);
            for part in &shape.strokes {
                let [left, top, right, bottom] = around(&part.path, to_page, NOWHERE);
                let corners =
                    [Point::new(left - room, top - room), Point::new(right + room, bottom + room)];
                area = corners.into_iter().fold(area, with);
            }
        }
        Ok(area)
    }

    fn glyphs(&mut self, node: NodeId, to_page: &Transform) -> Result<Area, Error> {
        let run = Run::of(self.tree, node);
        let font = self.fonts.of(self.package, self.tree, node, self.budget)?;
        let (reader, size) = (&mut self.reader, run.size());
        let mut area = NOWHERE;
        let mut each = |says: &str, stand: Stand| {
            let Stand { at: Point { x, y }, wide, reach: (below, above) } = stand;
            let on = |x: f64, y: f64| to_page.apply(Point::new(x, y));
            let at = on(x, y);
            let letter = Letter {
                says: ' ',
                at,
                along: on(x + wide, y) - at,
                low: on(x, y + below),
                high: on(x, y - above),
                size: (on(x, y - size) - at).length(),
            };
            area = letter.corners().into_iter().fold(area, with);
            let letters: Vec<char> =
                says.chars().filter(|c| !c.is_control()).flat_map(apart).collect();
            if !letters.is_empty() {
                reader.glyph(&letters, letter);
            }
        };
        run.letters(font, self.budget, &mut each)?;
        Ok(area)
    }
}
