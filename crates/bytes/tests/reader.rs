//! Behaviour of the checked reader, including property tests over arbitrary input (TS-16).

use mainsheet_bytes::{Error, Reader, find, rfind};
use proptest::prelude::*;

#[test]
fn reads_in_order_and_reports_the_end() {
    let data = [0x12, 0x34, 0x56, 0x78, 0x9a];
    let mut r = Reader::new(&data);
    assert_eq!(r.u16_be(), Ok(0x1234));
    assert_eq!(r.u16_le(), Ok(0x7856));
    assert_eq!(r.position(), 4);
    assert_eq!(r.u16_be(), Err(Error::UnexpectedEnd { at: 4, wanted: 2 }));
    assert_eq!(r.position(), 4, "a failed read leaves the position alone");
    assert_eq!(r.u8(), Ok(0x9a));
    assert!(r.is_at_end());
    assert_eq!(r.u8(), Err(Error::UnexpectedEnd { at: 5, wanted: 1 }));
}

#[test]
fn u32_both_endians() {
    let data = [1, 2, 3, 4, 1, 2, 3, 4];
    let mut r = Reader::new(&data);
    assert_eq!(r.u32_be(), Ok(0x0102_0304));
    assert_eq!(r.u32_le(), Ok(0x0403_0201));
}

#[test]
fn a_length_from_the_input_is_checked_against_what_remains() {
    // A length field claiming more than is left must fail, not read past the end.
    let data = [0xff, 0xff, 0xff, 0xff, 1, 2, 3];
    let mut r = Reader::new(&data);
    let claimed = usize::try_from(r.u32_be().unwrap()).unwrap();
    assert_eq!(r.take(claimed), Err(Error::UnexpectedEnd { at: 4, wanted: claimed }));
    assert_eq!(r.take(usize::MAX), Err(Error::UnexpectedEnd { at: 4, wanted: usize::MAX }));
    assert_eq!(r.take(3), Ok(&[1, 2, 3][..]));
}

#[test]
fn seek_accepts_the_end_and_refuses_past_it() {
    let data = [0u8; 4];
    let mut r = Reader::new(&data);
    assert_eq!(r.seek(4), Ok(()));
    assert!(r.is_at_end());
    assert_eq!(r.seek(5), Err(Error::OutOfRange { position: 5, len: 4 }));
    assert_eq!(r.position(), 4);
    assert_eq!(r.seek(1), Ok(()));
    assert_eq!(r.remaining(), 3);
}

#[test]
fn sub_readers_start_at_zero_and_stay_inside() {
    let data = [1, 2, 3, 4, 5];
    let mut r = Reader::new(&data);
    r.skip(1).unwrap();
    let mut inner = r.take_reader(2).unwrap();
    assert_eq!(inner.position(), 0);
    assert_eq!(inner.u8(), Ok(2));
    assert_eq!(inner.u8(), Ok(3));
    assert_eq!(inner.u8(), Err(Error::UnexpectedEnd { at: 2, wanted: 1 }));
    assert_eq!(r.u8(), Ok(4));
}

#[test]
fn take_while_stops_at_the_first_refusal_or_the_end() {
    let data = b"  %PDF";
    let mut r = Reader::new(data);
    assert_eq!(r.take_while(|b| b == b' '), b"  ");
    assert_eq!(r.peek(), Some(b'%'));
    assert_eq!(r.take_while(|_| true), b"%PDF");
    assert_eq!(r.take_while(|_| true), b"");
}

#[test]
fn find_and_rfind() {
    let hay = b"xref ... startxref 12 ... startxref 99 %%EOF";
    assert_eq!(find(hay, b"startxref"), Some(9));
    assert_eq!(rfind(hay, b"startxref"), Some(26));
    assert_eq!(find(hay, b"trailer"), None);
    assert_eq!(rfind(hay, b""), None);
    assert_eq!(find(b"ab", b"abc"), None);
}

#[test]
fn errors_say_where() {
    let e = Error::UnexpectedEnd { at: 7, wanted: 2 };
    assert_eq!(e.to_string(), "the input ended at byte 7 with 2 more wanted");
    let e = Error::OutOfRange { position: 9, len: 4 };
    assert_eq!(e.to_string(), "position 9 is past the end of 4 bytes");
}

#[derive(Debug, Clone)]
enum Op {
    U8,
    U16Be,
    U32Le,
    Take(usize),
    Seek(usize),
    TakeWhileNonZero,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        Just(Op::U8),
        Just(Op::U16Be),
        Just(Op::U32Le),
        (0usize..80).prop_map(Op::Take),
        any::<usize>().prop_map(Op::Take),
        (0usize..80).prop_map(Op::Seek),
        Just(Op::TakeWhileNonZero),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Whatever the input and the reads, nothing panics, the position never passes the end, and
    /// a read returns exactly the bytes at the position it started from.
    #[test]
    fn any_sequence_of_reads_stays_in_bounds(
        data in proptest::collection::vec(any::<u8>(), 0..64),
        ops in proptest::collection::vec(op(), 0..32),
    ) {
        let mut r = Reader::new(&data);
        for op in ops {
            let before = r.position();
            match op {
                Op::U8 => {
                    if let Ok(b) = r.u8() { prop_assert_eq!(Some(&b), data.get(before)); }
                }
                Op::U16Be => { let _ignored: Result<u16, Error> = r.u16_be(); }
                Op::U32Le => { let _ignored: Result<u32, Error> = r.u32_le(); }
                Op::Take(n) => {
                    if let Ok(bytes) = r.take(n) {
                        prop_assert_eq!(Some(bytes), data.get(before..before + n));
                    } else {
                        prop_assert_eq!(r.position(), before);
                    }
                }
                Op::Seek(p) => {
                    let ok = r.seek(p).is_ok();
                    prop_assert_eq!(ok, p <= data.len());
                }
                Op::TakeWhileNonZero => { let _ = r.take_while(|b| b != 0); }
            }
            prop_assert!(r.position() <= data.len());
            prop_assert_eq!(r.position() + r.remaining(), data.len());
        }
    }

    /// rfind finds the last occurrence; find the first; both agree with a naive search.
    #[test]
    fn searches_agree_with_a_naive_scan(
        hay in proptest::collection::vec(0u8..3, 0..40),
        needle in proptest::collection::vec(0u8..3, 1..4),
    ) {
        let naive: Vec<usize> = (0..hay.len())
            .filter(|&i| hay.get(i..i + needle.len()) == Some(&needle[..]))
            .collect();
        prop_assert_eq!(find(&hay, &needle), naive.first().copied());
        prop_assert_eq!(rfind(&hay, &needle), naive.last().copied());
    }
}

#[test]
fn data_is_the_whole_input_and_the_end_is_only_at_the_end() {
    let data = [1, 2, 3];
    let mut r = Reader::new(&data);
    assert_eq!(r.data(), &data);
    assert!(!r.is_at_end());
    r.skip(3).unwrap();
    assert!(r.is_at_end());
    assert_eq!(r.data(), &data, "unchanged by reading");
}
