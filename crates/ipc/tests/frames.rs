//! The protocol's frames: every message survives a round trip, and every frame that decodes is
//! the one encoding of what it decodes to, so nothing a helper sends is read two ways.

use mainsheet_ipc::{
    Error, FEATURES, FRAME, Failure, Frame, KNOWN, LETTERS, LOST, LayerState, MAX_ADDRESS,
    MAX_BOXES, MAX_CHAPTER_PAGES, MAX_FOUND, MAX_NAME, MAX_PASSWORD, MAX_SELECTED, MAX_TITLE,
    Piece, Place, Refusal, Reply, Request, Spot, Unit, feature_bit, feature_names,
};
use proptest::prelude::*;

fn longest_address() -> u32 {
    u32::try_from(MAX_ADDRESS).unwrap_or(0)
}

fn number(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(0)
}

fn longest_title() -> u32 {
    number(MAX_TITLE)
}

fn spot() -> impl Strategy<Value = Spot> {
    any::<[u32; 2]>().prop_map(|[x_milli, y_milli]| Spot { x_milli, y_milli })
}

fn unit() -> impl Strategy<Value = Unit> {
    prop_oneof![Just(Unit::Letters), Just(Unit::Words), Just(Unit::Lines)]
}

fn request() -> impl Strategy<Value = Request> {
    prop_oneof![
        Just(Request::Go),
        any::<u32>().prop_map(|page| Request::Geometry { page }),
        any::<[u32; 7]>().prop_map(|[id, page, dpi_milli, x, y, width, height]| Request::Render {
            id,
            page,
            dpi_milli,
            x,
            y,
            width,
            height
        }),
        any::<[u32; 3]>().prop_map(|[page, x_milli, y_milli]| Request::LinkAt {
            page,
            x_milli,
            y_milli
        }),
        any::<[u32; 3]>().prop_map(|[page, link, from]| Request::Address { page, link, from }),
        any::<u32>().prop_map(|entry| Request::Entry { entry }),
        any::<u32>().prop_map(|line| Request::Layer { line }),
        any::<[u32; 2]>().prop_map(|[line, from]| Request::LayerName { line, from }),
        any::<(u32, bool)>().prop_map(|(line, shown)| Request::Switch { line, shown }),
        (any::<u32>(), spot(), spot(), unit()).prop_map(|(page, from, to, unit)| Request::Select {
            page,
            from,
            to,
            unit
        }),
        any::<u32>().prop_map(|page| Request::Find { page }),
        any::<[u32; 2]>().prop_map(|[page, index]| Request::Match { page, index }),
        any::<u32>().prop_map(|index| Request::Box { index }),
        any::<u32>().prop_map(|from| Request::Selected { from }),
        any::<[u32; 2]>().prop_map(|[entry, from]| Request::Title { entry, from }),
        any::<u32>().prop_map(|chapter| Request::Count { chapter }),
        any::<bool>().prop_map(|is_dark| Request::Dark { is_dark }),
        any::<u32>().prop_map(|page| Request::PlaceOf { page }),
        any::<[u32; 2]>().prop_map(|[chapter, at]| Request::PageWith { chapter, at }),
        (0..number(LETTERS.len())).prop_map(|step| Request::Letters { step }),
        (any::<u32>(), 1..=KNOWN, any::<[Option<u16>; KNOWN]>()).prop_map(|(first, told, said)| {
            let pages = |at: usize| match said.get(at) {
                _ if at >= told => 0,
                Some(Some(pages)) => u32::from(*pages) % MAX_CHAPTER_PAGES + 1,
                Some(None) | None => LOST,
            };
            Request::Known { first, pages: std::array::from_fn(pages) }
        }),
        Just(Request::Quit),
    ]
}

fn reply() -> impl Strategy<Value = Reply> {
    let failure = prop_oneof![
        Just(Failure::NoSuchPage),
        Just(Failure::TooLarge),
        Just(Failure::OutOfMemory),
        Just(Failure::BadRequest),
        Just(Failure::Unreadable),
    ];
    let refusal = prop_oneof![
        Just(Refusal::Ambiguous),
        Just(Refusal::Book),
        Just(Refusal::NotThisFormat),
        Just(Refusal::Unreadable),
        Just(Refusal::NoPages),
        Just(Refusal::Locked),
        Just(Refusal::UnknownEncryption),
    ];
    prop_oneof![
        any::<u32>().prop_map(|fds| Reply::Ready { fds }),
        (any::<u32>(), any::<[bool; 4]>()).prop_map(
            |(pages, [repaired, encrypted, grows, letters])| Reply::Opened {
                pages,
                repaired,
                encrypted,
                grows,
                letters
            }
        ),
        any::<[u32; 2]>().prop_map(|[chapter, at]| Reply::PlaceIs { chapter, at }),
        any::<u32>().prop_map(|page| Reply::PageIs { page }),
        (any::<u32>(), 1..=MAX_CHAPTER_PAGES, any::<bool>())
            .prop_map(|(chapter, pages, is_last)| Reply::Counted { chapter, pages, is_last }),
        refusal.prop_map(Reply::Refused),
        any::<[u32; 3]>().prop_map(|[page, width_milli, height_milli]| Reply::Geometry {
            page,
            width_milli,
            height_milli
        }),
        (any::<[u32; 3]>(), 0u32..(1 << FEATURES.len()), any::<u64>()).prop_map(
            |([id, width, height], features, work)| Reply::Rendered {
                id,
                width,
                height,
                features,
                work
            }
        ),
        (any::<u32>(), failure).prop_map(|(id, why)| Reply::Failed { id, why }),
        any::<u32>().prop_map(|page| Reply::NoLink { page }),
        any::<[u32; 4]>().prop_map(|[page, link, to, top_milli]| Reply::ToPage {
            page,
            link,
            to,
            top_milli
        }),
        (any::<[u32; 2]>(), 1..=longest_address())
            .prop_map(|([page, link], len)| Reply::ToAddress { page, link, len }),
        any::<[u32; 2]>().prop_map(|[page, link]| Reply::Elsewhere { page, link }),
        (any::<[u32; 2]>(), 0..=longest_title(), any::<Option<[u32; 2]>>()).prop_map(
            |([entry, depth], len, place)| Reply::Entry {
                entry,
                depth,
                len,
                place: place.map(|[page, top_milli]| Place { page, top_milli })
            }
        ),
        any::<u32>().prop_map(|entry| Reply::NoEntry { entry }),
        any::<u32>().prop_map(|line| Reply::NoLayer { line }),
        (any::<[u32; 2]>(), 0..=number(MAX_NAME), any::<Option<(bool, bool)>>()).prop_map(
            |([line, depth], len, layer)| Reply::Layer {
                line,
                depth,
                len,
                state: layer.map_or(LayerState::Heading, |(shown, locked)| LayerState::Layer {
                    shown,
                    locked
                })
            }
        ),
        (any::<u32>(), 0..=number(MAX_BOXES), 0..=number(MAX_SELECTED))
            .prop_map(|(page, boxes, len)| Reply::Part { page, boxes, len }),
        (any::<u32>(), 0..=number(MAX_FOUND))
            .prop_map(|(page, count)| Reply::Found { page, count }),
        (any::<u32>(), spot(), spot()).prop_map(|(index, a, b)| {
            let from =
                Spot { x_milli: a.x_milli.min(b.x_milli), y_milli: a.y_milli.min(b.y_milli) };
            let to = Spot { x_milli: a.x_milli.max(b.x_milli), y_milli: a.y_milli.max(b.y_milli) };
            Reply::Box { index, from, to }
        }),
        proptest::collection::vec(any::<u8>(), 1..60)
            .prop_filter_map("empty", |text| Piece::first(&text).map(Reply::Text)),
    ]
}

/// A frame of random bytes, biased towards ones with a known kind and zero spare bytes, which
/// are the interesting ones.
fn frame() -> impl Strategy<Value = Frame> {
    (any::<[u8; FRAME]>(), 0u8..8, any::<bool>()).prop_map(|(mut f, kind, tidy)| {
        if tidy {
            f[0] = kind;
            f[1..4].fill(0);
            for byte in f[8..].iter_mut().filter(|b| **b > 3) {
                *byte = 0;
            }
        }
        f
    })
}

proptest! {
    #[test]
    fn requests_round_trip(r in request()) {
        prop_assert_eq!(Request::decode(&r.encode()), Ok(r));
    }

    #[test]
    fn replies_round_trip(r in reply()) {
        prop_assert_eq!(Reply::decode(&r.encode()), Ok(r));
    }

    #[test]
    fn a_frame_that_decodes_is_the_one_encoding_of_its_message(f in frame()) {
        if let Ok(r) = Request::decode(&f) {
            prop_assert_eq!(r.encode(), f);
        }
        if let Ok(r) = Reply::decode(&f) {
            prop_assert_eq!(r.encode(), f);
        }
    }
}

#[test]
fn spare_bytes_unknown_kinds_and_bad_fields_are_refused() {
    let mut f = Reply::Ready { fds: 7 }.encode();
    f[2] = 1;
    assert_eq!(Reply::decode(&f), Err(Error::SpareNotZero));
    let mut f = Reply::Ready { fds: 7 }.encode();
    f[31] = 1;
    assert_eq!(Reply::decode(&f), Err(Error::SpareNotZero));
    assert_eq!(Reply::decode(&[0; FRAME]), Err(Error::UnknownKind(0)));
    assert_eq!(Request::decode(&[9; FRAME]), Err(Error::SpareNotZero));
    let mut f = Reply::Failed { id: 1, why: Failure::TooLarge }.encode();
    f[8] = 99;
    assert_eq!(Reply::decode(&f), Err(Error::BadField));
    let mut f = Reply::Refused(Refusal::NoPages).encode();
    f[4] = 0;
    assert_eq!(Reply::decode(&f), Err(Error::BadField));
    let mut f =
        Reply::Opened { pages: 1, repaired: false, encrypted: false, grows: false, letters: false }
            .encode();
    f[8] = 16;
    assert_eq!(Reply::decode(&f), Err(Error::BadField));
    let mut f = Reply::Rendered { id: 0, width: 1, height: 1, features: 0, work: 0 }.encode();
    f[18] = 0x80; // bit 23 of the features: no such feature
    assert_eq!(Reply::decode(&f), Err(Error::BadField));
}

#[test]
fn the_layout_is_as_documented() {
    let f =
        Request::Render { id: 1, page: 2, dpi_milli: 3, x: 4, y: 5, width: 6, height: 0x0708_090a }
            .encode();
    assert_eq!(&f[..8], &[3, 0, 0, 0, 1, 0, 0, 0]);
    assert_eq!(&f[28..], &[0x0a, 0x09, 0x08, 0x07]);
    let f =
        Reply::Rendered { id: 0, width: 0, height: 0, features: 0, work: 0x0102_0304_0506_0708 }
            .encode();
    assert_eq!(&f[20..28], &[8, 7, 6, 5, 4, 3, 2, 1]);
}

#[test]
fn features_have_one_bit_each() {
    assert_eq!(feature_bit("text"), Some(1));
    assert_eq!(feature_bit("exhausted"), Some(1 << 6));
    assert_eq!(feature_bit("sound"), None);
    let names: Vec<&str> = feature_names(0b101 | (1 << 30)).collect();
    assert_eq!(names, ["text", "inline-image"]);
}

#[test]
fn the_fuzz_seeds_decode_as_the_fuzz_target_expects() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/ipc");
    let mut frames = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        #[expect(clippy::disallowed_methods, reason = "a test reads its committed seeds")]
        let data = std::fs::read(entry.unwrap().path()).unwrap();
        for f in data.as_chunks::<FRAME>().0 {
            let f: Frame = *f;
            let decoded =
                Reply::decode(&f).map(|r| r.encode()).or(Request::decode(&f).map(|r| r.encode()));
            assert_eq!(decoded, Ok(f));
            frames += 1;
        }
    }
    assert!(frames >= 9, "only {frames} frames in {}", dir.display());
}

#[test]
fn errors_say_what_was_wrong() {
    assert_eq!(Error::UnknownKind(9).to_string(), "unknown frame kind 9");
    assert_eq!(Error::SpareNotZero.to_string(), "a spare byte of the frame is not zero");
    assert_eq!(Error::BadField.to_string(), "a field of the frame is out of range");
}

#[test]
fn a_password_goes_in_pieces_and_comes_out_whole() {
    let password: Vec<u8> = (1..=200).collect();
    for length in [0, 1, 23, 24, 25, 48, 127, 128, 129, 200] {
        let password = &password[..length];
        let heard: Vec<u8> = Piece::all(password, MAX_PASSWORD)
            .map(|piece| Request::Password(piece).encode())
            .flat_map(|frame| match Request::decode(&frame) {
                Ok(Request::Password(piece)) => piece.bytes().to_vec(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(heard, password[..length.min(MAX_PASSWORD)], "{length} bytes");
    }
    // Nothing of it in what a fault would print.
    let piece = Piece::all(b"secret", MAX_PASSWORD).next().map(Request::Password);
    assert_eq!(format!("{piece:?}"), "Some(Password(Piece(6 bytes)))");
}

#[test]
fn a_piece_says_how_long_it_is_and_no_more() {
    let good = Piece::all(b"abc", MAX_PASSWORD)
        .next()
        .map_or([0; FRAME], |p| Request::Password(p).encode());
    assert!(Request::decode(&good).is_ok());
    let changed = |at: usize, to: u8| {
        let mut frame = good;
        frame[at] = to;
        Request::decode(&frame)
    };
    assert_eq!(changed(4, 0), Err(Error::BadField), "an empty piece");
    assert_eq!(changed(4, 25), Err(Error::BadField), "longer than a frame holds");
    assert_eq!(changed(5, 1), Err(Error::BadField), "257 bytes and more");
    assert_eq!(changed(4, 2), Err(Error::SpareNotZero), "a byte past its end");
    assert_eq!(changed(31, 1), Err(Error::SpareNotZero));
}

#[test]
fn an_address_has_a_length_within_reason() {
    for (len, good) in
        [(0, false), (1, true), (longest_address(), true), (longest_address() + 1, false)]
    {
        let f = Reply::ToAddress { page: 1, link: 2, len }.encode();
        let want = if good {
            Ok(Reply::ToAddress { page: 1, link: 2, len })
        } else {
            Err(Error::BadField)
        };
        assert_eq!(Reply::decode(&f), want, "{len}");
    }
    assert_eq!(Piece::first(b""), None);
}

#[test]
fn an_entry_has_a_title_within_reason_and_one_way_to_lead_nowhere() {
    let entry = |len| Reply::Entry { entry: 1, depth: 2, len, place: None };
    assert_eq!(Reply::decode(&entry(longest_title()).encode()), Ok(entry(longest_title())));
    assert_eq!(Reply::decode(&entry(longest_title() + 1).encode()), Err(Error::BadField));
    // The words after the header: the fourth says whether there is a place, the next two which.
    for word in [4, 5, 6] {
        let mut f = entry(3).encode();
        if let Some(byte) = f.get_mut(4 * word) {
            *byte = 2;
        }
        assert_eq!(Reply::decode(&f), Err(Error::BadField), "word {word}");
    }
}

#[test]
fn a_part_a_count_and_a_box_are_within_reason() {
    let part = |boxes, len| Reply::Part { page: 1, boxes, len };
    let refused = |reply: Reply| {
        assert_eq!(Reply::decode(&reply.encode()), Err(Error::BadField), "{reply:?}");
    };
    refused(part(number(MAX_BOXES) + 1, 0));
    refused(part(0, number(MAX_SELECTED) + 1));
    refused(Reply::Found { page: 1, count: number(MAX_FOUND) + 1 });
    let (near, far) = (Spot { x_milli: 1, y_milli: 1 }, Spot { x_milli: 2, y_milli: 1 });
    refused(Reply::Box { index: 0, from: far, to: near });
    // A unit nobody knows.
    let mut f = Request::Select { page: 1, from: near, to: far, unit: Unit::Lines }.encode();
    if let Some(byte) = f.get_mut(4 * 6) {
        *byte = 4;
    }
    assert_eq!(Request::decode(&f), Err(Error::BadField));
}

#[test]
fn a_layer_is_one_thing_and_its_name_within_reason() {
    let state = LayerState::Layer { shown: true, locked: false };
    let of = |len| Reply::Layer { line: 1, depth: 0, len, state }.encode();
    let longest = number(MAX_NAME);
    assert!(Reply::decode(&of(longest)).is_ok());
    assert_eq!(Reply::decode(&of(longest + 1)), Err(Error::BadField));
    // The fourth word says what it is: shown or locked without being a layer is nothing, nor is a further bit.
    let mut frame = of(1);
    for (code, whole) in [
        (0, true),
        (1, true),
        (2, false),
        (4, false),
        (6, false),
        (7, true),
        (8, false),
        (9, false),
    ] {
        frame[16] = code;
        assert_eq!(Reply::decode(&frame).is_ok(), whole, "{code}");
    }
    let mut switch = Request::Switch { line: 1, shown: true }.encode();
    switch[8] = 2;
    assert_eq!(Request::decode(&switch), Err(Error::BadField));
}

#[test]
fn counted_pages_are_within_reason() {
    let counted = |pages| Reply::Counted { chapter: 1, pages, is_last: false }.encode();
    assert!(Reply::decode(&counted(MAX_CHAPTER_PAGES)).is_ok());
    for pages in [0, MAX_CHAPTER_PAGES + 1] {
        assert_eq!(Reply::decode(&counted(pages)), Err(Error::BadField));
    }
    let known = |pages| Request::decode(&Request::Known { first: 1, pages }.encode());
    assert!(known([1, LOST, MAX_CHAPTER_PAGES, 0, 0, 0]).is_ok());
    // None at all; one behind the last; more than a chapter has.
    for pages in [[0; 6], [1, 0, 1, 0, 0, 0], [MAX_CHAPTER_PAGES + 1, 0, 0, 0, 0, 0]] {
        assert_eq!(known(pages), Err(Error::BadField), "{pages:?}");
    }
}
