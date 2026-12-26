//! The content-stream tokenizer: operands, operators, inline images, damage, and its meter.

use mainsheet_pdf_syntax::{Content, ContentMeter, Error, Limits, Name, Object, Operation};
use proptest::prelude::*;

fn ops(data: &[u8]) -> Vec<Result<Operation<'_>, Error>> {
    // The meter is leaked so the operations can borrow the input for the test's whole length.
    let meter: &'static ContentMeter = Box::leak(Box::new(ContentMeter::new(1 << 24)));
    Content::new(data, Limits::default(), meter).collect()
}

fn ok(data: &[u8]) -> Vec<Operation<'_>> {
    ops(data).into_iter().map(Result::unwrap).collect()
}

fn name(n: &str) -> Object {
    Object::Name(Name(n.as_bytes().to_vec()))
}

#[test]
fn operands_come_with_their_operator() {
    let got = ok(b"1 0 0 RG /Name (str) <414243> [1 /x] << /K true >> null false Tj\nq");
    assert_eq!(got.len(), 3);
    assert_eq!(got[0].operator, b"RG");
    assert_eq!(got[0].operands, vec![Object::Int(1), Object::Int(0), Object::Int(0)]);
    assert_eq!(got[1].operator, b"Tj");
    assert_eq!(got[1].operands.len(), 7);
    assert_eq!(got[1].operands[0], name("Name"));
    assert_eq!(got[1].operands[2], Object::String(b"ABC".to_vec()));
    assert_eq!(got[1].operands[3], Object::Array(vec![Object::Int(1), name("x")]));
    assert_eq!(got[1].operands[5], Object::Null);
    assert_eq!(got[2].operator, b"q");
    assert_eq!(got[2].operands, Vec::<Object>::new());
}

/// A point or a sign alone stands where a number should: zero, so the operands after it keep
/// their places.
#[test]
fn a_number_without_digits_is_zero() {
    let got = ok(b". .59 - + -. rg");
    let zero = Object::Real(0.0);
    assert_eq!(
        got[0].operands,
        vec![zero.clone(), Object::Real(0.59), zero.clone(), zero.clone(), zero]
    );
}

#[test]
fn reals_and_signs_are_numbers() {
    let got = ok(b"-1.5 +2 .5 4. cm");
    assert_eq!(
        got[0].operands,
        vec![Object::Real(-1.5), Object::Int(2), Object::Real(0.5), Object::Real(4.0)]
    );
}

#[test]
fn stray_closers_are_skipped() {
    let got = ok(b"] >> 1 w");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].operands, vec![Object::Int(1)]);
}

#[test]
fn a_flood_of_operands_keeps_the_last_sixty_four() {
    let mut data: Vec<u8> = (0..1000).flat_map(|i| format!("{i} ").into_bytes()).collect();
    data.extend_from_slice(b"op");
    let got = ok(&data);
    assert_eq!(got[0].operands.len(), 64);
    assert_eq!(got[0].operands[63], Object::Int(999));
    assert_eq!(got[0].operands[0], Object::Int(936));
}

#[test]
fn an_inline_image_carries_its_dictionary_and_data() {
    let got = ok(b"q BI /W 2 /H 1 /CS /G ID \x00EI\xffEIx EI Q");
    assert_eq!(got.len(), 3);
    assert_eq!(got[1].operator, b"BI");
    let Object::Dict(d) = &got[1].operands[0] else { panic!() };
    assert_eq!(d.int(b"W"), Some(2));
    assert_eq!(d.name(b"CS"), Some(&b"G"[..]));
    assert_eq!(got[1].inline_data, Some(&b"\x00EI\xffEIx"[..]));
    assert_eq!(got[2].operator, b"Q");
}

#[test]
fn a_declared_inline_length_is_used_when_it_fits() {
    // The data holds " EI " itself; /L says where it really ends.
    let got = ok(b"BI /W 6 /H 1 /L 6 ID a EI b EI Q");
    assert_eq!(got[0].inline_data, Some(&b"a EI b"[..]));
    assert_eq!(got[1].operator, b"Q");
    // A wrong /L falls back to the search.
    let got = ok(b"BI /W 6 /H 1 /L 99 ID abc EI Q");
    assert_eq!(got[0].inline_data, Some(&b"abc"[..]));
}

#[test]
fn an_unfiltered_inline_image_is_as_long_as_its_samples() {
    // Nine by two samples of a bit each: two bytes a row. No white space before EI, and one that stands
    // alone among the samples.
    for dict in ["/W 9 /H 2 /IM true", "/Width 1 /Height 1 /BPC 8 /CS /DeviceCMYK"] {
        let content = format!("BI {dict} ID  EI EI Q");
        let got = ok(content.as_bytes());
        assert_eq!(got[0].inline_data, Some(&b" EI "[..]), "{dict}");
        assert_eq!(got[1].operator, b"Q", "{dict}");
    }
    // Where its colours are named elsewhere, or a filter packs it, the white space tells.
    for dict in ["/W 1 /H 1 /BPC 8 /CS /Own", "/W 1 /H 1 /IM true /F /Fl"] {
        let content = format!("BI {dict} ID abEI EI Q");
        let got = ok(content.as_bytes());
        assert_eq!(got[0].inline_data, Some(&b"abEI"[..]), "{dict}");
    }
}

#[test]
fn an_inline_images_data_begins_after_the_end_of_a_line() {
    for (between, want) in
        [(" ", "ab"), ("\n", "ab"), ("\r\n", "ab"), ("\r", "ab"), ("\n\n", "\nab")]
    {
        let content = format!("BI /W 9 /H 1 /BPC 8 /CS /G /F /DCT ID{between}ab EI Q");
        let got = ok(content.as_bytes());
        assert_eq!(got[0].inline_data, Some(want.as_bytes()), "{between:?}");
    }
}

#[test]
fn an_inline_image_without_its_end_runs_to_the_end() {
    let got = ok(b"BI /W 1 ID abc");
    assert_eq!(got[0].inline_data, Some(&b"abc"[..]));
    // Without ID the stream ends inside the dictionary: an error, then nothing.
    let got = ops(b"BI /W 1 /H 1");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0], Err(Error::UnexpectedEnd));
}

#[test]
fn an_unterminated_string_ends_the_stream_after_an_error() {
    let got = ops(b"1 w (never closed 2 w");
    assert_eq!(got.len(), 2);
    assert!(got[0].is_ok());
    assert_eq!(got[1], Err(Error::UnexpectedEnd));
}

#[test]
fn the_meter_stops_a_stream() {
    let data = b"0 0 m ".repeat(1000);
    let meter = ContentMeter::new(100);
    let got: Vec<_> = Content::new(&data, Limits::default(), &meter).collect();
    assert!(got.len() < 1000);
    assert_eq!(got.last(), Some(&Err(Error::TooLarge)));
    assert_eq!(meter.remaining(), 0);
}

#[test]
fn the_position_follows_the_lexer() {
    let meter = ContentMeter::new(1 << 20);
    let mut content = Content::new(b"1 w 2 w", Limits::default(), &meter);
    assert!(content.next().is_some());
    assert_eq!(content.position(), 3);
    assert!(content.next().is_some());
    assert_eq!(content.position(), 7);
    assert!(content.next().is_none());
}

proptest! {
    #[test]
    fn any_bytes_end_without_panicking(data in proptest::collection::vec(any::<u8>(), 0..512)) {
        let meter = ContentMeter::new(1 << 16);
        let count = Content::new(&data, Limits::default(), &meter).take(10_000).count();
        prop_assert!(count < 10_000);
    }
}
