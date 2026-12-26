//! The stand-ins for fonts a document does not embed: which is chosen, and how it is fitted. The
//! module is private to the crate, whose own tests are switched off (they would sit inside the
//! no-panic block), so its source is compiled into this test.
#![expect(clippy::unwrap_used, reason = "a failure is a test failure")]

#[path = "../src/standin.rs"]
mod standin;

use std::rc::Rc;

use mainsheet_font::Fuel;
use standin::{
    Choice, DINGBATS, FACES, FAR, FAR_FROM, Face, GENERIC_SANS, GENERIC_SERIF, SYMBOL, StandIn,
};
use standin::{WIDE, WIDE_FROM, Wanted, usual_order};

fn choice(name: &[u8]) -> Choice {
    Choice::of(&Wanted { name, ..Wanted::default() })
}

fn stand_in(wanted: &Wanted<'_>) -> StandIn {
    let choice = Choice::of(wanted);
    StandIn::new(Rc::new(Face::read(choice.face).unwrap().0), choice)
}

#[test]
fn the_standard_fonts_are_known_by_their_many_spellings() {
    for (name, face) in [
        (&b"Helvetica"[..], 0),
        (b"ArialMT", 0),
        (b"Arial,Bold", 1),
        (b"ABCDEF+Arial-BoldMT", 1),
        (b"Helvetica-Oblique", 2),
        (b"Arial-BoldItalicMT", 3),
        (b"Times New Roman", 4),
        (b"Times-Roman", 4),
        (b"TimesNewRomanPS-BoldMT", 5),
        (b"TimesNewRomanPSMT,Italic", 6),
        (b"Times-BoldItalic", 7),
        (b"CourierNewPSMT", 8),
        (b"CourierStd-Bold", 9),
        (b"Courier-Oblique", 10),
        (b"CourierNew,BoldItalic", 11),
        (b"Symbol", SYMBOL),
        (b"ZapfDingbats", DINGBATS),
        (b"Arial-Black", GENERIC_SANS),
        (b"Verdana", GENERIC_SANS),
    ] {
        assert_eq!(choice(name).face, face, "{}", String::from_utf8_lossy(name));
    }
    let serif = Wanted { name: b"Garamond", flags: 2, ..Wanted::default() };
    assert_eq!(Choice::of(&serif).face, GENERIC_SERIF);
}

#[test]
fn every_bundled_font_reads_and_knows_its_widths() {
    // Helvetica's, Times' and Courier's widths for A, in each style; Symbol's Alpha, the
    // first Dingbat (a1).
    let widths = [667, 722, 667, 722, 722, 722, 611, 667, 600, 600, 600, 600].map(f64::from);
    let families = ["Helvetica", "Times", "Courier"];
    let styles = ["", "-Bold", "-Italic", "-BoldItalic"];
    let names = families.iter().flat_map(|f| styles.iter().map(move |s| format!("{f}{s}")));
    for ((at, name), want) in names.enumerate().zip(widths) {
        let wanted = Wanted { name: name.as_bytes(), ..Wanted::default() };
        assert_eq!(Choice::of(&wanted).face, at, "{name}");
        let font = stand_in(&wanted);
        let gid = font.by_name(b"A").unwrap();
        assert_eq!(font.advance(gid, &mut Fuel::new(1000)), Some(want), "{name}");
    }
    for (name, glyph, want) in
        [(&b"Symbol"[..], &b"Alpha"[..], 722.0), (b"ZapfDingbats", b"a1", 974.0)]
    {
        let font = stand_in(&Wanted { name, ..Wanted::default() });
        let gid = font.by_name(glyph).unwrap();
        assert_eq!(font.advance(gid, &mut Fuel::new(1000)), Some(want));
    }
    // Helvetica's letters reach lower than its lines' feet, and higher than one em is not usual.
    let (low, high) =
        stand_in(&Wanted { name: b"Helvetica", ..Wanted::default() }).reach().unwrap();
    assert!((-0.4..-0.1).contains(&low) && (0.7..1.2).contains(&high), "{low} {high}");
    let own = |name| stand_in(&Wanted { name, ..Wanted::default() }).own_encoding();
    assert!(own(b"Symbol").is_some() && own(b"Arial").is_none());
    assert!(Face::read(FACES.len()).is_none());
}

#[test]
fn every_source_of_glyphs_has_room_for_its_numbers() {
    use mainsheet_font::cff::Font as Cff;
    use mainsheet_font::truetype::Font as TrueType;
    for face in FACES {
        // The two that are not CFF have the letters of Latin 1.
        assert!(Cff::parse(face).map_or(true, |f| f.glyph_count() < WIDE_FROM));
    }
    for face in WIDE {
        assert!(TrueType::parse(face).unwrap().glyph_count() < FAR_FROM - WIDE_FROM);
    }
    assert!(TrueType::parse(FAR).unwrap().glyph_count() < u16::MAX - FAR_FROM);
}

#[test]
fn a_character_nobody_else_has_comes_from_droid_and_fits() {
    let font = stand_in(&Wanted { name: b"Arial", ..Wanted::default() });
    // Han, kana and Hangul are an em wide; half of that where the document says so.
    for name in [&b"uni4E00"[..], b"uni3042", b"uniD55C"] {
        let gid = font.by_name(name).unwrap();
        assert!(gid >= FAR_FROM, "{gid}");
        assert_eq!(font.advance(gid, &mut Fuel::new(1000)), Some(1000.0));
        let (left, right) = reach(&font, name, 1000.0);
        assert!(left >= 0.0 && right <= 1000.0 && right - left > 600.0, "{left} {right}");
        let (left, right) = reach(&font, name, 500.0);
        assert!(left >= 0.0 && right <= 500.0 && right - left > 300.0, "{left} {right}");
    }
    // Those of the last glyphs are numbers too; and what no font has is none.
    assert!(font.by_unicode(0xFFE6).is_some());
    assert_eq!(font.by_unicode(0x10_FFFD), None);
}

/// How far a glyph reaches, left and right.
fn reach(font: &StandIn, name: &[u8], width: f64) -> (f64, f64) {
    use mainsheet_font::Op;
    let gid = font.by_name(name).unwrap();
    let outline = font.outline(gid, width, &mut Fuel::new(100_000)).unwrap();
    let xs = outline.ops.iter().filter_map(|op| match *op {
        Op::MoveTo(p) | Op::LineTo(p) | Op::QuadTo(_, p) | Op::CurveTo(_, _, p) => Some(p.x),
        Op::Close => None,
    });
    xs.fold((f64::MAX, f64::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)))
}

#[test]
fn an_unknown_font_is_fitted_to_the_documents_widths() {
    for flags in [0, 2] {
        let font = stand_in(&Wanted { name: b"Optima", flags, ..Wanted::default() });
        let (narrow, wide) = (reach(&font, b"H", 600.0), reach(&font, b"H", 800.0));
        assert!(narrow.0 >= 0.0 && narrow.1 <= 600.0, "{narrow:?}");
        assert!(wide.1 > narrow.1 + 100.0 && wide.1 <= 800.0, "{wide:?}");
        let bold =
            stand_in(&Wanted { weight: Some(800.0), name: b"Optima", flags, ..Wanted::default() });
        // The letter I is one stem in the sans font: heavier is wider.
        if flags == 0 {
            let stem = |f: &StandIn| {
                let (l, r) = reach(f, b"I", 278.0);
                r - l
            };
            assert!(stem(&bold) > stem(&font) + 20.0);
        }
    }
    // A standard font is drawn as it is.
    let font = stand_in(&Wanted { name: b"Arial", ..Wanted::default() });
    assert_eq!(reach(&font, b"H", 300.0), reach(&font, b"H", 900.0));
}

#[test]
fn a_character_the_fonts_lack_comes_from_liberation_and_fits() {
    let font = stand_in(&Wanted { name: b"Arial", ..Wanted::default() });
    // Cyrillic zhe (afii10072), 669 thousandths wide in Liberation Sans.
    let (left, right) = reach(&font, b"afii10072", 300.0);
    assert!(left >= -5.0 && right <= 305.0 && right > 250.0, "{left} {right}");
    let (left, right) = reach(&font, b"afii10072", 1669.0);
    assert!(left > 480.0 && right < 1190.0, "{left} {right}");
}

#[test]
fn glyph_numbers_alone_are_read_in_arials_order() {
    for (gid, c) in [
        (3, ' '),
        (36, 'A'),
        (68, 'a'),
        (97, '~'),
        (98, 'Ä'),
        (171, '…'),
        (172, 'À'),
        (207, 'Ó'),
        (209, 'Ò'),
        (223, 'ˇ'),
        (224, 'Ł'),
        (255, 'đ'),
    ] {
        assert_eq!(usual_order(gid), Some(u32::from(c)), "{gid}");
    }
    assert_eq!(usual_order(2), None);
    assert_eq!(usual_order(256), None);
}

#[test]
fn a_font_named_bold_is_bold_whatever_stem_it_states() {
    // Many writers give every font the same stem: 78 says 390, regular.
    let weight = |name, stem| Choice::of(&Wanted { name, stem: Some(stem), ..Wanted::default() });
    assert_eq!(weight(b"Verdana-Bold", 78.0), weight(b"Verdana-Bold", 140.0));
    assert_ne!(weight(b"Verdana-Bold", 78.0), weight(b"Verdana", 78.0));
    // A stated weight above medium holds.
    assert_ne!(weight(b"Optima-Bold", 120.0), weight(b"Optima-Bold", 78.0));
}
