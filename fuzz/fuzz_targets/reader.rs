//! Drives `mainsheet_bytes::Reader` with operations decoded from the input itself, over the input
//! itself (`mainsheet_bytes::exercise`): any sequence of reads must stay in bounds.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = mainsheet_bytes::exercise(data) {
        panic!("{broken}");
    }
});
