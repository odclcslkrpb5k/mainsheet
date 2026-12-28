//! Drawing the elements of a page, one over the other (ECMA-388 §18.5).

use crate::brushes;
use crate::colour::tint;
use crate::fonts::Fonts;
use crate::shapes::{Shape, transform};
use crate::text::{BOLDER, Run};
use crate::{Error, Features, Rendered, Viewport};
use mainsheet_raster::{
    Area, Brush, Budget, Clip, End, FillRule, Group, Ink, Inside, Join, Nib, Path, Picture, Pixmap,
    Rgb, Stretch, Tiles, Transform, Within, clip_to_mask, paint_group, paint_with, visible_area,
};
use mainsheet_xps_syntax::{
    Attribute, Element, Error as SyntaxError, NodeId, Package, Page, Tree, Value, values,
};

/// Units of work for an element, besides what it draws.
const ELEMENT_WORK: u64 = 200;
/// And for each segment of a path: read again from its text, and copied.
const SEGMENT_WORK: usize = 30;
/// And for a drawing that is used as a brush, each time it is.
const BRUSH_WORK: u64 = 1000;
/// The most drawings in brushes in each other (docs/plan-xps.md §5).
const MAX_NESTING: u32 = 16;
/// How many times as many pixels as can be seen a drawing's picture may have, before it is drawn in its places instead.
const LARGER: f64 = 2.0;
/// How many times as many pixels along a side a drawing's picture has where they do not fall on the page's own.
const FINER: f64 = 2.0;
/// What stands for a picture that cannot be shown: light grey.
const MISSING: Rgb = Rgb([0xD0; 3]);
/// Miters of letters made bolder: as far as those of ordinary sharp corners go.
const BOLD_MITER: f64 = 4.0;

/// What a page is drawn from.
pub(crate) struct Source<'s, 'a> {
    pub(crate) package: &'s Package<'a>,
    pub(crate) page: &'s Page,
    pub(crate) fonts: &'s mut Fonts,
}

/// Draws a page.
pub(crate) fn page(
    source: Source<'_, '_>,
    to_device: &Transform,
    viewport: Viewport,
    budget: Budget,
) -> Result<Rendered, Error> {
    let pixmap =
        Pixmap::new(viewport.width, viewport.height, Rgb::WHITE).ok_or(Error::OutOfMemory)?;
    let whole = budget.remaining();
    let Source { package, page, fonts } = source;
    let mut painter = Painter {
        package,
        tree: &page.tree,
        fonts,
        pixmap,
        budget,
        features: Features::default(),
        nesting: 0,
    };
    painter.content(page.root, to_device, &Clip::none())?;
    let work = whole.saturating_sub(painter.budget.remaining());
    Ok(Rendered { pixmap: painter.pixmap, features: painter.features, work })
}

struct Painter<'p, 'a> {
    package: &'p Package<'a>,
    tree: &'p Tree,
    fonts: &'p mut Fonts,
    pixmap: Pixmap,
    budget: Budget,
    features: Features,
    /// How many drawings in brushes this is in.
    nesting: u32,
}

/// What an element is painted with: where, and through what.
struct Place<'t> {
    ctm: Transform,
    clip: Clip,
    /// 0 to 1.
    opacity: f64,
    /// A brush whose opacity counts at each place, for what is painted in one go; for more it is in the clip.
    mask: Option<Value<'t>>,
}

impl<'p> Painter<'p, '_> {
    /// Draws what is in a page or a canvas.
    fn content(&mut self, node: NodeId, ctm: &Transform, clip: &Clip) -> Result<(), Error> {
        let tree = self.tree;
        for (child, element) in tree.children(node) {
            if matches!(element, Element::Canvas | Element::Path | Element::Glyphs) {
                self.element(child, element, ctm, clip)?;
            }
        }
        Ok(())
    }

    /// Draws a canvas, a path or a run of letters.
    fn element(
        &mut self,
        node: NodeId,
        element: Element,
        ctm: &Transform,
        clip: &Clip,
    ) -> Result<(), Error> {
        self.budget.spend(ELEMENT_WORK)?;
        let Some(place) = self.place(node, ctm, clip)? else { return Ok(()) };
        if place.opacity <= 0.0 || place.clip.is_empty() {
            return Ok(());
        }
        // What one thing paints alone is as opaque as it is; more than one is painted apart first, and laid on the page as
        // one.
        let has = |attribute| self.tree.value(node, attribute).is_some();
        let is_one = element == Element::Glyphs
            || element == Element::Path && !(has(Attribute::Fill) && has(Attribute::Stroke));
        if is_one || (place.mask.is_none() && place.opacity >= 1.0) {
            return self.draw(node, element, &place);
        }
        let area = visible_area(&self.pixmap, &Inside::Clip, &place.clip, &mut self.budget)?;
        let Some(area) = area else { return Ok(()) };
        let place = match place.mask {
            None => place,
            Some(mask) => Place { clip: self.masked(mask, area, &place)?, mask: None, ..place },
        };
        self.apart(area, &place, |painter, place| painter.draw(node, element, place))
    }

    /// Lets `draw` paint on a layer of its own, which is then laid on the page through the place's clip and opacity.
    fn apart(
        &mut self,
        area: Area,
        place: &Place<'_>,
        draw: impl FnOnce(&mut Self, &Place<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        // Its memory is taken, and looked at pixel by pixel.
        self.budget.spend(u64::from(area.width).saturating_mul(area.height.into()))?;
        let under = std::mem::take(&mut self.pixmap);
        let group = Group { isolated: true, knockout: false };
        self.pixmap = under.cover(area, group).map_err(|_under| Error::OutOfMemory)?;
        draw(self, &Place { ctm: place.ctm, clip: Clip::none(), opacity: 1.0, mask: None })?;
        let (under, layer) = std::mem::take(&mut self.pixmap).lift();
        self.pixmap = under;
        if let Some(layer) = layer {
            let ink = Ink { alpha: place.opacity, ..Ink::PLAIN };
            paint_group(&mut self.pixmap, &layer, ink, &place.clip, &mut self.budget)?;
        }
        Ok(())
    }

    fn draw(&mut self, node: NodeId, element: Element, place: &Place<'_>) -> Result<(), Error> {
        if element == Element::Path {
            self.path(node, place)
        } else if element == Element::Glyphs {
            self.glyphs(node, place)
        } else {
            self.content(node, &place.ctm, &place.clip)
        }
    }

    /// Where an element is drawn; `None` if its matrix leaves nothing of it (§14.4.1).
    fn place(
        &mut self,
        node: NodeId,
        ctm: &Transform,
        clip: &Clip,
    ) -> Result<Option<Place<'p>>, Error> {
        let tree = self.tree;
        let own = transform(tree, node, Attribute::RenderTransform).unwrap_or(Transform::IDENTITY);
        let ctm = own.then(ctm);
        if ctm.invert().is_none() {
            return Ok(None);
        }
        let opacity =
            tree.attribute(node, Attribute::Opacity).and_then(values::number).unwrap_or(1.0);
        let clip = match tree.value(node, Attribute::Clip) {
            None => clip.clone(),
            Some(value) => {
                let shape = Shape::of(tree, value);
                let size = self.pixmap.reach();
                clip.intersect_shape(size, &shape.fill, &ctm, shape.rule, &mut self.budget)?
            }
        };
        let mask = tree.value(node, Attribute::OpacityMask);
        Ok(Some(Place { ctm, clip, opacity, mask }))
    }

    /// Paints `within` with the brush that a value of `Fill`, `Stroke` or `OpacityMask` gives. Its own space is that of the
    /// element, whatever the shape's is.
    fn brushed(
        &mut self,
        value: Value<'_>,
        within: &Within<'_>,
        place: &Place<'_>,
    ) -> Result<(), Error> {
        let tree = self.tree;
        if let Some(mask) = place.mask {
            let Some(area) = within.area(&self.pixmap, &place.clip, &mut self.budget)? else {
                return Ok(());
            };
            let clip = self.masked(mask, area, place)?;
            let place = Place { ctm: place.ctm, clip, opacity: place.opacity, mask: None };
            return self.brushed(value, within, &place);
        }
        let brush = match value {
            Value::Text(text) => return self.plain(text, 1.0, within, place),
            Value::Node(brush) => brush,
        };
        let opacity =
            tree.attribute(brush, Attribute::Opacity).and_then(values::number).unwrap_or(1.0);
        if opacity <= 0.0 {
            return Ok(());
        }
        if tree.element(brush) == Some(Element::SolidColorBrush) {
            let text = tree.attribute(brush, Attribute::Color).unwrap_or_default();
            return self.plain(text, opacity, within, place);
        }
        let own = transform(tree, brush, Attribute::Transform).unwrap_or(Transform::IDENTITY);
        let to_device = own.then(&place.ctm);
        let ink = Ink { alpha: opacity * place.opacity, ..Ink::PLAIN };
        match tree.element(brush) {
            Some(Element::LinearGradientBrush | Element::RadialGradientBrush) => {
                let (gradient, by_profile) = brushes::gradient(tree, brush);
                self.features.special_colour |= by_profile;
                let brush = (Brush::Gradient(&gradient), &to_device);
                paint_with(&mut self.pixmap, within, brush, ink, &place.clip, &mut self.budget)?;
                Ok(())
            }
            Some(Element::VisualBrush) => {
                self.nesting = self.nesting.saturating_add(1);
                if self.nesting > MAX_NESTING {
                    return Err(Error::Syntax(SyntaxError::Limit(
                        "drawings in brushes in each other",
                    )));
                }
                self.budget.spend(BRUSH_WORK)?;
                self.visual(brush, &to_device, within, (ink, &place.clip))?;
                self.nesting = self.nesting.saturating_sub(1);
                Ok(())
            }
            _ => {
                self.features.image = true;
                let brush = (Brush::Plain(MISSING), &to_device);
                paint_with(&mut self.pixmap, within, brush, ink, &place.clip, &mut self.budget)?;
                Ok(())
            }
        }
    }

    fn plain(
        &mut self,
        text: &str,
        opacity: f64,
        within: &Within<'_>,
        place: &Place<'_>,
    ) -> Result<(), Error> {
        let Some(color) = values::color(text) else { return Ok(()) };
        let (tint, by_profile) = tint(&color);
        self.features.special_colour |= by_profile;
        let ink = Ink { alpha: tint.opacity * opacity * place.opacity, ..Ink::PLAIN };
        let brush = (Brush::Plain(tint.colour), &Transform::IDENTITY);
        paint_with(&mut self.pixmap, within, brush, ink, &place.clip, &mut self.budget)?;
        Ok(())
    }

    /// Paints with a drawing (§13.3): made once as a picture of the size it is shown at, and repeated; or if that were
    /// larger than what can be seen, drawn as often as it shows.
    fn visual(
        &mut self,
        brush: NodeId,
        to_device: &Transform,
        within: &Within<'_>,
        (ink, clip): (Ink, &Clip),
    ) -> Result<(), Error> {
        let tree = self.tree;
        let Some(Value::Node(drawing)) = tree.value(brush, Attribute::Visual) else {
            return Ok(());
        };
        let Some(element) = tree.element(drawing) else { return Ok(()) };
        let Some(tiling) = brushes::Tiling::of(tree, brush) else { return Ok(()) };
        let Some(back) = to_device.invert() else { return Ok(()) };
        let area = visible_area(&self.pixmap, &Inside::Clip, clip, &mut self.budget)?;
        let Some(area) = area else { return Ok(()) };
        let shown = f64::from(area.width) * f64::from(area.height);
        let [_, _, wide, high] = tiling.viewport;
        let sides = (to_device.a.hypot(to_device.b) * wide, to_device.c.hypot(to_device.d) * high);
        // Where its pixels do not fall on those of the page, it is made finer, so that edges stay sharp when they are
        // averaged.
        let fine = if brushes::is_even(to_device, tiling.viewport) { 1.0 } else { FINER };
        let (width, height) = (brushes::whole(sides.0 * fine), brushes::whole(sides.1 * fine));
        if f64::from(width) * f64::from(height) <= shown * LARGER * fine * fine {
            let layer = Pixmap::transparent(width, height).ok_or(Error::OutOfMemory)?;
            self.budget.spend(u64::from(width).saturating_mul(height.into()))?;
            let page = std::mem::replace(&mut self.pixmap, layer);
            self.element(drawing, element, &tiling.to_picture(width, height), &Clip::none())?;
            let layer = std::mem::replace(&mut self.pixmap, page);
            let picture = Picture::of(&layer).ok_or(Error::OutOfMemory)?;
            drop(layer);
            let all = [0.0, 0.0, width.into(), height.into()];
            let how = (tiling.repeat, true);
            let tiles =
                Tiles::new(&picture, all, tiling.viewport, how, to_device, &mut self.budget)?;
            let brush = (Brush::Tiles(&tiles), to_device);
            paint_with(&mut self.pixmap, within, brush, ink, clip, &mut self.budget)?;
            return Ok(());
        }
        let clip = clip.intersect_within(&self.pixmap, within, &mut self.budget)?;
        let area = visible_area(&self.pixmap, &Inside::Clip, &clip, &mut self.budget)?;
        let Some(area) = area else { return Ok(()) };
        let place = Place { ctm: *to_device, clip, opacity: ink.alpha, mask: None };
        self.apart(area, &place, |painter, _| {
            for (tile, to_viewport) in tiling.tiles(area, &back) {
                painter.budget.spend(BRUSH_WORK)?;
                let size = painter.pixmap.reach();
                let budget = &mut painter.budget;
                let clip = Clip::none().intersect_shape(
                    size,
                    &tile,
                    to_device,
                    FillRule::NonZero,
                    budget,
                )?;
                painter.element(drawing, element, &to_viewport.then(to_device), &clip)?;
            }
            Ok(())
        })
    }

    /// `clip`, narrowed by how opaque a brush is at each place (§14.1).
    fn masked(&mut self, value: Value<'_>, area: Area, place: &Place<'_>) -> Result<Clip, Error> {
        self.budget.spend(u64::from(area.width).saturating_mul(area.height.into()))?;
        let under = std::mem::take(&mut self.pixmap);
        let group = Group { isolated: true, knockout: false };
        self.pixmap = under.cover(area, group).map_err(|_under| Error::OutOfMemory)?;
        let (width, height) = self.pixmap.reach();
        let mut whole = Path::new();
        whole.rect(0.0, 0.0, width.into(), height.into());
        let within =
            Within::Fill { path: &whole, ctm: &Transform::IDENTITY, rule: FillRule::NonZero };
        self.brushed(
            value,
            &within,
            &Place { ctm: place.ctm, clip: Clip::none(), opacity: 1.0, mask: None },
        )?;
        let (under, layer) = std::mem::take(&mut self.pixmap).lift();
        self.pixmap = under;
        let levels: [u8; 256] = std::array::from_fn(|level| u8::try_from(level).unwrap_or(u8::MAX));
        let layer = layer.as_ref();
        Ok(clip_to_mask(&self.pixmap, &place.clip, layer, None, &levels, &mut self.budget)?)
    }

    fn path(&mut self, node: NodeId, place: &Place<'_>) -> Result<(), Error> {
        let tree = self.tree;
        let Some(data) = tree.value(node, Attribute::Data) else { return Ok(()) };
        let shape = Shape::of(tree, data);
        self.budget.spend_usize(shape.fill.len().saturating_mul(SEGMENT_WORK))?;
        if let Some(value) = tree.value(node, Attribute::Fill) {
            let within = Within::Fill { path: &shape.fill, ctm: &place.ctm, rule: shape.rule };
            self.brushed(value, &within, place)?;
        }
        if let Some(value) = tree.value(node, Attribute::Stroke) {
            let nib = nib(tree, node);
            let parts: Vec<_> = shape
                .strokes
                .iter()
                .map(|part| Stretch { path: &part.path, starts: part.starts, ends: part.ends })
                .collect();
            self.brushed(
                value,
                &Within::Stroke { parts: &parts, ctm: &place.ctm, nib: &nib },
                place,
            )?;
        }
        Ok(())
    }

    fn glyphs(&mut self, node: NodeId, place: &Place<'_>) -> Result<(), Error> {
        let tree = self.tree;
        let run = Run::of(tree, node);
        if run.says_nothing() {
            return Err(Error::Syntax(SyntaxError::Refused("letters that say nothing")));
        }
        let Some(value) = tree.value(node, Attribute::Fill) else { return Ok(()) };
        let uri = tree.attribute(node, Attribute::FontUri).unwrap_or_default();
        // Of a collection, the font by its number (§9.1.7.2).
        let number = uri.split_once('#').map_or(Some(0), |(_, number)| number.parse().ok());
        let part = match tree.part(node) {
            Some(from) => self.package.follow(from, uri)?,
            None => None,
        };
        let ctm = &place.ctm;
        let font = match part.zip(number) {
            Some(which) => self.fonts.get(self.package, which, &mut self.budget)?,
            None => None,
        };
        let Some(font) = font else {
            self.features.font_missing = true;
            let (boxes, width) = run.boxes(&mut self.budget)?;
            let nib = Nib { width, ..Nib::default() };
            let parts = [Stretch { path: &boxes, starts: true, ends: true }];
            return self.brushed(value, &Within::Stroke { parts: &parts, ctm, nib: &nib }, place);
        };
        let (shape, taken) = run.shape(font, &mut self.budget)?;
        self.fonts.grew(taken);
        if !run.is_bold {
            let within = Within::Fill { path: &shape, ctm, rule: FillRule::NonZero };
            return self.brushed(value, &within, place);
        }
        let width = 2.0 * BOLDER * run.size();
        let nib = Nib { width, miter_limit: BOLD_MITER, ..Nib::default() };
        let shape = shape.clockwise(ctm);
        self.brushed(value, &Within::Both { path: &shape, ctm, nib: &nib }, place)
    }
}

/// How a path is stroked (§11.1).
fn nib(tree: &Tree, node: NodeId) -> Nib {
    let get = |attribute| tree.attribute(node, attribute).map(str::trim);
    let number = |attribute, usual| get(attribute).and_then(values::number).unwrap_or(usual);
    let end = |attribute| match get(attribute) {
        Some("Round") => End::Round,
        Some("Square") => End::Square,
        Some("Triangle") => End::Triangle,
        _ => End::Flat,
    };
    let usual = Nib::default();
    let width = number(Attribute::StrokeThickness, usual.width);
    let mut dashes = Vec::new();
    // In units of the stroke's width, as is where they begin.
    if let Some(text) = get(Attribute::StrokeDashArray) {
        values::dashes(text, |length| dashes.push(length * width));
    }
    Nib {
        width,
        start: end(Attribute::StrokeStartLineCap),
        end: end(Attribute::StrokeEndLineCap),
        dash_end: end(Attribute::StrokeDashCap),
        join: match get(Attribute::StrokeLineJoin) {
            Some("Round") => Join::Round,
            Some("Bevel") => Join::Bevel,
            _ => Join::Miter,
        },
        miter_limit: number(Attribute::StrokeMiterLimit, usual.miter_limit),
        dashes,
        offset: number(Attribute::StrokeDashOffset, 0.0) * width,
    }
}
