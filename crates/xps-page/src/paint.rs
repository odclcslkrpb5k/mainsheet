//! Drawing the elements of a page, one over the other (ECMA-388 §18.5).

use crate::brushes;
use crate::colour::tint;
use crate::fonts::Fonts;
use crate::pictures::Pictures;
use crate::shapes::{Shape, transform};
use crate::text::{BOLDER, Letters, Run};
use crate::{Error, Features, READ_WORK, Rendered, Viewport};
use mainsheet_raster::{
    Area, Brush, Budget, Clip, End, FillRule, Group, Ink, Inside, Join, Nib, Path, Picture, Pixmap,
    Repeat, Rgb, Stretch, Tiles, Transform, Within, clip_to_mask, paint_group, paint_with,
    visible_area,
};
use mainsheet_xps_syntax::{
    Attribute, Element, Error as SyntaxError, Kind, NodeId, Package, Page, Tree, Value, values,
};

/// Units of work for an element, besides what it draws.
const ELEMENT_WORK: u64 = 200;
/// And for a drawing that is used as a brush, each time it is.
const BRUSH_WORK: u64 = 1000;
/// The most drawings in brushes in each other (docs/plan-xps.md §5).
const MAX_NESTING: u32 = 16;
/// How many times as many pixels as can be seen a drawing's picture may have, before it is drawn in its places instead.
const LARGER: u64 = 2;
/// How many times as many pixels along a side a drawing's picture has where they do not fall on the page's own.
const FINER: f64 = 2.0;
/// And so how many times as many altogether.
const FINER_PIXELS: u64 = 4;
/// The most memory for what is painted apart, all of it that is in use at once (docs/plan-xps.md §5).
const MOST_LAYERS: u64 = 512 << 20;
/// Bytes of a pixel painted apart: its colour and its opacity; and of a drawing's picture, which is held twice for a while.
const LAYER_BYTES: u64 = 4;
const DRAWING_BYTES: u64 = 8;
/// The side of the picture by which the one colour of a brush without a size is found.
const SWATCH: u32 = 32;
/// What stands for a picture that cannot be shown: light grey.
const MISSING: Rgb = Rgb([0xD0; 3]);
/// Miters of letters made bolder: as far as those of ordinary sharp corners go.
const BOLD_MITER: f64 = 4.0;

/// What a page is drawn from.
pub(crate) struct Source<'s, 'a> {
    pub(crate) package: &'s Package<'a>,
    pub(crate) page: &'s Page,
    pub(crate) fonts: &'s mut Fonts,
    pub(crate) pictures: &'s mut Pictures,
    /// The work that may be spent on decoding pictures: apart, for a page may need much of it before anything is drawn.
    pub(crate) decoding: Budget,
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
    let whole = budget.remaining().saturating_add(source.decoding.remaining());
    let Source { package, page, fonts, pictures, decoding } = source;
    let mut painter = Painter {
        package,
        tree: &page.tree,
        fonts,
        pictures,
        decoding,
        pixmap,
        budget,
        features: Features::default(),
        nesting: 0,
        apart: 0,
        page: u64::from(viewport.width).saturating_mul(viewport.height.into()),
    };
    painter.content(page.root, to_device, &Clip::none())?;
    let work = whole
        .saturating_sub(painter.budget.remaining())
        .saturating_sub(painter.decoding.remaining());
    Ok(Rendered { pixmap: painter.pixmap, features: painter.features, work })
}

struct Painter<'p, 'a> {
    package: &'p Package<'a>,
    tree: &'p Tree,
    fonts: &'p mut Fonts,
    pictures: &'p mut Pictures,
    decoding: Budget,
    pixmap: Pixmap,
    budget: Budget,
    features: Features,
    /// How many drawings in brushes this is in.
    nesting: u32,
    /// Bytes of what is painted apart now.
    apart: u64,
    /// How many pixels are asked for.
    page: u64,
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
    /// Takes memory for `pixels` that are painted apart, of so many bytes each: it is paid for, and it is counted until the
    /// result is given to [`Painter::give_back`]. (After an error nothing more is drawn.)
    fn take_layer(&mut self, pixels: u64, bytes: u64) -> Result<u64, Error> {
        self.budget.spend(pixels)?;
        let taken = pixels.saturating_mul(bytes);
        self.apart = self.apart.saturating_add(taken);
        if self.apart > MOST_LAYERS {
            return Err(Error::Syntax(SyntaxError::Limit("what is painted apart")));
        }
        Ok(taken)
    }

    fn give_back(&mut self, taken: u64) {
        self.apart = self.apart.saturating_sub(taken);
    }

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
        // It is read again whenever it is drawn, and what a brush draws may be drawn often.
        self.budget.spend_usize(self.tree.weight(node).saturating_mul(READ_WORK))?;
        let Some(place) = self.place(node, ctm, clip)? else { return Ok(()) };
        let is_clipped = self.tree.value(node, Attribute::Clip).is_some();
        let held = if is_clipped { self.hold(&place.clip)? } else { 0 };
        self.placed(node, element, place)?;
        self.give_back(held);
        Ok(())
    }

    /// Counts the memory of a clip that was made, for as long as what is drawn through it lasts.
    fn hold(&mut self, clip: &Clip) -> Result<u64, Error> {
        self.take_layer(clip.mask_pixels(), 1)
    }

    fn placed(&mut self, node: NodeId, element: Element, place: Place<'p>) -> Result<(), Error> {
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
        let area = if element == Element::Path {
            self.around(node, &place)?
        } else {
            visible_area(&self.pixmap, &Inside::Clip, &place.clip, &mut self.budget)?
        };
        let Some(area) = area else { return Ok(()) };
        let (place, held) = match place.mask {
            None => (place, 0),
            Some(mask) => {
                let clip = self.masked(mask, area, &place)?;
                let held = self.hold(&clip)?;
                (Place { clip, mask: None, ..place }, held)
            }
        };
        self.apart(area, &place, |painter, place| painter.draw(node, element, place))?;
        self.give_back(held);
        Ok(())
    }

    /// The part of the page that a path can touch, filled and stroked: a small one needs no layer as large as the page.
    fn around(&mut self, node: NodeId, place: &Place<'_>) -> Result<Option<Area>, Error> {
        let tree = self.tree;
        let Some(data) = tree.value(node, Attribute::Data) else { return Ok(None) };
        let shape = Shape::of(tree, data, &mut self.budget)?;
        let (nib, parts) = (nib(tree, node), shape.stretches());
        let both = [
            Within::Fill { path: &shape.fill, ctm: &place.ctm, rule: shape.rule },
            Within::Stroke { parts: &parts, ctm: &place.ctm, nib: &nib },
        ];
        let mut all: Option<Area> = None;
        for within in both {
            if let Some(area) = within.area(&self.pixmap, &place.clip, &mut self.budget)? {
                all = Some(all.map_or(area, |all| all.with(&area)));
            }
        }
        Ok(all)
    }

    /// Lets `draw` paint on a layer of its own, which is then laid on the page through the place's clip and opacity.
    fn apart(
        &mut self,
        area: Area,
        place: &Place<'_>,
        draw: impl FnOnce(&mut Self, &Place<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let taken = self.take_layer(pixels(area), LAYER_BYTES)?;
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
        self.give_back(taken);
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
        let own = transform(tree, node, Attribute::RenderTransform, &mut self.budget)?
            .unwrap_or(Transform::IDENTITY);
        let ctm = own.then(ctm);
        if ctm.invert().is_none() {
            return Ok(None);
        }
        let opacity =
            tree.attribute(node, Attribute::Opacity).and_then(values::number).unwrap_or(1.0);
        let clip = match tree.value(node, Attribute::Clip) {
            None => clip.clone(),
            Some(value) => {
                let shape = Shape::of(tree, value, &mut self.budget)?;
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
        self.budget.spend_usize(tree.weight(brush).saturating_mul(READ_WORK))?;
        let opacity =
            tree.attribute(brush, Attribute::Opacity).and_then(values::number).unwrap_or(1.0);
        if opacity <= 0.0 {
            return Ok(());
        }
        if tree.element(brush) == Some(Element::SolidColorBrush) {
            let text = tree.attribute(brush, Attribute::Color).unwrap_or_default();
            return self.plain(text, opacity, within, place);
        }
        let own = transform(tree, brush, Attribute::Transform, &mut self.budget)?
            .unwrap_or(Transform::IDENTITY);
        let to_device = own.then(&place.ctm);
        let ink = Ink { alpha: opacity * place.opacity, ..Ink::PLAIN };
        let seen = (ink, &place.clip);
        let is_flat = to_device.invert().is_none();
        if let Some(Element::LinearGradientBrush | Element::RadialGradientBrush) =
            tree.element(brush)
        {
            let (gradient, by_profile) = brushes::gradient(tree, brush, &mut self.budget)?;
            self.features.special_colour |= by_profile;
            if is_flat {
                return self.even(gradient.average(), within, seen);
            }
            let brush = (Brush::Gradient(&gradient), &to_device);
            paint_with(&mut self.pixmap, within, brush, ink, &place.clip, &mut self.budget)?;
            return Ok(());
        }
        self.budget.spend(BRUSH_WORK)?;
        match brushes::Tiling::of(tree, brush) {
            Some(tiling) if !is_flat => self.tiled(brush, (tiling, &to_device), within, seen),
            tiling => {
                let colour = self.swatch(brush, tiling)?;
                self.even(colour, within, seen)
            }
        }
    }

    /// Paints with one colour, as opaque as it is.
    fn even(
        &mut self,
        (colour, opacity): (Rgb, f64),
        within: &Within<'_>,
        (ink, clip): (Ink, &Clip),
    ) -> Result<(), Error> {
        let ink = Ink { alpha: ink.alpha * opacity, ..ink };
        let brush = (Brush::Plain(colour), &Transform::IDENTITY);
        paint_with(&mut self.pixmap, within, brush, ink, clip, &mut self.budget)?;
        Ok(())
    }

    /// The colour of all that a picture or drawing shows, for a brush that is pressed flat (§18.1.3 and §18.7.1): what a small
    /// square painted with it has in the middle.
    fn swatch(
        &mut self,
        brush: NodeId,
        tiling: Option<brushes::Tiling>,
    ) -> Result<(Rgb, f64), Error> {
        let side = f64::from(SWATCH);
        let square = [0.0, 0.0, side, side];
        let tiling = brushes::Tiling::filling(self.tree, brush, tiling, square);
        let taken =
            self.take_layer(u64::from(SWATCH).saturating_mul(SWATCH.into()), LAYER_BYTES)?;
        let layer = Pixmap::transparent(SWATCH, SWATCH).ok_or(Error::OutOfMemory)?;
        let page = std::mem::replace(&mut self.pixmap, layer);
        let mut whole = Path::new();
        whole.rect(0.0, 0.0, side, side);
        let as_it_is = Transform::IDENTITY;
        let within = Within::Fill { path: &whole, ctm: &as_it_is, rule: FillRule::NonZero };
        self.tiled(brush, (tiling, &as_it_is), &within, (Ink::PLAIN, &Clip::none()))?;
        let layer = std::mem::replace(&mut self.pixmap, page);
        self.give_back(taken);
        Ok(layer.average())
    }

    /// Paints with a picture or a drawing.
    fn tiled(
        &mut self,
        brush: NodeId,
        how: (brushes::Tiling, &Transform),
        within: &Within<'_>,
        seen: (Ink, &Clip),
    ) -> Result<(), Error> {
        if self.tree.element(brush) != Some(Element::VisualBrush) {
            return self.image(brush, how, within, seen);
        }
        self.nesting = self.nesting.saturating_add(1);
        if self.nesting > MAX_NESTING {
            return Err(Error::Syntax(SyntaxError::Limit("drawings in brushes in each other")));
        }
        self.visual(brush, how, within, seen)?;
        self.nesting = self.nesting.saturating_sub(1);
        Ok(())
    }

    /// Paints with a picture (§13.2), or with grey for one that cannot be shown.
    fn image(
        &mut self,
        brush: NodeId,
        (tiling, to_device): (brushes::Tiling, &Transform),
        within: &Within<'_>,
        (ink, clip): (Ink, &Clip),
    ) -> Result<(), Error> {
        let tree = self.tree;
        let source = tree.attribute(brush, Attribute::ImageSource).unwrap_or_default();
        let (mut picture, mut profile, mut names_profile) = (None, None, false);
        if let (Some(from), Some((uri, beside))) = (tree.part(brush), values::picture(source)) {
            picture = self.package.follow(from, uri)?;
            names_profile = beside.is_some();
            profile = match beside {
                Some(uri) => self.package.follow(from, uri)?,
                None => None,
            };
        }
        let ([_, _, width, height], [_, _, wide, high]) = (tiling.viewbox, tiling.viewport);
        let units = (
            to_device.a.hypot(to_device.b) * wide / width,
            to_device.c.hypot(to_device.d) * high / height,
        );
        let image = match picture {
            Some(picture) => {
                let which = (picture, profile);
                self.pictures.get(self.package, which, units, &mut self.decoding)?
            }
            None => None,
        };
        let Some(image) = image else {
            let kind = picture.map(|picture| self.package.kind(picture));
            if kind == Some(Kind::JpegXr) {
                self.features.jpeg_xr = true;
            } else {
                self.features.image = true;
            }
            let brush = (Brush::Plain(MISSING), to_device);
            paint_with(&mut self.pixmap, within, brush, ink, clip, &mut self.budget)?;
            return Ok(());
        };
        self.features.special_colour |= image.is_off_colour || names_profile && profile.is_none();
        let (across, down) = image.per_unit;
        let [left, top, width, height] = tiling.viewbox;
        let viewbox = [left * across, top * down, width * across, height * down];
        let how = (tiling.repeat, false);
        let before = image.picture.bytes();
        let budget = &mut self.budget;
        let tiles =
            Tiles::new(&mut image.picture, viewbox, tiling.viewport, how, to_device, budget)?;
        let brush = (Brush::Tiles(&tiles), to_device);
        let painted = paint_with(&mut self.pixmap, within, brush, ink, clip, &mut self.budget);
        let grown = image.picture.bytes().saturating_sub(before);
        self.pictures.grew(grown);
        Ok(painted?)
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
        (tiling, to_device): (brushes::Tiling, &Transform),
        within: &Within<'_>,
        (ink, clip): (Ink, &Clip),
    ) -> Result<(), Error> {
        let tree = self.tree;
        let Some(Value::Node(drawing)) = tree.value(brush, Attribute::Visual) else {
            return Ok(());
        };
        let Some(element) = tree.element(drawing) else { return Ok(()) };
        let Some(back) = to_device.invert() else { return Ok(()) };
        let area = visible_area(&self.pixmap, &Inside::Clip, clip, &mut self.budget)?;
        let Some(area) = area else { return Ok(()) };
        // (Within a drawing's own picture no more than on the page: or each in another could be larger than the one around it.)
        let shown = pixels(area).min(self.page);
        let [_, _, wide, high] = tiling.viewport;
        let sides = (to_device.a.hypot(to_device.b) * wide, to_device.c.hypot(to_device.d) * high);
        // Where its pixels do not fall on those of the page, it is made finer, so that edges stay sharp when they are
        // averaged.
        let fine = if brushes::is_even(to_device, tiling.viewport) { 1.0 } else { FINER };
        let (width, height) = (brushes::whole(sides.0 * fine), brushes::whole(sides.1 * fine));
        let needed = u64::from(width).saturating_mul(height.into());
        let most = shown.saturating_mul(LARGER);
        // One that is shown once is drawn in its place: sharper than any picture of it, and sooner.
        let is_once = tiling.repeat == Repeat::None;
        if !is_once && needed <= if fine > 1.0 { most.saturating_mul(FINER_PIXELS) } else { most } {
            let taken = self.take_layer(needed, DRAWING_BYTES)?;
            let layer = Pixmap::transparent(width, height).ok_or(Error::OutOfMemory)?;
            let page = std::mem::replace(&mut self.pixmap, layer);
            self.element(drawing, element, &tiling.to_picture(width, height), &Clip::none())?;
            let layer = std::mem::replace(&mut self.pixmap, page);
            let mut picture = Picture::of(&layer).ok_or(Error::OutOfMemory)?;
            drop(layer);
            let all = [0.0, 0.0, width.into(), height.into()];
            let how = (tiling.repeat, true);
            let tiles =
                Tiles::new(&mut picture, all, tiling.viewport, how, to_device, &mut self.budget)?;
            let brush = (Brush::Tiles(&tiles), to_device);
            paint_with(&mut self.pixmap, within, brush, ink, clip, &mut self.budget)?;
            self.give_back(taken);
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
                // Tiles that stand upright share no pixel: two half covered ones would let the page show through between them.
                let (tile, onto) = match brushes::on_pixels(&tile, to_device) {
                    Some(tile) if tiling.repeat != Repeat::None => (tile, Transform::IDENTITY),
                    _ => (tile, *to_device),
                };
                let clip =
                    Clip::none().intersect_shape(size, &tile, &onto, FillRule::NonZero, budget)?;
                painter.element(drawing, element, &to_viewport.then(to_device), &clip)?;
            }
            Ok(())
        })
    }

    /// `clip`, narrowed by how opaque a brush is at each place (§14.1).
    fn masked(&mut self, value: Value<'_>, area: Area, place: &Place<'_>) -> Result<Clip, Error> {
        let taken = self.take_layer(pixels(area), LAYER_BYTES)?;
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
        let clip = clip_to_mask(&self.pixmap, &place.clip, layer, None, &levels, &mut self.budget)?;
        self.give_back(taken);
        Ok(clip)
    }

    fn path(&mut self, node: NodeId, place: &Place<'_>) -> Result<(), Error> {
        let tree = self.tree;
        let Some(data) = tree.value(node, Attribute::Data) else { return Ok(()) };
        let shape = Shape::of(tree, data, &mut self.budget)?;
        if let Some(value) = tree.value(node, Attribute::Fill) {
            let within = Within::Fill { path: &shape.fill, ctm: &place.ctm, rule: shape.rule };
            self.brushed(value, &within, place)?;
        }
        if let Some(value) = tree.value(node, Attribute::Stroke) {
            let nib = nib(tree, node);
            // Dashes too fine to be seen make the line fainter.
            let mut place = place;
            let faint = nib.opacity(&place.ctm);
            let fainter;
            if faint < 1.0 {
                let Place { ctm, clip, opacity, mask } = place;
                fainter =
                    Place { ctm: *ctm, clip: clip.clone(), opacity: opacity * faint, mask: *mask };
                place = &fainter;
            }
            let parts = shape.stretches();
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
        let ctm = &place.ctm;
        let font = self.fonts.of(self.package, tree, node, &mut self.budget)?;
        let Some(font) = font else {
            self.features.font_missing = true;
            let (boxes, width) = run.boxes(&mut self.budget)?;
            let nib = Nib { width, ..Nib::default() };
            let parts = [Stretch { path: &boxes, starts: true, ends: true }];
            return self.brushed(value, &Within::Stroke { parts: &parts, ctm, nib: &nib }, place);
        };
        let letters = run.shape(font, &mut self.budget);
        let taken = font.taken();
        self.fonts.grew(taken);
        let Letters { shape, is_whole } = letters?;
        self.features.font_missing |= !is_whole;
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

/// How many pixels an area has.
fn pixels(area: Area) -> u64 {
    u64::from(area.width).saturating_mul(area.height.into())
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
