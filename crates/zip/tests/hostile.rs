//! Files made to cost much: what they cost is charged before it is done, and bounded.

#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "tests: a failure is a panic, and the numbers are the tests' own"
)]

mod common;

use common::{File, end, end64, file, parts, stored, zip};
use mainsheet_zip::{Archive, Error, MAX_ENTRIES, Meter, Rules};

/// As many entries as may be, their names as alike as they can be.
fn many(count: usize) -> Vec<u8> {
    let files: Vec<File> =
        (0..1000).map(|i| stored(&format!("{}{i:06}", "n".repeat(40)), b"")).collect();
    let (block, listed, _) = parts(&files);
    let (each, entry) = (block.len() / 1000, listed.len() / 1000);
    let (mut out, mut directory) = (vec![], vec![]);
    for i in 0..count {
        let (at, digits) = ((out.len() as u32).to_le_bytes(), format!("{i:06}"));
        out.extend(&block[..each]);
        let end_of_name = out.len();
        out[end_of_name - 6..].copy_from_slice(digits.as_bytes());
        let mut one = listed[..entry].to_vec();
        one[42..46].copy_from_slice(&at);
        one[entry - 6..].copy_from_slice(digits.as_bytes());
        directory.extend(one);
    }
    let start = out.len() as u64;
    out.extend(directory);
    let long = end64(count as u64, start, out.len() as u64);
    out.extend([long, end(u16::MAX, u32::MAX, u32::MAX)].concat());
    out
}

#[test]
fn the_most_entries_open_for_what_they_are_charged() {
    let data = many(MAX_ENTRIES);
    let mut meter = Meter::new(u64::MAX);
    let archive = Archive::open(&data, Rules::Opc, &mut meter).unwrap();
    assert_eq!(archive.entries().len(), MAX_ENTRIES);
    assert!(archive.find(format!("{}262143", "N".repeat(40)).as_bytes()).is_some());
    // In proportion to the file, 40 MB of it.
    assert!(meter.used() < 20 * data.len() as u64, "{} of {}", meter.used(), data.len());
    // One fewer than there are: the directory is read no further than it says.
    assert_eq!(
        Archive::open(&many(MAX_ENTRIES + 1), Rules::Opc, &mut Meter::new(u64::MAX)).unwrap_err(),
        Error::Limit("the number of entries")
    );
}

#[test]
fn a_directory_that_claims_much_takes_no_memory() {
    // It says it has a quarter of a million entries, and has one.
    let (entries, directory, _) = parts(&[file("a", b"x")]);
    let start = entries.len() as u64;
    let long = end64(MAX_ENTRIES as u64, start, start + directory.len() as u64);
    let data = [entries, directory, long, end(u16::MAX, u32::MAX, u32::MAX)].concat();
    let error = Archive::open(&data, Rules::Opc, &mut Meter::new(u64::MAX)).unwrap_err();
    assert_eq!(error, Error::Refused("the directory holds fewer entries than it says"));
}

#[test]
fn a_bomb_is_held_to_what_it_says() {
    // 10 MB of zeros in 10 KB; it says it is smaller.
    let zeros = vec![0u8; 10_000_000];
    let bomb = file("a", &zeros);
    let small = File { size: 1000, ..bomb.clone() };
    for (f, wanted) in
        [(small, Error::Damaged("its packed data")), (bomb, Error::Limit("the size of an entry"))]
    {
        let data = zip(&[f]);
        let archive = Archive::open(&data, Rules::Opc, &mut Meter::new(u64::MAX)).unwrap();
        let mut meter = Meter::new(u64::MAX);
        assert_eq!(Archive::read(&archive.entries()[0], 1 << 20, &mut meter), Err(wanted));
        assert!(meter.used() < 1_000_000, "{}", meter.used());
    }
}

#[test]
fn blocks_with_nothing_in_them_are_charged() {
    // Stored blocks without a byte, a million of them: 5 bytes each, and nothing comes of them.
    let mut packed = [0u8, 0, 0, 0xFF, 0xFF].repeat(1_000_000);
    packed.extend([1, 0, 0, 0xFF, 0xFF]);
    let data = zip(&[File { packed, ..file("a", b"") }]);
    let archive = Archive::open(&data, Rules::Opc, &mut Meter::new(u64::MAX)).unwrap();
    let mut meter = Meter::new(u64::MAX);
    assert_eq!(Archive::read(&archive.entries()[0], 0, &mut meter), Ok(vec![]));
    assert!(meter.used() > 16_000_000, "{}", meter.used());
    let allowed = 1_000_000;
    let mut meter = Meter::new(allowed);
    assert_eq!(Archive::read(&archive.entries()[0], 0, &mut meter), Err(Error::WorkLimit));
    assert_eq!(meter.used(), allowed);
}

#[test]
fn names_and_extra_fields_are_charged() {
    let cost = |files: &[File]| {
        let data = zip(files);
        let mut meter = Meter::new(u64::MAX);
        Archive::open(&data, Rules::Opc, &mut meter).unwrap();
        meter.used()
    };
    let named = |letters: usize| {
        (0..64).map(|i| stored(&format!("{}{i:02}", "n".repeat(letters)), b"")).collect::<Vec<_>>()
    };
    // A thousand letters more for each of 64: read in two places, and compared as often as 64 has binary digits.
    let more = cost(&named(1000)) - cost(&named(0));
    assert!(more > 64 * 1000 * 8, "{more}");
    // A field of 60,000 zeros, which are looked at.
    let mut padded = stored("a", b"");
    let plain = cost(&[padded.clone()]);
    padded.extra[0] = [&[0x20, 0xA2, 0x60, 0xEA, 0x28, 0xA0, 0, 0][..], &vec![0; 59_996]].concat();
    assert!(cost(&[padded]) - plain >= 60_000);
}
