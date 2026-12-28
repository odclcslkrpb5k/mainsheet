//! Zip files: whatever is opened is what the format says it is, and every byte is accounted for.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mainsheet_zip::{Archive, Meter, Rules, compare_names};

fuzz_target!(|data: &[u8]| {
    let by = |rules| Archive::open(data, rules, &mut Meter::new(1 << 24));
    for (rules, archive) in [Rules::Opc, Rules::Epub].map(|rules| (rules, by(rules))) {
        let Ok(archive) = archive else { continue };
        let mut meter = Meter::new(1 << 24);
        let mut last: Option<&[u8]> = None;
        for entry in archive.entries() {
            let name = entry.name();
            let same = |last| rules == Rules::Opc && compare_names(last, name).is_eq();
            assert!(!last.is_some_and(same), "two of one name");
            assert!(rules == Rules::Opc || str::from_utf8(name).is_ok(), "a name that is no text");
            assert!(
                archive.find(name).is_some_and(|found| found.name() == name),
                "not found again"
            );
            last = Some(name);
            if let Ok(unpacked) = Archive::read(entry, 1 << 20, &mut meter) {
                assert_eq!(unpacked.len(), entry.size());
                assert!(!entry.is_folder() || unpacked.is_empty(), "something in a folder");
            }
        }
        // A byte before it or behind it, and it is refused.
        let longer = [data, b"\0"].concat();
        let longer = Archive::open(&longer, rules, &mut Meter::new(1 << 24));
        assert!(longer.is_err(), "a byte behind the end");
    }
});
