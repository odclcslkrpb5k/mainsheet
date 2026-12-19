//! Test tool (not shipped): opens each PDF named on the command line with mainsheet-pdf-syntax
//! and prints one tab-separated line per file:
//!
//!   name, `ok` or the error, `repaired` or `table`, page count, page sizes (`WxH` at 72 dpi,
//!   after the crop box and rotation, rounded), and how many streams failed to decode.
//!
//! tools/corpus-check compares the page counts and sizes with the oracles' renders. It reads files
//! directly: the sandboxed path is the render helper's, from M3.

use std::io::Write;
use std::process::ExitCode;

use mainsheet_pdf_syntax::{Document, Limits, Object, whole_real};

/// The one sanctioned stdout path of this binary.
#[expect(clippy::disallowed_methods, reason = "this tool's one output function")]
fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ignored = writeln!(out, "{line}");
}

fn probe(name: &str, bytes: &[u8]) -> String {
    let doc = match Document::open(bytes, Limits::default()) {
        Ok(doc) => doc,
        Err(e) => return format!("{name}\terror: {e}\t-\t0\t\t0"),
    };
    let pages = match doc.pages() {
        Ok(pages) => pages,
        Err(e) => return format!("{name}\terror: {e}\t{}\t0\t\t0", table(&doc)),
    };
    let sizes: Vec<String> = pages
        .iter()
        .map(|page| {
            let unit = page.user_unit;
            let (w, h) = (page.crop_box.width() * unit, page.crop_box.height() * unit);
            let (w, h) = if page.rotate % 180 == 0 { (w, h) } else { (h, w) };
            format!("{}x{}", rounded(w), rounded(h))
        })
        .collect();
    let mut failed = std::collections::BTreeMap::<String, usize>::new();
    for r in doc.object_refs() {
        if let Ok(Object::Stream(s)) = doc.get(r)
            && let Some(problem) = doc.stream_data(&s).problem
        {
            let filter = match s.dict.get(b"Filter") {
                Some(Object::Name(n)) => String::from_utf8_lossy(n.as_bytes()).into_owned(),
                Some(Object::Array(a)) => a
                    .iter()
                    .filter_map(Object::as_name)
                    .map(|n| String::from_utf8_lossy(n).into_owned())
                    .collect::<Vec<_>>()
                    .join("+"),
                _ => "none".to_owned(),
            };
            let count = failed.entry(format!("{filter}: {problem}")).or_insert(0);
            *count = count.saturating_add(1);
        }
    }
    let failed: Vec<String> = failed.iter().map(|(why, n)| format!("{n} {why}")).collect();
    let failed = if failed.is_empty() { "0".to_owned() } else { failed.join("; ") };
    format!("{name}\tok\t{}\t{}\t{}\t{failed}", table(&doc), pages.len(), sizes.join(" "))
}

fn table(doc: &Document<'_>) -> &'static str {
    if doc.was_repaired() { "repaired" } else { "table" }
}

fn rounded(x: f64) -> i64 {
    whole_real(x.round()).unwrap_or(0)
}

fn main() -> ExitCode {
    let mut status = ExitCode::SUCCESS;
    for path in std::env::args().skip(1) {
        #[expect(
            clippy::disallowed_methods,
            reason = "a test tool reading corpus files it was given"
        )]
        let bytes = std::fs::read(&path);
        let name = path.rsplit('/').next().unwrap_or(&path);
        match bytes {
            Ok(bytes) => say(&probe(name, &bytes)),
            Err(e) => {
                say(&format!("{name}\terror: cannot read: {e}\t-\t0\t\t0"));
                status = ExitCode::FAILURE;
            }
        }
    }
    status
}

#[cfg(test)]
mod tests {
    use super::probe;

    #[test]
    fn a_fixture_reports_its_pages_and_size() {
        let bytes = include_bytes!("../../../corpus/fixtures/two-page-sizes.pdf");
        assert_eq!(probe("f.pdf", bytes), "f.pdf\tok\ttable\t2\t612x792 300x200\t0");
    }

    #[test]
    fn garbage_is_an_error_line() {
        assert_eq!(probe("g.pdf", b"not a pdf"), "g.pdf\terror: no document catalog\t-\t0\t\t0");
    }
}
