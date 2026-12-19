//! Colour spaces (ISO 32000-2 §8.6) as far as M2 goes: the device spaces, the CIE-based ones
//! drawn as their device equivalents, and Indexed over those. Everything else is recorded as a
//! feature and drawn approximately.

use mainsheet_pdf_syntax::Object;
use mainsheet_raster::Rgb;

use crate::features::{Feature, Features};

/// Deepest nesting of colour spaces (an Indexed base, an `ICCBased` alternate).
const MAX_DEPTH: usize = 4;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Space {
    Gray,
    Rgb,
    Cmyk,
    /// A palette over a device space: `hival + 1` colours of the base's components, a byte each.
    Indexed {
        base: Box<Space>,
        hival: u8,
        lookup: Vec<u8>,
    },
    Pattern,
    /// A space not drawn yet, with its number of components.
    Other(usize),
}

/// What parsing a colour space needs from the document.
pub(crate) trait Lookup {
    /// `object` with references followed.
    fn resolve(&mut self, object: &Object) -> Object;
    /// A stream's decoded data, or nothing.
    fn stream_bytes(&mut self, object: &Object) -> Vec<u8>;
    /// A named colour space from the resources.
    fn named(&mut self, name: &[u8]) -> Option<Object>;
}

impl Space {
    pub(crate) fn components(&self) -> usize {
        match self {
            Self::Gray | Self::Indexed { .. } => 1,
            Self::Rgb => 3,
            Self::Cmyk => 4,
            Self::Pattern => 0,
            Self::Other(n) => *n,
        }
    }

    /// The initial colour when the space is selected (§8.6.8).
    pub(crate) fn initial(&self) -> Vec<f64> {
        match self {
            Self::Gray | Self::Indexed { .. } => vec![0.0],
            Self::Rgb => vec![0.0; 3],
            Self::Cmyk => vec![0.0, 0.0, 0.0, 1.0],
            Self::Pattern => Vec::new(),
            Self::Other(n) => vec![1.0; *n],
        }
    }

    pub(crate) fn to_rgb(&self, comps: &[f64]) -> Rgb {
        let c = |i: usize| {
            comps.get(i).copied().filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 1.0)
        };
        match self {
            Self::Gray => {
                let g = byte(c(0));
                Rgb([g, g, g])
            }
            Self::Rgb => Rgb([byte(c(0)), byte(c(1)), byte(c(2))]),
            Self::Cmyk => cmyk(c(0), c(1), c(2), c(3)),
            Self::Indexed { base, hival, lookup } => {
                let raw = comps.first().copied().filter(|v| v.is_finite()).unwrap_or(0.0);
                let index = usize::from(
                    u8::try_from(round(raw.clamp(0.0, f64::from(*hival)))).unwrap_or(0),
                );
                let n = base.components();
                let entry: Vec<f64> = (0..n)
                    .map(|k| {
                        let at = index.saturating_mul(n).saturating_add(k);
                        f64::from(lookup.get(at).copied().unwrap_or(0)) / 255.0
                    })
                    .collect();
                base.to_rgb(&entry)
            }
            Self::Pattern => Rgb::BLACK,
            Self::Other(n) => {
                // Drawn as grey by mean tint: a stand-in until the space is supported.
                let count = (*n).max(1);
                let sum: f64 = (0..count).map(c).sum();
                let g = byte(1.0 - sum / f64::from(u32::try_from(count).unwrap_or(1)));
                Rgb([g, g, g])
            }
        }
    }

    /// The colour space `object` names (a name or an array), noting what is not drawn exactly.
    pub(crate) fn parse(object: &Object, lookup: &mut dyn Lookup, features: &mut Features) -> Self {
        Self::parse_at(object, lookup, features, 0)
    }

    fn parse_at(
        object: &Object,
        lookup: &mut dyn Lookup,
        features: &mut Features,
        depth: usize,
    ) -> Self {
        if depth > MAX_DEPTH {
            features.add(Feature::Damaged);
            return Self::Gray;
        }
        let object = lookup.resolve(object);
        let (family, rest): (&[u8], &[Object]) = if let Object::Name(n) = &object {
            (n.as_bytes(), &[])
        } else if let Some((Object::Name(n), rest)) =
            object.as_array().and_then(<[Object]>::split_first)
        {
            (n.as_bytes(), rest)
        } else {
            return Self::Gray;
        };
        match family {
            b"DeviceGray" | b"G" | b"CalGray" => Self::Gray,
            b"DeviceRGB" | b"RGB" | b"CalRGB" => Self::Rgb,
            b"DeviceCMYK" | b"CMYK" => Self::Cmyk,
            b"Pattern" => Self::Pattern,
            b"ICCBased" => {
                let stream = rest.first().map_or(Object::Null, |s| lookup.resolve(s));
                let dict = stream.as_dict();
                match dict.and_then(|d| d.int(b"N")) {
                    Some(1) => Self::Gray,
                    Some(3) => Self::Rgb,
                    Some(4) => Self::Cmyk,
                    _ => match dict.and_then(|d| d.get(b"Alternate")).cloned() {
                        Some(alt) => {
                            Self::parse_at(&alt, lookup, features, depth.saturating_add(1))
                        }
                        None => Self::Rgb,
                    },
                }
            }
            b"Indexed" | b"I" => {
                let base = rest.first().map_or(Self::Rgb, |b| {
                    Self::parse_at(b, lookup, features, depth.saturating_add(1))
                });
                let hival = rest
                    .get(1)
                    .map(|h| lookup.resolve(h))
                    .and_then(|h| h.as_int())
                    .map_or(0, |h| u8::try_from(h.clamp(0, 255)).unwrap_or(u8::MAX));
                let lookup_bytes = match rest.get(2).map(|l| lookup.resolve(l)) {
                    Some(Object::String(s)) => s,
                    Some(stream @ Object::Stream(_)) => lookup.stream_bytes(&stream),
                    _ => Vec::new(),
                };
                match base {
                    Self::Gray | Self::Rgb | Self::Cmyk => {
                        Self::Indexed { base: Box::new(base), hival, lookup: lookup_bytes }
                    }
                    Self::Indexed { .. } | Self::Pattern | Self::Other(_) => {
                        features.add(Feature::SpecialColour);
                        Self::Other(1)
                    }
                }
            }
            b"Separation" => {
                features.add(Feature::SpecialColour);
                Self::Other(1)
            }
            b"DeviceN" => {
                features.add(Feature::SpecialColour);
                let names = rest.first().map(|n| lookup.resolve(n));
                Self::Other(
                    names
                        .as_ref()
                        .and_then(Object::as_array)
                        .map_or(1, <[Object]>::len)
                        .clamp(1, 32),
                )
            }
            b"Lab" => {
                features.add(Feature::SpecialColour);
                Self::Other(3)
            }
            other => match lookup.named(other) {
                Some(found) if matches!(object, Object::Name(_)) => {
                    Self::parse_at(&found, lookup, features, depth.saturating_add(1))
                }
                _ => {
                    features.add(Feature::Damaged);
                    Self::Gray
                }
            },
        }
    }
}

fn round(v: f64) -> u32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "float-to-int `as` saturates (negative to 0) and maps NaN to 0, which is the intent"
    )]
    let r = v.round() as u32;
    r
}

/// A component in 0..=1 as a byte.
fn byte(v: f64) -> u8 {
    u8::try_from(round(v.clamp(0.0, 1.0) * 255.0)).unwrap_or(u8::MAX)
}

/// CMYK without a profile, by ISO 32000-2 §10.4.2.4: red = 1 − min(1, cyan + black), and so
/// on. Profiles (as `PDFium` and Acrobat use) are M5's.
fn cmyk(c: f64, m: f64, y: f64, k: f64) -> Rgb {
    let channel = |ink: f64| byte(1.0 - (ink + k).min(1.0));
    Rgb([channel(c), channel(m), channel(y)])
}
