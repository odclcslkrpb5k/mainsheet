//! Replays the committed fuzz seeds (fuzz/seeds/reader) as an ordinary test, so the gate runs the
//! fuzz target's checks on stable without libFuzzer.

#[test]
fn every_seed_keeps_the_reader_in_bounds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/reader");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        #[expect(clippy::disallowed_methods, reason = "a test reads its committed seeds")]
        let data = std::fs::read(&path).unwrap();
        mainsheet_bytes::exercise(&data).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        count += 1;
    }
    assert!(count >= 2, "only {count} seeds replayed from {}", dir.display());
}
