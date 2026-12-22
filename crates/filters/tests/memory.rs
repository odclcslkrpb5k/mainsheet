//! What a decoder does when memory runs out: it says so. An allocation that cannot fail gracefully
//! ends the process instead, and a small file can ask for hundreds of megabytes.

use std::process::Command;

use mainsheet_filters::{Error, Predictor};

/// Set in the copy of this test that runs under the cap.
const CHILD: &str = "MAINSHEET_FILTERS_CAPPED";
/// Address space for that copy, in KiB: room for the program and its data below, and for one copy
/// of the smaller data but not two.
const CAP_KIB: u32 = 400 << 10;
/// Data whose copy cannot fit beside it under the cap.
const LARGE: usize = 256 << 20;
/// Data that fits with one copy, and not with a row as long again.
const ONE_ROW: usize = 145 << 20;

#[test]
#[expect(clippy::disallowed_methods, reason = "the capped copy knows itself by its environment")]
fn a_predictor_without_memory_says_so() {
    if std::env::var_os(CHILD).is_some() {
        let tiff = Predictor::from_params(2, 1, 8, 1000).unwrap().unwrap();
        let png = Predictor::from_params(12, 1, 8, 1000).unwrap().unwrap();
        // A PNG row of 32 bytes a pixel and 2^23 pixels: all of the data.
        let wide = Predictor::from_params(12, 16, 16, 1 << 23).unwrap().unwrap();
        let data = vec![0u8; LARGE];
        assert_eq!(tiff.undo(&data).problem, Some(Error::AllocationFailed));
        assert_eq!(png.undo(&data).problem, Some(Error::AllocationFailed));
        drop(data);
        let data = vec![0u8; ONE_ROW];
        assert_eq!(wide.undo(&data).problem, Some(Error::AllocationFailed));
        return;
    }
    // One allocator arena: glibc otherwise reserves address space for each thread's.
    let script =
        format!("ulimit -v {CAP_KIB} && exec \"$0\" --exact a_predictor_without_memory_says_so");
    let run = Command::new("bash")
        .args(["-c", &script])
        .arg(std::env::current_exe().unwrap())
        .env(CHILD, "1")
        .env("MALLOC_ARENA_MAX", "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "{}: {said}{}", run.status, String::from_utf8_lossy(&run.stderr));
    assert!(said.contains("1 passed"), "{said}");
}
