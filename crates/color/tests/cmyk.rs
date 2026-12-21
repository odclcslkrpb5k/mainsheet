//! CMYK as `PDFium` shows it: colours `PDFium` itself rendered (the oracle image's `PDFium`,
//! chromium/8149, at 72 dpi, M5 stage 3's colour probe, 2026-12-21), and the table's grid points.

use mainsheet_color::{cmyk_bytes_to_rgb, cmyk_to_rgb};

/// A CMYK colour and the pixel `PDFium` drew for it.
type Case = ((f64, f64, f64, f64), [u8; 3]);

#[test]
fn cmyk_matches_what_pdfium_rendered() {
    // (c, m, y, k) and PDFium's pixel.
    let cases: [Case; 13] = [
        ((1.0, 0.0, 0.0, 0.0), [0, 174, 239]),
        ((0.0, 1.0, 0.0, 0.0), [237, 2, 140]),
        ((0.0, 0.0, 1.0, 0.0), [255, 241, 1]),
        ((0.0, 0.0, 0.0, 1.0), [35, 31, 32]),
        ((0.5, 0.5, 0.5, 0.0), [142, 128, 124]),
        ((0.2, 0.3, 0.4, 0.5), [119, 103, 88]),
        ((1.0, 1.0, 0.0, 0.0), [46, 48, 146]),
        ((0.0, 0.5, 1.0, 0.0), [247, 147, 29]),
        ((1.0, 1.0, 1.0, 1.0), [0, 0, 0]),
        // A Separation's tint through a type 2 function into DeviceCMYK.
        ((0.0, 0.125, 0.25, 0.0), [254, 224, 191]),
        ((0.0, 0.25, 0.5, 0.0), [253, 198, 137]),
        ((0.0, 0.0, 0.0, 0.0), [255, 255, 255]),
        ((0.2, 0.4, 0.3, 0.0), [203, 158, 158]),
    ];
    for ((c, m, y, k), want) in cases {
        assert_eq!(cmyk_to_rgb(c, m, y, k), want, "cmyk {c} {m} {y} {k}");
    }
}

#[test]
fn grid_points_are_the_table_and_out_of_range_is_clamped() {
    // A grid point (a multiple of 255/8 that rounds onto it) is the table's entry itself:
    // paper white and the darkest corner.
    assert_eq!(cmyk_bytes_to_rgb(0, 0, 0, 0), [255, 255, 255]);
    assert_eq!(cmyk_bytes_to_rgb(255, 255, 255, 255), [0, 0, 0]);
    assert_eq!(cmyk_to_rgb(-1.0, 2.0, f64::NAN, f64::INFINITY), cmyk_to_rgb(0.0, 1.0, 0.0, 1.0));
}

#[test]
fn every_byte_input_converts_without_panicking() {
    // All 2^32 inputs is too many; every value of each ink against the corners of the others.
    for v in 0..=255u8 {
        for other in [0u8, 128, 255] {
            std::hint::black_box(cmyk_bytes_to_rgb(v, other, other, other));
            std::hint::black_box(cmyk_bytes_to_rgb(other, v, other, other));
            std::hint::black_box(cmyk_bytes_to_rgb(other, other, v, other));
            std::hint::black_box(cmyk_bytes_to_rgb(other, other, other, v));
        }
    }
}
