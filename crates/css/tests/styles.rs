//! What an element looks like by what is said of it.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

use mainsheet_css::{
    Align, Base, BorderStyle, Colour, Content, ContentPart, Display, Element, Em, Error, Family,
    Float, FontFace, LineHeight, ListStyle, Meter, PageBreak, Paint, Place, Pseudo, Px, Quotes,
    Rules, Set, Sheet, Size, Style, Styler, Walk, Wide,
};

/// Letters of 16 pixels, on a page of four and a half inches by seven and a half.
const BASE: Base =
    Base { letters: Px::from_whole(16), page: (Px::from_whole(432), Px::from_whole(720)) };

struct Named<'t>(&'t str, &'t str);

impl Element for Named<'_> {
    fn tag(&self) -> &str {
        self.0
    }
    fn attribute(&self, name: &str) -> Option<&str> {
        (name == "class").then_some(self.1)
    }
    fn place(&self) -> Place {
        Place { at: 1, of: 1, at_of_name: 1, of_name: 1 }
    }
    fn is_empty(&self) -> bool {
        false
    }
    fn language(&self) -> &'static str {
        ""
    }
}

fn meter() -> Meter {
    Meter::new(1 << 30)
}

/// The styles of elements in each other, `name.class name`, with a sheet, and what the last one's attributes say.
fn styles(path: &str, sheet: &str, pseudo: Option<Pseudo>, hints: &[Set], own: &str) -> Vec<Style> {
    let mut rules = Rules::new(&mut meter()).unwrap();
    rules.add(Sheet::read(sheet, (432.0, 720.0), &mut meter()).unwrap(), 7).unwrap();
    let mut walk = Walk::new(&rules).unwrap();
    let mut styler = Styler::new(BASE);
    let own = Sheet::attribute(own, 8, &mut meter()).unwrap();
    let mut all: Vec<Style> = vec![styler.first().clone()];
    let count = path.split(' ').count();
    for (at, element) in path.split(' ').enumerate() {
        let (tag, class) = element.split_once('.').unwrap_or((element, ""));
        let mut found = walk.enter(&Named(tag, class), &mut meter()).unwrap();
        rules.sort(&mut found);
        let is_last = at + 1 == count;
        let (hints, own) = if is_last { (hints, own.as_slice()) } else { (&[][..], &[][..]) };
        let mut style = styler
            .style(all.last().unwrap(), rules.sets(&found, None, hints, own), &mut meter())
            .unwrap();
        if at == 0 {
            styler.set_root(&style);
        }
        if let (true, Some(_)) = (is_last, pseudo) {
            style =
                styler.style(&style, rules.sets(&found, pseudo, &[], &[]), &mut meter()).unwrap();
        }
        all.push(style);
    }
    all
}

fn style(path: &str, sheet: &str) -> Style {
    styles(path, sheet, None, &[], "").pop().unwrap()
}

/// What a paragraph looks like that says so of itself.
fn own(style: &str) -> Style {
    styles("html body p", "", None, &[], style).pop().unwrap()
}

fn px(pixels: f64) -> Size {
    Size::Fixed(Px::new(pixels))
}

#[test]
fn what_nothing_is_said_of_looks_as_in_all_readers() {
    let p = own("");
    assert_eq!((p.display, p.margin_top, p.margin_left), (Display::Block, px(16.0), px(0.0)));
    let h1 = style("html body h1", "");
    assert_eq!(
        (h1.font_size, h1.font_weight, h1.break_after),
        (Em::new(32.0), 700, PageBreak::Avoid)
    );
    // Of its own letters.
    assert_eq!(h1.margin_top, px(32.0 * 0.67));
    assert_eq!(style("html body h2 em b", "").font_weight, 900, "bolder than bold");
    assert_eq!(style("html body ul li", "").list_style, ListStyle::Disc);
    assert_eq!(style("html body ul li ul li ul li", "").list_style, ListStyle::Square);
    assert_eq!(style("html body ul li ol", "").margin_top, px(0.0));
    let cell = style("html body table tbody tr th", "");
    assert_eq!(
        (cell.display, cell.vertical_align, cell.padding_left),
        (Display::TableCell, Align::Middle, px(1.0))
    );
    assert_eq!(style("html head title", "").display, Display::None);
}

#[test]
fn a_typewriter_has_smaller_letters_but_not_where_their_size_is_fixed() {
    let size = |path: &str, sheet: &str| style(path, sheet).font_size.pixels();
    assert!((size("html body pre", "") - 13.0).abs() < f64::EPSILON);
    // Not smaller twice, and as before in what is within it.
    assert!((size("html body pre code", "") - 13.0).abs() < f64::EPSILON);
    assert!((size("html body code p", "p{font-family:serif}") - 16.0).abs() < f64::EPSILON);
    assert!((size("html body p code", "code{font-size:.75em}") - 9.75).abs() < f64::EPSILON);
    assert!((size("html body p code", "p{font-size:20px}") - 20.0).abs() < f64::EPSILON);
    assert!(
        (size("html body p code", "code{font-family:Courier,monospace}") - 16.0).abs()
            < f64::EPSILON
    );
}

#[test]
fn later_heavier_and_important_ones_count() {
    let red = |sheet: &str, own: &str, hint: Option<Colour>| {
        let hints: Vec<_> = hint.into_iter().map(Set::Color).collect();
        styles("html p.a", sheet, None, &hints, own).pop().unwrap().color
            == Colour { red: 255, ..Colour::BLACK }
    };
    assert!(red("p{color:blue} p{color:red}", "", None));
    assert!(red(".a{color:red} p{color:blue}", "", None));
    assert!(red("p.a{color:blue}", "color:red", None));
    assert!(red("p{color:red!important} .a{color:blue}", "color:blue", None));
    assert!(red("p{color:blue!important}", "color:red!important", None));
    // What HTML's attributes say counts before all that the book says, and behind all that it does not.
    let blue = Some(Colour { blue: 255, ..Colour::BLACK });
    assert!(red("*{color:red}", "", blue));
    assert!(!red("", "", blue));
    // What is wrong does not count.
    assert!(red("p{color:red;color:reddish;color:rgb(1)}", "", None));
}

#[test]
fn values_that_all_may_have() {
    let sheet = "body{color:red;margin:5px;font-size:20px;text-align:right}";
    let p = |own: &str| style("html body p", &format!("{sheet} p{{{own}}}"));
    assert_eq!(p("margin:inherit").margin_left, px(5.0));
    assert_eq!(p("font:inherit;font-size:initial").font_size, Em::new(16.0));
    assert_eq!(p("color:initial").color, Colour::BLACK);
    assert_eq!(p("color:currentcolor").color.red, 255);
    assert_eq!((p("margin-top:unset").margin_top, p("color:unset").color.red), (px(0.0), 255));
    let all = p("text-indent:1em;all:initial;margin-top:1em");
    assert_eq!(
        (all.display, all.color, all.font_size),
        (Display::Inline, Colour::BLACK, Em::new(16.0))
    );
    assert_eq!((all.text_indent, all.margin_top), (px(0.0), px(16.0)));
    let all = p("all:inherit");
    assert_eq!(
        (all.display, all.margin_top, all.font_size),
        (Display::Block, px(5.0), Em::new(20.0))
    );
    assert_eq!(Set::All(Wide::Inherit), Set::All(Wide::Inherit));
}

#[test]
fn lengths_go_by_what_they_say() {
    let of = |length: &str| own(&format!("font-size:20px;width:{length}")).width;
    for (length, pixels) in [
        ("1px", 1.0),
        ("72pt", 96.0),
        ("6pc", 96.0),
        ("1in", 96.0),
        ("2.54cm", 96.0),
        ("25.4mm", 96.0),
        ("1.5EM", 30.0),
        ("2ex", 18.36),
        ("2ch", 20.0),
        ("2rem", 32.0),
        ("10vw", 43.2),
        ("10vh", 72.0),
        ("0", 0.0),
        ("+.5px", 0.5),
        ("1e2px", 100.0),
        ("1e30px", 1e6),
        // (Larger than any number is as large as may be, and not nothing.)
        ("1e999px", 1e6),
    ] {
        // (To the next part of a pixel towards nothing, as browsers do.)
        assert_eq!(of(length), Size::Fixed(Px::cut(pixels)), "{length}");
    }
    // 43.2 pixels are 2764.8 parts.
    assert_eq!([43.2, -43.2].map(|pixels| Px::cut(pixels).parts()), [2764, -2764]);
    assert_eq!(of("50%"), Size::Percent(50.0));
    for wrong in ["1", "-1px", "1 px", "1px 1px", "1xx", "none", "calc(1px)"] {
        assert_eq!(of(wrong), Size::Auto, "{wrong}");
    }
    assert_eq!(Size::Percent(25.0).of(Some(Px::new(10.0))), Some(Px::new(2.5)));
    assert_eq!((Size::Percent(25.0).of(None), Size::Auto.of(Some(Px::new(1.0)))), (None, None));
}

#[test]
fn colours_in_all_their_ways() {
    let of = |colour: &str| {
        let Colour { red, green, blue, alpha } = own(&format!("color:{colour}")).color;
        (red, green, blue, alpha)
    };
    for (colour, wanted) in [
        ("#f80", (255, 136, 0, 255)),
        ("#f808", (255, 136, 0, 136)),
        ("#FF8000", (255, 128, 0, 255)),
        ("#ff800040", (255, 128, 0, 64)),
        ("ReD", (255, 0, 0, 255)),
        ("yellowgreen", (154, 205, 50, 255)),
        ("aliceblue", (240, 248, 255, 255)),
        ("transparent", (0, 0, 0, 0)),
        ("rgb(1,2,3)", (1, 2, 3, 255)),
        ("rgb(100%, 50%, 0%)", (255, 128, 0, 255)),
        ("rgba(1,2,300,.5)", (1, 2, 255, 128)),
        ("rgb(1 2 3 / 50%)", (1, 2, 3, 128)),
        ("hsl(120, 100%, 25%)", (0, 128, 0, 255)),
        ("hsl(-120,100%,50%)", (0, 0, 255, 255)),
        ("hsla(0, 0%, 50%, 0)", (128, 128, 128, 0)),
        // Not a colour: as nothing said.
        ("#12", (0, 0, 0, 255)),
        ("#ggg", (0, 0, 0, 255)),
        ("rgb(1,2)", (0, 0, 0, 255)),
        ("lab(1 2 3)", (0, 0, 0, 255)),
    ] {
        assert_eq!(of(colour), wanted, "{colour}");
    }
}

#[test]
fn values_that_stand_for_several() {
    let p = own(
        "margin:1px 2px 3px;padding:4px 5px;border:solid red 2px;border-left:0;border-top-color:blue",
    );
    assert_eq!(
        [p.margin_top, p.margin_right, p.margin_bottom, p.margin_left],
        [px(1.0), px(2.0), px(3.0), px(2.0)]
    );
    assert_eq!((p.padding_top, p.padding_left), (px(4.0), px(5.0)));
    assert_eq!((p.border_right_width, p.border_right_style), (Px::new(2.0), BorderStyle::Solid));
    assert_eq!((p.border_left_width, p.border_left_style), (Px::new(0.0), BorderStyle::None));
    assert_eq!(p.border_top_color, Paint::Is(Colour { blue: 255, ..Colour::BLACK }));
    for (width, seen) in [("1.9px", 1.0), (".1px", 1.0), ("0", 0.0)] {
        assert_eq!(
            own(&format!("border:solid {width}")).border_top_width,
            Px::new(seen),
            "{width}: whole pixels"
        );
    }
    assert_eq!(own("border-style:solid").border_top_width, Px::new(3.0));
    assert_eq!(
        own("border-width:9px").border_top_width,
        Px::new(0.0),
        "none is as wide as it is seen"
    );
    for wrong in
        ["margin:1px 2px 3px 4px 5px", "margin:1px x", "border:red red", "border:1px solid red 2px"]
    {
        assert_eq!(own(wrong), own(""), "{wrong}");
    }
    let p = own("font: italic small-caps bold 20px/1.5 'A B', C  D, sans-serif");
    assert!(
        p.is_italic && p.has_small_capitals && p.font_weight == 700 && p.font_size == Em::new(20.0)
    );
    assert_eq!(p.line_height, LineHeight::Times(1.5));
    assert_eq!(
        *p.font_family,
        [Family::Named("A B".into()), Family::Named("C D".into()), Family::SansSerif]
    );
    assert_eq!(own("font: bold serif"), own(""), "without a size it is none");
    let p = own("line-height:3;font:1em serif");
    assert_eq!(p.line_height, LineHeight::Normal, "what is not said is as at first");
    let p = own("background:url('a b.png') no-repeat right top / 50% #fff fixed");
    let image = p.background_image.unwrap();
    assert_eq!((image.sheet, &*image.text), (8, "a b.png"));
    assert_eq!(
        (p.background_repeat, p.background_position),
        ((false, false), (Size::Percent(100.0), Size::Percent(0.0)))
    );
    assert_eq!(
        p.background_color,
        Paint::Is(Colour { red: 255, green: 255, blue: 255, alpha: 255 })
    );
    let p = own("list-style:none inside");
    assert_eq!((p.list_style, p.is_list_inside), (ListStyle::None, true));
}

#[test]
fn heights_of_lines_go_down_as_they_are_or_as_they_came_out() {
    let of = |height: &str| {
        style(
            "html p em",
            &format!("p{{font-size:20px;line-height:{height}}} em{{font-size:10px}}"),
        )
        .line_height
    };
    assert_eq!(of("1.5"), LineHeight::Times(1.5));
    assert_eq!(of("1.5em"), LineHeight::Fixed(Px::new(30.0)));
    assert_eq!(of("150%"), LineHeight::Fixed(Px::new(30.0)));
    assert_eq!(of("-1"), LineHeight::Normal);
}

#[test]
fn what_stands_alone_is_a_box() {
    let of = |own: &str| (super_display(own), style("html p", &format!("p{{{own}}}")).float);
    assert_eq!(of("display:inline;float:left"), (Display::Block, Float::Left));
    assert_eq!(of("display:inline-table;float:left"), (Display::Table, Float::Left));
    assert_eq!(of("display:none;float:left"), (Display::None, Float::Left));
    assert_eq!(of("display:inline;position:absolute;float:left"), (Display::Block, Float::None));
    assert_eq!(of("display:inline;position:relative"), (Display::Inline, Float::None));
}

fn super_display(own: &str) -> Display {
    style("html p", &format!("p{{{own}}}")).display
}

#[test]
fn what_stands_before_and_behind() {
    let of = |sheet: &str| styles("html q", sheet, Some(Pseudo::Before), &[], "").pop().unwrap();
    assert_eq!(of("").content, Content::Parts([ContentPart::OpenQuote { is_shown: true }].into()));
    let before = of(
        "q{color:red;margin:1px} q::before{content:'\\201C' attr(title) url(a.png);font-size:2em}",
    );
    let Content::Parts(parts) = &before.content else { panic!("it has parts") };
    assert_eq!(parts.len(), 3);
    assert_eq!(parts.first(), Some(&ContentPart::Text("\u{201C}".into())));
    // It is in the element: so it has its colour, but not its margin.
    assert_eq!(
        (before.color.red, before.margin_top, before.font_size),
        (255, px(0.0), Em::new(32.0))
    );
    assert_eq!(of("q:before{content:none}").content, Content::None);
    assert_eq!(of("q:before{content:counter(x)}").content, of("").content);
    assert_eq!(
        own("quotes:'a' 'b' 'c' 'd'").quotes,
        Quotes::Pairs([("a".into(), "b".into()), ("c".into(), "d".into())].into())
    );
}

#[test]
fn turns_in_the_plane() {
    let of = |turn: &str| own(&format!("transform:{turn}")).transform;
    // However many steps there are, it is one matrix, and what of the box's own size is added.
    let moved = of("translate(1em, 50%) scale(2)").unwrap();
    assert_eq!(moved.matrix, [2.0, 0.0, 0.0, 2.0, 16.0, 0.0]);
    assert_eq!((moved.of_width, moved.of_height), ((0.0, 0.0), (0.0, 0.5)));
    // The last step comes first: what it moves is made larger by those before it.
    let moved = of("scale(2) translate(10px, 50%) matrix(1, 0, 0, 1, 3, 0)").unwrap();
    assert_eq!((moved.matrix, moved.of_height), ([2.0, 0.0, 0.0, 2.0, 26.0, 0.0], (0.0, 1.0)));
    assert_eq!(of("matrix(1,2,3,4,5,6)").unwrap().matrix, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    let [a, b, c, d, ..] = of("rotate(90deg)").unwrap().matrix;
    assert!(a.abs() < 1e-9 && (b - 1.0).abs() < 1e-9 && (c + 1.0).abs() < 1e-9 && d.abs() < 1e-9);
    for none in
        ["none", "rotate3d(1,1,1,1deg)", "rotate(1)", "matrix(1,2)", "scale(1", "translate()"]
    {
        assert_eq!(of(none).is_some(), none == "scale(1", "{none}");
    }
}

#[test]
fn fonts_of_the_book() {
    let read = |text: &str| {
        let sheet =
            Sheet::read(&format!("@font-face{{{text}}}"), (1.0, 1.0), &mut meter()).unwrap();
        FontFace::read(sheet.fonts.first().unwrap(), 3).unwrap()
    };
    let font = read(
        "font-family:My  Font;src:local(X), url(a.woff2) format('woff2'), url('b.otf');font-weight:bold;font-style:italic;unicode-range:U+26, u+0-7F, U+4??",
    );
    let font = font.unwrap();
    assert_eq!((&*font.family, font.weight, font.is_italic), ("My Font", 700..=700, true));
    let files: Vec<_> = font.files.iter().map(|file| (file.sheet, &*file.text)).collect();
    assert_eq!(files, [(3, "a.woff2"), (3, "b.otf")]);
    // In order, and what is within another is one with it.
    assert_eq!(font.characters, [0..=0x7F, 0x400..=0x4FF]);
    assert_eq!(read("font-family:A;src:url(a);font-weight:100 900").unwrap().weight, 100..=900);
    assert_eq!((read("src:url(a)"), read("font-family:A;src:local(A)")), (None, None));
}

/// Every name of a property, with a value that is not its first.
const NAMES: [(&str, &str); 93] = [
    ("color", "red"),
    ("font-family", "x"),
    ("font-size", "9px"),
    ("font-weight", "1"),
    ("font-style", "oblique"),
    ("font-variant", "small-caps"),
    ("font-variant-caps", "small-caps"),
    ("line-height", "1"),
    ("letter-spacing", "1px"),
    ("word-spacing", "1px"),
    ("text-align", "end"),
    ("text-indent", "1px"),
    ("text-transform", "uppercase"),
    ("white-space", "pre-line"),
    ("word-wrap", "break-word"),
    ("overflow-wrap", "anywhere"),
    ("word-break", "break-all"),
    ("direction", "rtl"),
    ("list-style-type", "square"),
    ("list-style-position", "inside"),
    ("visibility", "hidden"),
    ("border-collapse", "collapse"),
    ("border-spacing", "1px"),
    ("caption-side", "bottom"),
    ("orphans", "3"),
    ("widows", "3"),
    ("quotes", "none"),
    ("text-decoration", "overline red wavy"),
    ("text-decoration-line", "line-through"),
    ("vertical-align", "text-top"),
    ("content", "'a'"),
    ("display", "none"),
    ("position", "relative"),
    ("float", "right"),
    ("clear", "both"),
    ("margin-top", "9px"),
    ("margin-right", "auto"),
    ("margin-bottom", "9px"),
    ("margin-left", "9px"),
    ("padding-top", "9px"),
    ("padding-right", "9px"),
    ("padding-bottom", "9px"),
    ("padding-left", "9px"),
    ("border-top-style", "solid"),
    ("border-right-style", "ridge"),
    ("border-bottom-style", "double"),
    ("border-left-style", "dotted"),
    ("border-top-color", "red"),
    ("border-right-color", "red"),
    ("border-bottom-color", "red"),
    ("border-left-color", "red"),
    ("width", "1px"),
    ("height", "1px"),
    ("min-width", "1px"),
    ("min-height", "1px"),
    ("max-width", "1px"),
    ("max-height", "1px"),
    ("box-sizing", "border-box"),
    ("-webkit-box-sizing", "border-box"),
    ("background-color", "red"),
    ("background-image", "url(a)"),
    ("background-repeat", "repeat-x"),
    ("background-position", "bottom"),
    ("background-size", "cover"),
    ("overflow", "hidden"),
    ("page-break-before", "always"),
    ("break-before", "avoid"),
    ("page-break-after", "left"),
    ("break-after", "page"),
    ("page-break-inside", "avoid"),
    ("break-inside", "avoid"),
    ("top", "1px"),
    ("right", "1px"),
    ("bottom", "1px"),
    ("left", "1px"),
    ("z-index", "-1"),
    ("transform", "scale(2)"),
    ("-webkit-transform", "skew(1deg)"),
    ("transform-origin", "0 0"),
    ("-webkit-transform-origin", "left top"),
    ("table-layout", "fixed"),
    ("margin", "1px 2px 3px 4px"),
    ("padding", "1px"),
    ("border", "1px solid"),
    ("border-top", "solid"),
    ("border-right", "solid"),
    ("border-bottom", "solid"),
    ("border-left", "solid"),
    ("border-style", "solid"),
    ("border-color", "red"),
    ("font", "9px x"),
    ("list-style", "square"),
    ("background", "red"),
];

#[test]
fn every_property_is_known_by_its_names() {
    for (name, value) in NAMES {
        // As at first, but for what is not inherited from what the paragraph is in.
        let first = own(&format!("{name}:initial"));
        assert_ne!(own(&format!("{name}:{value}")), first, "{name}: {value}");
        assert_eq!(own(&format!("{name}:{value};{name}:initial")), first, "{name}");
        assert_eq!(
            own(&format!("{name}:{value} x!")),
            own(""),
            "{name}: nothing may stand behind it"
        );
    }
    // Of a border that is not seen no width is.
    for side in ["top", "right", "bottom", "left"] {
        let wide = own(&format!("border:solid;border-{side}-width:9px"));
        assert_ne!(wide, own("border:solid"), "{side}");
        assert_eq!(
            own(&format!("border:solid 9px;border-{side}-width:9px;border-{side}-width:initial")),
            own(&format!("border:solid 9px;border-{side}:solid"))
        );
    }
    assert_ne!(own("border:solid;border-width:9px"), own("border:solid"));
    assert_eq!(own("border:solid 9px;border-width:initial"), own("border:solid"));
}

#[test]
fn all_work_is_paid_for() {
    let styler = Styler::new(BASE);
    let sets = |count: usize| std::iter::repeat_n(&Set::Italic(true), count);
    let mut meter = Meter::new(10_000);
    styler.style(styler.first(), sets(100), &mut meter).unwrap();
    assert!(meter.used() > 1_000, "each declaration has its price");
    assert_eq!(styler.style(styler.first(), sets(10_000), &mut meter), Err(Error::WorkLimit));
}

/// What a book says last of `display` counts, and is shown: words for layouts that we do not have too.
#[test]
fn words_for_other_layouts_hide_nothing() {
    for (word, wanted) in [
        ("flex", Display::Block),
        ("grid", Display::Block),
        ("-webkit-box", Display::Block),
        ("flow", Display::Block),
        ("inline-flex", Display::InlineBlock),
        ("contents", Display::Inline),
        ("ruby", Display::Inline),
        ("revert", Display::Inline),
        ("block flow", Display::Block),
        ("inline grid", Display::InlineBlock),
        ("block block", Display::None),
        ("other", Display::None),
    ] {
        assert_eq!(own(&format!("display:none;display:{word}")).display, wanted, "{word}");
    }
}
