//! Attack classes for rendering: what a page can make the renderer do, and the proof that the
//! budget, its only defence against time (it never reads a clock), means the same whatever the
//! page does.
//!
//! Each class is a page family scaled by a repeat count, grown until it spends its budget. A
//! budget unit must cost about the same in every class: each class's time per unit is measured
//! against the middle class's, and must stay within a factor of 6. In a release build the
//! classes cost 0.4 to 9 ns a unit, so the default budget for a Letter page at 150 dpi (about
//! 6.7e8 units) bounds any page to six seconds. The file runs on its own (a nextest test
//! group).

mod support;

use std::time::Duration;

use mainsheet_pdf_interp::{Feature, Options, Rendered};
use support::{circle, document, document_from, render, stream};

/// The time this thread has spent running, not waiting its turn: what work costs, whatever else
/// the machine is doing. (By the wall clock a busy machine failed these tests three times in two
/// days.) Linux's own count, in nanoseconds, brought up to date by giving way first.
#[expect(clippy::unwrap_used, clippy::disallowed_methods, reason = "a test reads its own clock")]
fn on_cpu() -> Duration {
    std::thread::yield_now();
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    Duration::from_nanos(stat.split_whitespace().next().unwrap().parse().unwrap())
}

/// An attack class: a name, and a document for `n` repetitions.
struct Class {
    name: &'static str,
    make: fn(usize) -> Vec<u8>,
}

fn repeat(unit: &str, n: usize) -> Vec<u8> {
    unit.repeat(n).into_bytes()
}

/// A chain of `depth` forms, each drawing the next twice: 2^depth leaves from a few bytes.
fn fan_out(depth: usize) -> Vec<Vec<u8>> {
    (0..depth)
        .map(|i| {
            let body = if i + 1 == depth {
                "0 0 1 1 re f".to_owned()
            } else {
                "/X Do /X Do".to_owned()
            };
            let next = 5 + i + 1;
            stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 612 792] /Resources << /XObject << /X {next} 0 R >> >>"),
                body.as_bytes(),
            )
        })
        .collect()
}

/// A page whose /F1 is Helvetica, not embedded: drawn with the bundled substitute.
fn with_helvetica(content: &[u8]) -> Vec<u8> {
    document(
        content,
        "<< /Font << /F1 5 0 R >> >>",
        &[b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec()],
    )
}

/// `n` distinct font objects, each selected and shown once: what reading a font costs.
fn many_fonts(n: usize) -> Vec<u8> {
    use std::fmt::Write as _;
    let (mut names, mut content) = (String::new(), String::new());
    for i in 0..n {
        // Writing to a String cannot fail.
        let _ignored = write!(names, "/F{i} {} 0 R ", 5 + i);
        let _ignored = write!(content, "BT /F{i} 12 Tf 10 10 Td (a) Tj ET ");
    }
    let fonts: Vec<Vec<u8>> = (0..n)
        .map(|_| {
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
                .to_vec()
        })
        .collect();
    document(content.as_bytes(), &format!("<< /Font << {names}>> >>"), &fonts)
}

/// The entries of an encryption dictionary (revision 2, RC4 of 40 bits) that opens without a password:
/// `/U` is the standard's padding under the key made of that padding, `/O`, `/P` and no `/ID`.
fn opens_without_a_password() -> String {
    use mainsheet_crypt::{Rc4, md5};
    use std::fmt::Write as _;
    let padding = *b"\x28\xBF\x4E\x5E\x4E\x75\x8A\x41\x64\x00\x4E\x56\xFF\xFA\x01\x08\x2E\x2E\x00\xB6\xD0\x68\x3E\x80\x2F\x0C\xA9\xFE\x64\x53\x69\x7A";
    let mut user = padding;
    Rc4::new(&md5(&[&padding, &[0; 32], &[0; 4]])[..5]).apply(&mut user);
    let mut hex = String::new();
    for b in user {
        // Writing to a String cannot fail.
        let _ignored = write!(hex, "{b:02x}");
    }
    format!("/Filter /Standard /V 1 /R 2 /P 0 /O <{}> /U <{hex}>", "00".repeat(32))
}

/// Encrypts `data`, of object `number`, for a document with [`opens_without_a_password`].
fn encrypt(number: u8, data: &mut [u8]) {
    use mainsheet_crypt::{Rc4, md5};
    let padding = *b"\x28\xBF\x4E\x5E\x4E\x75\x8A\x41\x64\x00\x4E\x56\xFF\xFA\x01\x08\x2E\x2E\x00\xB6\xD0\x68\x3E\x80\x2F\x0C\xA9\xFE\x64\x53\x69\x7A";
    let key = md5(&[&padding, &[0; 32], &[0; 4]]);
    Rc4::new(&md5(&[&key[..5], &[number, 0, 0, 0, 0]])[..10]).apply(data);
}

/// `n` empty forms drawn once each, in a document that is encrypted: a key made for each.
fn encrypted_forms(n: usize) -> Vec<u8> {
    use std::fmt::Write as _;
    let (mut names, mut content) = (String::new(), String::new());
    for i in 0..n {
        // Writing to a String cannot fail.
        let _ignored = write!(names, "/X{i} {} 0 R ", 6 + i);
        let _ignored = write!(content, "/X{i} Do ");
    }
    let mut objects = vec![format!("<< {} >>", opens_without_a_password()).into_bytes()];
    // The content is a stream of the document's as well: its key is of object 4.
    objects.extend((0..n).map(|_| stream("/Subtype /Form /BBox [0 0 1 1]", b"")));
    let mut content = content.into_bytes();
    encrypt(4, &mut content);
    let bytes = document(&content, &format!("<< /XObject << {names}>> >>"), &objects);
    let at = bytes.windows(9).rposition(|w| w == b"trailer\n<").map_or(0, |at| at + 10);
    let (before, after) = bytes.split_at(at);
    [before, b" /Encrypt 5 0 R ", after].concat()
}

/// `n` annotations of one small appearance or none, by their `entries`.
fn many_annotations(n: usize, entries: &str) -> Vec<u8> {
    let annotation = format!("<< /Subtype /Link /Rect [9 9 19 19] {entries} >> ");
    let page =
        format!("/MediaBox [0 0 612 792] /Contents 4 0 R /Annots [{}]", annotation.repeat(n));
    let appearance = stream("/Subtype /Form /BBox [0 0 1 1]", b"");
    document_from(&page, &[stream("", b""), appearance])
}

/// A Type 3 font whose glyph shows itself twice: each shown glyph fans out to the depth limit.
fn type3_fanout(n: usize) -> Vec<u8> {
    let font = b"<< /Type /Font /Subtype /Type3 /FontMatrix [0.001 0 0 0.001 0 0] \
        /CharProcs << /a 6 0 R >> /Encoding << /Differences [65 /a] >> /FirstChar 65 \
        /LastChar 65 /Widths [1000] /Resources << /Font << /F3 5 0 R >> >> >>";
    let glyph = stream("", b"1000 0 d0 0 0 500 500 re f BT /F3 1000 Tf (AA) Tj ET");
    document(
        &repeat("BT /F3 12 Tf 10 10 Td (A) Tj ET ", n),
        "<< /Font << /F3 5 0 R >> >>",
        &[font.to_vec(), glyph],
    )
}

const CLASSES: &[Class] = &[
    Class { name: "operators", make: |n| document(&repeat("1 0 0 1 0 0 cm ", n), "<< >>", &[]) },
    Class { name: "small fills", make: |n| document(&repeat("10 10 2 2 re f ", n), "<< >>", &[]) },
    Class { name: "page fills", make: |n| document(&repeat("0 0 612 792 re f ", n), "<< >>", &[]) },
    Class {
        name: "wide strokes",
        make: |n| document(&repeat("400 w 0 0 m 612 792 l S ", n), "<< >>", &[]),
    },
    Class {
        name: "fine dashes",
        make: |n| document(&repeat("[0.2 0.2] 0 d 0 0 m 612 792 l S ", n), "<< >>", &[]),
    },
    Class {
        name: "rectangle clips",
        make: |n| document(&repeat("q 0.5 0.5 611 791 re W n Q ", n), "<< >>", &[]),
    },
    Class {
        name: "mask clips",
        make: |n| {
            document(&repeat(&format!("q {}W n Q ", circle(306.0, 396.0, 300.0)), n), "<< >>", &[])
        },
    },
    Class {
        name: "nested mask clips",
        make: |n| {
            document(&repeat(&format!("q {}W n ", circle(306.0, 396.0, 300.0)), n), "<< >>", &[])
        },
    },
    Class {
        name: "large curves",
        make: |n| document(&repeat(&format!("{}f ", circle(306.0, 396.0, 1e5)), n), "<< >>", &[]),
    },
    Class {
        name: "long paths",
        make: |n| {
            document(
                &[b"0 0 m ".to_vec(), repeat("612 792 l 0 1 l ", n), b"f".to_vec()].concat(),
                "<< >>",
                &[],
            )
        },
    },
    Class {
        name: "saves",
        make: |n| document(&[repeat("q ", n), repeat("Q ", n)].concat(), "<< >>", &[]),
    },
    Class {
        name: "text",
        make: |n| with_helvetica(&repeat("BT /F1 12 Tf 10 10 Td (abcdefghij) Tj ET ", n)),
    },
    Class {
        name: "large glyphs",
        make: |n| with_helvetica(&repeat("BT /F1 700 Tf 0 0 Td (WM) Tj ET ", n)),
    },
    Class {
        name: "stroked text",
        make: |n| with_helvetica(&repeat("BT 1 Tr 30 w /F1 200 Tf 0 300 Td (Sg) Tj ET ", n)),
    },
    Class {
        name: "text clips",
        make: |n| {
            with_helvetica(&repeat(
                "q BT 7 Tr /F1 300 Tf 0 300 Td (W) Tj ET 0 0 612 792 re f Q ",
                n,
            ))
        },
    },
    Class { name: "many fonts", make: many_fonts },
    Class { name: "many annotations", make: |n| many_annotations(n, "/AP << /N 5 0 R >>") },
    Class { name: "annotations that show nothing", make: |n| many_annotations(n, "") },
    Class { name: "encrypted forms", make: encrypted_forms },
    Class { name: "type3 fanout", make: type3_fanout },
    Class {
        name: "comments",
        make: |n| document(&repeat("% just a comment, read and thrown away\n", n), "<< >>", &[]),
    },
    Class {
        name: "inline images",
        make: |n| document(&repeat("BI /W 4 /H 1 /BPC 8 /CS /G ID abcd EI ", n), "<< >>", &[]),
    },
    Class {
        name: "graphics states",
        make: |n| {
            document(
                &repeat("/G gs ", n),
                "<< /ExtGState << /G 5 0 R >> >>",
                &[b"<< /LW 3 /D [[1 2] 0] /ca 0.5 >>".to_vec()],
            )
        },
    },
    Class {
        name: "tint transforms",
        make: |n| {
            // The space selected once; each `sc` then converts through the transform.
            let content = format!("/N cs {}", "0.3 0.6 sc ".repeat(n));
            document(
                content.as_bytes(),
                "<< /ColorSpace << /N [/DeviceN [/A /B] /DeviceGray 5 0 R] >> >>",
                &[long_tint()],
            )
        },
    },
    Class { name: "tinted images", make: |n| tinted_images(n, 2) },
    Class { name: "separation images", make: |n| tinted_images(n, 1) },
    Class {
        name: "indexed colour",
        make: |n| {
            let lookup = stream("", &[7u8; 768]);
            document(
                &repeat("/C cs 3 sc ", n),
                "<< /ColorSpace << /C [/Indexed /DeviceRGB 255 5 0 R] >> >>",
                &[lookup],
            )
        },
    },
    Class {
        name: "repeated forms",
        make: |n| {
            document(
                &repeat("/X Do ", n),
                "<< /XObject << /X 5 0 R >> >>",
                &[stream("/Type /XObject /Subtype /Form /BBox [0 0 612 792]", b"0 0 100 100 re f")],
            )
        },
    },
    Class { name: "page-size groups", make: |n| transparent(&repeat("/G Do ", n), "0 0 1 1 re f") },
    Class {
        name: "blended fills",
        make: |n| nested_groups(0, &repeat("/L gs 0 0 40 40 re f ", n)),
    },
    Class {
        // Every backdrop is read through all ten.
        name: "blends under nested groups",
        make: |n| nested_groups(10, &repeat("/M gs 0 0 40 40 re f ", n)),
    },
    Class {
        name: "a soft mask drawn for every shape",
        make: |n| {
            transparent(
                &repeat("q 0 0 400 400 re W n /S gs 0 0 9 9 re f Q ", n),
                "1 g 0 0 9 9 re f",
            )
        },
    },
    Class { name: "fills that knock out", make: |n| knocked_out(&repeat("0 0 300 300 re f ", n)) },
    Class {
        name: "soft masks among fills that knock out",
        make: |n| knocked_out(&repeat("q 0 0 400 400 re W n /S gs 0 0 9 9 re f Q ", n)),
    },
    Class {
        name: "strokes that show no fill",
        make: |n| transparent(&repeat("/T gs 9 w 50 50 200 200 re B ", n), ""),
    },
    Class {
        name: "small strokes that show no fill",
        make: |n| transparent(&repeat("/T gs 5 5 3 3 re B ", n), ""),
    },
    Class {
        name: "form fan-out",
        make: |n| document(&repeat("/X Do ", n), "<< /XObject << /X 5 0 R >> >>", &fan_out(14)),
    },
    Class {
        name: "images drawn small",
        make: |n| {
            let pixels: Vec<u8> =
                (0..256 * 256 * 3).map(|i| u8::try_from(i % 251).unwrap_or(0)).collect();
            document(
                &repeat("q 100 0 0 100 50 50 cm /I Do Q ", n),
                "<< /XObject << /I 5 0 R >> >>",
                &[stream(
                    "/Subtype /Image /Width 256 /Height 256 /BitsPerComponent 8 /ColorSpace /DeviceRGB",
                    &pixels,
                )],
            )
        },
    },
    Class {
        name: "images drawn large",
        make: |n| {
            document(
                &repeat("q 612 0 0 792 0 0 cm /I Do Q ", n),
                "<< /XObject << /I 5 0 R >> >>",
                &[stream(
                    "/Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                    &[0, 90, 180, 255],
                )],
            )
        },
    },
    Class {
        name: "huge empty images",
        make: |n| {
            document(
                &repeat("q 64 0 0 64 50 50 cm /I Do Q ", n),
                "<< /XObject << /I 5 0 R >> >>",
                &[stream(
                    "/Subtype /Image /Width 4096 /Height 4096 /BitsPerComponent 1 /ColorSpace /DeviceGray",
                    b"",
                )],
            )
        },
    },
    Class {
        name: "cmyk images",
        make: |n| image_class(n, "/BitsPerComponent 8 /ColorSpace /DeviceCMYK", 4),
    },
    Class {
        name: "16-bit images",
        make: |n| image_class(n, "/BitsPerComponent 16 /ColorSpace /DeviceRGB", 6),
    },
    Class {
        name: "devicen keyed images",
        make: |n| {
            let names: String =
                (0..32).flat_map(|i| ["/C".to_owned(), i.to_string(), " ".to_owned()]).collect();
            let key: String = (0..32).map(|_| "0 9 ").collect();
            let dict = format!(
                "/BitsPerComponent 8 /ColorSpace [/DeviceN [{names}] /DeviceGray 6 0 R] /Mask [{key}]"
            );
            image_class(n, &dict, 32)
        },
    },
    Class {
        name: "matted images",
        make: |n| image_class(n, "/BitsPerComponent 8 /ColorSpace /DeviceCMYK /SMask 6 0 R", 4),
    },
    Class {
        name: "inline jpegs",
        make: |n| {
            let mut unit =
                b"q 64 0 0 64 50 50 cm BI /W 64 /H 64 /BPC 8 /CS /G /F /DCT ID ".to_vec();
            unit.extend_from_slice(MASK_JPEG);
            unit.extend_from_slice(b" EI Q ");
            document(&unit.repeat(n), "<< >>", &[])
        },
    },
    Class {
        name: "jpeg scans",
        make: |n| {
            let jpeg = repeated_scans(n);
            document(
                b"q 62 0 0 35 0 0 cm /I Do Q",
                "<< /XObject << /I 5 0 R >> >>",
                &[stream(
                    "/Subtype /Image /Width 500 /Height 282 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /DCTDecode",
                    &jpeg,
                )],
            )
        },
    },
    Class {
        name: "jpegs failing late",
        make: |n| {
            // Inline, so never cached: repeated scans, then a Huffman table of no class.
            let mut jpeg = repeated_scans(40);
            jpeg.truncate(jpeg.len() - 2);
            jpeg.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x13, 0x20]);
            jpeg.extend_from_slice(&[0; 16]);
            jpeg.extend_from_slice(&[0xFF, 0xD9]);
            let mut unit =
                b"q 62 0 0 35 0 0 cm BI /W 500 /H 282 /BPC 8 /CS /RGB /F /DCT ID ".to_vec();
            unit.extend_from_slice(&jpeg);
            unit.extend_from_slice(b" EI Q ");
            document(&unit.repeat(n), "<< >>", &[])
        },
    },
    Class {
        name: "huffman tables",
        make: |n| {
            // The mask JPEG with n segments of 3855 empty Huffman tables each before its frame.
            let mut jpeg = MASK_JPEG.get(..2).unwrap_or_default().to_vec();
            for _ in 0..n {
                jpeg.extend_from_slice(&[0xFF, 0xC4, 0xFF, 0xFF]);
                for t in 0..3855u32 {
                    jpeg.push(u8::try_from(t % 2 * 16).unwrap_or(0));
                    jpeg.extend_from_slice(&[0; 16]);
                }
            }
            jpeg.extend_from_slice(MASK_JPEG.get(2..).unwrap_or_default());
            let mut unit = b"q 64 0 0 64 0 0 cm BI /W 64 /H 64 /BPC 8 /CS /G /F /DCT ID ".to_vec();
            unit.extend_from_slice(&jpeg);
            unit.extend_from_slice(b" EI Q");
            document(&unit, "<< >>", &[])
        },
    },
    Class {
        name: "jpegs drawn small",
        make: |n| {
            // Each its own object, so none is a cached decode: an eighth-scale decode each.
            let names: String = (0..n)
                .flat_map(|i| ["/I".to_owned(), i.to_string(), format!(" {} 0 R ", 5 + i)])
                .collect();
            let content: String = (0..n)
                .flat_map(|i| {
                    ["q 62 0 0 35 0 0 cm /I".to_owned(), i.to_string(), " Do Q ".to_owned()]
                })
                .collect();
            let objects: Vec<Vec<u8>> = (0..n)
                .map(|_| {
                    stream(
                        "/Subtype /Image /Width 500 /Height 282 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /DCTDecode",
                        PHOTO_JPEG,
                    )
                })
                .collect();
            document(content.as_bytes(), &format!("<< /XObject << {names}>> >>"), &objects)
        },
    },
    Class {
        name: "axial shadings",
        make: |n| shaded("/S0 sh ", n, gradient("/ShadingType 2 /Coords [0 0 612 792]")),
    },
    Class {
        name: "radial shadings",
        make: |n| shaded("/S0 sh ", n, gradient("/ShadingType 3 /Coords [300 400 10 350 400 300]")),
    },
    Class {
        name: "function shadings",
        make: |n| {
            let shading = b"<< /ShadingType 1 /Matrix [612 0 0 792 0 0] /ColorSpace /DeviceGray /Function 6 0 R >>";
            shaded("/S0 sh ", n, shading.to_vec())
        },
    },
    Class { name: "shadings read", make: many_shadings },
    Class {
        name: "tiny triangles",
        make: |n| {
            let vertex = [0, 9, 9, 255, 0, 0, 0, 9, 9, 0, 255, 0, 0, 10, 10, 0, 0, 255];
            shaded(IN_CORNER, 1, mesh("/ShadingType 4", &vertex, n))
        },
    },
    Class {
        name: "tall thin triangles",
        make: |n| {
            let vertex = [0, 9, 0, 255, 0, 0, 0, 9, 255, 0, 255, 0, 0, 10, 0, 0, 0, 255];
            shaded(IN_CORNER, 1, mesh("/ShadingType 4", &vertex, n))
        },
    },
    Class {
        name: "large triangles",
        make: |n| {
            let vertex = [0, 0, 0, 255, 0, 0, 0, 255, 255, 0, 255, 0, 0, 255, 0, 0, 0, 255];
            shaded(IN_CORNER, 1, mesh("/ShadingType 4", &vertex, n))
        },
    },
    Class {
        name: "lattices",
        make: |n| {
            let rows = [0, 0, 255, 0, 0, 9, 0, 0, 255, 0, 0, 9, 0, 255, 0, 9, 9, 0, 0, 255];
            shaded(IN_CORNER, 1, mesh("/ShadingType 5 /VerticesPerRow 2", &rows, n))
        },
    },
    Class {
        name: "tiny patches",
        make: |n| shaded(IN_CORNER, 1, mesh("/ShadingType 6", &patch(1), n)),
    },
    Class {
        name: "large patches",
        make: |n| shaded(IN_CORNER, 1, mesh("/ShadingType 6", &patch(255), n)),
    },
    Class {
        name: "meshes in tiny fills",
        make: |n| {
            let mesh = mesh("/ShadingType 6", &patch(255), 4);
            shaded("/Pattern cs /P0 scn 10 10 2 2 re f ", n, mesh)
        },
    },
    Class {
        name: "tinted meshes",
        make: |n| {
            let vertex = [0, 9, 9, 200, 100].repeat(n);
            let shading = stream(
                "/ShadingType 4 /ColorSpace [/DeviceN [/A /B] /DeviceGray 6 0 R] /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 100 0 100 0 1 0 1]",
                &vertex,
            );
            shaded(IN_CORNER, 1, shading)
        },
    },
    Class { name: "tiled fills", make: |n| tiled(n, "0 0 100 100 re f ", (10, 10), 10.0) },
    Class { name: "tiny cells", make: |n| tiled(n, "0 0 100 100 re f ", (1, 1), 1.0) },
    Class { name: "overlapping cells", make: |n| tiled(n, "0 0 100 100 re f ", (90, 90), 0.5) },
    Class {
        name: "cells beside the shape",
        make: |n| tiled(n, "0 0 10 700 re f ", (10, 700), 0.001),
    },
    Class {
        name: "cells larger than the shape",
        make: |n| tiled(n, "9 9 2 2 re f ", (90, 90), 90.0),
    },
    Class {
        name: "inline fax images",
        make: |n| {
            // 512 rows of 4096 white pixels from 64 bytes, every bit a row like the one above.
            let mut unit = b"q 9 0 0 9 10 10 cm BI /W 4096 /H 512 /BPC 1 /CS /G /F /CCF /DP << /K -1 /Columns 4096 >> ID ".to_vec();
            unit.extend_from_slice(&[0xFF; 64]);
            unit.extend_from_slice(b" EI Q ");
            document(&unit.repeat(n), "<< >>", &[])
        },
    },
    Class {
        name: "inline images drawn",
        make: |n| {
            let mut unit = b"q 20 0 0 20 10 10 cm BI /W 8 /H 8 /BPC 8 /CS /RGB ID ".to_vec();
            unit.extend((0..192).map(|i| u8::try_from(i * 7 % 256).unwrap_or(0)));
            unit.extend_from_slice(b" EI Q ");
            document(&unit.repeat(n), "<< >>", &[])
        },
    },
];

/// Graphics states to multiply, to make a soft light, to be faint, and to paint through object 5's brightness.
const STATES: &str = "/ExtGState << /M << /BM /Multiply >> /L << /BM /SoftLight >> /T << /ca 0.1 /CA 0.1 >> /S << /SMask << /S /Luminosity /G 5 0 R /BC [0.5] >> >> >>";

/// A page of `content` with [`STATES`] and an isolated page-size group `/G` that paints `inner`.
fn transparent(content: &[u8], inner: &str) -> Vec<u8> {
    let group =
        "/Subtype /Form /BBox [0 0 612 792] /Group << /S /Transparency /I true /CS /DeviceGray >>";
    let resources = format!("<< {STATES} /XObject << /G 5 0 R >> >>");
    document(content, &resources, &[stream(group, inner.as_bytes())])
}

/// A page that draws `content` in a knockout group, which never hides what is beneath it, inside
/// `depth` faintly painted groups that are not isolated, all in one that is: nothing blends with
/// the page, which would be drawn twice. They are small, so that `content` spends the budget.
fn nested_groups(depth: usize, content: &[u8]) -> Vec<u8> {
    let form = |i: usize, attributes: &str| {
        format!(
            "/Subtype /Form /BBox [0 0 40 40] /Group << /S /Transparency {attributes} >> /Resources << {STATES} /XObject << /X {} 0 R >> >>",
            6 + i
        )
    };
    let mut objects = vec![stream(&form(0, "/I true"), b"/X Do")];
    for i in 1..=depth {
        objects.push(stream(&form(i, ""), b"/T gs 0 0 40 40 re f /X Do"));
    }
    objects.push(stream(&form(depth + 1, "/K true"), content));
    document(b"/X Do", "<< /XObject << /X 5 0 R >> >>", &objects)
}

#[test]
fn a_backdrop_is_charged_by_the_layers_it_is_read_through() {
    let options = Options::default();
    // What a hundred fills more cost, whatever the groups around them do.
    let fills = |depth: usize| {
        let work =
            |n| render(&nested_groups(depth, &repeat("/M gs 0 0 40 40 re f ", n)), &options).work;
        work(101) - work(1)
    };
    let (one, eleven) = (fills(0), fills(10));
    assert!(eleven > 3 * one, "{one} units through one layer, {eleven} through eleven");
}

/// A page that draws `content` in a knockout group, with [`STATES`].
fn knocked_out(content: &[u8]) -> Vec<u8> {
    let mask = "/Subtype /Form /BBox [0 0 612 792] /Group << /S /Transparency /CS /DeviceGray >>";
    let group = format!(
        "/Subtype /Form /BBox [0 0 612 792] /Group << /S /Transparency /K true >> /Resources << {STATES} >>"
    );
    let objects = [stream(mask, b"1 g 0 0 9 9 re f"), stream(&group, content)];
    document(b"/X Do", "<< /XObject << /X 6 0 R >> >>", &objects)
}

/// A type 4 tint transform of 600 operators: two inputs (or one) to one grey output.
fn long_tint() -> Vec<u8> {
    let program = format!("{{ dup pop {} }}", "0.999 mul ".repeat(300));
    stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1]", program.as_bytes())
}

/// 64 × 64 images in a `DeviceN` space of `colorants` (1 or 2) whose tint transform is
/// [`long_tint`], drawn `n` times: with two colorants each sample is converted through the
/// transform; with one, each of 256 table entries is.
fn tinted_images(n: usize, colorants: usize) -> Vec<u8> {
    let names = if colorants == 1 { "/A" } else { "/A /B" };
    let pixels: Vec<u8> =
        (0..64 * 64 * colorants).map(|i| u8::try_from(i % 251).unwrap_or(0)).collect();
    let image = stream(
        &format!(
            "/Subtype /Image /Width 64 /Height 64 /BitsPerComponent 8 /ColorSpace [/DeviceN [{names}] /DeviceGray 6 0 R]"
        ),
        &pixels,
    );
    let tint = if colorants == 1 {
        let program = format!("{{ dup pop {} }}", "0.999 mul ".repeat(300));
        stream("/FunctionType 4 /Domain [0 1] /Range [0 1]", program.as_bytes())
    } else {
        long_tint()
    };
    document(
        &repeat("q 64 0 0 64 50 50 cm /I Do Q ", n),
        "<< /XObject << /I 5 0 R >> >>",
        &[image, tint],
    )
}

fn image_class(n: usize, dict: &str, bytes_per_sample: usize) -> Vec<u8> {
    let pixels: Vec<u8> =
        (0..64 * 64 * bytes_per_sample).map(|i| u8::try_from(i % 249).unwrap_or(0)).collect();
    let smask = stream(
        "/Subtype /Image /Width 64 /Height 64 /BitsPerComponent 8 /ColorSpace /DeviceGray /Matte [0 0 0 0] /FunctionType 2 /Domain [0 1] /N 1",
        &[200u8; 64 * 64],
    );
    document(
        &repeat("q 64 0 0 64 50 50 cm /I Do Q ", n),
        "<< /XObject << /I 5 0 R >> >>",
        &[stream(&format!("/Subtype /Image /Width 64 /Height 64 {dict}"), &pixels), smask],
    )
}

static MASK_JPEG: &[u8] = include_bytes!("../../../corpus/raster/jpeg/mask.jpg");
static PHOTO_JPEG: &[u8] = include_bytes!("../../../corpus/raster/jpeg/baseline.jpg");
static PROGRESSIVE_JPEG: &[u8] = include_bytes!("../../../corpus/raster/jpeg/progressive.jpg");

/// A page painting /S0 with `sh` (`content`, `n` times); object 6 is [`long_tint`].
fn shaded(content: &str, n: usize, shading: Vec<u8>) -> Vec<u8> {
    document(
        &repeat(content, n),
        "<< /Shading << /S0 5 0 R >> /Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >> >>",
        &[shading, long_tint()],
    )
}

/// Red to blue, over the whole page and past it.
fn gradient(place: &str) -> Vec<u8> {
    format!("<< {place} /ColorSpace /DeviceRGB /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>").into_bytes()
}

/// Paints /S0 through a clip of 100 points a side, which the meshes fill: their tile is then a
/// small part of the budget, and the mesh itself spends the rest.
const IN_CORNER: &str = "q 0 0 100 100 re W n /S0 sh Q ";

/// A mesh over 100 points a side: 8-bit flags, coordinates and colours, `record` repeated `n` times.
fn mesh(kind: &str, record: &[u8], n: usize) -> Vec<u8> {
    stream(
        &format!(
            "{kind} /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 100 0 100 0 1 0 1 0 1]"
        ),
        &record.repeat(n),
    )
}

/// A Coons patch's record, `side` (of 255) across.
fn patch(side: u8) -> Vec<u8> {
    let (a, b) = (side / 3, side / 3 * 2);
    let mut out = vec![0];
    out.extend_from_slice(&[0, 0, 0, a, 0, b, 0, side, a, side, b, side]);
    out.extend_from_slice(&[side, side, side, b, side, a, side, 0, b, 0, a, 0]);
    out.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0]);
    out
}

/// `n` shadings, each its own object, each painted once into a tiny clip: what reading one costs.
fn many_shadings(n: usize) -> Vec<u8> {
    let names: String =
        (0..n).flat_map(|i| ["/S".to_owned(), i.to_string(), format!(" {} 0 R ", 5 + i)]).collect();
    let paint: String =
        (0..n).flat_map(|i| ["/S".to_owned(), i.to_string(), " sh ".to_owned()]).collect();
    let objects = vec![gradient("/ShadingType 2 /Coords [0 0 612 0]"); n];
    document(
        format!("0 0 1 1 re W n {paint}").as_bytes(),
        &format!("<< /Shading << {names}>> >>"),
        &objects,
    )
}

/// Fills `shape` `n` times with a pattern of cells `side` points across, `step` apart, selecting
/// it each time so that its cell is drawn again.
fn tiled(n: usize, shape: &str, (wide, high): (u32, u32), step: f64) -> Vec<u8> {
    let cell = stream(
        &format!(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 {wide} {high}] /XStep {step} /YStep {step} /Resources << >>"
        ),
        b"1 0 0 rg 0 0 1 1 re f",
    );
    document(
        &repeat(&format!("/Pattern cs /P0 scn {shape}"), n),
        "<< /Pattern << /P0 5 0 R >> >>",
        &[cell],
    )
}

/// The progressive photo with its first scan repeated `n` more times.
#[expect(clippy::indexing_slicing, reason = "a test helper over a known fixture")]
fn repeated_scans(n: usize) -> Vec<u8> {
    let p = PROGRESSIVE_JPEG;
    let start = (2..p.len() - 1).find(|&i| p[i] == 0xFF && p[i + 1] == 0xDA).unwrap_or(0);
    let header = usize::from(u16::from_be_bytes([p[start + 2], p[start + 3]]));
    let mut end = start + 2 + header;
    while !(p[end] == 0xFF && p[end + 1] != 0 && !(0xD0..=0xD7).contains(&p[end + 1])) {
        end += 1;
    }
    let mut out = p[..end].to_vec();
    for _ in 0..n {
        out.extend_from_slice(&p[start..end]);
    }
    out.extend_from_slice(&p[end..]);
    out
}

fn timed(bytes: &[u8], options: &Options) -> (Duration, Rendered) {
    let start = on_cpu();
    let r = render(bytes, options);
    (on_cpu().saturating_sub(start), r)
}

/// Grows `n` until the class spends `budget` (or the document reaches 4 MiB); returns the
/// document and its time per budget unit spent.
fn rate(class: &Class, options: &Options) -> (f64, bool, usize, u64) {
    let mut n = 1usize;
    loop {
        let bytes = (class.make)(n);
        let (took, r) = timed(&bytes, options);
        let exhausted = r.features.contains(Feature::Exhausted);
        if exhausted || bytes.len() >= 4 << 20 {
            let units = r.work.max(1);
            let mut best = took;
            for _ in 0..2 {
                best = best.min(timed(&bytes, options).0);
            }
            let per_unit =
                best.as_secs_f64() * 1e9 / f64::from(u32::try_from(units).unwrap_or(u32::MAX));
            return (per_unit, exhausted, bytes.len(), units);
        }
        n *= 2;
    }
}

/// How many times what a unit costs in the middle class it may cost in the dearest: three times is usual. Not
/// measured by the cheapest, as it was: when white paper became quick to lay out, that one's cost fell to a
/// quarter, and classes that had become cheaper themselves looked dear beside it (2026-12-27).
const MOST: f64 = 6.0;
/// Times a class that seems to pass that is measured again, if it passes it by less than noise
/// could make it (three times has been seen).
const REMEASURED: usize = 4;
const NOISE: f64 = 4.0;

/// What a unit costs in the middle one of `rates`.
fn middle(rates: &[(&str, f64, bool)]) -> f64 {
    let mut costs: Vec<f64> = rates.iter().map(|r| r.1).collect();
    costs.sort_by(f64::total_cmp);
    costs.get(costs.len() / 2).copied().unwrap_or(f64::NAN)
}

#[test]
fn every_class_spends_its_budget_at_a_similar_rate() {
    let options = Options { budget: 1 << 20, budget_per_pixel: 0, ..Options::default() };
    let mut rates = Vec::new();
    for class in CLASSES {
        let (per_unit, exhausted, len, units) = rate(class, &options);
        #[expect(clippy::print_stderr, reason = "the measurements, shown with --no-capture")]
        {
            eprintln!(
                "{:20} {per_unit:8.2} ns/unit  {units:>9} units  exhausted {exhausted:5}  {len} B",
                class.name
            );
        }
        rates.push((class.name, per_unit, exhausted));
    }
    // A class that looks dear is measured again before it is blamed: what it costs, it costs every
    // time, while a neighbour crowding the processor's caches made one three times as dear once.
    let mut dear = Vec::new();
    for (class, rate) in CLASSES.iter().zip(&rates) {
        let mut per_unit = rate.1;
        for _ in 0..REMEASURED {
            let times = per_unit / middle(&rates);
            if !(MOST..MOST * NOISE).contains(&times) {
                break;
            }
            per_unit = per_unit.min(self::rate(class, &options).0);
        }
        let times = per_unit / middle(&rates);
        if times >= MOST {
            let name = class.name;
            dear.push(format!(
                "{name}: a budget unit costs {per_unit:.1} ns, {times:.1}x the middle"
            ));
        }
    }
    assert!(dear.is_empty(), "{}", dear.join("\n"));
}
