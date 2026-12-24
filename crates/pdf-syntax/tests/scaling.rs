//! Attack classes, not attack instances: each class is a family of documents scaled by `n`, and
//! the whole walk the fuzzer does (open, pages, every object, every stream decoded) must cost
//! the same per byte at `n` as at `8n`, within a factor of three. Linear code stays near 1;
//! quadratic code goes to about 8; exponential code never finishes, and nextest kills it.
//!
//! Sizes are found, not guessed: `n` doubles until the small document takes 20 ms, so the
//! measurement has signal whatever the machine. Small and large runs are interleaved and each
//! keeps its fastest of three, so a busy machine slows both alike. The file runs on its own
//! (a nextest test group), one test at a time.

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use std::fmt::Write as _;
use std::time::Duration;

use mainsheet_pdf_syntax::{Document, Limits, Object};
use support::Pdf;

/// The time this thread has spent running, not waiting its turn: what work costs, whatever else
/// the machine is doing. (By the wall clock a busy machine failed these tests three times in two
/// days.) Linux's own count, in nanoseconds, brought up to date by giving way first.
#[expect(clippy::unwrap_used, clippy::disallowed_methods, reason = "a test reads its own clock")]
fn on_cpu() -> Duration {
    std::thread::yield_now();
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    Duration::from_nanos(stat.split_whitespace().next().unwrap().parse().unwrap())
}

/// Everything a viewer would do with a document's structure, under the default limits.
fn walk(bytes: &[u8]) {
    let Ok(doc) = Document::open(bytes, Limits::default()) else { return };
    let _pages = doc.pages();
    for r in doc.object_refs() {
        if let Ok(Object::Stream(s)) = doc.get(r) {
            let _data = doc.stream_data(&s);
        }
    }
}

fn timed(bytes: &[u8]) -> Duration {
    let start = on_cpu();
    walk(bytes);
    on_cpu().saturating_sub(start)
}

/// The per-byte cost growth from `n` to `8n`; asserts it stays linear.
fn linear(class: &str, generate: impl Fn(usize) -> Vec<u8>) {
    let mut n = 4usize;
    loop {
        let bytes = generate(n);
        if timed(&bytes) >= Duration::from_millis(20) || bytes.len() >= 1 << 20 {
            break;
        }
        n *= 2;
    }
    let (small, large) = (generate(n), generate(8 * n));
    let (mut ts, mut tl) = (Duration::MAX, Duration::MAX);
    for _ in 0..3 {
        ts = ts.min(timed(&small));
        tl = tl.min(timed(&large));
    }
    let per_byte = |t: Duration, len: usize| {
        t.as_secs_f64() / f64::from(u32::try_from(len).unwrap_or(u32::MAX))
    };
    let growth = per_byte(tl, large.len()) / per_byte(ts, small.len());
    #[expect(clippy::print_stderr, reason = "the measurements, shown with --no-capture")]
    {
        eprintln!(
            "{class}: n {n}: {} B in {ts:?}; 8n: {} B in {tl:?}; per-byte growth {growth:.2}",
            small.len(),
            large.len()
        );
    }
    assert!(growth <= 3.0, "{class}: cost per byte grew {growth:.2}x from n = {n} to 8n");
}

/// A catalog and an empty page tree, then `body`'s objects from 3 on, then a classic table.
fn document(body: impl FnOnce(&mut Pdf)) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [] /Count 0>>");
    body(&mut pdf);
    let size = pdf.offsets.iter().map(|o| o.0).max().unwrap_or(2) + 1;
    pdf.classic_xref(&format!("<</Size {size} /Root 1 0 R>>"), 0);
    pdf.bytes
}

fn num(i: usize) -> u32 {
    u32::try_from(i).unwrap_or(u32::MAX)
}

// --- the lexer and parser ---------------------------------------------------------------------

#[test]
fn nested_arrays_side_by_side() {
    linear("nested arrays", |n| {
        let one = format!("{}{}", "[".repeat(60), "]".repeat(60));
        document(|p| {
            p.object(3, &format!("[{}]", vec![one.as_str(); n].join(" ")));
        })
    });
}

#[test]
fn wide_dictionaries() {
    linear("wide dictionary", |n| {
        let mut d = String::from("<<");
        for i in 0..n {
            write!(d, "/K{i} {i} ").unwrap();
        }
        document(|p| {
            p.object(3, &format!("{d}>>"));
        })
    });
}

#[test]
fn comments_between_tokens() {
    linear("comment flood", |n| {
        document(|p| {
            p.object(3, &format!("<</A {}1>>", "% a comment\n".repeat(n)));
        })
    });
}

#[test]
fn escapes_and_hex_names() {
    linear("escapes", |n| {
        document(|p| {
            p.object(
                3,
                &format!("[({}) /{}]", "\\101\\\n".repeat(n), "A#41".repeat(n.min(30_000))),
            );
        })
    });
}

#[test]
fn many_small_objects() {
    linear("many objects", |n| {
        document(|p| {
            for i in 0..n {
                p.object(num(i + 3), "<</A [1 2 3] /B (x)>>");
            }
        })
    });
}

// --- streams and lengths ----------------------------------------------------------------------

#[test]
fn chains_of_indirect_lengths() {
    linear("length chain", |n| {
        document(|p| {
            for i in 0..n {
                let at = num(2 * i + 3);
                p.offsets.push((at, p.bytes.len()));
                p.bytes.extend_from_slice(
                    format!(
                        "{at} 0 obj\n<</Length {} 0 R>>\nstream\nxy\nendstream\nendobj\n",
                        at + 1
                    )
                    .as_bytes(),
                );
                p.object(at + 1, "2");
            }
        })
    });
}

#[test]
fn wrong_lengths_everywhere() {
    linear("wrong lengths", |n| {
        document(|p| {
            for i in 0..n {
                let at = num(i + 3);
                p.offsets.push((at, p.bytes.len()));
                p.bytes.extend_from_slice(
                    format!("{at} 0 obj\n<</Length 99999999>>\nstream\nxy\nendstream\nendobj\n")
                        .as_bytes(),
                );
            }
        })
    });
}

#[test]
fn many_small_flate_streams() {
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(b"BT /F1 12 Tf (hello) Tj ET", 6);
    linear("flate streams", |n| {
        document(|p| {
            for i in 0..n {
                p.stream(num(i + 3), "/Filter /FlateDecode", &packed);
            }
        })
    });
}

#[test]
fn long_filter_arrays() {
    linear("filter arrays", |n| {
        document(|p| {
            p.stream(3, &format!("/Filter [{}]", "/AHx ".repeat(n)), b"4142>");
        })
    });
}

#[test]
fn empty_deflate_blocks() {
    // A zlib header, then fixed-Huffman blocks holding nothing: 10 bits each.
    linear("empty blocks", |n| {
        let mut bits = Vec::new();
        for i in 0..n {
            bits.push(u8::from(i + 1 == n)); // BFINAL on the last
            bits.extend([1, 0]); // BTYPE 01: fixed
            bits.extend([0; 7]); // end of block, 256: seven zero bits
        }
        let mut data = vec![0x78, 0x9c];
        for chunk in bits.chunks(8) {
            data.push(chunk.iter().enumerate().fold(0u8, |b, (k, &bit)| b | (bit << k)));
        }
        data.extend([0, 0, 0, 1]); // Adler-32 of nothing
        document(|p| {
            p.stream(3, "/Filter /FlateDecode", &data);
        })
    });
}

#[test]
fn fax_rows_of_one_bit() {
    // Group 4: every bit of 1 is a row like the one above, here of a byte.
    linear("fax rows", |n| {
        document(|p| {
            let parms = "/Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 8 >>";
            p.stream(3, parms, &vec![0xFF; n]);
        })
    });
}

// --- repair -----------------------------------------------------------------------------------

#[test]
fn repair_of_unterminated_objects() {
    linear("unterminated", |n| {
        let mut bytes = b"%PDF-1.7\n1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n".to_vec();
        for i in 0..n {
            bytes.extend_from_slice(format!("{} 0 obj\n<</A [1 2 3\n", i + 3).as_bytes());
        }
        bytes
    });
}

#[test]
fn repair_of_a_document_with_no_table() {
    linear("no table", |n| {
        let mut bytes = b"%PDF-1.7\n1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n".to_vec();
        bytes.extend_from_slice(b"2 0 obj\n<</Type /Pages /Kids [] /Count 0>>\nendobj\n");
        for i in 0..n {
            bytes.extend_from_slice(
                format!("{} 0 obj\n<</Length 2>>\nstream\nxy\nendstream\nendobj\n", i + 3)
                    .as_bytes(),
            );
        }
        bytes
    });
}

// --- cross-reference sections and object streams ----------------------------------------------

#[test]
fn chains_of_incremental_updates() {
    linear("updates", |n| {
        let mut pdf = Pdf::new();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
            .object(2, "<</Type /Pages /Kids [] /Count 0>>");
        let mut prev = pdf.classic_xref("<</Size 3 /Root 1 0 R>>", 0);
        for i in 0..n {
            let from = pdf.offsets.len();
            pdf.object(num(i + 3), "(update)");
            prev = pdf.classic_xref(&format!("<</Size {} /Root 1 0 R /Prev {prev}>>", i + 4), from);
        }
        pdf.bytes
    });
}

#[test]
fn one_object_stream_with_many_objects() {
    linear("object stream", |n| {
        let mut pdf = Pdf::new();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
            .object(2, "<</Type /Pages /Kids [] /Count 0>>");
        let objects: Vec<(u32, &str)> = (0..n).map(|i| (num(i + 10), "<</A 1>>")).collect();
        pdf.object_stream(3, &objects);
        let entries: Vec<(u32, u32, u32)> = (0..n).map(|i| (num(i + 10), 3, num(i))).collect();
        pdf.xref_stream(4, "/Root 1 0 R", &entries);
        pdf.bytes
    });
}

#[test]
fn many_object_streams() {
    linear("object streams", |n| {
        let mut pdf = Pdf::new();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
            .object(2, "<</Type /Pages /Kids [] /Count 0>>");
        let mut entries = Vec::new();
        for i in 0..n {
            let (stream, inner) = (num(2 * i + 10), num(2 * i + 11));
            pdf.object_stream(stream, &[(inner, "(x)")]);
            entries.push((inner, stream, 0));
        }
        pdf.xref_stream(3, "/Root 1 0 R", &entries);
        pdf.bytes
    });
}

// --- encryption -------------------------------------------------------------------------------

/// A document whose `body` is encrypted, for nobody in particular: it opens without a password.
fn encrypted(body: impl FnOnce(&mut Pdf)) -> Vec<u8> {
    let bytes = document(|p| {
        p.object(3, &format!("<<{}>>", support::opens_without_a_password()));
        body(p);
    });
    // The trailer comes after everything whose place matters.
    let at = bytes.windows(8).rposition(|w| w == b"/Root 1 ").unwrap_or(0);
    let (before, after) = bytes.split_at(at);
    [before, b"/Encrypt 3 0 R ", after].concat()
}

#[test]
fn encrypted_strings_of_one_byte() {
    linear("encrypted strings", |n| {
        encrypted(|p| {
            p.object(4, &format!("[{}]", "(a)".repeat(n)));
        })
    });
}

#[test]
fn small_encrypted_streams() {
    linear("encrypted streams", |n| {
        encrypted(|p| {
            for i in 0..n {
                p.object(num(i + 4), "<</Length 1>>stream\na\nendstream");
            }
        })
    });
}

#[test]
fn encrypted_strings_and_streams_are_charged_to_whoever_reads_them() {
    let work = |object: &str| {
        let bytes = encrypted(|p| {
            p.object(4, object);
        });
        let doc = Document::open(&bytes, Limits::default()).unwrap();
        let before = doc.filter_work();
        let object = doc.get(mainsheet_pdf_syntax::Ref { num: 4, generation: 0 }).unwrap();
        if let Object::Stream(stream) = &object {
            assert_eq!(doc.stream_data(stream).data.len(), 1000);
        }
        doc.filter_work() - before
    };
    // A key each, and then something for each byte.
    assert!(work(&format!("[{}]", "(a)".repeat(100))) >= 100 * 1024);
    assert!(work(&format!("({})", "a".repeat(1000))) >= 4 * 1000);
    let stream = format!("<</Length 1000>>stream\n{}\nendstream", "a".repeat(1000));
    assert!(work(&stream) >= 1024 + 4 * 1000);
}

// --- the page tree ----------------------------------------------------------------------------

#[test]
fn wide_page_trees() {
    linear("wide tree", |n| {
        let mut pdf = Pdf::new();
        let kids = (0..n).fold(String::new(), |mut k, i| {
            write!(k, "{} 0 R ", i + 3).unwrap_or_default();
            k
        });
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>").object(
            2,
            &format!("<</Type /Pages /Kids [{kids}] /Count {n} /Resources <</Font <<>>>>>>"),
        );
        for i in 0..n {
            pdf.object(num(i + 3), "<</Type /Page /Parent 2 0 R>>");
        }
        pdf.classic_xref(&format!("<</Size {} /Root 1 0 R>>", n + 3), 0);
        pdf.bytes
    });
}

#[test]
fn deep_page_trees() {
    linear("deep tree", |n| {
        let mut pdf = Pdf::new();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>");
        for i in 0..n {
            let at = num(i + 2);
            pdf.object(at, &format!("<</Type /Pages /Kids [{} 0 R] /Count 1 /Rotate 90>>", at + 1));
        }
        pdf.object(num(n + 2), "<</Type /Page>>");
        pdf.classic_xref(&format!("<</Size {} /Root 1 0 R>>", n + 3), 0);
        pdf.bytes
    });
}

#[test]
fn page_trees_that_share_their_kids() {
    // Each level's node lists the next level twice: 2^n paths through n objects.
    linear("shared kids", |n| {
        let mut pdf = Pdf::new();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>");
        for i in 0..n {
            let next = num(i + 3);
            pdf.object(num(i + 2), &format!("<</Type /Pages /Kids [{next} 0 R {next} 0 R]>>"));
        }
        pdf.object(num(n + 2), "<</Type /Page>>");
        pdf.classic_xref(&format!("<</Size {} /Root 1 0 R>>", n + 3), 0);
        pdf.bytes
    });
}
