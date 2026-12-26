//! Shadings (ISO 32000-2 §8.7.4.5): all seven types, read once and drawn through any matrix.
//!
//! The two oracles agree on them inside their edges (M5 stage 4's probe, 2026-12-22); where a
//! choice is left, or a dictionary is damaged, this follows `PDFium` (chromium/8149,
//! `cpdf_rendershading.cpp`, `cpdf_shadingpattern.cpp`, `cpdf_meshstream.cpp`): colours through
//! a table of 256 steps, a pixel sampled at its corner, mesh corners turned into RGB before they
//! are blended (or blended as a function's input), and which dictionaries are usable at all.
#![expect(
    clippy::many_single_char_names,
    reason = "the geometry's own names: x y t, and the quadratic's a b c"
)]

use mainsheet_color::function::Function;
use mainsheet_pdf_syntax::{Dict, Object};
use mainsheet_raster::{
    Budget, Clip, Exhausted, FillRule, Ink, Inside, Mesh, Path, Pixmap, Point, Rgb, Transform,
    Vertex, paint_shaded,
};

use crate::colour::{Functions, Lookup, Space, single};
use crate::features::{Feature, Features};

/// Steps of colour between a shading's ends: `PDFium`'s `kShadingSteps` (and `MuPDF`'s).
const STEPS: u16 = 256;
/// Below this a radial shading's quadratic coefficients count as zero: `PDFium`'s
/// `FXSYS_IsFloatZero`.
const ZERO: f64 = 0.0001;
/// Budget per pixel for an axial shading's position along its axis.
const AXIAL_COST: u64 = 1;
/// Budget per pixel for a radial shading's quadratic.
const RADIAL_COST: u64 = 4;
/// Budget per pixel for calling a function-based shading's functions, besides their own cost.
const CALL_COST: u64 = 16;
/// Budget per pixel to look one up in a mesh's tile.
const TILE_COST: u64 = 1;
/// Budget per vertex, or patch corner, read from a mesh: its bits and its colour.
const VERTEX_COST: u64 = 16;

/// A shading, ready to draw.
#[derive(Debug)]
pub(crate) struct Shading {
    kind: Kind,
    /// Painted where the shading does not, in a pattern only (§8.7.4.3).
    background: Option<Rgb>,
    bbox: Option<[f64; 4]>,
}

#[derive(Debug)]
enum Kind {
    /// Type 2: along the axis from the first point to the second.
    Axial { coords: [f64; 4], extend: [bool; 2], steps: Vec<Rgb> },
    /// Type 3: between two circles (x, y, radius each).
    Radial { coords: [f64; 6], extend: [bool; 2], steps: Vec<Rgb> },
    /// Type 1: a function of the position. `to_domain` maps shading space to the domain.
    Position { domain: [f64; 4], to_domain: Transform, colours: Colours },
    /// Types 4 to 7.
    Mesh(MeshData),
}

/// How a mesh's stream lists its corners.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listing {
    /// Type 4: triangles, each after the first able to share an edge.
    Free,
    /// Type 5: rows of this many vertices.
    Lattice(usize),
    /// Types 6 and 7: Bézier patches, with 12 control points or 16.
    Patches(usize),
}

/// A mesh shading's stream, still packed: it is read as it is drawn.
#[derive(Debug)]
struct MeshData {
    listing: Listing,
    data: Vec<u8>,
    coordinate_bits: u32,
    component_bits: u32,
    flag_bits: u32,
    /// x and y's ranges.
    decode: [f64; 4],
    /// Each colour component's range (the function's input's, with functions).
    ranges: Vec<[f64; 2]>,
    space: Space,
    /// The colours over the first range, when the mesh has functions.
    steps: Option<Vec<Rgb>>,
}

/// A shading's colour space and functions.
#[derive(Debug)]
struct Colours {
    space: Space,
    functions: Vec<Function>,
}

impl Colours {
    /// The colour the functions give for `input`; black where they fail, as `PDFium`.
    fn at(&self, input: &[f32]) -> Rgb {
        let mut comps = Vec::new();
        for function in &self.functions {
            let outputs = function.eval(input).unwrap_or_default();
            comps.extend(outputs.iter().take(function.outputs()).map(|&v| f64::from(v)));
        }
        self.space.to_rgb(&comps)
    }

    /// The most work [`Colours::at`] takes.
    fn cost(&self) -> u64 {
        self.functions
            .iter()
            .map(Function::cost)
            .fold(self.space.convert_cost().saturating_add(CALL_COST), u64::saturating_add)
    }

    /// The colours at [`STEPS`] even steps from `from` towards `to`.
    fn steps(&self, from: f64, to: f64, budget: &mut Budget) -> Result<Vec<Rgb>, Exhausted> {
        budget.spend(u64::from(STEPS).saturating_mul(self.cost()))?;
        Ok((0..STEPS)
            .map(|i| self.at(&[single((to - from) * f64::from(i) / f64::from(STEPS) + from)]))
            .collect())
    }

    /// Whether the functions fit the space (`PDFium`'s `ValidateFunctions`): one giving every
    /// component, or one for each, each of `inputs` inputs.
    fn fit(&self, inputs: usize) -> bool {
        let n = self.space.components();
        let outputs = match self.functions.len() {
            1 => n,
            count if count == n => 1,
            _ => return false,
        };
        n > 0 && self.functions.iter().all(|f| f.inputs() == inputs && f.outputs() == outputs)
    }
}

/// A shading dictionary's entries, as `PDFium` reads them.
struct Entries<'d, 'l> {
    dict: &'d Dict,
    lookup: &'l mut dyn Lookup,
}

impl Entries<'_, '_> {
    fn get(&mut self, key: &[u8]) -> Option<Object> {
        let value = self.dict.get(key)?;
        Some(self.lookup.resolve(value))
    }

    fn int(&mut self, key: &[u8]) -> Option<i64> {
        self.get(key)?.as_int()
    }

    /// An array's numbers: 0 for an entry that is not one.
    fn numbers(&mut self, key: &[u8]) -> Option<Vec<f64>> {
        let array = self.get(key)?;
        let items = array.as_array()?;
        Some(items.iter().map(|v| self.lookup.resolve(v).as_number().unwrap_or(0.0)).collect())
    }

    /// The first `N` numbers of an array: 0 for one that is missing.
    fn first<const N: usize>(&mut self, key: &[u8]) -> Option<[f64; N]> {
        let values = self.numbers(key)?;
        let mut out = [0.0; N];
        for (slot, value) in out.iter_mut().zip(values) {
            *slot = value;
        }
        Some(out)
    }

    fn extend(&mut self) -> [bool; 2] {
        let array = self.get(b"Extend");
        let items = array.as_ref().and_then(Object::as_array).unwrap_or_default();
        let mut out = [false; 2];
        for (slot, item) in out.iter_mut().zip(items) {
            *slot = matches!(self.lookup.resolve(item), Object::Bool(true));
        }
        out
    }

    /// The colour space and the functions; `None` if one of either cannot be used.
    fn colours(&mut self, features: &mut Features) -> Option<Colours> {
        let space = self.dict.get(b"ColorSpace")?;
        let space = Space::parse(space, self.lookup, features);
        let mut functions = Vec::new();
        if let Some(entry) = self.dict.get(b"Function") {
            let resolved = self.lookup.resolve(entry);
            // An array's entries, or the one function itself, as references where they are.
            let nodes = resolved.as_array().unwrap_or(std::slice::from_ref(entry));
            for node in nodes.iter().take(space.components().max(1)) {
                functions.push(Function::build(&mut Functions(self.lookup), node)?);
            }
            // More functions than components never fit.
            if nodes.len() != functions.len() {
                return None;
            }
        }
        // An index cannot be interpolated by a function (§8.7.4.5.1).
        let usable = !matches!(space, Space::Pattern(_))
            && (functions.is_empty() || !matches!(space, Space::Indexed { .. }));
        usable.then_some(Colours { space, functions })
    }
}

impl Shading {
    /// The shading `object` describes, or `None` (noted as damage) if it cannot be drawn.
    /// Reading it, and working its table of colours out, is paid for from `budget`.
    pub(crate) fn read(
        object: &Object,
        lookup: &mut dyn Lookup,
        features: &mut Features,
        budget: &mut Budget,
    ) -> Result<Option<Self>, Exhausted> {
        let resolved = lookup.resolve(object);
        let found = match resolved.as_dict() {
            Some(dict) => {
                let mut entries = Entries { dict, lookup };
                Self::from_entries(&resolved, &mut entries, features, budget)?
            }
            None => None,
        };
        if found.is_none() {
            features.add(Feature::Damaged);
        }
        Ok(found)
    }

    fn from_entries(
        object: &Object,
        e: &mut Entries<'_, '_>,
        features: &mut Features,
        budget: &mut Budget,
    ) -> Result<Option<Self>, Exhausted> {
        let Some(colours) = e.colours(features) else { return Ok(None) };
        let data = colours.functions.iter().map(Function::data_len).fold(0, usize::saturating_add);
        budget.spend(colours.space.read_cost())?;
        budget.spend(colours.cost())?;
        budget.spend_usize(data / 64)?;
        let background = e
            .numbers(b"Background")
            .filter(|b| b.len() >= colours.space.components())
            .map(|b| colours.space.to_rgb(&b));
        let bbox = e.first::<4>(b"BBox");
        let kind = match e.int(b"ShadingType") {
            Some(1) if colours.fit(2) => {
                let domain = e.first::<4>(b"Domain").unwrap_or([0.0, 1.0, 0.0, 1.0]);
                let [a, b, c, d, tx, ty] =
                    e.first::<6>(b"Matrix").unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
                Transform::new(a, b, c, d, tx, ty).invert().map(|to_domain| Kind::Position {
                    domain,
                    to_domain,
                    colours,
                })
            }
            Some(kind @ (2 | 3)) if colours.fit(1) => {
                let [from, to] = e.first::<2>(b"Domain").unwrap_or([0.0, 1.0]);
                let extend = e.extend();
                let steps = colours.steps(from, to, budget)?;
                if kind == 2 {
                    e.first::<4>(b"Coords").map(|coords| Kind::Axial { coords, extend, steps })
                } else {
                    // A circle whose radius is less than nothing is none.
                    let circles = |[_, _, r0, _, _, r1]: &[f64; 6]| *r0 >= 0.0 && *r1 >= 0.0;
                    let coords = e.first::<6>(b"Coords").filter(circles);
                    coords.map(|coords| Kind::Radial { coords, extend, steps })
                }
            }
            Some(kind @ 4..=7) if colours.functions.is_empty() || colours.fit(1) => {
                mesh(object, kind, e, colours, budget)?.map(Kind::Mesh)
            }
            _ => None,
        };
        Ok(kind.map(|kind| Self { kind, background, bbox }))
    }

    /// Paints the shading `inside` a shape, through `to_device` (shading space to device
    /// pixels), at opacity `alpha`, seen through `clip`. As a pattern its background shows
    /// where it does not paint; under `sh` it does not (§8.7.4.2).
    #[expect(clippy::too_many_arguments, reason = "where it is painted, and how it is seen")]
    pub(crate) fn paint(
        &self,
        pixmap: &mut Pixmap,
        inside: &Inside<'_>,
        to_device: &Transform,
        ink: Ink,
        clip: &Clip,
        pattern: bool,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let Some(back) = to_device.invert() else { return Ok(()) };
        let boxed;
        let clip = if let Some([x0, y0, x1, y1]) = self.bbox {
            let mut bbox = Path::new();
            bbox.rect(x0, y0, x1 - x0, y1 - y0);
            let (w, h) = pixmap.reach();
            boxed = clip.intersect_path(w, h, &bbox, to_device, FillRule::NonZero, budget)?;
            &boxed
        } else {
            clip
        };
        let ground = if pattern { self.background } else { None };
        // PDFium samples a pixel at its corner.
        let at = |x: i32, y: i32| back.apply(Point::new(f64::from(x), f64::from(y)));
        match &self.kind {
            Kind::Axial { coords: [x0, y0, x1, y1], extend, steps } => {
                let (dx, dy) = (x1 - x0, y1 - y0);
                let length = dx * dx + dy * dy;
                // An axis of no length paints nothing (§8.7.4.5.3): `t` is then not a number.
                paint_shaded(pixmap, inside, ink, clip, AXIAL_COST, budget, |x, y| {
                    let p = at(x, y);
                    let t = ((p.x - x0) * dx + (p.y - y0) * dy) / length;
                    step(t, *extend, steps).or(ground)
                })
            }
            Kind::Radial { coords, extend, steps } => {
                let circles = Circles::new(coords, *extend);
                paint_shaded(pixmap, inside, ink, clip, RADIAL_COST, budget, |x, y| {
                    circles.at(at(x, y)).and_then(|s| step(s, *extend, steps)).or(ground)
                })
            }
            Kind::Position { domain: [x0, x1, y0, y1], to_domain, colours } => {
                paint_shaded(pixmap, inside, ink, clip, colours.cost(), budget, |x, y| {
                    let p = to_domain.apply(at(x, y));
                    let within = p.x >= *x0 && p.x <= *x1 && p.y >= *y0 && p.y <= *y1;
                    within.then(|| colours.at(&[single(p.x), single(p.y)])).or(ground)
                })
            }
            Kind::Mesh(data) => {
                let Some(mut tile) = Mesh::new(pixmap, inside, clip, budget)? else {
                    return Ok(());
                };
                data.draw(&mut tile, to_device, budget)?;
                paint_shaded(pixmap, inside, ink, clip, TILE_COST, budget, |x, y| {
                    tile.at(x, y).or(ground)
                })
            }
        }
    }
}

/// The colour at `t` (0 to 1) of `steps`; past an end, its colour if the shading extends.
fn step(t: f64, [start, end]: [bool; 2], steps: &[Rgb]) -> Option<Rgb> {
    if t.is_nan() {
        return None;
    }
    // Truncated, as PDFium's cast: just before the start is still the first step.
    let index = (t * f64::from(STEPS.saturating_sub(1))).trunc();
    if index < 0.0 {
        return steps.first().copied().filter(|_| start);
    }
    if index >= f64::from(STEPS) {
        return steps.last().copied().filter(|_| end);
    }
    steps.get(index_of(index)).copied()
}

/// A step number as an index: truncated, and kept to the table.
fn index_of(v: f64) -> usize {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the table's indices; float-to-int `as` maps NaN to 0"
    )]
    let i = v.clamp(0.0, f64::from(STEPS.saturating_sub(1))) as usize;
    i
}

/// A radial shading's circles (§8.7.4.5.4): the circle at `s` has its centre and radius that
/// far from the first circle's to the second's.
struct Circles {
    x: f64,
    y: f64,
    r: f64,
    dx: f64,
    dy: f64,
    dr: f64,
    /// The quadratic's leading coefficient.
    a: f64,
    /// Shrinking, the second circle inside the first.
    decreasing: bool,
    extend: [bool; 2],
}

impl Circles {
    fn new(&[x, y, r, x1, y1, r1]: &[f64; 6], extend: [bool; 2]) -> Self {
        let (dx, dy, dr) = (x1 - x, y1 - y, r1 - r);
        let a = dx * dx + dy * dy - dr * dr;
        let decreasing = dr < 0.0 && dx.hypot(dy).trunc() < -dr;
        Self { x, y, r, dx, dy, dr, a, decreasing, extend }
    }

    /// The `s` of the circle that shows at `p`: the topmost of those through it, `None` when
    /// there is none (`PDFium`'s `DrawRadialShading`).
    fn at(&self, p: Point) -> Option<f64> {
        let (px, py) = (p.x - self.x, p.y - self.y);
        let b = -2.0 * (px * self.dx + py * self.dy + self.r * self.dr);
        let c = px * px + py * py - self.r * self.r;
        if b.abs() < ZERO {
            return Some((-c / self.a).sqrt());
        }
        if self.a.abs() < ZERO {
            return Some(-c / b);
        }
        let inside = b * b - 4.0 * self.a * c;
        if inside < 0.0 {
            return None;
        }
        let root = inside.sqrt();
        let (mut low, mut high) = ((-b - root) / (2.0 * self.a), (-b + root) / (2.0 * self.a));
        if self.a <= 0.0 {
            std::mem::swap(&mut low, &mut high);
        }
        let [start, end] = self.extend;
        let s = if self.decreasing {
            if low >= 0.0 || start { low } else { high }
        } else if high <= 1.0 || end {
            high
        } else {
            low
        };
        (self.r + s * self.dr >= 0.0).then_some(s)
    }
}

/// A mesh shading's data, if its dictionary is usable (`CPDF_MeshStream::Load`).
fn mesh(
    object: &Object,
    kind: i64,
    e: &mut Entries<'_, '_>,
    colours: Colours,
    budget: &mut Budget,
) -> Result<Option<MeshData>, Exhausted> {
    let mut bits = |key: &[u8], valid: &[u32]| {
        e.int(key).and_then(|n| u32::try_from(n).ok()).filter(|n| valid.contains(n))
    };
    let coordinate_bits = bits(b"BitsPerCoordinate", &[1, 2, 4, 8, 12, 16, 24, 32]);
    let component_bits = bits(b"BitsPerComponent", &[1, 2, 4, 8, 12, 16]);
    // A lattice has no flags (§8.7.4.5.6).
    let flag_bits = if kind == 5 { Some(0) } else { bits(b"BitsPerFlag", &[2, 4, 8]) };
    let listing = match kind {
        4 => Some(Listing::Free),
        5 => e
            .int(b"VerticesPerRow")
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n >= 2)
            .map(Listing::Lattice),
        6 => Some(Listing::Patches(12)),
        _ => Some(Listing::Patches(16)),
    };
    let inputs = if colours.functions.is_empty() { colours.space.components() } else { 1 };
    let decode =
        e.numbers(b"Decode").filter(|d| d.len() >= inputs.saturating_mul(2).saturating_add(4));
    let (Some(coordinate_bits), Some(component_bits), Some(flag_bits), Some(listing), Some(decode)) =
        (coordinate_bits, component_bits, flag_bits, listing, decode)
    else {
        return Ok(None);
    };
    let Some((&[x0, x1, y0, y1], rest)) = decode.split_first_chunk::<4>() else { return Ok(None) };
    let ranges: Vec<[f64; 2]> = rest.as_chunks::<2>().0.iter().take(inputs).copied().collect();
    if !matches!(object, Object::Stream(_)) {
        return Ok(None);
    }
    let data = e.lookup.stream_bytes(object);
    budget.spend_usize(data.len() / 64)?;
    let steps = match ranges.first() {
        Some(&[from, to]) if !colours.functions.is_empty() => {
            Some(colours.steps(from, to, budget)?)
        }
        _ => None,
    };
    Ok(Some(MeshData {
        listing,
        data,
        coordinate_bits,
        component_bits,
        flag_bits,
        decode: [x0, x1, y0, y1],
        ranges,
        space: colours.space,
        steps,
    }))
}

/// A mesh's stream, read a value at a time, most significant bit first.
struct Bits<'a> {
    data: &'a [u8],
    /// Bits read.
    at: usize,
}

impl Bits<'_> {
    /// The next `count` (at most 32) bits; `None` when fewer are left.
    fn take(&mut self, count: u32) -> Option<u32> {
        let end = self.at.checked_add(usize::try_from(count).ok()?)?;
        if end > self.data.len().checked_mul(8)? {
            return None;
        }
        // At most 32 bits, from any bit: five bytes.
        let mut value = 0u64;
        let first = self.at / 8;
        for i in 0..5usize {
            let byte = self.data.get(first.checked_add(i)?).copied().unwrap_or(0);
            value = value << 8 | u64::from(byte);
        }
        let used = u32::try_from(self.at % 8).ok()?;
        let shift = 40u32.checked_sub(used)?.checked_sub(count)?;
        let mask = 1u64.checked_shl(count)?.checked_sub(1)?;
        self.at = end;
        u32::try_from(value.checked_shr(shift)? & mask).ok()
    }

    /// Skips to the next whole byte.
    fn align(&mut self) {
        self.at = self.at.div_ceil(8).saturating_mul(8);
    }
}

/// `raw`, of `bits` bits, over the range `lo` to `hi`.
fn decoded(raw: u32, bits: u32, [lo, hi]: [f64; 2]) -> f64 {
    let most = 1u64
        .checked_shl(bits)
        .map_or(u32::MAX, |v| u32::try_from(v.saturating_sub(1)).unwrap_or(u32::MAX));
    lo + f64::from(raw) * (hi - lo) / f64::from(most.max(1))
}

impl MeshData {
    fn point(&self, bits: &mut Bits<'_>, to_device: &Transform) -> Option<Point> {
        let [x0, x1, y0, y1] = self.decode;
        let x = decoded(bits.take(self.coordinate_bits)?, self.coordinate_bits, [x0, x1]);
        let y = decoded(bits.take(self.coordinate_bits)?, self.coordinate_bits, [y0, y1]);
        Some(to_device.apply(Point::new(x, y)))
    }

    /// A corner's colour as what is blended: RGB in 0 to 255, or a place in the table of
    /// colours.
    fn value(&self, bits: &mut Bits<'_>) -> Option<[f32; 3]> {
        let mut comps = Vec::new();
        for &range in &self.ranges {
            comps.push(decoded(bits.take(self.component_bits)?, self.component_bits, range));
        }
        if self.steps.is_none() {
            return Some(self.space.to_rgb(&comps).0.map(f32::from));
        }
        let (&[lo, hi], &t) = (self.ranges.first()?, comps.first()?);
        let place = if lo < hi || hi < lo { (t - lo) / (hi - lo) } else { 0.0 };
        Some([single(place * f64::from(STEPS.saturating_sub(1))), 0.0, 0.0])
    }

    /// The colour of a blended value.
    fn colour(&self, value: [f32; 3]) -> Rgb {
        if let Some(steps) = &self.steps {
            let [place, ..] = value;
            return steps.get(index_of(f64::from(place))).copied().unwrap_or(Rgb::BLACK);
        }
        Rgb(value.map(|v| {
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a blend of bytes, rounded; float-to-int `as` saturates and maps NaN to 0"
            )]
            let b = v.round() as u8;
            b
        }))
    }

    /// Draws every triangle or patch into `tile`, up to where the data ends.
    fn draw(
        &self,
        tile: &mut Mesh,
        to_device: &Transform,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let mut bits = Bits { data: &self.data, at: 0 };
        match self.listing {
            Listing::Free => self.triangles(tile, &mut bits, to_device, budget),
            Listing::Lattice(row) => self.lattice(tile, row, &mut bits, to_device, budget),
            Listing::Patches(points) => self.patches(tile, points, &mut bits, to_device, budget),
        }
    }

    /// Reads one vertex (its flag before it, in a free-form mesh), padded to a whole byte.
    fn vertex(
        &self,
        bits: &mut Bits<'_>,
        to_device: &Transform,
        budget: &mut Budget,
    ) -> Result<Option<(u32, Vertex)>, Exhausted> {
        budget.spend(VERTEX_COST.saturating_add(self.space.convert_cost()))?;
        let mut read = || {
            let flag = bits.take(self.flag_bits)? & 3;
            let at = self.point(bits, to_device)?;
            let value = self.value(bits)?;
            bits.align();
            Some((flag, Vertex { at, value }))
        };
        Ok(read())
    }

    fn triangles(
        &self,
        tile: &mut Mesh,
        bits: &mut Bits<'_>,
        to_device: &Transform,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let mut last: Option<[Vertex; 3]> = None;
        while let Some((flag, new)) = self.vertex(bits, to_device, budget)? {
            let triangle = match (flag, last) {
                (1, Some([_, b, c])) => [b, c, new],
                (2 | 3, Some([a, _, c])) => [a, c, new],
                // A new triangle: two more vertices, their flags unused.
                _ => {
                    let Some((_, b)) = self.vertex(bits, to_device, budget)? else { break };
                    let Some((_, c)) = self.vertex(bits, to_device, budget)? else { break };
                    [new, b, c]
                }
            };
            tile.triangle(&triangle, budget, &|v| self.colour(v))?;
            last = Some(triangle);
        }
        Ok(())
    }

    fn lattice(
        &self,
        tile: &mut Mesh,
        row: usize,
        bits: &mut Bits<'_>,
        to_device: &Transform,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let mut above: Vec<Vertex> = Vec::new();
        loop {
            // A row no longer than the data (a vertex is a byte at least), reserved fallibly.
            let mut below = Vec::new();
            below.try_reserve_exact(row.min(self.data.len())).map_err(|_e| Exhausted)?;
            for _ in 0..row {
                let Some((_, v)) = self.vertex(bits, to_device, budget)? else { return Ok(()) };
                below.push(v);
            }
            for (a, b) in above.windows(2).zip(below.windows(2)) {
                let (&[a0, a1], &[b0, b1]) = (a, b) else { continue };
                tile.triangle(&[a1, b0, a0], budget, &|v| self.colour(v))?;
                tile.triangle(&[a1, b0, b1], budget, &|v| self.colour(v))?;
            }
            above = below;
        }
    }

    fn patches(
        &self,
        tile: &mut Mesh,
        count: usize,
        bits: &mut Bits<'_>,
        to_device: &Transform,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let mut points = [Point::new(0.0, 0.0); 16];
        let mut corners = [[0f32; 3]; 4];
        loop {
            budget
                .spend(VERTEX_COST.saturating_add(self.space.convert_cost()).saturating_mul(4))?;
            let Some(flag) = bits.take(self.flag_bits) else { return Ok(()) };
            // A later patch starts from an edge of the one before (§8.7.4.5.7, table 84): four
            // points along its boundary, and their two colours.
            let (known_points, known_corners) = match flag & 3 {
                0 => (0, 0),
                edge => {
                    let edge = usize::try_from(edge).unwrap_or(0);
                    let start = edge.saturating_mul(3);
                    let shared = [0, 1, 2, 3].map(|i| {
                        let at = start.saturating_add(i) % 12;
                        points.get(at).copied().unwrap_or(Point::new(0.0, 0.0))
                    });
                    let ends = [edge, edge.saturating_add(1) % 4]
                        .map(|i| corners.get(i).copied().unwrap_or_default());
                    for (slot, p) in points.iter_mut().zip(shared) {
                        *slot = p;
                    }
                    for (slot, c) in corners.iter_mut().zip(ends) {
                        *slot = c;
                    }
                    (4, 2)
                }
            };
            for slot in points.iter_mut().take(count).skip(known_points) {
                let Some(p) = self.point(bits, to_device) else { return Ok(()) };
                *slot = p;
            }
            for slot in corners.iter_mut().skip(known_corners) {
                let Some(c) = self.value(bits) else { return Ok(()) };
                *slot = c;
            }
            tile.patch(&net(&points, count), &corners, budget, &|v| self.colour(v))?;
        }
    }
}

/// A patch's control net from its points in stream order: around the boundary, then (in a
/// tensor-product patch) the four inside. A Coons patch's four are worked out from its
/// boundary (§8.7.4.5.8).
fn net(points: &[Point; 16], count: usize) -> [[Point; 4]; 4] {
    let [p00, p01, p02, p03, p13, p23, p33, p32, p31, p30, p20, p10, p11, p12, p22, p21] = *points;
    let [p11, p12, p22, p21] = if count == 16 {
        [p11, p12, p22, p21]
    } else {
        // Each inner point from the corner nearest it, that corner's two neighbours, the two
        // corners beside it, the two points across, and the far corner.
        let inner =
            |near: Point, beside: [Point; 2], sides: [Point; 2], across: [Point; 2], far: Point| {
                let blend = |pick: fn(Point) -> f64| {
                    let sum = |[a, b]: [Point; 2]| pick(a) + pick(b);
                    (-4.0 * pick(near) + 6.0 * sum(beside) - 2.0 * sum(sides) + 3.0 * sum(across)
                        - pick(far))
                        / 9.0
                };
                Point::new(blend(|p| p.x), blend(|p| p.y))
            };
        [
            inner(p00, [p01, p10], [p03, p30], [p31, p13], p33),
            inner(p03, [p02, p13], [p00, p33], [p32, p10], p30),
            inner(p33, [p32, p23], [p30, p03], [p02, p20], p00),
            inner(p30, [p31, p20], [p33, p00], [p01, p23], p03),
        ]
    };
    [[p00, p01, p02, p03], [p10, p11, p12, p13], [p20, p21, p22, p23], [p30, p31, p32, p33]]
}
