//! The helper's request handling, without the lockdown: what it answers for each request, and
//! what it writes into the framebuffer.

use mainsheet_ipc::{
    FEATURES, Failure, LayerState, Piece, Place, Refusal, Reply, Request, Spot, Unit, feature_names,
};
use mainsheet_pdf_interp::{Feature, Features};
use mainsheet_pdf_render::{feature_bits, looks_like_pdf, open};

/// A one-page PDF: `content` on a page with `boxes` (e.g. `/MediaBox [0 0 100 50]`).
fn pdf(boxes: &str, content: &str) -> Vec<u8> {
    let bodies = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!("<< /Type /Page /Parent 2 0 R {boxes} /Contents 4 0 R >>"),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in bodies.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

#[test]
fn what_is_not_a_pdf_is_refused() {
    assert_eq!(open(b"GIF89a....", b"").err(), Some(Refusal::NotThisFormat));
    assert_eq!(open(b"%PDF-1.7 and nothing else", b"").err(), Some(Refusal::Unreadable));
    let mut late = vec![b' '; 1019];
    late.extend_from_slice(b"%PDF-");
    assert!(looks_like_pdf(&late), "%PDF- ending at byte 1024 is within the first KiB");
    late.insert(0, b' ');
    assert!(!looks_like_pdf(&late));
}

#[test]
fn geometry_is_the_page_as_shown_in_thousandths_of_a_point() {
    let bytes = pdf("/MediaBox [0 0 100.5 50] /Rotate 90", "");
    let session = open(&bytes, b"").unwrap();
    assert_eq!(
        session.opened(),
        Reply::Opened { pages: 1, repaired: false, encrypted: false, grows: false, letters: false }
    );
    assert_eq!(
        session.handle(Request::Geometry { page: 0 }, &mut []),
        Some(Reply::Geometry { page: 0, width_milli: 50_000, height_milli: 100_500 })
    );
    assert_eq!(
        session.handle(Request::Geometry { page: 1 }, &mut []),
        Some(Reply::Failed { id: 1, why: Failure::NoSuchPage })
    );
}

#[test]
fn a_render_writes_bgrx_rows_of_the_viewport() {
    // A red square over the page's lower left 10 × 10 points; the page is 20 × 20.
    let bytes = pdf("/MediaBox [0 0 20 20]", "1 0 0 rg 0 0 10 10 re f");
    let session = open(&bytes, b"").unwrap();
    let mut fb = vec![0xAAu8; 20 * 20 * 4];
    let reply = session.handle(
        Request::Render { id: 7, page: 0, dpi_milli: 72_000, x: 0, y: 10, width: 20, height: 10 },
        &mut fb,
    );
    assert!(
        matches!(reply, Some(Reply::Rendered { id: 7, width: 20, height: 10, features: 0, work }) if work > 0),
        "{reply:?}"
    );
    let px = |x: usize, y: usize| &fb[(y * 20 + x) * 4..][..4];
    assert_eq!(px(5, 5), [0, 0, 255, 0], "red, as BGRX");
    assert_eq!(px(15, 5), [255, 255, 255, 0], "white");
    assert_eq!(px(0, 10), [0xAA; 4], "past the viewport's rows: untouched");
}

#[test]
fn bad_requests_fail_without_rendering() {
    let bytes = pdf("/MediaBox [0 0 20 20]", "0 0 20 20 re f");
    let session = open(&bytes, b"").unwrap();
    let mut fb = vec![0u8; 100 * 4];
    let render = |dpi_milli, width, height, page| Request::Render {
        id: 1,
        page,
        dpi_milli,
        x: 0,
        y: 0,
        width,
        height,
    };
    let fail = |why| Some(Reply::Failed { id: 1, why });
    assert_eq!(session.handle(render(0, 10, 10, 0), &mut fb), fail(Failure::BadRequest));
    assert_eq!(session.handle(render(9_600_001, 10, 10, 0), &mut fb), fail(Failure::BadRequest));
    // 9600 dpi itself is allowed (a 10 × 10 viewport of the page at that resolution).
    assert!(matches!(
        session.handle(render(9_600_000, 10, 10, 0), &mut fb),
        Some(Reply::Rendered { .. })
    ));
    assert_eq!(session.handle(render(72_000, 0, 10, 0), &mut fb), fail(Failure::BadRequest));
    assert_eq!(
        session.handle(render(72_000, 11, 10, 0), &mut fb),
        fail(Failure::TooLarge),
        "past the framebuffer"
    );
    assert_eq!(session.handle(render(72_000, 10, 10, 1), &mut fb), fail(Failure::NoSuchPage));
    assert!(matches!(
        session.handle(render(72_000, 10, 10, 0), &mut fb),
        Some(Reply::Rendered { .. })
    ));
    assert_eq!(session.handle(Request::Quit, &mut fb), None);
}

#[test]
fn every_interpreter_feature_has_a_protocol_bit() {
    let mut all = Features::default();
    for f in Feature::ALL {
        all.add(f);
    }
    let bits = feature_bits(all);
    assert_eq!(usize::try_from(bits.count_ones()).unwrap(), Feature::ALL.len());
    let names: Vec<&str> = feature_names(bits).collect();
    // Those of other formats come behind them.
    assert_eq!(Some(names.as_slice()), FEATURES.get(..names.len()));
}

#[test]
fn links_are_told_by_where_they_are_and_addresses_in_pieces() {
    let long = format!("https://example.org/{}", "x".repeat(50));
    let link = |rect: &str, action: &str| format!("<< /Subtype /Link /Rect [{rect}] {action} >>");
    let annots = [
        link("0 0 10 10", &format!("/A << /S /URI /URI ({long}) >>")),
        link("10 0 20 10", "/Dest [3 0 R /XYZ 0 15 0]"),
        link("20 0 30 10", "/A << /S /Launch /F (x) >>"),
        link("30 0 40 10", &format!("/A << /S /URI /URI (x:{}) >>", "y".repeat(4095))),
    ];
    let bytes = pdf(&format!("/MediaBox [0 0 50 20] /Annots [{}]", annots.concat()), "");
    let session = open(&bytes, b"").unwrap();
    let ask = |request| session.handle(request, &mut []).unwrap();
    let at = |x: u32| ask(Request::LinkAt { page: 0, x_milli: x * 1000, y_milli: 15_500 });
    let len = u32::try_from(long.len()).unwrap();
    assert_eq!(at(5), Reply::ToAddress { page: 0, link: 0, len });
    assert_eq!(at(15), Reply::ToPage { page: 0, link: 1, to: 0, top_milli: 5000 });
    assert_eq!(at(25), Reply::Elsewhere { page: 0, link: 2 });
    assert_eq!(at(35), Reply::Elsewhere { page: 0, link: 3 }, "4097 bytes: too long to tell");
    assert_eq!(at(45), Reply::NoLink { page: 0 });
    let mut told = Vec::new();
    while told.len() < long.len() {
        let from = u32::try_from(told.len()).unwrap();
        let reply = ask(Request::Address { page: 0, link: 0, from });
        let Reply::Text(piece) = reply else { panic!("{reply:?}") };
        told.extend_from_slice(piece.bytes());
    }
    assert_eq!(told, long.as_bytes());
    // Past its end, of a link without one, of a link that is not there; of no page.
    for (link, from) in [(0, len), (1, 0), (9, 0)] {
        let reply = ask(Request::Address { page: 0, link, from });
        assert_eq!(reply, Reply::Failed { id: 0, why: Failure::BadRequest }, "{link} {from}");
    }
    let nowhere = Reply::Failed { id: 7, why: Failure::NoSuchPage };
    assert_eq!(ask(Request::LinkAt { page: 7, x_milli: 0, y_milli: 0 }), nowhere);
    assert_eq!(ask(Request::Address { page: 7, link: 0, from: 0 }), nowhere);
}

#[test]
fn the_outline_is_told_entry_by_entry() {
    let bytes = pdf("/MediaBox [0 0 50 20]", "");
    let session = open(&bytes, b"").unwrap();
    let ask = |request| session.handle(request, &mut []).unwrap();
    assert_eq!(ask(Request::Entry { entry: 0 }), Reply::NoEntry { entry: 0 }, "it has none");
    let session = open(include_bytes!("../../../corpus/fixtures/links.pdf"), b"").unwrap();
    let ask = |request| session.handle(request, &mut []).unwrap();
    let place = Some(Place { page: 1, top_milli: 150_000 });
    let title = "The second page, and a title of more than a piece";
    let len = u32::try_from(title.len()).unwrap();
    assert_eq!(ask(Request::Entry { entry: 1 }), Reply::Entry { entry: 1, depth: 1, len, place });
    let mut told = Vec::new();
    while told.len() < title.len() {
        let from = u32::try_from(told.len()).unwrap();
        let reply = ask(Request::Title { entry: 1, from });
        let Reply::Text(piece) = reply else { panic!("{reply:?}") };
        told.extend_from_slice(piece.bytes());
    }
    assert_eq!(told, title.as_bytes());
    for (entry, from) in [(1, len), (9, 0)] {
        let failed = Reply::Failed { id: entry, why: Failure::BadRequest };
        assert_eq!(ask(Request::Title { entry, from }), failed, "{entry} {from}");
    }
    assert_eq!(ask(Request::Entry { entry: 3 }), Reply::NoEntry { entry: 3 });
}

#[test]
fn text_is_selected_and_found_and_told_in_pieces() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>";
    let page = format!("/MediaBox [0 0 400 200] /Resources << /Font << /F {font} >> >>");
    // Letters 6 points wide, from (10, 100) on; the second line 12 lower.
    let bytes =
        pdf(&page, "BT /F 10 Tf 10 100 Td (Here and there, again) Tj 0 -12 Td (and again.) Tj ET");
    let session = open(&bytes, b"").unwrap();
    let ask = |request| session.handle(request, &mut []).unwrap();
    let spot = |x: u32, y: u32| Spot { x_milli: x * 1000, y_milli: y * 1000 };
    let select = |unit| Request::Select { page: 0, from: spot(42, 98), to: spot(27, 110), unit };
    let part = |boxes, len| Reply::Part { page: 0, boxes, len };
    let told = |len: usize| {
        let mut told = Vec::new();
        while told.len() < len {
            let from = u32::try_from(told.len()).unwrap();
            let reply = ask(Request::Selected { from });
            let Reply::Text(piece) = reply else { panic!("{reply:?}") };
            told.extend_from_slice(piece.bytes());
        }
        String::from_utf8(told).unwrap()
    };
    assert_eq!(ask(select(Unit::Lines)), part(2, 32));
    assert_eq!(told(32), "Here and there, again\nand again.");
    assert_eq!(ask(select(Unit::Words)), part(2, 20));
    assert_eq!(told(20), "and there, again\nand");
    let first = Reply::Box { index: 0, from: spot(40, 92), to: spot(136, 102) };
    assert_eq!(ask(Request::Box { index: 0 }), first);
    let bad = |id| Reply::Failed { id, why: Failure::BadRequest };
    assert_eq!(
        [ask(Request::Box { index: 2 }), ask(Request::Selected { from: 20 })],
        [bad(2), bad(0)]
    );
    // What is to be found comes in pieces, which have no answer, and is forgotten once it was looked for.
    for piece in
        Piece::all(b"AND AGAIN, or here and there, agai", 29).chain(Piece::first(b", AGAIN"))
    {
        assert_eq!(session.handle(Request::Needle(piece), &mut []), None);
    }
    assert_eq!(ask(Request::Find { page: 0 }), Reply::Found { page: 0, count: 0 });
    assert_eq!(session.handle(Request::Needle(Piece::first(b"AGAIN").unwrap()), &mut []), None);
    assert_eq!(ask(Request::Find { page: 0 }), Reply::Found { page: 0, count: 2 });
    assert_eq!(ask(Request::Match { page: 0, index: 1 }), part(1, 5));
    assert_eq!(
        ask(Request::Box { index: 0 }),
        Reply::Box { index: 0, from: spot(34, 104), to: spot(64, 114) }
    );
    assert_eq!(told(5), "again");
    assert_eq!(ask(Request::Match { page: 0, index: 2 }), bad(0));
    assert_eq!(
        ask(Request::Find { page: 0 }),
        Reply::Found { page: 0, count: 0 },
        "nothing is nowhere"
    );
    assert_eq!(ask(Request::Find { page: 7 }), Reply::Failed { id: 7, why: Failure::NoSuchPage });
}

#[test]
fn layers_are_told_line_by_line_and_switched() {
    let session = open(include_bytes!("../../../corpus/fixtures/layers.pdf"), b"").unwrap();
    let ask = |request| session.handle(request, &mut []).unwrap();
    let state = |shown, locked| LayerState::Layer { shown, locked };
    let line = |line, depth, len, state| Reply::Layer { line, depth, len, state };
    let all = |states: [LayerState; 5]| {
        let told: Vec<Reply> = (0..6).map(|line| ask(Request::Layer { line })).collect();
        let [heading, red, blue, notes, frame] = states;
        assert_eq!(
            told,
            [
                line(0, 0, 7, heading),
                line(1, 1, 3, red),
                line(2, 1, 4, blue),
                line(3, 0, 49, notes),
                line(4, 0, 5, frame),
                Reply::NoLayer { line: 5 }
            ]
        );
    };
    let heading = LayerState::Heading;
    let (on, off, fixed) = (state(true, false), state(false, false), state(true, true));
    all([heading, on, off, on, fixed]);
    let mut name = Vec::new();
    while name.len() < 49 {
        let from = u32::try_from(name.len()).unwrap();
        let reply = ask(Request::LayerName { line: 3, from });
        let Reply::Text(piece) = reply else { panic!("{reply:?}") };
        name.extend_from_slice(piece.bytes());
    }
    assert_eq!(name, b"Notes, and a name that takes more than two pieces");
    for (line, from) in [(3, 49), (9, 0)] {
        let failed = Reply::Failed { id: line, why: Failure::BadRequest };
        assert_eq!(ask(Request::LayerName { line, from }), failed);
    }
    let find = || {
        session.handle(Request::Needle(Piece::first(b"note").unwrap()), &mut []);
        ask(Request::Find { page: 0 })
    };
    assert_eq!(find(), Reply::Found { page: 0, count: 1 });
    // The one that is on goes off with it; a heading and one that is locked stay as they are.
    assert_eq!(ask(Request::Switch { line: 2, shown: true }), line(2, 1, 4, on));
    assert_eq!(ask(Request::Switch { line: 3, shown: false }), line(3, 0, 49, off));
    assert_eq!(ask(Request::Switch { line: 0, shown: true }), line(0, 0, 7, heading));
    assert_eq!(ask(Request::Switch { line: 4, shown: false }), line(4, 0, 5, fixed));
    assert_eq!(ask(Request::Switch { line: 9, shown: true }), Reply::NoLayer { line: 9 });
    all([heading, off, on, off, fixed]);
    assert_eq!(find(), Reply::Found { page: 0, count: 0 });
}
