//! The function fuzz target's harness (`fuzz/fuzz_targets/function.rs`), here so that the
//! committed seeds replay through the same code as an ordinary test (`tests/function.rs`).

use crate::function::{Function, Source};

/// Bits a sample may have, in the order a header byte picks them.
const BITS: [i64; 8] = [1, 2, 4, 8, 12, 16, 24, 32];

/// One function described by the input. Byte 0's low bit picks a sampled function (else a
/// type 4 program). A program: byte 1 sets the inputs (1 to 4), the rest is the program. A
/// sampled function: byte 1 picks the bits, byte 2 the inputs (1 to 3), byte 3 the outputs
/// (1 to 4), bytes 4 to 6 the sizes (1 to 8), and bytes from 8 are the samples.
struct Described<'a>(&'a [u8]);

impl Described<'_> {
    fn byte(&self, i: usize) -> u8 {
        self.0.get(i).copied().unwrap_or(0)
    }
    fn sampled(&self) -> bool {
        self.byte(0) & 1 == 1
    }
    fn inputs(&self) -> usize {
        let pick = if self.sampled() { self.byte(2) % 3 } else { self.byte(1) % 4 };
        usize::from(pick).saturating_add(1)
    }
    fn outputs(&self) -> usize {
        usize::from(self.byte(3) % 4).saturating_add(1)
    }
}

impl Source for Described<'_> {
    type Node = ();
    fn int(&mut self, (): &(), key: &[u8]) -> Option<i64> {
        match key {
            b"FunctionType" => Some(if self.sampled() { 0 } else { 4 }),
            b"BitsPerSample" => BITS.get(usize::from(self.byte(1) % 8)).copied(),
            _ => None,
        }
    }
    fn number(&mut self, (): &(), _: &[u8]) -> Option<f64> {
        None
    }
    fn numbers(&mut self, (): &(), key: &[u8]) -> Option<Vec<f32>> {
        // At most four intervals of [0, 1], and three sizes (1 to 8): fixed arrays, cut to length.
        const UNIT: [f32; 8] = [0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0];
        let size = |i: usize| f32::from((self.byte(i) % 8).saturating_add(1));
        match key {
            b"Domain" => UNIT.get(..self.inputs().saturating_mul(2)).map(<[f32]>::to_vec),
            b"Range" => UNIT.get(..self.outputs().saturating_mul(2)).map(<[f32]>::to_vec),
            b"Size" => [size(4), size(5), size(6)].get(..self.inputs()).map(<[f32]>::to_vec),
            _ => None,
        }
    }
    fn nodes(&mut self, (): &(), _: &[u8]) -> Option<Vec<()>> {
        None
    }
    fn data(&mut self, (): &()) -> Option<Vec<u8>> {
        let start = if self.sampled() { 8 } else { 2 };
        Some(self.0.get(start..).unwrap_or_default().to_vec())
    }
    fn same(&mut self, (): &(), (): &()) -> bool {
        false
    }
}

/// Builds the function `data` describes and evaluates it over a grid of inputs (in and out of
/// its domain).
///
/// # Errors
/// The first invariant that did not hold: a cost beyond any bound, or an output that is a
/// number outside the declared range [0, 1].
pub fn exercise(data: &[u8]) -> Result<(), String> {
    let mut described = Described(data);
    let Some(f) = Function::build(&mut described, &()) else { return Ok(()) };
    // Far past anything the input's size allows (a step per byte, and a few per input).
    if f.cost() > u64::try_from(data.len()).unwrap_or(u64::MAX).saturating_add(64) {
        return Err(format!("cost {} for {} bytes", f.cost(), data.len()));
    }
    for x in [0.0f32, 0.25, 0.5, 0.999, 1.0, -1.0, 2.0] {
        let input = vec![x; f.inputs()];
        let Some(out) = f.eval(&input) else { continue };
        for v in out.iter().take(f.outputs()) {
            if !v.is_nan() && !(0.0..=1.0).contains(v) {
                return Err(format!("{v} outside the range at {x}"));
            }
        }
    }
    Ok(())
}

/// The ICC fuzz target's harness (`fuzz/fuzz_targets/icc.rs`): `data` read as a profile and,
/// when it is one this converts, every grey level (and the RGB cube's corners and centre)
/// converted.
///
/// # Errors
/// The first invariant that did not hold: a profile with a component count other than 1 or 3.
pub fn exercise_icc(data: &[u8]) -> Result<(), String> {
    let Some(profile) = crate::icc::Profile::parse(data) else { return Ok(()) };
    let n = profile.components();
    if n != 1 && n != 3 {
        return Err(format!("{n} components"));
    }
    for v in 0..=255u8 {
        std::hint::black_box(profile.to_srgb(&[v, v, v]));
    }
    for corner in [[0u8, 0, 0], [255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255], [128; 3]] {
        std::hint::black_box(profile.to_srgb(&corner));
        std::hint::black_box(profile.colour_to_srgb(&corner.map(|c| f32::from(c) / 255.0)));
    }
    Ok(())
}
