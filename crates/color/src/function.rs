//! PDF functions (ISO 32000-2 §7.10): sampled (type 0), exponential (2), stitching (3) and
//! PostScript calculator (4), evaluated as `PDFium` evaluates them (chromium/8149:
//! `CPDF_Function` and its subclasses, `CPDF_PSEngine`, ported), in single precision, so that a
//! colour or shading computed through one matches the oracle the colour truth comes from.
//!
//! A function is built once from a [`Source`] (the document's objects, read by the caller) and
//! then evaluated many times. Every evaluation costs at most [`Function::cost`] steps, known when
//! it is built: no evaluation can buy work out of proportion to the function's size. A type 4
//! program has no loops, so each operator runs at most once an evaluation.

/// The most inputs or outputs a function has here: `DeviceN`'s 32 colorants (ISO 32000-2
/// Annex C.2). A function with more is refused.
pub const MAX_COMPONENTS: usize = 32;
/// The deepest nesting of stitching functions. `PDFium` refuses only cycles; no document needs
/// more than a few levels, and a bound keeps building and evaluation off the call stack's limit.
const MAX_DEPTH: usize = 8;
/// The deepest nesting of `{ }` procedures in a type 4 program: `PDFium`'s `kMaxDepth`.
const MAX_PROC_DEPTH: usize = 128;
/// The operand stack of a type 4 program: `PDFium`'s `kPSEngineStackSize`.
const STACK: usize = 100;

/// What building a function needs from the document. A node is an object: a dictionary or a
/// stream, or a reference the source follows.
pub trait Source {
    /// An object, as the source refers to it.
    type Node: Clone;
    /// The integer at `key` in `node`'s dictionary.
    fn int(&mut self, node: &Self::Node, key: &[u8]) -> Option<i64>;
    /// The number at `key` in `node`'s dictionary.
    fn number(&mut self, node: &Self::Node, key: &[u8]) -> Option<f64>;
    /// The array at `key`, each entry as a number (0 where it is not one, as `PDFium`'s
    /// `GetFloatAt`); `None` when there is no array.
    fn numbers(&mut self, node: &Self::Node, key: &[u8]) -> Option<Vec<f32>>;
    /// The array at `key`, each entry as a node; `None` when there is no array.
    fn nodes(&mut self, node: &Self::Node, key: &[u8]) -> Option<Vec<Self::Node>>;
    /// The decoded data of `node`, a stream; `None` when it is not one.
    fn data(&mut self, node: &Self::Node) -> Option<Vec<u8>>;
    /// Whether two nodes are the same object (a stitching function that contains itself).
    fn same(&mut self, a: &Self::Node, b: &Self::Node) -> bool;
}

/// A function, ready to evaluate.
#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    /// Each input's interval, low then high.
    domain: Vec<f32>,
    /// Each output's interval, or none (types 2 and 3 may leave it out).
    range: Vec<f32>,
    inputs: usize,
    outputs: usize,
    kind: Kind,
    cost: u64,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Sampled(Sampled),
    Exponential { c0: Vec<f32>, c1: Vec<f32>, n: f32, per_input: usize },
    Stitching { functions: Vec<Function>, bounds: Vec<f32>, encode: Vec<f32> },
    Calculator(Proc),
}

#[derive(Debug, Clone, PartialEq)]
struct Sampled {
    sizes: Vec<u32>,
    encode: Vec<f32>,
    decode: Vec<f32>,
    bits: u32,
    data: Vec<u8>,
}

impl Function {
    /// The function `node` describes, or `None` if it is not a valid one by `PDFium`'s rules (or
    /// past this crate's limits: [`MAX_COMPONENTS`], a nesting depth).
    pub fn build<S: Source>(source: &mut S, node: &S::Node) -> Option<Self> {
        Self::build_at(source, node, &mut Vec::new())
    }

    fn build_at<S: Source>(
        source: &mut S,
        node: &S::Node,
        visiting: &mut Vec<S::Node>,
    ) -> Option<Self> {
        if visiting.len() >= MAX_DEPTH {
            return None;
        }
        for seen in visiting.iter() {
            if source.same(seen, node) {
                return None;
            }
        }
        let function_type = source.int(node, b"FunctionType")?;
        let domain = source.numbers(node, b"Domain")?;
        let inputs = domain.len() / 2;
        if inputs == 0 || inputs > MAX_COMPONENTS {
            return None;
        }
        let domain: Vec<f32> = domain.get(..inputs.checked_mul(2)?)?.to_vec();
        let range = source.numbers(node, b"Range").unwrap_or_default();
        let declared = range.len() / 2;
        let mut range: Vec<f32> = range.get(..declared.checked_mul(2)?)?.to_vec();
        // Types 0 and 4 need a range (PDFium: "Ranges are required").
        if matches!(function_type, 0 | 4) && declared == 0 {
            return None;
        }
        if declared > MAX_COMPONENTS {
            return None;
        }
        let (kind, outputs, cost) = match function_type {
            0 => sampled(source, node, inputs, declared, &range)?,
            2 => exponential(source, node, inputs, declared)?,
            3 => {
                visiting.push(node.clone());
                let built = stitching(source, node, inputs, &domain, visiting);
                visiting.pop();
                built?
            }
            4 => calculator(source, node, declared)?,
            _ => return None,
        };
        if outputs == 0 || outputs > MAX_COMPONENTS {
            return None;
        }
        // PDFium grows a declared range to the outputs with zeros (an exponential function
        // over several inputs): those outputs are clamped to [0, 0].
        if !range.is_empty() && outputs > declared {
            range.resize(outputs.checked_mul(2)?, 0.0);
        }
        // Clamping each input and output, on top of the kind's own work.
        let cost = cost.saturating_add(u64::try_from(inputs.saturating_add(outputs)).ok()?);
        Some(Self { domain, range, inputs, outputs, kind, cost })
    }

    /// Inputs taken.
    #[must_use]
    pub fn inputs(&self) -> usize {
        self.inputs
    }

    /// Outputs given.
    #[must_use]
    pub fn outputs(&self) -> usize {
        self.outputs
    }

    /// The most steps one evaluation takes: charge it before calling [`Function::eval`].
    #[must_use]
    pub fn cost(&self) -> u64 {
        self.cost
    }

    /// The bytes of data it holds (a sampled function's samples, its sub-functions'): what
    /// building it read, for the caller to charge.
    #[must_use]
    pub fn data_len(&self) -> usize {
        match &self.kind {
            Kind::Sampled(s) => s.data.len(),
            Kind::Stitching { functions, .. } => {
                functions.iter().map(Self::data_len).fold(0, usize::saturating_add)
            }
            Kind::Exponential { .. } | Kind::Calculator(_) => 0,
        }
    }

    /// The outputs for `input` (exactly [`Function::inputs`] values), as `PDFium`'s
    /// `CPDF_Function::Call`: inputs clamped to the domain, outputs to the range. `None` where
    /// `PDFium`'s call fails (an inverted domain or range, a program that leaves too few values).
    #[must_use]
    pub fn eval(&self, input: &[f32]) -> Option<[f32; MAX_COMPONENTS]> {
        if input.len() != self.inputs {
            return None;
        }
        let mut clamped = [0f32; MAX_COMPONENTS];
        for ((slot, &x), &[low, high]) in
            clamped.iter_mut().zip(input).zip(self.domain.as_chunks::<2>().0)
        {
            if low > high {
                return None;
            }
            *slot = clamp(x, low, high);
        }
        let mut out = [0f32; MAX_COMPONENTS];
        let inputs = clamped.get(..self.inputs)?;
        match &self.kind {
            Kind::Sampled(s) => s.eval(inputs, &self.domain, self.outputs, &mut out)?,
            Kind::Exponential { c0, c1, n, per_input } => {
                let mut slots = out.iter_mut();
                for &x in inputs {
                    for (&a, &b) in c0.iter().zip(c1).take(*per_input) {
                        if let Some(slot) = slots.next() {
                            *slot = a + x.powf(*n) * (b - a);
                        }
                    }
                }
            }
            Kind::Stitching { functions, bounds, encode } => {
                let x = *inputs.first()?;
                let last = functions.len().saturating_sub(1);
                let mut i = 0usize;
                while i < last {
                    if x < bounds.get(i.checked_add(1)?).copied()? {
                        break;
                    }
                    i = i.saturating_add(1);
                }
                let (lo, hi) = (*bounds.get(i)?, *bounds.get(i.checked_add(1)?)?);
                let at = i.checked_mul(2)?;
                let (e0, e1) = (*encode.get(at)?, *encode.get(at.checked_add(1)?)?);
                let sub = functions.get(i)?;
                let values = sub.eval(&[interpolate(x, lo, hi, e0, e1)])?;
                out = values;
            }
            Kind::Calculator(program) => {
                let mut engine = Engine::default();
                for &x in inputs {
                    engine.push(x);
                }
                program.execute(&mut engine, 0);
                if engine.count < self.outputs {
                    return None;
                }
                for slot in out.iter_mut().take(self.outputs).rev() {
                    *slot = engine.pop();
                }
            }
        }
        if !self.range.is_empty() {
            for (slot, &[low, high]) in
                out.iter_mut().zip(self.range.as_chunks::<2>().0).take(self.outputs)
            {
                if low > high {
                    return None;
                }
                *slot = clamp(*slot, low, high);
            }
        }
        Some(out)
    }
}

/// `std::clamp(v, low, high)` for `low <= high`: not a number stays as it is (both comparisons
/// fail), as it does in `PDFium`.
fn clamp(v: f32, low: f32, high: f32) -> f32 {
    if v < low {
        low
    } else if high < v {
        high
    } else {
        v
    }
}

/// `CPDF_Function::Interpolate`: `y_min + (x - x_min) · (y_max - y_min) / (x_max - x_min)`, or
/// `y_min` over an empty interval.
fn interpolate(x: f32, x_min: f32, x_max: f32, y_min: f32, y_max: f32) -> f32 {
    let divisor = x_max - x_min;
    if divisor == 0.0 { y_min } else { y_min + (x - x_min) * (y_max - y_min) / divisor }
}

/// Bits a sampled function's samples may have (ISO 32000-2 Table 39).
const SAMPLE_BITS: [u32; 8] = [1, 2, 4, 8, 12, 16, 24, 32];

fn sampled<S: Source>(
    source: &mut S,
    node: &S::Node,
    inputs: usize,
    outputs: usize,
    range: &[f32],
) -> Option<(Kind, usize, u64)> {
    let sizes = source.numbers(node, b"Size")?;
    if sizes.is_empty() {
        return None;
    }
    let bits = u32::try_from(source.int(node, b"BitsPerSample")?).ok()?;
    if !SAMPLE_BITS.contains(&bits) {
        return None;
    }
    let encode_given = source.numbers(node, b"Encode");
    // The whole grid's bits must fit 32 bits (PDFium's FX_SAFE_UINT32).
    let mut total = u32::try_from(outputs).ok()?.checked_mul(bits)?;
    let mut grid = Vec::with_capacity(inputs);
    let mut encode = Vec::with_capacity(inputs.checked_mul(2)?);
    for i in 0..inputs {
        // PDFium reads Size as integers (GetIntegerAt); a missing entry is 0, which fails.
        let size = sizes.get(i).copied().unwrap_or(0.0);
        let size = whole(size)?;
        if size == 0 {
            return None;
        }
        total = total.checked_mul(size)?;
        grid.push(size);
        let at = i.checked_mul(2)?;
        if let Some(e) = &encode_given {
            encode.push(e.get(at).copied().unwrap_or(0.0));
            encode.push(e.get(at.checked_add(1)?).copied().unwrap_or(0.0));
        } else {
            encode.push(0.0);
            encode.push(if size == 1 { 1.0 } else { f32_from(size.saturating_sub(1)) });
        }
    }
    let bytes = usize::try_from(total.div_ceil(8)).ok()?;
    if bytes == 0 {
        return None;
    }
    let data = source.data(node)?;
    if bytes > data.len() {
        return None;
    }
    let decode_given = source.numbers(node, b"Decode");
    let mut decode = Vec::with_capacity(outputs.checked_mul(2)?);
    for i in 0..outputs {
        let at = i.checked_mul(2)?;
        let pair = match &decode_given {
            Some(d) => [at, at.checked_add(1)?].map(|j| d.get(j).copied().unwrap_or(0.0)),
            None => [at, at.checked_add(1)?].map(|j| range.get(j).copied().unwrap_or(0.0)),
        };
        decode.extend(pair);
    }
    // Per output: a sample, and one more per input.
    let cost = u64::try_from(outputs.checked_mul(inputs.checked_add(1)?)?).ok()?;
    Some((Kind::Sampled(Sampled { sizes: grid, encode, decode, bits, data }), outputs, cost))
}

/// A Size entry as `PDFium`'s `GetIntegerAt` reads a number: truncated toward zero; negative
/// or past 32 bits is no size.
fn whole(v: f32) -> Option<u32> {
    if !v.is_finite() || v < 0.0 || v >= 4_294_967_296.0 {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a finite value in 0..2^32: `as` truncates it toward zero, as C++'s cast does"
    )]
    let n = v as u32;
    Some(n)
}

/// A count as a float, as C++ converts it (rounded to the nearest float).
fn f32_from(n: u32) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "C++'s integer-to-float conversion, which rounds to nearest, copied"
    )]
    let f = n as f32;
    f
}

impl Sampled {
    /// `CPDF_SampledFunc::v_Call`: per output, the sample at each input's encoded index, plus
    /// for each input the step to the next sample along it times the fraction past the index
    /// (one dimension at a time, as `PDFium` does, not a multilinear blend).
    fn eval(
        &self,
        inputs: &[f32],
        domain: &[f32],
        outputs: usize,
        out: &mut [f32; MAX_COMPONENTS],
    ) -> Option<()> {
        let mut encoded = [0f32; MAX_COMPONENTS];
        let mut index = [0u32; MAX_COMPONENTS];
        let mut block = [0u32; MAX_COMPONENTS];
        let mut pos = 0u32;
        for (i, &x) in inputs.iter().enumerate() {
            let size = *self.sizes.get(i)?;
            let size_before = i.checked_sub(1).and_then(|p| self.sizes.get(p)).copied();
            let stride = match (i.checked_sub(1), size_before) {
                (Some(p), Some(before)) => block.get(p)?.wrapping_mul(before),
                _ => 1,
            };
            *block.get_mut(i)? = stride;
            let at = i.checked_mul(2)?;
            let (d0, d1) = (*domain.get(at)?, *domain.get(at.checked_add(1)?)?);
            let (e0, e1) = (*self.encode.get(at)?, *self.encode.get(at.checked_add(1)?)?);
            let e = interpolate(x, d0, d1, e0, e1);
            *encoded.get_mut(i)? = e;
            let ix = cvt_u32(e).min(size.saturating_sub(1));
            *index.get_mut(i)? = ix;
            pos = pos.wrapping_add(ix.wrapping_mul(stride));
        }
        let per_point = u64::try_from(outputs).ok()?.checked_mul(u64::from(self.bits))?;
        let base = u64::from(pos).checked_mul(per_point)?;
        // bits is 1 to 32 (checked when built): the shift is 0 to 31.
        let sample_max = u32::MAX.checked_shr(32u32.saturating_sub(self.bits)).unwrap_or(0);
        for (o, slot) in out.iter_mut().enumerate().take(outputs) {
            let o64 = u64::try_from(o).ok()?;
            let sample = self.bits_at(base.checked_add(o64.checked_mul(u64::from(self.bits))?)?);
            let mut value = f32_from(sample);
            for (i, &e) in encoded.iter().enumerate().take(inputs.len()) {
                let (ix, size) = (*index.get(i)?, *self.sizes.get(i)?);
                if ix == size.saturating_sub(1) {
                    // PDFium's own rule: a one-sample dimension scales the sample.
                    if ix == 0 {
                        value = e * f32_from(sample);
                    }
                } else {
                    let next = u64::from(block.get(i)?.wrapping_add(pos));
                    let at = next
                        .checked_mul(u64::try_from(outputs).ok()?)?
                        .checked_add(o64)?
                        .checked_mul(u64::from(self.bits))?;
                    let sample2 = f32_from(self.bits_at(at));
                    value += (e - f32_from(ix)) * (sample2 - f32_from(sample));
                }
            }
            let at = o.checked_mul(2)?;
            let (d0, d1) = (*self.decode.get(at)?, *self.decode.get(at.checked_add(1)?)?);
            *slot = interpolate(value, 0.0, f32_from(sample_max), d0, d1);
        }
        Some(())
    }

    /// The `bits`-bit sample starting at bit `at` (most significant bit first), or 0 past the
    /// data (`CFX_BitStream::GetBits`).
    fn bits_at(&self, at: u64) -> u32 {
        let mut value = 0u64;
        for k in 0..u64::from(self.bits) {
            let Some(bit) = at.checked_add(k) else { return 0 };
            let Some(&byte) = usize::try_from(bit / 8).ok().and_then(|b| self.data.get(b)) else {
                return 0;
            };
            // The bit's place in its byte, most significant first: 7 down to 0.
            let shift = 7u32.wrapping_sub(u32::try_from(bit % 8).unwrap_or(0));
            value = value << 1 | u64::from(byte.checked_shr(shift).unwrap_or(0) & 1);
        }
        u32::try_from(value).unwrap_or(0)
    }
}

/// C++'s `static_cast<uint32_t>(float)` as x86-64 compilers emit it: truncated to a 64-bit
/// integer, then its low 32 bits (a small negative value wraps to near 2^32; not a number, or
/// past 2^63, gives 0).
fn cvt_u32(v: f32) -> u32 {
    // Within ±2^63 only (not a number is outside too).
    if v.is_nan() || v.abs() >= 9.223_372e18 {
        return 0;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "within ±2^63: `as` truncates toward zero, as cvttss2si does; then the low 32 \
                  bits, as the C++ conversion keeps"
    )]
    let wide = v as i64;
    u32::try_from(wide & 0xffff_ffff).unwrap_or(0)
}

fn exponential<S: Source>(
    source: &mut S,
    node: &S::Node,
    inputs: usize,
    declared: usize,
) -> Option<(Kind, usize, u64)> {
    let n = source.number(node, b"N")?;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "PDFium keeps N as a float: f64 to f32 rounds to nearest"
    )]
    let n = n as f32;
    let c0 = source.numbers(node, b"C0");
    let c1 = source.numbers(node, b"C1");
    let mut per_input = declared;
    if per_input == 0 {
        per_input = c0.as_ref().map_or(0, Vec::len);
    }
    if per_input == 0 {
        per_input = 1;
    }
    if per_input > MAX_COMPONENTS {
        return None;
    }
    let pick = |given: &Option<Vec<f32>>, default: f32| -> Vec<f32> {
        (0..per_input)
            .map(|j| given.as_ref().map_or(default, |v| v.get(j).copied().unwrap_or(0.0)))
            .collect()
    };
    let (c0, c1) = (pick(&c0, 0.0), pick(&c1, 1.0));
    let outputs = per_input.checked_mul(inputs)?;
    let cost = u64::try_from(outputs).ok()?;
    Some((Kind::Exponential { c0, c1, n, per_input }, outputs, cost))
}

fn stitching<S: Source>(
    source: &mut S,
    node: &S::Node,
    inputs: usize,
    domain: &[f32],
    visiting: &mut Vec<S::Node>,
) -> Option<(Kind, usize, u64)> {
    if inputs != 1 {
        return None;
    }
    let subs = source.nodes(node, b"Functions")?;
    let bounds_given = source.numbers(node, b"Bounds")?;
    let encode = source.numbers(node, b"Encode")?;
    let count = subs.len();
    if count == 0 || bounds_given.len() < count.saturating_sub(1) {
        return None;
    }
    if encode.len() < count.checked_mul(2)? {
        return None;
    }
    let mut functions = Vec::with_capacity(count);
    let mut outputs = None;
    let mut cost = 0u64;
    for sub in &subs {
        if source.same(sub, node) {
            return None;
        }
        let f = Function::build_at(source, sub, visiting)?;
        if f.inputs != 1 || f.outputs == 0 {
            return None;
        }
        match outputs {
            Some(n) if n != f.outputs => return None,
            _ => outputs = Some(f.outputs),
        }
        // One sub-function runs an evaluation: the dearest bounds it.
        cost = cost.max(f.cost);
        functions.push(f);
    }
    let mut bounds = Vec::with_capacity(count.saturating_add(1));
    bounds.push(*domain.first()?);
    bounds.extend(bounds_given.iter().take(count.saturating_sub(1)));
    bounds.push(*domain.get(1)?);
    let encode = encode.get(..count.checked_mul(2)?)?.to_vec();
    // Finding the piece: a comparison per bound.
    let cost = cost.saturating_add(u64::try_from(count).ok()?);
    Some((Kind::Stitching { functions, bounds, encode }, outputs?, cost))
}

fn calculator<S: Source>(
    source: &mut S,
    node: &S::Node,
    outputs: usize,
) -> Option<(Kind, usize, u64)> {
    let data = source.data(node)?;
    let mut words = Words { data: &data, at: 0 };
    if words.next() != Some(b"{".as_slice()) {
        return None;
    }
    let mut size = 0u64;
    let program = Proc::parse(&mut words, 0, &mut size)?;
    Some((Kind::Calculator(program), outputs, size))
}

/// `CPDF_SimpleParser::GetWord` over a type 4 program: words separated by white space and
/// delimiters, comments skipped; a name, a string or an angle bracket as `PDFium` cuts them.
struct Words<'a> {
    data: &'a [u8],
    at: usize,
}

/// `PDFium`'s white space (`kPDFCharTypes` 'W'): NUL, tab, line feed, form feed, carriage
/// return, space, and bytes 0x80 and 0xFF.
fn is_white(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32 | 0x80 | 0xff)
}

/// `PDFium`'s delimiters (`kPDFCharTypes` 'D').
fn is_delimiter(c: u8) -> bool {
    matches!(c, b'%' | b'(' | b')' | b'/' | b'<' | b'>' | b'[' | b']' | b'{' | b'}')
}

impl<'a> Words<'a> {
    /// The next word; `None` at the end (where `PDFium` returns an empty word).
    fn next(&mut self) -> Option<&'a [u8]> {
        // White space and comments.
        let first = loop {
            let c = *self.data.get(self.at)?;
            self.at = self.at.saturating_add(1);
            if is_white(c) {
                continue;
            }
            if c != b'%' {
                break c;
            }
            loop {
                let c = *self.data.get(self.at)?;
                self.at = self.at.saturating_add(1);
                if c == b'\r' || c == b'\n' {
                    break;
                }
            }
        };
        let start = self.at.saturating_sub(1);
        let word = |end: usize| self.data.get(start..end);
        if !is_delimiter(first) {
            while self.data.get(self.at).is_some_and(|&c| !is_delimiter(c) && !is_white(c)) {
                self.at = self.at.saturating_add(1);
            }
            return word(self.at);
        }
        match first {
            b'/' => {
                // A name ends at white space or a delimiter; one running to the end of the data
                // is no word at all.
                loop {
                    let c = *self.data.get(self.at)?;
                    if is_white(c) || is_delimiter(c) {
                        return word(self.at);
                    }
                    self.at = self.at.saturating_add(1);
                }
            }
            b'<' => {
                let Some(&c) = self.data.get(self.at) else { return word(self.at) };
                self.at = self.at.saturating_add(1);
                if c != b'<' {
                    let mut c = c;
                    while self.at < self.data.len() && c != b'>' {
                        c = *self.data.get(self.at)?;
                        self.at = self.at.saturating_add(1);
                    }
                }
                word(self.at)
            }
            b'>' => {
                if self.data.get(self.at) == Some(&b'>') {
                    self.at = self.at.saturating_add(1);
                }
                word(self.at)
            }
            b'(' => {
                let mut level = 1u32;
                while level > 0 {
                    let Some(&c) = self.data.get(self.at) else { break };
                    self.at = self.at.saturating_add(1);
                    if c == b'(' {
                        level = level.saturating_add(1);
                    } else if c == b')' {
                        level = level.saturating_sub(1);
                    }
                }
                word(self.at)
            }
            _ => word(self.at),
        }
    }
}

/// A type 4 operator (`PDF_PSOP`), grouped by what it works on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Binary(Binary),
    Unary(Unary),
    Compare(Compare),
    Logic(Logic),
    Stack(Stack),
    If,
    IfElse,
}

/// Two operands, one result.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Idiv,
    Mod,
    Atan,
    Exp,
}

/// One operand, one result.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Unary {
    Neg,
    Abs,
    Ceiling,
    Floor,
    Round,
    Truncate,
    Sqrt,
    Sin,
    Cos,
    Ln,
    Log,
    Cvi,
    Cvr,
}

/// Two operands compared: 1 or 0.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Compare {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
}

/// Integer logic and the boolean constants.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Logic {
    And,
    Or,
    Xor,
    Not,
    Bitshift,
    True,
    False,
}

/// Rearranging the stack.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stack {
    Pop,
    Exch,
    Dup,
    Copy,
    Index,
    Roll,
}

/// The operator a word names, as `PDFium`'s `kPsOpNames`.
fn operator(word: &[u8]) -> Option<Op> {
    Some(match word {
        b"abs" => Op::Unary(Unary::Abs),
        b"add" => Op::Binary(Binary::Add),
        b"and" => Op::Logic(Logic::And),
        b"atan" => Op::Binary(Binary::Atan),
        b"bitshift" => Op::Logic(Logic::Bitshift),
        b"ceiling" => Op::Unary(Unary::Ceiling),
        b"copy" => Op::Stack(Stack::Copy),
        b"cos" => Op::Unary(Unary::Cos),
        b"cvi" => Op::Unary(Unary::Cvi),
        b"cvr" => Op::Unary(Unary::Cvr),
        b"div" => Op::Binary(Binary::Div),
        b"dup" => Op::Stack(Stack::Dup),
        b"eq" => Op::Compare(Compare::Eq),
        b"exch" => Op::Stack(Stack::Exch),
        b"exp" => Op::Binary(Binary::Exp),
        b"false" => Op::Logic(Logic::False),
        b"floor" => Op::Unary(Unary::Floor),
        b"ge" => Op::Compare(Compare::Ge),
        b"gt" => Op::Compare(Compare::Gt),
        b"idiv" => Op::Binary(Binary::Idiv),
        b"if" => Op::If,
        b"ifelse" => Op::IfElse,
        b"index" => Op::Stack(Stack::Index),
        b"le" => Op::Compare(Compare::Le),
        b"ln" => Op::Unary(Unary::Ln),
        b"log" => Op::Unary(Unary::Log),
        b"lt" => Op::Compare(Compare::Lt),
        b"mod" => Op::Binary(Binary::Mod),
        b"mul" => Op::Binary(Binary::Mul),
        b"ne" => Op::Compare(Compare::Ne),
        b"neg" => Op::Unary(Unary::Neg),
        b"not" => Op::Logic(Logic::Not),
        b"or" => Op::Logic(Logic::Or),
        b"pop" => Op::Stack(Stack::Pop),
        b"roll" => Op::Stack(Stack::Roll),
        b"round" => Op::Unary(Unary::Round),
        b"sin" => Op::Unary(Unary::Sin),
        b"sqrt" => Op::Unary(Unary::Sqrt),
        b"sub" => Op::Binary(Binary::Sub),
        b"true" => Op::Logic(Logic::True),
        b"truncate" => Op::Unary(Unary::Truncate),
        b"xor" => Op::Logic(Logic::Xor),
        _ => return None,
    })
}

/// An entry of a procedure.
#[derive(Debug, Clone, PartialEq)]
enum Item {
    Op(Op),
    Const(f32),
    Proc(Proc),
}

/// A procedure: `{ ... }` (`CPDF_PSProc`).
#[derive(Debug, Clone, PartialEq, Default)]
struct Proc {
    items: Vec<Item>,
}

impl Proc {
    /// The procedure from after its `{` to its `}`; `size` counts every item parsed (an
    /// evaluation runs each at most once). `None` where `PDFium`'s parse fails: the data ends
    /// first, or procedures nest past [`MAX_PROC_DEPTH`].
    fn parse(words: &mut Words<'_>, depth: usize, size: &mut u64) -> Option<Self> {
        if depth > MAX_PROC_DEPTH {
            return None;
        }
        let mut items = Vec::new();
        loop {
            let word = words.next()?;
            *size = size.saturating_add(1);
            match word {
                b"}" => return Some(Self { items }),
                b"{" => items.push(Item::Proc(Self::parse(words, depth.saturating_add(1), size)?)),
                other => items.push(match operator(other) {
                    Some(op) => Item::Op(op),
                    None => Item::Const(string_to_float(other)),
                }),
            }
        }
    }

    /// `CPDF_PSProc::Execute`: constants pushed, operators done; a procedure runs only through
    /// the `if` or `ifelse` after it. A misplaced `if` or `ifelse` ends this procedure.
    fn execute(&self, engine: &mut Engine, depth: usize) {
        if depth > MAX_PROC_DEPTH {
            return;
        }
        let before = |i: usize, back: usize| i.checked_sub(back).and_then(|j| self.items.get(j));
        for (i, item) in self.items.iter().enumerate() {
            match item {
                Item::Proc(_) => {}
                Item::Const(v) => engine.push(*v),
                Item::Op(Op::If) => {
                    let Some(Item::Proc(body)) = before(i, 1) else { return };
                    if engine.pop_int() != 0 {
                        body.execute(engine, depth.saturating_add(1));
                    }
                }
                Item::Op(Op::IfElse) => {
                    let (Some(Item::Proc(yes)), Some(Item::Proc(no))) =
                        (before(i, 2), before(i, 1))
                    else {
                        return;
                    };
                    let body = if engine.pop_int() != 0 { yes } else { no };
                    body.execute(engine, depth.saturating_add(1));
                }
                Item::Op(op) => engine.operate(*op),
            }
        }
    }
}

/// `StringToFloat` as `PDFium` has it: leading spaces and signs skipped (a minus sign just
/// before the number kept), then the longest number at the start (`fast_float`'s general
/// format, which also reads `inf`, `infinity` and `nan`); 0 when there is none.
fn string_to_float(word: &[u8]) -> f32 {
    let mut start = 0usize;
    while word.get(start).is_some_and(|c| matches!(c, b' ' | b'+' | b'-')) {
        start = start.saturating_add(1);
    }
    if start > 0 && word.get(start.saturating_sub(1)) == Some(&b'-') {
        start = start.saturating_sub(1);
    }
    let rest = word.get(start..).unwrap_or_default();
    let (negative, body) = match rest.split_first() {
        Some((b'-', body)) => (true, body),
        _ => (false, rest),
    };
    let lower: Vec<u8> = body.iter().take(8).map(u8::to_ascii_lowercase).collect();
    let special = if lower.starts_with(b"infinity") || lower.starts_with(b"inf") {
        Some(f32::INFINITY)
    } else if lower.starts_with(b"nan") {
        Some(f32::NAN)
    } else {
        None
    };
    if let Some(v) = special {
        return if negative { -v } else { v };
    }
    // digits, then an optional point and digits (at least one digit in all), then an exponent
    // that counts only if it has digits.
    let digits = |from: usize| {
        let mut end = from;
        while body.get(end).is_some_and(u8::is_ascii_digit) {
            end = end.saturating_add(1);
        }
        end
    };
    let int_end = digits(0);
    let mut end = int_end;
    let mut any = int_end > 0;
    if body.get(end) == Some(&b'.') {
        let frac_end = digits(end.saturating_add(1));
        any = any || frac_end > end.saturating_add(1);
        end = frac_end;
    }
    if !any {
        return 0.0;
    }
    if matches!(body.get(end), Some(b'e' | b'E')) {
        let mut at = end.saturating_add(1);
        if matches!(body.get(at), Some(b'+' | b'-')) {
            at = at.saturating_add(1);
        }
        let exp_end = digits(at);
        if exp_end > at {
            end = exp_end;
        }
    }
    let text = std::str::from_utf8(body.get(..end).unwrap_or_default()).unwrap_or("0");
    // A number too large for a float is infinity (fast_float's out-of-range result, kept).
    let v: f32 = text.parse().unwrap_or(0.0);
    if negative { -v } else { v }
}

/// The operand stack of a type 4 program (`CPDF_PSEngine`).
struct Engine {
    stack: [f32; STACK],
    count: usize,
}

impl Default for Engine {
    fn default() -> Self {
        Self { stack: [0.0; STACK], count: 0 }
    }
}

impl Engine {
    /// Pushes `v`; on a full stack, nothing (as `PDFium`).
    fn push(&mut self, v: f32) {
        if let Some(slot) = self.stack.get_mut(self.count) {
            *slot = v;
            self.count = self.count.saturating_add(1);
        }
    }

    /// The top value, removed; 0 from an empty stack.
    fn pop(&mut self) -> f32 {
        match self.count.checked_sub(1) {
            Some(top) => {
                self.count = top;
                self.stack.get(top).copied().unwrap_or(0.0)
            }
            None => 0.0,
        }
    }

    /// The top value as an integer: `saturated_cast<int>` (truncated; not a number is 0).
    fn pop_int(&mut self) -> i32 {
        saturate(self.pop())
    }

    fn push_int(&mut self, v: i32) {
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "C++ pushes an int where a float is wanted: rounded to the nearest float"
        )]
        self.push(v as f32);
    }

    fn push_bool(&mut self, b: bool) {
        self.push(if b { 1.0 } else { 0.0 });
    }

    /// `CPDF_PSEngine::DoOperator`, by group.
    fn operate(&mut self, op: Op) {
        match op {
            Op::Binary(b) => self.binary(b),
            Op::Unary(u) => {
                let a = self.pop();
                self.unary(u, a);
            }
            Op::Compare(c) => {
                let (b, a) = (self.pop(), self.pop());
                self.push_bool(compare(c, a, b));
            }
            Op::Logic(l) => self.logic(l),
            Op::Stack(s) => self.rearrange(s),
            // Run by the procedure, which holds the bodies.
            Op::If | Op::IfElse => {}
        }
    }

    fn binary(&mut self, op: Binary) {
        match op {
            Binary::Idiv | Binary::Mod => {
                let (b, a) = (self.pop_int(), self.pop_int());
                // FX_SAFE_INT32: a zero divisor, or i32::MIN / -1, gives 0.
                let v = if op == Binary::Idiv { a.checked_div(b) } else { a.checked_rem(b) };
                self.push_int(v.unwrap_or(0));
            }
            Binary::Add | Binary::Sub | Binary::Mul | Binary::Div | Binary::Atan | Binary::Exp => {
                let (b, a) = (self.pop(), self.pop());
                let v = match op {
                    Binary::Add => a + b,
                    Binary::Sub => a - b,
                    Binary::Mul => a * b,
                    Binary::Div if b == 0.0 => 0.0,
                    Binary::Div => a / b,
                    Binary::Exp => a.powf(b),
                    Binary::Atan | Binary::Idiv | Binary::Mod => atan_degrees(a, b),
                };
                self.push(v);
            }
        }
    }

    fn unary(&mut self, op: Unary, a: f32) {
        let radians = |a: f32| a * std::f32::consts::PI / 180.0;
        match op {
            Unary::Truncate | Unary::Cvi => self.push_int(saturate(a)),
            Unary::Neg => self.push(-a),
            Unary::Abs => self.push(a.abs()),
            Unary::Ceiling => self.push(a.ceil()),
            Unary::Floor => self.push(a.floor()),
            Unary::Round => self.push(round_half_up(a)),
            Unary::Sqrt => self.push(a.sqrt()),
            Unary::Sin => self.push(radians(a).sin()),
            Unary::Cos => self.push(radians(a).cos()),
            Unary::Ln => self.push(a.ln()),
            Unary::Log => self.push(a.log10()),
            // Already a real: popped and pushed back unchanged.
            Unary::Cvr => self.push(a),
        }
    }

    fn logic(&mut self, op: Logic) {
        match op {
            Logic::True => self.push(1.0),
            Logic::False => self.push(0.0),
            Logic::Not => {
                let a = self.pop_int();
                self.push_bool(a == 0);
            }
            Logic::Bitshift => {
                let shift = self.pop_int();
                let value = self.pop_int();
                self.push_int(bitshift(value, shift));
            }
            Logic::And | Logic::Or | Logic::Xor => {
                let (a, b) = (self.pop_int(), self.pop_int());
                self.push_int(match op {
                    Logic::And => a & b,
                    Logic::Or => a | b,
                    Logic::Xor | Logic::Not | Logic::Bitshift | Logic::True | Logic::False => a ^ b,
                });
            }
        }
    }

    fn rearrange(&mut self, op: Stack) {
        match op {
            Stack::Pop => {
                self.pop();
            }
            Stack::Exch => {
                let (b, a) = (self.pop(), self.pop());
                self.push(b);
                self.push(a);
            }
            Stack::Dup => {
                let a = self.pop();
                self.push(a);
                self.push(a);
            }
            Stack::Copy => {
                let Ok(n) = usize::try_from(self.pop_int()) else { return };
                if n > self.count || self.count.saturating_add(n) > STACK {
                    return;
                }
                for i in 0..n {
                    let from = self.count.saturating_add(i).saturating_sub(n);
                    let v = self.stack.get(from).copied().unwrap_or(0.0);
                    if let Some(slot) = self.stack.get_mut(self.count.saturating_add(i)) {
                        *slot = v;
                    }
                }
                self.count = self.count.saturating_add(n);
            }
            Stack::Index => {
                let Ok(n) = usize::try_from(self.pop_int()) else { return };
                if n >= self.count {
                    return;
                }
                let v = self.stack.get(self.count.saturating_sub(n).saturating_sub(1)).copied();
                self.push(v.unwrap_or(0.0));
            }
            Stack::Roll => {
                let j = self.pop_int();
                let n = self.pop_int();
                self.roll(n, j);
            }
        }
    }

    /// `n j roll`: the top `n` values rotated by `j` (positive towards the top), as `PDFium`
    /// does it: `j` reduced modulo `n` to zero or below, then a left rotation by `-j`.
    fn roll(&mut self, n: i32, j: i32) {
        if j == 0 || n == 0 || self.count == 0 {
            return;
        }
        let Ok(count) = usize::try_from(n) else { return };
        if count > self.count {
            return;
        }
        let mut j = j.checked_rem(n).unwrap_or(0);
        if j > 0 {
            j = j.saturating_sub(n);
        }
        let left = usize::try_from(j.checked_neg().unwrap_or(0)).unwrap_or(0);
        let start = self.count.saturating_sub(count);
        if let Some(window) = self.stack.get_mut(start..self.count)
            && left < window.len()
        {
            window.rotate_left(left);
        }
    }
}

/// A comparison, exactly: the program means equality of floats, as `PDFium` computes it.
#[expect(clippy::float_cmp, reason = "PostScript's eq and ne compare exactly, as PDFium does")]
fn compare(op: Compare, a: f32, b: f32) -> bool {
    match op {
        Compare::Eq => a == b,
        Compare::Ne => a != b,
        Compare::Gt => a > b,
        Compare::Ge => a >= b,
        Compare::Lt => a < b,
        Compare::Le => a <= b,
    }
}

/// `num den atan`: the angle in degrees, 0 to 360. `PDFium` computes it in double
/// (`atan2(float, float) * 180.0 / pi`) and stores a float.
fn atan_degrees(num: f32, den: f32) -> f32 {
    let mut d = f64::from(num).atan2(f64::from(den)) * 180.0 / f64::from(std::f32::consts::PI);
    if d < 0.0 {
        d += 360.0;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the double result stored into a float, as C++ does"
    )]
    let f = d as f32;
    f
}

/// `value shift bitshift` in `FX_SAFE_INT32`: left for a positive shift, right otherwise; an
/// overflowing result or a shift of 32 or more gives 0.
fn bitshift(value: i32, shift: i32) -> i32 {
    if shift > 0 {
        u32::try_from(shift)
            .ok()
            .filter(|&s| s < 32)
            .and_then(|s| value.checked_mul(1i32.checked_shl(s)?))
            .unwrap_or(0)
    } else {
        shift
            .checked_neg()
            .and_then(|s| u32::try_from(s).ok())
            .filter(|&s| s < 32)
            .map_or(0, |s| value >> s)
    }
}

/// `saturated_cast<int>(float)`: truncated toward zero, clamped to the `i32` range; not a
/// number is 0.
fn saturate(v: f32) -> i32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "float-to-int `as` truncates, saturates and maps NaN to 0: saturated_cast's rule"
    )]
    let i = v as i32;
    i
}

/// `RoundHalfUp`: the nearest integer, halves up (-5.5 is -5); not a number is 0, and past the
/// largest float less a half, the largest float.
fn round_half_up(v: f32) -> f32 {
    if v.is_nan() {
        return 0.0;
    }
    if v > f32::MAX - 0.5 {
        return f32::MAX;
    }
    (v + 0.5).floor()
}
