//! Encodings and glyph names, against values from ISO 32000-2 Annex D and the AGL.

use mainsheet_font::encoding::{Base, unicode};

#[test]
fn the_encodings_select_the_glyphs_annex_d_gives() {
    assert_eq!(Base::Standard.glyph(0x27), Some("quoteright"));
    assert_eq!(Base::Standard.glyph(0xAE), Some("fi"));
    assert_eq!(Base::WinAnsi.glyph(0x80), Some("Euro"));
    assert_eq!(Base::WinAnsi.glyph(0x27), Some("quotesingle"));
    assert_eq!(Base::MacRoman.glyph(0xA5), Some("bullet"));
    assert_eq!(Base::Symbol.glyph(0x61), Some("alpha"));
    assert_eq!(Base::ZapfDingbats.glyph(0x21), Some("a1"));
    assert_eq!(Base::Standard.glyph(0x00), None);
    assert_eq!(Base::MacRoman.code_of("Adieresis"), Some(0x80));
    for (name, base) in [
        (&b"StandardEncoding"[..], Base::Standard),
        (b"WinAnsiEncoding", Base::WinAnsi),
        (b"MacRomanEncoding", Base::MacRoman),
        (b"MacExpertEncoding", Base::MacExpert),
    ] {
        assert_eq!(Base::named(name), Some(base));
    }
    assert_eq!(Base::named(b"Identity-H"), None);
}

#[test]
fn glyph_names_resolve_by_the_agl_rules() {
    assert_eq!(unicode("A"), Some(0x41));
    assert_eq!(unicode("Euro"), Some(0x20AC));
    assert_eq!(unicode("fi"), Some(0xFB01));
    assert_eq!(unicode("uni20AC"), Some(0x20AC));
    assert_eq!(unicode("u1F600"), Some(0x1F600));
    assert_eq!(unicode("a.sc"), Some(0x61), "a suffix is ignored");
    assert_eq!(unicode("f_i"), Some(0x66), "a ligature's first part");
    assert_eq!(unicode("uni20ac"), None, "lower-case hex is not a uni name");
    assert_eq!(unicode("uniD800"), None, "a surrogate");
    assert_eq!(unicode("u110000"), None, "past Unicode");
    assert_eq!(unicode("nosuchglyph"), None);
    assert_eq!(unicode(""), None);
}
