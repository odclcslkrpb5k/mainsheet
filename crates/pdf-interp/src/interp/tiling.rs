//! Tiling patterns (ISO 32000-2 §8.7.3): a cell of content, painted over and over.
//!
//! The method is `PDFium`'s (chromium/8149, `cpdf_rendertiling.cpp`), so that cells land on the
//! same pixels: the cell is drawn once into a transparent layer of whole pixels, its content
//! stretched to fill them, and that is repeated at each cell's rounded place. A cell too large
//! for what shows is drawn directly instead, once for each place it shows.

use std::cell::OnceCell;
use std::rc::Rc;

use mainsheet_pdf_syntax::{Object, Ref};
use mainsheet_raster::{
    Area, Clip, Exhausted, FillRule, Inside, Path, Pixmap, Point, Rgb, Transform, paint_layer,
    place_layer, visible_area,
};

use super::{Colour, Form, GState, Interp, MAX_FORM_DEPTH, Space};
use crate::features::Feature;
use crate::resources::Resources;

/// Budget per place a cell is repeated at, besides its pixels: working the place out, and the
/// calls that composite it (about 60 ns, against 1 to 9 ns a unit: tests/scaling.rs).
const PLACE_COST: u64 = 16;
/// Budget per pixel of a layer made: cleared, and its four bytes held.
const LAYER_PIXEL_COST: u64 = 2;
/// A cell of fewer pixels than this is drawn at [`SMALL_SIDE`] pixels a side and shrunk, as
/// `PDFium` does: drawn at its own size its content would mostly fall between pixels.
const SMALL_CELL: u32 = 16;
const SMALL_SIDE: u32 = 8;

/// A tiling pattern, read once per resource name.
#[derive(Debug)]
pub(crate) struct Tiling {
    /// Its object, by which a pattern that paints with itself is caught.
    key: Option<Ref>,
    /// The cell's content, resources, box, and the pattern's matrix.
    form: Rc<Form>,
    bbox: [f64; 4],
    step: (f64, f64),
    /// Whether the cell sets its own colours (`PaintType` 1), or is painted in the current one.
    coloured: bool,
}

/// A tiling pattern as it was selected: where its matrix puts it, the colour an uncoloured one
/// is painted in, and its cell once drawn (it is the same wherever the pattern is used).
#[derive(Debug)]
pub(crate) struct Placed {
    pub(super) tiling: Rc<Tiling>,
    pub(super) to_device: Transform,
    pub(super) colour: Option<Rgb>,
    cell: OnceCell<Pixmap>,
}

impl Placed {
    pub(super) fn new(tiling: Rc<Tiling>, to_device: Transform, colour: Option<Rgb>) -> Self {
        Self { tiling, to_device, colour, cell: OnceCell::new() }
    }
}

impl Tiling {
    pub(super) fn coloured(&self) -> bool {
        self.coloured
    }

    pub(super) fn matrix(&self) -> Transform {
        self.form.matrix
    }
}

/// A box in device pixels.
struct DeviceBox {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

/// The box around `[x0, y0, x1, y1]` mapped through `m`.
fn mapped([x0, y0, x1, y1]: [f64; 4], m: &Transform) -> DeviceBox {
    let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| m.apply(Point::new(x, y)));
    let least = |pick: fn(&Point) -> f64| corners.iter().map(pick).fold(f64::INFINITY, f64::min);
    let most = |pick: fn(&Point) -> f64| corners.iter().map(pick).fold(f64::NEG_INFINITY, f64::max);
    DeviceBox { x0: least(|p| p.x), y0: least(|p| p.y), x1: most(|p| p.x), y1: most(|p| p.y) }
}

/// `v` as an `i32`; `None` if it is not a whole number in range.
fn whole(v: f64) -> Option<i32> {
    if !(v.is_finite() && v >= f64::from(i32::MIN) && v <= f64::from(i32::MAX)) {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "checked above to be finite and within i32"
    )]
    let i = v as i32;
    Some(i)
}

fn shift(x: f64, y: f64) -> Transform {
    Transform::new(1.0, 0.0, 0.0, 1.0, x, y)
}

/// The columns and rows of cells that touch `area`, inclusive.
struct Cells {
    columns: (i32, i32),
    rows: (i32, i32),
}

impl Placed {
    fn cells(&self, area: Area) -> Option<Cells> {
        let back = self.to_device.invert()?;
        let (x, y) = (f64::from(area.x), f64::from(area.y));
        let device = [x, y, x + f64::from(area.width), y + f64::from(area.height)];
        let shown = mapped(device, &back);
        let [x0, y0, x1, y1] = self.tiling.bbox;
        let (dx, dy) = self.tiling.step;
        Some(Cells {
            columns: (
                whole(((shown.x0 - x1) / dx).ceil())?,
                whole(((shown.x1 - x0) / dx).floor())?,
            ),
            rows: (whole(((shown.y0 - y1) / dy).ceil())?, whole(((shown.y1 - y0) / dy).floor())?),
        })
    }

    /// When cells meet edge to edge and lie square to the pixels, `PDFium` steps them by whole
    /// pixels from the pattern's rounded origin, so that no seam opens between them.
    fn aligned(&self) -> bool {
        let [x0, y0, x1, y1] = self.tiling.bbox;
        let m = &self.to_device;
        // CFX_Matrix::IsScaled and Is90Rotated: the other pair a thousandth of this one.
        let square = (m.b * 1000.0).abs() < m.a.abs() && (m.c * 1000.0).abs() < m.d.abs();
        let turned = (m.a * 1000.0).abs() < m.b.abs() && (m.d * 1000.0).abs() < m.c.abs();
        same(x0, 0.0)
            && same(y0, 0.0)
            && same(x1, self.tiling.step.0)
            && same(y1, self.tiling.step.1)
            && (square || turned)
    }
}

/// Equal in the single precision `PDFium` reads these numbers in.
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= f64::from(f32::EPSILON) * b.abs()
}

impl Interp<'_, '_, '_> {
    /// The tiling pattern `object` describes (its stream), or `None` if it cannot be drawn.
    pub(super) fn read_tiling(
        &mut self,
        object: &Object,
        stream: &mainsheet_pdf_syntax::Stream,
    ) -> Result<Option<Rc<Tiling>>, Exhausted> {
        let get = |key: &[u8]| stream.dict.get(key).and_then(|v| self.doc.resolve(v).ok());
        let number = |key: &[u8]| get(key).and_then(|v| v.as_number()).unwrap_or(0.0).abs();
        let step = (number(b"XStep"), number(b"YStep"));
        let coloured = get(b"PaintType").and_then(|v| v.as_int()) == Some(1);
        let form = self.form(stream)?;
        let Some([x0, y0, x1, y1]) = form.bbox else { return Ok(None) };
        let bbox = [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)];
        let usable = bbox.iter().chain([&step.0, &step.1]).all(|v| v.is_finite());
        if !usable || step.0 <= 0.0 || step.1 <= 0.0 {
            return Ok(None);
        }
        let key = if let Object::Ref(r) = object { Some(*r) } else { None };
        Ok(Some(Rc::new(Tiling { key, form, bbox, step, coloured })))
    }

    /// Paints `inside` with the pattern, at opacity `alpha`, seen through `clip`.
    pub(super) fn paint_tiling(
        &mut self,
        pattern: &Placed,
        inside: &Inside<'_>,
        alpha: f64,
        clip: &Clip,
    ) -> Result<(), Exhausted> {
        let tiling = &pattern.tiling;
        if self.forms.len() >= MAX_FORM_DEPTH || tiling.key.is_some_and(|k| self.forms.contains(&k))
        {
            self.features.add(Feature::Damaged);
            return Ok(());
        }
        let Some(area) = visible_area(&self.pixmap, inside, clip, &mut self.budget)? else {
            return Ok(());
        };
        let Some(cells) = pattern.cells(area) else { return Ok(()) };
        let m = &pattern.to_device;
        let cell_box = mapped(tiling.bbox, m);
        let (wide, high) = (cell_box.x1 - cell_box.x0, cell_box.y1 - cell_box.y0);
        let mut screen = self.layer(area.width, area.height)?;
        if wide.ceil() > f64::from(area.width) || high.ceil() > f64::from(area.height) {
            for column in cells.columns.0..=cells.columns.1 {
                for row in cells.rows.0..=cells.rows.1 {
                    self.budget.spend(PLACE_COST)?;
                    let (dx, dy) = self.moved(pattern, column, row);
                    let to_screen = m.then(&shift(dx - f64::from(area.x), dy - f64::from(area.y)));
                    screen = self.draw_cell(pattern, &to_screen, screen)?;
                }
            }
        } else {
            let (Some(width), Some(height)) = (whole(wide.ceil()), whole(high.ceil())) else {
                return Ok(());
            };
            let (width, height) = (width.max(1), height.max(1));
            if pattern.cell.get().is_none() {
                let cell = self.cell(pattern, &cell_box, width, height)?;
                let _first = pattern.cell.set(cell);
            }
            let Some(cell) = pattern.cell.get() else { return Ok(()) };
            if pattern.aligned() {
                let from = |origin: f64, start: i32, side: i32| {
                    let origin = whole(origin.round()).unwrap_or(0).saturating_sub(start);
                    origin.checked_rem_euclid(side).unwrap_or(0).saturating_sub(side)
                };
                let (x0, y0) = (from(m.e, area.x, width), from(m.f, area.y, height));
                let (right, bottom) = (i64::from(area.width), i64::from(area.height));
                let mut x = x0;
                while i64::from(x) < right {
                    let mut y = y0;
                    while i64::from(y) < bottom {
                        self.budget.spend(PLACE_COST)?;
                        place_layer(&mut screen, cell, (x, y), &mut self.budget)?;
                        y = y.saturating_add(height);
                    }
                    x = x.saturating_add(width);
                }
            } else {
                for column in cells.columns.0..=cells.columns.1 {
                    for row in cells.rows.0..=cells.rows.1 {
                        self.budget.spend(PLACE_COST)?;
                        let (dx, dy) = self.moved(pattern, column, row);
                        let (Some(x), Some(y)) =
                            (whole((cell_box.x0 + dx).round()), whole((cell_box.y0 + dy).round()))
                        else {
                            continue;
                        };
                        let at = (x.saturating_sub(area.x), y.saturating_sub(area.y));
                        place_layer(&mut screen, cell, at, &mut self.budget)?;
                    }
                }
            }
        }
        paint_layer(
            &mut self.pixmap,
            inside,
            &screen,
            (area.x, area.y),
            alpha,
            clip,
            &mut self.budget,
        )
    }

    /// How far the cell at `column`, `row` lies from the first, in device pixels.
    #[expect(clippy::unused_self, reason = "read beside the drawing it places")]
    fn moved(&self, pattern: &Placed, column: i32, row: i32) -> (f64, f64) {
        let m = &pattern.to_device;
        let (dx, dy) = pattern.tiling.step;
        let at = m.apply(Point::new(f64::from(column) * dx, f64::from(row) * dy));
        (at.x - m.e, at.y - m.f)
    }

    /// A clear layer, paid for.
    fn layer(&mut self, width: u32, height: u32) -> Result<Pixmap, Exhausted> {
        let pixels = u64::from(width).saturating_mul(u64::from(height));
        self.budget.spend(pixels.saturating_mul(LAYER_PIXEL_COST))?;
        Pixmap::transparent(width, height).ok_or(Exhausted)
    }

    /// The pattern's cell in `width × height` pixels, its box stretched to fill them.
    fn cell(
        &mut self,
        pattern: &Placed,
        cell_box: &DeviceBox,
        width: i32,
        height: i32,
    ) -> Result<Pixmap, Exhausted> {
        let side = |v: i32| u32::try_from(v).unwrap_or(1).max(1);
        let (width, height) = (side(width), side(height));
        let small = width.saturating_mul(height) < SMALL_CELL;
        let (w, h) = if small { (SMALL_SIDE, SMALL_SIDE) } else { (width, height) };
        // A box with no extent along a side is stretched along it from nothing: left as it is.
        let scale = |pixels: u32, extent: f64| {
            if extent > 0.0 { f64::from(pixels) / extent } else { 1.0 }
        };
        let (sx, sy) = (scale(w, cell_box.x1 - cell_box.x0), scale(h, cell_box.y1 - cell_box.y0));
        let fit = Transform::new(sx, 0.0, 0.0, sy, -cell_box.x0 * sx, -cell_box.y0 * sy);
        let layer = self.layer(w, h)?;
        let cell = self.draw_cell(pattern, &pattern.to_device.then(&fit), layer)?;
        if small { cell.shrunk(width, height).ok_or(Exhausted) } else { Ok(cell) }
    }

    /// Runs the cell's content into `target` through `ctm`, in a graphics state of its own;
    /// everything it changes here is put back.
    fn draw_cell(
        &mut self,
        pattern: &Placed,
        ctm: &Transform,
        target: Pixmap,
    ) -> Result<Pixmap, Exhausted> {
        let tiling = &pattern.tiling;
        self.budget.spend(super::FORM_COST)?;
        let mut gs = GState::new(*ctm);
        if let Some(rgb) = pattern.colour.filter(|_| !tiling.coloured) {
            let colour = Colour { space: Rc::new(Space::Rgb), rgb: Some(rgb), pattern: None };
            (gs.fill, gs.stroke) = (colour.clone(), colour);
        }
        let mut bbox = Path::new();
        let [x0, y0, x1, y1] = tiling.bbox;
        bbox.rect(x0, y0, x1 - x0, y1 - y0);
        let (w, h) = (target.width(), target.height());
        gs.clip = gs.clip.intersect_path(w, h, &bbox, ctm, FillRule::NonZero, &mut self.budget)?;
        let page = std::mem::replace(&mut self.pixmap, target);
        let gs = std::mem::replace(&mut self.gs, gs);
        let stack = std::mem::take(&mut self.stack);
        let path = std::mem::take(&mut self.path);
        let pending = self.pending_clip.take();
        let text = std::mem::take(&mut self.text);
        let uncoloured = std::mem::replace(&mut self.uncolored, !tiling.coloured);
        let origin = std::mem::take(&mut self.origin);
        // A pattern given directly (a damaged file) has no reference: the depth still counts.
        self.forms.push(tiling.key.unwrap_or(Ref { num: 0, generation: u16::MAX }));
        let empty = Rc::new(Resources::default());
        let resources = tiling.form.resources.as_ref().unwrap_or(&empty);
        let result = self.run(&tiling.form.data, resources);
        self.forms.pop();
        self.gs = gs;
        self.stack = stack;
        self.path = path;
        self.pending_clip = pending;
        self.text = text;
        self.uncolored = uncoloured;
        self.origin = origin;
        let drawn = std::mem::replace(&mut self.pixmap, page);
        result.map(|()| drawn)
    }
}
