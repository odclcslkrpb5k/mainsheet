//! The predefined `CMaps`: all of them are there, and select what they should; and what the glyphs say.

use mainsheet_cmap::{CMap, Characters, Space, Width, ordering};

/// The names of ISO 32000-2 table 116, but the identities.
const NAMES: [&str; 59] = [
    "GB-EUC-H",
    "GB-EUC-V",
    "GBpc-EUC-H",
    "GBpc-EUC-V",
    "GBK-EUC-H",
    "GBK-EUC-V",
    "GBKp-EUC-H",
    "GBKp-EUC-V",
    "GBK2K-H",
    "GBK2K-V",
    "UniGB-UCS2-H",
    "UniGB-UCS2-V",
    "UniGB-UTF16-H",
    "UniGB-UTF16-V",
    "B5pc-H",
    "B5pc-V",
    "HKscs-B5-H",
    "HKscs-B5-V",
    "ETen-B5-H",
    "ETen-B5-V",
    "ETenms-B5-H",
    "ETenms-B5-V",
    "CNS-EUC-H",
    "CNS-EUC-V",
    "UniCNS-UCS2-H",
    "UniCNS-UCS2-V",
    "UniCNS-UTF16-H",
    "UniCNS-UTF16-V",
    "83pv-RKSJ-H",
    "90ms-RKSJ-H",
    "90ms-RKSJ-V",
    "90msp-RKSJ-H",
    "90msp-RKSJ-V",
    "90pv-RKSJ-H",
    "Add-RKSJ-H",
    "Add-RKSJ-V",
    "EUC-H",
    "EUC-V",
    "Ext-RKSJ-H",
    "Ext-RKSJ-V",
    "H",
    "V",
    "UniJIS-UCS2-H",
    "UniJIS-UCS2-V",
    "UniJIS-UCS2-HW-H",
    "UniJIS-UCS2-HW-V",
    "UniJIS-UTF16-H",
    "UniJIS-UTF16-V",
    "KSC-EUC-H",
    "KSC-EUC-V",
    "KSCms-UHC-H",
    "KSCms-UHC-V",
    "KSCms-UHC-HW-H",
    "KSCms-UHC-HW-V",
    "KSCpc-EUC-H",
    "UniKS-UCS2-H",
    "UniKS-UCS2-V",
    "UniKS-UTF16-H",
    "UniKS-UTF16-V",
];

/// The CIDs of `bytes` in the `CMap` `name`.
fn cids(name: &str, mut bytes: &[u8]) -> Vec<u32> {
    let map = CMap::named(name.as_bytes()).unwrap_or_default();
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let (code, length) = map.next_code(bytes);
        out.push(map.cid(code));
        bytes = bytes.get(length..).unwrap_or_default();
    }
    out
}

#[test]
fn every_predefined_cmap_is_there() {
    for name in NAMES {
        let map = CMap::named(name.as_bytes()).unwrap_or_else(|| panic!("no {name}"));
        assert!(!map.spaces.is_empty() && !map.ranges.is_empty(), "{name}");
        assert_eq!(map.vertical, name.ends_with('V'), "{name}");
    }
    for name in ["", "h", "UniJIS-UTF16", "90ms-RKSJ-H ", "Adobe-Japan1-2"] {
        assert!(CMap::named(name.as_bytes()).is_none(), "{name:?}");
    }
}

#[test]
fn they_select_what_adobes_collections_have() {
    // A Latin letter of one byte, then kana and kanji of two: by the collections' own charts.
    assert_eq!(cids("90ms-RKSJ-H", b"A\x82\xa0\x88\x9f"), [264, 843, 1125]);
    assert_eq!(cids("90msp-RKSJ-H", b"A"), [34]);
    assert_eq!(cids("EUC-H", b"\xa4\xa2\xb0\xa1"), [843, 1125]);
    assert_eq!(cids("H", b"\x24\x22\x30\x21"), [843, 1125]);
    assert_eq!(cids("UniJIS-UTF16-H", b"\x30\x42\x4e\x9c\xd8\x40\xdc\x0b"), [843, 1125, 13839]);
    // A comma stands elsewhere where writing runs downwards; the rest is the base's.
    assert_eq!(cids("UniJIS-UTF16-V", b"\x30\x01\x30\x42"), [7887, 843]);
    assert_eq!(cids("UniJIS-UTF16-H", b"\x30\x01"), [634]);
    assert_eq!(cids("GBK-EUC-H", b"\xb0\xa1"), cids("UniGB-UTF16-H", b"\x55\x4a"));
    assert_eq!(cids("ETen-B5-H", b"\xa4\x40"), cids("UniCNS-UTF16-H", b"\x4e\x00"));
    assert_eq!(cids("KSCms-UHC-H", b"\xb0\xa1"), cids("UniKS-UTF16-H", b"\xac\x00"));
}

#[test]
fn a_documents_own_cmap_may_build_on_one() {
    let own = b"/90ms-RKSJ-H usecmap 1 begincidchar <82A0> 7 endcidchar";
    let Some(map) = CMap::parse(own) else { panic!("refused") };
    assert_eq!([map.cid(0x82a0), map.cid(0x82a2), map.cid(0x41)], [7, 845, 264]);
}

#[test]
fn the_glyphs_of_a_collection_say_their_characters() {
    let said = |ordering: &[u8], cid: u32| {
        Characters::of(ordering).and_then(|c| c.said(cid)).and_then(char::from_u32)
    };
    // Wide and half as wide; and a glyph that is one and a radical by itself is read as one.
    assert_eq!(
        [said(b"Japan1", 843), said(b"Japan1", 34), said(b"Japan1", 264)],
        [Some('あ'), Some('A'), Some('A')]
    );
    let one = cids("UniJIS-UTF16-H", b"\x4e\x00\x2f\x00");
    assert_eq!(one.first(), one.last());
    assert_eq!(one.first().and_then(|cid| said(b"Japan1", *cid)), Some('一'));
    assert_eq!(said(b"Japan1", 13839), Some('\u{2000b}'));
    for (ordering, name, character) in [
        (&b"GB1"[..], "UniGB-UTF16-H", '啊'),
        (b"CNS1", "UniCNS-UTF16-H", '一'),
        (b"Korea1", "UniKS-UTF16-H", '가'),
    ] {
        let code = u16::try_from(u32::from(character)).unwrap_or(0).to_be_bytes();
        let cid = cids(name, &code).first().copied().unwrap_or(0);
        assert_eq!(said(ordering, cid), Some(character));
    }
    // The letters of half the width have no character of their own.
    for (ordering, name) in [
        (&b"GB1"[..], "GBK-EUC-H"),
        (b"CNS1", "ETen-B5-H"),
        (b"Japan1", "90ms-RKSJ-H"),
        (b"Korea1", "KSCms-UHC-HW-H"),
    ] {
        let letter = cids(name, b"g").first().copied().unwrap_or(0);
        assert_eq!(said(ordering, letter), Some('g'), "{name}");
        let width = |cid| Characters::of(ordering).map(|c| c.width(cid));
        let wide = cids(name, b"\xb0\xa1").first().copied().unwrap_or(0);
        assert_eq!([width(letter), width(1)], [Some(Width::Half), Some(Width::Own)], "{name}");
        if ordering != b"Japan1" {
            assert_eq!(width(wide), Some(Width::Whole), "{name}");
        }
    }
    // Kana of half the width, the space of the whole, and a kanji.
    let width = |cid| Characters::of(b"Japan1").map(|c| c.width(cid));
    assert_eq!([327, 633, 1125].map(width), [Width::Half, Width::Whole, Width::Whole].map(Some));
    assert!(Characters::of(b"Identity").is_none());
}

#[test]
fn each_belongs_to_a_collection() {
    for name in NAMES {
        let of = ordering(name.as_bytes());
        let wanted: &[u8] = match name.split(['-', '2']).next().unwrap_or("") {
            "GB" | "GBpc" | "GBK" | "GBKp" | "UniGB" => b"GB1",
            "B5pc" | "HKscs" | "ETen" | "ETenms" | "CNS" | "UniCNS" => b"CNS1",
            "KSC" | "KSCms" | "KSCpc" | "UniKS" => b"Korea1",
            _ => b"Japan1",
        };
        assert_eq!(of, Some(wanted), "{name}");
    }
    assert_eq!(ordering(b"Identity-H"), None);
}

#[test]
fn one_may_be_put_together() {
    let base = CMap::named(b"90ms-RKSJ-H");
    let Some(map) = CMap::build(base.as_ref(), &[], &[(0x82a0, 0x82a0, 7)], true) else {
        panic!("refused")
    };
    assert_eq!([map.cid(0x82a0), map.cid(0x82a2), map.cid(0x41)], [7, 845, 264]);
    assert!(map.vertical);
    // Codes of one byte and of two, of which each byte is within its bounds.
    let spaces: Vec<Space> = [Space::of(b"\x00", b"\x7f"), Space::of(b"\x80\x30", b"\xff\x39")]
        .into_iter()
        .flatten()
        .collect();
    let Some(map) = CMap::build(None, &spaces, &[(0x8030, 0x8039, 5)], false) else {
        panic!("refused")
    };
    assert_eq!([map.next_code(b"A0"), map.next_code(b"\x810")], [(0x41, 1), (0x8130, 2)]);
    assert_eq!([map.cid(0x8032), map.cid(0x41)], [7, 0]);
    // No code space, too many of them, and bounds that are not alike.
    assert!(CMap::build(None, &[], &[(0, 1, 2)], false).is_none());
    assert!(CMap::build(None, &spaces.repeat(200), &[], false).is_none());
    assert!(Space::of(b"\x00", b"\x00\x01").is_none() && Space::of(b"", b"").is_none());
}
