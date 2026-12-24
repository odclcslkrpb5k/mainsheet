//! PDF objects (ISO 32000-2 §7.3).

use std::fmt;

/// An indirect reference: object number and generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ref {
    pub num: u32,
    pub generation: u16,
}

impl fmt::Display for Ref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} R", self.num, self.generation)
    }
}

/// A name, with `#xx` escapes already decoded, without its slash.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(pub Vec<u8>);

impl Name {
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// A dictionary. Keys keep their file order; when a key appears twice the later value wins, as
/// in other readers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Dict(pub Vec<(Name, Object)>);

impl Dict {
    /// The value for `key` (without its slash).
    #[must_use]
    pub fn get(&self, key: &[u8]) -> Option<&Object> {
        self.0.iter().rev().find(|(k, _)| k.0 == key).map(|(_, v)| v)
    }

    /// The value for `key` if it is a name, as bytes.
    #[must_use]
    pub fn name(&self, key: &[u8]) -> Option<&[u8]> {
        match self.get(key) {
            Some(Object::Name(n)) => Some(n.as_bytes()),
            _ => None,
        }
    }

    /// The value for `key` if it is an integer (a whole real counts too).
    #[must_use]
    pub fn int(&self, key: &[u8]) -> Option<i64> {
        self.get(key).and_then(Object::as_int)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A stream: its dictionary and where its (still encoded) data lies in the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    pub dict: Dict,
    /// Offset of the first data byte in the file.
    pub start: usize,
    /// Length of the encoded data.
    pub len: usize,
    /// The object it is, in a file whose streams may be encrypted, each by its number; `None` for
    /// data that stands by itself.
    pub id: Option<Ref>,
}

/// A PDF object.
#[derive(Debug, Clone, PartialEq)]
pub enum Object {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    /// A literal or hex string, as bytes.
    String(Vec<u8>),
    Name(Name),
    Array(Vec<Object>),
    Dict(Dict),
    Stream(Stream),
    Ref(Ref),
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "accessors: every variant but the one asked for answers None"
)]
impl Object {
    /// An integer, or a real with no fractional part within ±2^53.
    #[must_use]
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(*i),
            Self::Real(r) => whole_real(*r),
            _ => None,
        }
    }

    /// A number as `f64` (integers beyond 2^53 round, as in every reader).
    #[must_use]
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Int(i) => Some(int_to_real(*i)),
            Self::Real(r) if r.is_finite() => Some(*r),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_dict(&self) -> Option<&Dict> {
        match self {
            Self::Dict(d) => Some(d),
            Self::Stream(s) => Some(&s.dict),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_array(&self) -> Option<&[Object]> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_name(&self) -> Option<&[u8]> {
        match self {
            Self::Name(n) => Some(n.as_bytes()),
            _ => None,
        }
    }

    /// A string's bytes, literal or hex.
    #[must_use]
    pub fn as_string(&self) -> Option<&[u8]> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }
}

/// `r` as an integer if it is whole and within ±2^53, where every integer is exact.
#[must_use]
pub fn whole_real(r: f64) -> Option<i64> {
    // 2^53: beyond it f64 cannot hold every integer, so a "whole" real may not be the integer
    // its text said.
    const EXACT: f64 = 9_007_199_254_740_992.0;
    if r.is_finite() && r.fract() == 0.0 && r.abs() <= EXACT {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "whole and within ±2^53, checked above: the conversion is exact"
        )]
        Some(r as i64)
    } else {
        None
    }
}

/// `i` as a real, rounding beyond 2^53 as every PDF reader does.
#[must_use]
pub fn int_to_real(i: i64) -> f64 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "PDF numbers are reals; integers beyond 2^53 round, as in every reader"
    )]
    let r = i as f64;
    r
}
