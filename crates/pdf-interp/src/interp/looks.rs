//! Looks for annotations that bring none (ISO 32000-2 §12.5.6): what an editor would have drawn, written as
//! content and shown as any appearance is. The shapes are `PDFium`'s. Nothing here sets text, so notes and
//! the values of form fields are left to be named as not drawn.

use std::fmt::Write as _;

use mainsheet_pdf_syntax::{Dict, Document, Name, Object};

use super::annots::{Bounds, rectangle};
use super::number_array;

/// The width of the lines under and through text, and half the length of a wave, in points.
const MARKUP_LINE: f64 = 1.0;
const WAVE: f64 = 2.0;

/// Waves drawn for one annotation, at most: a line across the largest page has some thousand.
const MAX_WAVES: u32 = 10_000;

/// Numbers in a dash pattern, at most, as `PDFium` has it.
const MAX_DASHES: usize = 10;

/// How far a curve's control points stand off, in parts of its radius, to draw a quarter of a circle.
const QUARTER: f64 = 0.5523;

/// A look: content, the part of the page it is in, and the resources it names.
pub(super) struct Look {
    pub(super) content: String,
    pub(super) bounds: Bounds,
    pub(super) resources: Object,
}

/// What an annotation says of its line and colours.
struct Style {
    content: String,
    width: f64,
    strokes: bool,
    fills: bool,
}

/// The look of the annotation `dict`; `None` if it is of a kind that gets none, or says too little.
pub(super) fn look(doc: &Document<'_>, dict: &Dict) -> Option<Look> {
    let kind = dict.name(b"Subtype")?;
    let own = rectangle(doc, dict);
    let (content, bounds) = match kind {
        b"Square" | b"Circle" => {
            let Style { mut content, width, strokes, fills } = style(doc, dict, "0 G");
            let bounds = own?;
            // The line lies within the rectangle.
            let inset = if strokes { width / 2.0 } else { 0.0 };
            let [x0, y0, x1, y1] = bounds;
            let area = [x0 + inset, y0 + inset, x1 - inset, y1 - inset];
            if kind == b"Square" {
                square(&mut content, area);
            } else {
                circle(&mut content, area);
            }
            content.push_str(match (strokes, fills) {
                (true, true) => "b",
                (true, false) => "s",
                (false, true) => "f",
                (false, false) => "n",
            });
            (content, bounds)
        }
        b"Ink" => {
            let Style { mut content, width, strokes, .. } = style(doc, dict, "0 G");
            let lists = doc.resolve(dict.get(b"InkList")?).ok()?;
            for list in lists.as_array()?.iter().filter(|_| strokes) {
                let points = doc.resolve(list).ok().and_then(|l| number_array(&l));
                ink(&mut content, points.unwrap_or_default().as_chunks::<2>().0);
            }
            let [x0, y0, x1, y1] = own?;
            let out = width / 2.0;
            (content, [x0 - out, y0 - out, x1 + out, y1 + out])
        }
        b"Highlight" | b"Underline" | b"StrikeOut" | b"Squiggly" => markup(doc, dict, kind)?,
        _ => return None,
    };
    let blend: &[u8] = if kind == b"Highlight" { b"Multiply" } else { b"Normal" };
    let opacity = dict.get(b"CA").and_then(|a| doc.resolve(a).ok()).and_then(|a| a.as_number());
    let opacity = Object::Real(opacity.unwrap_or(1.0));
    let entry = |key: &[u8], value: Object| (Name(key.to_vec()), value);
    let holder = |key: &[u8], value: Dict| Dict(vec![entry(key, Object::Dict(value))]);
    let state = Dict(vec![
        entry(b"CA", opacity.clone()),
        entry(b"ca", opacity),
        entry(b"BM", Object::Name(Name(blend.to_vec()))),
    ]);
    let resources = Object::Dict(holder(b"ExtGState", holder(b"GS", state)));
    let finite = bounds.iter().all(|v| v.is_finite());
    finite.then(|| Look { content: format!("/GS gs {content}"), bounds, resources })
}

/// Writes `parts`, which cannot fail for a string.
fn put(content: &mut String, parts: std::fmt::Arguments<'_>) {
    let _ignored = content.write_fmt(parts);
}

/// The operator that sets the colour `components`, for lines or for areas; `None` for no colour.
fn colour(components: &[f64], lines: bool) -> Option<String> {
    let operator = match (components.len(), lines) {
        (1, true) => "G",
        (1, false) => "g",
        (3, true) => "RG",
        (3, false) => "rg",
        (4, true) => "K",
        (4, false) => "k",
        _ => return None,
    };
    let mut content = String::new();
    for component in components {
        put(&mut content, format_args!("{component} "));
    }
    content.push_str(operator);
    Some(content)
}

/// The colour at `key` of `dict`: `usual` where there is none, and nothing where it is empty.
fn colour_at(
    doc: &Document<'_>,
    dict: &Dict,
    key: &[u8],
    lines: bool,
    usual: &str,
) -> Option<String> {
    match dict.get(key).and_then(|c| doc.resolve(c).ok()).as_ref().and_then(number_array) {
        Some(components) => colour(&components, lines),
        None => (!usual.is_empty()).then(|| usual.to_owned()),
    }
}

fn style(doc: &Document<'_>, dict: &Dict, usual: &str) -> Style {
    let get = |dict: &Dict, key: &[u8]| dict.get(key).and_then(|v| doc.resolve(v).ok());
    let style = get(dict, b"BS");
    let style = style.as_ref().and_then(Object::as_dict);
    let border = get(dict, b"Border");
    let border = border.as_ref().and_then(Object::as_array).unwrap_or_default();
    let width = style.and_then(|s| get(s, b"W")).and_then(|w| w.as_number());
    let width = width.or_else(|| doc.resolve(border.get(2)?).ok()?.as_number()).unwrap_or(1.0);
    let dashes = match style {
        Some(s) if s.name(b"S") == Some(b"D") => get(s, b"D"),
        _ => border.get(3).and_then(|d| doc.resolve(d).ok()),
    };
    let line = colour_at(doc, dict, b"C", true, usual);
    let area = colour_at(doc, dict, b"IC", false, "");
    let mut content = String::new();
    for colour in [&line, &area].into_iter().flatten() {
        put(&mut content, format_args!("{colour} "));
    }
    put(&mut content, format_args!("{width} w "));
    let dashes = dashes.as_ref().and_then(number_array).unwrap_or_default();
    if !dashes.is_empty() {
        content.push('[');
        for dash in dashes.iter().take(MAX_DASHES) {
            put(&mut content, format_args!("{dash} "));
        }
        content.push_str("] 0 d ");
    }
    Style { content, width, strokes: width > 0.0 && line.is_some(), fills: area.is_some() }
}

fn square(content: &mut String, [x0, y0, x1, y1]: Bounds) {
    put(content, format_args!("{x0} {y0} {} {} re ", x1 - x0, y1 - y0));
}

fn circle(content: &mut String, [x0, y0, x1, y1]: Bounds) {
    let (x, y) = (f64::midpoint(x0, x1), f64::midpoint(y0, y1));
    let (dx, dy) = (QUARTER * (x1 - x0) / 2.0, QUARTER * (y1 - y0) / 2.0);
    put(content, format_args!("{x} {y1} m "));
    for [ax, ay, bx, by, cx, cy] in [
        [x + dx, y1, x1, y + dy, x1, y],
        [x1, y - dy, x + dx, y0, x, y0],
        [x - dx, y0, x0, y - dy, x0, y],
        [x0, y + dy, x - dx, y1, x, y1],
    ] {
        put(content, format_args!("{ax} {ay} {bx} {by} {cx} {cy} c "));
    }
}

fn ink(content: &mut String, points: &[[f64; 2]]) {
    let Some([x, y]) = points.first() else { return };
    put(content, format_args!("{x} {y} m "));
    for [x, y] in points {
        put(content, format_args!("{x} {y} l "));
    }
    content.push_str("S ");
}

/// Marks on text: over, under or through each of the pieces that `/QuadPoints` names, as rectangles.
fn markup(doc: &Document<'_>, dict: &Dict, kind: &[u8]) -> Option<(String, Bounds)> {
    let pieces = number_array(&doc.resolve(dict.get(b"QuadPoints")?).ok()?)?;
    let over = kind == b"Highlight";
    let usual = if over { "1 1 0 rg" } else { "0 G" };
    let mut content = colour_at(doc, dict, b"C", !over, usual)?;
    put(&mut content, format_args!(" {MARKUP_LINE} w "));
    let mut all: Option<Bounds> = None;
    let mut left = MAX_WAVES;
    for [_, _, ax, ay, bx, by, _, _] in pieces.as_chunks::<8>().0 {
        // Its top right and its bottom left, in the order all programs write them.
        let [x0, y0, x1, y1] = [ax.min(*bx), ay.min(*by), ax.max(*bx), ay.max(*by)];
        all =
            Some(all.map_or([x0, y0, x1, y1], |[a, b, c, d]| {
                [a.min(x0), b.min(y0), c.max(x1), d.max(y1)]
            }));
        match kind {
            b"Highlight" => {
                square(&mut content, [x0, y0, x1, y1]);
                content.push_str("f ");
            }
            b"Squiggly" => waves(&mut content, x0, x1, y0, &mut left),
            _ => {
                let through = kind == b"StrikeOut";
                let y = if through { f64::midpoint(y0, y1) } else { y0 + MARKUP_LINE };
                put(&mut content, format_args!("{x0} {y} m {x1} {y} l S "));
            }
        }
    }
    all.map(|bounds| (content, bounds))
}

/// A line from `x0` to `x1` that goes down to `y` and up again, straight on once no waves are `left`.
fn waves(content: &mut String, x0: f64, x1: f64, y: f64, left: &mut u32) {
    let top = y + WAVE;
    put(content, format_args!("{x0} {top} m "));
    let (mut x, mut up) = (x0, false);
    while x + WAVE < x1 && *left > 0 {
        *left = left.saturating_sub(1);
        x += WAVE;
        put(content, format_args!("{x} {} l ", if up { top } else { y }));
        up = !up;
    }
    let rest = (x1 - x).min(WAVE);
    put(content, format_args!("{x1} {} l S ", if up { y + rest } else { top - rest }));
}
