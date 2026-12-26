//! Shadings (ISO 32000-2 §8.7.4), under `sh` and as patterns: what they paint, what they leave,
//! and what a damaged one does. Their colours are checked against both oracles by
//! `tools/raster-check` (`corpus/raster/shading-*.pdf`).

mod support;

use mainsheet_pdf_interp::{Feature, Options, Rendered};
use support::{circle, document, render, stream};

const WHITE: [u8; 3] = [255, 255, 255];
const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
/// Red to blue.
const FUNCTION: &str = "/Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>";

/// A Letter page of `content` whose /S0 is `shading` and /P0 a pattern of it, at 72 dpi.
fn page(content: &str, shading: &str, objects: &[Vec<u8>]) -> Rendered {
    let resources = format!(
        "<< /Shading << /S0 {shading} >> /Pattern << /P0 << /PatternType 2 /Shading {shading} /Matrix [1 0 0 1 100 0] >> /P1 << /PatternType 7 >> >> >>"
    );
    render(&document(content.as_bytes(), &resources, objects), &Options::default())
}

/// The colour at `(x, y)` in points from the page's lower left.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn at(r: &Rendered, x: u32, y: u32) -> [u8; 3] {
    r.pixmap.pixel(x, 791 - y).unwrap().0
}

fn axial(more: &str) -> String {
    format!("<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [100 0 300 0] {FUNCTION} {more} >>")
}

#[test]
fn an_axial_shading_runs_along_its_axis_and_extends_only_when_asked() {
    let r = page("/S0 sh", &axial(""), &[]);
    assert!(r.features.is_empty(), "{}", r.features);
    let [red, green, blue] = at(&r, 200, 400);
    assert!((126..=129).contains(&red) && green == 0 && (126..=129).contains(&blue));
    assert_eq!((at(&r, 90, 400), at(&r, 310, 400)), (WHITE, WHITE));
    let r = page("/S0 sh", &axial("/Extend [true false]"), &[]);
    assert_eq!((at(&r, 90, 400), at(&r, 310, 400)), (RED, WHITE));
    let r = page("/S0 sh", &axial("/Extend [false true]"), &[]);
    assert_eq!(at(&r, 90, 400), WHITE);
    // The last of the 256 steps, one short of the end.
    assert_eq!(at(&r, 310, 400), [1, 0, 254]);
}

#[test]
fn a_shading_paints_only_inside_its_box_and_the_clip() {
    let r = page("0 0 612 300 re W n /S0 sh", &axial("/BBox [150 100 250 500]"), &[]);
    assert_ne!(at(&r, 200, 200), WHITE);
    for (x, y) in [(120, 200), (280, 200), (200, 50), (200, 400)] {
        assert_eq!(at(&r, x, y), WHITE, "{x} {y}");
    }
}

#[test]
fn a_background_shows_in_a_pattern_but_not_under_sh() {
    let shading = axial("/Background [0 1 0]");
    assert_eq!(at(&page("/S0 sh", &shading, &[]), 50, 400), WHITE);
    let r = page("/Pattern cs /P0 scn 0 0 612 792 re f", &shading, &[]);
    assert_eq!(at(&r, 50, 400), [0, 255, 0]);
}

#[test]
fn a_pattern_is_placed_from_the_page_whatever_cm_does() {
    // The pattern's matrix moves the axis to 200..400.
    let direct = page("/Pattern cs /P0 scn 0 0 612 400 re f", &axial(""), &[]);
    let scaled = page("0.5 0 0 0.5 0 0 cm /Pattern cs /P0 scn 0 0 1224 800 re f", &axial(""), &[]);
    assert_eq!(at(&direct, 190, 200), WHITE);
    assert_eq!(at(&direct, 201, 200)[1..], [0, 1]);
    for x in [190, 201, 300, 399, 410] {
        assert_eq!(at(&direct, x, 200), at(&scaled, x, 200), "{x}");
    }
}

#[test]
fn a_pattern_strokes_and_one_of_no_known_type_is_damage() {
    let r = page("/Pattern CS /P0 SCN 20 w 0 200 m 612 200 l S", &axial(""), &[]);
    assert!(r.features.is_empty(), "{}", r.features);
    assert_ne!(at(&r, 300, 205), WHITE);
    assert_eq!(at(&r, 300, 215), WHITE);
    let r = page("/Pattern cs /P1 scn 0 0 612 792 re f", &axial(""), &[]);
    assert!(r.features.contains(Feature::Damaged), "{}", r.features);
    assert_eq!(at(&r, 300, 200), WHITE);
}

#[test]
fn a_mesh_pattern_fills_a_curved_path_and_no_more() {
    let mut data = Vec::new();
    for (x, y) in [(0, 0), (0, 255), (255, 0)] {
        data.extend_from_slice(&[0, x, y]);
        data.extend_from_slice(&RED);
    }
    let content = format!("/Pattern cs /P0 scn {}f", circle(250.0, 200.0, 50.0));
    let r = page(&content, "5 0 R", &[mesh(4, "", &data)]);
    assert!(r.features.is_empty(), "{}", r.features);
    for (x, y) in [(250, 200), (203, 200), (250, 247)] {
        assert_eq!(at(&r, x, y), RED, "{x} {y}");
    }
    // Inside the circle's box, outside the circle.
    assert_eq!(at(&r, 210, 240), WHITE);
}

#[test]
fn a_radial_shading_shows_the_topmost_circle_through_a_point() {
    let radial = format!(
        "<< /ShadingType 3 /ColorSpace /DeviceRGB /Coords [300 400 0 300 400 100] {FUNCTION} >>"
    );
    let r = page("/S0 sh", &radial, &[]);
    // The pixel's corner is a point from the centre: 1 of 100, 2 or 3 steps of 255.
    assert!(at(&r, 300, 400)[0] >= 252);
    let [red, _, blue] = at(&r, 350, 400);
    assert!((125..=130).contains(&red) && (125..=130).contains(&blue), "{red} {blue}");
    assert_eq!(at(&r, 410, 400), WHITE);
}

/// A mesh over 0 to 612 points each way: 8-bit flags, coordinates and colours.
fn mesh(kind: u32, more: &str, data: &[u8]) -> Vec<u8> {
    stream(
        &format!(
            "/ShadingType {kind} /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 612 0 612 0 1 0 1 0 1] {more}"
        ),
        data,
    )
}

#[test]
fn a_triangle_shares_the_edge_its_flag_names() {
    // One red triangle, then a blue vertex joined to its last two corners (flag 1).
    let mut data = Vec::new();
    for (flag, x, y, colour) in
        [(0, 10, 10, RED), (0, 10, 200, RED), (0, 100, 100, RED), (1, 240, 200, BLUE)]
    {
        data.extend_from_slice(&[flag, x, y]);
        data.extend_from_slice(&colour);
    }
    let r = page("/S0 sh", "5 0 R", &[mesh(4, "", &data)]);
    assert!(r.features.is_empty(), "{}", r.features);
    assert_eq!(at(&r, 60, 240), RED);
    // Between the shared edge and the new corner, a blend; below the shared edge, nothing.
    let [red, _, blue] = at(&r, 400, 420);
    assert!(red > 40 && blue > 40, "{red} {blue}");
    assert_eq!(at(&r, 400, 100), WHITE);
    // Cut inside the last vertex, the first triangle still shows.
    data.pop();
    let r = page("/S0 sh", "5 0 R", &[mesh(4, "", &data)]);
    assert_eq!((at(&r, 60, 240), at(&r, 400, 420)), (RED, WHITE));
}

#[test]
fn a_patch_continues_from_the_edge_its_flag_names() {
    // A square patch, then one sharing its right edge (flag 2: from (120, 120) to (120, 10)).
    let square = [
        (10, 10),
        (10, 40),
        (10, 80),
        (10, 120),
        (40, 120),
        (80, 120),
        (120, 120),
        (120, 80),
        (120, 40),
        (120, 10),
        (80, 10),
        (40, 10),
    ];
    let next =
        [(160, 10), (200, 10), (240, 10), (240, 40), (240, 80), (240, 120), (200, 120), (160, 120)];
    let mut data = vec![0];
    data.extend(square.iter().flat_map(|&(x, y)| [x, y]));
    data.extend([RED; 4].as_flattened());
    data.push(2);
    data.extend(next.iter().flat_map(|&(x, y)| [x, y]));
    data.extend([BLUE; 2].as_flattened());
    let r = page("/S0 sh", "5 0 R", &[mesh(6, "", &data)]);
    assert!(r.features.is_empty(), "{}", r.features);
    assert_eq!(at(&r, 150, 150), RED);
    // Halfway across the second patch: half its shared edge's red, half blue.
    let [red, green, blue] = at(&r, 432, 150);
    assert!(
        (118..=138).contains(&red) && green == 0 && (118..=138).contains(&blue),
        "{red} {blue}"
    );
}

#[test]
fn a_shading_that_cannot_be_used_paints_nothing_and_is_damage() {
    let two = "/Function << /FunctionType 2 /Domain [0 1] /C0 [1 0] /C1 [0 0] /N 1 >>";
    for shading in [
        "null".to_owned(),
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 9 0] >>".to_owned(),
        format!("<< /ShadingType 2 /ColorSpace /DeviceRGB {FUNCTION} >>"),
        format!("<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 9 0] {two} >>"),
        format!("<< /ShadingType 2 /ColorSpace /Pattern /Coords [0 0 9 0] {FUNCTION} >>"),
        // A circle whose radius is less than nothing.
        format!("<< /ShadingType 3 /ColorSpace /DeviceRGB /Coords [300 300 -1 300 300 99] {FUNCTION} >>"),
        format!("<< /ShadingType 9 /ColorSpace /DeviceRGB /Coords [0 0 9 0] {FUNCTION} >>"),
        format!("<< /ShadingType 2 /Coords [0 0 9 0] {FUNCTION} >>"),
        // A mesh that is not a stream.
        "<< /ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 1 0 1 0 1 0 1 0 1] >>".to_owned(),
    ] {
        for content in ["/S0 sh", "/Pattern cs /P0 scn 0 0 612 792 re f"] {
            let r = page(content, &shading, &[]);
            assert!(r.features.contains(Feature::Damaged), "{shading}: {}", r.features);
            assert_eq!(at(&r, 300, 300), WHITE, "{shading}");
        }
    }
    // Bit counts outside the lists of §8.7.4.5.5.
    let r = page("/S0 sh", "5 0 R", &[mesh(4, "/BitsPerCoordinate 7", &[0; 64])]);
    assert!(r.features.contains(Feature::Damaged), "{}", r.features);
}

#[test]
fn every_fuzz_seed_draws() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/shading");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        #[expect(clippy::disallowed_methods, reason = "a test reads its committed seeds")]
        let data = std::fs::read(&path).unwrap();
        let r = render(&mainsheet_pdf_interp::exercise_shading(&data), &Options::default());
        assert!(r.features.is_empty(), "{}: {}", path.display(), r.features);
        // Something shows: a seed that paints nothing explores nothing.
        let painted = (0..64).any(|y| (0..64).any(|x| r.pixmap.pixel(x, y).unwrap().0 != WHITE));
        assert!(painted, "{} paints nothing", path.display());
        count += 1;
    }
    assert!(count >= 8, "only {count} seeds replayed from {}", dir.display());
}
