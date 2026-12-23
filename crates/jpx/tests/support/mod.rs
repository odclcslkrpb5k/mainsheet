//! The test suite's files (tests/data/PROVENANCE).
#![cfg(test)]

use std::path::PathBuf;

use mainsheet_jpx::{Component, Error, Image, Limits, decode_metered};

/// The suite's picture's sides.
pub(crate) const SIDES: (u32, u32) = (119, 101);
/// Limits far above what any file of the suite needs.
pub(crate) const LIMITS: Limits =
    Limits { max_samples: 1 << 26, max_bytes: 1 << 28, max_work: 1 << 34 };

fn data() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data")
}

#[expect(clippy::disallowed_methods, reason = "a test reads its committed data")]
pub(crate) fn read(name: &str) -> Vec<u8> {
    std::fs::read(data().join(name)).unwrap()
}

/// Every image file of the suite, by name.
pub(crate) fn suite() -> Vec<(String, Vec<u8>)> {
    let mut names: Vec<String> = std::fs::read_dir(data())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "jp2" || e == "jpf"))
        .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    names.sort();
    names.into_iter().map(|name| (name.clone(), read(&name))).collect()
}

pub(crate) fn decode(data: &[u8], reduce: u8) -> Result<Image, Error> {
    decode_metered(data, reduce, LIMITS, &mut 0)
}

/// The samples of all components side by side, as bytes: the upper eight bits of longer ones.
pub(crate) fn side_by_side(components: &[Component]) -> Vec<u8> {
    let count = components[0].samples.len();
    (0..count)
        .flat_map(|n| components.iter().map(move |c| c.samples[n] >> (c.precision.max(8) - 8)))
        .map(|v| u8::try_from(v).unwrap())
        .collect()
}
