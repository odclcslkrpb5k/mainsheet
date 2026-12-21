//! The CIE-based spaces as `PDFium` draws them: the colour probe's Lab and `CalRGB` patches, whose
//! colours `PDFium` drew (M5 stage 3, 2026-12-21), and the white point's test.

use mainsheet_color::cie::{CalRgb, lab_to_rgb, white_point};

/// Components in 0..=1 as bytes, as `PDFium` rounds a fill colour (`roundf(v · 255)`).
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a rounded value within 0..=255: `as` truncates nothing"
)]
fn bytes(rgb: [f32; 3]) -> [u8; 3] {
    rgb.map(|v| {
        let scaled = (v * 255.0).round();
        u8::try_from(scaled as i32).unwrap_or(0)
    })
}

#[test]
fn lab_matches_what_pdfium_drew() {
    // The white point does not change PDFium's result (D65 and D50 drew the same).
    let cases: [([f32; 3], [u8; 3]); 6] = [
        ([50.0, 0.0, 0.0], [120, 118, 119]),
        ([50.0, 60.0, 0.0], [208, 63, 121]),
        ([70.0, -40.0, 40.0], [119, 188, 95]),
        ([30.0, 20.0, -50.0], [32, 64, 149]),
        ([90.0, 0.0, 0.0], [229, 226, 227]),
        ([50.0, -128.0, 127.0], [0, 152, 0]),
    ];
    for ([l, a, b], want) in cases {
        assert_eq!(bytes(lab_to_rgb(l, a, b)), want, "Lab {l} {a} {b}");
    }
}

#[test]
fn cal_rgb_matches_what_pdfium_drew() {
    let d65 = [0.9505, 1.0, 1.089];
    let srgbish = CalRgb {
        white: d65,
        gamma: Some([2.2, 2.2, 2.2]),
        matrix: Some([0.4124, 0.2126, 0.0193, 0.3576, 0.7152, 0.1192, 0.1805, 0.0722, 0.9505]),
    };
    assert_eq!(bytes(srgbish.to_rgb([0.5, 0.5, 0.5])), [128, 128, 128]);
    assert_eq!(bytes(srgbish.to_rgb([1.0, 0.0, 0.0])), [255, 0, 0]);
    assert_eq!(bytes(srgbish.to_rgb([0.2, 0.6, 0.9])), [47, 155, 230]);
    // No gamma and no matrix: the components are XYZ.
    let linear = CalRgb { white: d65, gamma: None, matrix: None };
    assert_eq!(bytes(linear.to_rgb([0.5, 0.5, 0.5])), [204, 183, 180]);
    assert_eq!(bytes(linear.to_rgb([0.2, 0.6, 0.9])), [0, 251, 236]);
}

#[test]
fn a_white_point_needs_y_one_and_x_and_z_above_zero() {
    assert_eq!(white_point(&[0.9505, 1.0, 1.089]), Some([0.9505, 1.0, 1.089]));
    assert_eq!(white_point(&[0.9505, 0.9, 1.089]), None);
    assert_eq!(white_point(&[0.0, 1.0, 1.089]), None);
    assert_eq!(white_point(&[0.9505, 1.0]), None);
}
