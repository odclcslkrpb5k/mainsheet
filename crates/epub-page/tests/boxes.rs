//! What stands below what, and what stands in lines: chapters, and their boxes written as text.

#![expect(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests: a failure is a panic")]

mod common;

use common::{parts, styled, styled_with};
use mainsheet_css::Meter;
use mainsheet_epub_page::{BoxId, Boxes, Error, Group, Inside, Item, Picture};
use mainsheet_epub_syntax::{Node, NodeId, Tree};
use std::fmt::Write;

struct Made {
    tree: Tree,
    boxes: Boxes,
}

fn made(head: &str, body: &str) -> Made {
    let (tree, styled) = styled(head, body, &[]);
    let boxes = Boxes::new(&tree, &styled, &mut Meter::new(1 << 32)).unwrap();
    Made { tree, boxes }
}

impl Made {
    fn name(&self, node: Option<NodeId>) -> String {
        match node.and_then(|node| self.tree.get(node)) {
            Some(Node::Element(_, name)) => name.to_owned(),
            Some(Node::Text(_)) => "text".to_owned(),
            None => String::new(),
        }
    }

    /// `p{a <b:bold> [img] / }`: blocks in `( )`, lines in `{ }`; `/` ends a line, `|` stands where a piece of text is not
    /// from right behind the one before; `~` floats and `@` is placed.
    fn show(&self, id: BoxId, out: &mut String) {
        let block = self.boxes.get(id).unwrap();
        out.push_str(&self.name(block.node));
        if let Some(mark) = &block.mark {
            write!(out, "'{mark}'").unwrap();
        }
        match &block.inside {
            Inside::Blocks(blocks) => {
                out.push('(');
                for id in blocks {
                    self.show(*id, out);
                }
                out.push(')');
            }
            Inside::Lines(items) => self.lines(items, out),
            Inside::Picture(Picture::Styled(address)) => write!(out, "[{}]", address.text).unwrap(),
            Inside::Picture(Picture::Named(_) | Picture::Drawn(_)) => out.push_str("[]"),
            Inside::Table(table) => {
                out.push('#');
                for id in &table.captions {
                    self.show(*id, out);
                }
                for row in &table.rows {
                    let group = &table.groups[usize::try_from(row.group).unwrap()].0;
                    out.push_str(match group {
                        Group::Head => "^",
                        Group::Body => ";",
                        Group::Foot => "_",
                    });
                    for cell in &row.cells {
                        if (cell.columns, cell.rows) != (1, 1) {
                            write!(out, "{}x{}", cell.columns, cell.rows).unwrap();
                        }
                        self.show(cell.block, out);
                    }
                }
                out.push('#');
            }
        }
    }

    fn lines(&self, items: &[Item], out: &mut String) {
        out.push('{');
        let mut last: Option<(NodeId, u32)> = None;
        for item in items {
            match item {
                Item::Text { start, len, from, .. } => {
                    let is_other = |(node, _)| last.is_some_and(|last| last.0 == node);
                    if from.is_some_and(is_other) && *from != last {
                        out.push('|');
                    }
                    out.push_str(self.boxes.text(*start, *len));
                    last = from.map(|(node, at)| (node, at + len));
                }
                Item::Open { node, goes_on, .. } => {
                    write!(out, "<{}{}", if *goes_on { ".." } else { "" }, self.name(*node))
                        .unwrap();
                    out.push(':');
                }
                Item::Close { goes_on, .. } => out.push_str(if *goes_on { "..>" } else { ">" }),
                Item::Break { .. } => out.push('/'),
                Item::Atom(id) => self.show(*id, out),
                Item::Float(id) => {
                    out.push('~');
                    self.show(*id, out);
                }
                Item::Placed(id) => {
                    out.push('@');
                    self.show(*id, out);
                }
            }
        }
        out.push('}');
    }
}

/// The boxes of a body, without its own.
fn boxes_with(head: &str, body: &str) -> String {
    let made = made(head, body);
    let mut out = String::new();
    made.show(made.boxes.root(), &mut out);
    out.strip_prefix("body").unwrap().to_owned()
}

fn boxes(body: &str) -> String {
    boxes_with("", body)
}

#[test]
fn lines_and_blocks_are_told_apart() {
    assert_eq!(boxes("a <b>b</b> c"), "{a <b:b> c}");
    assert_eq!(boxes("<p>a</p> <p>b</p>"), "(p{a}p{b})");
    assert_eq!(boxes("a<p>b</p>c<br/>"), "({a}p{b}{c/})");
    assert_eq!(boxes("<div><div> </div></div>"), "(div(div{}))");
    // A block in what stands in a line breaks that in two, and it goes on after it.
    assert_eq!(boxes("<i>a<b>b<p>c</p>d</b>e</i>"), "({<i:a<b:b..>..>}p{c}{<..i:<..b:d>e>})");
    // Nothing is left of a line in which nothing is.
    assert_eq!(boxes("<i> <p>a</p> </i>"), "(p{a})");
    let head = "<style>q{display:none} em{display:inline-block} i{position:absolute} b{float:left}</style>";
    assert_eq!(boxes_with(head, "a<q>b</q><em>c</em><i>d</i><b>e</b>"), "{aem{c}@i{d}~b{e}}");
    assert_eq!(boxes_with(head, "<p>a</p><b>e</b> <p>c</p>"), "(p{a}{~b{e}}p{c})");
    assert_eq!(boxes("<img src='a'/> x"), "{img[] x}");
}

#[test]
fn spaces_are_one_or_none() {
    assert_eq!(boxes("<p>\n  a \t b\n</p>"), "(p{a |b })");
    assert_eq!(boxes("a <b> b</b> <i> </i>c"), "{a <b:b> <i:>c}");
    assert_eq!(boxes("a<br/> b"), "{a/|b}".replace('|', ""));
    assert_eq!(boxes("a\u{A0} \u{A0}b"), "{a\u{A0} \u{A0}b}", "one that is kept is a letter");
    let styled = |space: &str| {
        boxes_with(&format!("<style>p{{white-space:{space}}}</style>"), "<p> a  b\n c</p>")
    };
    assert_eq!(styled("nowrap"), "(p{a |b |c})");
    assert_eq!(styled("pre"), "(p{ a  b/| c})");
    assert_eq!(styled("pre-wrap"), "(p{ a  b/| c})");
    assert_eq!(styled("pre-line"), "(p{a |b/|c})");
}

#[test]
fn text_knows_where_it_stood() {
    let made = made("<style>p{text-transform:uppercase}</style>", "<p>\n stra\u{149}e x</p>");
    let Inside::Blocks(blocks) = &made.boxes.get(made.boxes.root()).unwrap().inside else {
        panic!("blocks")
    };
    let Inside::Lines(items) = &made.boxes.get(blocks[0]).unwrap().inside else { panic!("lines") };
    let pieces: Vec<_> = items
        .iter()
        .map(|item| {
            let Item::Text { start, len, from, .. } = item else { panic!("text") };
            (made.boxes.text(*start, *len), from.unwrap().1)
        })
        .collect();
    // The letter that became two ends its piece, and the next begins where it is in the chapter.
    assert_eq!(pieces, [("STRA\u{2BC}N", 2), ("E X", 8)]);
}

#[test]
fn letters_are_changed_as_styles_say() {
    let of = |how: &str, text: &str| {
        boxes_with(&format!("<style>body{{text-transform:{how}}}</style>"), text)
    };
    assert_eq!(
        of("capitalize", "o'neil and <b>s</b>ons d\u{E9}j\u{E0}"),
        "{O'neil And <b:S>ons D\u{E9}j\u{E0}}"
    );
    assert_eq!(of("lowercase", "A\u{C9}"), "{a\u{E9}}");
}

#[test]
fn items_of_lists_are_counted() {
    let li = "<li>x</li>";
    let list = |what: &str| boxes(&format!("<ol {what}>{li}{li}</ol>"));
    assert_eq!(list(""), "(ol(li'1.'{x}li'2.'{x}))");
    assert_eq!(list("start='9' type='i'"), "(ol(li'ix.'{x}li'x.'{x}))");
    assert_eq!(list("reversed='reversed'"), "(ol(li'2.'{x}li'1.'{x}))");
    assert_eq!(
        boxes("<ol><li value='26' type='a'/><li type='a'/></ol>"),
        "(ol(li'z.'{}li'aa.'{}))"
    );
    assert_eq!(boxes("<ul><li>x</li></ul>"), "(ul(li'\u{2022}'{x}))");
    assert_eq!(boxes("<ul style='list-style:none'><li>x</li></ul>"), "(ul(li{x}))");
    assert_eq!(
        boxes("<ul style='list-style:upper-roman inside'><li>x</li></ul>"),
        "(ul(li{I.\u{A0}x}))"
    );
    let numbers = |style: &str, number: i32| {
        boxes(&format!("<ol style='list-style:{style}'><li value='{number}'/></ol>"))
    };
    for (style, number, wanted) in [
        ("lower-roman", 3999, "mmmcmxcix"),
        ("upper-roman", 4000, "4000"),
        ("lower-roman", 0, "0"),
        ("lower-alpha", 703, "aaa"),
        ("upper-alpha", -1, "-1"),
        ("lower-greek", 18, "\u{3C3}"),
        ("lower-greek", 25, "\u{3B1}\u{3B1}"),
        ("decimal-leading-zero", 7, "07"),
        ("decimal", 7, "7"),
    ] {
        assert_eq!(numbers(style, number), format!("(ol(li'{wanted}.'{{}}))"));
    }
}

#[test]
fn styles_put_things_before_and_behind() {
    let of = |style: &str, body: &str| boxes_with(&format!("<style>{style}</style>"), body);
    assert_eq!(
        of("p:before{content:'\\2014  ' attr(title)}", "<p title='t'>a</p>"),
        "(p{<:\u{2014} t>a})"
    );
    assert_eq!(of("p:after{content:'x';display:block}", "<p>a</p>"), "(p({a}{x}))");
    assert_eq!(of("p:after{content:'x';float:right}", "<p>a</p>"), "(p{a~{x}})");
    assert_eq!(of("p:before{content:url(a.png)}", "<p>a</p>"), "(p{<:[a.png]>a})");
    assert_eq!(
        boxes("<q>a <q>b</q></q>"),
        "{<q:<:\u{201C}>a <q:<:\u{2018}>b<:\u{2019}>><:\u{201D}>>}"
    );
    assert_eq!(boxes("<q xml:lang='fr-CA'>a</q>"), "{<q:<:\u{AB}>a<:\u{BB}>>}");
    assert_eq!(of("body{quotes:'(' ')'}", "<q><q>a</q></q>"), "{<q:<:(><q:<:(>a<:)>><:)>>}");
    assert_eq!(of("q{quotes:none}", "<q>a</q>"), "{<q:<:>a<:>>}");
}

#[test]
fn a_first_letter_is_found_with_its_signs() {
    let of = |style: &str, body: &str| {
        boxes_with(&format!("<style>.x:first-letter{{{style}}}</style>"), body)
    };
    assert_eq!(
        of("color:red", "<p class='x'> \u{201C}Oh!\u{201D}</p>"),
        "(p{<:\u{201C}O>h!\u{201D}})"
    );
    assert_eq!(of("float:left", "<p class='x'><i>A</i>b</p>"), "(p{<i:~{A}>b})");
    assert_eq!(of("color:red", "<div class='x'><p>ab</p><p>c</p></div>"), "(div(p{<:a>b}p{c}))");
    assert_eq!(of("color:red", "<p class='x'>e\u{301}t</p>"), "(p{<:e\u{301}>t})");
    assert_eq!(of("color:red", "<p class='x'><img/>ab</p>"), "(p{img[]ab})", "a picture is none");
    assert_eq!(of("color:red", "<p class='x'>...</p>"), "(p{<:...>})");
}

#[test]
fn tables_have_all_their_parts() {
    let table = |inside: &str| boxes(&format!("<table>{inside}</table>"));
    assert_eq!(
        table(
            "<caption>c</caption><thead><tr><th>h</th></tr></thead> <tr> <td>a</td> <td colspan='2' rowspan='0'>b</td></tr>"
        ),
        "(table#caption{c}^th{h};td{a}2x0td{b}#)"
    );
    assert_eq!(
        table("<tfoot><tr><td>f</td></tr></tfoot><tr><td>a</td></tr>"),
        "(table#_td{f};td{a}#)"
    );
    // What is missing is put in: a cell, a row, a table.
    assert_eq!(table("a<b>b</b><tr><td>c</td>d</tr>"), "(table#;{a<b:b>};td{c}{d}#)");
    let head = "<style>i{display:table-cell} u{display:table-row}</style>";
    assert_eq!(boxes_with(head, "a <i>b</i> <i>c</i> d"), "({a }#;i{b}i{c}#{d})");
    assert_eq!(boxes_with(head, "<u><i>b</i></u><u>c</u>"), "(#;i{b};{c}#)");
    assert_eq!(table("<tr><td colspan='70000' rowspan='x'/></tr>"), "(table#;1000x1td{}#)");
    assert_eq!(table(" "), "(table##)");
    let made =
        made("", "<table><colgroup span='3'/><colgroup><col span='2'/><col/></colgroup></table>");
    let Inside::Blocks(blocks) = &made.boxes.get(made.boxes.root()).unwrap().inside else {
        panic!("blocks")
    };
    let Inside::Table(table) = &made.boxes.get(blocks[0]).unwrap().inside else {
        panic!("a table")
    };
    assert_eq!(table.columns.iter().map(|column| column.1).collect::<Vec<_>>(), [3, 2, 1]);
}

#[test]
fn formulas_stand_in_a_row() {
    let of = |inside: &str| {
        let body = format!("<math xmlns='http://www.w3.org/1998/Math/MathML'>{inside}</math>");
        boxes(&body).trim_start_matches("{<math:").trim_end_matches(">}").to_owned()
    };
    let (x, two) = ("<mi>x</mi>", "<mn>2</mn>");
    assert_eq!(of(&format!("<mfrac>{x}{two}</mfrac>")), "x/2");
    assert_eq!(of(&format!("<msup>{x}<mrow>{x}<mo>+</mo>{two}</mrow></msup>")), "x^(x + 2)");
    assert_eq!(
        of(&format!("<msubsup>{x}{two}{x}</msubsup><mo>=</mo><msqrt>{x}</msqrt>")),
        "x_2^x = \u{221A}(x)"
    );
    assert_eq!(
        of(&format!(
            "<mtable><mtr><mtd>{x}</mtd><mtd>{two}</mtd></mtr><mtr><mtd>{x}</mtd></mtr></mtable>"
        )),
        "[x, 2; x]"
    );
    assert!(made("", "<math xmlns='http://www.w3.org/1998/Math/MathML'/>").boxes.has_formulas());
    assert!(!made("", "<p/>").boxes.has_formulas());
    let own = "<math xmlns='http://www.w3.org/1998/Math/MathML' altimg='a.png'><mi>x</mi></math>";
    assert_eq!(boxes(own), "{math[]}", "the book's own picture");
}

#[test]
fn limits_hold_and_all_work_is_paid_for() {
    let build = |head: &str, body: &str, work: u64| {
        let (tree, styled) =
            styled_with(&parts(head, body, &[]), &mut Meter::new(1 << 40)).unwrap();
        let mut meter = Meter::new(work);
        Boxes::new(&tree, &styled, &mut meter).map(|boxes| (boxes.count(), meter.used()))
    };
    let (_, few) = build("", &"<p>a</p>".repeat(10), 1 << 30).unwrap();
    let (count, many) = build("", &"<p>a</p>".repeat(1010), 1 << 30).unwrap();
    assert!(count == 1011 && many > few + 1000 * 400, "{few} {many}");
    let error = build("", &"a".repeat(10_000), 10_000).unwrap_err();
    assert_eq!(error, Error::Styles(mainsheet_css::Error::WorkLimit));
    // What a style adds to one element is cut, and all of it together has an end.
    let head = format!("<style>p:before{{content:'{}'}}</style>", "x".repeat(2000));
    assert_eq!(boxes_with(&head, "<p/>"), format!("(p{{<:{}>}})", "x".repeat(1024)));
    let error = build(&head, &"<p/>".repeat(1025), 1 << 40).unwrap_err();
    assert_eq!(error, Error::Limit("the text that styles add"));
}
