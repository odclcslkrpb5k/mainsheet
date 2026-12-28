//! The values of attributes: what the schema's patterns take, and what they do not.

use mainsheet_xps_syntax::values::{
    Color, FillRule, Glyph, Step, color, dashes, figures, indices, matrix, number, picture, point,
    points, rectangle, reference, unicode,
};

#[test]
fn numbers_are_as_the_schema_has_them() {
    for (text, wanted) in [
        ("0", 0.0),
        ("12", 12.0),
        (" -1.5\n", -1.5),
        ("+.5", 0.5),
        ("1e3", 1000.0),
        ("2.5E-1", 0.25),
        ("1e+2", 100.0),
        ("1000000000000", 1e12),
        ("-1e12", -1e12),
    ] {
        assert_eq!(number(text), Some(wanted), "{text:?}");
    }
    let wrong = [
        "", "-", "+", ".", "1.", "1.e2", "e5", "1e", "1e+", "--1", "1 2", "1,2", "0x10", "inf",
        "NaN", "1e13", "-1e13", "1e999", "١", "1\u{a0}", "1_0",
    ];
    for text in wrong {
        assert_eq!(number(text), None, "{text:?}");
    }
}

#[test]
fn numbers_come_out_as_std_has_them() {
    // Up to 15 digits and powers up to 22 to the bit; beyond, as near as no picture can tell.
    for whole in ["0", "7", "12", "1234567", "999999999", "123456789012"] {
        for part in ["", ".5", ".05", ".1", ".125", ".333", ".999"] {
            for power in ["", "e0", "e-3", "E+0", "e-12"] {
                let text = format!("{whole}{part}{power}");
                assert_eq!(number(&text), text.parse().ok(), "{text}");
            }
        }
    }
    let long = [
        "0.12345678901234567890123456789",
        "123456789.12345678901234567890",
        "1e-30",
        "123e-25",
        "12345678901234567890e-15",
        "0.00000000000000000000000000001234",
        "4.9406564584124654e-40",
        "000000000000000000000000000001.5",
        "1.00000000000000000000000000000000000000000000001",
    ];
    for text in long {
        let (found, wanted) =
            (number(text).unwrap_or(f64::NAN), text.parse::<f64>().unwrap_or(f64::NAN));
        assert!((found - wanted).abs() <= wanted.abs() * 1e-14, "{text}: {found} {wanted}");
    }
    assert_eq!(number("1e-400"), Some(0.0));
    assert_eq!(number("0e999999999999"), Some(0.0));
    assert_eq!(number("0.0000001e13"), Some(1e6));
    assert_eq!(number("1e999999999999"), None);
    assert_eq!(number("100000000000000000000000000"), None);
}

#[test]
fn lists_have_as_many_as_they_must() {
    assert_eq!(point("1,2"), Some((1.0, 2.0)));
    assert_eq!(point(" 1 , -2 "), Some((1.0, -2.0)));
    for text in ["1", "1 2", "1,", ",1", "1,2,3", "1;2"] {
        assert_eq!(point(text), None, "{text:?}");
    }
    assert_eq!(matrix("1,0,0,1,-5,6"), Some([1.0, 0.0, 0.0, 1.0, -5.0, 6.0]));
    assert_eq!(matrix("1,0,0,1,5"), None);
    assert_eq!(matrix("1,0,0,1,5,6,7"), None);
    assert_eq!(rectangle("-1,-2,3,4"), Some([-1.0, -2.0, 3.0, 4.0]));
    assert_eq!(rectangle("1,2,-3,4"), None);
    assert_eq!(rectangle("1,2,3,-4"), None);
    let mut found = vec![];
    assert_eq!(points("1,2 3,4\t\n5,6", |p| found.push(p)), Some(3));
    assert_eq!(found, [(1.0, 2.0), (3.0, 4.0), (5.0, 6.0)]);
    assert_eq!(points("1,2,3,4", |_| {}), None);
    assert_eq!(points("", |_| {}), None);
    let mut lengths = vec![];
    assert_eq!(dashes("1 2.5 0 3", |d| lengths.push(d)), Some(4));
    assert_eq!(lengths, [1.0, 2.5, 0.0, 3.0]);
    for text in ["1", "1 2 3", "1 -2", "", "1,2"] {
        assert_eq!(dashes(text, |_| {}), None, "{text:?}");
    }
}

#[test]
fn colours_come_in_three_forms() {
    assert_eq!(color("#102030"), Some(Color::Srgb([255, 16, 32, 48])));
    assert_eq!(color(" #80fFaA00 "), Some(Color::Srgb([128, 255, 170, 0])));
    assert_eq!(color("sc#1,.5,-0.25"), Some(Color::ScRgb([1.0, 1.0, 0.5, -0.25])));
    assert_eq!(color("sc# 0.5, 1, 2, 3"), Some(Color::ScRgb([0.5, 1.0, 2.0, 3.0])));
    let cmyk = "ContextColor /a.icc 0.5,1,0.25,0,1";
    let channels = [1.0, 0.25, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    let wanted = Color::Profile { profile: "/a.icc", opacity: 0.5, channels, count: 4 };
    assert_eq!(color(cmyk), Some(wanted));
    assert!(color("ContextColor a 1,1,2,3,4,5,6,7,8").is_some());
    let wrong = [
        "",
        "#",
        "#12345",
        "#1234567",
        "#123456789",
        "#+12345",
        "#12345g",
        "red",
        "sc#1,2",
        "sc#1,2,3,4,5",
        "sc#1e0,2,3",
        "sc#+1,2,3",
        "ContextColor /a.icc",
        "ContextColor /a.icc 1",
        "ContextColor /a.icc 1,2,3",
        "ContextColor/a 1,1,1,1",
        "ContextColor a 1,1,2,3,4,5,6,7,8,9",
        "#é1234",
        "contextcolor a 1,1,1,1",
    ];
    for text in wrong {
        assert_eq!(color(text), None, "{text:?}");
    }
}

#[test]
fn names_of_other_things_are_found() {
    assert_eq!(reference("{StaticResource a}"), Some("a"));
    assert_eq!(reference(" {StaticResource \t a.b } "), None);
    assert_eq!(reference("{StaticResource  a} "), Some("a"));
    for text in [
        "{StaticResource}",
        "{StaticResource }",
        "{StaticResourcea}",
        "{StaticResource a",
        "a",
        "{StaticResource a b}",
    ] {
        assert_eq!(reference(text), None, "{text:?}");
    }
    assert_eq!(picture("/a.png"), Some(("/a.png", None)));
    assert_eq!(picture("{ColorConvertedBitmap /a.png /b.icc}"), Some(("/a.png", Some("/b.icc"))));
    for text in [
        "",
        " ",
        "{ColorConvertedBitmap /a.png}",
        "{ColorConvertedBitmap a b c}",
        "{Other a b}",
        "{ColorConvertedBitmap a b",
    ] {
        assert_eq!(picture(text), None, "{text:?}");
    }
    assert_eq!(unicode("a{}"), Some("a{}"));
    assert_eq!(unicode("{}{a"), Some("{a"));
    assert_eq!(unicode(""), Some(""));
    assert_eq!(unicode("{a}"), None);
}

#[test]
fn glyphs_are_given_one_by_one() {
    let all = |text: &str| {
        let mut out = vec![];
        indices(text, |g| out.push(g)).map(|n| {
            assert_eq!(n, out.len());
            out
        })
    };
    let plain = Glyph { cluster: None, index: None, advance: None, offset: (0.0, 0.0) };
    assert_eq!(all(""), Some(vec![plain]));
    assert_eq!(
        all("5;,50;(2:1)7,60.5,-1,2;;8,,3;9,,,4"),
        Some(vec![
            Glyph { index: Some(5), ..plain },
            Glyph { advance: Some(50.0), ..plain },
            Glyph {
                cluster: Some((2, 1)),
                index: Some(7),
                advance: Some(60.5),
                offset: (-1.0, 2.0)
            },
            plain,
            Glyph { index: Some(8), offset: (3.0, 0.0), ..plain },
            Glyph { index: Some(9), offset: (0.0, 4.0), ..plain },
        ])
    );
    assert_eq!(all("(3)4"), Some(vec![Glyph { cluster: Some((3, 1)), index: Some(4), ..plain }]));
    let wrong = [
        "65536",
        "-1",
        "1,-5",
        "(0)1",
        "(1:0)1",
        "(1:2)",
        "(1",
        "1 2",
        "1,2,3,4,5",
        "a",
        "1;a",
        "()1",
        "(1:)1",
    ];
    for text in wrong {
        assert_eq!(all(text), None, "{text:?}");
    }
}

fn steps(text: &str) -> Option<(Option<FillRule>, Vec<Step>)> {
    let mut out = vec![];
    figures(text, |step| out.push(step)).map(|rule| (rule, out))
}

#[test]
fn figures_are_worked_out_to_whole_places() {
    use Step::{Arc, Close, Cubic, Line, Move, Quadratic};
    let of = |text: &str| steps(text).map(|(_, steps)| steps);
    assert_eq!(
        of("M1,2L3,4 5,6"),
        Some(vec![Move((1.0, 2.0)), Line((3.0, 4.0)), Line((5.0, 6.0))])
    );
    assert_eq!(
        of("m 1,2 l 3,4 5,6 h 1 v 2 H 0 V 0"),
        Some(vec![
            Move((1.0, 2.0)),
            Line((4.0, 6.0)),
            Line((9.0, 12.0)),
            Line((10.0, 12.0)),
            Line((10.0, 14.0)),
            Line((0.0, 14.0)),
            Line((0.0, 0.0)),
        ])
    );
    // A smooth curve goes on from a curve, and from nothing else.
    assert_eq!(
        of("M 0,0 c 0,1 1,2 5,7 s 2,1 3,3 L 0,0 S 1,1 2,2"),
        Some(vec![
            Move((0.0, 0.0)),
            Cubic((0.0, 1.0), (1.0, 2.0), (5.0, 7.0)),
            Cubic((9.0, 12.0), (7.0, 8.0), (8.0, 10.0)),
            Line((0.0, 0.0)),
            Cubic((0.0, 0.0), (1.0, 1.0), (2.0, 2.0)),
        ])
    );
    assert_eq!(
        of("M 1,1 q 1,0 2,2 a 3,4 30 1 0 5,6"),
        Some(vec![
            Move((1.0, 1.0)),
            Quadratic((2.0, 1.0), (3.0, 3.0)),
            Arc {
                radii: (3.0, 4.0),
                turned: 30.0,
                is_large: true,
                is_clockwise: false,
                to: (8.0, 9.0)
            },
        ])
    );
    // After a closed figure another begins where that one did.
    assert_eq!(
        of("M 1,1 l 5,0 z l 0,5 M 7,7"),
        Some(vec![
            Move((1.0, 1.0)),
            Line((6.0, 1.0)),
            Close,
            Move((1.0, 1.0)),
            Line((1.0, 6.0)),
            Move((7.0, 7.0)),
        ])
    );
    assert_eq!(steps("F1M0,0").map(|(rule, _)| rule), Some(Some(FillRule::NonZero)));
    assert_eq!(steps("F 0 M0,0").map(|(rule, _)| rule), Some(Some(FillRule::EvenOdd)));
    assert_eq!(steps("M0,0").map(|(rule, _)| rule), Some(None));
}

#[test]
fn figures_that_have_to_be_guessed_at_are_none() {
    let wrong = [
        "",
        "F1",
        "F2 M 0,0",
        "L 1,1",
        "M",
        "M 1",
        "M 1 2",
        "M 1,2 3,4",
        "M 0,0 L",
        "M 0,0 L 1",
        "M 0,0 L 1,1,2,2",
        "M 0,0 C 1,1 2,2",
        "M 0,0 C 1,1 2,2 3,3 4,4",
        "M 0,0 Q 1,1",
        "M 0,0 S 1,1",
        "M 0,0 T 1,1",
        "M 0,0 A 1,1 0 2 0 1,1",
        "M 0,0 A 1,1 0 1 1,1",
        "M 0,0 L 1,1;",
        "M 0,0 Z 1,1",
        "M 0,0 F1",
        "M 0,0 L 1,1-2,2",
        "M 0,0 l 9e11,0 l 9e11,0",
        "M 0,0 é",
    ];
    for text in wrong {
        assert_eq!(steps(text), None, "{text:?}");
    }
    // So many points and no more.
    let many = |n: usize| format!("M 0,0 L{}", " 1,1".repeat(n));
    assert!(steps(&many(99_999)).is_some());
    assert!(steps(&many(100_000)).is_none());
}
