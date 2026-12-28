//! CRC-32 (ISO 3309), as zip has it. From paranoid-png's `chunks.rs` (MIT, the same owner).

/// Tables for eight bytes at a time: table 0 is that of one byte; table k takes a byte through k more
/// zero bytes.
const TABLES: [[u32; 256]; 8] = tables();

const fn tables() -> [[u32; 256]; 8] {
    // The polynomial of ISO 3309 and ITU-T V.42, bits reversed (APPNOTE 4.4.7).
    const POLYNOMIAL: u32 = 0xEDB8_8320;
    let mut tables = [[0u32; 256]; 8];
    let mut n = 0usize;
    while n < 256 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "n < 256 in a const fn, where From is not callable"
        )]
        let mut c = n as u32;
        let mut k = 0u32;
        while k < 8 {
            c = if c & 1 == 1 { POLYNOMIAL ^ (c >> 1) } else { c >> 1 };
            k = k.wrapping_add(1);
        }
        #[expect(clippy::indexing_slicing, reason = "n < 256, the table's length, in a const fn")]
        {
            tables[0][n] = c;
        }
        n = n.wrapping_add(1);
    }
    let mut t = 1usize;
    while t < 8 {
        let mut n = 0usize;
        while n < 256 {
            #[expect(
                clippy::indexing_slicing,
                clippy::as_conversions,
                clippy::arithmetic_side_effects,
                reason = "1 <= t < 8 and n < 256, the tables' sizes, and a byte's index, in a const fn"
            )]
            {
                let previous = tables[t - 1][n];
                tables[t][n] = (previous >> 8) ^ tables[0][(previous & 0xFF) as usize];
            }
            n = n.wrapping_add(1);
        }
        t = t.wrapping_add(1);
    }
    tables
}

/// Table `t`'s entry for `byte`.
fn entry(t: usize, byte: u8) -> u32 {
    TABLES.get(t).and_then(|table| table.get(usize::from(byte))).copied().unwrap_or(0)
}

pub(crate) fn crc32(data: &[u8]) -> u32 {
    let mut c = u32::MAX;
    let (words, rest) = data.as_chunks::<8>();
    for word in words {
        let [a0, a1, a2, a3, b0, b1, b2, b3] = *word;
        let [x0, x1, x2, x3] = (c ^ u32::from_le_bytes([a0, a1, a2, a3])).to_le_bytes();
        c = entry(7, x0)
            ^ entry(6, x1)
            ^ entry(5, x2)
            ^ entry(4, x3)
            ^ entry(3, b0)
            ^ entry(2, b1)
            ^ entry(1, b2)
            ^ entry(0, b3);
    }
    for &byte in rest {
        let [low, ..] = (c ^ u32::from(byte)).to_le_bytes();
        c = entry(0, low) ^ (c >> 8);
    }
    c ^ u32::MAX
}
