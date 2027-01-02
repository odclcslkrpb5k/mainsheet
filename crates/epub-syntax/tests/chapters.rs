//! Chapters as trees: what is in them, and where they end if they are not whole.

#![expect(clippy::unwrap_used, reason = "tests: a failure is a panic")]

use mainsheet_epub_syntax::{Error, MAX_CHAPTER, Meter, Node, NodeId, Tree};

fn read(text: &str) -> Result<Tree, Error> {
    Tree::read(text.as_bytes(), &mut Meter::new(1 << 30))
}

/// A chapter with this in its body.
fn chapter(body: &str) -> String {
    format!(
        "<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:e=\"http://www.idpf.org/2007/ops\"><head><title>T</title></head><body>{body}</body></html>"
    )
}

/// What the tree has under a node, as it would be written: attributes in `[]`.
fn written(tree: &Tree, node: NodeId) -> String {
    match tree.get(node).unwrap() {
        Node::Text(text) => text.to_owned(),
        Node::Element(_, name) => {
            let said: Vec<_> = tree.attributes(node).map(|(n, v)| format!("[{n}={v}]")).collect();
            let within: Vec<_> = tree.children(node).map(|child| written(tree, child)).collect();
            format!("{name}{}({})", said.concat(), within.concat())
        }
    }
}

/// What the body has.
fn body(text: &str) -> String {
    let tree = read(text).unwrap();
    assert!(tree.cut().is_none(), "{:?}", tree.cut());
    let body = tree.children(tree.root().unwrap()).last().unwrap();
    written(&tree, body)
}

#[test]
fn elements_text_and_what_is_said_of_them() {
    let text =
        "<p class=\"a b\" id='x'>One <em>two</em> &nbsp;&eacute;&#8212;<![CDATA[<&]]></p><hr/>";
    assert_eq!(
        body(&chapter(text)),
        "body(p[class=a b][id=x](One em(two) \u{a0}\u{e9}\u{2014}<&)hr())"
    );
    // Text that comes in pieces is one.
    let tree = read(&chapter("a&amp;b<!-- c -->d")).unwrap();
    let body = tree.children(tree.root().unwrap()).last().unwrap();
    let parts: Vec<_> = tree.children(body).map(|child| tree.get(child).unwrap()).collect();
    assert_eq!(parts, [Node::Text("a&bd")]);
    assert_eq!(tree.parent(body), tree.root());
    assert_eq!(tree.count(), 6);
}

#[test]
fn only_what_is_to_be_seen_is_there() {
    let scripts =
        "<script>x</script><p onclick=\"x\" class=\"c\">a</p><template><p>b</p></template>";
    assert_eq!(body(&chapter(scripts)), "body(p[class=c](a))");
    // Words of an unknown language are text whatever the elements are called, as in browsers. Of a choice by what readers know, what is for all others is there.
    let others = "<e:switch><e:case required-namespace=\"x\"><p>a</p></e:case><e:default><p>d</p></e:default></e:switch><style xmlns=\"other\">p {}</style><p xmlns=\"\">b</p><p>c</p>";
    assert_eq!(body(&chapter(others)), "body(div(div(p(d)))style(p {})p(b)p(c))");
    // In a drawing they are nothing.
    let within = "<svg xmlns=\"http://www.w3.org/2000/svg\"><x:y xmlns:x=\"other\">a</x:y></svg>";
    assert_eq!(body(&chapter(within)), "body(svg())");
    // A value that is longer than any is left out, and that is told.
    let long = |letters: usize| {
        let tree = read(&chapter(&format!("<p title='{}'/>", "a".repeat(letters)))).unwrap();
        (tree.lacks(), tree.attribute(tree.nodes().last().unwrap(), "title").is_some())
    };
    assert_eq!((long(1 << 20), long((1 << 20) + 1)), ((false, true), (true, false)));
    // Drawings and formulas stay, and what books say of elements has one name whatever stands before the colon.
    let drawn = "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:l=\"http://www.w3.org/1999/xlink\"><image l:href=\"a.png\"/></svg><math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mi>x</mi></math><a e:type=\"noteref\" xml:lang=\"fr\" e:other=\"\">1</a>";
    assert_eq!(
        body(&chapter(drawn)),
        "body(svg(image[xlink:href=a.png]())math(mi(x))a[epub:type=noteref][xml:lang=fr](1))"
    );
}

/// What is left of a chapter that ends in this and then a fault: its body, and the names of the elements that were closed
/// there. `None` if nothing is.
#[expect(clippy::unwrap_in_result, reason = "none is what the chapter comes to, and not a failure")]
fn cut(text: &str) -> Option<(String, String)> {
    let whole = chapter(&(text.to_owned() + "<0>"));
    let tree = match read(&whole) {
        Err(Error::Xml(_)) => return None,
        tree => tree.unwrap(),
    };
    let cut = tree.cut().unwrap();
    assert!(matches!(cut.why, Error::Xml(_)));
    let names = cut.open.iter().map(|node| match tree.get(*node).unwrap() {
        Node::Element(_, name) | Node::Text(name) => name,
    });
    let names = names.collect::<Vec<_>>().join(" ");
    let body = cut.open.iter().find(|node| tree.parent(**node) == tree.root()).unwrap();
    Some((written(&tree, *body), names))
}

#[test]
fn a_fault_ends_the_chapter_after_its_last_whole_block() {
    for (text, left, open) in [
        ("<p>a</p><p>b", "body(p(a))", "html body"),
        ("<p>a</p>b", "body(p(a))", "html body"),
        ("<p>a</p>b<em>c</em><img/>", "body(p(a))", "html body"),
        // However deep: books stand in one great element.
        ("<div><div><p>a</p><p>b</p><p>c</div>", "body(div(div(p(a)p(b))))", "html body div div"),
        ("<div><p>a</p></div><div><p>b", "body(div(p(a)))", "html body"),
        ("<ul><li>a</li><li>b", "body(ul(li(a)))", "html body ul"),
        ("<ul><li><p>a</p><p>b", "body(ul(li(p(a))))", "html body ul li"),
        // A part of a table would be worse than none.
        ("<p>a</p><table><tr><td><p>b</p>", "body(p(a))", "html body"),
        ("<p>a</p><span><p>b</p>", "body(p(a))", "html body"),
    ] {
        let found = cut(text).unwrap();
        assert_eq!((found.0.as_str(), found.1.as_str()), (left, open), "{text}");
    }
    for nothing in ["", "a", "<p>a", "<div><p>a", "<table><tr><td>a</td></tr>"] {
        assert_eq!(cut(nothing), None, "{nothing}");
    }
}

#[test]
fn what_is_no_chapter_is_refused() {
    let own = "<!DOCTYPE html [<!ENTITY nbsp 'x'>]>".to_owned() + &chapter("<p>a&nbsp;</p>");
    let refused = Error::Refused("a chapter with a document type of its own");
    assert_eq!(read(&own).unwrap_err(), refused);
    let named = "<!DOCTYPE html PUBLIC '-//W3C//DTD XHTML 1.1//EN' 'http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd'>";
    assert_eq!(body(&(named.to_owned() + &chapter("<p>a</p>"))), "body(p(a))");
    for other in ["<html><body/></html>", "<svg xmlns=\"http://www.w3.org/2000/svg\"/>"] {
        assert_eq!(
            read(other).unwrap_err(),
            Error::Refused("a chapter that is no XHTML"),
            "{other}"
        );
    }
    assert!(matches!(read("").unwrap_err(), Error::Xml(_)));
    // An entity that XHTML does not have is a fault like any other.
    let unknown = read(&chapter("<p>a</p><p>&none;</p>")).unwrap();
    assert!(matches!(unknown.cut().unwrap().why, Error::Xml(_)));
}

#[test]
fn limits_hold_and_all_work_is_paid_for() {
    let deep = |n: usize| read(&chapter(&("<div>".repeat(n) + "<p>a</p>" + &"</div>".repeat(n))));
    // With `html`, `body` and `p`.
    assert!(deep(253).unwrap().cut().is_none());
    assert!(deep(254).is_err());
    let many = read(&chapter(&"<p>a</p>".repeat(210_000))).unwrap();
    assert_eq!(many.cut().unwrap().why, Error::Limit("the number of elements"));
    let long = format!("<p id=\"{}\" class=\"c\">a</p>", "x".repeat((1 << 20) + 1));
    assert_eq!(body(&chapter(&long)), "body(p[class=c](a))");
    let names: Vec<_> = (0..5000).map(|i| format!("<a{i}/>")).collect();
    let names = read(&chapter(&("<p>a</p>".to_owned() + &names.concat()))).unwrap();
    assert_eq!(names.cut().unwrap().why, Error::Limit("the number of names"));
    let large = vec![b' '; MAX_CHAPTER + 1];
    let error = Tree::read(&large, &mut Meter::new(u64::MAX)).unwrap_err();
    assert_eq!(error, Error::Limit("the size of a chapter"));

    let text = chapter(&"<p class=\"x\">some <em>text</em></p>".repeat(1000));
    let mut meter = Meter::new(1 << 30);
    Tree::read(text.as_bytes(), &mut meter).unwrap();
    let used = meter.used();
    assert!(Tree::read(text.as_bytes(), &mut Meter::new(used)).unwrap().cut().is_none());
    for part in 1..16 {
        let mut meter = Meter::new(used * part / 16);
        // As far as it came: the end of the work is an end like others.
        let tree = Tree::read(text.as_bytes(), &mut meter).unwrap();
        assert_eq!(tree.cut().unwrap().why, Error::WorkLimit, "{part}/16");
        assert_eq!(meter.left(), 0, "{part}/16");
    }
}
