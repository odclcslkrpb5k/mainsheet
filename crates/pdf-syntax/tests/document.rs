//! Opening documents: every cross-reference form, repair, object streams, the page tree, the
//! lexer's corner cases, and arbitrary or damaged input.

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use std::fmt::Write as _;

use mainsheet_pdf_syntax::{Document, Error, Limits, Name, Object, Rect, Ref};
use proptest::prelude::*;
use support::{Pdf, simple, write};

/// Helpers, in a test module so the test-only lint allowances apply.
#[cfg(test)]
mod helpers {
    use mainsheet_pdf_syntax::{Document, Limits, Object, Ref};

    pub(crate) fn open(bytes: &[u8]) -> Document<'_> {
        Document::open(bytes, Limits::default()).unwrap()
    }

    pub(crate) fn obj(doc: &Document<'_>, num: u32) -> Object {
        doc.get(Ref { num, generation: 0 }).unwrap()
    }
}

use helpers::{obj, open};

#[test]
fn a_classic_table_opens_without_repair() {
    let bytes = simple("");
    let doc = open(&bytes);
    assert!(!doc.was_repaired());
    assert_eq!(doc.pages().unwrap().len(), 1);
    assert_eq!(doc.catalog().unwrap().name(b"Type"), Some(&b"Catalog"[..]));
    assert!(!doc.is_encrypted());
}

#[test]
fn page_attributes_are_inherited_and_normalized() {
    let bytes = simple("/CropBox [10 700 600 -5] /Rotate -90");
    let page = &open(&bytes).pages().unwrap()[0];
    assert_eq!(page.media_box, Rect { x0: 0.0, y0: 0.0, x1: 612.0, y1: 792.0 });
    // Normalized (y0 <= y1), then clipped to the media box.
    assert_eq!(page.crop_box, Rect { x0: 10.0, y0: 0.0, x1: 600.0, y1: 700.0 });
    assert_eq!(page.rotate, 270);
}

#[test]
fn box_elements_may_be_references_and_user_unit_scales() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
        .object(3, "<</Type /Page /Parent 2 0 R /MediaBox [4 0 R 4 0 R 5 0 R 6 0 R] /UserUnit 3>>")
        .object(4, "0")
        .object(5, "250")
        .object(6, "50.5");
    pdf.classic_xref("<</Size 7 /Root 1 0 R>>", 0);
    let page = &open(&pdf.bytes).pages().unwrap()[0];
    assert_eq!(page.media_box, Rect { x0: 0.0, y0: 0.0, x1: 250.0, y1: 50.5 });
    assert_eq!(page.user_unit, 3.0);
}

#[test]
fn a_page_with_no_box_anywhere_is_letter() {
    // Nor does a box without an inside say anything.
    for boxes in ["", "/MediaBox [0 0 0 0]", "/MediaBox [0 0 0 9] /CropBox [5 5 5 5]"] {
        let mut pdf = Pdf::new();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
            .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
            .object(3, &format!("<</Type /Page /Parent 2 0 R {boxes}>>"));
        pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
        let document = open(&pdf.bytes);
        let page = &document.pages().unwrap()[0];
        assert_eq!((page.media_box, page.crop_box), (Rect::LETTER, Rect::LETTER), "{boxes}");
    }
}

#[test]
fn a_page_tree_cycle_ends_and_keeps_the_pages_found() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R 4 0 R 2 0 R] /Count 2>>")
        .object(3, "<</Type /Page /Parent 2 0 R>>")
        .object(4, "<</Type /Pages /Kids [2 0 R 5 0 R]>>")
        .object(5, "<</Type /Page>>");
    pdf.classic_xref("<</Size 6 /Root 1 0 R>>", 0);
    let pages = open(&pdf.bytes).pages().unwrap();
    assert_eq!(pages.iter().map(|p| p.reference.unwrap().num).collect::<Vec<_>>(), [3, 5]);
}

#[test]
fn resources_are_inherited_from_the_tree() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1 /Resources <</Font <<>>>>>>")
        .object(3, "<</Type /Page /Parent 2 0 R>>");
    pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    let page = &open(&pdf.bytes).pages().unwrap()[0];
    assert!(page.resources.is_some());
}

#[test]
fn an_incremental_update_overrides_through_prev() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
        .object(3, "<</Type /Page /Parent 2 0 R /Rotate 0>>");
    let first = pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    let mark = pdf.offsets.len();
    pdf.object(3, "<</Type /Page /Parent 2 0 R /Rotate 90>>");
    pdf.classic_xref(&format!("<</Size 4 /Root 1 0 R /Prev {first}>>"), mark);
    let doc = open(&pdf.bytes);
    assert!(!doc.was_repaired());
    assert_eq!(doc.pages().unwrap()[0].rotate, 90);
}

#[test]
fn a_prev_loop_ends() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    let at = pdf.bytes.len();
    // The table's /Prev points at itself.
    pdf.classic_xref(&format!("<</Size 3 /Root 1 0 R /Prev {at}>>"), 0);
    let doc = open(&pdf.bytes);
    assert!(!doc.was_repaired());
    assert_eq!(doc.pages().unwrap().len(), 0);
}

#[test]
fn a_cross_reference_stream_with_a_predictor_and_an_object_stream() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>").object_stream(
        10,
        &[
            (2, "<</Type /Pages /Kids [3 0 R] /Count 1>>"),
            (3, "<</Type /Page /Parent 2 0 R /MediaBox [0 0 300 200]>>"),
        ],
    );
    pdf.xref_stream(11, "/Root 1 0 R", &[(2, 10, 0), (3, 10, 1)]);
    let doc = open(&pdf.bytes);
    assert!(!doc.was_repaired());
    let pages = doc.pages().unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].media_box.width(), 300.0);
    assert_eq!(doc.trailer().name(b"Type"), Some(&b"XRef"[..]));
}

#[test]
fn a_hybrid_file_finds_objects_through_xrefstm() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>").object_stream(
        10,
        &[(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>"), (3, "<</Type /Page /Parent 2 0 R>>")],
    );
    let stream_at = pdf.xref_stream(11, "", &[(2, 10, 0), (3, 10, 1)]);
    // The classic table lists only the catalog and the object stream; the rest is in XRefStm.
    let at = pdf.bytes.len();
    let o1 = pdf.offsets[0].1;
    let o10 = pdf.offsets[1].1;
    pdf.bytes.extend_from_slice(
        format!("xref\n0 2\n0000000000 65535 f \n{o1:010} 00000 n \n10 1\n{o10:010} 00000 n \ntrailer\n<</Size 12 /Root 1 0 R /XRefStm {stream_at}>>\nstartxref\n{at}\n%%EOF\n").as_bytes(),
    );
    let doc = open(&pdf.bytes);
    assert!(!doc.was_repaired());
    assert_eq!(doc.pages().unwrap().len(), 1);
}

#[test]
fn wrong_offsets_are_repaired_by_scanning() {
    let mut bytes = simple("");
    // Shift every object by inserting junk after the header; the table is now wrong.
    bytes.splice(15..15, b"% junk that moves everything\n".iter().copied());
    let doc = open(&bytes);
    assert!(doc.was_repaired());
    assert_eq!(doc.pages().unwrap().len(), 1);
}

#[test]
fn a_root_that_is_no_catalog_gives_way_to_the_one_there_is() {
    // The trailer names the information dictionary, and the table points nowhere.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Producer (x)>>")
        .object(2, "<</Type /Catalog /Pages 3 0 R>>")
        .object(3, "<</Type /Pages /Kids [4 0 R] /Count 1 /MediaBox [0 0 7 7]>>")
        .object(4, "<</Type /Page /Parent 3 0 R>>");
    pdf.classic_xref("<</Size 5 /Root 1 0 R>>", 3);
    let document = open(&pdf.bytes);
    assert!(document.was_repaired());
    // Reached through the tree, not only found: it has what it inherits.
    let widths: Vec<f64> = document.pages().unwrap().iter().map(|p| p.media_box.width()).collect();
    assert_eq!(widths, [7.0]);
}

#[test]
fn pages_that_the_table_does_not_lead_to_are_searched_for() {
    // The table is exact but leaves out the tree.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 9 0 R>>")
        .object(4, "<</Type /Page /MediaBox [0 0 10 10]>>")
        .object(3, "<</Type /Page /MediaBox [0 0 20 20] /Kids [4 0 R]>>")
        .object(5, "<</Type /Font>>");
    pdf.classic_xref("<</Size 6 /Root 1 0 R>>", 0);
    let document = open(&pdf.bytes);
    assert!(!document.was_repaired());
    let widths: Vec<f64> = document.pages().unwrap().iter().map(|p| p.media_box.width()).collect();
    assert_eq!(widths, [10.0, 20.0], "in the order of the file");
    assert!(document.was_repaired());
}

#[test]
fn a_file_with_no_table_at_all_is_repaired() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
        .object(3, "<</Type /Page /Parent 2 0 R>>");
    let doc = open(&pdf.bytes);
    assert!(doc.was_repaired());
    assert_eq!(doc.pages().unwrap().len(), 1);
}

#[test]
fn a_file_with_no_catalog_is_refused() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Pages /Kids [] /Count 0>>");
    assert_eq!(Document::open(&pdf.bytes, Limits::default()).unwrap_err(), Error::NoCatalog);
    assert_eq!(Document::open(b"", Limits::default()).unwrap_err(), Error::NoCatalog);
}

#[test]
fn stream_lengths_direct_indirect_and_wrong() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    // Indirect length.
    pdf.offsets.push((3, pdf.bytes.len()));
    pdf.bytes.extend_from_slice(b"3 0 obj\n<</Length 4 0 R>>\nstream\nhello\nendstream\nendobj\n");
    pdf.object(4, "5");
    // A length that is wrong: the data is recovered up to endstream.
    pdf.offsets.push((5, pdf.bytes.len()));
    pdf.bytes
        .extend_from_slice(b"5 0 obj\n<</Length 999>>\nstream\r\nworld\r\nendstream\nendobj\n");
    // A length that refers to its own stream: a cycle, recovered the same way.
    pdf.offsets.push((6, pdf.bytes.len()));
    pdf.bytes.extend_from_slice(b"6 0 obj\n<</Length 6 0 R>>\nstream\nloop\nendstream\nendobj\n");
    pdf.classic_xref("<</Size 7 /Root 1 0 R>>", 0);
    let doc = open(&pdf.bytes);
    for (num, expected) in [(3, &b"hello"[..]), (5, b"world"), (6, b"loop")] {
        let Object::Stream(s) = obj(&doc, num) else { panic!("object {num} is not a stream") };
        let data = doc.stream_data(&s);
        assert_eq!(data.problem, None);
        assert_eq!(data.data, expected, "object {num}");
    }
}

#[test]
fn filters_chain_through_the_document() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(b"BT /F1 12 Tf ET", 6);
    let mut hex = String::new();
    for b in &packed {
        write!(hex, "{b:02X}").unwrap();
    }
    hex.push('>');
    pdf.stream(3, "/Filter [/AHx /Fl]", hex.as_bytes());
    pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    let doc = open(&pdf.bytes);
    let Object::Stream(s) = obj(&doc, 3) else { panic!() };
    assert_eq!(doc.stream_data(&s).data, b"BT /F1 12 Tf ET");
}

#[test]
fn the_lexer_reads_strings_names_and_numbers() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.object(
        3,
        r"[(a\(b\)c\\) (x (nested) y) (\101\60\0601) (line\
continued) <48 65 6C 6C 6F 2> /A#20B /# -.5 4. +7 --3 1.2.3 99999999999999999999 % comment
 true false null]",
    );
    pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    let doc = open(&pdf.bytes);
    let Object::Array(items) = obj(&doc, 3) else { panic!() };
    assert_eq!(items[0], Object::String(b"a(b)c\\".to_vec()));
    assert_eq!(items[1], Object::String(b"x (nested) y".to_vec()));
    assert_eq!(items[2], Object::String(b"A001".to_vec()));
    assert_eq!(items[3], Object::String(b"linecontinued".to_vec()));
    assert_eq!(items[4], Object::String(b"Hello ".to_vec()));
    assert_eq!(items[5], Object::Name(Name(b"A B".to_vec())));
    assert_eq!(items[6], Object::Name(Name(b"#".to_vec())));
    assert_eq!(items[7], Object::Real(-0.5));
    assert_eq!(items[8], Object::Real(4.0));
    assert_eq!(items[9], Object::Int(7));
    assert_eq!(items[10], Object::Null, "--3 is not a number");
    assert_eq!(items[11], Object::Null, "1.2.3 is not a number");
    assert_eq!(items[12], Object::Real(99_999_999_999_999_999_999.0));
    assert_eq!(&items[13..], [Object::Bool(true), Object::Bool(false), Object::Null]);
}

#[test]
fn nesting_past_the_limit_is_refused_not_a_stack_overflow() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.object(3, &"[".repeat(100_000));
    pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    let doc = open(&pdf.bytes);
    assert_eq!(doc.get(Ref { num: 3, generation: 0 }), Err(Error::TooDeep));
}

#[test]
fn a_missing_object_is_null() {
    let bytes = simple("");
    assert_eq!(obj(&open(&bytes), 99), Object::Null);
}

fn object_strategy() -> impl Strategy<Value = Object> {
    let leaf = prop_oneof![
        Just(Object::Null),
        any::<bool>().prop_map(Object::Bool),
        any::<i64>().prop_map(Object::Int),
        (-1_000_000i32..1_000_000).prop_map(|i| Object::Real(f64::from(i) / 64.0 + 0.5)),
        proptest::collection::vec(any::<u8>(), 0..20).prop_map(Object::String),
        proptest::collection::vec(any::<u8>().prop_filter("no NUL", |&b| b != 0), 0..10)
            .prop_map(|n| Object::Name(Name(n))),
        (0u32..1000, 0u16..3).prop_map(|(num, generation)| Object::Ref(Ref { num, generation })),
    ];
    leaf.prop_recursive(4, 64, 8, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..8).prop_map(Object::Array),
            proptest::collection::vec((proptest::collection::vec(b'a'..=b'z', 1..6), inner), 0..6)
                .prop_map(|entries| {
                    // Distinct keys, so "the later value wins" does not change the comparison.
                    let mut seen = std::collections::BTreeSet::new();
                    let entries = entries
                        .into_iter()
                        .filter(|(k, _)| seen.insert(k.clone()))
                        .map(|(k, v)| (Name(k), v))
                        .collect();
                    Object::Dict(mainsheet_pdf_syntax::Dict(entries))
                }),
        ]
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Any object written as text parses back to itself.
    #[test]
    fn objects_round_trip(object in object_strategy()) {
        let mut pdf = Pdf::new();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>").object(2, "<</Type /Pages /Kids [] /Count 0>>");
        pdf.object(3, &write(&object));
        pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
        let doc = open(&pdf.bytes);
        prop_assert_eq!(obj(&doc, 3), object);
    }

    /// Arbitrary bytes never panic.
    #[test]
    fn arbitrary_bytes_are_safe(bytes in proptest::collection::vec(any::<u8>(), 0..2000)) {
        if let Ok(doc) = Document::open(&bytes, Limits::default()) {
            if let Ok(pages) = doc.pages() {
                prop_assert!(pages.len() <= Limits::default().max_pages);
            }
            for r in doc.object_refs() {
                if let Ok(Object::Stream(s)) = doc.get(r) {
                    prop_assert!(doc.stream_data(&s).data.len() <= Limits::default().max_stream_bytes);
                }
            }
        }
    }

    /// A valid file with bytes overwritten anywhere never panics, and whatever opens yields at
    /// most the limit's pages.
    #[test]
    fn damaged_files_are_safe(damage in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..12)) {
        let mut pdf = Pdf::new();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
            .object_stream(10, &[(2, "<</Type /Pages /Kids [3 0 R 4 0 R] /Count 2>>"), (3, "<</Type /Page /Parent 2 0 R>>")])
            .object(4, "<</Type /Page /Parent 2 0 R /MediaBox [0 0 1 1]>>");
        pdf.xref_stream(11, "/Root 1 0 R", &[(2, 10, 0), (3, 10, 1)]);
        let mut bytes = pdf.bytes.clone();
        for (at, byte) in damage {
            let i = at.index(bytes.len());
            bytes[i] = byte;
        }
        if let Ok(doc) = Document::open(&bytes, Limits::default()) {
            if let Ok(pages) = doc.pages() {
                prop_assert!(pages.len() <= Limits::default().max_pages);
            }
            for r in doc.object_refs() {
                if let Ok(Object::Stream(s)) = doc.get(r) {
                    prop_assert!(doc.stream_data(&s).data.len() <= Limits::default().max_stream_bytes);
                }
            }
        }
    }
}

/// Replays the committed fuzz seeds (fuzz/seeds/pdf): each opens without repair and has pages.
#[test]
fn every_fuzz_seed_opens() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/pdf");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        #[expect(clippy::disallowed_methods, reason = "a test reads its committed seeds")]
        let data = std::fs::read(&path).unwrap();
        let doc = Document::open(&data, Limits::default()).unwrap();
        assert!(!doc.was_repaired(), "{}", path.display());
        assert!(!doc.pages().unwrap().is_empty(), "{}", path.display());
        count += 1;
    }
    assert!(count >= 2, "only {count} seeds in {}", dir.display());
}

// --- edges found by mutation testing -------------------------------------------------------

#[test]
fn a_declared_length_wins_over_endstream_inside_the_data() {
    // Binary data that contains the word endstream: only the declared length reads it right.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    let data = b"abc\nendstream\nxyz";
    pdf.offsets.push((3, pdf.bytes.len()));
    pdf.bytes.extend_from_slice(b"3 0 obj\n<</Length 4 0 R>>\nstream\n");
    pdf.bytes.extend_from_slice(data);
    pdf.bytes.extend_from_slice(b"\nendstream\nendobj\n");
    pdf.object(4, &data.len().to_string());
    pdf.stream(5, "", data);
    pdf.classic_xref("<</Size 6 /Root 1 0 R>>", 0);
    let doc = open(&pdf.bytes);
    for num in [3, 5] {
        let Object::Stream(s) = obj(&doc, num) else { panic!() };
        assert_eq!(doc.stream_data(&s).data, data, "object {num}");
    }
}

#[test]
fn a_wrong_offset_found_late_triggers_one_repair() {
    // The catalog's offset is right, so the file opens from its table; the page's is wrong.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
        .object(3, "<</Type /Page /Parent 2 0 R /Rotate 90>>");
    pdf.offsets[2].1 -= 5;
    pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    let doc = open(&pdf.bytes);
    assert!(!doc.was_repaired());
    assert_eq!(doc.pages().unwrap()[0].rotate, 90);
    assert!(doc.was_repaired());
}

#[test]
fn an_object_stream_index_is_only_a_hint() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>").object_stream(
        10,
        &[(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>"), (3, "<</Type /Page /Rotate 180>>")],
    );
    // The table swaps the indexes: the stream's own header must decide.
    pdf.xref_stream(11, "/Root 1 0 R", &[(2, 10, 1), (3, 10, 0)]);
    let doc = open(&pdf.bytes);
    assert_eq!(doc.pages().unwrap()[0].rotate, 180);
    // A number the stream does not hold is an error, not another object.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object_stream(10, &[(2, "<</Type /Pages /Kids [] /Count 0>>")]);
    pdf.xref_stream(11, "/Root 1 0 R", &[(2, 10, 0), (7, 10, 0)]);
    let doc = open(&pdf.bytes);
    assert_eq!(doc.get(Ref { num: 7, generation: 0 }), Err(Error::BadObjectStream));
}

#[test]
fn repair_finds_objects_inside_object_streams_and_the_trailer_root() {
    // No table at all; the catalog has no /Type, so only the trailer dictionary names it.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Pages 2 0 R>>").object_stream(
        10,
        &[(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>"), (3, "<</Type /Page /Rotate 270>>")],
    );
    pdf.bytes.extend_from_slice(b"trailer\n<</Size 11 /Root 1 0 R>>\n%%EOF\n");
    let doc = open(&pdf.bytes);
    assert!(doc.was_repaired());
    assert_eq!(doc.pages().unwrap()[0].rotate, 270);
}

#[test]
fn repair_ignores_obj_inside_words() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R /Note (3 0 objection)>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0 /Other 4 0 objx>>");
    let doc = open(&pdf.bytes);
    assert_eq!(doc.object_numbers(), [1, 2]);
}

#[test]
fn older_trailers_fill_keys_the_newer_lacks() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>")
        .object(3, "<</Title (old)>>");
    let first = pdf.classic_xref("<</Size 4 /Root 1 0 R /Info 3 0 R>>", 0);
    let mark = pdf.offsets.len();
    pdf.object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.classic_xref(&format!("<</Size 4 /Root 1 0 R /Prev {first}>>"), mark);
    assert!(open(&pdf.bytes).trailer().get(b"Info").is_some());
}

#[test]
fn brotli_with_a_dictionary_of_the_documents_own_is_refused() {
    // "brotli!!" stored: a window of 64 KiB, a block of eight bytes as they are, and the end.
    let packed = b"\x70\x00\x10brotli!!\x03";
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.stream(3, "/Filter /BrotliDecode", packed);
    pdf.stream(4, "/Filter /BrotliDecode /DecodeParms <</D 3 0 R>>", packed);
    pdf.classic_xref("<</Size 5 /Root 1 0 R>>", 0);
    let doc = open(&pdf.bytes);
    let read = |num| {
        let Object::Stream(s) = obj(&doc, num) else { panic!() };
        let out = doc.stream_data(&s);
        (out.data, out.problem.is_some())
    };
    assert_eq!(read(3), (b"brotli!!".to_vec(), false));
    // Without the dictionary its words would be others.
    assert_eq!(read(4), (Vec::new(), true));
}

#[test]
fn filter_and_parameter_arrays_line_up() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    let rows = [2u8, 1, 2, 3, 2, 1, 1, 1];
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&rows, 6);
    let mut hex = String::new();
    for b in &packed {
        write!(hex, "{b:02X}").unwrap();
    }
    hex.push('>');
    pdf.stream(
        3,
        "/Filter [/AHx /Fl] /DecodeParms [null <</Predictor 12 /Columns 3>>]",
        hex.as_bytes(),
    );
    // LZW without early change, through the document's parameter parsing: long enough that the
    // code width changes, which is where the two settings differ.
    let text: Vec<u8> = (0..3000u32).map(|i| u8::try_from(i * 7 % 251).unwrap()).collect();
    pdf.stream(4, "/Filter /LZWDecode /DecodeParms <</EarlyChange 0>>", &support::lzw_late(&text));
    pdf.classic_xref("<</Size 5 /Root 1 0 R>>", 0);
    let doc = open(&pdf.bytes);
    let Object::Stream(s) = obj(&doc, 3) else { panic!() };
    assert_eq!(doc.stream_data(&s).data, [1, 2, 3, 2, 3, 4]);
    let Object::Stream(s) = obj(&doc, 4) else { panic!() };
    let decoded = doc.stream_data(&s);
    assert_eq!(decoded.problem, None);
    assert_eq!(decoded.data, text);
}

#[test]
fn every_limit_holds_at_its_edge() {
    let limits = Limits {
        max_depth: 3,
        max_container_len: 3,
        max_objects: 3,
        max_xref_sections: 2,
        max_pages: 2,
        max_stream_bytes: 4,
        max_total_decoded: 1 << 20,
        work_floor: 1 << 24,
        work_per_byte: 64,
    };
    let build = |extra: &str| {
        let mut pdf = Pdf::new();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
            .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
            .object(3, &format!("<</Type /Page {extra}>>"));
        pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
        pdf.bytes
    };
    let get3 =
        |bytes: &[u8]| Document::open(bytes, limits).unwrap().get(Ref { num: 3, generation: 0 });
    // Depth: the page dictionary is level 0, so two more levels fit and three do not.
    assert!(get3(&build("/A [[1]]")).is_ok());
    assert_eq!(get3(&build("/A [[[[1]]]]")), Err(Error::TooDeep));
    // Container length: three elements fit, four do not.
    assert!(get3(&build("/A [1 2 3]")).is_ok());
    assert_eq!(get3(&build("/A [1 2 3 4]")), Err(Error::TooLarge));
    // Stream bytes.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.stream(3, "/Filter /AHx", b"41424344>");
    pdf.stream(4, "/Filter /AHx", b"4142434445>");
    pdf.classic_xref("<</Size 5 /Root 1 0 R>>", 0);
    let limits = Limits { max_objects: 100, ..limits };
    let doc = Document::open(&pdf.bytes, limits).unwrap();
    let Object::Stream(s) = doc.get(Ref { num: 3, generation: 0 }).unwrap() else { panic!() };
    assert_eq!(doc.stream_data(&s).problem, None);
    let Object::Stream(s) = doc.get(Ref { num: 4, generation: 0 }).unwrap() else { panic!() };
    assert!(doc.stream_data(&s).problem.is_some());
    assert_eq!(doc.limits(), limits);
}

#[test]
fn page_and_section_limits_hold_at_their_edge() {
    let pages = |n: usize| {
        let mut pdf = Pdf::new();
        let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", i + 3)).collect();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
            .object(2, &format!("<</Type /Pages /Kids [{}]>>", kids.join(" ")));
        for i in 0..n {
            pdf.object(u32::try_from(i + 3).unwrap(), "<</Type /Page>>");
        }
        pdf.classic_xref(&format!("<</Size {} /Root 1 0 R>>", n + 3), 0);
        pdf.bytes
    };
    let limits = Limits { max_pages: 2, ..Limits::default() };
    assert_eq!(Document::open(&pages(2), limits).unwrap().pages().unwrap().len(), 2);
    assert_eq!(Document::open(&pages(3), limits).unwrap().pages(), Err(Error::TooLarge));
    // Two sections fit a limit of two.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    let first = pdf.classic_xref("<</Size 3 /Root 1 0 R>>", 0);
    let mark = pdf.offsets.len();
    pdf.object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.classic_xref(&format!("<</Size 3 /Root 1 0 R /Prev {first}>>"), mark);
    let doc =
        Document::open(&pdf.bytes, Limits { max_xref_sections: 2, ..Limits::default() }).unwrap();
    assert!(!doc.was_repaired());
    let doc =
        Document::open(&pdf.bytes, Limits { max_xref_sections: 1, ..Limits::default() }).unwrap();
    assert!(doc.was_repaired(), "a chain longer than the limit is not trusted");
}

#[test]
fn a_kids_array_without_a_type_is_a_page_tree_node() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Kids [3 0 R 4 0 R]>>")
        .object(3, "<</Type /Page>>")
        .object(4, "<</Rotate 90>>");
    pdf.classic_xref("<</Size 5 /Root 1 0 R>>", 0);
    let pages = open(&pdf.bytes).pages().unwrap();
    assert_eq!(pages.len(), 2, "a typeless dictionary without kids is a page");
    assert_eq!(pages[1].rotate, 90);
}

#[test]
fn rectangles_intersect_and_measure() {
    let a = Rect { x0: 0.0, y0: 0.0, x1: 10.0, y1: 20.0 };
    let b = Rect { x0: 5.0, y0: 10.0, x1: 15.0, y1: 30.0 };
    assert_eq!(a.intersect(&b), Some(Rect { x0: 5.0, y0: 10.0, x1: 10.0, y1: 20.0 }));
    let touching = Rect { x0: 10.0, y0: 0.0, x1: 12.0, y1: 20.0 };
    assert_eq!(a.intersect(&touching), None, "sharing an edge is no overlap");
    let above = Rect { x0: 0.0, y0: 20.0, x1: 10.0, y1: 25.0 };
    assert_eq!(a.intersect(&above), None);
    assert_eq!((a.width(), a.height()), (10.0, 20.0));
}

#[test]
fn literal_string_line_ends_and_stray_closers() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.offsets.push((3, pdf.bytes.len()));
    pdf.bytes.extend_from_slice(b"3 0 obj\n[(a\rb\r\nc\nd) (x\\\r\ny) ) { } 1]\nendobj\n");
    pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    let Object::Array(items) = obj(&open(&pdf.bytes), 3) else { panic!() };
    assert_eq!(
        items,
        [
            Object::String(b"a\nb\nc\nd".to_vec()),
            Object::String(b"xy".to_vec()),
            Object::Null,
            Object::Null,
            Object::Null,
            Object::Int(1),
        ]
    );
}

#[test]
fn a_cut_dictionary_is_an_error_not_a_misread() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.offsets.push((3, pdf.bytes.len()));
    pdf.bytes.extend_from_slice(b"3 0 obj\n<</A 1 /B\nendobj\n");
    pdf.offsets.push((4, pdf.bytes.len()));
    pdf.bytes.extend_from_slice(b"4 0 obj\n[1 2\nendobj\n");
    pdf.classic_xref("<</Size 5 /Root 1 0 R>>", 0);
    let doc = open(&pdf.bytes);
    assert_eq!(doc.get(Ref { num: 3, generation: 0 }), Err(Error::Unexpected));
    assert_eq!(doc.get(Ref { num: 4, generation: 0 }), Err(Error::Unexpected));
}

#[test]
fn accessors_and_messages() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.classic_xref("<</Size 3 /Root 1 0 R /Encrypt 9 0 R>>", 0);
    let doc = open(&pdf.bytes);
    assert!(!doc.is_encrypted(), "its encryption dictionary is not there");
    assert_eq!(doc.object_count(), 2);
    assert_eq!(doc.object_numbers(), [1, 2]);
    let catalog = doc.catalog().unwrap();
    assert_eq!(catalog.len(), 2);
    assert!(!catalog.is_empty());
    assert!(mainsheet_pdf_syntax::Dict::default().is_empty());
    assert_eq!(Object::Real(3.0).as_int(), Some(3));
    assert_eq!(Object::Real(3.5).as_int(), None);
    assert_eq!(Object::Real(f64::INFINITY).as_number(), None);
    assert_eq!(
        mainsheet_pdf_syntax::whole_real(-9_007_199_254_740_992.0),
        Some(-9_007_199_254_740_992)
    );
    assert_eq!(mainsheet_pdf_syntax::whole_real(18_014_398_509_481_984.0), None);
    assert_eq!(mainsheet_pdf_syntax::whole_real(f64::NAN), None);
    let stream = Object::Stream(mainsheet_pdf_syntax::Stream {
        dict: catalog.clone(),
        start: 0,
        len: 0,
        id: None,
    });
    assert_eq!(stream.as_dict(), Some(&catalog));
    assert_eq!(Ref { num: 12, generation: 3 }.to_string(), "12 3 R");
    let errors = [
        Error::UnexpectedEnd,
        Error::Unexpected,
        Error::TooDeep,
        Error::TooLarge,
        Error::NotAnObject,
        Error::WrongObject,
        Error::BadXref,
        Error::BadObjectStream,
        Error::Cycle,
        Error::NoCatalog,
        Error::NoPages,
        Error::Locked,
        Error::UnknownEncryption,
    ];
    let messages: std::collections::BTreeSet<String> =
        errors.iter().map(ToString::to_string).collect();
    assert_eq!(messages.len(), errors.len());
}

#[test]
fn repair_skips_headers_inside_streams_and_glued_to_words() {
    // Text inside a stream's data that looks like an object header is not an object.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.stream(3, "", b"9 0 obj << /Type /Catalog >> endobj");
    let doc = open(&pdf.bytes);
    assert!(doc.was_repaired());
    assert_eq!(doc.object_numbers(), [1, 2, 3]);
    // A number glued to a word is not a header: x7 0 obj.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R /Junk (x7 0 obj)>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    assert_eq!(open(&pdf.bytes).object_numbers(), [1, 2]);
}

#[test]
fn a_structural_keyword_where_a_key_should_be_is_an_error() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.offsets.push((3, pdf.bytes.len()));
    pdf.bytes.extend_from_slice(b"3 0 obj\n<</A 1\nendobj\n");
    pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    assert_eq!(open(&pdf.bytes).get(Ref { num: 3, generation: 0 }), Err(Error::Unexpected));
}

#[test]
fn eight_filters_are_decoded_and_nine_refused() {
    let hex = |data: &[u8]| -> Vec<u8> {
        data.iter().flat_map(|b| format!("{b:02X}").into_bytes()).chain(*b">").collect()
    };
    let mut eight = b"41>".to_vec();
    for _ in 0..7 {
        eight = hex(&eight);
    }
    let nine = hex(&eight);
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.stream(3, "/Filter [/AHx /AHx /AHx /AHx /AHx /AHx /AHx /AHx]", &eight);
    pdf.stream(4, "/Filter [/AHx /AHx /AHx /AHx /AHx /AHx /AHx /AHx /AHx]", &nine);
    pdf.classic_xref("<</Size 5 /Root 1 0 R>>", 0);
    let doc = open(&pdf.bytes);
    let Object::Stream(s) = obj(&doc, 3) else { panic!() };
    assert_eq!(doc.stream_data(&s).data, b"A");
    let Object::Stream(s) = obj(&doc, 4) else { panic!() };
    assert!(doc.stream_data(&s).problem.is_some());
}

#[test]
fn object_stream_and_table_sizes_hold_at_the_limit() {
    let build = |n: u32| {
        let mut pdf = Pdf::new();
        let objects: Vec<(u32, &str)> = (0..n).map(|i| (i + 20, "7")).collect();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
            .object(2, "<</Type /Pages /Kids [] /Count 0>>")
            .object_stream(10, &objects);
        let entries: Vec<(u32, u32, u32)> = (0..n).map(|i| (i + 20, 10, i)).collect();
        pdf.xref_stream(11, "/Root 1 0 R", &entries);
        pdf.bytes
    };
    // The table holds 4 + n objects; the stream holds n.
    let bytes = build(4);
    let doc = Document::open(&bytes, Limits { max_objects: 8, ..Limits::default() }).unwrap();
    assert_eq!(doc.get(Ref { num: 23, generation: 0 }), Ok(Object::Int(7)));
    let doc = Document::open(&bytes, Limits { max_objects: 3, ..Limits::default() }).unwrap();
    assert!(doc.was_repaired(), "a table over the limit is not trusted");
    // A classic subsection of exactly max_objects entries is read.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    let at = pdf.bytes.len();
    let (o1, o2) = (pdf.offsets[0].1, pdf.offsets[1].1);
    pdf.bytes.extend_from_slice(
        format!("xref\n0 3\n0000000000 65535 f \n{o1:010} 00000 n \n{o2:010} 00000 n \ntrailer\n<</Size 3 /Root 1 0 R>>\nstartxref\n{at}\n%%EOF\n").as_bytes(),
    );
    assert!(
        !Document::open(&pdf.bytes, Limits { max_objects: 3, ..Limits::default() })
            .unwrap()
            .was_repaired()
    );
    assert!(
        Document::open(&pdf.bytes, Limits { max_objects: 2, ..Limits::default() })
            .unwrap()
            .was_repaired()
    );
}

#[test]
fn page_tree_depth_and_user_unit_bounds() {
    // Pages nested three deep: the root at depth 0, then 1, 2, and the page at 3.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R]>>")
        .object(3, "<</Type /Pages /Kids [4 0 R]>>")
        .object(4, "<</Type /Pages /Kids [5 0 R] /MediaBox [0 0 7 7]>>")
        .object(5, "<</Type /Page /UserUnit 0>>");
    pdf.classic_xref("<</Size 6 /Root 1 0 R>>", 0);
    let pages = |max_depth| {
        Document::open(&pdf.bytes, Limits { max_depth, ..Limits::default() })
            .unwrap()
            .pages()
            .unwrap()
    };
    let width = |max_depth| pages(max_depth)[0].media_box.width();
    assert_eq!(width(3), 7.0, "a page at exactly the depth limit is reached");
    assert_eq!(width(2), 612.0, "one level deeper it is only found, and inherits nothing");
    assert_eq!(pages(3)[0].user_unit, 1.0, "a UserUnit of 0 is ignored");
    let bytes = simple("/UserUnit 100000");
    assert_eq!(open(&bytes).pages().unwrap()[0].user_unit, 1.0, "an absurd UserUnit is ignored");
    let r = Rect { x0: 5.0, y0: 10.0, x1: 15.0, y1: 30.0 };
    assert_eq!((r.width(), r.height()), (10.0, 20.0));
}

/// The image data and codec parameters of stream object 4, whose dictionary entries are
/// `filters`; object 5 is a name for a filter given by reference.
#[cfg(test)]
fn codec_split(filters: &str, data: &[u8]) -> (Vec<u8>, Option<mainsheet_pdf_syntax::Dict>) {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>")
        .object(5, "/DCTDecode")
        .stream(4, filters, data);
    pdf.classic_xref("<</Size 6 /Root 1 0 R>>", 0);
    let doc = open(&pdf.bytes);
    let Object::Stream(stream) = obj(&doc, 4) else { panic!("object 4 is a stream") };
    let image = doc.image_data(&stream);
    (image.data.data, image.codec.map(|(_, params)| params))
}

#[test]
fn image_data_stops_before_a_final_dct_filter_with_its_own_parameters() {
    let ct = |params: &Option<mainsheet_pdf_syntax::Dict>| {
        params.as_ref().and_then(|p| p.int(b"ColorTransform"))
    };
    // A chain: the hex filter runs, the DCT filter's parameters are the second entry.
    let (data, params) =
        codec_split("/Filter [/AHx /DCT] /DecodeParms [null <</ColorTransform 0>>]", b"ff d8>");
    assert_eq!(data, [0xff, 0xd8]);
    assert_eq!(ct(&params), Some(0));
    // More parameters than filters: the codec's are still those at its own place.
    let (_, params) = codec_split(
        "/Filter [/AHx /DCTDecode] /DecodeParms [null <</ColorTransform 1>> <</ColorTransform 0>>]",
        b"00>",
    );
    assert_eq!(ct(&params), Some(1));
    // A lone filter with a lone dictionary.
    let (data, params) =
        codec_split("/Filter /DCTDecode /DecodeParms <</ColorTransform 0>>", b"\xff\xd8");
    assert_eq!(data, [0xff, 0xd8]);
    assert_eq!(ct(&params), Some(0));
    // A filter named by a reference is still the DCT filter.
    let (data, params) = codec_split("/Filter [/AHx 5 0 R]", b"ff>");
    assert_eq!(data, [0xff]);
    assert!(params.is_some());
    // No DCT filter: everything decodes, and there is no codec.
    let (data, params) = codec_split("/Filter /AHx", b"41>");
    assert_eq!(data, b"A");
    assert!(params.is_none());
}

/// A zlib stream of `blocks` empty dynamic-Huffman blocks (literal 0 and end-of-block with 1-bit
/// codes, one distance code), then an empty final fixed block.
fn empty_dynamic_blocks(blocks: usize) -> Vec<u8> {
    // The order code-length code lengths are sent in (RFC 1951 §3.2.7).
    const ORDER: [usize; 18] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1];
    let mut bits: Vec<bool> = Vec::new();
    let mut put = |value: u32, count: u32| {
        for i in 0..count {
            bits.push((value >> i) & 1 == 1);
        }
    };
    for _ in 0..blocks {
        put(0, 1); // not final
        put(2, 2); // dynamic
        put(0, 5); // 257 literal/length codes
        put(0, 5); // 1 distance code
        put(14, 4); // 18 code-length code lengths
        for symbol in ORDER {
            put(u32::from(symbol == 1 || symbol == 18), 3);
        }
        put(0, 1); // literal 0: length 1
        put(1, 1); // 18: 138 zeros
        put(127, 7);
        put(1, 1); // 18: 117 zeros
        put(106, 7);
        put(0, 1); // end of block: length 1
        put(0, 1); // the distance code: length 1
        put(1, 1); // end of block
    }
    put(1, 1); // final
    put(1, 2); // fixed
    put(0, 7); // end of block
    let mut out = vec![0x78, 0x01];
    out.extend(
        bits.chunks(8).map(|byte| byte.iter().rev().fold(0u8, |b, &bit| (b << 1) | u8::from(bit))),
    );
    out.extend([0, 0, 0, 1]); // the Adler-32 of nothing
    out
}

#[test]
fn empty_deflate_blocks_are_charged_for_the_tables_they_build() {
    // 100 000 empty dynamic blocks, 1.1 MB: reading and writing it costs about a million units,
    // building its 300 000 tables about a hundred times that (paranoid-inflate's
    // DYNAMIC_BLOCK_WORK, 1024 a block). An allowance of 64 a byte cannot pay for the tables.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.stream(3, "/Filter /FlateDecode", &empty_dynamic_blocks(100_000));
    pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    let tight = Limits { work_floor: 1 << 20, ..Limits::default() };
    let doc = Document::open(&pdf.bytes, tight).unwrap();
    let Object::Stream(s) = obj(&doc, 3) else { panic!("object 3 is not a stream") };
    let data = doc.stream_data(&s);
    assert!(data.problem.is_some(), "the tables were not charged");
    // The default floor (256 Mi units) pays for them: the stream is valid and empty.
    let doc = open(&pdf.bytes);
    let Object::Stream(s) = obj(&doc, 3) else { panic!("object 3 is not a stream") };
    let data = doc.stream_data(&s);
    assert_eq!((data.problem, data.data.len()), (None, 0));
}
