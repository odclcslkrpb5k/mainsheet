//! ICC profiles of the matrix-and-curve kind, converted as `PDFium` converts them: the colour
//! probe's two profiles (an Adobe-RGB-like profile with gamma 2.2, and a linear grey), whose
//! colours `PDFium` drew (M5 stage 3, 2026-12-21), and the profiles not read.
#![expect(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a test building its own profiles: small known values"
)]

use mainsheet_color::icc::Profile;

fn s15f16(v: f32) -> [u8; 4] {
    let fixed = (f64::from(v) * 65536.0).round();
    i32::try_from(fixed as i64).unwrap_or(0).to_be_bytes()
}

/// A minimal ICC v2 display profile: RGB with Adobe RGB (1998) colorants adapted to D50 and
/// gamma-2.2 curves, or grey with a linear curve; `class`, `space` and `pcs` as given.
fn profile(rgb: bool) -> Vec<u8> {
    let xyz = |x: f32, y: f32, z: f32| {
        [&b"XYZ \0\0\0\0"[..], &s15f16(x), &s15f16(y), &s15f16(z)].concat()
    };
    let curv = |gamma: f32| {
        let g = u16::try_from((f64::from(gamma) * 256.0).round() as i64).unwrap_or(0);
        [&b"curv\0\0\0\0"[..], &1u32.to_be_bytes(), &g.to_be_bytes(), &[0, 0]].concat()
    };
    let mut tags: Vec<([u8; 4], Vec<u8>)> = vec![(*b"wtpt", xyz(0.9642, 1.0, 0.8249))];
    if rgb {
        tags.push((*b"rXYZ", xyz(0.6097, 0.3111, 0.0195)));
        tags.push((*b"gXYZ", xyz(0.2053, 0.6257, 0.0609)));
        tags.push((*b"bXYZ", xyz(0.1492, 0.0632, 0.7446)));
        for sig in [*b"rTRC", *b"gTRC", *b"bTRC"] {
            tags.push((sig, curv(2.2)));
        }
    } else {
        tags.push((*b"kTRC", curv(1.0)));
    }
    let mut table = u32::try_from(tags.len()).unwrap().to_be_bytes().to_vec();
    let mut body = Vec::new();
    let start = 128 + 4 + 12 * tags.len();
    for (sig, data) in &tags {
        while !(start + body.len()).is_multiple_of(4) {
            body.push(0);
        }
        table.extend_from_slice(sig);
        table.extend_from_slice(&u32::try_from(start + body.len()).unwrap().to_be_bytes());
        table.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
        body.extend_from_slice(data);
    }
    let size = 128 + table.len() + body.len();
    let mut header = vec![0u8; 128];
    header[..4].copy_from_slice(&u32::try_from(size).unwrap().to_be_bytes());
    header[8] = 2;
    header[12..16].copy_from_slice(b"mntr");
    header[16..20].copy_from_slice(if rgb { b"RGB " } else { b"GRAY" });
    header[20..24].copy_from_slice(b"XYZ ");
    header[36..40].copy_from_slice(b"acsp");
    [header, table, body].concat()
}

#[test]
fn matrix_profiles_convert_as_pdfium_drew_them() {
    let wide = Profile::parse(&profile(true)).unwrap();
    assert_eq!(wide.components(), 3);
    // The probe's patches, as fill colours: PDFium drew these.
    assert_eq!(wide.colour_to_srgb(&[0.5, 0.5, 0.5]), [128, 128, 128]);
    assert_eq!(wide.colour_to_srgb(&[1.0, 0.0, 0.0]), [255, 0, 0]);
    assert_eq!(wide.colour_to_srgb(&[0.0, 1.0, 0.0]), [0, 255, 0]);
    let got = wide.colour_to_srgb(&[0.2, 0.6, 0.9]);
    let pdfium = [0u8, 154, 232];
    assert!(got.iter().zip(pdfium).all(|(g, p)| g.abs_diff(p) <= 1), "{got:?} vs {pdfium:?}");
    let grey = Profile::parse(&profile(false)).unwrap();
    assert_eq!(grey.components(), 1);
    assert_eq!(grey.colour_to_srgb(&[0.5]), [187, 187, 187]);
    assert_eq!(grey.colour_to_srgb(&[0.2]), [124, 124, 124]);
}

#[test]
fn profiles_it_cannot_convert_are_not_read() {
    let good = profile(true);
    assert!(Profile::parse(b"not an ICC profile at all").is_none());
    // Cut short, a wrong signature, a declared size past the data.
    assert!(Profile::parse(&good[..good.len() - 1]).is_none());
    let mut bad = good.clone();
    bad[36] = b'x';
    assert!(Profile::parse(&bad).is_none());
    // A CMYK (table-based) profile, and a Lab connection space.
    let mut cmyk = good.clone();
    cmyk[16..20].copy_from_slice(b"CMYK");
    assert!(Profile::parse(&cmyk).is_none());
    let mut lab = good;
    lab[20..24].copy_from_slice(b"Lab ");
    assert!(Profile::parse(&lab).is_none());
}

#[test]
fn every_fuzz_seed_keeps_the_invariants() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/icc");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        #[expect(clippy::disallowed_methods, reason = "a test reads its committed seeds")]
        let data = std::fs::read(&path).unwrap();
        mainsheet_color::exercise_icc(&data).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        count += 1;
    }
    assert!(count >= 3, "only {count} seeds replayed from {}", dir.display());
}
