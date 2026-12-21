//! Colour spaces (ISO 32000-2 §8.6), as `PDFium` converts them (the colour truth, M5 stage 3):
//! the device spaces (CMYK through `PDFium`'s table, `mainsheet-color`), Indexed, and Separation
//! and `DeviceN` through their tint transforms (`mainsheet_color::function`). The CIE-based
//! spaces are still drawn as their device equivalents; what is not drawn is recorded as a
//! feature and drawn approximately.

use std::rc::Rc;

use mainsheet_color::function::{self, Function};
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
    /// One colorant (§8.6.6.4), shown through its alternate space: the tint transform's
    /// outputs, or (with no usable transform, as `PDFium` has it) the tint in every component.
    Separation {
        base: Box<Space>,
        tint: Option<Rc<Function>>,
    },
    /// The colorant `None`: paints nothing (§8.6.6.4).
    Invisible,
    /// Several colorants (§8.6.6.5), shown through the alternate space by the tint transform.
    DeviceN {
        colorants: usize,
        base: Box<Space>,
        tint: Rc<Function>,
    },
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

/// A function's objects, read through the colour space's lookup. A node is an object as it
/// stands (a reference is kept, so a function that contains itself is found).
struct Functions<'a>(&'a mut dyn Lookup);

impl function::Source for Functions<'_> {
    type Node = Object;

    fn int(&mut self, node: &Object, key: &[u8]) -> Option<i64> {
        let found = self.0.resolve(node).as_dict()?.get(key).cloned()?;
        self.0.resolve(&found).as_int()
    }

    fn number(&mut self, node: &Object, key: &[u8]) -> Option<f64> {
        let found = self.0.resolve(node).as_dict()?.get(key).cloned()?;
        self.0.resolve(&found).as_number()
    }

    fn numbers(&mut self, node: &Object, key: &[u8]) -> Option<Vec<f32>> {
        let found = self.0.resolve(node).as_dict()?.get(key).cloned()?;
        let array = self.0.resolve(&found);
        let items = array.as_array()?;
        Some(
            items.iter().map(|item| self.0.resolve(item).as_number().map_or(0.0, single)).collect(),
        )
    }

    fn nodes(&mut self, node: &Object, key: &[u8]) -> Option<Vec<Object>> {
        let found = self.0.resolve(node).as_dict()?.get(key).cloned()?;
        Some(self.0.resolve(&found).as_array()?.to_vec())
    }

    fn data(&mut self, node: &Object) -> Option<Vec<u8>> {
        let stream = self.0.resolve(node);
        matches!(stream, Object::Stream(_)).then(|| self.0.stream_bytes(&stream))
    }

    fn same(&mut self, a: &Object, b: &Object) -> bool {
        matches!((a, b), (Object::Ref(x), Object::Ref(y)) if x == y)
    }
}

/// A number as `PDFium` holds it: single precision, rounded to nearest.
fn single(v: f64) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "f64 to f32 rounds to nearest (and saturates to infinity), as PDFium's floats do"
    )]
    let f = v as f32;
    f
}

impl Space {
    pub(crate) fn components(&self) -> usize {
        match self {
            Self::Gray | Self::Indexed { .. } | Self::Separation { .. } | Self::Invisible => 1,
            Self::Rgb => 3,
            Self::Cmyk => 4,
            Self::Pattern => 0,
            Self::DeviceN { colorants, .. } => *colorants,
            Self::Other(n) => *n,
        }
    }

    /// The initial colour when the space is selected (§8.6.8): 1.0 in every component of a
    /// Separation or `DeviceN` space (full ink), as `PDFium`'s `GetDefaultValue` has it.
    pub(crate) fn initial(&self) -> Vec<f64> {
        match self {
            Self::Gray | Self::Indexed { .. } => vec![0.0],
            Self::Rgb => vec![0.0; 3],
            Self::Cmyk => vec![0.0, 0.0, 0.0, 1.0],
            Self::Pattern => Vec::new(),
            Self::Separation { .. } | Self::Invisible => vec![1.0],
            Self::DeviceN { colorants, .. } => vec![1.0; *colorants],
            Self::Other(n) => vec![1.0; *n],
        }
    }

    /// The most work one conversion takes beyond a device space's: a tint transform's
    /// evaluation ([`Function::cost`]). Charged wherever a colour is converted.
    pub(crate) fn convert_cost(&self) -> u64 {
        match self {
            Self::Gray
            | Self::Rgb
            | Self::Cmyk
            | Self::Pattern
            | Self::Invisible
            | Self::Other(_) => 0,
            Self::Indexed { base, .. } => base.convert_cost(),
            Self::Separation { base, tint } => {
                base.convert_cost().saturating_add(tint.as_ref().map_or(0, |f| f.cost()))
            }
            Self::DeviceN { base, tint, .. } => base.convert_cost().saturating_add(tint.cost()),
        }
    }

    /// What reading the space took beyond its objects: an Indexed lookup's bytes, a tint
    /// transform's data and program, in budget units (64 bytes a unit, as decoding is charged).
    pub(crate) fn read_cost(&self) -> u64 {
        let bytes = |n: usize| u64::try_from(n / 64).unwrap_or(u64::MAX);
        let function = |f: &Function| bytes(f.data_len()).saturating_add(f.cost());
        match self {
            Self::Gray
            | Self::Rgb
            | Self::Cmyk
            | Self::Pattern
            | Self::Invisible
            | Self::Other(_) => 0,
            Self::Indexed { base, lookup, .. } => {
                base.read_cost().saturating_add(bytes(lookup.len()))
            }
            Self::Separation { base, tint } => {
                base.read_cost().saturating_add(tint.as_deref().map_or(0, function))
            }
            Self::DeviceN { base, tint, .. } => base.read_cost().saturating_add(function(tint)),
        }
    }

    /// `comps` in this space as RGB, or `None` where `PDFium` paints nothing: the colorant
    /// `None`, or a tint transform that fails (an inverted domain, a program that leaves too
    /// few values).
    pub(crate) fn convert(&self, comps: &[f64]) -> Option<Rgb> {
        let c = |i: usize| {
            comps.get(i).copied().filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 1.0)
        };
        match self {
            Self::Gray => {
                let g = byte(c(0));
                Some(Rgb([g, g, g]))
            }
            Self::Rgb => Some(Rgb([byte(c(0)), byte(c(1)), byte(c(2))])),
            Self::Cmyk => Some(cmyk(c(0), c(1), c(2), c(3))),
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
                base.convert(&entry)
            }
            Self::Pattern => Some(Rgb::BLACK),
            Self::Invisible => None,
            Self::Separation { base, tint } => {
                let tint_value = comps.first().copied().unwrap_or(0.0);
                match tint {
                    Some(f) => through(f, &[single(tint_value)], base),
                    None => base.convert(&vec![tint_value; base.components()]),
                }
            }
            Self::DeviceN { colorants, base, tint } => {
                let inputs: Vec<f32> =
                    (0..*colorants).map(|i| single(comps.get(i).copied().unwrap_or(0.0))).collect();
                through(tint, &inputs, base)
            }
            Self::Other(n) => {
                // Drawn as grey by mean tint: a stand-in until the space is supported.
                let count = (*n).max(1);
                let sum: f64 = (0..count).map(c).sum();
                let g = byte(1.0 - sum / f64::from(u32::try_from(count).unwrap_or(1)));
                Some(Rgb([g, g, g]))
            }
        }
    }

    /// [`Space::convert`] where something must be drawn (an image's sample): black where
    /// `PDFium` would paint nothing for a fill.
    pub(crate) fn to_rgb(&self, comps: &[f64]) -> Rgb {
        self.convert(comps).unwrap_or(Rgb::BLACK)
    }

    /// Whether this space can be another's alternate or base: not Indexed, Pattern,
    /// Separation or `DeviceN` (`PDFium`'s `IsSpecial`).
    fn is_special(&self) -> bool {
        matches!(
            self,
            Self::Indexed { .. }
                | Self::Pattern
                | Self::Separation { .. }
                | Self::Invisible
                | Self::DeviceN { .. }
        )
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
            b"Indexed" | b"I" => Self::indexed(rest, lookup, features, depth),
            b"Separation" => Self::separation(rest, lookup, features, depth),
            b"DeviceN" => Self::device_n(rest, lookup, features, depth),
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

    fn indexed(
        rest: &[Object],
        lookup: &mut dyn Lookup,
        features: &mut Features,
        depth: usize,
    ) -> Self {
        let base = rest
            .first()
            .map_or(Self::Rgb, |b| Self::parse_at(b, lookup, features, depth.saturating_add(1)));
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
        if base.is_special() || matches!(base, Self::Other(_)) {
            features.add(Feature::SpecialColour);
            return Self::Other(1);
        }
        Self::Indexed { base: Box::new(base), hival, lookup: lookup_bytes }
    }

    /// `[/Separation name alternate tintTransform]`, as `PDFium` loads it: `None` paints
    /// nothing; an alternate that is itself special makes the space unusable; a transform
    /// that is missing, a name, invalid, or has too few outputs is replaced by the tint in
    /// every component of the alternate.
    fn separation(
        rest: &[Object],
        lookup: &mut dyn Lookup,
        features: &mut Features,
        depth: usize,
    ) -> Self {
        let name = rest.first().map(|n| lookup.resolve(n));
        if name.as_ref().and_then(Object::as_name).is_some_and(|n| n == b"None") {
            return Self::Invisible;
        }
        let Some(base) =
            rest.get(1).map(|b| Self::parse_at(b, lookup, features, depth.saturating_add(1)))
        else {
            features.add(Feature::Damaged);
            return Self::Gray;
        };
        if base.is_special() {
            features.add(Feature::Damaged);
            return Self::Gray;
        }
        if matches!(base, Self::Other(_)) {
            features.add(Feature::SpecialColour);
        }
        let tint = match rest.get(2) {
            Some(Object::Name(_)) | None => None,
            Some(node) => Function::build(&mut Functions(lookup), node)
                .filter(|f| f.outputs() >= base.components())
                .map(Rc::new),
        };
        Self::Separation { base: Box::new(base), tint }
    }

    /// `[/DeviceN names alternate tintTransform attributes]`, as `PDFium` loads it: the names
    /// an array, the alternate not special, and a transform with outputs enough for the
    /// alternate; otherwise the space is unusable.
    fn device_n(
        rest: &[Object],
        lookup: &mut dyn Lookup,
        features: &mut Features,
        depth: usize,
    ) -> Self {
        let names = rest.first().map(|n| lookup.resolve(n));
        let colorants = names.as_ref().and_then(Object::as_array).map(<[Object]>::len);
        let base =
            rest.get(1).map(|b| Self::parse_at(b, lookup, features, depth.saturating_add(1)));
        let tint = rest.get(2).and_then(|node| Function::build(&mut Functions(lookup), node));
        let (Some(colorants), Some(base), Some(tint)) = (colorants, base, tint) else {
            features.add(Feature::Damaged);
            return Self::Gray;
        };
        if colorants == 0
            || colorants > function::MAX_COMPONENTS
            || base.is_special()
            || tint.outputs() < base.components()
        {
            features.add(Feature::Damaged);
            return Self::Gray;
        }
        if matches!(base, Self::Other(_)) {
            features.add(Feature::SpecialColour);
        }
        Self::DeviceN { colorants, base: Box::new(base), tint: Rc::new(tint) }
    }
}

/// `inputs` through the tint transform `f`, then the outputs as colour in `base`; `None` if the
/// transform fails.
fn through(f: &Function, inputs: &[f32], base: &Space) -> Option<Rgb> {
    let outputs = f.eval(inputs)?;
    let comps: Vec<f64> = outputs.iter().take(base.components()).map(|&v| f64::from(v)).collect();
    base.convert(&comps)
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

/// CMYK as `PDFium` and Acrobat show it, through `PDFium`'s Adobe-like table (owner,
/// 2026-12-21), not ISO 32000-2's §10.4.2.4 formula (`MuPDF`'s).
fn cmyk(c: f64, m: f64, y: f64, k: f64) -> Rgb {
    Rgb(mainsheet_color::cmyk_to_rgb(c, m, y, k))
}
