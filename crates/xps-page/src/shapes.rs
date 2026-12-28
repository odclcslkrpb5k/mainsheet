//! Geometry (ECMA-388 §11): the figures of a path or a clip, to fill and to stroke.

use crate::{Error, READ_WORK};
use mainsheet_raster::{Budget, FillRule, Path, Point, Stretch, Transform};
use mainsheet_xps_syntax::values::{self, Step};
use mainsheet_xps_syntax::{Attribute, Element, NodeId, Tree, Value};

/// A part of figures to stroke, and whether it begins and ends where they do.
#[derive(Debug)]
pub(crate) struct Part {
    pub(crate) path: Path,
    pub(crate) starts: bool,
    pub(crate) ends: bool,
}

/// What a geometry comes to.
#[derive(Debug)]
pub(crate) struct Shape {
    pub(crate) fill: Path,
    pub(crate) rule: FillRule,
    pub(crate) strokes: Vec<Part>,
}

/// Units of work for each segment of a path: copied, for the filling and for the strokes, and moved.
const SEGMENT_WORK: usize = 40;

/// The most pieces of a cubic curve that an arc becomes: one for each quarter of a turn.
const QUARTERS: f64 = 4.0;

fn point((x, y): values::Point) -> Point {
    Point::new(x, y)
}

fn rule(rule: values::FillRule) -> FillRule {
    match rule {
        values::FillRule::EvenOdd => FillRule::EvenOdd,
        values::FillRule::NonZero => FillRule::NonZero,
    }
}

/// Adds a step to a path.
fn add(path: &mut Path, step: Step) {
    match step {
        Step::Move(to) => path.move_to(point(to)),
        Step::Line(to) => path.line_to(point(to)),
        Step::Quadratic(control, to) => {
            // The same curve as a cubic: its control points lie two thirds of the way to the one.
            let (from, control, to) =
                (path.current().unwrap_or_default(), point(control), point(to));
            let part = |end: Point| end + (control - end) * (2.0 / 3.0);
            path.curve_to(part(from), part(to), to);
        }
        Step::Cubic(first, second, to) => path.curve_to(point(first), point(second), point(to)),
        Step::Arc { radii, turned, is_large, is_clockwise, to } => {
            arc(path, point(radii), turned, is_large != is_clockwise, is_clockwise, point(to));
        }
        Step::Close => path.close(),
    }
}

/// A part of an ellipse from where the path is to `to` (as SVG 1.1, F.6, has it: the two agree). Of the two ellipses
/// through both, `far` says on which side its centre lies.
fn arc(path: &mut Path, radii: Point, turned: f64, far: bool, is_clockwise: bool, to: Point) {
    let from = path.current().unwrap_or_default();
    let (mut rx, mut ry) = (radii.x.abs(), radii.y.abs());
    if from == to {
        return;
    }
    if rx <= 0.0 || ry <= 0.0 {
        return path.line_to(to);
    }
    let (sin, cos) = turned.to_radians().sin_cos();
    // Half the way between the two, in the ellipse's own axes.
    let half = (from - to) * 0.5;
    let own = Point::new(cos * half.x + sin * half.y, cos * half.y - sin * half.x);
    // An ellipse that is too small for both is made just large enough.
    let need = (own.x / rx).powi(2) + (own.y / ry).powi(2);
    if need > 1.0 {
        rx *= need.sqrt();
        ry *= need.sqrt();
    }
    let below = (rx * own.y).powi(2) + (ry * own.x).powi(2);
    let above = ((rx * ry).powi(2) - below).max(0.0);
    let off = if below > 0.0 { (above / below).sqrt() } else { 0.0 } * if far { 1.0 } else { -1.0 };
    let centre = Point::new(off * rx * own.y / ry, -off * ry * own.x / rx);
    let middle = (from + to) * 0.5;
    let place = Transform::new(cos, sin, -sin, cos, middle.x, middle.y);
    let angle = |p: Point| ((p.y - centre.y) / ry).atan2((p.x - centre.x) / rx);
    let (begin, end) = (angle(own), angle(own * -1.0));
    let mut sweep = (end - begin).rem_euclid(std::f64::consts::TAU);
    if !is_clockwise {
        sweep -= std::f64::consts::TAU;
    }
    // Each piece at most a quarter of a turn: what a cubic misses there is less than a thousandth of the radius.
    let mut pieces = 1.0;
    while pieces < QUARTERS && sweep.abs() > pieces * std::f64::consts::FRAC_PI_2 + 1e-9 {
        pieces += 1.0;
    }
    let step = sweep / pieces;
    let reach = 4.0 / 3.0 * (step / 4.0).tan();
    let on = |angle: f64, along: f64| {
        let (sin, cos) = angle.sin_cos();
        place.apply(Point::new(
            centre.x + rx * (cos - along * sin),
            centre.y + ry * (sin + along * cos),
        ))
    };
    let mut at = begin;
    let mut left = pieces;
    while left > 0.0 {
        let next = at + step;
        left -= 1.0;
        // The last one ends where it has to, whatever was rounded.
        let end = if left > 0.0 { on(next, 0.0) } else { to };
        path.curve_to(on(at, reach), on(next, -reach), end);
        at = next;
    }
}

impl Shape {
    /// What is stroked, as the painter takes it.
    pub(crate) fn stretches(&self) -> Vec<Stretch<'_>> {
        let parts = self.strokes.iter();
        parts
            .map(|part| Stretch { path: &part.path, starts: part.starts, ends: part.ends })
            .collect()
    }

    fn new() -> Self {
        // (The rule that counts unless another is said: ECMA-388 §11.2.1.)
        Self { fill: Path::new(), rule: FillRule::EvenOdd, strokes: Vec::new() }
    }

    /// Figures in their short form, which are filled and stroked throughout.
    fn figures(&mut self, text: &str, budget: &mut Budget) -> Result<(), Error> {
        budget.spend_usize(text.len().saturating_mul(READ_WORK))?;
        let mut path = Path::new();
        // The value was checked when it was read.
        if let Some(Some(said)) = values::figures(text, |step| add(&mut path, step)) {
            self.rule = rule(said);
        }
        budget.spend_usize(path.len().saturating_mul(SEGMENT_WORK))?;
        self.strokes.push(Part { path: path.clone(), starts: true, ends: true });
        self.fill = path;
        Ok(())
    }

    /// The shape that a value of `Data` or `Clip` gives. All of it is paid for each time, for a resource may be used by
    /// everything on a page.
    ///
    /// # Errors
    /// [`Error::Exhausted`] when the budget runs out.
    pub(crate) fn of(tree: &Tree, value: Value<'_>, budget: &mut Budget) -> Result<Self, Error> {
        let mut shape = Self::new();
        match value {
            Value::Text(text) => shape.figures(text, budget)?,
            Value::Node(geometry) => {
                if let Some(text) = tree.attribute(geometry, Attribute::Figures) {
                    shape.figures(text, budget)?;
                }
                for (figure, element) in tree.children(geometry) {
                    budget.spend_usize(tree.weight(figure).saturating_mul(READ_WORK))?;
                    if element == Element::PathFigure {
                        shape.figure(tree, figure, budget)?;
                    }
                }
                if let Some(said) = tree.attribute(geometry, Attribute::FillRule) {
                    let is_even = said.trim() == "EvenOdd";
                    shape.rule = if is_even { FillRule::EvenOdd } else { FillRule::NonZero };
                }
                if let Some(matrix) = transform(tree, geometry, Attribute::Transform, budget)? {
                    shape.fill = moved(&shape.fill, &matrix);
                    for part in &mut shape.strokes {
                        part.path = moved(&part.path, &matrix);
                    }
                }
            }
        }
        Ok(shape)
    }

    /// A figure that is written out, of which parts may not be stroked.
    fn figure(&mut self, tree: &Tree, figure: NodeId, budget: &mut Budget) -> Result<(), Error> {
        let says = |node: NodeId, attribute: Attribute, usual: bool| {
            tree.attribute(node, attribute).map_or(usual, |text| text.trim() == "true")
        };
        let start = tree
            .attribute(figure, Attribute::StartPoint)
            .and_then(values::point)
            .unwrap_or_default();
        let is_closed = says(figure, Attribute::IsClosed, false);
        let mut whole = Path::new();
        whole.move_to(point(start));
        // The stretches of it that are stroked, one after another; the last one is open while `is_on`.
        let mut parts: Vec<Path> = Vec::new();
        let mut is_on = false;
        let mut starts = true;
        let mut is_first = true;
        for (segment, element) in tree.children(figure) {
            budget.spend_usize(tree.weight(segment).saturating_mul(READ_WORK))?;
            let is_stroked = says(segment, Attribute::IsStroked, true);
            if is_first {
                starts = is_stroked;
                is_first = false;
            }
            if is_stroked && !is_on {
                let mut part = Path::new();
                part.move_to(whole.current().unwrap_or_default());
                parts.push(part);
            }
            is_on = is_stroked;
            let part = if is_stroked { parts.last_mut() } else { None };
            steps(tree, segment, element, &mut whole, part);
        }
        if is_closed {
            whole.close();
        }
        budget.spend_usize(whole.len().saturating_mul(SEGMENT_WORK))?;
        if says(figure, Attribute::IsFilled, true) {
            append(&mut self.fill, &whole);
        }
        // (`is_first` still: it has no segments, and is a point.)
        self.strokes_of(&whole, parts, (starts, is_on), (is_closed, is_first));
        Ok(())
    }

    /// The parts to stroke of a figure: `starts` and `is_on` say whether its first and last segment are.
    fn strokes_of(
        &mut self,
        whole: &Path,
        mut parts: Vec<Path>,
        (starts, is_on): (bool, bool),
        (is_closed, is_point): (bool, bool),
    ) {
        let count = parts.len();
        let is_whole = count == 1 && starts && is_on;
        if is_whole || is_point {
            // (A point: a closed figure marks it, and an open one with its caps.)
            let mut path = whole.clone();
            if is_point && !is_closed {
                path.line_to(path.current().unwrap_or_default());
            }
            self.strokes.push(Part { path, starts: true, ends: true });
            return;
        }
        if is_closed && let Some(first) = whole.segments().first().copied() {
            // The side that closes it is stroked, and joins what stands at its two ends.
            let mainsheet_raster::Segment::MoveTo(start) = first else { return };
            if !is_on {
                let mut part = Path::new();
                // Where the figure was before it was closed.
                part.move_to(last_point(whole).unwrap_or(start));
                parts.push(part);
            }
            if let Some(last) = parts.last_mut() {
                last.line_to(start);
            }
            if starts && parts.len() > 1 {
                let first = parts.remove(0);
                if let Some(last) = parts.last_mut() {
                    continue_with(last, &first);
                }
            }
            self.strokes.extend(parts.into_iter().map(|path| Part {
                path,
                starts: false,
                ends: false,
            }));
            return;
        }
        let last = parts.len().saturating_sub(1);
        self.strokes.extend(parts.into_iter().enumerate().map(|(i, path)| Part {
            path,
            starts: i == 0 && starts,
            ends: i == last && is_on,
        }));
    }
}

/// Where a figure that was closed was before that.
fn last_point(path: &Path) -> Option<Point> {
    path.segments().iter().rev().find_map(|segment| match *segment {
        mainsheet_raster::Segment::MoveTo(p)
        | mainsheet_raster::Segment::LineTo(p)
        | mainsheet_raster::Segment::CurveTo(_, _, p) => Some(p),
        mainsheet_raster::Segment::Close => None,
    })
}

/// Adds the segments of `more` to `path`, which ends where they begin.
fn continue_with(path: &mut Path, more: &Path) {
    for segment in more.segments().iter().skip(1) {
        push(path, *segment);
    }
}

fn append(path: &mut Path, more: &Path) {
    for segment in more.segments() {
        push(path, *segment);
    }
}

fn push(path: &mut Path, segment: mainsheet_raster::Segment) {
    match segment {
        mainsheet_raster::Segment::MoveTo(p) => path.move_to(p),
        mainsheet_raster::Segment::LineTo(p) => path.line_to(p),
        mainsheet_raster::Segment::CurveTo(a, b, p) => path.curve_to(a, b, p),
        mainsheet_raster::Segment::Close => path.close(),
    }
}

pub(crate) fn moved(path: &Path, by: &Transform) -> Path {
    let mut out = Path::new();
    for segment in path.segments() {
        push(
            &mut out,
            match *segment {
                mainsheet_raster::Segment::MoveTo(p) => {
                    mainsheet_raster::Segment::MoveTo(by.apply(p))
                }
                mainsheet_raster::Segment::LineTo(p) => {
                    mainsheet_raster::Segment::LineTo(by.apply(p))
                }
                mainsheet_raster::Segment::CurveTo(a, b, p) => {
                    mainsheet_raster::Segment::CurveTo(by.apply(a), by.apply(b), by.apply(p))
                }
                mainsheet_raster::Segment::Close => mainsheet_raster::Segment::Close,
            },
        );
    }
    out
}

/// Adds a segment of a figure to the whole of it, and to the part of it that is stroked.
fn steps(
    tree: &Tree,
    segment: NodeId,
    element: Element,
    whole: &mut Path,
    mut part: Option<&mut Path>,
) {
    let mut step = |step: Step| {
        if let Some(part) = part.as_deref_mut() {
            add(part, step);
        }
        add(whole, step);
    };
    let points = tree.attribute(segment, Attribute::Points).unwrap_or_default();
    let mut waiting: [Option<values::Point>; 2] = [None, None];
    if element == Element::PolyLineSegment {
        values::points(points, |to| step(Step::Line(to)));
    } else if element == Element::PolyBezierSegment {
        values::points(points, |p| match waiting {
            [Some(a), Some(b)] => {
                step(Step::Cubic(a, b, p));
                waiting = [None, None];
            }
            [Some(a), None] => waiting = [Some(a), Some(p)],
            [None, _] => waiting = [Some(p), None],
        });
    } else if element == Element::PolyQuadraticBezierSegment {
        values::points(points, |p| match waiting[0].take() {
            Some(control) => step(Step::Quadratic(control, p)),
            None => waiting = [Some(p), None],
        });
    } else if element == Element::ArcSegment {
        let get = |attribute| tree.attribute(segment, attribute).unwrap_or_default();
        let radii = values::point(get(Attribute::Size)).unwrap_or_default();
        step(Step::Arc {
            radii,
            turned: values::number(get(Attribute::RotationAngle)).unwrap_or(0.0),
            is_large: get(Attribute::IsLargeArc).trim() == "true",
            is_clockwise: get(Attribute::SweepDirection).trim() == "Clockwise",
            to: values::point(get(Attribute::Point)).unwrap_or_default(),
        });
    }
}

/// The matrix that an attribute, or an element in its place, gives; `None` if nothing is said.
///
/// # Errors
/// [`Error::Exhausted`] when the budget runs out.
pub(crate) fn transform(
    tree: &Tree,
    node: NodeId,
    attribute: Attribute,
    budget: &mut Budget,
) -> Result<Option<Transform>, Error> {
    let text = match tree.value(node, attribute) {
        None => return Ok(None),
        Some(Value::Text(text)) => text,
        Some(Value::Node(matrix)) => tree.attribute(matrix, Attribute::Matrix).unwrap_or_default(),
    };
    budget.spend_usize(text.len().saturating_mul(READ_WORK))?;
    Ok(values::matrix(text).map(|[a, b, c, d, e, f]| Transform::new(a, b, c, d, e, f)))
}
