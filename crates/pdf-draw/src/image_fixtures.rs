//! The image fixtures (corpus/raster/images-*.pdf): sampled images at every bit depth, with
//! decode arrays, palettes and CMYK; every kind of mask; placed through rotations, skews,
//! mirrors and fractional positions, drawn larger and smaller than their samples; and inline.
//! Image data is written in hexadecimal (`/ASCIIHexDecode`), so the fixtures stay text.

use crate::fixtures::{Fixture, put, stream};

/// `data` as `/ASCIIHexDecode` text, ending with its end-of-data marker.
fn hex(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().saturating_mul(2).saturating_add(1));
    for (i, b) in data.iter().enumerate() {
        if i > 0 && i % 32 == 0 {
            out.push('\n');
        }
        put(&mut out, format_args!("{b:02x}"));
    }
    out.push('>');
    out
}

/// An image `XObject` with hex data and the dictionary entries `dict`.
fn image(width: u32, height: u32, dict: &str, data: &[u8]) -> String {
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {width} /Height {height} /Filter /ASCIIHexDecode {dict}"
        ),
        &hex(data),
    )
}

/// Packs samples of `bits` bits (1, 2 or 4) into rows of `per_row` samples, each row padded
/// to a byte.
fn pack(samples: &[u8], per_row: usize, bits: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for row in samples.chunks(per_row) {
        let mut acc = 0u32;
        let mut used = 0u32;
        for &s in row {
            acc = (acc << bits) | u32::from(s);
            used += bits;
            if used == 8 {
                out.push(u8::try_from(acc).unwrap_or(0));
                (acc, used) = (0, 0);
            }
        }
        if used > 0 {
            out.push(u8::try_from(acc << (8 - used)).unwrap_or(0));
        }
    }
    out
}

/// Draws `XObject` `name` at `(x, y)`, `w` × `h` points.
fn place(name: &str, x: f64, y: f64, w: f64, h: f64) -> String {
    format!("q {w} 0 0 {h} {x} {y} cm /{name} Do Q\n")
}

/// Resources naming images `/I5`, `/I6`, ... for objects 5, 6, ... (and anything in `more`).
fn resources(count: u32, more: &str) -> String {
    let mut names = String::new();
    for n in 5..5 + count {
        put(&mut names, format_args!("/I{n} {n} 0 R "));
    }
    format!("/Resources << /XObject << {names}>> {more} >>")
}

/// A background of grey and yellow stripes, so that transparency shows.
fn stripes(w: u32, h: u32) -> String {
    let mut c = String::from("0.8 g 0 0 ");
    put(&mut c, format_args!("{w} {h} re f 1 1 0 rg\n"));
    let mut x = 0;
    while x < w {
        put(&mut c, format_args!("{x} 0 6 {h} re "));
        x += 12;
    }
    c.push_str("f\n");
    c
}

pub(crate) fn image_fixtures(v: &mut Vec<Fixture>) {
    depths(v);
    masks(v);
    transforms(v);
    inline(v);
    jpegs(v);
}

/// The JPEG fixtures' inputs (corpus/raster/jpeg/, made by libjpeg-turbo's cjpeg and jpegtran
/// from a downscaled crop of fixtures/photo-bacon.jpg in paranoid-codecs; see
/// corpus/raster/jpeg/PROVENANCE).
static BASELINE: &[u8] = include_bytes!("../../../corpus/raster/jpeg/baseline.jpg");
static PROGRESSIVE: &[u8] = include_bytes!("../../../corpus/raster/jpeg/progressive.jpg");
static GREY: &[u8] = include_bytes!("../../../corpus/raster/jpeg/grey.jpg");
static FULL_CHROMA: &[u8] = include_bytes!("../../../corpus/raster/jpeg/444.jpg");
static RGB: &[u8] = include_bytes!("../../../corpus/raster/jpeg/rgb.jpg");
static RESTART: &[u8] = include_bytes!("../../../corpus/raster/jpeg/restart.jpg");
static TRUNCATED: &[u8] = include_bytes!("../../../corpus/raster/jpeg/truncated.jpg");
static MASK: &[u8] = include_bytes!("../../../corpus/raster/jpeg/mask.jpg");

/// A JPEG image `XObject`: hex text, then `DCTDecode` (a filter chain, which also tests
/// decoding everything before the JPEG codec).
fn jpeg(width: u32, height: u32, dict: &str, data: &[u8]) -> String {
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {width} /Height {height} /BitsPerComponent 8 /Filter [/ASCIIHexDecode /DCTDecode] {dict}"
        ),
        &hex(data),
    )
}

/// JPEGs of every kind: baseline, progressive, greyscale, full chroma, RGB without a
/// transform, restart markers, `/ColorTransform 0` on YCbCr data, with a JPEG soft mask, inverted by a decode array,
/// drawn small and rotated, and inline. Each is drawn at half its size, so 72 dpi decodes at a
/// reduced DCT scale and 150 and 300 dpi at full scale.
fn jpegs(v: &mut Vec<Fixture>) {
    let rgb = "/ColorSpace /DeviceRGB";
    let objects = vec![
        jpeg(500, 282, rgb, BASELINE),
        jpeg(500, 282, rgb, PROGRESSIVE),
        jpeg(500, 282, "/ColorSpace /DeviceGray", GREY),
        jpeg(500, 282, rgb, FULL_CHROMA),
        jpeg(500, 282, rgb, RGB),
        jpeg(500, 282, rgb, RESTART),
        jpeg(500, 282, &format!("{rgb} /DecodeParms [null << /ColorTransform 0 >>]"), BASELINE),
        jpeg(500, 282, &format!("{rgb} /SMask 14 0 R"), BASELINE),
        jpeg(500, 282, &format!("{rgb} /Decode [1 0 1 0 1 0]"), BASELINE),
        jpeg(64, 64, "/ColorSpace /DeviceGray", MASK),
    ];
    let mut c = stripes(540, 860);
    for (i, n) in (5..14).enumerate() {
        let (col, row) = (i % 2, i / 2);
        let x = 15.0 + 260.0 * f64::from(u32::try_from(col).unwrap_or(0));
        let y = 705.0 - 150.0 * f64::from(u32::try_from(row).unwrap_or(0));
        c.push_str(&place(&format!("I{n}"), x, y, 250.0, 141.0));
    }
    // Drawn small (an eighth-scale decode at 72 dpi), and rotated.
    c.push_str(&place("I5", 290.0, 90.0, 62.0, 35.0));
    c.push_str("q 1 0 0 1 380 20 cm 0.94 0.34 -0.34 0.94 0 0 cm 140 0 0 79 0 0 cm /I5 Do Q\n");
    // Inline: the small mask JPEG, and the photo with an abbreviated filter chain.
    c.push_str("q 60 0 0 60 290 10 cm BI /W 64 /H 64 /BPC 8 /CS /G /F [/AHx /DCT] ID ");
    c.push_str(&hex(MASK));
    c.push_str(" EI Q\n");
    v.push(Fixture {
        name: "images-jpeg.pdf",
        page: format!("/MediaBox [0 0 540 860] {}", resources(9, "")),
        content: c,
        objects,
    });
    // Truncated: drawn as far as its data goes. A damaged page is not judged, so it has a page
    // of its own, to be looked at.
    v.push(Fixture {
        name: "images-jpeg-truncated.pdf",
        page: format!("/MediaBox [0 0 270 160] {}", resources(1, "")),
        content: place("I5", 10.0, 10.0, 250.0, 141.0),
        objects: vec![jpeg(500, 282, rgb, TRUNCATED)],
    });
}

/// Every bit depth, decode arrays, palettes and CMYK, each drawn much larger than its samples.
fn depths(v: &mut Vec<Fixture>) {
    let gradient: Vec<u8> = (0..16).map(|i| u8::try_from(i * 17).unwrap_or(0)).collect();
    let rgb: Vec<u8> = vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0, 0, 255, 255, 255, 0, 255];
    let checker: Vec<u8> = (0..64).map(|i| u8::from((i / 8 + i % 8) % 2 == 0)).collect();
    let nibbles: Vec<u8> = (0..16).collect();
    let deep: Vec<u8> = vec![
        0xff, 0xff, 0x80, 0x00, 0x00, 0x00, // orange-ish
        0x00, 0x00, 0x40, 0x00, 0xff, 0xff, // blue
        0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, // grey-blue
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, // white
    ];
    let indices: Vec<u8> = (0..16).map(|i| u8::try_from((i / 4 + i) % 4).unwrap_or(0)).collect();
    let cmyk: Vec<u8> = vec![255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 200];
    let twobit: Vec<u8> = (0..15).map(|i| u8::try_from(i % 4).unwrap_or(0)).collect();
    let objects = vec![
        image(4, 4, "/ColorSpace /DeviceGray /BitsPerComponent 8", &gradient),
        image(3, 2, "/ColorSpace /DeviceRGB /BitsPerComponent 8", &rgb),
        image(8, 8, "/ColorSpace /DeviceGray /BitsPerComponent 1", &pack(&checker, 8, 1)),
        image(
            4,
            4,
            "/ColorSpace /DeviceGray /BitsPerComponent 4 /Decode [1 0]",
            &pack(&nibbles, 4, 4),
        ),
        image(2, 2, "/ColorSpace /DeviceRGB /BitsPerComponent 16", &deep),
        image(
            4,
            4,
            "/ColorSpace [/Indexed /DeviceRGB 3 <ff000000ff000000ffffff00>] /BitsPerComponent 2",
            &pack(&indices, 4, 2),
        ),
        image(2, 2, "/ColorSpace /DeviceCMYK /BitsPerComponent 8", &cmyk),
        image(5, 3, "/ColorSpace /DeviceGray /BitsPerComponent 2", &pack(&twobit, 5, 2)),
        image(
            4,
            4,
            "/ColorSpace /DeviceRGB /BitsPerComponent 8 /Decode [1 0 0 1 1 0]",
            &gradient.iter().flat_map(|&g| [g, g, 255 - g]).collect::<Vec<u8>>(),
        ),
    ];
    let mut content = String::new();
    for (i, n) in (5..14).enumerate() {
        let (col, row) = (i % 3, i / 3);
        let x = 10.0 + 76.0 * f64::from(u32::try_from(col).unwrap_or(0));
        let y = 166.0 - 76.0 * f64::from(u32::try_from(row).unwrap_or(0));
        content.push_str(&place(&format!("I{n}"), x, y, 64.0, 64.0));
    }
    v.push(Fixture {
        name: "images-depth.pdf",
        page: format!("/MediaBox [0 0 240 240] {}", resources(9, "")),
        content,
        objects,
    });
}

/// Stencil masks, colour-key masks, explicit masks, soft masks with and without a matte, a
/// constant opacity, and a clip.
fn masks(v: &mut Vec<Fixture>) {
    let ring: Vec<u8> = (0..64)
        .map(|i| {
            let (x, y) = (f64::from(i % 8) - 3.5, f64::from(i / 8) - 3.5);
            u8::from((x * x + y * y).sqrt() > 2.5)
        })
        .collect();
    let colours: Vec<u8> = (0..16)
        .flat_map(|i: u8| if i.is_multiple_of(5) { [0, 0, 0] } else { [i * 16, 128, 255 - i * 16] })
        .collect();
    let fine: Vec<u8> = (0..256).map(|i| u8::from((i / 16 + i % 16) % 3 == 0)).collect();
    let ramp: Vec<u8> = (0..64).map(|i| u8::try_from((i % 8) * 36).unwrap_or(0)).collect();
    // Red pre-blended with a white matte at the ramp's opacity: c' = m + a·(c − m).
    let blended: Vec<u8> = ramp
        .iter()
        .flat_map(|&a| {
            let other = 255 - u8::try_from(u32::from(a) * 255 / 255).unwrap_or(0);
            [255, other, other]
        })
        .collect();
    let objects = vec![
        // 5, 6: stencil masks, default and inverted decode.
        image(8, 8, "/ImageMask true", &pack(&ring, 8, 1)),
        image(8, 8, "/ImageMask true /Decode [1 0]", &pack(&ring, 8, 1)),
        // 7: colour key masking out black.
        image(4, 4, "/ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask [0 0 0 0 0 0]", &colours),
        // 8: an explicit mask (object 9) finer than its image.
        image(4, 4, "/ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask 9 0 R", &colours),
        image(16, 16, "/ImageMask true", &pack(&fine, 16, 1)),
        // 10: a soft mask (object 11).
        image(4, 4, "/ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 11 0 R", &colours),
        image(8, 8, "/ColorSpace /DeviceGray /BitsPerComponent 8", &ramp),
        // 12: red pre-blended with white, its soft mask (13) carrying the matte.
        image(8, 8, "/ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 13 0 R", &blended),
        image(8, 8, "/ColorSpace /DeviceGray /BitsPerComponent 8 /Matte [1 1 1]", &ramp),
    ];
    let mut content = stripes(240, 240);
    content.push_str("1 0 0 rg\n");
    content.push_str(&place("I5", 10.0, 166.0, 64.0, 64.0));
    content.push_str("0 0 1 rg\n");
    content.push_str(&place("I6", 86.0, 166.0, 64.0, 64.0));
    content.push_str(&place("I7", 162.0, 166.0, 64.0, 64.0));
    content.push_str(&place("I8", 10.0, 90.0, 64.0, 64.0));
    content.push_str(&place("I10", 86.0, 90.0, 64.0, 64.0));
    content.push_str(&place("I12", 162.0, 90.0, 64.0, 64.0));
    // Half opacity, then a circular clip.
    content.push_str("q /Half gs ");
    content.push_str(&place("I7", 10.0, 14.0, 64.0, 64.0));
    content.push_str("Q q 118 46 m 118 63.7 103.7 78 86 78 c 68.3 78 54 63.7 54 46 c 54 28.3 68.3 14 86 14 c 103.7 14 118 28.3 118 46 c W n\n");
    content.push_str(&place("I10", 60.0, 14.0, 64.0, 64.0));
    content.push_str("Q\n");
    v.push(Fixture {
        name: "images-masks.pdf",
        page: format!(
            "/MediaBox [0 0 240 240] {}",
            resources(9, "/ExtGState << /Half << /ca 0.5 >> >>")
        ),
        content,
        objects,
    });
}

/// Rotations, a skew, mirrors, fractional placement, and drawing smaller than the samples.
fn transforms(v: &mut Vec<Fixture>) {
    let arrow: Vec<u8> = (0..64)
        .flat_map(|i| {
            let (x, y) = (i % 8, i / 8);
            if x == 0 || y == 0 {
                [255, 0, 0]
            } else if x >= y {
                [0, 0, 160]
            } else {
                [255, 220, 0]
            }
        })
        .collect();
    let fine_checker: Vec<u8> =
        (0..64 * 64).map(|i| u8::from((i / 64 + i % 64) % 2 == 0)).collect();
    let bands: Vec<u8> = (0..60 * 60)
        .flat_map(|i| {
            let x = i % 60;
            [u8::try_from(x * 4).unwrap_or(0), u8::try_from((x % 7) * 36).unwrap_or(0), 90]
        })
        .collect();
    let objects = vec![
        image(8, 8, "/ColorSpace /DeviceRGB /BitsPerComponent 8", &arrow),
        image(64, 64, "/ColorSpace /DeviceGray /BitsPerComponent 1", &pack(&fine_checker, 64, 1)),
        image(60, 60, "/ColorSpace /DeviceRGB /BitsPerComponent 8", &bands),
    ];
    let mut c = String::new();
    // Rotated 30 degrees about its corner, skewed, mirrored both ways, turned a quarter.
    c.push_str("q 1 0 0 1 40 160 cm 0.866 0.5 -0.5 0.866 0 0 cm 50 0 0 50 0 0 cm /I5 Do Q\n");
    c.push_str("q 50 0 20 50 100 170 cm /I5 Do Q\n");
    c.push_str("q -50 0 0 -50 230 220 cm /I5 Do Q\n");
    c.push_str("q 0 50 -50 0 70 90 cm /I5 Do Q\n");
    // Fractional positions and sizes: fitted outward to whole pixels.
    c.push_str("q 20.4 0 0 20.6 90.3 100.7 cm /I5 Do Q\n");
    c.push_str("q 9.5 0 0 9.5 120.5 100.5 cm /I5 Do Q\n");
    // Drawn smaller than the samples: a fine checker becomes grey; bands at 1/3 and 0.37.
    c.push_str(&place("I6", 150.0, 90.0, 16.0, 16.0));
    c.push_str(&place("I6", 170.0, 90.0, 21.0, 21.0));
    c.push_str(&place("I7", 10.0, 10.0, 20.0, 20.0));
    c.push_str(&place("I7", 40.0, 10.0, 22.2, 22.2));
    c.push_str("q 1 0 0 1 120 10 cm 0.94 0.34 -0.34 0.94 0 0 cm 40 0 0 40 0 0 cm /I7 Do Q\n");
    v.push(Fixture {
        name: "images-transform.pdf",
        page: format!("/MediaBox [0 0 240 240] {}", resources(3, "")),
        content: c,
        objects: objects.clone(),
    });
    v.push(Fixture {
        name: "images-rotated-page.pdf",
        page: format!("/MediaBox [0 0 240 240] /Rotate 90 {}", resources(3, "")),
        content: format!(
            "{}{}",
            place("I5", 20.3, 30.6, 80.0, 50.0),
            place("I7", 120.0, 120.0, 30.0, 30.0)
        ),
        objects,
    });
}

/// Inline images: abbreviated keys and names, full names, a palette, a stencil mask, and a
/// colour space named in the resources.
fn inline(v: &mut Vec<Fixture>) {
    let mut c = String::from("q 40 0 0 40 10 150 cm BI /W 4 /H 4 /BPC 8 /CS /G /F /AHx ID ");
    c.push_str(&hex(&(0..16).map(|i| u8::try_from(i * 17).unwrap_or(0)).collect::<Vec<u8>>()));
    c.push_str(" EI Q\n");
    c.push_str("q 40 0 0 40 60 150 cm BI /Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /ASCIIHexDecode ID ");
    c.push_str(&hex(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]));
    c.push_str(" EI Q\n");
    c.push_str(
        "q 40 0 0 40 110 150 cm BI /W 2 /H 2 /BPC 8 /CS [/I /RGB 1 <ff8000 0080ff>] /F [/AHx] ID ",
    );
    c.push_str(&hex(&[0, 1, 1, 0]));
    c.push_str(" EI Q\n");
    c.push_str("0 0.5 0 rg q 40 0 0 40 160 150 cm BI /W 8 /H 2 /IM true /F /AHx ID ");
    c.push_str(&hex(&[0b1010_0101, 0b0101_1010]));
    c.push_str(" EI Q\n");
    c.push_str("q 40 0 0 40 10 90 cm BI /W 2 /H 1 /BPC 8 /CS /Pal /F /AHx ID ");
    c.push_str(&hex(&[0, 1]));
    c.push_str(" EI Q\n");
    // Unfiltered data whose bytes are white space.
    c.push_str("q 40 0 0 40 60 90 cm BI /W 3 /H 1 /BPC 8 /CS /G ID \x20\x0a\x09 EI Q\n");
    let content = c;
    v.push(Fixture {
        name: "images-inline.pdf",
        page: "/MediaBox [0 0 240 200] /Resources << /ColorSpace << /Pal [/Indexed /DeviceRGB 1 <00a0ff ff2060>] >> >>".to_owned(),
        content,
        objects: Vec::new(),
    });
}
