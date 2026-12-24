//! Transparency (ISO 32000-2 §11): blend modes, groups and soft masks, as both oracles draw them;
//! and files that nest them, or name themselves, to cost much.

mod support;

use mainsheet_pdf_interp::{Feature, Options, Rendered, exercise_transparency};
use support::{circle, document, render, stream};

const WHITE: [u8; 3] = [255; 3];
const RED: [u8; 3] = [255, 0, 0];

/// A page's `content` with graphics states and `XObject`s to name.
fn page(content: &str, states: &str, xobjects: &str, objects: &[Vec<u8>]) -> Rendered {
    let resources = format!("<< /ExtGState << {states} >> /XObject << {xobjects} >> >>");
    render(&document(content.as_bytes(), &resources, objects), &Options::default())
}

/// The colour at page point `(x, y)`: 72 dpi, rows from the top.
#[expect(clippy::unwrap_used, reason = "a test helper: a failure is a test failure")]
fn at(r: &Rendered, x: u32, y: u32) -> [u8; 3] {
    r.pixmap.pixel(x, 792 - 1 - y).unwrap().0
}

/// Within a level or two of rounding.
fn near(got: [u8; 3], want: [u8; 3]) -> bool {
    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2)
}

/// A transparency group of 100 points a side, with an opacity and a Multiply state to use.
fn group(attributes: &str, content: &str) -> Vec<u8> {
    let dict = format!(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency {attributes} >> /Resources << /ExtGState << /M << /BM /Multiply >> /H << /ca 0.5 >> >> >>"
    );
    stream(&dict, content.as_bytes())
}

#[test]
fn a_blend_mode_blends_with_what_is_painted_and_not_with_bare_paper() {
    let content = "1 1 0 rg 0 0 50 100 re f /M gs 0 1 1 rg 0 0 100 100 re f";
    let r = page(content, "/M << /BM /Multiply >>", "", &[]);
    assert!(r.features.is_empty(), "{}", r.features);
    assert_eq!(at(&r, 25, 50), [0, 255, 0], "yellow times cyan");
    assert_eq!(at(&r, 75, 50), [0, 255, 255], "alone on the paper");
    // Difference with white paper would turn the colour over.
    let r = page("/D gs 0 1 1 rg 0 0 100 100 re f", "/D << /BM /Difference >>", "", &[]);
    assert_eq!(at(&r, 50, 50), [0, 255, 255]);
    // The first mode of a list that is known counts; an unknown one is Normal.
    let r = page(content, "/M << /BM [/Odd /Multiply /Screen] >>", "", &[]);
    assert_eq!(at(&r, 25, 50), [0, 255, 0]);
    let r = page(content, "/M << /BM /Odd >>", "", &[]);
    assert_eq!(at(&r, 25, 50), [0, 255, 255]);
}

#[test]
fn a_group_is_composited_once_at_its_opacity() {
    // Two overlapping squares: drawn directly at one half, the overlap would be darker.
    let form = group("", "1 0 0 rg 0 0 60 100 re f 40 0 60 100 re f");
    let r = page("/H gs /X Do", "/H << /ca 0.5 >>", "/X 5 0 R", &[form]);
    assert!(near(at(&r, 20, 50), [255, 127, 127]), "{:?}", at(&r, 20, 50));
    assert_eq!(at(&r, 20, 50), at(&r, 50, 50), "the overlap");
    assert_eq!(at(&r, 150, 50), WHITE);
    // Through the clip there was: its middle shows and its box's corner does not.
    let form = group("/I true", FILL);
    let r = page(&format!("{} W n /X Do", circle(50.0, 50.0, 50.0)), "", "/X 5 0 R", &[form]);
    assert_eq!([at(&r, 50, 50), at(&r, 3, 3)], [RED, WHITE]);
}

#[test]
fn an_isolated_group_does_not_blend_with_what_lies_beneath() {
    let inner = "/M gs 0 1 1 rg 0 0 100 100 re f";
    let under = "1 1 0 rg 0 0 100 100 re f /X Do";
    let r = page(under, "", "/X 5 0 R", &[group("/I true", inner)]);
    assert_eq!(at(&r, 50, 50), [0, 255, 255], "isolated");
    let r = page(under, "", "/X 5 0 R", &[group("", inner)]);
    assert_eq!(at(&r, 50, 50), [0, 255, 0], "not isolated");
    // Nor is the backdrop counted twice when such a group has an opacity: half yellow, half green.
    let r = page(&format!("/H gs {under}"), "/H << /ca 0.5 >>", "/X 5 0 R", &[group("", inner)]);
    assert!(near(at(&r, 50, 50), [127, 255, 127]), "{:?}", at(&r, 50, 50));
}

#[test]
fn in_a_knockout_group_each_object_takes_the_place_of_the_ones_before() {
    // Red, and half of blue over its right half: over nothing, not over the red.
    let content = "1 0 0 rg 0 0 100 100 re f /H gs 0 0 1 rg 50 0 50 100 re f";
    let r = page("/X Do", "", "/X 5 0 R", &[group("/I true /K true", content)]);
    assert!(r.features.is_empty(), "{}", r.features);
    assert_eq!(at(&r, 25, 50), RED);
    assert!(near(at(&r, 75, 50), [127, 127, 255]), "{:?}", at(&r, 75, 50));
    // Not isolated: over what lies beneath the group, and blending with that alone.
    let content = "1 0 0 rg 0 0 100 100 re f /M gs 0 1 1 rg 50 0 50 100 re f";
    let under = "1 1 0 rg 0 0 100 100 re f /X Do";
    let r = page(under, "", "/X 5 0 R", &[group("/K true", content)]);
    assert_eq!([at(&r, 25, 50), at(&r, 75, 50)], [RED, [0, 255, 0]]);
    // An object nobody can see still takes the place of what was there.
    let content = "1 0 0 rg 0 0 100 100 re f /N gs 50 0 50 100 re f";
    let dict = "/Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << /ExtGState << /N << /ca 0 >> >> >>";
    let r = page(under, "", "/X 5 0 R", &[stream(dict, content.as_bytes())]);
    assert_eq!([at(&r, 25, 50), at(&r, 75, 50)], [RED, [255, 255, 0]]);
}

#[test]
fn a_group_in_a_knockout_group_knocks_out_what_it_covers_and_no_more() {
    // The outer group paints red and then draws the inner one, which covers its right half with
    // half of blue: twice, in a group that does not knock out, so the blue is three quarters.
    for (attributes, blue) in [("", 191), ("/I true", 191), ("/K true", 127)] {
        let inner = "/H gs 0 0 1 rg 50 0 50 100 re f 50 0 50 100 re f";
        let dict = "/Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /X 6 0 R >> >>";
        let outer = stream(dict, b"1 0 0 rg 0 0 100 100 re f /X Do");
        let r = page("/X Do", "", "/X 5 0 R", &[outer, group(attributes, inner)]);
        assert!(r.features.is_empty(), "{}", r.features);
        assert_eq!(at(&r, 25, 50), RED, "{attributes}: not covered");
        let want = [255 - blue, 255 - blue, 255];
        assert!(near(at(&r, 75, 50), want), "{attributes}: {:?}", at(&r, 75, 50));
    }
}

#[test]
fn what_a_soft_mask_hides_is_knocked_out_unless_alpha_is_shape() {
    // Red, and blue over it through a mask that shows the left half and nothing at the upper right.
    let content = "/R gs 1 0 0 rg 0 0 100 100 re f /S gs 0 0 1 rg 0 0 100 100 re f";
    let mask = "/SMask << /S /Luminosity /G 6 0 R >>";
    for (states, hidden, quarter) in [
        (format!("/R << >> /S << {mask} >>"), WHITE, [191, 191, 255]),
        (format!("/R << /AIS true >> /S << {mask} >>"), RED, [191, 0, 64]),
    ] {
        let dict = format!(
            "/Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << /ExtGState << {states} >> >>"
        );
        let objects = [stream(&dict, content.as_bytes()), group("/CS /DeviceGray", HALVES)];
        let r = page("/X Do", "", "/X 5 0 R", &objects);
        assert!(r.features.is_empty(), "{}", r.features);
        assert_eq!([at(&r, 25, 50), at(&r, 75, 75)], [[0, 0, 255], hidden], "{states}");
        assert!(near(at(&r, 75, 25), quarter), "{states}: {:?}", at(&r, 75, 25));
    }
}

#[test]
fn a_stencil_covers_what_it_paints_and_an_image_all_of_itself() {
    // Over red in a knockout group: a stencil whose second column paints, and an image whose own
    // soft mask hides the first.
    let stencil = "/ImageMask true /BitsPerComponent 1";
    let photo = "/ColorSpace /DeviceGray /BitsPerComponent 8 /SMask 7 0 R";
    for (kind, data, first) in [(stencil, &[0x80u8][..], RED), (photo, &[0, 0], WHITE)] {
        let dict = "/Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >> /Resources << /XObject << /I 6 0 R >> >>";
        let image = |entries: &str, data: &[u8]| {
            stream(&format!("/Subtype /Image /Width 2 /Height 1 {entries}"), data)
        };
        let objects = [
            stream(dict, b"1 0 0 rg 0 0 100 100 re f 0 g 100 0 0 100 0 0 cm /I Do"),
            image(kind, data),
            image("/ColorSpace /DeviceGray /BitsPerComponent 8", &[0, 255]),
        ];
        let r = page("/X Do", "", "/X 5 0 R", &objects);
        assert_eq!([at(&r, 25, 50), at(&r, 75, 50)], [first, [0, 0, 0]], "{kind}");
    }
}

#[test]
fn a_stroke_that_lets_something_through_does_not_show_the_fill() {
    // The stroke covers x 10 to 30, half of it over the fill's side at 20.
    let shape = "1 0 0 rg 0 0 1 RG 20 w 20 20 60 60 re B";
    let states = "/H << /CA 0.5 >> /M << /BM /Multiply >>";
    let r = page(&format!("/H gs {shape}"), states, "", &[]);
    assert!(near(at(&r, 25, 50), [127, 127, 255]), "{:?}", at(&r, 25, 50));
    assert_eq!([at(&r, 25, 50), at(&r, 50, 50)], [at(&r, 15, 50), RED]);
    // In a mode of its own it blends with what lies beneath both.
    let r = page(&format!("0 1 1 rg 0 0 100 100 re f /M gs {shape}"), states, "", &[]);
    assert_eq!([at(&r, 25, 50), at(&r, 50, 50)], [[0, 0, 255], [0, 0, 0]]);
    // An opaque one hides the fill, and a stroke alone is itself.
    let r = page(shape, states, "", &[]);
    assert_eq!(at(&r, 25, 50), [0, 0, 255]);
}

/// `content` through the soft mask `mask`, whose group (object 5) paints `inner`.
fn masked(mask: &str, inner: &str, content: &str) -> Rendered {
    let states = format!("/S << /SMask << {mask} /G 5 0 R >> >> /O << /SMask /None >>");
    page(content, &states, "/X 6 0 R", &[group("/CS /DeviceGray", inner), group("", FILL)])
}

/// A red square the size of the groups.
const FILL: &str = "1 0 0 rg 0 0 100 100 re f";
/// White on the left half, a quarter's grey at the lower right, nothing at the upper right.
const HALVES: &str = "1 g 0 0 50 100 re f 0.25 g 50 0 50 50 re f";

#[test]
fn a_luminosity_mask_shows_by_brightness() {
    let r = masked("/S /Luminosity", HALVES, &format!("/S gs {FILL}"));
    assert!(r.features.is_empty(), "{}", r.features);
    assert_eq!(at(&r, 25, 50), RED);
    assert!(near(at(&r, 75, 25), [255, 191, 191]), "{:?}", at(&r, 75, 25));
    assert_eq!(at(&r, 75, 75), WHITE, "the group is empty there, and so black");
    // Over a white backdrop what is empty shows, outside the group's box as well.
    let wide = "/S gs 1 0 0 rg 0 0 200 100 re f";
    let r = masked("/S /Luminosity /BC [1]", HALVES, wide);
    assert_eq!(at(&r, 75, 75), RED);
    assert_eq!(at(&r, 150, 50), RED);
    // Turned over by a transfer function.
    let invert = "/TR << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    let r = masked(&format!("/S /Luminosity {invert}"), HALVES, wide);
    assert_eq!([at(&r, 25, 50), at(&r, 75, 75), at(&r, 150, 50)], [WHITE, RED, RED]);
}

#[test]
fn an_alpha_mask_shows_by_opacity() {
    // Black hides nothing: only how opaque the group is counts.
    let r =
        masked("/S /Alpha", "0 g 0 0 50 100 re f /H gs 50 0 50 50 re f", &format!("/S gs {FILL}"));
    assert_eq!(at(&r, 25, 50), RED);
    assert!(near(at(&r, 75, 25), [255, 127, 127]), "{:?}", at(&r, 75, 25));
    assert_eq!(at(&r, 75, 75), WHITE);
}

#[test]
fn a_mask_stays_where_it_was_set_and_goes_with_the_state() {
    // Moved after the mask was set: the paint moves, the mask does not.
    let r = masked("/S /Luminosity", HALVES, &format!("/S gs q 1 0 0 1 25 0 cm {FILL} Q"));
    assert_eq!([at(&r, 10, 50), at(&r, 40, 50), at(&r, 75, 75)], [WHITE, RED, WHITE]);
    // Through a clip set after something was painted through both.
    let clipped = format!("/S gs q 0 0 1 1 re f 0 0 100 50 re W n {FILL} Q");
    let r = masked("/S /Luminosity", HALVES, &clipped);
    assert_eq!([at(&r, 25, 25), at(&r, 25, 75)], [RED, WHITE]);
    // Off by /None, and by Q.
    for off in ["/S gs /O gs", "q /S gs 0 0 1 1 re f Q"] {
        let r = masked("/S /Luminosity", HALVES, &format!("{off} {FILL}"));
        assert_eq!(at(&r, 75, 75), RED, "{off}");
    }
    // On a group as a whole.
    let r = masked("/S /Luminosity", HALVES, "/S gs /X Do");
    assert_eq!([at(&r, 25, 50), at(&r, 75, 75)], [RED, WHITE]);
}

#[test]
fn an_image_with_a_mask_of_its_own_is_not_seen_through_the_states() {
    let image = |own: &str| {
        stream(
            &format!(
                "/Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray {own}"
            ),
            &[0],
        )
    };
    let draw = |own: &str| {
        let objects = [group("/CS /DeviceGray", HALVES), image(own), image("")];
        let states = "/S << /SMask << /S /Luminosity /G 5 0 R >> >>";
        page("/S gs q 100 0 0 100 0 0 cm /X Do Q", states, "/X 6 0 R", &objects)
    };
    assert_eq!(at(&draw(""), 75, 75), WHITE);
    // Its own mask, a black pixel, hides it everywhere: the state's would show the left half.
    assert_eq!(at(&draw("/SMask 7 0 R"), 25, 50), WHITE);
}

#[test]
fn a_mask_that_cannot_be_read_hides_nothing_and_is_reported() {
    for mask in ["/S << /SMask << /S /Alpha >> >>", "/S << /SMask << /S /Alpha /G 99 0 R >> >>"] {
        let r = page(&format!("/S gs {FILL}"), mask, "", &[]);
        assert!(r.features.contains(Feature::Damaged), "{mask}");
        assert_eq!(at(&r, 50, 50), RED, "{mask}");
    }
}

#[test]
fn a_mask_drawn_through_itself_ends() {
    let mask = "/S << /SMask << /S /Luminosity /G 5 0 R >> >>";
    let form = format!(
        "/Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >> /Resources << /ExtGState << {mask} >> >>"
    );
    let objects = [stream(&form, b"/S gs 1 g 0 0 100 100 re f")];
    let r = page(&format!("/S gs {FILL}"), mask, "", &objects);
    assert!(r.features.contains(Feature::Damaged), "{}", r.features);
    assert_eq!(at(&r, 50, 50), RED);
}

/// The fuzz target's committed seeds.
const SEEDS: [(&str, &[u8]); 5] = [
    ("alpha-is-shape", include_bytes!("../../../fuzz/seeds/transparency/alpha-is-shape")),
    ("isolated", include_bytes!("../../../fuzz/seeds/transparency/isolated")),
    ("knockout", include_bytes!("../../../fuzz/seeds/transparency/knockout")),
    ("masked", include_bytes!("../../../fuzz/seeds/transparency/masked")),
    ("masks-itself", include_bytes!("../../../fuzz/seeds/transparency/masks-itself")),
];

#[test]
fn the_fuzz_seeds_draw() {
    for (name, seed) in SEEDS {
        let r = render(&exercise_transparency(seed), &Options::default());
        assert!(!r.features.contains(Feature::Exhausted), "{name}: {}", r.features);
        assert!(r.pixmap.data().iter().any(|&v| v != 255), "{name}: blank");
    }
}

#[test]
fn a_page_that_runs_out_inside_groups_keeps_what_was_drawn() {
    // Groups in groups, the innermost painting for ever: every layer is put back on the way out.
    let nest = |i: usize| {
        format!(
            "/Subtype /Form /BBox [0 0 612 792] /Group << /S /Transparency /I true >> /Resources << /XObject << /X {} 0 R >> >>",
            6 + i
        )
    };
    let mut objects: Vec<Vec<u8>> =
        (0..10).map(|i| stream(&nest(i), b"1 0 0 rg 0 0 100 100 re f /X Do")).collect();
    let forever = "0 0 1 rg 200 200 100 100 re f ".repeat(100_000);
    objects.push(stream("/Subtype /Form /BBox [0 0 612 792]", forever.as_bytes()));
    let r = page("0 1 0 rg 300 0 9 9 re f /X Do", "", "/X 5 0 R", &objects);
    assert!(r.features.contains(Feature::Exhausted), "{}", r.features);
    assert_eq!(at(&r, 304, 4), [0, 255, 0], "painted before the groups");
    assert_eq!((r.pixmap.width(), r.pixmap.height()), (612, 792));
}
