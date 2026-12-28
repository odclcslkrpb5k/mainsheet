//! Which sheets count for a chapter, in which order, and what its elements look like by them and by HTML's attributes.

#![expect(
    clippy::unwrap_used,
    clippy::unwrap_in_result,
    clippy::indexing_slicing,
    reason = "tests: a failure is a panic"
)]

#[expect(dead_code, reason = "not all of it is used here")]
#[path = "../../epub-syntax/tests/common/mod.rs"]
mod common;

use common::{CONTAINER, PACKAGE, Parts, book, container, item, package, root};
use mainsheet_css::{
    Align, Base, BorderStyle, Clear, Colour, Content, Direction, Float, ListStyle, Meter, Paint,
    Px, Rules, Size, Style, TextAlign, WhiteSpace,
};
use mainsheet_epub_page::{Error, Styled};
use mainsheet_epub_syntax::{Book, MAX_CHAPTER, Node, Tree};

/// Letters of 16 pixels, on a page of four and a half inches by seven and a half.
const BASE: Base =
    Base { letters: Px::from_whole(16), page: (Px::from_whole(432), Px::from_whole(720)) };

/// A book of one chapter, whose head and body these are, with sheets under their names.
fn parts(head: &str, body: &str, sheets: &[(&str, &str)]) -> Parts {
    let chapter = format!(
        "<html xmlns='http://www.w3.org/1999/xhtml'><head>{head}</head><body>{body}</body></html>"
    );
    let mut items = item("c", "c.xhtml", "");
    let mut parts: Parts = vec![
        (CONTAINER.into(), container(&root(PACKAGE)).into()),
        ("OEBPS/c.xhtml".into(), chapter.into()),
    ];
    for (i, (name, text)) in sheets.iter().enumerate() {
        items += &item(&format!("s{i}"), name, "");
        parts.push((format!("OEBPS/{name}"), (*text).into()));
    }
    let package = package("", &items, "<spine><itemref idref=\"c\"/></spine>");
    parts.insert(1, (PACKAGE.into(), package.into()));
    parts
}

fn styled_with(parts: &Parts, meter: &mut Meter) -> Result<(Tree, Styled), Error> {
    let data = book(parts);
    let mut plenty = Meter::new(1 << 40);
    let book = Book::open(&data, &mut plenty).unwrap();
    let chapter = book.chapters()[0].part.unwrap();
    let tree =
        Tree::read(&book.read(chapter, MAX_CHAPTER, &mut plenty).unwrap(), &mut plenty).unwrap();
    let own = Rules::new(&mut plenty).unwrap();
    let styled = Styled::new((&book, chapter), &tree, (&own, BASE), meter)?;
    Ok((tree, styled))
}

fn styled(head: &str, body: &str, sheets: &[(&str, &str)]) -> (Tree, Styled) {
    styled_with(&parts(head, body, sheets), &mut Meter::new(1 << 32)).unwrap()
}

/// The styles of all elements with a name, in the chapter's order.
fn all(name: &str, (tree, styled): &(Tree, Styled)) -> Vec<Style> {
    let is = |node: &_| matches!(tree.get(*node), Some(Node::Element(_, found)) if found == name);
    tree.nodes().filter(is).map(|node| styled.looks(node).unwrap().style.clone()).collect()
}

/// What the first element of a body looks like, which has this name.
fn one(name: &str, body: &str) -> Style {
    all(name, &styled("", body, &[])).remove(0)
}

fn px(pixels: f64) -> Size {
    Size::Fixed(Px::new(pixels))
}

/// How far the first line of a paragraph is moved in: each sheet here says another number of pixels.
fn indent(head: &str, sheets: &[(&str, &str)]) -> Size {
    all("p", &styled(head, "<p/>", sheets)).remove(0).text_indent
}

#[test]
fn sheets_count_in_the_order_they_are_named() {
    let link = |name: &str| format!("<link rel='stylesheet' href='{name}'/>");
    let (a, b) = (("a.css", "p{text-indent:1px}"), ("b.css", "p{text-indent:2px}"));
    assert_eq!(indent(&(link("a.css") + &link("b.css")), &[a, b]), px(2.0));
    assert_eq!(indent(&(link("b.css") + &link("a.css")), &[a, b]), px(1.0));
    assert_eq!(indent(&(link("a.css") + "<style>p{text-indent:3px}</style>"), &[a]), px(3.0));
    assert_eq!(
        indent(&("<style>p{text-indent:3px}</style>".to_owned() + &link("a.css")), &[a]),
        px(1.0)
    );
    // One that is named twice counts where it stands last.
    assert_eq!(indent(&(link("a.css") + &link("b.css") + &link("a.css")), &[a, b]), px(1.0));
    // Only those for a page, that are no other choice, and that are there.
    for none in [
        "<link rel='stylesheet' media='print' href='a.css'/>",
        "<link rel='alternate stylesheet' href='a.css'/>",
        "<link rel='icon' href='a.css'/>",
        "<link rel='stylesheet' href='none.css'/>",
        "<link rel='stylesheet' href='c.xhtml'/>",
        "<style media='print'>p{text-indent:3px}</style>",
    ] {
        assert_eq!(indent(none, &[a]), px(0.0), "{none}");
    }
}

#[test]
fn sheets_that_name_each_other_count_once() {
    let link = "<link rel='stylesheet' href='a.css'/>";
    // What a sheet names counts before it; of two the later.
    let b = ("b.css", "p{text-indent:2px;margin-left:2px}");
    assert_eq!(indent(link, &[("a.css", "@import 'b.css'; p{text-indent:1px}"), b]), px(1.0));
    assert_eq!(indent(link, &[("a.css", "@import 'b.css';"), b]), px(2.0));
    let c = ("c.css", "p{text-indent:3px}");
    assert_eq!(
        indent(link, &[("a.css", "@import 'c.css'; @import 'b.css'; @import 'c.css';"), b, c]),
        px(3.0)
    );
    // Round in a circle: each once.
    let round = [
        ("a.css", "@import 'd.css'; p{text-indent:1px}"),
        ("d.css", "@import 'a.css'; p{text-indent:4px}"),
    ];
    assert_eq!(indent(link, &round), px(1.0));
    let many = |count: usize| {
        styled_with(&parts(&"<style/>".repeat(count), "", &[]), &mut Meter::new(1 << 32))
    };
    assert!(many(64).is_ok() && many(65).is_err());
    // Each names the next one twice: 2 to the power of 30 ways, and an end.
    let names: Vec<_> = (0..31).map(|i| format!("{i}.css")).collect();
    let texts: Vec<_> = (1..31).map(|i| format!("@import '{i}.css'; @import '{i}.css';")).collect();
    let mut sheets: Vec<_> =
        names.iter().zip(&texts).map(|(a, b)| (a.as_str(), b.as_str())).collect();
    sheets.push(("30.css", ""));
    let parts = parts("<link rel='stylesheet' href='0.css'/>", "", &sheets);
    let error = styled_with(&parts, &mut Meter::new(1 << 40)).unwrap_err();
    assert_eq!(error, Error::Limit("the number of style sheets"));
}

#[test]
fn nothing_is_shown_with_half_of_its_styles() {
    let parts = parts("<style>p{display:none}</style>", &"<p>a</p>".repeat(100), &[]);
    let mut meter = Meter::new(1 << 32);
    styled_with(&parts, &mut meter).unwrap();
    let used = meter.used();
    assert!(styled_with(&parts, &mut Meter::new(used)).is_ok());
    for less in [used - 1, used / 2, used / 100] {
        let error = styled_with(&parts, &mut Meter::new(less)).unwrap_err();
        assert_eq!(error, Error::Styles(mainsheet_css::Error::WorkLimit));
    }
}

#[test]
fn elements_that_are_alike_share_a_style_and_others_do_not() {
    let body = "<p>a</p><p>b</p><p style='color:red'>c</p><p style='color:red'>d</p><p style='color:blue'>e</p>";
    let made = styled("<style>p:last-child{margin:0}</style>", body, &[]);
    let p = all("p", &made);
    assert_eq!((&p[0], &p[2]), (&p[1], &p[3]));
    assert!(p[2] != p[1] && p[3] != p[4]);
    assert_eq!((p[1].margin_top, p[4].margin_top), (px(16.0), px(0.0)));
    let many = styled("", &"<p><i>a</i></p>".repeat(1000), &[]);
    assert!(many.1.count() < 10, "{}", many.1.count());
    // What an attribute says is its own.
    let p = all("p", &styled("", "<p align='center'/><p/><p align='right'/>", &[]));
    assert!(p[0] != p[1] && p[1] != p[2] && p[0] != p[2]);
    // Alike, but in others.
    let made = styled("<style>div{color:red}</style>", "<div><p/></div><p/>", &[]);
    let p = all("p", &made);
    assert_eq!((p[0].color.red, p[1].color), (255, Colour::BLACK));
}

#[test]
fn places_among_others_are_counted() {
    let of = |selector: &str| {
        let made = styled(
            &format!("<style>{selector}{{text-indent:1px}}</style>"),
            "<p/><q/>text<p/><p/>",
            &[],
        );
        let is: Vec<_> = all("p", &made).iter().map(|p| p.text_indent != px(0.0)).collect();
        [is[0], is[1], is[2]]
    };
    assert_eq!(of("p:first-child"), [true, false, false]);
    assert_eq!(of("p:nth-child(3)"), [false, true, false]);
    assert_eq!(of("p:nth-of-type(2)"), [false, true, false]);
    assert_eq!(of("p:nth-last-of-type(1)"), [false, false, true]);
    assert_eq!(of("q + p"), [false, true, false]);
}

#[test]
fn what_is_of_an_element_has_a_look_of_its_own() {
    let head = "<style>p{color:red} p:before{content:'x';font-size:2em} p:after{content:none} p:first-line{color:blue}</style>";
    let made = styled(head, "<p/><div/>", &[]);
    let (tree, styled) = &made;
    let is = |node: &_| matches!(tree.get(*node), Some(Node::Element(_, "p")));
    let looks = styled.looks(tree.nodes().find(is).unwrap()).unwrap();
    let before = looks.before.unwrap();
    assert!(
        before.content != Content::None
            && before.font_size == Px::new(32.0)
            && before.color.red == 255
    );
    assert!(looks.after.is_none() && looks.first_letter.is_none());
    assert_eq!(looks.first_line.unwrap().color.blue, 255);
    let text = tree.nodes().find(|node| matches!(tree.get(*node), Some(Node::Text(_))));
    assert!(text.is_none_or(|text| styled.looks(text).is_none()));
}

#[test]
fn addresses_in_sheets_know_where_they_begin() {
    let sheet = ("s/a.css", "@font-face{font-family:F;src:url(f.ttf)} p{background:url(b.png)}");
    let made = styled(
        "<link rel='stylesheet' href='s/a.css'/>",
        "<p/><p style='background:url(b.png)'/>",
        &[sheet],
    );
    let p = all("p", &made);
    let from = |style: &Style| made.1.sheet(style.background_image.as_ref().unwrap().sheet);
    assert!(from(&p[0]).is_some() && from(&p[1]).is_none());
    assert_eq!(made.1.fonts()[0].files[0].sheet, 0);
}

#[test]
fn attributes_of_html_say_how_things_look() {
    let red = Colour { red: 255, ..Colour::BLACK };
    assert_eq!(one("p", "<p align='CENTER'/>").text_align, TextAlign::Center);
    assert_eq!(one("div", "<div align='justify' dir='rtl'/>").direction, Direction::Rtl);
    let img = one("img", "<img align='right' width='50%' height=' 20px ' border='2' hspace='3'/>");
    assert_eq!((img.float, img.width, img.height), (Float::Right, Size::Percent(50.0), px(20.0)));
    assert_eq!(
        (img.border_top_style, img.border_left_width, img.margin_left),
        (BorderStyle::Solid, Px::new(2.0), px(3.0))
    );
    assert_eq!(one("img", "<img align='middle'/>").vertical_align, Align::Middle);
    assert_eq!(one("br", "<br clear='all'/>").clear, Clear::Both);
    let font = one("font", "<font color='red' size='+2'/>");
    assert_eq!((font.color, font.font_size), (red, Px::new(24.0)));
    assert_eq!(one("font", "<font size='7'/>").font_size, Px::new(48.0));
    assert_eq!(one("font", "<font size='-9'/>").font_size, Px::new(10.0));
    assert_eq!(one("ol", "<ol type='A'/>").list_style, ListStyle::UpperAlpha);
    let hr = one("hr", "<hr width='40' align='left' size='5'/>");
    assert_eq!(
        (hr.width, hr.margin_left, hr.margin_right, hr.height),
        (px(40.0), px(0.0), Size::Auto, px(5.0))
    );
    // What a book says counts before an attribute, and what is no value is none.
    let made = styled("<style>*{text-align:right}</style>", "<p align='center'/>", &[]);
    assert_eq!(all("p", &made)[0].text_align, TextAlign::Right);
    assert_eq!(one("p", "<p align='x' width='5'/>"), one("p", "<p/>"));
    assert_eq!(one("img", "<img width='x' height='-5'/>"), one("img", "<img/>"));
}

#[test]
fn a_table_speaks_for_its_cells_and_not_for_those_of_a_table_within() {
    let table = "<table border='3' cellpadding='4' cellspacing='5' align='center' bgcolor='#ff0000'><tr valign='top'>\
        <td nowrap='nowrap'><table><tr><td/></tr></table></td><td width='0'/></tr></table>";
    let made = styled("", table, &[]);
    let (tables, cells) = (all("table", &made), all("td", &made));
    assert_eq!(
        (tables[0].border_top_width, tables[0].border_top_style),
        (Px::new(3.0), BorderStyle::Outset)
    );
    assert_eq!((tables[0].margin_left, tables[0].border_spacing.0), (Size::Auto, Px::new(5.0)));
    assert_eq!(tables[0].background_color, Paint::Is(Colour { red: 255, ..Colour::BLACK }));
    assert_eq!((cells[0].padding_top, cells[0].border_left_width), (px(4.0), Px::new(1.0)));
    assert_eq!((cells[0].white_space, cells[0].vertical_align), (WhiteSpace::Nowrap, Align::Top));
    assert_eq!((cells[1].padding_top, cells[1].border_left_width), (px(1.0), Px::new(0.0)));
    assert_eq!((cells[2].padding_top, cells[2].width), (px(4.0), Size::Auto));
}
