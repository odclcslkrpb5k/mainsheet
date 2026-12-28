//! Every rule of docs/plan-xps.md §5 about zip files: a file that breaks just that one, and its words.

#![expect(
    clippy::unwrap_used,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "tests: a failure is a panic, and the numbers are the tests' own"
)]

mod common;

use common::{File, crc32, end, end64, file, parts, stored, zip};
use mainsheet_zip::{Archive, Error, Meter, Rules, compare_names, may_both_be};

/// Bit 3 of the flags: the sizes follow the data.
const FOLLOW: u16 = 8;

fn open(data: &[u8]) -> Result<Archive<'_>, Error> {
    Archive::open(data, Rules::Opc, &mut Meter::new(1 << 30))
}

/// The rule that `data` is refused by.
fn rule(data: &[u8]) -> &'static str {
    match open(data) {
        Err(Error::Refused(rule)) => rule,
        other => panic!("not refused: {other:?}"),
    }
}

fn read(archive: &Archive<'_>, name: &str) -> Result<Vec<u8>, Error> {
    Archive::read(archive.find(name.as_bytes()).unwrap(), 1 << 20, &mut Meter::new(1 << 30))
}

/// A file whose sizes follow its data, in 32 or 64 bits, with a signature or without.
fn following(name: &str, data: &[u8], signed: bool, long: bool) -> File {
    let mut f = file(name, data);
    let packed = f.packed.len();
    let size = |n: usize| {
        if long { (n as u64).to_le_bytes().to_vec() } else { (n as u32).to_le_bytes().to_vec() }
    };
    f.after = if signed { b"PK\x07\x08".to_vec() } else { vec![] };
    f.after.extend(crc32(data).to_le_bytes());
    f.after.extend(size(packed));
    f.after.extend(size(data.len()));
    f.flags = FOLLOW;
    // Checksum and sizes: nothing yet.
    f.first = (14..26).map(|i| (i, 0)).collect();
    f
}

/// An extra field.
fn extra(kind: u16, body: &[u8]) -> Vec<u8> {
    [&kind.to_le_bytes()[..], &(body.len() as u16).to_le_bytes(), body].concat()
}

/// What is in most entries: it repeats itself, so that it packs.
const TEXT: &[u8] = b"hello, hello, hello, hello";

#[test]
fn right_files_open_and_unpack() {
    let long = [b'x'; 5000];
    let mut padded = file("Pad", TEXT);
    padded.extra[0] = extra(0xA220, &[0x28, 0xA0, 9, 0, 0, 0, 0, 0]);
    let mut timed = file("Time", TEXT);
    timed.extra[1] = [extra(0x000A, &[7; 32]), extra(0x5455, &[3, 1, 2, 3, 4])].concat();
    let files = [
        stored("[Content_Types].xml", TEXT),
        file("Documents/1/a b.fpage", &long),
        stored("empty", b""),
        File { packed: vec![], method: 0, ..file("Documents/", b"") },
        file("Pictures/", b""),
        following("s32", TEXT, true, false),
        following("u32", TEXT, false, false),
        following("s64", TEXT, true, true),
        following("u64", TEXT, false, true),
        file("caf%C3%A9", TEXT),
        file("x%80", TEXT),
        padded,
        timed,
    ];
    let data = zip(&files);
    let archive = open(&data).unwrap();
    assert_eq!(archive.entries().len(), files.len());
    for name in ["[content_types].XML", "S32", "u32", "s64", "u64", "caf%c3%a9", "pad", "time"] {
        assert_eq!(read(&archive, name).unwrap(), TEXT, "{name}");
    }
    assert_eq!(read(&archive, "documents/1/A B.fpage").unwrap(), long);
    assert_eq!(read(&archive, "empty").unwrap(), b"");
    let folder = archive.find(b"documents/").unwrap();
    assert!(folder.is_folder() && folder.size() == 0 && folder.name() == b"Documents/");
    assert_eq!(archive.find(b"S32").unwrap().size(), TEXT.len());
    assert!(archive.find(b"Documents").is_none() && archive.find(b"Documents/1").is_none());
}

/// The same file with its directory told of in 64 bits: `short` is what the short end record says.
fn in_64_bits(short: impl Fn(u16, u32, u32) -> Vec<u8>, change: impl Fn(&mut Vec<u8>)) -> Vec<u8> {
    let (mut out, directory, count) = parts(&[file("a", TEXT), file("b", TEXT)]);
    let start = out.len();
    out.extend(&directory);
    let mut long = end64(count.into(), start as u64, out.len() as u64);
    change(&mut long);
    out.extend(long);
    out.extend(short(count, directory.len() as u32, start as u32));
    out
}

#[test]
fn the_64_bit_form_says_the_same_or_is_refused() {
    let see_long = |_, _, _| end(u16::MAX, u32::MAX, u32::MAX);
    assert_eq!(open(&in_64_bits(see_long, |_| {})).unwrap().entries().len(), 2);
    assert_eq!(open(&in_64_bits(end, |_| {})).unwrap().entries().len(), 2);
    let two_ends = "the two end records disagree";
    assert_eq!(rule(&in_64_bits(|n, l, s| end(n - 1, l, s), |_| {})), two_ends);
    assert_eq!(rule(&in_64_bits(|n, l, s| end(n, l - 1, s), |_| {})), two_ends);
    assert_eq!(rule(&in_64_bits(|n, l, s| end(n, l, s + 1), |_| {})), two_ends);
    let place = "the 64-bit end record is not where it is said to be";
    assert_eq!(rule(&in_64_bits(see_long, |long| long[64] += 1)), place);
    assert_eq!(rule(&in_64_bits(see_long, |long| long[0] = b'Q')), place);
    let more = "the 64-bit end record has more in it";
    assert_eq!(rule(&in_64_bits(see_long, |long| long[4] = 45)), more);
    // This disk and the directory's, which the short record says too.
    for at in [16, 20] {
        assert_eq!(rule(&in_64_bits(see_long, |long| long[at] += 1)), two_ends, "{at}");
    }
    // Where the long record is, and how many disks there are.
    for at in [60, 72] {
        assert_eq!(rule(&in_64_bits(see_long, |long| long[at] += 1)), "more than one disk", "{at}");
    }
}

#[test]
fn the_ends_of_the_file_are_exact() {
    let good = zip(&[file("a", TEXT)]);
    let last = "the end record is not the last thing in the file, or has a comment";
    assert_eq!(rule(&[&good[..], b"\0"].concat()), last);
    let mut comment = good.clone();
    let at = comment.len() - 2;
    comment[at] = 1;
    assert_eq!(rule(&comment), last);
    assert_eq!(rule(&[&comment[..], b"x"].concat()), last);
    assert_eq!(open(&[b"x", &good[..]].concat()).unwrap_err(), Error::NotAZip);
    assert_eq!(open(b"").unwrap_err(), Error::NotAZip);
    assert_eq!(rule(b"PK\x03\x04"), last);
    // Between the directory and its end record.
    let (entries, directory, count) = parts(&[file("a", TEXT)]);
    let ending = end(count, directory.len() as u32, entries.len() as u32);
    let gap = [&entries[..], &directory, b"gap", &ending].concat();
    assert_eq!(rule(&gap), "the directory does not reach to its end record");
    // More entries, and fewer, than the directory holds.
    let count_of = |n| {
        [&entries[..], &directory, &end(n, directory.len() as u32, entries.len() as u32)].concat()
    };
    assert_eq!(rule(&count_of(2)), "the directory holds fewer entries than it says");
    assert_eq!(rule(&count_of(0)), "the directory holds more than its entries");
    let mut other = good.clone();
    other[entries.len()] = b'Q';
    assert_eq!(rule(&other), "something other than an entry in the directory");
    // This disk, the directory's, and the number of entries on this one.
    for back in [18, 16, 14] {
        let mut disks = good.clone();
        let at = disks.len() - back;
        disks[at] += 1;
        assert_eq!(rule(&disks), "more than one disk", "{back}");
    }
}

#[test]
fn entries_stand_side_by_side() {
    let (a, b) = (file("a", TEXT), file("b", TEXT));
    let gap = "a gap before an entry, or two in one place";
    let first = File { before: b"PK\x03\x04".to_vec(), ..a.clone() };
    assert_eq!(rule(&zip(&[first, b.clone()])), gap);
    // The second entry's place is that of the first.
    let place = |at: u8| File { second: vec![(42, at), (43, 0)], ..b.clone() };
    for at in [0, 9] {
        let reaches = "an entry reaches into the next, or behind the last";
        assert_eq!(rule(&zip(&[a.clone(), place(at)])), reaches, "{at}");
    }
    let after = File { after: b"?".to_vec(), ..a.clone() };
    assert_eq!(rule(&zip(&[after.clone(), b.clone()])), "something lies between two entries");
    assert_eq!(rule(&zip(&[b.clone(), after])), "something lies between two entries");
    // One entry that the directory does not have.
    let (mut entries, _, _) = parts(&[a.clone(), b]);
    let (_, directory, _) = parts(&[a]);
    let ending = end(1, directory.len() as u32, entries.len() as u32);
    entries.extend([directory, ending].concat());
    assert_eq!(rule(&entries), "something lies between two entries");
}

#[test]
fn the_two_headers_of_an_entry_agree() {
    let disagree = "the two headers of an entry disagree";
    // In the header beside the data: flags (compression's speed), the method, checksum, packed size, size.
    for (at, byte) in [(6, 2), (8, 0), (14, 1), (22, 1)] {
        let f = File { first: vec![(at, byte)], ..stored("a", b"") };
        let f = if at == 8 { File { method: 8, packed: vec![3, 0], ..f } } else { f };
        assert_eq!(rule(&zip(&[f])), disagree, "{at}");
    }
    let mut renamed = zip(&[file("a", TEXT)]);
    renamed[30] = b'b';
    assert_eq!(rule(&renamed), disagree);
    // Where the sizes follow, the first header may say nothing, but nothing false.
    for at in [14, 18, 22] {
        let mut f = following("a", TEXT, true, false);
        f.first.push((at, 1));
        assert_eq!(rule(&zip(&[f])), disagree, "{at}");
    }
    let record = "what follows an entry is not the record of its sizes";
    for (signed, long) in [(true, false), (false, false), (true, true), (false, true)] {
        let good = following("a", TEXT, signed, long);
        for at in 0..good.after.len() {
            let mut f = good.clone();
            f.after[at] ^= 1;
            assert_eq!(rule(&zip(&[f])), record, "{signed} {long} {at}");
        }
        let mut f = good;
        f.after.push(0);
        assert_eq!(rule(&zip(&[f])), record);
    }
}

#[test]
fn nothing_is_said_that_is_not_known() {
    // In the directory's entry: the flags, in both headers.
    for (byte, flag) in [(8, 1), (8, 0x10), (8, 0x20), (8, 0x40), (9, 0x20)] {
        let f =
            File { second: vec![(byte, flag)], first: vec![(byte - 2, flag)], ..file("a", TEXT) };
        assert_eq!(rule(&zip(&[f])), "a flag that is not known, or encryption");
    }
    // A version later than that of the 64-bit sizes; and what kind of thing it is, by MS-DOS and by Unix.
    let with = |name: &str, list: &[(usize, u8)]| {
        zip(&[File { second: list.to_vec(), ..file(name, b"") }])
    };
    assert!(open(&with("a", &[(6, 45)])).is_ok());
    assert_eq!(rule(&with("a", &[(6, 46)])), "an entry that needs what is not known");
    let kind = "an entry that is another kind of thing than its name says";
    for right in [&[(38, 0x20)][..], &[(41, 0x81), (40, 0xA4)]] {
        assert!(open(&with("a", right)).is_ok(), "{right:?}");
    }
    for wrong in [
        (38, 0x10),
        (38, 0x08),
        (41, 0x41),
        (41, 0xA1),
        (41, 0x10),
        (41, 0x21),
        (41, 0x60),
        (41, 0xC0),
    ] {
        assert_eq!(rule(&with("a", &[wrong])), kind, "{wrong:?}");
    }
    assert!(open(&with("a/", &[(38, 0x10), (41, 0x41)])).is_ok());
    assert_eq!(rule(&with("a/", &[(41, 0x81)])), kind);
    // How hard the compression tried, and that the name is UTF-8.
    for (byte, flag) in [(8, 2), (8, 4), (8, 6), (9, 8)] {
        let f =
            File { second: vec![(byte, flag)], first: vec![(byte - 2, flag)], ..file("a", TEXT) };
        assert!(open(&zip(&[f])).is_ok(), "{byte} {flag}");
    }
    let f = File { method: 12, ..file("a", TEXT) };
    assert_eq!(rule(&zip(&[f])), "a compression other than deflate");
    let f = File { comment: b"x".to_vec(), ..file("a", TEXT) };
    assert_eq!(rule(&zip(&[f])), "a comment on an entry");
    let f = File { second: vec![(34, 1)], ..file("a", TEXT) };
    assert_eq!(rule(&zip(&[f])), "more than one disk");
    let f = File { size: 7, ..stored("a", b"six...") };
    assert_eq!(rule(&zip(&[f])), "an entry that is not packed has two sizes");
}

#[test]
fn extra_fields_are_few_and_known() {
    let with = |fields: Vec<u8>, header: usize| {
        let mut f = file("a", TEXT);
        f.extra[header] = fields;
        zip(&[f])
    };
    let times = extra(0x000A, &[0; 4]);
    for header in [0, 1] {
        let rule_of = |fields| rule(&with(fields, header));
        // The one that gives an entry a second name.
        assert_eq!(rule_of(extra(0x7075, b"\x01....b")), "an extra field of another kind");
        assert_eq!(rule_of([times.clone(), times.clone()].concat()), "an extra field given twice");
        assert_eq!(rule_of(vec![0; 3]), "an extra field that is cut short");
        assert_eq!(rule_of(vec![1, 0, 9, 0, 0]), "an extra field that is cut short");
        let hidden = extra(0xA220, &[0x28, 0xA0, 0, 0, 0, 1]);
        assert_eq!(rule_of(hidden), "something in the padding");
        assert_eq!(rule_of(extra(0xA220, &[0x28, 0, 0, 0])), "something in the padding");
        assert_eq!(rule_of(extra(0x000A, &[0; 65])), "more than times in an extra field for them");
        let unasked = "a 64-bit field with a number that is not asked for";
        assert_eq!(rule_of(extra(1, &[0; 8])), unasked);
    }
}

#[test]
fn sizes_in_64_bits_are_read_where_asked_for() {
    let size = (TEXT.len() as u64).to_le_bytes();
    let asks = vec![(22, 0xFF), (23, 0xFF), (24, 0xFF), (25, 0xFF)];
    let in_directory = |list: &[(usize, u8)]| list.iter().map(|&(i, b)| (i + 2, b)).collect();
    let mut f = stored("a", TEXT);
    f.first = asks.clone();
    f.second = in_directory(&asks);
    f.extra = [extra(1, &size), extra(1, &size)];
    let good = zip(&[f.clone()]);
    assert_eq!(read(&open(&good).unwrap(), "a").unwrap(), TEXT);
    f.extra[1] = extra(1, &size[..7]);
    assert_eq!(rule(&zip(&[f.clone()])), "a 64-bit field that lacks a number");
    f.extra[1] = extra(1, &(TEXT.len() as u64 + (1 << 32)).to_le_bytes());
    assert_eq!(rule(&zip(&[f])), "the two headers of an entry disagree");
}

#[test]
fn names_are_plain_and_name_one_thing() {
    let other = "a name with other characters than visible ASCII, or with \\ or ;";
    let empty = "a name with a part that is empty, or ends with a dot or a space";
    let percent = "a % in a name that stands for what needs none, or may not be there";
    for (name, wanted) in [
        ("a\\b", other),
        ("a\0", other),
        ("a\n", other),
        ("é", other),
        ("\x7f", other),
        ("", empty),
        ("/a", empty),
        ("a//b", empty),
        ("a//", empty),
        ("a/./b", empty),
        ("../a", empty),
        ("a/..", empty),
        ("a%41", percent),
        ("a%2F", percent),
        ("a%", percent),
        ("a%8", percent),
        ("a%8g", percent),
        ("a%7E", percent),
        ("a%25", percent),
        ("a%0A", percent),
        ("a%5c", percent),
        ("a%3B1", percent),
        ("a%20", percent),
        ("a%20/b", percent),
        ("1.fpage;1", other),
        ("a./b", empty),
        ("a /b", empty),
        ("a.", empty),
    ] {
        assert_eq!(rule(&zip(&[file(name, b"")])), wanted, "{name:?}");
    }
    let names = |list: &[&str]| zip(&list.iter().map(|name| file(name, b"")).collect::<Vec<_>>());
    let twice = "two entries of one name";
    assert_eq!(rule(&names(&["Pages/1.fpage", "b", "pages/1.FPAGE"])), twice);
    assert_eq!(rule(&names(&["a%c3", "a%C3"])), twice);
    assert_eq!(rule(&names(&["a%20b", "A b"])), twice);
    assert_eq!(rule(&names(&["a/", "A/"])), twice);
    let both = "a name that is a file's and a folder's";
    // (`a!` and `a-b` sort before `a/b` by their bytes.)
    assert_eq!(rule(&names(&["a", "a!", "a-b", "A/b"])), both);
    assert_eq!(rule(&names(&["a", "a/"])), both);
    assert_eq!(rule(&names(&["a b", "a%20b/c"])), both);
    assert_eq!(rule(&names(&["x/a/b/c", "x/a"])), both);
    assert!(open(&names(&["a/", "a/b", "a/b!", "ab", "a!/c"])).is_ok());
    let full = "a folder with something in it";
    assert_eq!(rule(&zip(&[file("a/", TEXT)])), full);
    assert_eq!(rule(&zip(&[File { packed: vec![1, 0, 0, 0xFF, 0xFF], ..file("a/", b"") }])), full);
}

#[test]
fn data_is_what_was_said() {
    let damage = |f: File| {
        let data = zip(&[f]);
        let archive = open(&data).unwrap();
        read(&archive, "a").unwrap_err()
    };
    let crc = Error::Damaged("its checksum is another");
    assert_eq!(damage(File { crc: 1, ..file("a", TEXT) }), crc);
    assert_eq!(damage(File { crc: 1, ..stored("a", TEXT) }), crc);
    let packed = Error::Damaged("its packed data");
    let size = |size: usize| File { size: size as u32, ..file("a", TEXT) };
    assert_eq!(damage(size(TEXT.len() + 1)), packed);
    assert_eq!(damage(size(TEXT.len() - 1)), packed);
    let mut cut = file("a", TEXT);
    cut.packed.pop();
    assert_eq!(damage(cut), packed);
    let mut hidden = file("a", TEXT);
    hidden.packed.push(0);
    assert_eq!(damage(hidden), Error::Damaged("something lies behind its packed data"));
    let nothing = File { packed: vec![], ..file("a", b"") };
    assert_eq!(damage(nothing), packed);
}

#[test]
fn limits_hold() {
    let data = zip(&[file("a", TEXT)]);
    let archive = open(&data).unwrap();
    let entry = &archive.entries()[0];
    let read = |limit, work| Archive::read(entry, limit, &mut Meter::new(work));
    assert!(read(TEXT.len(), 1 << 20).is_ok());
    assert_eq!(read(TEXT.len() - 1, 1 << 20), Err(Error::Limit("the size of an entry")));
    // Whatever is allowed: no more is used, and too little is an error.
    let mut whole = Meter::new(1 << 20);
    Archive::read(entry, 100, &mut whole).unwrap();
    for work in 0..whole.used() {
        let mut meter = Meter::new(work);
        assert_eq!(Archive::read(entry, 100, &mut meter), Err(Error::WorkLimit), "{work}");
        assert_eq!((meter.used(), meter.left()), (work, 0));
    }
    let mut opened = Meter::new(1 << 20);
    Archive::open(&data, Rules::Opc, &mut opened).unwrap();
    for work in 0..opened.used() {
        assert_eq!(
            Archive::open(&data, Rules::Opc, &mut Meter::new(work)).unwrap_err(),
            Error::WorkLimit
        );
    }
    assert!(open(&zip(&[file(&"n".repeat(1024), TEXT)])).is_ok());
    let long = file(&"n".repeat(1025), TEXT);
    assert_eq!(open(&zip(&[long])).unwrap_err(), Error::Limit("the length of a name"));
    let (entries, directory, _) = parts(&[file("a", TEXT)]);
    let start = entries.len() as u64;
    let long = end64((1 << 18) + 1, start, start + directory.len() as u64);
    let many = [entries, directory, long, end(u16::MAX, u32::MAX, u32::MAX)].concat();
    assert_eq!(open(&many).unwrap_err(), Error::Limit("the number of entries"));
}

/// What a reader takes who goes through the file from its front, and finds the end of data whose size follows by the data
/// itself: it must not find another entry than the directory has.
#[test]
fn nothing_is_hidden_in_data_whose_size_follows() {
    let within = "an entry within an entry";
    let hidden = |f: &File, inner: &[u8]| {
        let mut data = f.packed.clone();
        // The end of the first, as that reader sees it, and the other behind it.
        data.extend(&f.after);
        data.extend(inner);
        data
    };
    let (inner, _, _) = parts(&[stored("page", b"another")]);
    for pack in [stored, file] {
        let mut f = pack("page", TEXT);
        f.after = following("page", TEXT, true, false).after;
        if f.method == 0 {
            f.after.splice(8..12, (TEXT.len() as u32).to_le_bytes());
        }
        let data = hidden(&f, &inner);
        // For the directory it is all one: with its size and checksum, whatever they say of what is packed.
        let size = if f.method == 0 { data.len() } else { TEXT.len() };
        let crc = if f.method == 0 { crc32(&data) } else { crc32(TEXT) };
        let mut after = b"PK\x07\x08".to_vec();
        after.extend(crc.to_le_bytes());
        after.extend([data.len() as u32, size as u32].iter().flat_map(|v| v.to_le_bytes()));
        let whole = File {
            packed: data,
            after,
            crc,
            size: size as u32,
            flags: FOLLOW,
            first: (14..26).map(|i| (i, 0)).collect(),
            ..f
        };
        assert_eq!(rule(&zip(&[whole])), within, "{}", f.method);
    }
    // By chance the same four bytes may stand in packed data, and then it is looked at closer: here a block that is not
    // packed holds them.
    let text = b"PK\x03\x04 is how a zip file begins";
    let block = [&[1, text.len() as u8, 0, !(text.len() as u8), 0xFF][..], text].concat();
    let mut f = following("a", text, true, false);
    f.after.splice(8..12, (block.len() as u32).to_le_bytes());
    f.packed = block;
    let data = zip(&[f]);
    assert_eq!(read(&open(&data).unwrap(), "a").unwrap(), text);
}

/// The fuzz target's seeds open, and all in them unpacks.
#[test]
#[expect(clippy::disallowed_methods, reason = "the test reads its own seeds")]
fn the_seeds_open() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/seeds/zip");
    let mut count = 0;
    for seed in std::fs::read_dir(dir).unwrap() {
        let path = seed.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        let archive = open(&data).unwrap();
        for entry in archive.entries() {
            Archive::read(entry, 1 << 20, &mut Meter::new(1 << 30)).unwrap();
        }
        count += 1;
    }
    assert!(count >= 4, "{count} seeds");
}

#[test]
fn names_are_compared_as_they_are_ordered() {
    let less = [("a", "b"), ("a/z", "a!"), ("A", "a/b"), ("a", "B"), ("a", "ab")];
    for (a, b) in less {
        assert!(compare_names(a.as_bytes(), b.as_bytes()).is_lt(), "{a} {b}");
        assert!(compare_names(b.as_bytes(), a.as_bytes()).is_gt(), "{a} {b}");
    }
    assert!(compare_names(b"A/b", b"a/B").is_eq());
    assert!(may_both_be(b"a", b"ab").is_ok() && may_both_be(b"ab", b"b").is_ok());
    assert!(may_both_be(b"a", b"A").is_err() && may_both_be(b"a", b"A/b").is_err());
}

#[test]
fn errors_say_what_is_wrong() {
    for (error, wanted) in [
        (Error::NotAZip, "not a zip file"),
        (Error::Refused("x"), "refused: x"),
        (Error::Damaged("x"), "a damaged entry: x"),
        (Error::Limit("x"), "over the limit: x"),
        (Error::WorkLimit, "the file takes too much work"),
        (Error::OutOfMemory, "out of memory"),
    ] {
        assert_eq!(error.to_string(), wanted);
    }
}

/// Opened by the rules of EPUB: the names there are, or the rule that it is refused by.
fn epub(files: &[File]) -> Result<Vec<String>, &'static str> {
    let data = zip(files);
    match Archive::open(&data, Rules::Epub, &mut Meter::new(1 << 30)) {
        Ok(archive) => {
            let names = archive.entries().iter().map(|e| String::from_utf8(e.name().to_vec()));
            Ok(names.collect::<Result<_, _>>().unwrap())
        }
        Err(Error::Refused(rule)) => Err(rule),
        Err(other) => panic!("neither opened nor refused: {other}"),
    }
}

#[test]
fn names_of_books_are_utf8() {
    // Marked as such, or not, as Asciidoctor's are; and `%41` is not an A.
    let marked = File { flags: 1 << 11, ..file("OEBPS/\u{524d}\u{66f8}.xhtml", TEXT) };
    let names = ["OEBPS/\u{e9}t\u{e9} 1;2.xhtml", "%41", "a", "100%"].map(|n| file(n, TEXT));
    let all = [&[marked][..], &names].concat();
    let found = epub(&all).unwrap();
    assert_eq!(
        found,
        ["%41", "100%", "a", "OEBPS/\u{e9}t\u{e9} 1;2.xhtml", "OEBPS/\u{524d}\u{66f8}.xhtml"]
    );
    // A package may have none of these.
    assert!(rule(&zip(&all)).starts_with("a name with other characters"));

    let mut latin = file("x", TEXT);
    latin.name = b"\xe9t\xe9".to_vec();
    assert_eq!(epub(&[latin]).unwrap_err(), "a name that is no UTF-8");
    for name in ["a\\b", "c:x", "a\u{0}b", "a\u{85}b", "a\u{7f}"] {
        let refused = epub(&[file(name, TEXT)]).unwrap_err();
        assert_eq!(refused, "a name with a control character, \\ or :", "{name:?}");
    }
    for name in ["../a", "a/./b", "a//b", "/a", "a./b", "a "] {
        let refused = epub(&[file(name, TEXT)]).unwrap_err();
        assert!(refused.starts_with("a name with a part that is empty"), "{name:?}: {refused}");
    }
    assert_eq!(epub(&["Ab", "aB"].map(|n| file(n, TEXT))).unwrap_err(), "two entries of one name");
    let both = epub(&["ab", "Ab/c"].map(|n| file(n, TEXT))).unwrap_err();
    assert_eq!(both, "a name that is a file's and a folder's");
}

#[test]
fn books_may_have_two_more_extra_fields() {
    let named = |name: &str, own: &str, version: u8| {
        let mut f = file(name, TEXT);
        let field = [&[version][..], &crc32(name.as_bytes()).to_le_bytes(), own.as_bytes()];
        f.extra[1] = extra(0x7075, &field.concat());
        f
    };
    let marked = |body: &[u8]| {
        let mut f = file("a", TEXT);
        f.extra[0] = extra(0xCAFE, body);
        f
    };
    assert!(epub(&[named("\u{e9}", "\u{e9}", 1)]).is_ok());
    assert!(epub(&[marked(b"")]).is_ok());
    // Another name than the header's, of which some readers take the one and some the other.
    for wrong in [named("a", "b", 1), named("a", "a", 2), named("a", "", 1)] {
        assert_eq!(epub(&[wrong]).unwrap_err(), "an entry with a second name");
    }
    let mut stale = named("a", "a", 1);
    stale.extra[1][5] ^= 1;
    assert_eq!(epub(&[stale]).unwrap_err(), "an entry with a second name");
    let full = epub(&[marked(b"x")]).unwrap_err();
    assert_eq!(full, "something in an extra field that is only a mark");
    // Neither is known in a package.
    for f in [named("a", "a", 1), marked(b"")] {
        assert_eq!(rule(&zip(&[f])), "an extra field of another kind");
    }
}
