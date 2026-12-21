//! PDF functions evaluated as `PDFium` evaluates them: the colour probe's functions (whose colours
//! `PDFium` drew, M5 stage 3, 2026-12-21), each type 4 operator, and the refusals.
#![expect(
    clippy::indexing_slicing,
    clippy::expect_used,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a test over inputs it builds itself: an index or unwrap that fails is a test failure"
)]

use mainsheet_color::function::{Function, MAX_COMPONENTS, Source};

/// A value in a test dictionary.
#[derive(Clone)]
enum Value {
    Int(i64),
    Nums(Vec<f32>),
    Nodes(Vec<usize>),
}

/// A dictionary (and a stream's data), in an arena; a node is its index.
#[derive(Clone, Default)]
struct Dict {
    entries: Vec<(&'static str, Value)>,
    data: Option<Vec<u8>>,
}

#[derive(Default)]
struct Arena(Vec<Dict>);

impl Arena {
    fn add(&mut self, entries: Vec<(&'static str, Value)>, data: Option<&[u8]>) -> usize {
        self.0.push(Dict { entries, data: data.map(<[u8]>::to_vec) });
        self.0.len() - 1
    }

    fn get(&self, node: usize, key: &[u8]) -> Option<&Value> {
        self.0[node].entries.iter().find(|(k, _)| k.as_bytes() == key).map(|(_, v)| v)
    }
}

impl Source for Arena {
    type Node = usize;
    fn int(&mut self, node: &usize, key: &[u8]) -> Option<i64> {
        match self.get(*node, key)? {
            Value::Int(i) => Some(*i),
            Value::Nums(_) | Value::Nodes(_) => None,
        }
    }
    fn number(&mut self, node: &usize, key: &[u8]) -> Option<f64> {
        match self.get(*node, key)? {
            Value::Int(i) => Some(f64::from(i32::try_from(*i).ok()?)),
            Value::Nums(_) | Value::Nodes(_) => None,
        }
    }
    fn numbers(&mut self, node: &usize, key: &[u8]) -> Option<Vec<f32>> {
        match self.get(*node, key)? {
            Value::Nums(v) => Some(v.clone()),
            Value::Int(_) | Value::Nodes(_) => None,
        }
    }
    fn nodes(&mut self, node: &usize, key: &[u8]) -> Option<Vec<usize>> {
        match self.get(*node, key)? {
            Value::Nodes(v) => Some(v.clone()),
            Value::Int(_) | Value::Nums(_) => None,
        }
    }
    fn data(&mut self, node: &usize) -> Option<Vec<u8>> {
        self.0[*node].data.clone()
    }
    fn same(&mut self, a: &usize, b: &usize) -> bool {
        a == b
    }
}

fn nums(v: &[f32]) -> Value {
    Value::Nums(v.to_vec())
}

/// The outputs of `f` at `input`, as bytes (`round(v · 255)`), the first `n`.
fn bytes(f: &Function, input: &[f32], n: usize) -> Vec<u8> {
    let out = f.eval(input).expect("evaluates");
    out[..n].iter().map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8).collect()
}

/// A type 4 function of `inputs` inputs (each in 0..1, or as given) and `outputs` outputs over
/// a wide range, with `program`.
fn calculator(arena: &mut Arena, inputs: usize, outputs: usize, program: &str) -> usize {
    let domain: Vec<f32> = (0..inputs).flat_map(|_| [-1000.0, 1000.0]).collect();
    let range: Vec<f32> = (0..outputs).flat_map(|_| [-1e9, 1e9]).collect();
    arena.add(
        vec![("FunctionType", Value::Int(4)), ("Domain", nums(&domain)), ("Range", nums(&range))],
        Some(program.as_bytes()),
    )
}

fn run(program: &str, inputs: &[f32], outputs: usize) -> Vec<f32> {
    let mut arena = Arena::default();
    let node = calculator(&mut arena, inputs.len(), outputs, program);
    let f = Function::build(&mut arena, &node).expect("a program");
    f.eval(inputs).expect("evaluates")[..outputs].to_vec()
}

#[test]
fn the_probe_functions_give_what_pdfium_drew() {
    let mut a = Arena::default();
    // Type 2, N 2, into RGB: at 0.5, 1 - 0.25 · 0.8 = 0.8 and so on (PDFium drew 204 217 242).
    let f2 = a.add(
        vec![
            ("FunctionType", Value::Int(2)),
            ("Domain", nums(&[0.0, 1.0])),
            ("C0", nums(&[1.0, 1.0, 1.0])),
            ("C1", nums(&[0.2, 0.4, 0.8])),
            ("N", Value::Int(2)),
        ],
        None,
    );
    let f = Function::build(&mut a, &f2).unwrap();
    assert_eq!(bytes(&f, &[0.5], 3), [204, 217, 242]);
    // Type 0: four RGB samples (white, red, green, blue), 8 bits. 0.5 lies halfway between red
    // and green (PDFium 128 128 0); 0.8 is 60% green, 40% blue (0 153 102).
    let samples = [255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255];
    let f0 = a.add(
        vec![
            ("FunctionType", Value::Int(0)),
            ("Domain", nums(&[0.0, 1.0])),
            ("Range", nums(&[0.0, 1.0, 0.0, 1.0, 0.0, 1.0])),
            ("Size", nums(&[4.0])),
            ("BitsPerSample", Value::Int(8)),
        ],
        Some(&samples),
    );
    let f = Function::build(&mut a, &f0).unwrap();
    assert_eq!(bytes(&f, &[0.5], 3), [128, 128, 0]);
    assert_eq!(bytes(&f, &[0.8], 3), [0, 153, 102]);
    assert_eq!(bytes(&f, &[1.0], 3), [0, 0, 255]);
    // Type 3 stitching two copies of a type 2 into CMYK, each half encoded to 0..1: 0.25 and
    // 0.75 both evaluate the piece at 0.5 (PDFium drew the same colour for both).
    let cmyk = a.add(
        vec![
            ("FunctionType", Value::Int(2)),
            ("Domain", nums(&[0.0, 1.0])),
            ("C0", nums(&[0.0, 0.0, 0.0, 0.0])),
            ("C1", nums(&[0.0, 0.5, 1.0, 0.0])),
            ("N", Value::Int(1)),
        ],
        None,
    );
    let f3 = a.add(
        vec![
            ("FunctionType", Value::Int(3)),
            ("Domain", nums(&[0.0, 1.0])),
            ("Functions", Value::Nodes(vec![cmyk, cmyk])),
            ("Bounds", nums(&[0.5])),
            ("Encode", nums(&[0.0, 1.0, 0.0, 1.0])),
        ],
        None,
    );
    let f = Function::build(&mut a, &f3).unwrap();
    let half = f.eval(&[0.25]).unwrap();
    assert_eq!(&half[..4], &[0.0, 0.25, 0.5, 0.0]);
    assert_eq!(f.eval(&[0.75]).unwrap()[..4], half[..4]);
    // Type 4, three inputs into CMYK: { 0.5 mul 0 } halves the third and adds no black.
    assert_eq!(run("{ 0.5 mul 0 }", &[0.2, 0.4, 0.6], 4), [0.2, 0.4, 0.3, 0.0]);
}

#[test]
fn every_operator_does_what_postscript_says() {
    let cases: &[(&str, &[f32], &[f32])] = &[
        ("{ add }", &[2.0, 3.0], &[5.0]),
        ("{ sub }", &[2.0, 3.0], &[-1.0]),
        ("{ mul }", &[2.0, 3.0], &[6.0]),
        ("{ div }", &[3.0, 2.0], &[1.5]),
        ("{ div }", &[3.0, 0.0], &[0.0]),
        ("{ idiv }", &[7.0, 2.0], &[3.0]),
        ("{ idiv }", &[-7.0, 2.0], &[-3.0]),
        ("{ idiv }", &[7.0, 0.0], &[0.0]),
        ("{ mod }", &[-7.0, 3.0], &[-1.0]),
        ("{ neg }", &[2.0], &[-2.0]),
        ("{ abs }", &[-2.5], &[2.5]),
        ("{ ceiling }", &[-2.5], &[-2.0]),
        ("{ floor }", &[-2.5], &[-3.0]),
        ("{ round }", &[-5.5], &[-5.0]),
        ("{ round }", &[2.5], &[3.0]),
        ("{ truncate }", &[-2.7], &[-2.0]),
        ("{ cvi }", &[2.7], &[2.0]),
        ("{ cvr }", &[2.7], &[2.7]),
        ("{ sqrt }", &[9.0], &[3.0]),
        ("{ exp }", &[2.0, 10.0], &[1024.0]),
        ("{ log }", &[1000.0], &[3.0]),
        ("{ 1 -1 atan }", &[0.0], &[0.0, 135.0]),
        ("{ 0 -1 atan }", &[0.0], &[0.0, 180.0]),
        ("{ -1 0 atan }", &[0.0], &[0.0, 270.0]),
        ("{ 90 sin }", &[0.0], &[0.0, 1.0]),
        ("{ eq }", &[2.0, 2.0], &[1.0]),
        ("{ ne }", &[2.0, 2.0], &[0.0]),
        ("{ gt }", &[3.0, 2.0], &[1.0]),
        ("{ ge }", &[2.0, 2.0], &[1.0]),
        ("{ lt }", &[3.0, 2.0], &[0.0]),
        ("{ le }", &[2.0, 3.0], &[1.0]),
        ("{ and }", &[12.0, 10.0], &[8.0]),
        ("{ or }", &[12.0, 10.0], &[14.0]),
        ("{ xor }", &[12.0, 10.0], &[6.0]),
        ("{ not }", &[0.0], &[1.0]),
        ("{ bitshift }", &[1.0, 4.0], &[16.0]),
        ("{ bitshift }", &[16.0, -2.0], &[4.0]),
        ("{ bitshift }", &[1.0, 40.0], &[0.0]),
        ("{ true false }", &[0.0], &[0.0, 1.0, 0.0]),
        ("{ pop }", &[1.0, 2.0], &[1.0]),
        ("{ exch }", &[1.0, 2.0], &[2.0, 1.0]),
        ("{ dup }", &[7.0], &[7.0, 7.0]),
        ("{ 2 copy }", &[1.0, 2.0], &[1.0, 2.0, 1.0, 2.0]),
        ("{ 1 index }", &[1.0, 2.0], &[1.0, 2.0, 1.0]),
        ("{ 3 1 roll }", &[1.0, 2.0, 3.0], &[3.0, 1.0, 2.0]),
        ("{ 3 -1 roll }", &[1.0, 2.0, 3.0], &[2.0, 3.0, 1.0]),
        ("{ 0.5 gt { 1 } { 2 } ifelse }", &[0.7], &[1.0]),
        ("{ 0.5 gt { 1 } { 2 } ifelse }", &[0.2], &[2.0]),
        ("{ dup 0.5 gt { pop 9 } if }", &[0.7], &[9.0]),
        ("{ dup 0.5 gt { pop 9 } if }", &[0.2], &[0.2]),
        // Comments, and numbers in PDFium's forms.
        ("{ % a comment\n 1.5e1 add }", &[1.0], &[16.0]),
        ("{ .5 add -.25 add }", &[1.0], &[1.25]),
    ];
    for (program, inputs, want) in cases {
        let got = run(program, inputs, want.len());
        let close = got.iter().zip(*want).all(|(g, w)| (g - w).abs() < 1e-4);
        assert!(close, "{program} on {inputs:?}: {got:?}, not {want:?}");
    }
}

#[test]
fn pdfium_refuses_what_it_refuses() {
    let mut a = Arena::default();
    // Type 4 needs a range.
    let no_range =
        a.add(vec![("FunctionType", Value::Int(4)), ("Domain", nums(&[0.0, 1.0]))], Some(b"{ }"));
    assert!(Function::build(&mut a, &no_range).is_none());
    // A program that is not braced, or never closes.
    for program in ["1 add", "{ 1 add", "{ { 1 } if"] {
        let node = calculator(&mut a, 1, 1, program);
        assert!(Function::build(&mut a, &node).is_none(), "{program}");
    }
    // Procedures nested past 128.
    let deep = format!("{{ {} {} }}", "{".repeat(129), "}".repeat(129));
    let node = calculator(&mut a, 1, 1, &deep);
    assert!(Function::build(&mut a, &node).is_none());
    let fine = format!("{{ {} {} }}", "{".repeat(127), "}".repeat(127));
    let node = calculator(&mut a, 1, 1, &fine);
    assert!(Function::build(&mut a, &node).is_some());
    // A stitching function that contains itself.
    let looped = a.add(vec![], None);
    a.0[looped] = Dict {
        entries: vec![
            ("FunctionType", Value::Int(3)),
            ("Domain", nums(&[0.0, 1.0])),
            ("Functions", Value::Nodes(vec![looped])),
            ("Bounds", nums(&[])),
            ("Encode", nums(&[0.0, 1.0])),
        ],
        data: None,
    };
    assert!(Function::build(&mut a, &looped).is_none());
    // An inverted domain builds, but evaluates to nothing, as PDFium's Call fails.
    let inverted = a.add(
        vec![("FunctionType", Value::Int(2)), ("Domain", nums(&[1.0, 0.0])), ("N", Value::Int(1))],
        None,
    );
    let f = Function::build(&mut a, &inverted).unwrap();
    assert!(f.eval(&[0.5]).is_none());
    // Too few values left on the stack.
    let node = calculator(&mut a, 1, 3, "{ pop }");
    assert!(Function::build(&mut a, &node).unwrap().eval(&[0.5]).is_none());
    // A wrong number of inputs.
    let node = calculator(&mut a, 2, 1, "{ add }");
    assert!(Function::build(&mut a, &node).unwrap().eval(&[0.5]).is_none());
}

#[test]
fn stitching_nests_to_a_bounded_depth() {
    let mut a = Arena::default();
    let mut inner = calculator(&mut a, 1, 1, "{ }");
    let mut depth = 1;
    let mut last_ok = true;
    while depth < 12 {
        inner = a.add(
            vec![
                ("FunctionType", Value::Int(3)),
                ("Domain", nums(&[0.0, 1.0])),
                ("Functions", Value::Nodes(vec![inner])),
                ("Bounds", nums(&[])),
                ("Encode", nums(&[0.0, 1.0])),
            ],
            None,
        );
        depth += 1;
        let ok = Function::build(&mut a, &inner).is_some();
        assert!(last_ok || !ok, "a deeper nest cannot build where a shallower one did not");
        last_ok = ok;
    }
    assert!(!last_ok, "twelve levels are past the limit");
}

#[test]
fn an_evaluation_costs_no_more_than_its_size() {
    // Every operator runs at most once: the cost of a program is its length, however it
    // branches; a long program costs proportionately, a short one little.
    let mut a = Arena::default();
    let short = calculator(&mut a, 1, 1, "{ 1 add }");
    let long_program = format!("{{ {} }}", "1 add ".repeat(10_000));
    let long = calculator(&mut a, 1, 1, &long_program);
    let short = Function::build(&mut a, &short).unwrap();
    let long = Function::build(&mut a, &long).unwrap();
    assert!(short.cost() < 10);
    assert!((20_000..=20_010).contains(&long.cost()), "{}", long.cost());
    assert!(long.eval(&[0.0]).is_some());
    const { assert!(MAX_COMPONENTS >= 32) };
}

#[test]
fn every_fuzz_seed_keeps_the_invariants() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/function");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        #[expect(clippy::disallowed_methods, reason = "a test reads its committed seeds")]
        let data = std::fs::read(&path).unwrap();
        mainsheet_color::exercise(&data).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        count += 1;
    }
    assert!(count >= 4, "only {count} seeds replayed from {}", dir.display());
}
