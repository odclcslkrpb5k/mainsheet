//! The content-stream interpreter (ISO 32000-2 §8): the graphics state and its stack, path
//! construction and painting, clipping, colour, and form `XObject`s.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use mainsheet_color::function::Function;
use mainsheet_pdf_syntax::{
    Content, ContentMeter, Dict, Document, Error, ImageCodec, Limits, Object, Operation, Page, Ref,
    Stream,
};
use mainsheet_raster::{
    Area, Blend, Budget, Cap, Clip, Dash, Exhausted, FillRule, Group, Ink, Inside, Join, Paint,
    Path, Pixmap, PlacedImage, Point, Rgb, StrokeStyle, Transform, clip_to_image, paint_group,
    visible_area,
};

use crate::colour::{Functions, Lookup, Space};
use crate::features::{Feature, Features};
use crate::fonts::LoadedFont;
use crate::image::{Axis, Image, Region, Shape, Source, Unread};
use crate::layers::{Layers, Switched};
use crate::reading::{Letter, Reader};
use crate::resources::{PatternEntry, Resources};
use crate::shading::Shading;

pub(crate) mod annots;
mod fields;
mod looks;
mod mask;
mod setting;
mod text;
mod tiling;

/// The budget charged for each operator, besides one unit per byte read for it: about what
/// dispatching one costs in time, so that a budget unit means roughly a nanosecond whatever the
/// page does (tests/hostile.rs measures it).
const OPERATOR_COST: usize = 32;
/// The budget charged for each form drawn, besides its operators.
const FORM_COST: u64 = 64;
/// The budget charged for each image drawn, besides its samples and pixels: placing it and
/// allocating its tile.
const IMAGE_COST: u64 = 64;
/// Bytes of decoded JPEG samples a page keeps for redrawing: 64 MiB (a 12 MP photo at half
/// scale several times over), so that it, the largest decode (128 MiB) and the page fit in the
/// smallest arena the render helper gets (256 MiB).
const MAX_CACHED_IMAGE_BYTES: usize = 64 << 20;
/// Tile pixels allowed beyond twice the page's pixel count: room for a small image's whole
/// tile whatever the page size (64 KiB pixels, 256 KiB of tile).
const TILE_SLACK: u64 = 1 << 16;

/// Deepest nesting of `q` without `Q`; deeper saves are ignored (and their `Q`s with them).
const MAX_SAVES: usize = 256;
/// Deepest nesting of form `XObject`s.
const MAX_FORM_DEPTH: usize = 16;
/// Most entries in a dash array: more than any pattern needs (`MuPDF` keeps 32 as well), and
/// the array is copied with every save.
const MAX_DASH: usize = 32;
/// Most segments in one path: a path is held whole until it is painted.
const MAX_PATH_SEGMENTS: usize = 1 << 20;

/// The operators that matter to a page that is read and not drawn.
const READ: [&[u8]; 24] = [
    b"BMC", b"BDC", b"EMC", b"q", b"Q", b"cm", b"Do", b"BT", b"ET", b"Tc", b"Tw", b"Tz", b"TL",
    b"Tf", b"Tr", b"Ts", b"Td", b"TD", b"Tm", b"T*", b"Tj", b"TJ", b"'", b"\"",
];

/// How to render a page, and how much it may cost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    /// Resolution in dots per inch (72 is one pixel per point).
    pub dpi: f64,
    /// Work allowed whatever the page's size, in units of about a nanosecond: operators,
    /// bytes read, segments, cells and pixels.
    pub budget: u64,
    /// Work allowed per pixel of the page, on top of `budget`: a page drawn at a higher
    /// resolution has more pixels to paint and may do more.
    pub budget_per_pixel: u64,
    /// Work allowed for decoding JPEG 2000 images, on top of both, in the same units: a dense scan
    /// takes far more than any page's drawing. An image it does not suffice for is not drawn, and
    /// the page goes on.
    pub codec_budget: u64,
    /// Content lexer work: about one unit per byte read, forms included each time they run.
    pub content_work: usize,
    /// Most pixels in the rendered page (or viewport).
    pub max_pixels: u64,
    /// Only this part of the page, when it is zoomed beyond what shows.
    pub viewport: Option<Viewport>,
}

/// A rectangle of the page as rendered at the options' resolution, in its device pixels from
/// the top left. Rendering a viewport gives exactly those pixels of the whole page's render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            dpi: 72.0,
            // Some seconds at the most (tests/scaling.rs), far inside the viewer's deadline of 20. Plans and
            // pages of a few hundred thousand operators take a third of it.
            budget: 1 << 29,
            budget_per_pixel: 64,
            // Four seconds at the most, far inside the viewer's deadline of 20.
            codec_budget: 1 << 31,
            content_work: 1 << 30,
            max_pixels: 1 << 27,
            viewport: None,
        }
    }
}

/// A rendered page and what it used that was not drawn exactly.
#[derive(Debug)]
pub struct Rendered {
    pub pixmap: Pixmap,
    pub features: Features,
    /// Raster budget spent.
    pub work: u64,
}

/// Why a page could not be rendered at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderError {
    /// The page would need more pixels than allowed, or its size is not a number.
    TooLarge,
    /// The pixmap could not be allocated.
    OutOfMemory,
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "the page is larger than the pixel limit",
            Self::OutOfMemory => "no memory for the page",
        })
    }
}

impl std::error::Error for RenderError {}

/// The page's device: the transform from default user space to pixels, and the pixel size.
/// As in `MuPDF` (`pdf_page_transform`, then `fz_round_rect`) and `PDFium`: the crop box is
/// scaled and rotated and its corner moved exactly to the origin, so the page's top left is
/// pixel (0, 0); only the size is rounded up to whole pixels (with a thousandth of slack). A
/// page whose size is not a whole number of pixels has its partial pixels at the right and
/// bottom. (Rounding the corner instead moved the whole page by up to a pixel: measured on a
/// page 860 points tall at 300 dpi, 2026-12-20.)
pub(crate) fn device(page: &Page, dpi: f64) -> Option<(Transform, u32, u32)> {
    let s = dpi / 72.0 * page.user_unit;
    let base = match page.rotate {
        90 => Transform::new(0.0, s, s, 0.0, 0.0, 0.0),
        180 => Transform::new(-s, 0.0, 0.0, s, 0.0, 0.0),
        270 => Transform::new(0.0, -s, -s, 0.0, 0.0, 0.0),
        _ => Transform::new(s, 0.0, 0.0, -s, 0.0, 0.0),
    };
    let b = page.crop_box;
    let corners = [(b.x0, b.y0), (b.x1, b.y0), (b.x0, b.y1), (b.x1, b.y1)]
        .map(|(x, y)| base.apply(Point::new(x, y)));
    let x0 = corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let y0 = corners.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let x1 = corners.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
    let y1 = corners.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
    let w = to_u32((x1 - x0 - 0.001).ceil())?;
    let h = to_u32((y1 - y0 - 0.001).ceil())?;
    let ctm = base.then(&Transform::new(1.0, 0.0, 0.0, 1.0, -x0, -y0));
    Some((ctm, w.max(1), h.max(1)))
}

/// The page's size in points as shown: the crop box, scaled by its user unit, turned by its
/// rotation. `None` if that is not a finite, positive size.
#[must_use]
pub fn page_extent(page: &Page) -> Option<(f64, f64)> {
    let b = page.crop_box;
    let (w, h) = ((b.x1 - b.x0).abs() * page.user_unit, (b.y1 - b.y0).abs() * page.user_unit);
    let (w, h) = if page.rotate % 180 == 90 { (h, w) } else { (w, h) };
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
}

/// `v` as a `u32` if it is a whole number in range.
fn to_u32(v: f64) -> Option<u32> {
    if !(v.is_finite() && v >= 0.0 && v <= f64::from(u32::MAX)) {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked above to be finite and within u32"
    )]
    let u = v as u32;
    Some(u)
}

/// Renders one page.
///
/// # Errors
/// [`RenderError`] when the page cannot have a pixmap at all. Anything wrong inside the page
/// only stops drawing, and shows in the features.
pub fn render_page(
    doc: &Document<'_>,
    page: &Page,
    options: &Options,
) -> Result<Rendered, RenderError> {
    render_switched(doc, page, options, &Switched::default())
}

/// The same, with the layers that were `switched` as they are now.
///
/// # Errors
/// As [`render_page`].
pub fn render_switched(
    doc: &Document<'_>,
    page: &Page,
    options: &Options,
    switched: &Switched,
) -> Result<Rendered, RenderError> {
    let (page_ctm, page_width, page_height) =
        device(page, options.dpi).ok_or(RenderError::TooLarge)?;
    // The viewport, cut to the page: at least one pixel, so every render has a pixmap.
    let (x, y, width, height) = match options.viewport {
        None => (0, 0, page_width, page_height),
        Some(v) => {
            let x = v.x.min(page_width.saturating_sub(1));
            let y = v.y.min(page_height.saturating_sub(1));
            let width = v.width.min(page_width.saturating_sub(x)).max(1);
            let height = v.height.min(page_height.saturating_sub(y)).max(1);
            (x, y, width, height)
        }
    };
    let ctm = page_ctm.then(&Transform::new(1.0, 0.0, 0.0, 1.0, -f64::from(x), -f64::from(y)));
    doc.begin_render();
    if u64::from(width).saturating_mul(u64::from(height)) > options.max_pixels {
        return Err(RenderError::TooLarge);
    }
    let pixmap = Pixmap::new(width, height, Rgb::WHITE).ok_or(RenderError::OutOfMemory)?;
    let meter = ContentMeter::new(options.content_work);
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    let units = options.budget.saturating_add(pixels.saturating_mul(options.budget_per_pixel));
    let budget = Budget::new(units).with_codecs(options.codec_budget);
    let place = Place {
        ctm,
        origin: (
            i32::try_from(x).map_or(i32::MIN, i32::saturating_neg),
            i32::try_from(y).map_or(i32::MIN, i32::saturating_neg),
        ),
    };
    let mut drawn = draw_page(doc, page, place, switched, pixmap, budget, &meter);
    if drawn.paper_matters {
        // Again on a clear sheet, laid on the paper after, out of what is left of the budget. Only
        // pages that blend pay for keeping every pixel's opacity.
        let sheet = Pixmap::transparent(width, height).ok_or(RenderError::OutOfMemory)?;
        doc.begin_render();
        // The sheet costs what a layer does; if that is more than is left, nothing more is drawn.
        let mut left = drawn.budget;
        let _paid = left.spend(pixels.saturating_mul(tiling::LAYER_PIXEL_COST));
        drawn = draw_page(doc, page, place, switched, sheet, left, &meter);
    }
    let work = units.saturating_sub(drawn.budget.remaining());
    Ok(Rendered { pixmap: drawn.pixmap.on_paper(Rgb::WHITE), features: drawn.features, work })
}

/// A page as far as it was drawn.
struct Drawn {
    pixmap: Pixmap,
    features: Features,
    budget: Budget,
    /// It stopped because it blends with the page, which has to know where it is still bare.
    paper_matters: bool,
}

/// Where a page lies on its pixmap.
#[derive(Debug, Clone, Copy)]
struct Place {
    ctm: Transform,
    /// The pixmap's place on the whole page as rendered, below zero.
    origin: (i32, i32),
}

/// Draws `page` onto `pixmap`: white paper, or a clear sheet.
fn draw_page(
    doc: &Document<'_>,
    page: &Page,
    place: Place,
    switched: &Switched,
    pixmap: Pixmap,
    budget: Budget,
    meter: &ContentMeter,
) -> Drawn {
    let layers = Layers::of(doc, switched);
    let mut interp = interpreter(doc, place, layers, pixmap, budget, meter);
    if interp.page(page).is_err() {
        interp.features.add(Feature::Exhausted);
    }
    let Interp { pixmap, features, budget, paper_matters, .. } = interp;
    Drawn { pixmap, features, budget, paper_matters }
}

/// The letters of `page`, as far as the default allowance reaches.
pub(crate) fn read_page(doc: &Document<'_>, page: &Page, switched: &Switched) -> Vec<Letter> {
    let options = Options::default();
    // Nothing is painted, so a pixel is enough to paint on.
    let page_device = device(page, options.dpi).zip(Pixmap::new(1, 1, Rgb::WHITE));
    let Some(((ctm, _, _), pixmap)) = page_device else { return Vec::new() };
    doc.begin_render();
    let meter = ContentMeter::new(options.content_work);
    let (place, layers) = (Place { ctm, origin: (0, 0) }, Layers::of(doc, switched));
    let mut interp = interpreter(doc, place, layers, pixmap, Budget::new(options.budget), &meter);
    interp.reading = Some(Reader::default());
    // Where it stops early, what was read is still what the page says.
    let _enough = interp.page(page);
    interp.reading.map_or_default(Reader::finish)
}

fn interpreter<'d, 'a, 'm>(
    doc: &'d Document<'a>,
    Place { ctm, origin }: Place,
    layers: Layers,
    pixmap: Pixmap,
    budget: Budget,
    meter: &'m ContentMeter,
) -> Interp<'d, 'a, 'm> {
    Interp {
        doc,
        limits: doc.limits(),
        pixmap,
        budget,
        features: Features::default(),
        gs: GState::new(ctm),
        stack: Vec::new(),
        path: Path::new(),
        pending_clip: None,
        forms: Vec::new(),
        xobjects: BTreeMap::new(),
        fonts: BTreeMap::new(),
        cache_room: crate::fonts::MAX_CACHED_OPS,
        programs: crate::fonts::Programs::default(),
        text: text::TextObject::default(),
        glyph_procs: BTreeMap::new(),
        glyph_resources: BTreeMap::new(),
        type3_depth: 0,
        uncolored: false,
        meter,
        filters_paid: doc.filter_work(),
        image_room: MAX_CACHED_IMAGE_BYTES,
        origin,
        paper_matters: false,
        page_done: false,
        usual_font: None,
        layers,
        marks: Marks::default(),
        reading: None,
    }
}

/// A colour: its space, and its components converted once when it is set (a tint
/// transform's cost is charged then, not again for every fill), `None` where nothing is
/// painted (the colorant `None`, a transform that fails).
#[derive(Debug, Clone)]
struct Colour {
    space: Rc<Space>,
    rgb: Option<Rgb>,
    /// In the Pattern space, the pattern selected; `None` paints nothing.
    pattern: Option<Rc<Pattern>>,
}

/// What becomes of each of a channel's 256 levels.
type Levels = [u8; 256];

/// A transfer function (§10.5), as a table for each of red, green and blue.
#[derive(Debug)]
pub(crate) struct Transfer([Box<Levels>; 3]);

impl Transfer {
    pub(crate) fn apply(&self, Rgb([r, g, b]): Rgb) -> Rgb {
        let [reds, greens, blues] = &self.0;
        let of = |levels: &Levels, v: u8| levels.get(usize::from(v)).copied().unwrap_or(v);
        Rgb([of(reds, r), of(greens, g), of(blues, b)])
    }
}

/// A pattern as it was selected (§8.7): what it paints, and where its matrix puts it.
#[derive(Debug)]
enum Pattern {
    Shading { shading: Rc<Shading>, to_device: Transform },
    Tiling(tiling::Placed),
}

/// A pattern as its resource describes it, read once per name; a shading's with its matrix.
#[derive(Debug, Clone)]
pub(crate) enum PatternKind {
    Shading(Rc<Shading>, Transform),
    Tiling(Rc<tiling::Tiling>),
}

impl Colour {
    fn new(space: Rc<Space>, comps: &[f64]) -> Self {
        // In the Pattern space nothing is painted before a pattern is selected.
        let rgb = if matches!(*space, Space::Pattern(_)) { None } else { space.convert(comps) };
        Self { space, rgb, pattern: None }
    }
}

#[derive(Debug, Clone)]
struct GState {
    ctm: Transform,
    /// The transform the page or the form being drawn starts from: a pattern's matrix maps to
    /// its coordinates, whatever `cm` has done since (§8.7.3.1).
    base: Transform,
    /// The clip; changed through [`GState::clip_to`].
    clip: Clip,
    /// The soft mask, and the clip as it narrows it, once something was painted through both.
    mask: Option<mask::SoftMask>,
    masked: Option<Clip>,
    style: StrokeStyle,
    fill: Colour,
    stroke: Colour,
    fill_alpha: f64,
    stroke_alpha: f64,
    /// How what is painted combines with what is there (§11.3.5).
    blend: Blend,
    /// Whether opacities and soft masks count as shape (`/AIS`): it shows only where objects knock
    /// out others.
    alpha_is_shape: bool,
    /// What is done to colours last, before they are painted.
    transfer: Option<Rc<Transfer>>,
    text: text::TextState,
}

impl GState {
    fn clip_to(&mut self, clip: Clip) {
        (self.clip, self.masked) = (clip, None);
    }

    /// `colour` as it is painted: through the transfer function, if there is one.
    fn shown(&self, colour: &Colour) -> Option<Rgb> {
        let rgb = colour.rgb?;
        Some(self.transfer.as_ref().map_or(rgb, |t| t.apply(rgb)))
    }

    fn ink(&self, alpha: f64) -> Ink {
        Ink { alpha, blend: self.blend, alpha_is_shape: self.alpha_is_shape }
    }

    fn fill_ink(&self) -> Ink {
        self.ink(self.fill_alpha)
    }

    fn stroke_ink(&self) -> Ink {
        self.ink(self.stroke_alpha)
    }

    fn new(ctm: Transform) -> Self {
        let black = Colour::new(Rc::new(Space::Gray), &[0.0]);
        Self {
            ctm,
            base: ctm,
            clip: Clip::none(),
            mask: None,
            masked: None,
            style: StrokeStyle::default(),
            fill: black.clone(),
            stroke: black,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
            blend: Blend::Normal,
            alpha_is_shape: false,
            transfer: None,
            text: text::TextState::default(),
        }
    }
}

/// A form `XObject`, decoded once however often it is drawn.
#[derive(Debug)]
struct Form {
    data: Vec<u8>,
    matrix: Transform,
    bbox: Option<[f64; 4]>,
    /// The form's own resources; `None` uses the resources of whatever draws it.
    resources: Option<Rc<Resources>>,
    /// What a transparency group says of itself; `None` for a form that is no group.
    group: Option<Group>,
}

/// What an `XObject` turned out to be, kept by reference so it is read once.
#[derive(Debug, Clone)]
enum XObject {
    Form(Rc<Form>),
    Image(Result<Rc<Image>, Unread>),
    Scaled(Rc<Scaled>),
    Other,
}

/// A JPEG or JPEG 2000 image `XObject`: its data up to that filter and its size, read once;
/// decoded at each scale it is drawn at, and kept per scale.
#[derive(Debug)]
struct Scaled {
    dict: Dict,
    data: Vec<u8>,
    codec: Codec,
    scales: RefCell<Vec<(Scale, Decode)>>,
}

/// What decodes a scaled image, with what its headers say.
#[derive(Debug, Clone)]
enum Codec {
    Jpeg(Dict, crate::jpeg::Frame),
    Jpx(crate::jpx::Info),
}

/// The scale to decode at: a JPEG's by the DCT, or how often a JPEG 2000 is halved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scale {
    Jpeg(paranoid_jpeg::Scale),
    Jpx(u8),
}

/// An image decoded at one scale, or why it could not be.
type Decode = Result<Rc<Image>, Unread>;

/// A dash setting from a graphics state dictionary: a pattern, or solid.
#[derive(Debug, Clone)]
struct DashSetting(Option<Dash>);

/// A graphics state parameter dictionary, read once per resource name.
#[derive(Debug, Default)]
pub(crate) struct StateParams {
    width: Option<f64>,
    cap: Option<Cap>,
    join: Option<Join>,
    miter_limit: Option<f64>,
    /// A new dash setting: a pattern, or solid (`None`).
    dash: Option<DashSetting>,
    blend: Option<Blend>,
    mask: Option<mask::Setting>,
    stroke_alpha: Option<f64>,
    fill_alpha: Option<f64>,
    alpha_is_shape: Option<bool>,
    transfer: Option<TransferSetting>,
}

/// A transfer function set, or (`None`) taken away.
#[derive(Debug)]
struct TransferSetting(Option<Rc<Transfer>>);

/// Marked content (§14.6) that is open where a stream is read.
#[derive(Debug, Default)]
struct Marks {
    open: u32,
    /// How many were open when one began whose layer is hidden: until it ends, nothing shows.
    hidden_from: Option<u32>,
}

struct Interp<'d, 'a, 'm> {
    doc: &'d Document<'a>,
    limits: Limits,
    pixmap: Pixmap,
    budget: Budget,
    features: Features,
    gs: GState,
    stack: Vec<GState>,
    path: Path,
    pending_clip: Option<FillRule>,
    /// The forms being drawn, innermost last: a form that draws itself is not drawn again.
    forms: Vec<Ref>,
    xobjects: BTreeMap<Ref, XObject>,
    /// Fonts read, by object: a font shown a million times is read once.
    fonts: BTreeMap<Ref, Option<Rc<LoadedFont>>>,
    /// Outline operations the page's font caches may still keep.
    cache_room: usize,
    /// Font programs read on this page.
    programs: crate::fonts::Programs,
    text: text::TextObject,
    /// Type 3 glyph procedures decoded, by object; how deep Type 3 glyphs are nested now; and
    /// whether the glyph being drawn is uncoloured (`d1`), so its colour operators are ignored.
    glyph_procs: BTreeMap<Ref, Rc<Vec<u8>>>,
    /// Type 3 fonts' resource dictionaries, indexed once per object.
    glyph_resources: BTreeMap<Ref, Rc<Resources>>,
    type3_depth: u32,
    uncolored: bool,
    meter: &'m ContentMeter,
    /// The document's filter work already paid for from the budget.
    filters_paid: u64,
    /// Bytes of decoded JPEG samples the page may still keep for redrawing; past it, a JPEG is
    /// decoded again (and paid for again) each time it is drawn.
    image_room: usize,
    /// The page's top left in the pixmap's pixels: (0, 0), or offset by a viewport.
    origin: (i32, i32),
    /// A mode other than Normal was selected with nothing but white paper beneath: the page is a
    /// group of its own, laid on the paper last (§11.4.7), so what is bare does not blend. The page
    /// has to be drawn on a clear sheet instead, and this drawing of it ends.
    paper_matters: bool,
    /// The page's own content is drawn, and lies on the paper.
    page_done: bool,
    /// The font for text whose own the document does not have, once asked for.
    usual_font: Option<Rc<LoadedFont>>,
    layers: Layers,
    marks: Marks,
    /// The page is read, not drawn: what its text says goes here, and nothing is painted.
    reading: Option<Reader>,
}

/// The last `N` operands as numbers, if there are that many and they are numbers.
fn numbers<const N: usize>(operands: &[Object]) -> Option<[f64; N]> {
    let start = operands.len().checked_sub(N)?;
    let mut out = [0.0; N];
    for (slot, operand) in out.iter_mut().zip(operands.get(start..)?) {
        *slot = operand.as_number()?;
    }
    Some(out)
}

fn last_name(operands: &[Object]) -> Option<&[u8]> {
    operands.last().and_then(Object::as_name)
}

/// The numbers in an array, or `None` if anything in it is not one.
pub(crate) fn number_array(object: &Object) -> Option<Vec<f64>> {
    object.as_array()?.iter().map(Object::as_number).collect()
}

#[expect(clippy::many_single_char_names, reason = "the matrix entries' names in ISO 32000-2")]
fn matrix(object: Option<&Object>) -> Option<Transform> {
    let values = number_array(object?)?;
    let [a, b, c, d, e, f] = <[f64; 6]>::try_from(values).ok()?;
    Some(Transform::new(a, b, c, d, e, f))
}

impl Lookup for (&Document<'_>, &Resources) {
    fn resolve(&mut self, object: &Object) -> Object {
        self.0.resolve(object).unwrap_or(Object::Null)
    }

    fn stream_bytes(&mut self, object: &Object) -> Vec<u8> {
        if let Object::Stream(s) = object { self.0.stream_data(s).data } else { Vec::new() }
    }

    fn named(&mut self, name: &[u8]) -> Option<Object> {
        self.1.colour_space(name).cloned()
    }
}

impl Interp<'_, '_, '_> {
    fn page(&mut self, page: &Page) -> Result<(), Exhausted> {
        let resources =
            Rc::new(Resources::new(self.doc, page.resources.as_deref(), &mut self.budget)?);
        let contents = page.dict.get(b"Contents").and_then(|c| self.doc.resolve(c).ok());
        let streams: Vec<Object> = match contents {
            Some(Object::Array(parts)) => parts,
            Some(stream @ Object::Stream(_)) => vec![stream],
            _ => Vec::new(),
        };
        // The parts form one stream: an operator may continue across them (§7.8.2).
        let mut data = Vec::new();
        for part in &streams {
            self.budget.spend(1)?;
            if let Ok(Object::Stream(s)) = self.doc.resolve(part) {
                let decoded = self.doc.stream_data(&s);
                if decoded.problem.is_some() {
                    self.features.add(Feature::Damaged);
                }
                self.budget.spend_usize(decoded.data.len() / 64)?;
                data.extend_from_slice(&decoded.data);
                data.push(b'\n');
            }
        }
        let start = self.gs.clone();
        self.run(&data, &resources)?;
        // What the content left open (saves, a clip, a text object) does not reach the annotations.
        self.gs = start;
        self.stack.clear();
        // Those are laid on the finished page: what blends there blends with the paper too.
        self.pixmap.lay_on(Rgb::WHITE);
        self.page_done = true;
        self.annotations(page, self.gs.ctm, &resources)
    }

    /// Runs one content stream with `resources`.
    fn run(&mut self, data: &[u8], resources: &Rc<Resources>) -> Result<(), Exhausted> {
        // Marks end with the stream they are in.
        let marks = std::mem::take(&mut self.marks);
        let result = self.run_operators(data, resources);
        self.marks = marks;
        result
    }

    fn run_operators(&mut self, data: &[u8], resources: &Rc<Resources>) -> Result<(), Exhausted> {
        let mut content = Content::new(data, self.limits, self.meter);
        let mut read = 0usize;
        while let Some(op) = content.next() {
            let at = content.position();
            self.budget.spend_usize(at.saturating_sub(read).saturating_add(OPERATOR_COST))?;
            read = at;
            match op {
                Ok(op) => {
                    self.operator(&op, resources)?;
                    self.pay_filters()?;
                }
                Err(Error::TooLarge) => return Err(Exhausted),
                Err(_) => {
                    self.features.add(Feature::Damaged);
                    break;
                }
            }
        }
        // Whatever followed the last operator (comments, stray operands) was read too.
        self.budget.spend_usize(content.position().saturating_sub(read))
    }

    /// Pays for the filter work done since it was last paid for, whatever had data decoded: an
    /// image, a font, a form, a mask, a pattern. A few bytes can name a large fax image.
    fn pay_filters(&mut self) -> Result<(), Exhausted> {
        let done = self.doc.filter_work();
        let owed = done.saturating_sub(self.filters_paid);
        self.filters_paid = done;
        self.budget.spend(owed)
    }

    fn operator(&mut self, op: &Operation<'_>, resources: &Rc<Resources>) -> Result<(), Exhausted> {
        let o = op.operands.as_slice();
        if self.reading.is_some() && !READ.contains(&op.operator) {
            return Ok(());
        }
        match op.operator {
            b"q" | b"Q" | b"cm" | b"w" | b"J" | b"j" | b"M" | b"d" | b"gs" => {
                self.state(op.operator, o, resources)?;
                if self.paper_matters {
                    return Err(Exhausted);
                }
            }
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => {
                if self.path.len() >= MAX_PATH_SEGMENTS {
                    return Err(Exhausted);
                }
                self.construct(op.operator, o);
            }
            // What is hidden still clips, and moves what comes after it.
            b"Do" | b"sh" | b"BI" if self.marks.hidden_from.is_some() => {}
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                let hidden = self.marks.hidden_from.is_some();
                self.painting(if hidden { b"n" } else { op.operator })?;
            }
            // Clipping (§8.5.4): applies when the path is next painted or ended.
            b"W" => self.pending_clip = Some(FillRule::NonZero),
            b"W*" => self.pending_clip = Some(FillRule::EvenOdd),
            b"CS" | b"cs" | b"SC" | b"SCN" | b"sc" | b"scn" | b"G" | b"g" | b"RG" | b"rg"
            | b"K" | b"k" => {
                // An uncoloured Type 3 glyph paints in the colour it was shown with (§9.6.4).
                if !self.uncolored {
                    self.colour(op.operator, o, resources)?;
                }
            }
            // A Type 3 glyph's metrics: d1 makes it uncoloured; d0 changes nothing (the wildcard).
            b"d1" if self.type3_depth > 0 => {
                self.uncolored = true;
                // That colour is the text's, for lines as for areas.
                self.gs.stroke = self.gs.fill.clone();
                self.gs.stroke_alpha = self.gs.fill_alpha;
            }
            // XObjects, shadings, images (§8.8, §8.7.4.2, §8.9).
            b"Do" => {
                if let Some(name) = last_name(o) {
                    self.xobject(name, resources)?;
                }
            }
            b"sh" => {
                // Ignored, as a colour operator is, in an uncoloured Type 3 glyph (§9.6.4).
                if let Some(name) = last_name(o).filter(|_| !self.uncolored) {
                    self.shade(name, resources)?;
                }
            }
            b"BI" => self.inline_image(op, resources)?,
            // Text (§9).
            b"BT" | b"ET" | b"Tc" | b"Tw" | b"Tz" | b"TL" | b"Tf" | b"Tr" | b"Ts" | b"Td"
            | b"TD" | b"Tm" | b"T*" | b"Tj" | b"TJ" | b"'" | b"\"" => {
                self.text_operator(op.operator, o, resources)?;
            }
            // Marked content (§14.6): only a layer's changes what is drawn.
            b"BMC" | b"BDC" => {
                self.marks.open = self.marks.open.saturating_add(1);
                let of_layer = o.first().and_then(Object::as_name) == Some(b"OC");
                let layer = o.get(1).filter(|_| of_layer && self.marks.hidden_from.is_none());
                let layer = layer.and_then(Object::as_name).and_then(|n| resources.property(n));
                if layer.is_some_and(|layer| self.layers.hide(self.doc, layer)) {
                    self.marks.hidden_from = Some(self.marks.open);
                }
            }
            b"EMC" => {
                if self.marks.hidden_from == Some(self.marks.open) {
                    self.marks.hidden_from = None;
                }
                self.marks.open = self.marks.open.saturating_sub(1);
            }
            // Everything else either changes nothing drawn in M2 (text state, marked content,
            // compatibility sections, rendering intent, flatness, Type 3 metrics) or is unknown,
            // which a reader ignores (§7.8.2).
            _ => {}
        }
        Ok(())
    }

    /// The graphics state operators (§8.4.4).
    fn state(
        &mut self,
        operator: &[u8],
        o: &[Object],
        resources: &Resources,
    ) -> Result<(), Exhausted> {
        match operator {
            b"q" => {
                if self.stack.len() < MAX_SAVES {
                    self.stack.push(self.gs.clone());
                }
            }
            b"Q" => {
                if let Some(saved) = self.stack.pop() {
                    self.gs = saved;
                }
            }
            b"cm" => {
                if let Some([a, b, c, d, e, f]) = numbers(o) {
                    self.gs.ctm = Transform::new(a, b, c, d, e, f).then(&self.gs.ctm);
                }
            }
            b"w" => {
                if let Some([w]) = numbers(o) {
                    self.gs.style.width = w;
                }
            }
            b"J" => {
                if let Some([c]) = numbers(o) {
                    self.gs.style.cap = cap(c);
                }
            }
            b"j" => {
                if let Some([j]) = numbers(o) {
                    self.gs.style.join = join(j);
                }
            }
            b"M" => {
                if let Some([m]) = numbers(o) {
                    self.gs.style.miter_limit = m;
                }
            }
            b"d" => {
                if let (Some(array), Some([phase])) =
                    (o.len().checked_sub(2).and_then(|i| o.get(i)), numbers(o))
                {
                    self.gs.style.dash = dash(array, phase);
                }
            }
            b"gs" => {
                if let Some(name) = last_name(o) {
                    self.apply_state(name, resources)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Path construction (§8.5.2).
    fn construct(&mut self, operator: &[u8], o: &[Object]) {
        match operator {
            b"m" => {
                if let Some([x, y]) = numbers(o) {
                    self.path.move_to(Point::new(x, y));
                }
            }
            b"l" => {
                if let Some([x, y]) = numbers(o) {
                    self.path.line_to(Point::new(x, y));
                }
            }
            b"c" => {
                if let Some([x1, y1, x2, y2, x3, y3]) = numbers(o) {
                    self.path.curve_to(Point::new(x1, y1), Point::new(x2, y2), Point::new(x3, y3));
                }
            }
            b"v" => {
                if let (Some([x2, y2, x3, y3]), Some(current)) = (numbers(o), self.path.current()) {
                    self.path.curve_to(current, Point::new(x2, y2), Point::new(x3, y3));
                }
            }
            b"y" => {
                if let Some([x1, y1, x3, y3]) = numbers(o) {
                    let end = Point::new(x3, y3);
                    self.path.curve_to(Point::new(x1, y1), end, end);
                }
            }
            b"h" => self.path.close(),
            b"re" => {
                if let Some([x, y, w, h]) = numbers(o) {
                    self.path.rect(x, y, w, h);
                }
            }
            _ => {}
        }
    }

    /// Path painting (§8.5.3).
    fn painting(&mut self, operator: &[u8]) -> Result<(), Exhausted> {
        if matches!(operator, b"s" | b"b" | b"b*") {
            self.path.close();
        }
        let fill = match operator {
            b"f" | b"F" | b"B" | b"b" => Some(FillRule::NonZero),
            b"f*" | b"B*" | b"b*" => Some(FillRule::EvenOdd),
            _ => None,
        };
        let stroke = matches!(operator, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*");
        self.paint(fill, stroke)
    }

    /// Colour operators (§8.6.8).
    fn colour(
        &mut self,
        operator: &[u8],
        o: &[Object],
        resources: &Resources,
    ) -> Result<(), Exhausted> {
        match operator {
            b"CS" | b"cs" => {
                if let Some(name) = last_name(o) {
                    let space = self.space_named(name, resources)?;
                    self.budget.spend(space.convert_cost())?;
                    let colour = Colour::new(Rc::clone(&space), &space.initial());
                    if operator == b"CS" {
                        self.gs.stroke = colour;
                    } else {
                        self.gs.fill = colour;
                    }
                }
            }
            b"SC" | b"SCN" => {
                self.budget.spend(self.gs.stroke.space.convert_cost())?;
                self.gs.stroke = match last_name(o) {
                    Some(name) => {
                        let current = self.gs.stroke.clone();
                        self.pattern_colour(name, o, &current, resources)?
                    }
                    None => Self::set_components(&self.gs.stroke, o),
                };
            }
            b"sc" | b"scn" => {
                self.budget.spend(self.gs.fill.space.convert_cost())?;
                self.gs.fill = match last_name(o) {
                    Some(name) => {
                        let current = self.gs.fill.clone();
                        self.pattern_colour(name, o, &current, resources)?
                    }
                    None => Self::set_components(&self.gs.fill, o),
                };
            }
            _ => self.device_colour(operator, o),
        }
        Ok(())
    }

    /// Paints the current path, applies a pending clip, and ends the path.
    fn paint(&mut self, fill: Option<FillRule>, stroke: bool) -> Result<(), Exhausted> {
        let path = std::mem::take(&mut self.path);
        let clip = self.pending_clip.take();
        if path.is_empty() {
            return Ok(());
        }
        self.paint_path(&path, fill, stroke)?;
        if let Some(rule) = clip {
            let (w, h) = self.pixmap.reach();
            let (clip, ctm) = (&self.gs.clip, &self.gs.ctm);
            let clip = clip.intersect_path(w, h, &path, ctm, rule, &mut self.budget)?;
            self.gs.clip_to(clip);
        }
        Ok(())
    }

    /// Fills and strokes `path` (user space) as the graphics state says: its colours, opacity,
    /// clip and stroke style.
    fn paint_path(
        &mut self,
        path: &Path,
        fill: Option<FillRule>,
        stroke: bool,
    ) -> Result<(), Exhausted> {
        if fill.is_none() && !stroke {
            return Ok(());
        }
        let shows = |c: &Colour| c.rgb.is_some() || c.pattern.is_some();
        // A stroke that lets something through shows what lies beneath both, and not the fill: the
        // two are a knockout group (§11.7.4.4), as both oracles have it.
        let gs = &self.gs;
        let through = gs.mask.is_some() || gs.stroke_alpha < 1.0 || gs.blend != Blend::Normal;
        if fill.is_some() && stroke && through && shows(&self.gs.fill) && shows(&self.gs.stroke) {
            let (ctm, style) = (self.gs.ctm, self.gs.style.clone());
            let inside = Inside::Stroke { path, ctm: &ctm, style: &style };
            let group = Group { isolated: false, knockout: true };
            let ink = Ink { alpha_is_shape: self.gs.alpha_is_shape, ..Ink::PLAIN };
            return self
                .in_group(&inside, group, ink, |interp| interp.paint_parts(path, fill, stroke));
        }
        self.paint_parts(path, fill, stroke)
    }

    /// Fills `path` and then strokes it, each by itself.
    fn paint_parts(
        &mut self,
        path: &Path,
        fill: Option<FillRule>,
        stroke: bool,
    ) -> Result<(), Exhausted> {
        let clip = self.seen()?;
        if let Some(rule) = fill {
            if let Some(pattern) = self.gs.fill.pattern.clone() {
                let ctm = self.gs.ctm;
                let inside = Inside::Fill { path, ctm: &ctm, rule };
                self.paint_pattern(&pattern, &inside, self.gs.fill_ink(), &clip)?;
            } else if let Some(colour) = self.gs.shown(&self.gs.fill) {
                let gs = &self.gs;
                let paint = Paint { colour, ink: gs.fill_ink(), clip: &clip };
                mainsheet_raster::fill(
                    &mut self.pixmap,
                    path,
                    &gs.ctm,
                    rule,
                    &paint,
                    &mut self.budget,
                )?;
            }
        }
        if stroke {
            if let Some(pattern) = self.gs.stroke.pattern.clone() {
                let ctm = self.gs.ctm;
                let style = self.gs.style.clone();
                let inside = Inside::Stroke { path, ctm: &ctm, style: &style };
                self.paint_pattern(&pattern, &inside, self.gs.stroke_ink(), &clip)?;
            } else if let Some(colour) = self.gs.shown(&self.gs.stroke) {
                let gs = &self.gs;
                let paint = Paint { colour, ink: gs.stroke_ink(), clip: &clip };
                mainsheet_raster::stroke(
                    &mut self.pixmap,
                    path,
                    &gs.ctm,
                    &gs.style,
                    &paint,
                    &mut self.budget,
                )?;
            }
        }
        Ok(())
    }

    /// The colour space `name` selects, read once per resource name. Reading it decodes an
    /// indexed space's lookup stream, which is charged as every decode is.
    fn space_named(&mut self, name: &[u8], resources: &Resources) -> Result<Rc<Space>, Exhausted> {
        let (space, features) = if let Some(cached) = resources.cached_space(name) {
            cached
        } else {
            self.budget.spend(1)?;
            let object = Object::Name(mainsheet_pdf_syntax::Name(name.to_vec()));
            let mut features = Features::default();
            let space = Rc::new(Space::parse(&object, &mut (self.doc, resources), &mut features));
            // An indexed lookup's bytes, a tint transform's data and program.
            self.budget.spend(space.read_cost())?;
            resources.cache_space(name, Rc::clone(&space), features);
            (space, features)
        };
        for f in features.iter() {
            self.features.add(f);
        }
        Ok(space)
    }

    /// Paints the shading `name` over everything the clip shows (the `sh` operator, §8.7.4.2).
    fn shade(&mut self, name: &[u8], resources: &Resources) -> Result<(), Exhausted> {
        let (entry, features) = if let Some(cached) = resources.cached_shading(name) {
            cached
        } else {
            self.budget.spend(1)?;
            let mut features = Features::default();
            let object = resources.shading(name).unwrap_or(&Object::Null);
            let lookup = &mut (self.doc, resources);
            let shading = Shading::read(object, lookup, &mut features, &mut self.budget)?;
            let entry = (shading.map(Rc::new), features);
            resources.cache_shading(name, entry.clone());
            entry
        };
        for f in features.iter() {
            self.features.add(f);
        }
        let Some(shading) = entry else { return Ok(()) };
        let clip = self.seen()?;
        shading.paint(
            &mut self.pixmap,
            &Inside::Clip,
            &self.gs.ctm,
            self.gs.fill_ink(),
            &clip,
            false,
            &mut self.budget,
        )
    }

    /// The colour the pattern `name` selects (§8.7.3), placed by its matrix from where the page
    /// or form started. `current` is the colour so far, and `operands` the components before the
    /// name: an uncoloured tiling pattern's colour, in the Pattern space's underlying space.
    fn pattern_colour(
        &mut self,
        name: &[u8],
        operands: &[Object],
        current: &Colour,
        resources: &Resources,
    ) -> Result<Colour, Exhausted> {
        let (entry, features) = if let Some(cached) = resources.cached_pattern(name) {
            cached
        } else {
            self.budget.spend(1)?;
            let entry = self.read_pattern(resources.pattern(name), resources)?;
            resources.cache_pattern(name, entry.clone());
            entry
        };
        for f in features.iter() {
            self.features.add(f);
        }
        let space = if matches!(*current.space, Space::Pattern(_)) {
            Rc::clone(&current.space)
        } else {
            Rc::new(Space::Pattern(None))
        };
        let base = self.gs.base;
        let pattern = match entry {
            None => None,
            Some(PatternKind::Shading(shading, place)) => {
                Some(Pattern::Shading { shading, to_device: place.then(&base) })
            }
            Some(PatternKind::Tiling(tiling)) => {
                let colour = if let Space::Pattern(Some(under)) = &*space
                    && !tiling.coloured()
                {
                    self.budget.spend(under.convert_cost())?;
                    let comps: Vec<f64> = operands.iter().filter_map(Object::as_number).collect();
                    under.convert(&comps)
                } else {
                    Some(Rgb::BLACK)
                };
                // An uncoloured pattern in a colour that paints nothing paints nothing.
                colour.map(|_| {
                    let to_device = tiling.matrix().then(&base);
                    Pattern::Tiling(tiling::Placed::new(tiling, to_device, colour))
                })
            }
        };
        Ok(Colour { space, rgb: None, pattern: pattern.map(Rc::new) })
    }

    /// Reads a pattern: its shading, or its cell.
    fn read_pattern(
        &mut self,
        object: Option<&Object>,
        resources: &Resources,
    ) -> Result<PatternEntry, Exhausted> {
        let mut features = Features::default();
        let resolved = object.and_then(|p| self.doc.resolve(p).ok());
        let dict = resolved.as_ref().and_then(Object::as_dict);
        let kind = dict.and_then(|d| d.get(b"PatternType")).and_then(|t| self.doc.resolve(t).ok());
        let found = match (kind.and_then(|k| k.as_int()), dict, object, &resolved) {
            (Some(2), Some(dict), _, _) => {
                let place = dict.get(b"Matrix").and_then(|m| self.doc.resolve(m).ok());
                let shading = dict.get(b"Shading").unwrap_or(&Object::Null);
                let lookup = &mut (self.doc, resources);
                Shading::read(shading, lookup, &mut features, &mut self.budget)?.map(|s| {
                    let place = matrix(place.as_ref()).unwrap_or(Transform::IDENTITY);
                    PatternKind::Shading(Rc::new(s), place)
                })
            }
            (Some(1), _, Some(object), Some(Object::Stream(stream))) => {
                self.read_tiling(object, stream)?.map(PatternKind::Tiling)
            }
            _ => None,
        };
        if found.is_none() {
            features.add(Feature::Damaged);
        }
        Ok((found, features))
    }

    /// Paints `inside` with `pattern`.
    fn paint_pattern(
        &mut self,
        pattern: &Pattern,
        inside: &Inside<'_>,
        ink: Ink,
        clip: &Clip,
    ) -> Result<(), Exhausted> {
        match pattern {
            Pattern::Shading { shading, to_device } => shading.paint(
                &mut self.pixmap,
                inside,
                to_device,
                ink,
                clip,
                true,
                &mut self.budget,
            ),
            Pattern::Tiling(tiling) => self.paint_tiling(tiling, inside, ink, clip),
        }
    }

    /// `colour` with new components from `operands` (`sc`, `scn` and their stroking forms).
    fn set_components(colour: &Colour, operands: &[Object]) -> Colour {
        if matches!(*colour.space, Space::Pattern(_)) {
            return colour.clone();
        }
        let n = colour.space.components();
        let start = operands.len().saturating_sub(n);
        let comps: Vec<f64> = operands
            .get(start..)
            .unwrap_or_default()
            .iter()
            .map(|v| v.as_number().unwrap_or(0.0))
            .collect();
        if comps.len() == n {
            Colour::new(Rc::clone(&colour.space), &comps)
        } else {
            colour.clone()
        }
    }

    fn device_colour(&mut self, operator: &[u8], operands: &[Object]) {
        let (space, comps) = match operator {
            b"G" | b"g" => (Space::Gray, numbers::<1>(operands).map(Vec::from)),
            b"RG" | b"rg" => (Space::Rgb, numbers::<3>(operands).map(Vec::from)),
            _ => (Space::Cmyk, numbers::<4>(operands).map(Vec::from)),
        };
        let Some(comps) = comps else { return };
        let colour = Colour::new(Rc::new(space), &comps);
        if operator.first().is_some_and(u8::is_ascii_uppercase) {
            self.gs.stroke = colour;
        } else {
            self.gs.fill = colour;
        }
    }

    /// Applies a graphics state parameter dictionary (§8.4.5), read once per resource name.
    fn apply_state(&mut self, name: &[u8], resources: &Resources) -> Result<(), Exhausted> {
        let params = if let Some(cached) = resources.cached_state(name) {
            cached
        } else {
            let Some(object) = resources.ext_g_state(name).cloned() else { return Ok(()) };
            let params = Rc::new(self.read_state(&object)?);
            resources.cache_state(name, Rc::clone(&params));
            params
        };
        let style = &mut self.gs.style;
        if let Some(w) = params.width {
            style.width = w;
        }
        if let Some(c) = params.cap {
            style.cap = c;
        }
        if let Some(j) = params.join {
            style.join = j;
        }
        if let Some(m) = params.miter_limit {
            style.miter_limit = m;
        }
        if let Some(DashSetting(d)) = &params.dash {
            style.dash.clone_from(d);
        }
        if let Some(setting) = &params.mask {
            self.gs.mask = match setting {
                mask::Setting::Off => None,
                mask::Setting::On(source) => {
                    Some(mask::SoftMask { source: Rc::clone(source), ctm: self.gs.ctm })
                }
            };
            self.gs.masked = None;
        }
        if let Some(b) = params.blend {
            self.gs.blend = b;
            self.paper_matters |=
                b != Blend::Normal && !self.page_done && self.pixmap.shows_paper();
        }
        if let Some(a) = params.stroke_alpha {
            self.gs.stroke_alpha = a;
        }
        if let Some(a) = params.fill_alpha {
            self.gs.fill_alpha = a;
        }
        if let Some(shape) = params.alpha_is_shape {
            self.gs.alpha_is_shape = shape;
        }
        if let Some(setting) = &params.transfer {
            self.gs.transfer.clone_from(&setting.0);
        }
        Ok(())
    }

    fn read_state(&mut self, state: &Object) -> Result<StateParams, Exhausted> {
        let mut params = StateParams::default();
        let Ok(Object::Dict(dict)) = self.doc.resolve(state) else { return Ok(params) };
        let number = |key: &[u8]| {
            dict.get(key).and_then(|v| self.doc.resolve(v).ok()).and_then(|v| v.as_number())
        };
        params.width = number(b"LW");
        params.cap = number(b"LC").map(cap);
        params.join = number(b"LJ").map(join);
        params.miter_limit = number(b"ML");
        if let Some(Object::Array(d)) = dict.get(b"D").and_then(|v| self.doc.resolve(v).ok())
            && let (Some(array), Some(phase)) = (d.first(), d.get(1).and_then(Object::as_number))
        {
            params.dash = Some(DashSetting(dash(array, phase)));
        }
        params.stroke_alpha = number(b"CA");
        params.fill_alpha = number(b"ca");
        match dict.get(b"SMask").and_then(|v| self.doc.resolve(v).ok()) {
            None | Some(Object::Null) => {}
            Some(Object::Dict(d)) => {
                params.mask = Some(mask::Setting::On(Rc::new(mask::MaskSource::new(d))));
            }
            // `/None`, or what is no mask.
            Some(_) => params.mask = Some(mask::Setting::Off),
        }
        let known = |o: &Object| o.as_name().and_then(Blend::named);
        // Of an array, the first this reader knows; a name nobody knows is Normal (§11.6.3).
        params.blend = dict.get(b"BM").and_then(|v| self.doc.resolve(v).ok()).map(|b| {
            let listed =
                if let Object::Array(modes) = &b { modes.iter().find_map(known) } else { None };
            listed.or_else(|| known(&b)).unwrap_or_default()
        });
        params.alpha_is_shape = dict.get(b"AIS").and_then(|v| match self.doc.resolve(v) {
            Ok(Object::Bool(b)) => Some(b),
            _ => None,
        });
        // `/TR2` stands before `/TR` (§8.4.5, table 57).
        if let Some(function) = dict.get(b"TR2").or_else(|| dict.get(b"TR")) {
            params.transfer = Some(TransferSetting(self.read_transfer(function)?.map(Rc::new)));
        }
        Ok(params)
    }

    /// The transfer function a graphics state names (§10.5): one function for every colour, or an
    /// array with one for each of red, green and blue (a fourth, for grey, has no use here).
    /// `None` leaves colours as they are: a name (`Identity`, and `Default`, the device's own),
    /// or what cannot be read.
    fn read_transfer(&mut self, object: &Object) -> Result<Option<Transfer>, Exhausted> {
        Ok(match self.doc.resolve(object) {
            Ok(Object::Array(functions)) => {
                let [Some(r), Some(g), Some(b)] = [0, 1, 2].map(|i| functions.get(i)) else {
                    return Ok(None);
                };
                match (self.levels(r)?, self.levels(g)?, self.levels(b)?) {
                    (Some(r), Some(g), Some(b)) => Some(Transfer([r, g, b])),
                    _ => None,
                }
            }
            Ok(Object::Dict(_) | Object::Stream(_)) => {
                self.levels(object)?.map(|all| Transfer([all.clone(), all.clone(), all]))
            }
            _ => None,
        })
    }

    /// What the function `node` makes of each of 256 levels; `None` if it cannot be read.
    fn levels(&mut self, node: &Object) -> Result<Option<Box<Levels>>, Exhausted> {
        let nothing = Resources::default();
        let lookup = &mut (self.doc, &nothing);
        let Some(function) = Function::build(&mut Functions(lookup), node) else {
            return Ok(None);
        };
        self.budget.spend_usize(function.data_len())?;
        let mut levels: Box<Levels> = Box::new([0; 256]);
        for (level, slot) in (0..=u8::MAX).zip(levels.iter_mut()) {
            self.budget.spend(function.cost())?;
            let out = function.eval(&[f32::from(level) / 255.0]).unwrap_or_default();
            let v = f64::from(out.first().copied().unwrap_or(0.0)) * 255.0;
            *slot = u8::try_from(whole(v + 0.5, 0, 255)).unwrap_or(u8::MAX);
        }
        Ok(Some(levels))
    }

    fn xobject(&mut self, name: &[u8], resources: &Rc<Resources>) -> Result<(), Exhausted> {
        let Some(object) = resources.xobject(name).cloned() else { return Ok(()) };
        // Streams are always indirect; a direct one (a damaged file) is read but not cached.
        let key =
            if let Object::Ref(r) = object { r } else { Ref { num: 0, generation: u16::MAX } };
        let kind = if let Some(kind) = self.xobjects.get(&key) {
            kind.clone()
        } else if self.is_left_out(&object) {
            XObject::Other
        } else {
            let kind = self.read_xobject(&object)?;
            if key.generation != u16::MAX {
                self.xobjects.insert(key, kind.clone());
            }
            kind
        };
        match kind {
            XObject::Image(Ok(image)) => self.draw_image(&image)?,
            XObject::Scaled(image) => self.draw_scaled(&image)?,
            XObject::Image(Err(Unread::Unsupported)) => self.features.add(Feature::Image),
            XObject::Image(Err(Unread::Invalid)) => self.features.add(Feature::Damaged),
            XObject::Other => {}
            XObject::Form(form) => {
                self.show_form(key, &form, resources)?;
            }
        }
        Ok(())
    }

    /// Whether the `XObject` `object` shows nothing, without decoding it: one of a hidden layer, or an image
    /// on a page that is read and not drawn.
    fn is_left_out(&mut self, object: &Object) -> bool {
        let Ok(Object::Stream(stream)) = self.doc.resolve(object) else { return false };
        let is_form = stream.dict.name(b"Subtype") == Some(b"Form");
        let layer = stream.dict.get(b"OC");
        (self.reading.is_some() && !is_form)
            || layer.is_some_and(|layer| self.layers.hide(self.doc, layer))
    }

    /// Draws the form `key`, as a group if it is one and that shows.
    fn show_form(
        &mut self,
        key: Ref,
        form: &Form,
        resources: &Rc<Resources>,
    ) -> Result<(), Exhausted> {
        if self.forms.len() >= MAX_FORM_DEPTH || self.forms.contains(&key) {
            self.features.add(Feature::Damaged);
            return Ok(());
        }
        // A group looks different from its content drawn directly when it is isolated, or is
        // composited at an opacity below one, in a mode of its own or through a mask
        // (§11.6.6), and when objects knock out others, in it or where it is drawn.
        match form.group {
            Some(group)
                if self.reading.is_none()
                    && (group != Group::default()
                        || self.pixmap.knocks_out()
                        || self.gs.mask.is_some()
                        || self.gs.fill_alpha < 1.0
                        || self.gs.blend != Blend::Normal) =>
            {
                self.draw_group(key, form, group, resources)
            }
            _ => self.draw_form(key, form, resources),
        }
    }

    /// An `XObject` read once: a form decoded, with its attributes; an image decoded, with its
    /// masks.
    fn read_xobject(&mut self, object: &Object) -> Result<XObject, Exhausted> {
        self.budget.spend(1)?;
        let Ok(Object::Stream(stream)) = self.doc.resolve(object) else {
            return Ok(XObject::Other);
        };
        match stream.dict.name(b"Subtype") {
            Some(b"Image") => {
                let image = self.doc.image_data(&stream);
                let image = crate::jbig2::settle(self.doc, &stream.dict, image, &mut self.budget)?;
                self.budget.spend_usize(image.data.data.len() / 64)?;
                if let Some(codec) = image.codec {
                    if image.data.problem.is_some() {
                        self.features.add(Feature::Damaged);
                    }
                    let data = image.data.data;
                    let codec = match self.codec(codec, &data)? {
                        Ok(codec) => codec,
                        Err(why) => return Ok(XObject::Image(Err(why))),
                    };
                    return Ok(XObject::Scaled(Rc::new(Scaled {
                        dict: stream.dict.clone(),
                        data,
                        codec,
                        scales: RefCell::new(Vec::new()),
                    })));
                }
                let image = crate::image::read(
                    self.doc,
                    Source::XObject,
                    &stream.dict,
                    image.data,
                    None,
                    &mut self.budget,
                    &mut self.features,
                )?;
                Ok(XObject::Image(image.map(Rc::new)))
            }
            Some(b"Form") => Ok(XObject::Form(self.form(&stream)?)),
            _ => Ok(XObject::Other),
        }
    }

    /// An inline image (§8.9.7): read, drawn, and forgotten.
    fn inline_image(&mut self, op: &Operation<'_>, resources: &Resources) -> Result<(), Exhausted> {
        let (Some(Object::Dict(dict)), Some(data)) = (op.operands.first(), op.inline_data) else {
            self.features.add(Feature::Damaged);
            return Ok(());
        };
        let image = self.doc.inline_image_codec_data(dict, data);
        let image = crate::jbig2::settle(self.doc, dict, image, &mut self.budget)?;
        self.budget.spend_usize(image.data.data.len() / 64)?;
        let read = if let Some(codec) = image.codec {
            if image.data.problem.is_some() {
                self.features.add(Feature::Damaged);
            }
            // An inline image is not JPEG 2000 (§8.9.7).
            let codec = match codec.0 {
                ImageCodec::Jpx => Err(Unread::Invalid),
                ImageCodec::Dct | ImageCodec::Jbig2 => self.codec(codec, &image.data.data)?,
            };
            let Ok(codec) = codec else {
                self.features.add(Feature::Damaged);
                return Ok(());
            };
            let scale = self.scale(&codec);
            self.scaled_image(dict, &image.data.data, &codec, scale, Source::Inline(resources))?
        } else {
            crate::image::read(
                self.doc,
                Source::Inline(resources),
                dict,
                image.data,
                None,
                &mut self.budget,
                &mut self.features,
            )?
        };
        match read {
            Ok(image) => self.draw_image(&image),
            Err(Unread::Unsupported) => {
                self.features.add(Feature::InlineImage);
                Ok(())
            }
            Err(Unread::Invalid) => {
                self.features.add(Feature::Damaged);
                Ok(())
            }
        }
    }

    /// What decodes an image whose codec is `codec`, its headers read; or why they cannot be.
    fn codec(
        &mut self,
        (codec, params): (ImageCodec, Dict),
        data: &[u8],
    ) -> Result<Result<Codec, Unread>, Exhausted> {
        Ok(match codec {
            ImageCodec::Jpx => crate::jpx::probe(data, &mut self.budget)?.map(Codec::Jpx),
            ImageCodec::Dct => crate::jpeg::probe(data, &mut self.budget)?
                .map(|frame| Codec::Jpeg(params, frame))
                .ok_or(Unread::Invalid),
            // Decoded before it comes here.
            ImageCodec::Jbig2 => Err(Unread::Invalid),
        })
    }

    /// Where an image goes: onto whole pixels, but for the pictures that a Type 3 font's letters are made of.
    /// A pixel more on each side would make bold of those. (As `MuPDF`.)
    fn image_place(&self) -> Transform {
        if self.type3_depth > 0 { self.gs.ctm } else { mainsheet_raster::gridfit(&self.gs.ctm) }
    }

    /// The scale an image is decoded at under the current transform: the smallest whose output
    /// still covers the device pixels it is drawn over.
    fn scale(&self, codec: &Codec) -> Scale {
        let place = self.image_place();
        let (w, h) = (place.a.hypot(place.b).ceil(), place.c.hypot(place.d).ceil());
        let (w, h) = (whole(w, 1, u32::MAX), whole(h, 1, u32::MAX));
        match codec {
            Codec::Jpeg(_, frame) => Scale::Jpeg(crate::jpeg::scale_for(*frame, w, h)),
            Codec::Jpx(info) => Scale::Jpx(crate::jpx::reduction(*info, w, h)),
        }
    }

    /// An image decoded at `scale` and read with `dict`'s colour space, decode array and masks.
    fn scaled_image(
        &mut self,
        dict: &Dict,
        data: &[u8],
        codec: &Codec,
        scale: Scale,
        source: Source<'_>,
    ) -> Result<Result<Image, Unread>, Exhausted> {
        let (shape, samples, complete) = match (codec, scale) {
            (Codec::Jpeg(params, _), Scale::Jpeg(scale)) => {
                match crate::jpeg::decode(data, params, scale, &mut self.budget)? {
                    crate::jpeg::Outcome::Image(d) => {
                        let (width, height) = (d.width, d.height);
                        let components = d.components;
                        let shape = Shape {
                            width,
                            height,
                            components,
                            space: None,
                            opacity: None,
                            smooth: false,
                        };
                        (shape, d.samples, d.complete)
                    }
                    crate::jpeg::Outcome::Invalid => return Ok(Err(Unread::Invalid)),
                    // Not drawn, and named as an image not drawn.
                    crate::jpeg::Outcome::TooLarge => return Ok(Err(Unread::Unsupported)),
                }
            }
            (Codec::Jpx(_), Scale::Jpx(reduce)) => {
                let opacity = dict.get(b"SMaskInData").and_then(|v| self.doc.resolve(v).ok());
                let opacity = opacity.and_then(|v| v.as_int()).unwrap_or(0);
                let wanted = crate::jpx::Wanted {
                    space: crate::image::named_space(self.doc, dict),
                    opacity: u8::try_from(opacity).ok().filter(|o| *o <= 2).unwrap_or(0),
                };
                // What the colours were blended with: black, unless the dictionary says.
                let matte = (wanted.opacity == 2).then(|| {
                    let given = dict.get(b"Matte").and_then(|m| self.doc.resolve(m).ok());
                    given.and_then(|m| number_array(&m)).unwrap_or_else(|| vec![0.0; 3])
                });
                match crate::jpx::decode(data, reduce, wanted, &mut self.budget)? {
                    crate::jpx::Outcome::Image(d) => {
                        let shape = Shape {
                            width: d.width,
                            height: d.height,
                            components: d.components,
                            space: Some(d.space),
                            opacity: d.opacity.map(|o| (o, matte)),
                            smooth: true,
                        };
                        (shape, d.samples, d.complete)
                    }
                    crate::jpx::Outcome::Invalid => return Ok(Err(Unread::Invalid)),
                    crate::jpx::Outcome::Beyond => return Ok(Err(Unread::Unsupported)),
                }
            }
            _ => return Ok(Err(Unread::Invalid)),
        };
        if !complete {
            self.features.add(Feature::Damaged);
        }
        let samples = mainsheet_pdf_syntax::Decoded { data: samples, problem: None };
        crate::image::read(
            self.doc,
            source,
            dict,
            samples,
            Some(shape),
            &mut self.budget,
            &mut self.features,
        )
    }

    /// Draws a scaled image `XObject`, decoded at the scale it is drawn at, once per scale while
    /// there is room to keep it.
    fn draw_scaled(&mut self, scaled: &Scaled) -> Result<(), Exhausted> {
        if self.gs.ctm.invert().is_none() {
            return Ok(());
        }
        let scale = self.scale(&scaled.codec);
        let cached =
            scaled.scales.borrow().iter().find(|(s, _)| *s == scale).map(|(_, i)| i.clone());
        let image = if let Some(image) = cached {
            image
        } else {
            let image = self
                .scaled_image(&scaled.dict, &scaled.data, &scaled.codec, scale, Source::XObject)?
                .map(Rc::new);
            let size = image.as_ref().map_or(0, |i| i.bytes());
            if size <= self.image_room {
                self.image_room = self.image_room.saturating_sub(size);
                scaled.scales.borrow_mut().push((scale, image.clone()));
            }
            image
        };
        match image {
            Ok(image) => self.draw_image(&image),
            Err(Unread::Unsupported) => {
                self.features.add(Feature::Image);
                Ok(())
            }
            Err(Unread::Invalid) => {
                self.features.add(Feature::Damaged);
                Ok(())
            }
        }
    }

    /// Draws an image into the unit square under the current transform (§8.9.5): only the
    /// part that can show is converted, reduced by a whole factor per axis to about the size
    /// it is drawn at.
    fn draw_image(&mut self, image: &Image) -> Result<(), Exhausted> {
        self.budget.spend(IMAGE_COST)?;
        let pattern = self.gs.fill.pattern.clone().filter(|_| image.is_stencil());
        let fill = match self.gs.shown(&self.gs.fill) {
            Some(colour) if image.is_stencil() => colour,
            // A stencil in a colour that paints nothing draws nothing.
            None if image.is_stencil() && pattern.is_none() => return Ok(()),
            _ => Rgb::BLACK,
        };
        // A singular transform maps the image onto a line or a point: nothing to draw.
        if self.gs.ctm.invert().is_none() {
            return Ok(());
        }
        let place = self.image_place();
        let Some([u0, v0, u1, v1]) =
            mainsheet_raster::visible_unit(&self.pixmap, &self.gs.clip, &place)
        else {
            return Ok(());
        };
        let (gw, gh) = image.grid;
        // Along each side, as many tile pixels as device pixels when the image is drawn
        // smaller than its samples (fitted images are a whole number of pixels), otherwise
        // one per sample. Tile rows run down from the top of the unit square (v = 1); one
        // pixel of margin keeps the edges' samples.
        let side = |grid: u32, device: f64| {
            if f64::from(grid) > device { whole(device.ceil(), 1, grid) } else { grid }
        };
        let axis = |grid: u32, size: u32, lo: f64, hi: f64| {
            let n = f64::from(size);
            Axis {
                grid,
                size,
                from: whole(lo * n - 1.0, 0, size),
                to: whole((hi * n + 1.0).ceil(), 0, size),
            }
        };
        let (mut wide, mut high) =
            (side(gw, place.a.hypot(place.b)), side(gh, place.c.hypot(place.d)));
        // The tile's size before any shrinking to fit the page decides smoothing.
        let natural = (f64::from(wide), f64::from(high));
        let mut region =
            Region { x: axis(gw, wide, u0, u1), y: axis(gh, high, 1.0 - v1, 1.0 - v0) };
        // A tile is never much larger than the page: a sheared or rotated image's visible part
        // can bound far more of it than shows, so past the limit the tile is coarser.
        let (right, bottom) = self.pixmap.reach();
        let limit = u64::from(right)
            .saturating_mul(u64::from(bottom))
            .saturating_mul(2)
            .saturating_add(TILE_SLACK);
        let pixels = |r: &Region| {
            u64::from(r.x.to.saturating_sub(r.x.from))
                .saturating_mul(u64::from(r.y.to.saturating_sub(r.y.from)))
        };
        let count = pixels(&region);
        if count > limit {
            #[expect(clippy::cast_precision_loss, reason = "a ratio of pixel counts")]
            #[expect(clippy::as_conversions, reason = "a ratio of pixel counts")]
            let shrink = (limit as f64 / count as f64).sqrt();
            wide = whole(f64::from(wide) * shrink, 1, wide);
            high = whole(f64::from(high) * shrink, 1, high);
            region = Region { x: axis(gw, wide, u0, u1), y: axis(gh, high, 1.0 - v1, 1.0 - v0) };
        }
        // A stencil's one colour has been through the transfer function already.
        let transfer = self.gs.transfer.clone().filter(|_| !image.is_stencil());
        let Some((rgba, width, height)) =
            image.tile(region, fill, transfer.as_deref(), &mut self.budget)?
        else {
            return Ok(());
        };
        let (Region { x, y }, sx, sy) =
            (region, f64::from(region.x.size), f64::from(region.y.size));
        let tile = Transform::new(
            1.0 / sx,
            0.0,
            0.0,
            -1.0 / sy,
            f64::from(x.from) / sx,
            1.0 - f64::from(y.from) / sy,
        );
        let placed = PlacedImage {
            image: mainsheet_raster::Image { width, height, rgba: &rgba },
            place,
            tile,
            full: natural,
            interpolate: image.interpolate,
            shaped: !image.is_softly_masked() || self.gs.alpha_is_shape,
            origin: self.origin,
        };
        // An image with a soft mask of its own is seen through that alone (§11.6.5.2).
        let clip = if image.is_softly_masked() { self.gs.clip.clone() } else { self.seen()? };
        let (clip, ink) = (&clip, self.gs.fill_ink());
        if let Some(pattern) = pattern {
            let clip = clip_to_image(&self.pixmap, &placed, clip, &mut self.budget)?;
            return self.paint_pattern(&pattern, &Inside::Clip, ink, &clip);
        }
        mainsheet_raster::draw_image(&mut self.pixmap, &placed, ink, clip, &mut self.budget)
    }

    fn form(&mut self, stream: &Stream) -> Result<Rc<Form>, Exhausted> {
        let decoded = self.doc.stream_data(stream);
        if decoded.problem.is_some() {
            self.features.add(Feature::Damaged);
        }
        self.budget.spend_usize(decoded.data.len() / 64)?;
        let dict: &Dict = &stream.dict;
        let resolve = |key: &[u8]| dict.get(key).and_then(|v| self.doc.resolve(v).ok());
        let bbox = resolve(b"BBox")
            .and_then(|b| number_array(&b))
            .and_then(|n| <[f64; 4]>::try_from(n).ok());
        let matrix = matrix(resolve(b"Matrix").as_ref()).unwrap_or(Transform::IDENTITY);
        let group = match resolve(b"Group") {
            Some(Object::Dict(g)) if g.name(b"S") == Some(b"Transparency") => {
                let flag = |key: &[u8]| matches!(g.get(key), Some(Object::Bool(true)));
                Some(Group { isolated: flag(b"I"), knockout: flag(b"K") })
            }
            _ => None,
        };
        let resources = match dict.get(b"Resources") {
            Some(r) => Some(Rc::new(Resources::new(self.doc, Some(r), &mut self.budget)?)),
            None => None,
        };
        Ok(Rc::new(Form { data: decoded.data, matrix, bbox, resources, group }))
    }

    /// Lays a clear layer over `area`, paid for, to paint into until [`Interp::lift`].
    fn cover(&mut self, area: Area, group: Group) -> Result<(), Exhausted> {
        self.pay_layer(area.width, area.height)?;
        match std::mem::take(&mut self.pixmap).cover(area, group) {
            Ok(layer) => {
                self.pixmap = layer;
                Ok(())
            }
            Err(back) => {
                self.pixmap = *back;
                Err(Exhausted)
            }
        }
    }

    /// Takes the last layer off, leaving what it covered to paint on.
    fn lift(&mut self) -> Option<Pixmap> {
        let (below, layer) = std::mem::take(&mut self.pixmap).lift();
        self.pixmap = below;
        layer
    }

    /// Runs `draw` in the graphics state `gs`, with no path, text or saved states; everything it
    /// changes of these is put back.
    fn aside(
        &mut self,
        gs: GState,
        uncoloured: bool,
        draw: impl FnOnce(&mut Self) -> Result<(), Exhausted>,
    ) -> Result<(), Exhausted> {
        let gs = std::mem::replace(&mut self.gs, gs);
        let stack = std::mem::take(&mut self.stack);
        let path = std::mem::take(&mut self.path);
        let pending = self.pending_clip.take();
        let text = std::mem::take(&mut self.text);
        let uncoloured = std::mem::replace(&mut self.uncolored, uncoloured);
        let result = draw(self);
        self.gs = gs;
        self.stack = stack;
        self.path = path;
        self.pending_clip = pending;
        self.text = text;
        self.uncolored = uncoloured;
        result
    }

    /// Draws a transparency group (§11.6.6): its content into a layer of its own, from an opaque,
    /// Normal state, and the layer then onto what was there, in the ink the group was shown with.
    fn draw_group(
        &mut self,
        key: Ref,
        form: &Form,
        group: Group,
        outer: &Rc<Resources>,
    ) -> Result<(), Exhausted> {
        let ctm = form.matrix.then(&self.gs.ctm);
        let mut bbox = Path::new();
        let inside = match form.bbox {
            Some([x0, y0, x1, y1]) => {
                bbox.rect(x0, y0, x1 - x0, y1 - y0);
                Inside::Fill { path: &bbox, ctm: &ctm, rule: FillRule::NonZero }
            }
            None => Inside::Clip,
        };
        self.in_group(&inside, group, self.gs.fill_ink(), |interp| {
            let gs = &mut interp.gs;
            (gs.fill_alpha, gs.stroke_alpha, gs.blend) = (1.0, 1.0, Blend::Normal);
            interp.draw_form(key, form, outer)
        })
    }

    /// Runs `draw` on a layer of its own over what shows of `inside`, without the clip and the soft
    /// mask, and paints the layer through them in `ink`; the graphics state is put back.
    fn in_group(
        &mut self,
        inside: &Inside<'_>,
        group: Group,
        ink: Ink,
        draw: impl FnOnce(&mut Self) -> Result<(), Exhausted>,
    ) -> Result<(), Exhausted> {
        let shown = visible_area(&self.pixmap, inside, &self.gs.clip, &mut self.budget)?;
        let Some(area) = shown else { return Ok(()) };
        self.cover(area, group)?;
        let saved = self.gs.clone();
        // The clip is applied to the layer as a whole, once, and not to each thing in it.
        self.gs.clip_to(Clip::none());
        self.gs.mask = None;
        let drawn = draw(self);
        self.gs = saved;
        if let Some(layer) = self.lift() {
            let clip = self.seen()?;
            paint_group(&mut self.pixmap, &layer, ink, &clip, &mut self.budget)?;
        }
        drawn
    }

    /// Draws a form (§8.10.1): in its own graphics state, through its matrix, clipped to its
    /// bounding box.
    fn draw_form(&mut self, key: Ref, form: &Form, outer: &Rc<Resources>) -> Result<(), Exhausted> {
        self.budget.spend(FORM_COST)?;
        let saved = self.gs.clone();
        let depth = self.stack.len();
        let path = std::mem::take(&mut self.path);
        let pending = self.pending_clip.take();
        self.gs.ctm = form.matrix.then(&self.gs.ctm);
        self.gs.base = self.gs.ctm;
        if let Some([x0, y0, x1, y1]) = form.bbox.filter(|_| self.reading.is_none()) {
            let mut bbox = Path::new();
            bbox.rect(x0, y0, x1 - x0, y1 - y0);
            let (w, h) = self.pixmap.reach();
            let (clip, ctm, rule) = (&self.gs.clip, &self.gs.ctm, FillRule::NonZero);
            let clip = clip.intersect_path(w, h, &bbox, ctm, rule, &mut self.budget)?;
            self.gs.clip_to(clip);
        }
        self.forms.push(key);
        let resources = form.resources.as_ref().unwrap_or(outer);
        let result = if self.gs.clip.is_empty() {
            Ok(())
        } else {
            self.run(&form.data, &Rc::clone(resources))
        };
        self.forms.pop();
        self.stack.truncate(depth);
        self.gs = saved;
        self.path = path;
        self.pending_clip = pending;
        result
    }
}

/// `v` rounded down to a whole number in `lo..=hi`; NaN gives `lo`.
pub(crate) fn whole(v: f64, lo: u32, hi: u32) -> u32 {
    let v = if v.is_nan() { 0.0 } else { v.floor() };
    to_u32(v.clamp(0.0, f64::from(u32::MAX))).unwrap_or(0).clamp(lo, hi.max(lo))
}

fn cap(v: f64) -> Cap {
    match crate_round(v) {
        1 => Cap::Round,
        2 => Cap::Square,
        _ => Cap::Butt,
    }
}

fn join(v: f64) -> Join {
    match crate_round(v) {
        1 => Join::Round,
        2 => Join::Bevel,
        _ => Join::Miter,
    }
}

fn crate_round(v: f64) -> i64 {
    mainsheet_pdf_syntax::whole_real(v.round()).unwrap_or(0)
}

fn dash(array: &Object, phase: f64) -> Option<Dash> {
    let mut array = number_array(array)?;
    array.truncate(MAX_DASH);
    if array.is_empty() {
        return None;
    }
    Some(Dash { array, phase })
}
