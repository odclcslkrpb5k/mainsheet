//! Colour spaces (ISO 32000-2 §8.6), as `PDFium` converts them (the colour truth, M5 stage 3):
//! the device spaces (CMYK through `PDFium`'s table, `mainsheet-color`), Indexed, Separation and
//! `DeviceN` through their tint transforms (`mainsheet_color::function`), Lab and `CalRGB`
//! (`mainsheet_color::cie`); `CalGray` is `DeviceGray`, as both oracles draw it. `ICCBased` is
//! drawn through its profile when it is of the matrix-and-curve kind (`mainsheet_color::icc`),
//! otherwise as its device space; what is not drawn is recorded as a feature and drawn
//! approximately.

use std::rc::Rc;

use mainsheet_color::cie::{self, CalRgb};
use mainsheet_color::function::{self, Function};
use mainsheet_color::icc::Profile;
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
    /// Pattern, and the space an uncoloured pattern's colour is given in (§8.6.6.2).
    Pattern(Option<Rc<Space>>),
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
    /// L*a*b* (§8.6.5.4), with its a* and b* ranges (`PDFium` uses them only for the initial
    /// colour).
    Lab {
        range: [f64; 4],
    },
    /// `CalRGB` (§8.6.5.3).
    CalRgb(CalRgb),
    /// `ICCBased` with a matrix-and-curve profile (§8.6.5.5), and the profile's size in bytes
    /// (charged when it is read).
    Icc {
        profile: Rc<Profile>,
        bytes: usize,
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
pub(crate) struct Functions<'a>(pub(crate) &'a mut dyn Lookup);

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
pub(crate) fn single(v: f64) -> f32 {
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
            Self::Rgb | Self::Lab { .. } | Self::CalRgb(_) => 3,
            Self::Icc { profile, .. } => profile.components(),
            Self::Cmyk => 4,
            Self::Pattern(_) => 0,
            Self::DeviceN { colorants, .. } => *colorants,
            Self::Other(n) => *n,
        }
    }

    /// The initial colour when the space is selected (§8.6.8): 1.0 in every component of a
    /// Separation or `DeviceN` space (full ink), as `PDFium`'s `GetDefaultValue` has it.
    pub(crate) fn initial(&self) -> Vec<f64> {
        match self {
            Self::Gray | Self::Indexed { .. } => vec![0.0],
            Self::Rgb | Self::CalRgb(_) => vec![0.0; 3],
            Self::Icc { profile, .. } => vec![0.0; profile.components()],
            // L* 0, and a* and b* 0 clamped to their ranges (PDFium's GetDefaultValue; 0 for a
            // range given backwards).
            Self::Lab { range: [a0, a1, b0, b1] } => {
                let zero_in = |lo: f64, hi: f64| if lo <= hi { 0.0f64.clamp(lo, hi) } else { 0.0 };
                vec![0.0, zero_in(*a0, *a1), zero_in(*b0, *b1)]
            }
            Self::Cmyk => vec![0.0, 0.0, 0.0, 1.0],
            Self::Pattern(_) => Vec::new(),
            Self::Separation { .. } | Self::Invisible => vec![1.0],
            Self::DeviceN { colorants, .. } => vec![1.0; *colorants],
            Self::Other(n) => vec![1.0; *n],
        }
    }

    /// Component `i`'s range, as `PDFium`'s `GetDefaultValue` gives it: 0 to 1, but for Lab, L*
    /// 0 to 100 and a* and b* their ranges (0 to 100 for one given backwards).
    fn component_range(&self, i: usize) -> (f64, f64) {
        match self {
            Self::Lab { range } if i > 0 => {
                let at = i.saturating_sub(1).saturating_mul(2);
                match (range.get(at), range.get(at.saturating_add(1))) {
                    (Some(&lo), Some(&hi)) if lo <= hi => (lo, hi),
                    _ => (0.0, 100.0),
                }
            }
            Self::Lab { .. } => (0.0, 100.0),
            Self::Gray
            | Self::Rgb
            | Self::Cmyk
            | Self::Indexed { .. }
            | Self::Pattern(_)
            | Self::Separation { .. }
            | Self::Invisible
            | Self::DeviceN { .. }
            | Self::CalRgb(_)
            | Self::Icc { .. }
            | Self::Other(_) => (0.0, 1.0),
        }
    }

    /// The most work one conversion takes beyond a device space's: a tint transform's
    /// evaluation ([`Function::cost`]). Charged wherever a colour is converted.
    pub(crate) fn convert_cost(&self) -> u64 {
        match self {
            Self::Gray
            | Self::Rgb
            | Self::Cmyk
            | Self::Pattern(_)
            | Self::Invisible
            | Self::Lab { .. }
            | Self::CalRgb(_)
            | Self::Icc { .. }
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
            | Self::Pattern(_)
            | Self::Invisible
            | Self::Lab { .. }
            | Self::CalRgb(_)
            | Self::Other(_) => 0,
            Self::Icc { bytes: n, .. } => bytes(*n),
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
                // Each byte scaled into its base component's range (PDFium's CPDF_IndexedCS:
                // the base's GetDefaultValue minimum and maximum).
                let entry: Vec<f64> = (0..n)
                    .map(|k| {
                        let at = index.saturating_mul(n).saturating_add(k);
                        let (lo, hi) = base.component_range(k);
                        lo + (hi - lo) * f64::from(lookup.get(at).copied().unwrap_or(0)) / 255.0
                    })
                    .collect();
                base.convert(&entry)
            }
            Self::Pattern(_) => Some(Rgb::BLACK),
            Self::Invisible => None,
            Self::Lab { .. } => {
                let v = |i: usize| single(comps.get(i).copied().unwrap_or(0.0));
                Some(Rgb(rounded(cie::lab_to_rgb(v(0), v(1), v(2)))))
            }
            Self::CalRgb(cal) => {
                let v = |i: usize| single(comps.get(i).copied().unwrap_or(0.0));
                Some(Rgb(rounded(cal.to_rgb([v(0), v(1), v(2)]))))
            }
            Self::Icc { profile, .. } => {
                let values: Vec<f32> = comps.iter().map(|&v| single(v)).collect();
                Some(Rgb(profile.colour_to_srgb(&values)))
            }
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

    /// An image's decoded sample as RGB, as `PDFium` converts an image line: a `CalRGB`
    /// image's samples are taken as RGB itself (`ReverseRGB`), everything else as
    /// [`Space::to_rgb`]. (A Lab image's samples go through [`lab_sample`] instead.)
    pub(crate) fn image_rgb(&self, comps: &[f64]) -> Rgb {
        match self {
            Self::CalRgb(_) => Self::Rgb.to_rgb(comps),
            // An ICC image's samples go to lcms2 as their bytes (TranslateScanline), not
            // truncated as a fill colour's components are.
            Self::Icc { profile, .. } => {
                let mut device = [0u8; 4];
                for (d, &v) in device.iter_mut().zip(comps) {
                    *d = byte(v);
                }
                Rgb(profile.to_srgb(&device))
            }
            Self::Gray
            | Self::Rgb
            | Self::Cmyk
            | Self::Indexed { .. }
            | Self::Pattern(_)
            | Self::Separation { .. }
            | Self::Invisible
            | Self::DeviceN { .. }
            | Self::Lab { .. }
            | Self::Other(_) => self.to_rgb(comps),
        }
    }

    /// Whether this space can be another's alternate or base: not Indexed, Pattern,
    /// Separation or `DeviceN` (`PDFium`'s `IsSpecial`).
    fn is_special(&self) -> bool {
        matches!(
            self,
            Self::Indexed { .. }
                | Self::Pattern(_)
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
            b"DeviceGray" | b"G" => Self::Gray,
            b"DeviceRGB" | b"RGB" => Self::Rgb,
            // PDFium draws CalGray as DeviceGray (its gamma unused), once its white point is
            // valid; as a bare name there is nothing to check.
            b"CalGray" => {
                if !rest.is_empty() && Self::white(rest, lookup).is_none() {
                    features.add(Feature::Damaged);
                }
                Self::Gray
            }
            b"CalRGB" => Self::cal_rgb(rest, lookup, features),
            b"DeviceCMYK" | b"CMYK" => Self::Cmyk,
            b"Pattern" => Self::Pattern(rest.first().map(|base| {
                Rc::new(Self::parse_at(base, lookup, features, depth.saturating_add(1)))
            })),
            b"ICCBased" => {
                let stream = rest.first().map_or(Object::Null, |s| lookup.resolve(s));
                let dict = stream.as_dict();
                let n = dict.and_then(|d| d.int(b"N"));
                // A matrix-and-curve profile with as many components as /N is drawn through;
                // any other (table-based, damaged, or disagreeing with /N) as /N's device
                // space, as PDFium falls back to its stock profile (owner, 2026-12-21).
                if matches!(n, Some(1 | 3))
                    && let data = lookup.stream_bytes(&stream)
                    && let Some(profile) = Profile::parse(&data)
                    && n.and_then(|n| usize::try_from(n).ok()) == Some(profile.components())
                {
                    return Self::Icc { profile: Rc::new(profile), bytes: data.len() };
                }
                match n {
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
            b"Lab" => Self::lab(rest, lookup, features),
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

    /// The white point of a CIE-based space's dictionary (`rest[0]`), valid by `PDFium`'s
    /// test ([`cie::white_point`]).
    fn white(rest: &[Object], lookup: &mut dyn Lookup) -> Option<[f32; 3]> {
        let dict = lookup.resolve(rest.first()?);
        let values = Self::floats(dict.as_dict()?.get(b"WhitePoint")?, lookup)?;
        cie::white_point(&values)
    }

    /// An array's entries as `PDFium`'s floats (0 where an entry is not a number).
    fn floats(array: &Object, lookup: &mut dyn Lookup) -> Option<Vec<f32>> {
        let array = lookup.resolve(array);
        Some(
            array
                .as_array()?
                .iter()
                .map(|v| lookup.resolve(v).as_number().map_or(0.0, single))
                .collect(),
        )
    }

    /// `[/Lab dict]`: a valid white point, and the a* and b* ranges (`[-100 100 -100 100]`
    /// when none are given; an entry missing from a short array is 0, as `PDFium` reads it).
    fn lab(rest: &[Object], lookup: &mut dyn Lookup, features: &mut Features) -> Self {
        if Self::white(rest, lookup).is_none() {
            features.add(Feature::Damaged);
            return Self::Gray;
        }
        let dict = rest.first().map(|d| lookup.resolve(d));
        let given = dict.as_ref().and_then(Object::as_dict).and_then(|d| d.get(b"Range")).cloned();
        let range = match given.and_then(|r| Self::floats(&r, lookup)) {
            Some(r) => [0, 1, 2, 3].map(|i| f64::from(r.get(i).copied().unwrap_or(0.0))),
            None => [-100.0, 100.0, -100.0, 100.0],
        };
        Self::Lab { range }
    }

    /// `[/CalRGB dict]`: a valid white point, and `/Gamma` and `/Matrix` when given (entries
    /// missing from a short array are 0, as `PDFium` reads them).
    fn cal_rgb(rest: &[Object], lookup: &mut dyn Lookup, features: &mut Features) -> Self {
        let Some(white) = Self::white(rest, lookup) else {
            // A bare /CalRGB is drawn as DeviceRGB with nothing to check; one whose white
            // point fails, the same, noted as damage.
            if !rest.is_empty() {
                features.add(Feature::Damaged);
            }
            return Self::Rgb;
        };
        let dict = rest.first().map(|d| lookup.resolve(d));
        let mut entry = |key: &[u8]| {
            let found = dict.as_ref().and_then(Object::as_dict).and_then(|d| d.get(key)).cloned();
            found.and_then(|v| Self::floats(&v, lookup))
        };
        let gamma = entry(b"Gamma").map(|g| [0, 1, 2].map(|i| g.get(i).copied().unwrap_or(0.0)));
        let matrix = entry(b"Matrix")
            .map(|m| [0, 1, 2, 3, 4, 5, 6, 7, 8].map(|i| m.get(i).copied().unwrap_or(0.0)));
        Self::CalRgb(CalRgb { white, gamma, matrix })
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
        // The colours may be mixed of any inks (§8.6.6.3), but not looked up again or a pattern's.
        if matches!(
            base,
            Self::Indexed { .. } | Self::Pattern(_) | Self::Invisible | Self::Other(_)
        ) {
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

/// Components in 0..=1 as bytes, as `PDFium` rounds a fill colour: `roundf(v · 255)`.
fn rounded(rgb: [f32; 3]) -> [u8; 3] {
    rgb.map(|v| {
        let scaled = (v * 255.0).round();
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "float-to-int `as` saturates and maps NaN to 0: within 0..=255 already"
        )]
        let b = scaled as u8;
        b
    })
}

/// A Lab image's 8-bit sample as `PDFium` converts it (`CPDF_LabCS::TranslateImageLine`): L* is
/// `l · 100 / 255`, a* and b* are the bytes less 128 (whatever the image's Decode array or the
/// space's ranges say), and the result is truncated to bytes, not rounded.
pub(crate) fn lab_sample(l: u8, a: u8, b: u8) -> Rgb {
    let lightness = f32::from(u16::from(l).saturating_mul(100)) / 255.0;
    let centred = |v: u8| f32::from(i16::from(v).saturating_sub(128));
    let rgb = cie::lab_to_rgb(lightness, centred(a), centred(b));
    Rgb(rgb.map(|v| {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "PDFium's static_cast<int32_t>(v * 255) of a value in 0..=1: truncated"
        )]
        let b = (v * 255.0) as u8;
        b
    }))
}

/// CMYK as `PDFium` and Acrobat show it, through `PDFium`'s Adobe-like table (owner,
/// 2026-12-21), not ISO 32000-2's §10.4.2.4 formula (`MuPDF`'s).
fn cmyk(c: f64, m: f64, y: f64, k: f64) -> Rgb {
    Rgb(mainsheet_color::cmyk_to_rgb(c, m, y, k))
}
