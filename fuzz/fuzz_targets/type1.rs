//! Type 1 fonts on arbitrary bytes: parsing (clear text, eexec, PFB), the encoding, and
//! charstrings under a small fuel. Never a panic, and the fuel bounds the work.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_font::Fuel;
use mainsheet_font::type1::Font;

fuzz_target!(|data: &[u8]| {
    let Ok(font) = Font::parse(data, None) else { return };
    for code in [0u8, 0x41, 0xC2, 0xFF] {
        let _ = font.glyph_by_code(code);
    }
    for g in 0..64u16 {
        let _ = font.outline(g, &mut Fuel::new(1 << 14));
        let _ = font.advance(g, &mut Fuel::new(1 << 14));
    }
});
