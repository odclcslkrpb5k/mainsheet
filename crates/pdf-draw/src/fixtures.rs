//! The raster fixtures (corpus/raster/): small vector-only PDFs, one feature of the raster core
//! each, written from the content streams below so that no cross-reference offset is ever typed
//! by hand. The oracles render them; `tools/raster-check` compares our renders with theirs.

/// One fixture: its file name, page attributes (`/MediaBox` and anything else), content
/// stream, and extra objects numbered from 5 (resources refer to them as `5 0 R` and on).
pub(crate) struct Fixture {
    pub(crate) name: &'static str,
    pub(crate) page: String,
    pub(crate) content: String,
    pub(crate) objects: Vec<String>,
}

/// The fixture whose catalog says which of its layers show.
const LAYERS: &str = "layers.pdf";
const CONFIG: &str = " /OCProperties << /OCGs [5 0 R 6 0 R 7 0 R 8 0 R 9 0 R 10 0 R 22 0 R] /D << /ON [5 0 R] /OFF [6 0 R 9 0 R 10 0 R 22 0 R] /AS [<< /Event /View /Category [/View] /OCGs [22 0 R] >>] >> >>";

/// The fixture whose catalog has a form: its fields want looks, and their text is Helvetica or Courier.
const FIELDS: &str = "fields.pdf";
const FORM: &str = " /AcroForm << /NeedAppearances true /DA (/He 10 Tf 0 g) /DR << /Font << /He 5 0 R /Co 6 0 R >> >> >>";

/// A PDF with one page.
pub(crate) fn pdf(f: &Fixture) -> Vec<u8> {
    let config = match f.name {
        LAYERS => CONFIG,
        FIELDS => FORM,
        _ => "",
    };
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R{config} >>"),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {} >>", f.page),
        stream("", &f.content),
    ];
    objects.extend(f.objects.iter().cloned());
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(
            format!("{} 0 obj\n{body}\nendobj\n", i.saturating_add(1)).as_bytes(),
        );
    }
    let xref = out.len();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len().saturating_add(1));
    for offset in offsets {
        put(&mut table, format_args!("{offset:010} 00000 n \n"));
    }
    put(
        &mut table,
        format_args!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len().saturating_add(1)
        ),
    );
    out.extend_from_slice(table.as_bytes());
    out
}

/// Appends formatted text (writing to a `String` cannot fail).
pub(crate) fn put(out: &mut String, args: std::fmt::Arguments<'_>) {
    use std::fmt::Write as _;
    if out.write_fmt(args).is_err() {
        out.clear();
    }
}

/// A stream object with its length counted.
pub(crate) fn stream(dict: &str, data: &str) -> String {
    format!("<< {dict} /Length {} >>\nstream\n{data}\nendstream", data.len())
}

/// The control-point distance, as a fraction of the radius, that makes four cubic Béziers
/// approximate a circle: 4/3 · (√2 − 1) ≈ 0.5523. It puts each quarter-arc's midpoint exactly on
/// the circle; elsewhere the curve strays outward by at most 0.027% of the radius.
const KAPPA: f64 = 0.552_284_749_8;

/// A circle as four Béziers, as a closed subpath.
fn circle(cx: f64, cy: f64, r: f64) -> String {
    let k = KAPPA * r;
    format!(
        "{} {} m {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c h\n",
        cx + r,
        cy,
        cx + r,
        cy + k,
        cx + k,
        cy + r,
        cx,
        cy + r,
        cx - k,
        cy + r,
        cx - r,
        cy + k,
        cx - r,
        cy,
        cx - r,
        cy - k,
        cx - k,
        cy - r,
        cx,
        cy - r,
        cx + k,
        cy - r,
        cx + r,
        cy - k,
        cx + r,
        cy,
    )
}

fn page(w: u32, h: u32) -> String {
    format!("/MediaBox [0 0 {w} {h}] /Resources << >>")
}

fn simple(name: &'static str, content: String) -> Fixture {
    Fixture { name, page: page(200, 200), content, objects: Vec::new() }
}

#[expect(clippy::too_many_lines, reason = "a list of fixtures, one block each")]
pub(crate) fn all() -> Vec<Fixture> {
    let mut v = Vec::new();

    // Fill rules: a star and nested squares, non-zero on the left, even-odd on the right.
    let star = |cx: f64, cy: f64| {
        let mut s = String::new();
        for i in 0..5 {
            let a = std::f64::consts::FRAC_PI_2 + f64::from(i) * 4.0 * std::f64::consts::PI / 5.0;
            put(
                &mut s,
                format_args!(
                    "{:.3} {:.3} {} ",
                    cx + 45.0 * a.cos(),
                    cy + 45.0 * a.sin(),
                    if i == 0 { "m" } else { "l" }
                ),
            );
        }
        s.push_str("h\n");
        s
    };
    v.push(simple(
        "fill-rules.pdf",
        format!(
            "0 0 0.8 rg\n{}f\n{}f*\n0.8 0 0 rg 10 10 80 80 re 30 30 40 40 re f\n110 10 80 80 re 130 30 40 40 re f*\n\
             0 0.5 0 rg 5 95 40 -40 re 25 75 -40 40 re f\n",
            star(50.0, 145.0),
            star(150.0, 145.0)
        ),
    ));

    // Curves: circles from large to sub-pixel, and the v and y forms.
    let mut c = String::from("0.2 0.2 0.2 rg\n");
    for (r, x) in [40.0, 20.0, 9.5, 4.25, 2.0, 1.0, 0.5]
        .iter()
        .zip([55.0, 115.0, 150.0, 170.0, 185.0, 195.0, 202.0])
    {
        c.push_str(&circle(x - 10.0, 150.0, *r));
        c.push_str("f\n");
    }
    c.push_str("0 0 0.6 rg 20 20 m 60 100 100 20 v f\n0.6 0 0 rg 110 20 m 130 100 190 20 y f\n");
    c.push_str("0 0 0 RG 1.5 w 10 70 m 40 130 70 10 100 70 c 130 130 160 10 190 70 c S\n");
    v.push(simple("curves.pdf", c));

    // Stroke widths, from zero up, horizontal, vertical and diagonal.
    let mut c = String::from("0 0 0 RG\n");
    for (i, w) in [0.0, 0.25, 0.5, 1.0, 1.5, 2.0, 3.5, 6.0, 12.0].iter().enumerate() {
        let y = 190.0 - 12.0 * f64::from(u32::try_from(i).unwrap_or(0));
        let x = 105.0 + 10.0 * f64::from(u32::try_from(i).unwrap_or(0));
        put(&mut c, format_args!("{w} w 10 {y} m 95 {y} l S {x} 10 m {x} 75 l S\n"));
        put(
            &mut c,
            format_args!(
                "{w} w {} 80 m {} 75 l S\n",
                105.0 + 9.0 * f64::from(u32::try_from(i).unwrap_or(0)),
                115.0 + 9.0 * f64::from(u32::try_from(i).unwrap_or(0)) + 3.0
            ),
        );
    }
    c.push_str("0.7 w 10 15 m 95 60 l S 10 10 m 95 12 l S\n");
    v.push(simple("stroke-widths.pdf", c));

    // Caps: butt, round and square, on lines and on a zero-length subpath.
    let mut c = String::from("0 0 0 RG 14 w\n");
    for (i, cap) in [0, 1, 2].iter().enumerate() {
        let y = 160.0 - 50.0 * f64::from(u32::try_from(i).unwrap_or(0));
        put(&mut c, format_args!("{cap} J 30 {y} m 120 {y} l S 160 {y} m 160 {y} l S\n"));
    }
    c.push_str("0.8 0 0 RG 0.5 w 30 0 m 30 200 l 120 0 m 120 200 l S\n");
    c.push_str("0 0.5 0 RG 1 J 10 w 175 20 m h S\n");
    v.push(simple("caps.pdf", c));

    // Joins: a zigzag in each style, and the miter limit at several angles.
    let mut c = String::from("0 0 0 RG 10 w\n");
    for (i, join) in [0, 1, 2].iter().enumerate() {
        let y = 170.0 - 45.0 * f64::from(u32::try_from(i).unwrap_or(0));
        put(
            &mut c,
            format_args!("{join} j 15 {y} m 45 {} l 75 {y} l 105 {} l S\n", y + 20.0, y - 5.0),
        );
    }
    for (i, limit) in [1.5, 4.0, 10.0].iter().enumerate() {
        let x = 130.0 + 22.0 * f64::from(u32::try_from(i).unwrap_or(0));
        put(
            &mut c,
            format_args!(
                "0 j {limit} M 4 w {x} 140 m {} 190 l {} 140 l S {x} 70 m {} 110 l {} 70 l S\n",
                x + 8.0,
                x + 16.0,
                x + 3.0,
                x + 6.0
            ),
        );
    }
    c.push_str("0 0 0.6 RG 8 w 0 j 10 M 20 30 m 100 30 l 100 50 l 20 50 l h S 2 j 120 30 m 180 30 l 180 50 l 120 50 l h S\n");
    v.push(simple("joins.pdf", c));

    // Dashes: patterns, phases, odd arrays, on curves and closed paths, dots.
    let mut c = String::from("0 0 0 RG 3 w\n");
    for (i, d) in ["[6 3] 0", "[6 3] 4", "[10 2 2 2] 0", "[5] 0", "[2 1 4] 1", "[0.5 0.5] 0"]
        .iter()
        .enumerate()
    {
        let y = 190.0 - 12.0 * f64::from(u32::try_from(i).unwrap_or(0));
        put(&mut c, format_args!("{d} d 10 {y} m 190 {y} l S\n"));
    }
    put(&mut c, format_args!("[8 4] 0 d 1 J 4 w {}S\n", circle(55.0, 70.0, 35.0)));
    c.push_str("[12 6] 3 d 0 J 2 w 110 35 80 70 re S\n");
    c.push_str("[0 9] 0 d 1 J 5 w 10 10 m 190 10 l S\n");
    v.push(simple("dashes.pdf", c));

    // Transforms: rotation, skew, non-uniform scale (an elliptical pen), mirroring.
    let mut c = String::new();
    c.push_str("q 0.866 0.5 -0.5 0.866 60 120 cm 0 0 0.7 rg -30 -15 60 30 re f Q\n");
    c.push_str("q 1 0 0.5 1 120 120 cm 0.7 0 0 rg 0 0 40 40 re f Q\n");
    c.push_str("q 4 0 0 1 20 40 cm 0 0 0 RG 3 w 0 0 m 10 30 l 20 0 l S Q\n");
    c.push_str("q 1 0 0 0.25 110 20 cm 0 0.5 0 RG 6 w 1 J ");
    c.push_str(&circle(40.0, 120.0, 30.0));
    c.push_str("S Q\nq -1 0 0 1 200 0 cm 0.3 0.3 0.3 rg 10 170 m 50 190 l 50 150 l f Q\n");
    v.push(simple("transforms.pdf", c));

    // Clipping: rectangle, circle, even-odd, nested, restored by Q, clip with no paint.
    let mut c = String::new();
    c.push_str("q 20 120 60 60 re W n 0 0 0.8 rg 0 100 100 100 re f Q\n");
    put(
        &mut c,
        format_args!("q {}W n 0.8 0 0 rg 100 100 100 100 re f Q\n", circle(150.0, 150.0, 35.0)),
    );
    c.push_str("q 10 10 80 80 re 30 30 40 40 re W* n 0 0.6 0 rg 0 0 100 100 re f Q\n");
    put(
        &mut c,
        format_args!(
            "q 110 10 80 80 re W n q {}W n 0 0 0 rg 100 0 100 100 re f Q 0.5 g 110 80 80 10 re f Q\n",
            circle(150.0, 50.0, 30.0)
        ),
    );
    c.push_str("0.9 0.5 0 rg 0 95 200 10 re f\n");
    v.push(simple("clips.pdf", c));

    // Device colour: grey levels and RGB patches.
    let mut c = String::new();
    for i in 0..10 {
        let g = f64::from(i) / 9.0;
        put(&mut c, format_args!("{g:.3} g {} 150 20 40 re f\n", f64::from(i) * 20.0));
    }
    for (i, rgb) in [
        "1 0 0",
        "0 1 0",
        "0 0 1",
        "1 1 0",
        "0 1 1",
        "1 0 1",
        "0.5 0.25 0.75",
        "0.1 0.2 0.3",
        "0.9 0.8 0.7",
        "0.333 0.666 0.999",
    ]
    .iter()
    .enumerate()
    {
        put(
            &mut c,
            format_args!(
                "{rgb} rg {} 90 20 40 re f\n",
                20.0 * f64::from(u32::try_from(i).unwrap_or(0))
            ),
        );
    }
    c.push_str("/DeviceRGB cs 0.2 0.6 0.4 sc 10 20 50 50 re f /DeviceGray CS 0.5 SC 6 w 80 20 m 190 70 l S\n");
    v.push(simple("colours.pdf", c));

    // CMYK: converted by the formula of ISO 32000-2 §10.4.2.4 until profiles arrive in M5.
    let mut c = String::new();
    for (i, k) in [
        "1 0 0 0",
        "0 1 0 0",
        "0 0 1 0",
        "0 0 0 1",
        "0.5 0.5 0 0",
        "0 0.3 0.8 0.1",
        "0.2 0.2 0.2 0.2",
        "0 0 0 0.5",
    ]
    .iter()
    .enumerate()
    {
        put(
            &mut c,
            format_args!(
                "{k} k {} 100 25 60 re f\n",
                25.0 * f64::from(u32::try_from(i).unwrap_or(0))
            ),
        );
    }
    v.push(simple("cmyk.pdf", c));

    shadings(&mut v);
    tilings(&mut v);
    stencils(&mut v);
    blends(&mut v);
    groups(&mut v);
    knockouts(&mut v);
    soft_masks(&mut v);
    transfer_functions(&mut v);
    annotations(&mut v);
    layers(&mut v);
    looks(&mut v);
    fields(&mut v);
    faxes(&mut v);
    jbig2s(&mut v);
    jpxs(&mut v);

    // ICC profiles of the matrix-and-curve kind (M5 stage 3): the colour probe's
    // Adobe-RGB-like profile and a linear grey one, as fill colours and as an image. PDFium draws
    // them through lcms2; this MuPDF build, without colour management, as DeviceRGB and
    // DeviceGray.
    let hex = |bytes: &[u8]| {
        let mut h = String::new();
        for b in bytes {
            put(&mut h, format_args!("{b:02X}"));
        }
        h.push('>');
        h
    };
    let mut c = String::new();
    for (i, rgb) in ["0.5 0.5 0.5", "0.2 0.6 0.9", "1 0 0", "0 1 0"].iter().enumerate() {
        let x = 10 + 45 * i;
        put(&mut c, format_args!("/W cs {rgb} sc {x} 150 35 35 re f\n"));
    }
    for (i, g) in ["0.2", "0.5", "0.8"].iter().enumerate() {
        let x = 10 + 45 * i;
        put(&mut c, format_args!("/K cs {g} sc {x} 100 35 35 re f\n"));
    }
    c.push_str("q 180 0 0 50 10 20 cm /WI Do Q\n");
    v.push(Fixture {
        name: "colour-icc.pdf",
        page: "/MediaBox [0 0 200 200] /Resources << /ColorSpace << /W [/ICCBased 5 0 R] /K [/ICCBased 6 0 R] >> /XObject << /WI 7 0 R >> >>".to_owned(),
        content: c,
        objects: vec![
            stream("/N 3 /Alternate /DeviceRGB /Filter /ASCIIHexDecode", &hex(&matrix_profile(true))),
            stream("/N 1 /Filter /ASCIIHexDecode", &hex(&matrix_profile(false))),
            stream(
                "/Type /XObject /Subtype /Image /Width 6 /Height 1 /BitsPerComponent 8 /ColorSpace [/ICCBased 5 0 R] /Filter /ASCIIHexDecode",
                "FF000000FF000000FF808080339AE6FFFFFF>",
            ),
        ],
    });

    // The CIE-based spaces (M5 stage 3): Lab fills under two white points and ranges, CalRGB
    // with and without gamma and matrix, CalGray (drawn as DeviceGray by both oracles), an
    // Indexed lookup over Lab, and a Lab and a CalRGB image. PDFium converts them; this MuPDF
    // build has no colour management, so it draws CalRGB as DeviceRGB and Lab its own way.
    let mut c = String::new();
    for (i, lab) in ["50 0 0", "50 60 0", "70 -40 40", "30 20 -50"].iter().enumerate() {
        let x = 10 + 45 * i;
        put(&mut c, format_args!("/L1 cs {lab} sc {x} 160 35 30 re f\n"));
    }
    for (i, lab) in ["90 0 0", "50 -128 127"].iter().enumerate() {
        let x = 10 + 45 * i;
        put(&mut c, format_args!("/L2 cs {lab} sc {x} 120 35 30 re f\n"));
    }
    c.push_str(
        "/C1 cs 0.2 0.6 0.9 sc 100 120 35 30 re f\n/C2 cs 0.5 0.5 0.5 sc 145 120 35 30 re f\n",
    );
    c.push_str("/G1 cs 0.5 sc 10 80 35 30 re f\n");
    for (i, index) in ["0", "1", "2"].iter().enumerate() {
        let x = 55 + 45 * i;
        put(&mut c, format_args!("/I1 cs {index} sc {x} 80 35 30 re f\n"));
    }
    c.push_str("q 80 0 0 40 10 20 cm /LI Do Q q 80 0 0 40 110 20 cm /CI Do Q\n");
    // Four Lab samples (L*, a* + 128, b* + 128 as bytes) and four CalRGB samples.
    let lab_samples = "FF8080 80C0A0 4060FF 20A040";
    let cal_samples = "FF0000 00FF00 3399E6 808080";
    v.push(Fixture {
        name: "colour-cie.pdf",
        page: "/MediaBox [0 0 200 200] /Resources << /ColorSpace << /L1 [/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>] /L2 [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>] /C1 [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 0.1805 0.0722 0.9505] >>] /C2 [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] /G1 [/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>] /I1 [/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>] 2 <FF8080 80C0A0 4060FF>] >> /XObject << /LI 5 0 R /CI 6 0 R >> >>".to_owned(),
        content: c,
        objects: vec![
            stream(
                "/Type /XObject /Subtype /Image /Width 4 /Height 1 /BitsPerComponent 8 /ColorSpace [/Lab << /WhitePoint [0.9505 1 1.089] >>] /Filter /ASCIIHexDecode",
                &format!("{lab_samples}>"),
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 4 /Height 1 /BitsPerComponent 8 /ColorSpace [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>] /Filter /ASCIIHexDecode",
                &format!("{cal_samples}>"),
            ),
        ],
    });

    // Separation and DeviceN through each kind of tint transform (M5 stage 3): type 2 into
    // RGB, a sampled type 0, a stitching type 3 and a type 4 calculator into CMYK, the
    // colorant None over a grey ground, and two images: one colorant (converted through a
    // table) and two (converted sample by sample). MuPDF draws every transform as a straight
    // line from f(0) to f(1); PDFium as specified. (A name for a transform, which PDFium
    // replaces by the tint itself, stops MuPDF's page with a syntax error: tested in
    // pdf-interp's features tests instead.)
    let mut c = String::from("0.85 g 0 0 200 200 re f\n");
    for (i, tint) in ["0.25", "0.5", "1"].iter().enumerate() {
        let x = 10 + 35 * i;
        put(&mut c, format_args!("/S2 cs {tint} sc {x} 160 30 30 re f\n"));
    }
    for (i, tint) in ["0.5", "0.8"].iter().enumerate() {
        let x = 115 + 35 * i;
        put(&mut c, format_args!("/S0 cs {tint} sc {x} 160 30 30 re f\n"));
    }
    for (i, tint) in ["0.25", "0.75"].iter().enumerate() {
        let x = 10 + 35 * i;
        put(&mut c, format_args!("/S3 cs {tint} sc {x} 120 30 30 re f\n"));
    }
    c.push_str("/N4 cs 0.2 0.4 0.6 sc 80 120 30 30 re f\n");
    c.push_str("/SN cs 1 sc 150 120 30 30 re f\n");
    c.push_str("q 80 0 0 40 10 70 cm /I1 Do Q q 80 0 0 40 110 70 cm /I2 Do Q\n");
    // Sixteen samples rising from 0 to 255: one colorant, then two in opposite directions.
    let (mut gradient, mut pairs) = (String::new(), String::new());
    for i in 0..16u8 {
        let v = i.saturating_mul(17);
        put(&mut gradient, format_args!("{v:02X}"));
        put(&mut pairs, format_args!("{v:02X}{:02X}", 255 - v));
    }
    v.push(Fixture {
        name: "colour-special.pdf",
        page: "/MediaBox [0 0 200 200] /Resources << /ColorSpace << /S2 [/Separation /Spot /DeviceRGB 5 0 R] /S0 [/Separation /Spot /DeviceRGB 6 0 R] /S3 [/Separation /Spot /DeviceCMYK 7 0 R] /N4 [/DeviceN [/Cyan /Magenta /Spot] /DeviceCMYK 9 0 R] /SN [/Separation /None /DeviceRGB 5 0 R] >> /XObject << /I1 10 0 R /I2 11 0 R >> >>".to_owned(),
        content: c,
        objects: vec![
            "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0.2 0.4 0.8] /N 2 >>".to_owned(),
            stream(
                "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1] /Size [4] /BitsPerSample 8 /Filter /ASCIIHexDecode",
                "FFFFFFFF000000FF000000FF>",
            ),
            "<< /FunctionType 3 /Domain [0 1] /Functions [8 0 R 8 0 R] /Bounds [0.5] /Encode [0 1 0 1] >>".to_owned(),
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>".to_owned(),
            stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                "{ 0.5 mul 0 }",
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 16 /Height 1 /BitsPerComponent 8 /ColorSpace [/Separation /Spot /DeviceRGB 5 0 R] /Filter /ASCIIHexDecode",
                &format!("{gradient}>"),
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 16 /Height 1 /BitsPerComponent 8 /ColorSpace [/DeviceN [/A /B] /DeviceRGB 12 0 R] /Filter /ASCIIHexDecode",
                &format!("{pairs}>"),
            ),
            stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
                "{ 2 copy mul 3 1 roll }",
            ),
        ],
    });

    // Rectangles and the combined painting operators.
    let mut c = String::new();
    c.push_str("0 0 0 RG 4 w 0.6 0.8 1 rg\n");
    c.push_str("20 140 50 40 re B\n130 180 -50 -40 re b\n");
    c.push_str("110 110 m 190 110 l 150 190 l h 120 120 m 180 120 l 150 175 l h B*\n");
    c.push_str("20 20 m 80 20 l 80 80 l 20 80 l b*\n100 20 m 180 20 l 140 90 l s\n");
    v.push(simple("painting.pdf", c));

    // Form XObjects: a matrix, a bounding box that clips, nesting, and reuse.
    v.push(Fixture {
        name: "forms.pdf",
        page: "/MediaBox [0 0 200 200] /Resources << /XObject << /F1 5 0 R /F2 6 0 R >> >>".to_owned(),
        content: "/F1 Do q 1 0 0 1 100 0 cm /F1 Do Q q 0.5 0 0 0.5 0 100 cm /F2 Do Q q 1 0 0 1 100 100 cm 0.5 0 0 0.5 0 0 cm /F2 Do Q".to_owned(),
        objects: vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [10 10 80 80] /Matrix [1 0 0 1 5 5]",
                "0 0.5 0 rg 0 0 100 100 re f 0 0 0 RG 4 w 10 10 m 80 80 l S",
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources << /XObject << /F1 5 0 R >> >>",
                "0.8 0 0 rg 0 0 200 200 re f q 1 0 0 1 50 50 cm /F1 Do Q",
            ),
        ],
    });

    // Graphics state dictionaries: line parameters, and constant opacity.
    v.push(Fixture {
        name: "extgstate.pdf",
        page: "/MediaBox [0 0 200 200] /Resources << /ExtGState << /A 5 0 R /B 6 0 R >> >>".to_owned(),
        content: "/A gs 0 0 0 RG 20 150 m 100 190 l 180 150 l S\n/B gs 1 0 0 rg 20 20 100 100 re f 0 0 1 rg 80 60 100 100 re f 0 0 0 RG 20 10 m 180 10 l S".to_owned(),
        objects: vec![
            "<< /Type /ExtGState /LW 8 /LC 1 /LJ 1 /D [[12 6] 0] >>".to_owned(),
            "<< /Type /ExtGState /ca 0.5 /CA 0.4 /LW 6 /D [[] 0] >>".to_owned(),
        ],
    });

    // Degenerate geometry: zero-length lines, closed points, singular transforms, huge and
    // far-away coordinates, enormous widths.
    let mut c = String::new();
    c.push_str(
        "0 0 0 RG 10 w 1 J 20 180 m 20 180 l S 2 J 50 180 m 50 180 l S 0 J 80 180 m 80 180 l S\n",
    );
    c.push_str("1 J 110 180 m h S\n");
    c.push_str("q 0 0 0 0 100 100 cm 0 0 1 rg 0 0 50 50 re f Q\n");
    c.push_str("q 1 0 0 0 0 100 cm 0 0 0 RG 2 w 0 0 m 50 50 l S Q\n");
    c.push_str("0.5 0 0 rg -1e6 -1e6 m 1e6 -1e6 l 100 120 l f\n");
    c.push_str("0 0.5 0 RG 1 w 1e9 50 m -1e9 60 l S\n");
    c.push_str("0 0 0.5 rg 1e30 1e30 m 1e30 1e31 l 1e31 1e30 l f\n");
    c.push_str("q 150 20 40 40 re W n 0.2 g 1e4 w 170 40 m 171 40 l S Q\n");
    v.push(simple("degenerate.pdf", c));

    // Page rotation and an offset crop box.
    let arrow = "0 0 0.7 rg 20 20 160 40 re f 0.7 0 0 rg 20 80 m 100 180 l 180 80 l f 0 0 0 RG 3 w 10 10 m 10 190 l S\n";
    for (name, rotate) in [("rotate-90.pdf", 90), ("rotate-180.pdf", 180), ("rotate-270.pdf", 270)]
    {
        v.push(Fixture {
            name,
            page: format!("/MediaBox [0 0 200 150] /Rotate {rotate} /Resources << >>"),
            content: arrow.to_owned(),
            objects: Vec::new(),
        });
    }
    v.push(Fixture {
        name: "crop-offset.pdf",
        page: "/MediaBox [0 0 300 300] /CropBox [37.3 41.7 237.3 241.7] /Resources << >>"
            .to_owned(),
        content: format!(
            "0 0 0 RG 1 w 37.3 41.7 200 200 re S 0.4 0.6 0.2 rg {}f 0 0 0 rg 60 60 10.5 10.5 re f",
            circle(137.3, 141.7, 60.0)
        ),
        objects: Vec::new(),
    });

    // A chart: axes, a dashed grid of hairlines, a data series, a translucent area.
    let mut c = String::from("1 1 1 rg 0 0 300 200 re f 0.8 g 0.25 w [2 2] 0 d\n");
    for i in 1..10 {
        let x = 30.0 + 26.0 * f64::from(i);
        put(&mut c, format_args!("{x} 20 m {x} 190 l S\n"));
    }
    for i in 1..8 {
        let y = 20.0 + 21.0 * f64::from(i);
        put(&mut c, format_args!("30 {y} m 290 {y} l S\n"));
    }
    c.push_str(
        "[] 0 d 0 G 1 w 30 20 m 290 20 l S 30 20 m 30 190 l S\n0 0.3 0.7 RG 1.5 w 1 j 30 40 m\n",
    );
    let data = [40.0, 60.0, 55.0, 90.0, 120.0, 100.0, 140.0, 150.0, 130.0, 170.0, 160.0];
    for (i, y) in data.iter().enumerate().skip(1) {
        put(
            &mut c,
            format_args!("{} {y} l ", 30.0 + 26.0 * f64::from(u32::try_from(i).unwrap_or(0))),
        );
    }
    c.push_str("S\n");
    v.push(Fixture {
        name: "chart.pdf",
        page: "/MediaBox [0 0 300 200] /Resources << /ExtGState << /T 5 0 R >> >>".to_owned(),
        content: format!(
            "{c}q /T gs 0.9 0.4 0.1 rg 30 20 m 30 30 l 82 50 l 134 45 l 186 80 l 238 70 l 290 110 l 290 20 l f Q"
        ),
        objects: vec!["<< /Type /ExtGState /ca 0.4 >>".to_owned()],
    });

    // Many small shapes, as in a map: triangles in a grid, alternately filled and stroked.
    let mut c = String::from("0.3 w\n");
    for i in 0..20 {
        for j in 0..20 {
            let (x, y) = (5.0 + 9.5 * f64::from(i), 5.0 + 9.5 * f64::from(j));
            let shade = f64::from((i * 7 + j * 13) % 10) / 10.0;
            let op = if (i + j) % 3 == 0 { "s" } else { "f" };
            put(
                &mut c,
                format_args!(
                    "{shade:.1} 0.4 {:.1} rg {shade:.1} 0.2 0.5 RG {x} {y} m {} {y} l {} {} l h {op}\n",
                    1.0 - shade,
                    x + 8.0,
                    x + 3.0,
                    y + 7.5
                ),
            );
        }
    }
    v.push(simple("many-shapes.pdf", c));

    // Saves nested deeper than the limit, and more restores than saves.
    let mut c = String::new();
    for _ in 0..300 {
        c.push_str("q ");
    }
    c.push_str("1 0 0 rg 20 20 160 160 re f\n");
    for _ in 0..310 {
        c.push_str("Q ");
    }
    c.push_str("\n0 0 1 rg 60 60 80 80 re f\n");
    v.push(simple("save-depth.pdf", c));

    text_fixtures(&mut v);
    crate::image_fixtures::image_fixtures(&mut v);
    v
}

/// Liberation Sans, from which text fixtures embed a subset.
static SANS: &[u8] = include_bytes!("../../../fonts/liberation/LiberationSans-Regular.ttf");

/// The characters text fixtures show: every embedded subset holds these.
const CHARSET: &str = " !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~éàüß";

/// The objects for an embedded TrueType font numbered from `first`: the font dictionary
/// (`WinAnsi`, its widths from the program), its descriptor, and a subset of Liberation Sans as
/// `FontFile2` (hex-encoded, so the fixture stays text).
fn embedded_sans(first: u32) -> Vec<String> {
    use mainsheet_font::encoding::{Base, unicode};
    use mainsheet_font::truetype::{CmapKind, Font};
    let Ok(font) = Font::parse(SANS) else { return Vec::new() };
    let em = f64::from(font.units_per_em());
    let mut widths = String::new();
    for code in 32u8..=255 {
        let width = Base::WinAnsi
            .glyph(code)
            .and_then(unicode)
            .and_then(|u| font.lookup(CmapKind::WindowsUnicode, u))
            .and_then(|g| font.advance(g))
            .map_or(0.0, |a| (f64::from(a) * 1000.0 / em).round());
        put(&mut widths, format_args!("{width} "));
    }
    let program = crate::subset::subset(SANS, CHARSET).unwrap_or_default();
    let mut hex = String::with_capacity(program.len().saturating_mul(2).saturating_add(1));
    for byte in &program {
        put(&mut hex, format_args!("{byte:02X}"));
    }
    hex.push('>');
    let (descriptor, file) = (first.saturating_add(1), first.saturating_add(2));
    vec![
        format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /MSHEET+LiberationSans /FirstChar 32 /LastChar 255 /Widths [{widths}] /Encoding /WinAnsiEncoding /FontDescriptor {descriptor} 0 R >>"
        ),
        format!(
            "<< /Type /FontDescriptor /FontName /MSHEET+LiberationSans /Flags 32 /FontBBox [-203 -303 1050 910] /ItalicAngle 0 /Ascent 905 /Descent -212 /CapHeight 729 /StemV 80 /FontFile2 {file} 0 R >>"
        ),
        stream(&format!("/Filter /ASCIIHexDecode /Length1 {}", program.len()), &hex),
    ]
}

/// The subset of Liberation Sans as a hex `FontFile2` stream, and the glyph index and advance
/// (thousandths of an em) of each character of `text`.
fn sans_glyphs(text: &str) -> (String, Vec<(u16, f64)>) {
    use mainsheet_font::truetype::{CmapKind, Font};
    let program = crate::subset::subset(SANS, CHARSET).unwrap_or_default();
    let mut hex = String::new();
    for byte in &program {
        put(&mut hex, format_args!("{byte:02X}"));
    }
    hex.push('>');
    let Ok(font) = Font::parse(SANS) else { return (hex, Vec::new()) };
    let em = f64::from(font.units_per_em());
    let glyphs = text
        .chars()
        .filter_map(|c| {
            let g = font.lookup(CmapKind::WindowsUnicode, u32::from(c))?;
            Some((g, (f64::from(font.advance(g)?) * 1000.0 / em).round()))
        })
        .collect();
    (stream(&format!("/Filter /ASCIIHexDecode /Length1 {}", program.len()), &hex), glyphs)
}

/// Two predefined `CMaps` of Japanese: UTF-16, and Shift-JIS, whose letters of one byte are other CIDs. A map
/// takes both sets of CIDs to the letters of the font `file`, which `descriptor` describes.
fn predefined(v: &mut Vec<Fixture>, descriptor: &str, file: &str) {
    let mut to_glyph = vec![0u16; 231 + 95];
    for (at, &(glyph, _)) in
        (0usize..).zip(&sans_glyphs(&(0x20u8..=0x7e).map(char::from).collect::<String>()).1)
    {
        for begins in [1, 231] {
            if let Some(slot) = to_glyph.get_mut(at + begins) {
                *slot = glyph;
            }
        }
    }
    let mut table = String::new();
    for glyph in to_glyph {
        put(&mut table, format_args!("{glyph:04X}"));
    }
    table.push('>');
    v.push(Fixture {
        name: "text-predefined.pdf",
        page: "/MediaBox [0 0 300 120] /Resources << /Font << /F1 5 0 R /F2 9 0 R >> >>".to_owned(),
        content: "BT /F1 18 Tf 10 80 Td <00550054004600310036002000630061006E> Tj /F2 18 Tf 0 -40 Td (Shift-JIS can) Tj ET".to_owned(),
        objects: {
            let font = |encoding: &str| format!("<< /Type /Font /Subtype /Type0 /BaseFont /MSHEET+LiberationSans /Encoding /{encoding} /DescendantFonts [6 0 R] >>");
            vec![
                font("UniJIS-UTF16-H"),
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /MSHEET+LiberationSans /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >> /FontDescriptor 7 0 R /DW 600 /CIDToGIDMap 10 0 R >>".to_owned(),
                descriptor.to_owned(),
                file.to_owned(),
                font("90ms-RKSJ-H"),
                stream("/Filter /ASCIIHexDecode", &table),
            ]
        },
    });
}

/// Composite-font fixtures: the Sans subset as a `CIDFontType2` under a Type0 font (objects 5–8).
fn cid_fixtures(v: &mut Vec<Fixture>) {
    let descriptor = "<< /Type /FontDescriptor /FontName /MSHEET+LiberationSans /Flags 32 /FontBBox [-203 -303 1050 910] /ItalicAngle 0 /Ascent 905 /Descent -212 /CapHeight 729 /StemV 80 /FontFile2 8 0 R >>".to_owned();
    // Identity-H: each two-byte code is a CID, and each CID its glyph. Widths: one range in
    // the [first last width] form (all of the first line's glyphs at their own width would be a
    // list), the rest as lists, and a default for anything unlisted.
    let line1 = "CID fonts: two-byte codes";
    let line2 = "Widths by range, and DW";
    let (file, glyphs1) = sans_glyphs(line1);
    let (_, glyphs2) = sans_glyphs(line2);
    let hex = |glyphs: &[(u16, f64)]| {
        let mut s = String::from("<");
        for (g, _) in glyphs {
            put(&mut s, format_args!("{g:04X}"));
        }
        s.push('>');
        s
    };
    let mut w = String::new();
    for &(g, adv) in glyphs1.iter().chain(&glyphs2) {
        put(&mut w, format_args!("{g} [{adv}] "));
    }
    v.push(Fixture {
        name: "text-cid.pdf",
        page: "/MediaBox [0 0 300 120] /Resources << /Font << /F1 5 0 R >> >>".to_owned(),
        content: format!(
            "BT /F1 16 Tf 10 90 Td {} Tj 0 -30 Td {} Tj /F1 10 Tf 0 -30 Td 3 Tc {} Tj ET",
            hex(&glyphs1),
            hex(&glyphs2),
            hex(&glyphs1)
        ),
        objects: vec![
            "<< /Type /Font /Subtype /Type0 /BaseFont /MSHEET+LiberationSans /Encoding /Identity-H /DescendantFonts [6 0 R] >>".to_owned(),
            format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /MSHEET+LiberationSans /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /DW 600 /W [{w}] /CIDToGIDMap /Identity >>"),
            descriptor.clone(),
            file.clone(),
        ],
    });
    predefined(v, &descriptor, &file);
    // Downwards: by the usual measures, by /W2, with spacing, a scale and numbers between, and turned.
    v.push(Fixture {
        name: "text-vertical.pdf",
        page: "/MediaBox [0 0 252 252] /Resources << /Font << /F1 5 0 R /F2 9 0 R >> >>".to_owned(),
        content: {
            let (_, word) = sans_glyphs("Downward");
            let (_, one) = sans_glyphs("o");
            let (word, one) = (hex(&word), hex(&one));
            format!(
                "0.8 g 40 0 0.5 252 re 90 0 0.5 252 re 140 0 0.5 252 re f 0 g BT /F1 20 Tf 40 240 Td {word} Tj 50 0 Td 2 Tc 60 Tz {word} Tj 0 Tc 100 Tz 50 0 Td [{one} -500 {one} 500 {one} 1000 {one}] TJ /F2 20 Tf 40 0 Td {word} Tj 0.7 0.7 -0.7 0.7 190 200 Tm {word} Tj ET"
            )
        },
        objects: {
            let below = |more: &str| format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /MSHEET+LiberationSans /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /DW 600 /W [{w}] /CIDToGIDMap /Identity {more} >>");
            let font = |below: u32| format!("<< /Type /Font /Subtype /Type0 /BaseFont /MSHEET+LiberationSans /Encoding /Identity-V /DescendantFonts [{below} 0 R] >>");
            vec![
                font(6),
                below(""),
                descriptor.clone(),
                file.clone(),
                font(10),
                below("/DW2 [700 -900] /W2 [0 [-700 0 800] 60 90 -800 300 700]"),
            ]
        },
    });
    // An embedded CMap: one-byte codes 0x20–0x7E to CIDs 1000 on, and a CIDToGIDMap stream
    // taking those CIDs to the glyphs of the same characters.
    let printable: String = (0x20u8..=0x7e).map(char::from).collect();
    let (_, all) = sans_glyphs(&printable);
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap
                /CIDSystemInfo << /Registry (MSHEET) /Ordering (Test) /Supplement 0 >> def
                /CMapName /MSHEET-Test def /CMapType 1 def
                1 begincodespacerange <20> <7E> endcodespacerange
                1 begincidrange <20> <7E> 1000 endcidrange
                endcmap CMapName currentdict /CMap defineresource pop end end";
    let mut map = String::new();
    for cid in 0..1000u32 + 95 {
        let g = cid
            .checked_sub(1000)
            .and_then(|i| all.get(usize::try_from(i).ok()?))
            .map_or(0, |&(g, _)| g);
        put(&mut map, format_args!("{g:04X}"));
    }
    map.push('>');
    let mut widths = String::from("1000 [");
    for (_, adv) in &all {
        put(&mut widths, format_args!("{adv} "));
    }
    widths.push(']');
    v.push(Fixture {
        name: "text-cmap.pdf",
        page: "/MediaBox [0 0 300 120] /Resources << /Font << /F1 5 0 R >> >>".to_owned(),
        content: "BT /F1 18 Tf 10 80 Td (Embedded CMap!) Tj 0 -40 Td (codes -> CIDs -> glyphs) Tj ET".to_owned(),
        objects: vec![
            "<< /Type /Font /Subtype /Type0 /BaseFont /MSHEET+LiberationSans /Encoding 9 0 R /DescendantFonts [6 0 R] >>".to_owned(),
            format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /MSHEET+LiberationSans /CIDSystemInfo << /Registry (MSHEET) /Ordering (Test) /Supplement 0 >> /FontDescriptor 7 0 R /W [{widths}] /CIDToGIDMap 10 0 R >>"),
            descriptor,
            file,
            stream("/Type /CMap /CMapName /MSHEET-Test /CIDSystemInfo << /Registry (MSHEET) /Ordering (Test) /Supplement 0 >>", cmap),
            stream("/Filter /ASCIIHexDecode", &map),
        ],
    });
}

/// Text fixtures, each embedding the Sans subset as /F1 (objects 5–7).
fn text_fixtures(v: &mut Vec<Fixture>) {
    cid_fixtures(v);
    let resources = "/Resources << /Font << /F1 5 0 R >> >>";
    let text = |name: &'static str, media: &str, content: &str| Fixture {
        name,
        page: format!("{media} {resources}"),
        content: content.to_owned(),
        objects: embedded_sans(5),
    };
    // Sizes, spacing, scaling, leading, rise, and the showing operators.
    v.push(text(
        "text-truetype.pdf",
        "/MediaBox [0 0 300 300]",
        "BT /F1 8 Tf 10 280 Td (Eight point: the quick brown fox jumps over the lazy dog.) Tj
         /F1 12 Tf 0 -20 Td (Twelve point, \\351\\340\\374\\337 & {punctuation}!) Tj
         /F1 24 Tf 0 -34 Td (Large 24pt) Tj
         /F1 12 Tf 0 -26 Td 2 Tc (Char spacing 2) Tj 0 Tc
         0 -18 Td 6 Tw (Word spacing six here) Tj 0 Tw
         0 -18 Td 150 Tz (Wide 150%) Tj 60 Tz 0 -18 Td (Narrow 60%) Tj 100 Tz
         14 TL T* (After T* with leading 14) Tj (' next line) ' 3 1 (\" spaced) \"
         0 -20 Td [(Ker) 120 (ning) -400 (gap) 50 (s)] TJ
         0 -22 Td (Base) Tj 5 Ts (rise) Tj -3 Ts (fall) Tj 0 Ts
         ET",
    ));
    // Rendering modes: fill, stroke, both, invisible, then a text clip over stripes.
    let mut stripes = String::new();
    for i in 0..14u8 {
        let x = 10 + u32::from(i) * 20;
        put(
            &mut stripes,
            format_args!(
                "{} 0 {} rg {x} 20 10 70 re f
",
                f64::from(i) / 13.0,
                1.0 - f64::from(i) / 13.0
            ),
        );
    }
    v.push(text(
        "text-modes.pdf",
        "/MediaBox [0 0 300 300]",
        &format!(
            "1 0 0 RG 0 0 1 rg 1.2 w BT /F1 36 Tf 10 250 Td (Fill) Tj 1 Tr 110 0 Td (Stroke) Tj
             2 Tr -110 -50 Td (Both) Tj 3 Tr 110 0 Td (Invisible) Tj 0 Tr ET
             q BT /F1 64 Tf 7 Tr 10 30 Td (CLIP) Tj ET
{stripes}Q
             0 g BT /F1 10 Tf 10 120 Td (after the clip, unclipped) Tj ET"
        ),
    ));
    // Text under transforms: rotated and skewed text matrices, a scaled CTM.
    v.push(text(
        "text-transform.pdf",
        "/MediaBox [0 0 300 300]",
        "BT /F1 18 Tf 0.866 0.5 -0.5 0.866 40 40 Tm (Rotated thirty degrees) Tj ET
         BT /F1 18 Tf 1 0 0.4 1 20 200 Tm (Skewed italic-ish) Tj ET
         q 2 0 0 0.5 10 250 cm BT /F1 20 Tf 0 0 Td (Squashed by the CTM) Tj ET Q
         BT /F1 14 Tf -1 0 0 -1 280 120 Tm (Upside down) Tj ET",
    ));
}

/// A minimal ICC v2 display profile (M5 stage 3's colour probe): RGB with Adobe RGB (1998)
/// colorants adapted to D50 and gamma-2.2 curves, or grey with a linear curve.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a fixed-point encoding of small known values"
)]
fn matrix_profile(rgb: bool) -> Vec<u8> {
    let fixed = |v: f64| {
        let scaled = (v * 65536.0).round();
        i32::try_from(scaled as i64).unwrap_or(0).to_be_bytes()
    };
    let xyz =
        |x: f64, y: f64, z: f64| [&b"XYZ \0\0\0\0"[..], &fixed(x), &fixed(y), &fixed(z)].concat();
    let curv = |gamma_256: u16| {
        [&b"curv\0\0\0\0"[..], &1u32.to_be_bytes(), &gamma_256.to_be_bytes(), &[0, 0]].concat()
    };
    let mut tags: Vec<([u8; 4], Vec<u8>)> = vec![(*b"wtpt", xyz(0.9642, 1.0, 0.8249))];
    if rgb {
        tags.push((*b"rXYZ", xyz(0.6097, 0.3111, 0.0195)));
        tags.push((*b"gXYZ", xyz(0.2053, 0.6257, 0.0609)));
        tags.push((*b"bXYZ", xyz(0.1492, 0.0632, 0.7446)));
        // Gamma 2.2 in u8Fixed8: 563/256.
        for sig in [*b"rTRC", *b"gTRC", *b"bTRC"] {
            tags.push((sig, curv(563)));
        }
    } else {
        tags.push((*b"kTRC", curv(256)));
    }
    let count = tags.len();
    let mut table = u32::try_from(count).unwrap_or(0).to_be_bytes().to_vec();
    let mut body: Vec<u8> = Vec::new();
    let start = 128 + 4 + 12 * count;
    for (sig, data) in &tags {
        while !(start + body.len()).is_multiple_of(4) {
            body.push(0);
        }
        table.extend_from_slice(sig);
        table.extend_from_slice(&u32::try_from(start + body.len()).unwrap_or(0).to_be_bytes());
        table.extend_from_slice(&u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
        body.extend_from_slice(data);
    }
    let size = 128 + table.len() + body.len();
    let mut header = vec![0u8; 128];
    header.splice(0..4, u32::try_from(size).unwrap_or(0).to_be_bytes());
    header.splice(8..9, [2]);
    header.splice(12..16, *b"mntr");
    header.splice(16..20, if rgb { *b"RGB " } else { *b"GRAY" });
    header.splice(20..24, *b"XYZ ");
    header.splice(36..40, *b"acsp");
    [header, table, body].concat()
}

/// Red to blue, and a stitched red, blue, yellow: the shading fixtures' functions.
const RED_BLUE: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>";
const RED_BLUE_YELLOW: &str = "<< /FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> << /FunctionType 2 /Domain [0 1] /C0 [0 0 1] /C1 [1 1 0] /N 1 >>] >>";

/// Shadings of every type (M5 stage 4), under `sh` and as patterns. The oracles agree on them
/// but for a Coons patch's cells (`PDFium` paints each in one flat colour). The pages are 252
/// points a side: whole pixels at 72, 150 and 300 dpi, in floating point too (at 216 `PDFium`'s
/// page comes out a pixel wider), so that no oracle stretches a gradient.
fn shadings(v: &mut Vec<Fixture>) {
    simple_shadings(v);
    mesh_shadings(v);
    shading_patterns(v);
}

/// Types 1 to 3 under `sh`: extended or not, stitched, focal, shrinking, boxed.
fn simple_shadings(v: &mut Vec<Fixture>) {
    // Nine cells of 60 points, each its own shading space.
    let simple = [
        "/ShadingType 2 /Coords [10 0 50 0] /Function 5 0 R",
        "/ShadingType 2 /Coords [20 0 40 0] /Function 5 0 R /Extend [true true]",
        "/ShadingType 2 /Coords [0 0 60 60] /Function 6 0 R /Domain [0.2 0.9] /Extend [false true]",
        "/ShadingType 3 /Coords [30 30 0 30 30 25] /Function 5 0 R",
        "/ShadingType 3 /Coords [20 30 5 35 30 22] /Function 5 0 R /Extend [true true]",
        "/ShadingType 3 /Coords [30 30 28 30 30 8] /Function 6 0 R /Extend [false true]",
        "/ShadingType 3 /Coords [15 30 8 45 30 8] /Function 5 0 R /Extend [true false]",
        "/ShadingType 1 /Domain [0 1 0 1] /Matrix [50 0 10 50 0 5] /Function 7 0 R",
        "/ShadingType 2 /Coords [0 0 60 0] /BBox [5 5 55 35] /Background [0 1 0] /Function 5 0 R",
    ];
    let (mut c, mut names) = (String::new(), String::new());
    for (i, dict) in simple.iter().enumerate() {
        let (x, y) = (5 + 65 * (i % 3), 135 - 65 * (i / 3));
        put(&mut c, format_args!("q 1 0 0 1 {x} {y} cm 0 0 60 60 re W n /S{i} sh Q\n"));
        put(&mut names, format_args!("/S{i} << /ColorSpace /DeviceRGB {dict} >> "));
    }
    v.push(Fixture {
        name: "shading-simple.pdf",
        page: format!("/MediaBox [0 0 252 252] /Resources << /Shading << {names}>> >>"),
        content: c,
        objects: vec![
            RED_BLUE.to_owned(),
            RED_BLUE_YELLOW.to_owned(),
            stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
                "{ 2 copy mul 3 1 roll }",
            ),
        ],
    });
}

/// Appends `values` in hexadecimal, `width` digits each.
fn hex(values: &[u32], width: usize, out: &mut String) {
    for v in values {
        put(out, format_args!("{v:0width$X}"));
    }
}

/// Appends points, in 0 to 100, as pairs of 16-bit coordinates in hexadecimal.
fn points(list: &[(u32, u32)], out: &mut String) {
    for &(x, y) in list {
        hex(&[x * 65535 / 100, y * 65535 / 100], 4, out);
    }
}

/// Types 4 to 7: 8-bit flags, 16-bit coordinates over 0 to 100, 8-bit colours.
fn mesh_shadings(v: &mut Vec<Fixture>) {
    // Type 4: a triangle, then two more sharing an edge each (flags 1 and 2).
    let mut free = String::new();
    for (flag, at, rgb) in [
        (0, (5, 5), [255, 0, 0]),
        (0, (50, 90), [0, 255, 0]),
        (0, (55, 10), [0, 0, 255]),
        (1, (95, 80), [255, 255, 0]),
        (2, (90, 5), [0, 255, 255]),
    ] {
        hex(&[flag], 2, &mut free);
        points(&[at], &mut free);
        hex(&rgb, 2, &mut free);
    }
    // Type 5: three rows of three, coloured through a function.
    let mut lattice = String::new();
    for (i, at) in
        [(5, 5), (50, 15), (95, 5), (10, 50), (55, 45), (90, 55), (5, 95), (45, 85), (95, 95)]
            .into_iter()
            .enumerate()
    {
        points(&[at], &mut lattice);
        hex(&[u32::try_from(i).unwrap_or(0) * 31], 2, &mut lattice);
    }
    let colours = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
    // Type 6: a patch, then one continuing from its second edge (flag 2).
    let mut coons = "00".to_owned();
    points(
        &[
            (5, 5),
            (0, 35),
            (15, 65),
            (5, 95),
            (20, 85),
            (35, 100),
            (50, 95),
            (40, 65),
            (55, 35),
            (50, 5),
            (35, 15),
            (20, 0),
        ],
        &mut coons,
    );
    hex(&colours, 2, &mut coons);
    coons.push_str("02");
    points(
        &[(65, 15), (80, 0), (95, 5), (85, 35), (100, 65), (95, 95), (80, 85), (65, 100)],
        &mut coons,
    );
    hex(&[255, 0, 255, 0, 255, 255], 2, &mut coons);
    // Type 7: a patch whose inner points twist it.
    let mut tensor = "00".to_owned();
    points(
        &[
            (5, 5),
            (5, 35),
            (5, 65),
            (5, 95),
            (35, 95),
            (65, 95),
            (95, 95),
            (95, 65),
            (95, 35),
            (95, 5),
            (65, 5),
            (35, 5),
            (60, 35),
            (35, 60),
            (45, 70),
            (70, 45),
        ],
        &mut tensor,
    );
    hex(&colours, 2, &mut tensor);
    let mesh = |kind: u32, extra: &str, decode: &str, data: &str| {
        stream(
            &format!(
                "/ShadingType {kind} /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 {extra} /Decode [0 100 0 100 {decode}] /Filter /ASCIIHexDecode"
            ),
            &format!("{data}>"),
        )
    };
    let rgb = "0 1 0 1 0 1";
    v.push(Fixture {
        name: "shading-mesh.pdf",
        page: "/MediaBox [0 0 252 252] /Resources << /Shading << /S0 6 0 R /S1 7 0 R >> >>"
            .to_owned(),
        content: "q 1 0 0 1 5 111 cm /S0 sh Q q 1 0 0 1 111 111 cm /S1 sh Q".to_owned(),
        objects: vec![
            RED_BLUE_YELLOW.to_owned(),
            mesh(4, "/BitsPerFlag 8", rgb, &free),
            mesh(5, "/VerticesPerRow 3 /Function 5 0 R", "0 1", &lattice),
        ],
    });
    // The patches larger: at 100 points the oracles' grids disagree by more than a match allows.
    v.push(Fixture {
        name: "shading-patch.pdf",
        page: "/MediaBox [0 0 252 504] /Resources << /Shading << /S0 5 0 R /S1 6 0 R >> >>"
            .to_owned(),
        content: "q 2.4 0 0 2.4 6 258 cm /S0 sh Q q 2.4 0 0 2.4 6 6 cm /S1 sh Q".to_owned(),
        objects: vec![
            mesh(6, "/BitsPerFlag 8", rgb, &coons),
            mesh(7, "/BitsPerFlag 8", rgb, &tensor),
        ],
    });
}

/// Shading patterns: placed by their matrix from the page's (or the form's) own space whatever
/// `cm` does, with a background, in fills and strokes, and at half opacity.
fn shading_patterns(v: &mut Vec<Fixture>) {
    let axial = "/ColorSpace /DeviceRGB /ShadingType 2 /Coords [0 0 60 0] /Function 5 0 R";
    v.push(Fixture {
        name: "shading-patterns.pdf",
        page: format!(
            "/MediaBox [0 0 252 252] /Resources << /ExtGState << /H << /ca 0.5 >> >> /XObject << /F 6 0 R >> /Pattern << /P0 << /PatternType 2 /Matrix [1 0 0 1 10 0] /Shading << {axial} /Extend [true true] >> >> /P1 << /PatternType 2 /Matrix [0.7 0.7 -0.7 0.7 110 110] /Shading << {axial} /Background [0 1 0] >> >> /P2 << /PatternType 2 /Matrix [1 0 0 1 120 0] /Shading << {axial} /BBox [10 0 50 200] >> >> >> >>"
        ),
        content: "/Pattern cs /P0 scn 10 120 70 70 re f q 0.5 0 0 0.5 0 0 cm /P0 scn 20 120 140 100 re f Q /P1 scn 100 120 m 190 120 l 145 190 l f /P2 scn 100 60 90 50 re f /Pattern CS /P0 SCN 8 w 10 45 m 90 45 l 50 15 l S /F Do /H gs 0.8 g 0 0 200 8 re f /Pattern cs /P0 scn 0 0 200 8 re f".to_owned(),
        objects: vec![
            RED_BLUE.to_owned(),
            stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Matrix [0.8 0 0 0.4 105 12] /Resources << /Pattern << /P0 << /PatternType 2 /Matrix [1 0 0 1 20 0] /Shading << {axial} >> >> >> >>"),
                "/Pattern cs /P0 scn 0 0 100 100 re f",
            ),
        ],
    });
}

/// Tiling patterns (M5): each cell of the page its own pattern. The oracles place cells on whole
/// pixels, each by its own rule, so only what both can draw alike is here at full contrast.
fn tilings(v: &mut Vec<Fixture>) {
    let cross = "1 0 0 rg 0 0 5 5 re f 0 0 1 rg 5 5 5 5 re f";
    let patterns = [
        // Cells edge to edge, coloured; the same with gaps, over grey; overlapping; turned.
        ("/PaintType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10", cross),
        ("/PaintType 1 /BBox [0 0 10 10] /XStep 15 /YStep 20", cross),
        (
            "/PaintType 1 /BBox [0 0 20 20] /XStep 15 /YStep 15",
            "0 0.6 0 rg 0 0 20 20 re f 1 1 0 rg 2 2 16 16 re f",
        ),
        (
            "/PaintType 1 /BBox [0 0 12 12] /XStep 12 /YStep 12 /Matrix [0.866 0.5 -0.5 0.866 3 4]",
            "1 0.5 0 rg 0 0 6 12 re f",
        ),
        // Uncoloured, in the colour it is selected with; its own colours are ignored.
        (
            "/PaintType 2 /BBox [0 0 12 12] /XStep 12 /YStep 12",
            "0 1 0 rg 6 0 m 12 6 l 6 12 l 0 6 l f",
        ),
        // A cell larger than what it fills; a mirrored one with a negative step.
        (
            "/PaintType 1 /BBox [0 0 300 300] /XStep 300 /YStep 300",
            "0 0.5 0.5 rg 0 0 300 300 re f 1 g 200 0 20 300 re f 0 110 300 20 re f",
        ),
        (
            "/PaintType 1 /BBox [0 0 16 8] /XStep -16 /YStep 8 /Matrix [1 0 0 -1 0 0]",
            "0.5 0 0.5 rg 0 0 m 16 0 l 0 8 l f",
        ),
    ];
    let (mut c, mut names) = ("0.8 g 0 0 252 84 re f ".to_owned(), String::new());
    let mut objects = Vec::new();
    for (i, (dict, content)) in patterns.iter().enumerate() {
        let (x, y) = (6 + 84 * (i % 3), 174 - 84 * (i / 3));
        let colour = if i == 4 { "/U cs 0.8 0 0.4" } else { "/Pattern cs" };
        put(&mut c, format_args!("{colour} /P{i} scn {x} {y} 72 72 re f "));
        put(&mut names, format_args!("/P{i} {} 0 R ", 5 + i));
        objects.push(stream(
            &format!("/Type /Pattern /PatternType 1 /TilingType 1 {dict} /Resources << >>"),
            content,
        ));
    }
    // At half opacity in a curved path, and as a stroke.
    put(
        &mut c,
        format_args!("/H gs /Pattern cs /P1 scn 90 6 m 162 6 l 126 114 90 78 90 6 c f /N gs "),
    );
    put(&mut c, format_args!("/Pattern CS /P0 SCN 12 w 180 12 m 240 72 l S"));
    v.push(Fixture {
        name: "tiling.pdf",
        page: format!(
            "/MediaBox [0 0 252 252] /Resources << /ExtGState << /H << /ca 0.5 >> /N << /ca 1 >> >> /ColorSpace << /U [/Pattern /DeviceRGB] >> /Pattern << {names}>> >>"
        ),
        content: c,
        objects,
    });
}

/// The blend modes, in the order of the fixtures' cells.
const MODES: [&str; 16] = [
    "Normal",
    "Multiply",
    "Screen",
    "Overlay",
    "Darken",
    "Lighten",
    "ColorDodge",
    "ColorBurn",
    "HardLight",
    "SoftLight",
    "Difference",
    "Exclusion",
    "Hue",
    "Saturation",
    "Color",
    "Luminosity",
];

/// Every blend mode (M6): four colours over four, opaque and at 60 %.
fn blends(v: &mut Vec<Fixture>) {
    let (mut c, mut states) = (String::new(), String::new());
    for (i, mode) in MODES.iter().enumerate() {
        let (x, y) = (6 + 62 * (i % 4), 192 - 62 * (i / 4));
        put(
            &mut states,
            format_args!("/B{i} << /BM /{mode} /ca 1 >> /C{i} << /BM /{mode} /ca 0.6 >> "),
        );
        put(&mut c, format_args!("q 1 0 0 1 {x} {y} cm /B0 gs "));
        for (n, colour) in
            ["0.9 0.3 0.1", "0.1 0.5 0.8", "0.15 0.1 0.2", "0.8 0.85 0.6"].iter().enumerate()
        {
            put(&mut c, format_args!("{colour} rg {} 0 12 48 re f ", 12 * n));
        }
        for (n, colour) in
            ["0.2 0.7 0.3", "0.7 0.6 0.9", "0.5 0.5 0.5", "0.95 0.2 0.6"].iter().enumerate()
        {
            let state = if n % 2 == 0 { 'B' } else { 'C' };
            put(&mut c, format_args!("/{state}{i} gs {colour} rg 0 {} 54 12 re f ", 12 * n));
        }
        put(&mut c, format_args!("Q "));
    }
    v.push(Fixture {
        name: "blend-modes.pdf",
        page: format!("/MediaBox [0 0 252 252] /Resources << /ExtGState << {states}>> >>"),
        content: c,
        objects: vec![],
    });
}

/// Transparency groups (M6): isolated and not, opaque and not, Normal and Multiply, holding things
/// that overlap and one that multiplies; nested; turned; clipped by a curve; with a pattern.
fn groups(v: &mut Vec<Fixture>) {
    let resources = "/Resources << /ExtGState << /M << /BM /Multiply >> /H << /ca 0.5 >> >> /XObject << /F 7 0 R >> >>";
    let form = |attributes: &str, content: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 60 60] /Group << /S /Transparency {attributes} >> {resources}"
            ),
            content,
        )
    };
    let inner = "0.9 0.4 0.2 rg 0 0 40 40 re f /M gs 0.3 0.8 0.9 rg 20 20 40 40 re f";
    let mut c = "0.7 0.9 0.5 rg 0 0 252 100 re f 0.6 0.6 0.9 rg 30 0 60 252 re f ".to_owned();
    for (i, state) in ["N", "H", "M", "HM"].iter().enumerate() {
        let x = 1 + 63 * i;
        put(
            &mut c,
            format_args!("/{state} gs q 1 0 0 1 {x} 190 cm /I Do Q q 1 0 0 1 {x} 128 cm /J Do Q "),
        );
    }
    put(
        &mut c,
        format_args!(
            "/HM gs q 1 0 0 1 1 66 cm /K Do Q /H gs q 0.8 0.6 -0.6 0.8 100 66 cm /J Do Q "
        ),
    );
    put(
        &mut c,
        format_args!("q 130 66 m 190 66 l 160 150 130 126 130 66 c W n 1 0 0 1 130 66 cm /I Do Q "),
    );
    put(&mut c, format_args!("/N gs q 1 0 0 1 1 3 cm /K Do Q /M gs q 1 0 0 1 64 3 cm /L Do Q"));
    v.push(Fixture {
        name: "groups.pdf",
        page: "/MediaBox [0 0 252 252] /Resources << /ExtGState << /N << /BM /Normal /ca 1 >> /H << /BM /Normal /ca 0.5 >> /M << /BM /Multiply /ca 1 >> /HM << /BM /Multiply /ca 0.5 >> >> /XObject << /I 5 0 R /J 6 0 R /K 7 0 R /L 8 0 R >> >>".to_owned(),
        content: c,
        objects: vec![
            form("/I true", inner),
            form("", inner),
            form("", "0.2 0.5 0.2 rg 5 5 25 50 re f /M gs 0.9 0.9 0.3 rg 15 15 40 20 re f"),
            form("/I false", "0.9 0.6 0.6 rg 0 0 30 60 re f /H gs /F Do"),
        ],
    });
}

/// Knockout groups (M6): isolated and not, with opacities, a mode and curves inside; within another
/// group, and holding one that does not knock out. And paths filled and stroked at once by a stroke
/// that lets something through, which are such a group without saying so.
fn knockouts(v: &mut Vec<Fixture>) {
    let states =
        "/M << /BM /Multiply /ca 1 >> /H << /BM /Normal /ca 0.5 >> /HM << /BM /Multiply /ca 0.5 >>";
    let resources =
        format!("/Resources << /ExtGState << {states} >> /XObject << /F 7 0 R /G 5 0 R >> >>");
    let form = |attributes: &str, content: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 60 60] /Group << /S /Transparency {attributes} >> {resources}"
            ),
            content,
        )
    };
    let disc =
        "55 40 m 55 48 48 55 40 55 c 32 55 25 48 25 40 c 25 32 32 25 40 25 c 48 25 55 32 55 40 c f";
    let inner = format!(
        "0.9 0.4 0.2 rg 0 0 40 40 re f /H gs 0.2 0.3 0.9 rg {disc} /M gs 0.3 0.8 0.9 rg 5 20 25 35 re f"
    );
    let mut c = "0.7 0.9 0.5 rg 0 0 252 100 re f 0.6 0.6 0.9 rg 30 0 60 252 re f ".to_owned();
    for (i, state) in ["N", "H", "M"].iter().enumerate() {
        let x = 1 + 63 * i;
        for (y, name) in [(190, "G"), (128, "J"), (66, "K"), (4, "L")] {
            put(&mut c, format_args!("/{state} gs q 1 0 0 1 {x} {y} cm /{name} Do Q "));
        }
    }
    v.push(Fixture {
        name: "knockout.pdf",
        page: format!("/MediaBox [0 0 252 252] /Resources << /ExtGState << /N << /BM /Normal /ca 1 >> {states} >> /XObject << /G 5 0 R /J 6 0 R /K 8 0 R /L 9 0 R >> >>"),
        content: c,
        objects: vec![
            form("/I true /K true", &inner),
            form("/K true", &inner),
            form("", "/H gs 0.2 0.7 0.3 rg 10 10 30 30 re f 25 25 30 30 re f"),
            form("/K true", "0.9 0.4 0.2 rg 0 0 40 40 re f /F Do"),
            form("", "0.9 0.6 0.6 rg 0 0 30 60 re f /H gs /G Do"),
        ],
    });

    let mut c = "0.7 0.9 0.5 rg 0 0 252 126 re f 0.9 0.4 0.2 rg 0.2 0.3 0.9 RG 12 w ".to_owned();
    for (i, state) in ["S", "B", "M", "O"].iter().enumerate() {
        let x = 63 * i;
        put(
            &mut c,
            format_args!(
                "/{state} gs q 1 0 0 1 {x} 126 cm 10 10 42 42 re B Q q 1 0 0 1 {x} 189 cm 10 10 m 52 10 l 31 50 l b* Q "
            ),
        );
        put(
            &mut c,
            format_args!(
                "q 1 0 0 1 {x} 63 cm 10 10 m 52 10 l 52 52 l B Q q 1 0 0 1 {x} 0 cm 10 10 42 42 re f 10 10 42 42 re S Q "
            ),
        );
    }
    v.push(Fixture {
        name: "fill-and-stroke.pdf",
        page: "/MediaBox [0 0 252 252] /Resources << /ExtGState << /S << /CA 0.5 >> /B << /CA 0.6 /ca 0.4 >> /M << /CA 1 /ca 1 /BM /Multiply >> /O << /BM /Normal >> >> >>".to_owned(),
        content: c,
        objects: Vec::new(),
    });
}

/// Soft masks (M6): by opacity and by brightness; over a backdrop; through a transfer function; on
/// a group, on overlapping shapes, on an image; with the transform moved after; and taken off.
fn soft_masks(v: &mut Vec<Fixture>) {
    let form = |attributes: &str, content: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [6 6 54 54] /Group << /S /Transparency {attributes} >> /Resources << /Shading << /S << /ShadingType 2 /ColorSpace /DeviceGray /Coords [6 0 54 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> /ExtGState << /H << /ca 0.4 >> >> >>"
            ),
            content,
        )
    };
    let mut c = "0.85 0.9 1 rg 0 0 252 126 re f ".to_owned();
    let paint = "1 0 0 rg 0 0 60 40 re f 0 0.5 0 rg 20 20 40 40 re f";
    for (i, state) in ["A", "B", "C", "D"].iter().enumerate() {
        let x = 1 + 63 * i;
        put(
            &mut c,
            format_args!(
                "q 1 0 0 1 {x} 190 cm /{state} gs {paint} Q q 1 0 0 1 {x} 128 cm /{state} gs /G Do Q "
            ),
        );
    }
    put(&mut c, format_args!("q 1 0 0 1 1 66 cm /B gs 0.7 0.7 -0.7 0.7 30 0 cm {paint} Q "));
    put(&mut c, format_args!("q 1 0 0 1 64 66 cm /B gs 60 0 0 60 0 0 cm /I Do Q "));
    put(&mut c, format_args!("q 1 0 0 1 127 66 cm /A gs /O gs {paint} Q "));
    put(&mut c, format_args!("q 1 0 0 1 190 66 cm /B gs /M gs {paint} Q "));
    put(&mut c, format_args!("q 1 0 0 1 1 3 cm 0 0 m 60 0 l 30 90 l h W n /B gs {paint} Q "));
    put(&mut c, format_args!("q 1 0 0 1 64 3 cm /C gs /H gs /G Do Q"));
    let invert = "/TR << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    v.push(Fixture {
        name: "soft-masks.pdf",
        page: format!("/MediaBox [0 0 252 252] /Resources << /ExtGState << /A << /SMask << /S /Alpha /G 5 0 R >> >> /B << /SMask << /S /Luminosity /G 6 0 R >> >> /C << /SMask << /S /Luminosity /G 6 0 R /BC [0.5] >> >> /D << /SMask << /S /Luminosity /G 6 0 R {invert} >> >> /O << /SMask /None >> /M << /BM /Multiply >> /H << /ca 0.5 >> >> /XObject << /G 7 0 R /I 8 0 R >> >>"),
        content: c,
        objects: vec![
            form("/CS /DeviceGray", "0 g 6 6 24 48 re f /H gs 30 6 24 48 re f"),
            form("/CS /DeviceGray /I true", "q 6 6 48 32 re W n /S sh Q 0.6 g 6 44 24 10 re f"),
            stream("/Type /XObject /Subtype /Form /BBox [0 0 60 60] /Group << /S /Transparency >> /Resources << >>", paint),
            stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter /ASCIIHexDecode", "00 80 C0 40>"),
        ],
    });
}

/// Transfer functions: none, one for all colours, and one each, over fills, a stroke, an image and
/// a stencil; and `/TR2` before `/TR`. No stencil under a function that inverts: `PDFium` turns the
/// stencil's own samples over with it, painting where nothing should be (seen 2026-12-24).
fn transfer_functions(v: &mut Vec<Fixture>) {
    let mut c = String::new();
    for (i, state) in ["N", "A", "R", "T"].iter().enumerate() {
        let x = 1 + 63 * i;
        for (y, paint) in [
            (190, "1 0.4 0 rg 0 0 60 40 re f 0.2 0.6 0.8 rg 20 20 40 40 re f"),
            (128, "0.1 0.5 0.9 RG 16 w 10 8 m 50 8 l 50 50 l S"),
            (66, "60 0 0 60 0 0 cm /I Do"),
            (4, "0.8 0.2 0.4 rg 60 0 0 60 0 0 cm /M Do"),
        ] {
            if y == 4 && matches!(*state, "R" | "T") {
                continue;
            }
            put(&mut c, format_args!("q /{state} gs 1 0 0 1 {x} {y} cm {paint} Q "));
        }
    }
    let invert = "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    let darken = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2 >>";
    v.push(Fixture {
        name: "transfer-functions.pdf",
        page: format!("/MediaBox [0 0 252 252] /Resources << /ExtGState << /N << /TR /Identity >> /A << /TR {darken} >> /R << /TR [{invert} {darken} {invert} {darken}] >> /T << /TR {darken} /TR2 {invert} >> >> /XObject << /I 5 0 R /M 6 0 R >> >>"),
        content: c,
        objects: vec![
            stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /ASCIIHexDecode", "FF8000 2040C0 00FF80 808080>"),
            stream("/Type /XObject /Subtype /Image /Width 8 /Height 2 /ImageMask true /Filter /ASCIIHexDecode", "0F F0>"),
        ],
    });
}

/// Annotations (M7), on a page turned a quarter: a stamp scaled to its rectangle, one whose matrix
/// turns it, one that does not turn with the page, a group in Multiply, a field in one of its
/// states, over the others; and a hidden one, a popup and a link, which show nothing.
fn annotations(v: &mut Vec<Fixture>) {
    let mark =
        "1 0.8 0.2 rg 0 0 40 20 re f 0.1 0.2 0.6 rg 4 4 12 12 re f 0 0.5 0 RG 3 w 20 4 m 36 16 l S";
    let form = |attributes: &str, content: &str| {
        stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 40 20] {attributes}"), content)
    };
    v.push(Fixture {
        name: "annotations.pdf",
        page: "/MediaBox [0 0 252 252] /Rotate 90 /Resources << >> /Annots [\
            << /Type /Annot /Subtype /Widget /FT /Btn /T (field) /Rect [100 40 140 80] /AS /On /AP << /N << /On 8 0 R /Off 5 0 R >> >> >> \
            << /Type /Annot /Subtype /Stamp /Rect [16 180 136 230] /AP << /N 5 0 R >> >> \
            << /Type /Annot /Subtype /Stamp /Rect [160 150 190 240] /AP << /N 6 0 R >> >> \
            << /Type /Annot /Subtype /Stamp /F 16 /Rect [20 100 60 120] /AP << /N 5 0 R >> >> \
            << /Type /Annot /Subtype /Stamp /Rect [120 20 230 100] /AP << /N 7 0 R >> >> \
            << /Type /Annot /Subtype /Stamp /F 2 /Rect [0 0 252 252] /AP << /N 5 0 R >> >> \
            << /Type /Annot /Subtype /Popup /Rect [0 0 252 252] /AP << /N 5 0 R >> >> \
            << /Type /Annot /Subtype /Link /Rect [0 0 252 252] /Border [0 0 4] >>]"
            .to_owned(),
        content: "0.8 0.9 0.85 rg 0 0 252 126 re f q 0.5 0 0 0.5 0 0 cm 0 0 9 9 re W n".to_owned(),
        objects: vec![
            form("", mark),
            form("/Matrix [0 1 -1 0 300 -70]", mark),
            form(
                "/Group << /S /Transparency >> /Resources << /ExtGState << /M << /BM /Multiply >> >> >>",
                "/M gs 1 0.5 0.7 rg 0 0 40 20 re f 0.4 1 1 rg 10 5 20 10 re f",
            ),
            form("", "1 g 0 0 40 20 re f 0 g 10 5 20 10 re f"),
        ],
    });
}

/// Annotations that bring no appearance and are given one: each kind, in its own colours and in the usual
/// ones, with its line's width and dashes, at half opacity, and one that hides nothing under it.
fn looks(v: &mut Vec<Fixture>) {
    let mut annots = String::new();
    let quad = |x: u32, y: u32| {
        let (right, top) = (x + 70, y + 14);
        format!(
            "/QuadPoints [{x} {top} {right} {top} {x} {y} {right} {y}] /Rect [{x} {y} {right} {top}]"
        )
    };
    let mut add = |more: String| put(&mut annots, format_args!("<< /Type /Annot {more} >> "));
    add("/Subtype /Square /Rect [10 200 80 240] /C [0.8 0 0] /IC [1 0.9 0.6] /BS << /W 4 >>"
        .to_owned());
    add("/Subtype /Square /Rect [90 200 160 240]".to_owned());
    add("/Subtype /Square /Rect [170 200 240 240] /C [0 0.5 0] /IC [0.5] /CA 0.5 /BS << /W 3 /S /D /D [6 3] >>".to_owned());
    add("/Subtype /Circle /Rect [10 150 80 190] /C [0 0 0.8] /Border [0 0 3 [4 2]]".to_owned());
    add("/Subtype /Circle /Rect [90 150 160 190] /IC [0 0.3 0.6 0.1] /BS << /W 0 >>".to_owned());
    add("/Subtype /Ink /Rect [170 150 240 190] /C [0.6 0 0.6] /BS << /W 5 >> /InkList [[172 152 200 188 210 160 238 180] [172 185 190 185]]".to_owned());
    for (x, y, more) in [
        (10, 120, "/Subtype /Highlight"),
        (90, 120, "/Subtype /Highlight /C [0.6 1 0.6] /CA 0.5"),
        (10, 90, "/Subtype /Underline /C [1 0 0]"),
        (90, 90, "/Subtype /StrikeOut"),
        (170, 90, "/Subtype /Squiggly /C [0 0.5 0]"),
    ] {
        add(format!("{more} {}", quad(x, y)));
    }
    v.push(Fixture {
        name: "annotation-looks.pdf",
        page: format!("/MediaBox [0 0 252 252] /Resources << >> /Annots [{annots}]"),
        content: "0.7 0.85 1 rg 0 215 252 10 re f 0 160 252 10 re f 40 80 60 60 re f 0 g 0 126 252 3 re f"
            .to_owned(),
        objects: Vec::new(),
    });
}

/// Form fields that have to be given their looks: text at each side, in several lines, in cells, turned, as
/// large as fits, in another font; each kind of border.
fn fields(v: &mut Vec<Fixture>) {
    let mut annots = String::new();
    let mut add = |more: &str| {
        put(&mut annots, format_args!("<< /Type /Annot /Subtype /Widget /F 4 {more} >> "));
    };
    add("/T (a) /FT /Tx /V (Left) /Rect [10 220 90 240] /MK << /BC [0 0 0.6] >>");
    add(
        "/T (b) /FT /Tx /V (Middle) /Q 1 /Rect [100 220 180 240] /MK << /BC [0.6 0 0] /BG [1 1 0.8] >> /BS << /W 2 >>",
    );
    add("/T (c) /FT /Tx /V (Right) /Q 2 /DA (/Co 9 Tf 0 0.4 0 rg) /Rect [190 220 242 240]");
    add(
        "/T (d) /FT /Tx /Ff 4096 /V (Several lines, of which the first goes on in the next.\\rAnother.) /Rect [10 150 110 210] /MK << /BC [0] >> /BS << /W 1 /S /D /D [4 2] >>",
    );
    add(
        "/T (e) /FT /Tx /Ff 16777216 /MaxLen 6 /V (123456) /Rect [120 190 240 210] /MK << /BC [0] >>",
    );
    add(
        "/T (f) /FT /Tx /V (Fitted) /DA (/He 0 Tf 0.5 0 0.5 rg) /Rect [120 150 240 180] /MK << /BC [0] >> /BS << /W 1 /S /U >>",
    );
    add("/T (g) /FT /Tx /V (Turned) /Rect [10 70 30 140] /MK << /R 90 /BC [0] >>");
    add(
        "/T (h) /FT /Tx /V (Raised) /Rect [40 120 110 140] /MK << /BC [0] /BG [0.8] >> /BS << /W 2 /S /B >>",
    );
    add(
        "/T (i) /FT /Tx /V (Sunken) /Rect [40 90 110 110] /MK << /BC [0] /BG [0.9] >> /BS << /W 2 /S /I >>",
    );
    add("/T (j) /FT /Tx /Ff 8192 /V (secret) /Rect [120 120 240 140] /MK << /BC [0] >>");
    let font = |name: &str| {
        format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>")
    };
    v.push(Fixture {
        name: FIELDS,
        page: format!("/MediaBox [0 0 252 252] /Resources << >> /Annots [{annots}]"),
        content: "0.9 0.95 1 rg 0 0 252 252 re f".to_owned(),
        objects: vec![font("Helvetica"), font("Courier")],
    });
}

/// Layers (optional content): on, off and unlisted ones, ones that say so themselves, rules about several,
/// a form, an image and an annotation of one, marks in marks, and a clip in what is hidden. Each square
/// lies on one that always shows.
fn layers(v: &mut Vec<Fixture>) {
    let layer = |more: &str| format!("<< /Type /OCG /Name (layer) {more} >>");
    let rule = |rule: &str| format!("<< /Type /OCMD {rule} >>");
    let form = |of: &str| {
        let dict = format!("/Type /XObject /Subtype /Form /BBox [0 0 30 30] {of}");
        stream(&dict, "0 0.4 0.8 rg 5 5 20 20 re f")
    };
    let objects = vec![
        layer(""),
        layer(""),
        layer(""),
        layer("/Usage << /View << /ViewState /OFF >> >>"),
        layer("/Usage << /View << /ViewState /ON >> >>"),
        layer("/Intent /Design"),
        rule("/OCGs [5 0 R 6 0 R]"),
        rule("/OCGs [5 0 R 6 0 R] /P /AllOn"),
        rule("/OCGs [5 0 R 6 0 R] /P /AnyOff"),
        rule("/OCGs [5 0 R 6 0 R] /P /AllOff"),
        rule("/OCGs 6 0 R"),
        rule("/OCGs []"),
        rule("/VE [/And 5 0 R [/Not 6 0 R]] /OCGs 6 0 R"),
        rule("/VE [/Or 6 0 R [/Not 5 0 R]]"),
        form("/OC 5 0 R"),
        form("/OC 6 0 R"),
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /OC 6 0 R /Filter /ASCIIHexDecode",
            "007755>",
        ),
        layer("/Usage << /View << /ViewState /ON >> >>"),
    ];
    let mut c = String::new();
    let place = |n: u32| (10 + n % 6 * 40, 210 - n / 6 * 40);
    let square = "0.8 0.1 0.1 rg 5 5 20 20 re f";
    let shown = [
        "/L5 BDC S EMC",
        "/L6 BDC S EMC",
        "/L7 BDC S EMC",
        "/L8 BDC S EMC",
        "/L9 BDC S EMC",
        "/L10 BDC S EMC",
        "/L11 BDC S EMC",
        "/L12 BDC S EMC",
        "/L13 BDC S EMC",
        "/L14 BDC S EMC",
        "/L15 BDC S EMC",
        "/L16 BDC S EMC",
        "/L17 BDC S EMC",
        "/L18 BDC S EMC",
    ];
    for (n, part) in (0u32..).zip(shown) {
        let (x, y) = place(n);
        let part = part.replace(" S ", &format!(" {square} "));
        put(&mut c, format_args!("q 1 0 0 1 {x} {y} cm 0.85 g 0 0 30 30 re f /OC {part} Q "));
    }
    for (n, part) in (14u32..).zip([
        "/F19 Do",
        "/F20 Do",
        "q 20 0 0 20 5 5 cm /F21 Do Q",
        "/OC /L6 BDC /OC /L5 BDC 0 g 0 0 9 9 re f EMC 0 0 30 30 re f EMC 0 0.6 0 rg 9 9 12 12 re f",
        "/OC /L6 BDC 0 0 15 30 re W n EMC 0.6 0 0.6 rg 0 0 30 15 re f",
        "/OC /L5 BDC /Span BMC EMC 0 0.6 0.6 rg 5 5 20 20 re f EMC",
    ]) {
        let (x, y) = place(n);
        put(&mut c, format_args!("q 1 0 0 1 {x} {y} cm 0.85 g 0 0 30 30 re f {part} Q "));
    }
    // The squares 20 and 21 are the annotations'.
    let (x, y) = place(22);
    put(
        &mut c,
        format_args!("q 1 0 0 1 {x} {y} cm 0.85 g 0 0 30 30 re f /OC /L22 BDC {square} EMC Q "),
    );
    let mut names = String::new();
    for n in (5..=18).chain([22]) {
        put(&mut names, format_args!("/L{n} {n} 0 R "));
    }
    v.push(Fixture {
        name: LAYERS,
        page: format!(
            "/MediaBox [0 0 252 252] /Resources << /Properties << {names} >> /XObject << /F19 19 0 R /F20 20 0 R /F21 21 0 R >> >> /Annots [<< /Type /Annot /Subtype /Stamp /Rect [90 90 120 120] /OC 6 0 R /AP << /N 19 0 R >> >> << /Type /Annot /Subtype /Stamp /Rect [130 90 160 120] /OC 5 0 R /AP << /N 19 0 R >> >>]"
        ),
        content: c,
        objects,
    });
}

/// Stencil masks painted in patterns: each kind of pattern, upright, turned, mirrored, at half
/// opacity and through a curved clip. Only what both oracles draw alike: `MuPDF` paints a tiling
/// pattern through a stencil at full opacity whatever the state says, and `PDFium` smooths a
/// stencil enlarged by a few times (seen 2026-12-23).
fn stencils(v: &mut Vec<Fixture>) {
    // An arrow of 8 × 8 samples, the zeros painted.
    let arrow = "FF E7 C3 81 E7 E7 E7 FF>";
    let shading = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 252 252] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>";
    let mut c = "0.9 g 0 0 252 126 re f /Pattern cs ".to_owned();
    for (gs, colour, place) in [
        ("N", "/Pattern cs /S scn", "72 0 0 72 6 174"),
        ("N", "/Pattern cs /T scn", "72 0 0 72 90 174"),
        ("N", "/U cs 0.8 0 0.4 /V scn", "72 0 0 72 174 174"),
        ("N", "/Pattern cs /S scn", "50 50 -50 50 126 72"),
        ("H", "/Pattern cs /S scn", "72 0 0 72 6 6"),
        ("N", "/Pattern cs /T scn", "72 0 0 -72 174 78"),
    ] {
        put(&mut c, format_args!("/{gs} gs {colour} q {place} cm /A Do Q "));
    }
    put(
        &mut c,
        format_args!(
            "/N gs /Pattern cs /S scn q 90 6 m 162 6 l 126 114 90 78 90 6 c W n 72 0 0 72 90 6 cm /A Do Q"
        ),
    );
    let mask =
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true /Filter /ASCIIHexDecode";
    v.push(Fixture {
        name: "stencil-patterns.pdf",
        page: format!(
            "/MediaBox [0 0 252 252] /Resources << /XObject << /A 5 0 R >> /ExtGState << /H << /ca 0.5 >> /N << /ca 1 >> >> /ColorSpace << /U [/Pattern /DeviceRGB] >> /Pattern << /S << /PatternType 2 /Shading {shading} >> /T 6 0 R /V 7 0 R >> >>"
        ),
        content: c,
        objects: vec![
            stream(mask, arrow),
            stream(
                "/Type /Pattern /PatternType 1 /TilingType 1 /PaintType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>",
                "1 0 0 rg 0 0 5 5 re f 0 0 1 rg 5 5 5 5 re f",
            ),
            stream(
                "/Type /Pattern /PatternType 1 /TilingType 1 /PaintType 2 /BBox [0 0 12 12] /XStep 12 /YStep 12 /Resources << >>",
                "0 0 6 12 re f",
            ),
        ],
    });
}

/// Fax images (M5 stage 5): each coding, both polarities, as a mask, damaged, and with fewer rows
/// than the image has. The data is libtiff's (`corpus/raster/fax/PROVENANCE`).
fn faxes(v: &mut Vec<Fixture>) {
    const G4: &str = include_str!("../../../corpus/raster/fax/g4.hex");
    const G3: &str = include_str!("../../../corpus/raster/fax/g3.hex");
    const G3_2D: &str = include_str!("../../../corpus/raster/fax/g3-2d.hex");
    const ALIGNED: &str = include_str!("../../../corpus/raster/fax/g3-aligned.hex");
    let grey = "/ColorSpace /DeviceGray /BitsPerComponent 1";
    let images = [
        (grey, "/K -1", G4),
        (grey, "/K 0 /EndOfLine true /EndOfBlock false", G3),
        (grey, "/K 1 /EndOfLine true /EndOfBlock false", G3_2D),
        (grey, "/K 0 /EncodedByteAlign true /EndOfBlock false", ALIGNED),
        (grey, "/K -1 /BlackIs1 true", G4),
        // A stencil: the drawing's black, in the fill colour.
        ("/ImageMask true", "/K -1", G4),
        ("/ImageMask true /Decode [1 0]", "/K -1 /BlackIs1 true", G4),
        (
            "/ColorSpace [/Indexed /DeviceRGB 1 <0033CCFFEE88>] /BitsPerComponent 1",
            "/K -1 /Rows 120",
            G4,
        ),
    ];
    let (mut c, mut names) = ("0.8 0.2 0 rg ".to_owned(), String::new());
    let mut objects = Vec::new();
    for (i, (dict, parms, data)) in images.iter().enumerate() {
        // At a point a sample, then two: neither sampled between pixels at 72, 150 or 300 dpi.
        let (x, y) = (4 + 168 * (i % 3), 256 - 126 * (i / 3));
        put(&mut c, format_args!("q 163 0 0 120 {x} {y} cm /I{i} Do Q "));
        put(&mut names, format_args!("/I{i} {} 0 R ", 5 + i));
        objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 163 /Height 120 {dict} /Filter [/ASCIIHexDecode /CCITTFaxDecode] /DecodeParms [null << /Columns 163 {parms} >>]"
            ),
            &format!("{}>", data.trim_end()),
        ));
    }
    v.push(Fixture {
        name: "images-fax.pdf",
        page: format!("/MediaBox [0 0 504 384] /Resources << /XObject << {names}>> >>"),
        content: c,
        objects,
    });
}

/// JBIG2 images (M5 stage 6): the standard's own worked example, with its symbols in a stream of
/// their own, as an image, a stencil, a soft mask and an indexed image. (Each feature by itself
/// is in the corpus' `bitmap-*.pdf` and in `crates/jbig2/tests/suite.rs`.)
fn jbig2s(v: &mut Vec<Fixture>) {
    const GLOBALS: &str = include_str!("../../../corpus/raster/jbig2/annex-h-globals.hex");
    const PAGE: &str = include_str!("../../../corpus/raster/jbig2/annex-h.hex");
    let image = |dict: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 64 /Height 56 /BitsPerComponent 1 {dict} /Filter [/ASCIIHexDecode /JBIG2Decode] /DecodeParms [null << /JBIG2Globals 5 0 R >>]"
            ),
            &format!("{}>", PAGE.trim_end()),
        )
    };
    v.push(Fixture {
        name: "images-jbig2.pdf",
        page: "/MediaBox [0 0 288 252] /Resources << /XObject << /A 6 0 R /B 7 0 R /C 8 0 R /D 10 0 R >> >>".to_owned(),
        content: "0.8 0.9 1 rg 0 0 288 252 re f 0.8 0.2 0 rg q 128 0 0 112 8 132 cm /A Do Q q 128 0 0 112 152 132 cm /B Do Q q 128 0 0 112 8 8 cm /C Do Q q 128 0 0 112 152 8 cm /D Do Q".to_owned(),
        objects: vec![
            stream("/Filter /ASCIIHexDecode", &format!("{}>", GLOBALS.trim_end())),
            image("/ColorSpace /DeviceGray"),
            image("/ImageMask true"),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /SMask 9 0 R /Filter /ASCIIHexDecode",
                "007755>",
            ),
            image("/ColorSpace /DeviceGray"),
            image("/ColorSpace [/Indexed /DeviceRGB 1 <0033CCFFEE88>]"),
        ],
    });
}

/// JPEG 2000 images (M5 stage 7), from the suite in `crates/jpx/tests/data`: by the file's own
/// colours and by the dictionary's, with opacity ignored and asked for, through the file's palette
/// and through the dictionary's, and as a soft mask.
fn jpxs(v: &mut Vec<Fixture>) {
    const RGBA: &[u8] =
        include_bytes!("../../jpx/tests/data/kakadu-lossless-rgba-u8-prog1-layers1-res6-mct.jp2");
    const TILED: &[u8] = include_bytes!(
        "../../jpx/tests/data/openjpeg-lossless-rgba-u8-prog2-tile4x2-cblk4x16-tp3-layers3-res2.jp2"
    );
    const INDEXED: &[u8] =
        include_bytes!("../../jpx/tests/data/openjpeg-lossless-indexed-u8-rgb-u8.jp2");
    const GREY: &[u8] =
        include_bytes!("../../jpx/tests/data/kakadu-lossless-gray-u8-prog1-layers1-res6.jp2");
    let hex = |data: &[u8]| -> String {
        data.iter().map(|b| format!("{b:02X}")).chain([">".to_owned()]).collect()
    };
    let image = |dict: &str, data: &[u8]| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 119 /Height 101 {dict} /Filter [/ASCIIHexDecode /JPXDecode]"
            ),
            &hex(data),
        )
    };
    let images = vec![
        image("", RGBA),
        image("/ColorSpace /DeviceRGB /SMaskInData 1", RGBA),
        image("/ColorSpace /DeviceRGB", TILED),
        image("", INDEXED),
        image("/ColorSpace [/Indexed /DeviceRGB 1 <0033CCFFEE88>]", INDEXED),
        image("/ColorSpace /DeviceGray /Decode [1 0]", GREY),
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /SMask 12 0 R /Filter /ASCIIHexDecode",
            "007755>",
        ),
        image("/ColorSpace /DeviceGray", GREY),
    ];
    v.push(Fixture {
        name: "images-jpx.pdf",
        page: "/MediaBox [0 0 504 252] /Resources << /XObject << /I0 5 0 R /I1 6 0 R /I2 7 0 R /I3 8 0 R /I4 9 0 R /I5 10 0 R /I6 11 0 R >> >>".to_owned(),
        content: "0.8 0.9 1 rg 0 0 504 252 re f q 119 0 0 101 8 128 cm /I0 Do Q q 119 0 0 101 132 128 cm /I1 Do Q q 119 0 0 101 256 128 cm /I2 Do Q q 119 0 0 101 380 128 cm /I3 Do Q q 119 0 0 101 8 8 cm /I4 Do Q q 119 0 0 101 132 8 cm /I5 Do Q q 119 0 0 101 256 8 cm /I6 Do Q".to_owned(),
        objects: images,
    });
}
