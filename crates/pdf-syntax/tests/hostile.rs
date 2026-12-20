//! Hostile documents from the M1 code review: each would have cost unbounded time, memory or
//! stack before its fix. Sized so the old behaviour takes minutes or crashes, and the fixed one
//! takes milliseconds; each asserts a generous time bound as well as the result.

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use std::fmt::Write as _;

use mainsheet_pdf_syntax::{Document, Limits, Object, Ref};
use support::Pdf;

/// The test's own stopwatch (the parser has none: it never reads the clock).
#[cfg(test)]
mod clock {
    #[expect(clippy::disallowed_types, reason = "a test measures its own duration")]
    pub(crate) type Instant = std::time::Instant;
}

fn within_seconds<T>(seconds: u64, f: impl FnOnce() -> T) -> T {
    let start = clock::Instant::now();
    let out = f();
    let took = start.elapsed();
    assert!(took.as_secs() < seconds, "took {took:?}, over the {seconds} s bound");
    out
}

#[test]
fn a_chain_of_indirect_lengths_does_not_recurse() {
    // Each stream's /Length is the next stream: 60,000 deep, which would overflow the stack if
    // lengths were resolved recursively.
    let n = 60_000u32;
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    for i in 0..n {
        let num = i + 3;
        pdf.offsets.push((num, pdf.bytes.len()));
        pdf.bytes.extend_from_slice(
            format!("{num} 0 obj\n<</Length {} 0 R>>\nstream\nx\nendstream\nendobj\n", num + 1)
                .as_bytes(),
        );
    }
    pdf.classic_xref(&format!("<</Size {} /Root 1 0 R>>", n + 4), 0);
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    let object = within_seconds(10, || doc.get(Ref { num: 3, generation: 0 }).unwrap());
    let Object::Stream(s) = object else { panic!() };
    assert_eq!(doc.stream_data(&s).data, b"x", "recovered from endstream");
}

#[test]
fn the_decode_budget_spans_every_stream() {
    // Ten streams of 300 KB each against a 1 MB document budget.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&vec![0u8; 300_000], 9);
    for num in 3..13 {
        pdf.stream(num, "/Filter /FlateDecode", &packed);
    }
    pdf.classic_xref("<</Size 13 /Root 1 0 R>>", 0);
    let limits = Limits { max_total_decoded: 1 << 20, ..Limits::default() };
    let doc = Document::open(&pdf.bytes, limits).unwrap();
    let mut total = 0usize;
    let mut refused = 0usize;
    for num in 3..13 {
        let Object::Stream(s) = doc.get(Ref { num, generation: 0 }).unwrap() else { panic!() };
        let out = doc.stream_data(&s);
        total += out.data.len();
        refused += usize::from(out.problem.is_some());
    }
    assert!(total <= 1 << 20, "decoded {total} bytes against a 1 MiB budget");
    assert!(refused >= 6, "only {refused} streams were cut off");
}

#[test]
fn empty_fixed_blocks_cost_no_more_than_their_size() {
    // 400,000 empty, non-final fixed-code blocks (10 bits each), then a final one.
    let mut bits: Vec<u8> = Vec::new();
    for i in 0..=400_000 {
        bits.push(u8::from(i == 400_000)); // BFINAL
        bits.extend([1, 0]); // BTYPE 01
        bits.extend([0; 7]); // end of block, code 0000000
    }
    let mut packed = vec![0u8; bits.len().div_ceil(8)];
    for (i, b) in bits.iter().enumerate() {
        packed[i / 8] |= b << (i % 8);
    }
    let out = within_seconds(5, || paranoid_inflate::inflate(&packed, 1 << 20));
    assert_eq!(out.problem, None);
    assert_eq!(out.data, b"");
}

#[test]
fn repair_is_linear_in_unterminated_objects() {
    // 150,000 object headers that never end: an open string each, and no table at all.
    let mut bytes = b"%PDF-1.7\n1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n2 0 obj\n<</Type /Pages /Kids [] /Count 0>>\nendobj\n".to_vec();
    for _ in 0..150_000 {
        bytes.extend_from_slice(b"7 0 obj (\n");
    }
    let doc = within_seconds(10, || Document::open(&bytes, Limits::default()).unwrap());
    assert!(doc.was_repaired());
    // And streams that never end.
    let mut bytes = b"%PDF-1.7\n1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n2 0 obj\n<</Type /Pages /Kids [] /Count 0>>\nendobj\n".to_vec();
    for _ in 0..100_000 {
        bytes.extend_from_slice(b"8 0 obj <<>> stream\n");
    }
    let doc = within_seconds(10, || Document::open(&bytes, Limits::default()).unwrap());
    assert!(doc.was_repaired());
}

#[test]
fn wrong_lengths_find_endstream_without_rescanning() {
    // 20,000 streams with wrong lengths, and a megabyte of filler before the end.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    for num in 3..20_003u32 {
        pdf.offsets.push((num, pdf.bytes.len()));
        pdf.bytes.extend_from_slice(
            format!("{num} 0 obj\n<</Length 999999>>\nstream\nab\nendstream\nendobj\n").as_bytes(),
        );
    }
    pdf.bytes.extend(std::iter::repeat_n(b'%', 1 << 20));
    pdf.bytes.push(b'\n');
    pdf.classic_xref("<</Size 20003 /Root 1 0 R>>", 0);
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    let count = within_seconds(10, || {
        (3..20_003u32)
            .filter(|&num| matches!(doc.get(Ref { num, generation: 0 }), Ok(Object::Stream(_))))
            .count()
    });
    assert_eq!(count, 20_000);
}

#[test]
fn shared_attributes_are_read_once_and_shared() {
    // 20,000 pages inheriting a large /Resources and sharing a /MediaBox reference to an
    // oversized array, which must be refused before its elements are resolved.
    let n = 20_000u32;
    let mut pdf = Pdf::new();
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", i + 10)).collect();
    let mut resources = String::from("<<");
    for i in 0..20_000 {
        write!(resources, "/K{i} {i} ").unwrap();
    }
    resources.push_str(">>");
    let big_array = format!("[{}]", "1 ".repeat(200_000));
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            &format!(
                "<</Type /Pages /Kids [{}] /Count {n} /Resources {resources}>>",
                kids.join(" ")
            ),
        )
        .object(3, &big_array);
    for i in 0..n {
        pdf.object(i + 10, "<</Type /Page /MediaBox 3 0 R>>");
    }
    pdf.classic_xref(&format!("<</Size {} /Root 1 0 R>>", n + 10), 0);
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    let pages = within_seconds(10, || doc.pages().unwrap());
    assert_eq!(pages.len(), 20_000);
    let first = pages[0].resources.as_ref().unwrap();
    assert!(pages.iter().all(|p| std::rc::Rc::ptr_eq(p.resources.as_ref().unwrap(), first)));
    assert_eq!(
        pages[0].media_box,
        mainsheet_pdf_syntax::Rect::LETTER,
        "a box of the wrong length is ignored"
    );
}

#[test]
fn a_freed_object_stays_freed_and_generations_must_match() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>")
        .object(3, "(the old secret)");
    let first = pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    // The update deletes object 3.
    let at = pdf.bytes.len();
    pdf.bytes.extend_from_slice(format!("xref\n0 1\n0000000000 65535 f \n3 1\n0000000000 00001 f \ntrailer\n<</Size 4 /Root 1 0 R /Prev {first}>>\nstartxref\n{at}\n%%EOF\n").as_bytes());
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    assert_eq!(doc.get(Ref { num: 3, generation: 0 }), Ok(Object::Null), "deleted in the update");
    assert_eq!(doc.object_numbers(), [1, 2]);
    // A reference with another generation than the object's is null.
    let bytes = support::simple("");
    let doc = Document::open(&bytes, Limits::default()).unwrap();
    assert_eq!(doc.get(Ref { num: 1, generation: 1 }), Ok(Object::Null));
    assert!(matches!(doc.get(Ref { num: 1, generation: 0 }), Ok(Object::Dict(_))));
}

#[test]
fn a_failing_filter_stage_never_passes_off_its_input() {
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(b"BT /F1 12 Tf ET", 6);
    let mut hex = String::new();
    for b in &packed {
        write!(hex, "{b:02X}").unwrap();
    }
    hex.push('\n'); // no '>': ASCIIHex ends without its marker
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.stream(3, "/Filter [/AHx /Fl]", hex.as_bytes());
    pdf.stream(4, "/Filter [/AHx /DCTDecode]", b"41>");
    pdf.stream(5, "/Filter 6 0 R", b"4142>");
    pdf.object(6, "/AHx");
    pdf.classic_xref("<</Size 7 /Root 1 0 R>>", 0);
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    let Object::Stream(s) = doc.get(Ref { num: 3, generation: 0 }).unwrap() else { panic!() };
    let out = doc.stream_data(&s);
    assert_eq!(out.data, b"BT /F1 12 Tf ET", "the flate stage still ran");
    assert_eq!(out.problem, Some(mainsheet_filters::Error::MissingEnd));
    let Object::Stream(s) = doc.get(Ref { num: 4, generation: 0 }).unwrap() else { panic!() };
    let out = doc.stream_data(&s);
    assert!(out.data.is_empty(), "an unsupported stage yields nothing, not the stage before");
    let Object::Stream(s) = doc.get(Ref { num: 5, generation: 0 }).unwrap() else { panic!() };
    assert_eq!(doc.stream_data(&s).data, b"AB", "an indirect /Filter is resolved");
}

#[test]
fn the_merged_table_is_bounded_too() {
    // Two sections of three objects each fit a limit of four individually, not together.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>")
        .object(3, "1");
    let first = pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    let mark = pdf.offsets.len();
    pdf.object(4, "2").object(5, "3").object(6, "4");
    pdf.classic_xref(&format!("<</Size 7 /Root 1 0 R /Prev {first}>>"), mark);
    let doc = Document::open(&pdf.bytes, Limits { max_objects: 4, ..Limits::default() }).unwrap();
    assert!(doc.was_repaired(), "a merged table over the limit is not trusted");
    let doc = Document::open(&pdf.bytes, Limits { max_objects: 6, ..Limits::default() }).unwrap();
    assert!(!doc.was_repaired());
}

// --- second review ------------------------------------------------------------------------

#[test]
fn a_tree_of_direct_dictionaries_is_not_walked_exponentially() {
    // Two direct kids sharing one /Kids array, nested to the depth limit: 2^64 visits unmetered.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 3 0 R>>")
        .object(2, "[<</Kids 2 0 R>> <</Kids 2 0 R>>]")
        .object(3, "<</Type /Pages /Kids 2 0 R>>");
    pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    let pages = within_seconds(20, || doc.pages());
    assert!(pages.is_err() || pages.is_ok_and(|p| p.is_empty()), "the meter ends the walk");
}

#[test]
fn an_object_stream_must_be_the_object_it_claims() {
    // Object 99 is listed at the offset of object stream 10: loading it as a stream is refused.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>")
        .object_stream(10, &[(20, "(twenty)"), (21, "(twenty-one)")]);
    let o10 = pdf.offsets[2].1;
    pdf.offsets.push((99, o10));
    pdf.xref_stream(11, "/Root 1 0 R", &[(20, 10, 0), (30, 99, 0)]);
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    assert_eq!(doc.get(Ref { num: 20, generation: 0 }), Ok(Object::String(b"twenty".to_vec())));
    assert_eq!(
        doc.get(Ref { num: 30, generation: 0 }),
        Err(mainsheet_pdf_syntax::Error::BadObjectStream)
    );
}

#[test]
fn object_stream_slots_never_overlap() {
    // The header claims three objects at offset 0: only the first is accepted, and each object
    // is parsed within its own slot.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    let body = b"20 0 21 0 22 0 [1 2 3]";
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(body, 6);
    pdf.stream(10, "/Type /ObjStm /N 3 /First 15 /Filter /FlateDecode", &packed);
    pdf.xref_stream(11, "/Root 1 0 R", &[(20, 10, 0), (21, 10, 1), (22, 10, 2)]);
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    assert!(matches!(doc.get(Ref { num: 20, generation: 0 }), Ok(Object::Array(_))));
    assert!(doc.get(Ref { num: 21, generation: 0 }).is_err());
    assert!(doc.get(Ref { num: 22, generation: 0 }).is_err());
}

#[test]
fn leaves_kids_and_huge_lengths_are_never_parsed_in_full() {
    // 5,000 page leaves carry /Kids pointing at a 300,000-element array, and 5,000 streams have
    // /Length pointing at the same array: neither may be parsed once per use.
    let n = 5_000u32;
    let mut pdf = Pdf::new();
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", i + 10)).collect();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, &format!("<</Type /Pages /Kids [{}]>>", kids.join(" ")))
        .object(3, &format!("[{}]", "1 ".repeat(300_000)));
    for i in 0..n {
        pdf.object(i + 10, "<</Type /Page /Kids 3 0 R>>");
    }
    for i in 0..n {
        let num = i + 10 + n;
        pdf.offsets.push((num, pdf.bytes.len()));
        pdf.bytes.extend_from_slice(
            format!("{num} 0 obj\n<</Length 3 0 R>>\nstream\nab\nendstream\nendobj\n").as_bytes(),
        );
    }
    pdf.classic_xref(&format!("<</Size {} /Root 1 0 R>>", 2 * n + 10), 0);
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    let pages = within_seconds(10, || doc.pages().unwrap());
    assert_eq!(pages.len(), 5_000);
    let streams = within_seconds(10, || {
        (n + 10..2 * n + 10)
            .filter(|&num| matches!(doc.get(Ref { num, generation: 0 }), Ok(Object::Stream(_))))
            .count()
    });
    assert_eq!(streams, 5_000);
}

#[test]
fn repair_reads_each_object_stream_once() {
    // 20,000 duplicate definitions of object stream 5 and no table: each would have decoded the
    // last definition's 1 MB stream again.
    let mut bytes = b"%PDF-1.7\n1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n2 0 obj\n<</Type /Pages /Kids [] /Count 0>>\nendobj\n".to_vec();
    for _ in 0..20_000 {
        bytes.extend_from_slice(b"5 0 obj\n<</Type /ObjStm /N 1 /First 4 /Length 8>>\nstream\n7 0 (x)\nendstream\nendobj\n");
    }
    let big = vec![b' '; 1 << 20];
    bytes.extend_from_slice(
        format!(
            "5 0 obj\n<</Type /ObjStm /N 1 /First 4 /Filter /AHx /Length {}>>\nstream\n",
            big.len()
        )
        .as_bytes(),
    );
    bytes.extend_from_slice(&big);
    bytes.extend_from_slice(b"\nendstream\nendobj\n");
    let doc = within_seconds(10, || Document::open(&bytes, Limits::default()).unwrap());
    assert!(doc.was_repaired());
}

// --- gaps found by mutation testing the hardened code --------------------------------------

#[test]
fn the_work_meter_stops_the_lexer() {
    // A document needing more lexing than its allowance is refused, not read.
    let bytes = support::simple(&format!("/Junk [{}]", "1 ".repeat(5_000)));
    let tight = Limits { work_floor: 2_000, work_per_byte: 0, ..Limits::default() };
    let opened = Document::open(&bytes, tight);
    assert!(opened.is_err() || opened.is_ok_and(|d| d.get(Ref { num: 3, generation: 0 }).is_err()));
    assert!(
        Document::open(&bytes, Limits::default())
            .unwrap()
            .get(Ref { num: 3, generation: 0 })
            .is_ok()
    );
}

#[test]
fn a_rebuild_in_the_middle_of_a_walk_gives_one_consistent_view() {
    // The table points page 3 at an older revision (Rotate 0); page 4's offset is wrong, so
    // reading it rebuilds the table, whose last definition of page 3 has Rotate 90. The walk
    // must start again under the rebuilt table, not mix the two.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R 4 0 R] /Count 2>>")
        .object(3, "<</Type /Page /Rotate 0>>")
        .object(4, "<</Type /Page>>");
    let stale = pdf.offsets[2].1;
    pdf.object(3, "<</Type /Page /Rotate 90>>");
    pdf.offsets.retain(|&(n, o)| !(n == 3 && o != stale));
    pdf.offsets[3].1 -= 3;
    pdf.classic_xref("<</Size 5 /Root 1 0 R>>", 0);
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    assert!(!doc.was_repaired());
    let pages = doc.pages().unwrap();
    assert!(doc.was_repaired());
    assert_eq!(pages.iter().map(|p| p.rotate).collect::<Vec<_>>(), [90, 0]);
}

#[test]
fn lengths_inside_object_streams_and_an_object_streams_own_length() {
    // An uncompressed object stream whose data holds the word endstream, so only its declared
    // (indirect, in-file) length reads it; and a stream whose /Length lives in that stream.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    let body = b"20 0 21 12 (endstream) 13";
    pdf.offsets.push((10, pdf.bytes.len()));
    pdf.bytes
        .extend_from_slice(b"10 0 obj\n<</Type /ObjStm /N 2 /First 11 /Length 12 0 R>>\nstream\n");
    pdf.bytes.extend_from_slice(body);
    pdf.bytes.extend_from_slice(b"\nendstream\nendobj\n");
    pdf.object(12, &body.len().to_string());
    pdf.offsets.push((13, pdf.bytes.len()));
    // Data holding endstream itself: only the declared length, from the object stream, reads it.
    pdf.bytes.extend_from_slice(
        b"13 0 obj\n<</Length 21 0 R>>\nstream\nq\nendstream\nz\nendstream\nendobj\n",
    );
    pdf.xref_stream(14, "/Root 1 0 R", &[(20, 10, 0), (21, 10, 1)]);
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    assert_eq!(doc.get(Ref { num: 20, generation: 0 }), Ok(Object::String(b"endstream".to_vec())));
    assert_eq!(doc.get(Ref { num: 21, generation: 0 }), Ok(Object::Int(13)));
    let Object::Stream(s) = doc.get(Ref { num: 13, generation: 0 }).unwrap() else { panic!() };
    assert_eq!(
        doc.stream_data(&s).data,
        b"q\nendstream\nz",
        "the length came from the object stream"
    );
}

#[test]
fn repair_recovers_a_stream_with_a_wrong_length() {
    let mut bytes = b"%PDF-1.7\n1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n2 0 obj\n<</Type /Pages /Kids [] /Count 0>>\nendobj\n".to_vec();
    bytes.extend_from_slice(b"3 0 obj\n<</Length 999>>\nstream\nhello\nendstream\nendobj\n");
    let doc = Document::open(&bytes, Limits::default()).unwrap();
    assert!(doc.was_repaired());
    let Object::Stream(s) = doc.get(Ref { num: 3, generation: 0 }).unwrap() else { panic!() };
    assert_eq!(doc.stream_data(&s).data, b"hello");
}

#[test]
fn unfiltered_data_is_charged_to_the_decode_allowance() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    pdf.stream(3, "", &[b'x'; 5000]);
    pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    let doc = Document::open(&pdf.bytes, Limits { max_total_decoded: 4000, ..Limits::default() })
        .unwrap();
    let Object::Stream(s) = doc.get(Ref { num: 3, generation: 0 }).unwrap() else { panic!() };
    let out = doc.stream_data(&s);
    assert!(out.problem.is_some());
    assert_eq!(out.data, b"");
}

#[test]
fn hybrid_streams_supply_what_the_table_frees_and_streams_free_too() {
    // The table lists the compressed objects as free (as hybrid writers do); the XRefStm wins.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>").object_stream(
        10,
        &[(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>"), (3, "<</Type /Page>>")],
    );
    let stream_at = pdf.xref_stream(11, "", &[(2, 10, 0), (3, 10, 1)]);
    let at = pdf.bytes.len();
    let (o1, o10) = (pdf.offsets[0].1, pdf.offsets[1].1);
    pdf.bytes.extend_from_slice(format!("xref\n0 4\n0000000000 65535 f \n{o1:010} 00000 n \n0000000000 00000 f \n0000000000 00000 f \n10 1\n{o10:010} 00000 n \ntrailer\n<</Size 12 /Root 1 0 R /XRefStm {stream_at}>>\nstartxref\n{at}\n%%EOF\n").as_bytes());
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    assert!(!doc.was_repaired());
    assert_eq!(doc.pages().unwrap().len(), 1);
    // An update by cross-reference stream frees object 3 (type 0): it stays freed.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>")
        .object(3, "(secret)");
    let first = pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    pdf.offsets.retain(|&(n, _)| n != 3);
    pdf.xref_stream_freeing(5, &format!("/Root 1 0 R /Prev {first}"), &[3]);
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    assert!(!doc.was_repaired());
    assert_eq!(doc.get(Ref { num: 3, generation: 0 }), Ok(Object::Null));
}

#[test]
fn an_object_streams_own_length_never_comes_from_another_object_stream() {
    // Object stream 10's /Length is object 31, which lives in object stream 30. Taking it would
    // let object streams chain through each other's lengths, so it is declined by design: 10's
    // data, which holds the word endstream, is then cut at that word and its object is unread.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>")
        .object_stream(30, &[(31, "20")]);
    let body = b"20 0 (x endstream y)";
    assert_eq!(body.len(), 20);
    pdf.offsets.push((10, pdf.bytes.len()));
    pdf.bytes
        .extend_from_slice(b"10 0 obj\n<</Type /ObjStm /N 1 /First 5 /Length 31 0 R>>\nstream\n");
    pdf.bytes.extend_from_slice(body);
    pdf.bytes.extend_from_slice(b"\nendstream\nendobj\n");
    pdf.xref_stream(40, "/Root 1 0 R", &[(31, 30, 0), (20, 10, 0)]);
    let doc = Document::open(&pdf.bytes, Limits::default()).unwrap();
    assert_eq!(
        doc.get(Ref { num: 31, generation: 0 }),
        Ok(Object::Int(20)),
        "31 itself reads, and is right"
    );
    assert!(doc.get(Ref { num: 20, generation: 0 }).is_err(), "10 was not read through 31");
}

#[test]
fn each_render_gets_the_allowance_afresh() {
    // A viewer renders the same page again and again: each render decodes its content once
    // more. The decoded allowance covers three decodes; begin_render restores it.
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>")
        .stream(3, "", &[b' '; 1000]);
    pdf.classic_xref("<</Size 4 /Root 1 0 R>>", 0);
    let limits = Limits { max_total_decoded: 3000, ..Limits::default() };
    let doc = Document::open(&pdf.bytes, limits).unwrap();
    let Object::Stream(stream) = doc.get(Ref { num: 3, generation: 0 }).unwrap() else {
        panic!("object 3 is a stream")
    };
    let decode = || doc.stream_data(&stream).problem.is_none();
    assert!((0..3).all(|_| decode()));
    assert!(!decode(), "the fourth decode is over the allowance");
    doc.begin_render();
    assert!(decode());
}
