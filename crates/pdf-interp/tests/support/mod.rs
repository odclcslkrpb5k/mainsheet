//! A writer for one-page test documents, shared by the test files. Test code, so the test-only
//! lint allowances apply.
#![cfg(test)]

use std::fmt::Write as _;

use mainsheet_pdf_interp::{Options, Rendered, render_page};
use mainsheet_pdf_syntax::{Document, Limits};

/// A one-page document: `content` on a Letter page with `resources`, then `objects` numbered
/// from 5.
pub(crate) fn document(content: &[u8], resources: &str, objects: &[Vec<u8>]) -> Vec<u8> {
    let mut rest = vec![stream("", content)];
    rest.extend(objects.iter().cloned());
    document_from(&format!("/MediaBox [0 0 612 792] /Contents 4 0 R /Resources {resources}"), &rest)
}

/// A one-page document whose page dictionary holds `page` besides /Type and /Parent, then
/// `objects` numbered from 4.
pub(crate) fn document_from(page: &str, objects: &[Vec<u8>]) -> Vec<u8> {
    let mut bodies: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R {page} >>").into_bytes(),
    ];
    bodies.extend(objects.iter().cloned());
    whole(&bodies)
}

/// A document of these objects, numbered from 1; the first is the catalog.
pub(crate) fn whole(bodies: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in bodies.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1);
    for o in offsets {
        writeln!(table, "{o:010} 00000 n ").unwrap();
    }
    write!(
        table,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        bodies.len() + 1
    )
    .unwrap();
    out.extend_from_slice(table.as_bytes());
    out
}

pub(crate) fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut s = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    s.extend_from_slice(data);
    s.extend_from_slice(b"\nendstream");
    s
}

pub(crate) fn render(bytes: &[u8], options: &Options) -> Rendered {
    let doc = Document::open(bytes, Limits::default()).unwrap();
    let pages = doc.pages().unwrap();
    render_page(&doc, &pages[0], options).unwrap()
}

/// The control-point distance, as a fraction of the radius, that makes four cubic Béziers
/// approximate a circle: 4/3 · (√2 − 1) ≈ 0.5523. It puts each quarter-arc's midpoint exactly on
/// the circle; elsewhere the curve strays outward by at most 0.027% of the radius.
const KAPPA: f64 = 0.552_284_749_8;

pub(crate) fn circle(cx: f64, cy: f64, r: f64) -> String {
    let k = KAPPA * r;
    format!(
        "{} {cy} m {} {} {} {} {cx} {} c {} {} {} {} {} {cy} c {} {} {} {} {cx} {} c {} {} {} {} {} {cy} c h ",
        cx + r,
        cx + r,
        cy + k,
        cx + k,
        cy + r,
        cy + r,
        cx - k,
        cy + r,
        cx - r,
        cy + k,
        cx - r,
        cx - r,
        cy - k,
        cx - k,
        cy - r,
        cy - r,
        cx + k,
        cy - r,
        cx + r,
        cy - k,
        cx + r,
    )
}
