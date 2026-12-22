//! The shading and tiling fuzz targets' documents (`fuzz/fuzz_targets`), made here so that the
//! committed seeds replay through the same code as ordinary tests (`tests/shading.rs`,
//! `tests/tiling.rs`).

/// The values a mesh's bit counts may have, and one (3) they may not.
const BITS: [u8; 8] = [1, 2, 4, 8, 12, 16, 32, 3];
/// Bytes that describe the shading; the mesh's data follows them.
const HEADER: usize = 14;

/// A document drawing one shading the input describes, on a page of 64 points a side. Byte 0 picks the type
/// (its low three bits), whether it is a pattern (8), has a function (16) and a `BBox` (32);
/// bytes 1 to 3 the bit counts, byte 4 the vertices in a row, bytes 5 to 12 the geometry's
/// numbers (-128 to 127) and byte 13 the colour space; the rest is a mesh's data.
#[must_use]
pub fn exercise_shading(data: &[u8]) -> Vec<u8> {
    let byte = |i: usize| data.get(i).copied().unwrap_or(0);
    let bits = |i: usize| BITS.get(usize::from(byte(i) % 8)).copied().unwrap_or(8);
    let number = |i: usize| i8::from_le_bytes([byte(i.saturating_add(5))]);
    let head = byte(0);
    let kind = (head % 8 % 7).saturating_add(1);
    let (space, components) = match byte(13) % 4 {
        0 => ("/DeviceGray", 1),
        1 => ("/DeviceRGB", 3),
        2 => ("/DeviceCMYK", 4),
        _ => ("[/Indexed /DeviceRGB 1 <FF000000FF00>]", 1),
    };
    let (n0, n1, n2, n3) = (number(0), number(1), number(2), number(3));
    let (n4, n5, n6, n7) = (number(4), number(5), number(6), number(7));
    let function = match (head & 16 != 0, kind) {
        (_, 1) => "/Function 6 0 R",
        (true, _) => "/Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>",
        (false, _) => "",
    };
    let bbox = if head & 32 != 0 { format!("/BBox [{n4} {n5} {n6} {n7}]") } else { String::new() };
    let place = match kind {
        1 => format!("/Matrix [{n0} {n1} {n2} {n3} {n4} {n5}]"),
        2 => format!("/Coords [{n0} {n1} {n2} {n3}] /Extend [{} true]", n4 > 0),
        3 => format!("/Coords [{n0} {n1} {n2} {n3} {n4} {n5}] /Extend [{} true]", n6 > 0),
        _ => {
            let ranges = "0 1 ".repeat(if function.is_empty() { components } else { 1 });
            format!("/Decode [{n0} {n1} {n2} {n3} {ranges}]")
        }
    };
    let content = if head & 8 != 0 { "/Pattern cs /P0 scn 4 4 50 50 re f" } else { "/S0 sh" };
    let mesh = data.get(HEADER..).unwrap_or_default();
    let mut file = format!(
        "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 64 64] /Contents 4 0 R \
         /Resources << /Shading << /S0 5 0 R >> \
         /Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >> >> >> endobj\n\
         4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
         6 0 obj << /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1] /Length 9 >> stream\n\
         {{dup exch}}\nendstream endobj\n\
         5 0 obj << /ShadingType {kind} /ColorSpace {space} /Background [0.5 0.5 0.5 0.5] \
         /BitsPerCoordinate {} /BitsPerComponent {} /BitsPerFlag {} /VerticesPerRow {} \
         {function} {bbox} {place} /Length {} >> stream\n",
        content.len(),
        bits(1),
        bits(2),
        bits(3),
        byte(4),
        mesh.len()
    )
    .into_bytes();
    file.extend_from_slice(mesh);
    file.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n");

    file
}

/// Bytes that describe the pattern; its content follows them.
const TILING_HEADER: usize = 13;

/// A document filling a page of 64 points a side with the tiling pattern the input describes:
/// byte 0 whether it is coloured (1), in a circle rather than a square (2), and finely scaled
/// (4); bytes 1 to 4 its box, 5 and 6 its steps and 7 to 12 its matrix (-128 to 127; the steps and
/// the matrix's first four in sixteenths; the box, steps and offset a sixteenth of that when
/// finely scaled); the rest its content.
/// The content can paint with the pattern itself (`/P0`) and with a form that does (`/X0`).
#[must_use]
pub fn exercise_tiling(data: &[u8]) -> Vec<u8> {
    let byte = |i: usize| data.get(i).copied().unwrap_or(0);
    let head = byte(0);
    let unit = if head & 4 != 0 { 1.0 / 16.0 } else { 1.0 };
    let whole = |i: usize| f64::from(i8::from_le_bytes([byte(i)])) * unit;
    let step = |i: usize| whole(i) / 16.0;
    let turn = |i: usize| f64::from(i8::from_le_bytes([byte(i)])) / 16.0;
    let paint_type = if head & 1 != 0 { 1 } else { 2 };
    let shape = if head & 2 != 0 {
        "4 32 m 4 4 60 4 60 32 c 60 60 4 60 4 32 c f"
    } else {
        "4 4 56 56 re f"
    };
    let content = format!("/U cs 0 0.5 1 /P0 scn {shape}");
    let cell = data.get(TILING_HEADER..).unwrap_or_default();
    let resources = "/Resources << /Pattern << /P0 5 0 R >> /XObject << /X0 6 0 R >> \
        /ColorSpace << /U [/Pattern /DeviceRGB] >> >>";
    let mut file = format!(
        "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 64 64] /Contents 4 0 R {resources} \
         >> endobj\n4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
         6 0 obj << /Subtype /Form /BBox [0 0 64 64] {resources} /Length 34 >> stream\n\
         /Pattern cs /P0 scn 0 0 64 64 re f\nendstream endobj\n\
         5 0 obj << /PatternType 1 /PaintType {paint_type} /TilingType 1 {resources} \
         /BBox [{} {} {} {}] /XStep {} /YStep {} /Matrix [{} {} {} {} {} {}] /Length {} >> \
         stream\n",
        content.len(),
        whole(1),
        whole(2),
        whole(3),
        whole(4),
        step(5),
        step(6),
        turn(7),
        turn(8),
        turn(9),
        turn(10),
        whole(11),
        whole(12),
        cell.len()
    )
    .into_bytes();
    file.extend_from_slice(cell);
    file.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n");
    file
}
