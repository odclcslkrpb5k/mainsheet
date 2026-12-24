//! CFF fonts on arbitrary bytes: parsing, the encodings and charsets, and Type 2 charstrings
//! under a small fuel. Never a panic, and the fuel bounds the work.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_font::Fuel;
use mainsheet_font::cff::Font;

fuzz_target!(|data: &[u8]| {
    let Ok(font) = Font::parse(data) else { return };
    for code in [0u8, 0x20, 0x41, 0xC2, 0xFF] {
        let _ = font.glyph_by_code(code);
    }
    let _ = font.glyph_by_name(b"A");
    let _ = font.glyph_by_cid(1);
    for gid in 0..font.glyph_count().min(64) {
        let _ = font.outline(gid, &mut Fuel::new(1 << 14));
        let _ = font.advance(gid, &mut Fuel::new(1 << 14));
    }
});
