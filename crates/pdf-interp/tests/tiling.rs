//! Tiling patterns (ISO 32000-2 §8.7.3): what a cell paints, where it repeats, and what a
//! damaged or self-painting one does. Their pixels are checked against both oracles by
//! `tools/raster-check` (`corpus/raster/tiling.pdf`).

mod support;

use mainsheet_pdf_interp::{Feature, Options, Rendered};
use support::{circle, document, render, stream};

const WHITE: [u8; 3] = [255, 255, 255];
const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const GREEN: [u8; 3] = [0, 255, 0];
/// A red square in the lower left quarter of a cell of 20 points, and nothing else.
const QUARTER: &str = "1 0 0 rg 0 0 10 10 re f";
const CELL: &str = "/PaintType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20";

/// A Letter page of `content` at 72 dpi whose pattern /P0 is `dict` painting `cell`.
fn page(content: &str, dict: &str, cell: &str) -> Rendered {
    let pattern = stream(
        &format!(
            "/PatternType 1 /TilingType 1 {dict} /Resources << /Pattern << /P0 5 0 R >> /ColorSpace << /U [/Pattern /DeviceRGB] >> >>"
        ),
        cell.as_bytes(),
    );
    let resources = "<< /Pattern << /P0 5 0 R >> /ColorSpace << /U [/Pattern /DeviceRGB] >> /ExtGState << /H << /ca 0.5 >> >> >>";
    render(&document(content.as_bytes(), resources, &[pattern]), &Options::default())
}

/// The colour at `(x, y)` in points from the page's lower left.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn at(r: &Rendered, x: u32, y: u32) -> [u8; 3] {
    r.pixmap.pixel(x, 791 - y).unwrap().0
}

#[test]
fn a_cell_repeats_by_its_steps_and_its_gaps_show_what_is_beneath() {
    let content = "0 0 1 rg 0 0 100 100 re f /Pattern cs /P0 scn 0 0 200 200 re f";
    let r = page(content, CELL, QUARTER);
    assert!(r.features.is_empty(), "{}", r.features);
    for (x, y) in [(5, 5), (25, 5), (5, 25), (185, 185)] {
        assert_eq!(at(&r, x, y), RED, "{x} {y}");
    }
    assert_eq!((at(&r, 15, 5), at(&r, 115, 105)), (BLUE, WHITE));
    // Nothing outside the shape filled.
    assert_eq!(at(&r, 205, 5), WHITE);
}

#[test]
fn an_uncoloured_cell_takes_the_colour_it_is_selected_with() {
    let dict = "/PaintType 2 /BBox [0 0 20 20] /XStep 20 /YStep 20";
    let r = page("/U cs 0 1 0 /P0 scn 0 0 200 200 re f", dict, QUARTER);
    assert!(r.features.is_empty(), "{}", r.features);
    assert_eq!((at(&r, 5, 5), at(&r, 15, 15)), (GREEN, WHITE));
}

#[test]
fn a_cell_is_painted_through_the_shape_and_opacity() {
    let content = format!("/H gs /Pattern cs /P0 scn {}f", circle(100.0, 100.0, 50.0));
    let r = page(&content, CELL, "1 0 0 rg 0 0 20 20 re f 0 0 20 20 re f");
    // Painted twice inside the cell, but composited once: half red over white.
    let [red, green, blue] = at(&r, 100, 100);
    assert!(red == 255 && (127..=128).contains(&green) && green == blue, "{red} {green} {blue}");
    assert_eq!(at(&r, 60, 140), WHITE);
}

#[test]
fn a_cell_larger_than_the_shape_is_placed_the_same() {
    let dict = "/PaintType 1 /BBox [0 0 400 400] /XStep 400 /YStep 400";
    let r = page(
        "/Pattern cs /P0 scn 50 50 100 100 re f",
        dict,
        "1 0 0 rg 0 0 100 400 re f 0 0 1 rg 100 0 300 400 re f",
    );
    assert!(r.features.is_empty(), "{}", r.features);
    assert_eq!((at(&r, 99, 100), at(&r, 101, 100), at(&r, 45, 100)), (RED, BLUE, WHITE));
}

#[test]
fn a_pattern_leaves_the_state_around_it_alone() {
    // The cell saves, moves, clips and recolours without putting anything back.
    let cell = "q q 5 0 0 5 9 9 cm 0 0 1 1 re W n 0 1 0 RG Q Q Q Q 1 0 0 rg 0 0 10 10 re";
    let r = page("0 0 1 rg q /Pattern cs /P0 scn 0 0 50 50 re f Q 60 60 20 20 re f", CELL, cell);
    assert_eq!(at(&r, 70, 70), BLUE);
}

#[test]
fn a_pattern_painting_with_itself_ends() {
    // Twice in each cell: followed to the depth limit, it would double at each of 16 levels.
    // (Selected twice: a cell already drawn is reused while its pattern stays selected.)
    let again = "/P0 scn 0 0 20 20 re f ";
    let cell = format!("/Pattern cs {again}{again}1 0 0 rg 0 0 10 10 re f");
    let r = page("/Pattern cs /P0 scn 0 0 200 200 re f", CELL, &cell);
    assert!(r.features.contains(Feature::Damaged), "{}", r.features);
    assert!(r.work < 1 << 20, "{}", r.work);
    assert_eq!((at(&r, 5, 5), at(&r, 15, 15)), (RED, WHITE));
}

#[test]
fn each_place_a_cell_repeats_at_is_charged() {
    // 10 000 cells of a pixel each: 4 units for the pixel, 16 for finding its place.
    let dict = "/PaintType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1";
    let r = page("/Pattern cs /P0 scn 0 0 100 100 re f", dict, "1 0 0 rg 0 0 1 1 re f");
    assert_eq!(at(&r, 50, 50), RED);
    assert!(r.work > 10_000 * 20, "{}", r.work);
}

#[test]
fn a_pattern_that_cannot_repeat_paints_nothing_and_is_damage() {
    for dict in [
        "/PaintType 1 /BBox [0 0 20 20] /XStep 0 /YStep 20",
        "/PaintType 1 /BBox [0 0 20 20] /XStep 20",
        "/PaintType 1 /XStep 20 /YStep 20",
    ] {
        let r = page("/Pattern cs /P0 scn 0 0 200 200 re f", dict, QUARTER);
        assert!(r.features.contains(Feature::Damaged), "{dict}: {}", r.features);
        assert_eq!(at(&r, 5, 5), WHITE, "{dict}");
    }
    // A matrix that flattens the cell to a line: nothing, and quickly.
    let r = page(
        "/Pattern cs /P0 scn 0 0 200 200 re f",
        &format!("{CELL} /Matrix [1 1 1 1 0 0]"),
        QUARTER,
    );
    assert_eq!(at(&r, 5, 5), WHITE);
}

#[test]
fn a_cell_of_less_than_a_pixel_still_tints() {
    // Half of each cell is red: at half a point a cell, every pixel is about half red.
    let dict = "/PaintType 1 /BBox [0 0 0.5 0.5] /XStep 0.5 /YStep 0.5";
    let r = page("/Pattern cs /P0 scn 0 0 50 50 re f", dict, "1 0 0 rg 0 0 0.25 0.5 re f");
    let [red, green, _] = at(&r, 25, 25);
    assert!(red == 255 && (100..=155).contains(&green), "{red} {green}");
}

#[test]
fn every_fuzz_seed_draws() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/tiling");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        #[expect(clippy::disallowed_methods, reason = "a test reads its committed seeds")]
        let data = std::fs::read(&path).unwrap();
        let r = render(&mainsheet_pdf_interp::exercise_tiling(&data), &Options::default());
        let painted = (0..64).any(|y| (0..64).any(|x| r.pixmap.pixel(x, y).unwrap().0 != WHITE));
        assert!(painted, "{} paints nothing", path.display());
        count += 1;
    }
    assert!(count >= 5, "only {count} seeds replayed from {}", dir.display());
}
