//! Layers: what is hidden is neither drawn, nor read, nor a link; and rules that go round in circles end.
#![expect(clippy::unwrap_used, reason = "test helpers: a failure is a test failure")]

#[expect(dead_code, reason = "this file uses only part of the shared test writer")]
mod support;

use mainsheet_pdf_interp::{
    Links, Options, Switched, layers, page_text, page_text_switched, render_switched,
};
use mainsheet_pdf_syntax::{Document, Limits};
use support::{render, stream, whole};

/// A page 100 points square that shows `content`, with `annots`; layer 5 is on and 6 is off, `more` are
/// the objects from 7 on, and /A to /D the properties 5 to 8.
fn page(content: &str, annots: &str, more: &[&str]) -> Vec<u8> {
    let font = "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Courier >> >>";
    let names = "/Properties << /A 5 0 R /B 6 0 R /C 7 0 R /D 8 0 R >>";
    let mut bodies = vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R 6 0 R] /D << /OFF [6 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << {font} {names} >> /Annots [{annots}] >>").into_bytes(),
        stream("", content.as_bytes()),
        b"<< /Type /OCG /Name (on) >>".to_vec(),
        b"<< /Type /OCG /Name (off) >>".to_vec(),
    ];
    bodies.extend(more.iter().map(|m| m.as_bytes().to_vec()));
    whole(&bodies)
}

/// Whether the middle of the page is drawn on.
fn is_drawn(bytes: &[u8]) -> bool {
    let drawn = render(bytes, &Options::default());
    assert!(drawn.features.is_empty(), "{}", drawn.features);
    drawn.pixmap.pixel(50, 50).unwrap().0 != [255; 3]
}

#[test]
fn hidden_text_is_not_read_and_what_follows_it_stays_in_its_place() {
    let content = "BT /F 10 Tf 10 50 Td (a) Tj /OC /B BDC (hidden) Tj EMC (b) Tj 0 -12 Td /OC /A BDC (shown) Tj EMC ET";
    let bytes = page(content, "", &[]);
    let doc = Document::open(&bytes, Limits::default()).unwrap();
    let text = page_text(&doc, doc.pages().unwrap().first().unwrap());
    assert_eq!(text.text(0..text.len()), "a b\nshown");
    // Seven letters of 6 points each lie between the start of "a" and that of "b".
    let [b] = *text.bounds(2..3).as_slice() else { panic!("no b") };
    assert!((b[0] - 52.0).abs() < 0.01, "{b:?}");
}

#[test]
fn a_link_of_a_hidden_layer_is_none() {
    let link = |layer: u32| {
        let annots =
            format!("<< /Subtype /Link /Rect [0 0 100 100] /OC {layer} 0 R /Dest [0 /Fit] >>");
        let bytes = page("", &annots, &[]);
        let doc = Document::open(&bytes, Limits::default()).unwrap();
        Links::of(&doc, doc.pages().unwrap().first().unwrap()).at(50.0, 50.0)
    };
    assert_eq!((link(5), link(6)), (Some(0), None));
}

#[test]
fn marks_end_where_they_should() {
    let square = "0 0 100 100 re f";
    for (content, drawn) in [
        (format!("/OC /B BDC {square} EMC"), false),
        (format!("/OC /B BDC EMC {square}"), true),
        // The end belongs to the mark within.
        (format!("/OC /B BDC /X BMC EMC {square} EMC"), false),
        (format!("/X BMC /OC /B BDC EMC {square} EMC"), true),
        // An end too many, and a name that stands for nothing.
        (format!("EMC EMC /OC /B BDC {square}"), false),
        (format!("/OC /Nothing BDC {square} EMC"), true),
        (format!("/Span /B BDC {square} EMC"), true),
    ] {
        assert_eq!(is_drawn(&page(&content, "", &[])), drawn, "{content}");
    }
}

#[test]
fn rules_that_go_round_in_circles_end() {
    // 7 is a rule about itself and 8, sixteen times over, and 8 about 7.
    let itself = format!("<< /Type /OCMD /P /AllOff /OCGs [{}] >>", "7 0 R 8 0 R ".repeat(16));
    let other = format!("<< /Type /OCMD /VE [/And {}] >>", "[/Or 7 0 R [/Not 7 0 R]] ".repeat(16));
    let bytes =
        page("/OC /C BDC 0 0 100 100 re f EMC /OC /D BDC 0 0 9 9 re f EMC", "", &[&itself, &other]);
    // Whichever way it comes out, it does.
    let _drawn = is_drawn(&bytes);
}

/// A document whose layers are 4 to 9, called a to f, the last of them for design only, with `config` as its
/// configuration.
fn configured(config: &str) -> Vec<u8> {
    let all = "/OCGs [4 0 R 5 0 R 6 0 R 7 0 R 8 0 R 9 0 R]";
    let mut bodies = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /OCProperties << {all} /D << {config} >> >> >>"),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>".to_owned(),
    ];
    for name in ["a", "b", "c", "d", "e"] {
        bodies.push(format!("<< /Type /OCG /Name ({name}) >>"));
    }
    bodies.push("<< /Type /OCG /Name (f) /Intent /Design >>".to_owned());
    whole(&bodies.into_iter().map(String::into_bytes).collect::<Vec<_>>())
}

/// The list of layers: each by its depth and name, and whether it shows, and `!` if it is locked.
fn listed(doc: &Document<'_>, switched: &Switched) -> Vec<String> {
    let layers = layers(doc, switched);
    let line = layers.iter().map(|l| {
        let state = match l.layer {
            None => ":",
            Some(layer) if layer.shown && layer.locked => "+!",
            Some(layer) if layer.shown => "+",
            Some(layer) if layer.locked => "-!",
            Some(_) => "-",
        };
        format!("{}{}{state}", l.depth, l.name)
    });
    line.collect()
}

#[test]
fn layers_are_listed_in_the_documents_order_under_its_headings() {
    let none = Switched::default();
    for (config, list) in [
        // Without an order, all of them as they come; the one for design only is none to see to.
        ("/OFF [5 0 R] /Locked [5 0 R 6 0 R]", "0a+ 0b-! 0c+! 0d+ 0e+"),
        ("/Order []", "0a+ 0b+ 0c+ 0d+ 0e+"),
        // One that is not in the order is not shown to the reader.
        ("/Order [6 0 R 4 0 R 9 0 R 99 0 R 3]", "0c+ 0a+"),
        // What lies under a layer, under words, and under both.
        ("/Order [4 0 R [5 0 R [6 0 R]] 7 0 R]", "0a+ 1b+ 2c+ 0d+"),
        ("/Order [[(On  the\n wall) 4 0 R 5 0 R] 6 0 R]", "0On the wall: 1a+ 1b+ 0c+"),
        ("/Order [4 0 R [(Under) 5 0 R [6 0 R]]]", "0a+ 0Under: 1b+ 2c+"),
        ("/Order [[4 0 R] [5 0 R]] /BaseState /OFF /ON [5 0 R]", "0a- 1b+"),
    ] {
        let bytes = configured(config);
        let doc = Document::open(&bytes, Limits::default()).unwrap();
        assert_eq!(listed(&doc, &none).join(" "), list, "{config}");
    }
    let bytes = page("", "", &[]);
    let doc = Document::open(&bytes, Limits::default()).unwrap();
    assert_eq!(listed(&doc, &none), ["0on+", "0off-"]);
}

#[test]
fn an_order_that_goes_round_in_circles_ends() {
    // 3 is the page; 10 a list of itself many times over.
    let bytes = configured("/Order 10 0 R");
    let bytes = String::from_utf8(bytes).unwrap();
    let (objects, _) = bytes.split_once("xref\n").unwrap();
    // The cross-reference table no longer tells the truth: the document is repaired.
    let round = format!("10 0 obj\n[{} 4 0 R]\nendobj\n", "10 0 R ".repeat(40));
    let bytes = format!("{objects}{round}").into_bytes();
    let doc = Document::open(&bytes, Limits::default()).unwrap();
    assert!(layers(&doc, &Switched::default()).len() <= 1 << 12);
}

#[test]
fn a_layer_is_switched_unless_it_is_locked_and_one_of_a_set_hides_the_others() {
    let bytes = configured("/OFF [5 0 R] /Locked [6 0 R] /RBGroups [[4 0 R 5 0 R] [5 0 R 7 0 R]]");
    let doc = Document::open(&bytes, Limits::default()).unwrap();
    let mut switched = Switched::default();
    let mut switch = |line: usize, shown: bool| {
        let layer = layers(&doc, &switched)[line].layer.unwrap();
        switched.switch(&doc, layer, shown);
        listed(&doc, &switched).join(" ")
    };
    assert_eq!(switch(2, false), "0a+ 0b- 0c+! 0d+ 0e+", "locked");
    assert_eq!(switch(1, true), "0a- 0b+ 0c+! 0d- 0e+", "in two sets");
    assert_eq!(switch(0, true), "0a+ 0b- 0c+! 0d- 0e+");
    assert_eq!(switch(0, false), "0a- 0b- 0c+! 0d- 0e+", "none of a set need show");
    assert_eq!(switch(4, false), "0a- 0b- 0c+! 0d- 0e-");
}

#[test]
fn what_is_switched_is_drawn_read_and_a_link_or_not() {
    let content = "/OC /B BDC 0 0 100 100 re f BT /F 10 Tf 10 50 Td (off) Tj ET EMC BT /F 10 Tf 10 20 Td /OC /A BDC (on) Tj EMC ET";
    let annots = "<< /Subtype /Link /Rect [0 0 100 100] /OC 6 0 R /Dest [0 /Fit] >>";
    let bytes = page(content, annots, &[]);
    let doc = Document::open(&bytes, Limits::default()).unwrap();
    let pages = doc.pages().unwrap();
    let page = pages.first().unwrap();
    let seen = |switched: &Switched| {
        let drawn = render_switched(&doc, page, &Options::default(), switched).unwrap();
        let text = page_text_switched(&doc, page, switched);
        let link = Links::switched(&doc, page, switched).at(50.0, 50.0);
        let drawn = drawn.pixmap.pixel(90, 10).unwrap().0 != [255; 3];
        (drawn, text.text(0..text.len()), link.is_some())
    };
    let mut switched = Switched::default();
    assert_eq!(seen(&switched), (false, "on".to_owned(), false));
    let all = layers(&doc, &switched);
    switched.switch(&doc, all[1].layer.unwrap(), true);
    switched.switch(&doc, all[0].layer.unwrap(), false);
    assert_eq!(seen(&switched), (true, "off".to_owned(), true));
}

#[test]
fn a_switch_wins_over_what_a_layer_says_of_itself() {
    let own = "<< /Type /OCG /Name (own) /Usage << /View << /ViewState /OFF >> >> >>";
    let bytes = page("/OC /C BDC 0 0 100 100 re f EMC", "", &[own]);
    let bytes = String::from_utf8(bytes).unwrap().replace("[5 0 R 6 0 R]", "[7 0 R 6 0 R]");
    let doc = Document::open(bytes.as_bytes(), Limits::default()).unwrap();
    let mut switched = Switched::default();
    let own = layers(&doc, &switched)[0].layer.unwrap();
    assert!(!own.shown);
    switched.switch(&doc, own, true);
    assert!(layers(&doc, &switched)[0].layer.unwrap().shown);
}
