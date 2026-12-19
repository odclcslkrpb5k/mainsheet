//! TrueType fonts on arbitrary bytes: parsing, every character map, and outlines under a small
//! fuel. Never a panic, and the fuel bounds the work.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_font::Fuel;
use mainsheet_font::truetype::{CmapKind, Font};

fuzz_target!(|data: &[u8]| {
    let Ok(font) = Font::parse(data) else { return };
    for kind in
        [CmapKind::WindowsUnicode, CmapKind::WindowsSymbol, CmapKind::MacRoman, CmapKind::Unicode]
    {
        for code in [0u32, 0x20, 0x41, 0xF041, 0xFFFF, 0x1_F600] {
            let _ = font.lookup(kind, code);
        }
    }
    for gid in 0..font.glyph_count().min(64) {
        let _ = font.advance(gid);
        let _ = font.outline(gid, &mut Fuel::new(1 << 14));
    }
});
