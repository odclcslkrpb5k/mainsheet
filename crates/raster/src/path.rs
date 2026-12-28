//! Paths in user space (ISO 32000-2 §8.5.2): subpaths of lines and cubic Béziers.

use crate::geom::{Point, Transform};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    MoveTo(Point),
    LineTo(Point),
    CurveTo(Point, Point, Point),
    Close,
}

/// A path under construction or complete. A segment before any `MoveTo` starts a subpath at
/// its own point, as other readers do; a path with a non-finite point is not drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    segments: Vec<Segment>,
    current: Option<Point>,
    start: Option<Point>,
    finite: bool,
}

impl Default for Path {
    fn default() -> Self {
        Self::new()
    }
}

impl Path {
    #[must_use]
    pub fn new() -> Self {
        Self { segments: Vec::new(), current: None, start: None, finite: true }
    }

    #[must_use]
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.segments.len()
    }

    /// Whether every point is finite: a path that is not is never drawn.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.finite
    }

    /// The current point, if there is one.
    #[must_use]
    pub fn current(&self) -> Option<Point> {
        self.current
    }

    fn note(&mut self, points: &[Point]) {
        if !points.iter().all(|p| p.is_finite()) {
            self.finite = false;
        }
    }

    pub fn move_to(&mut self, p: Point) {
        self.note(&[p]);
        // Consecutive moves: only the last one starts a subpath.
        if let Some(Segment::MoveTo(last)) = self.segments.last_mut() {
            *last = p;
        } else {
            self.segments.push(Segment::MoveTo(p));
        }
        self.current = Some(p);
        self.start = Some(p);
    }

    /// Starts a subpath if none is open: at `at` with no current point, or after a close at the
    /// closed subpath's start, which is where drawing continues (§8.5.2.1).
    fn ensure_started(&mut self, at: Point) {
        match (self.current, self.segments.last()) {
            (None, _) => self.move_to(at),
            (Some(p), Some(Segment::Close)) => self.move_to(p),
            (Some(_), _) => {}
        }
    }

    pub fn line_to(&mut self, p: Point) {
        self.ensure_started(p);
        self.note(&[p]);
        self.segments.push(Segment::LineTo(p));
        self.current = Some(p);
    }

    pub fn curve_to(&mut self, c1: Point, c2: Point, p: Point) {
        self.ensure_started(c1);
        self.note(&[c1, c2, p]);
        self.segments.push(Segment::CurveTo(c1, c2, p));
        self.current = Some(p);
    }

    /// Closes the current subpath; the current point returns to its start. With no subpath it
    /// does nothing.
    pub fn close(&mut self) {
        if self.current.is_some() && !matches!(self.segments.last(), Some(Segment::Close)) {
            self.segments.push(Segment::Close);
            self.current = self.start;
        }
    }

    /// A rectangle as its own closed subpath (the `re` operator, §8.5.2.1).
    pub fn rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        self.move_to(Point::new(x, y));
        self.line_to(Point::new(x + w, y));
        self.line_to(Point::new(x + w, y + h));
        self.line_to(Point::new(x, y + h));
        self.close();
    }

    /// This path with its outer outlines running clockwise as they show under `ctm`, whose y grows downwards: turned
    /// round as a whole if they run the other way. (Holes run against what they are in, and still do.)
    #[must_use]
    pub fn clockwise(self, ctm: &Transform) -> Self {
        // Twice the area, by the corners alone: curves add little, and their sign is their corners'.
        let mut area = 0.0;
        let (mut start, mut last) = (Point::default(), Point::default());
        for segment in &self.segments {
            match *segment {
                Segment::MoveTo(p) => {
                    area += last.cross(start);
                    (start, last) = (p, p);
                }
                Segment::LineTo(p) => {
                    area += last.cross(p);
                    last = p;
                }
                Segment::CurveTo(a, b, p) => {
                    area += last.cross(a) + a.cross(b) + b.cross(p);
                    last = p;
                }
                Segment::Close => {
                    area += last.cross(start);
                    last = start;
                }
            }
        }
        area += last.cross(start);
        let mirrors = ctm.a * ctm.d - ctm.b * ctm.c < 0.0;
        if (area < 0.0) == mirrors { self } else { self.reversed() }
    }

    /// The same outlines, each run the other way, every one closed.
    fn reversed(&self) -> Self {
        let mut out = Self::new();
        // The end of the segment before each, which is where it begins when turned round.
        let mut outline: Vec<(Point, Segment)> = Vec::new();
        let mut last = Point::default();
        let mut finish = |outline: &mut Vec<(Point, Segment)>, end: Point| {
            if outline.is_empty() {
                return;
            }
            out.move_to(end);
            for (from, segment) in outline.drain(..).rev() {
                match segment {
                    Segment::CurveTo(a, b, _) => out.curve_to(b, a, from),
                    Segment::LineTo(_) | Segment::MoveTo(_) | Segment::Close => out.line_to(from),
                }
            }
            out.close();
        };
        for segment in &self.segments {
            match *segment {
                Segment::MoveTo(p) => {
                    finish(&mut outline, last);
                    last = p;
                }
                Segment::LineTo(p) | Segment::CurveTo(_, _, p) => {
                    outline.push((last, *segment));
                    last = p;
                }
                Segment::Close => finish(&mut outline, last),
            }
        }
        finish(&mut outline, last);
        out
    }
}
