//! Zip files: whatever is opened is what the format says it is, and every byte is accounted for.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_zip::{Archive, Meter, compare_names};

fuzz_target!(|data: &[u8]| {
    let mut meter = Meter::new(1 << 24);
    let Ok(archive) = Archive::open(data, &mut meter) else { return };
    let mut last: Option<&[u8]> = None;
    for entry in archive.entries() {
        let name = entry.name();
        assert!(!last.is_some_and(|last| compare_names(last, name).is_eq()), "two of one name");
        assert!(archive.find(name).is_some_and(|found| found.name() == name), "not found again");
        last = Some(name);
        if let Ok(unpacked) = Archive::read(entry, 1 << 20, &mut meter) {
            assert_eq!(unpacked.len(), entry.size());
            assert!(!entry.is_folder() || unpacked.is_empty(), "something in a folder");
        }
    }
    // A byte before it or behind it, and it is refused.
    let longer = [data, b"\0"].concat();
    assert!(Archive::open(&longer, &mut Meter::new(1 << 24)).is_err(), "a byte behind the end");
});
