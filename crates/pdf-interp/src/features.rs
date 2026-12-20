//! What a page used that this renderer does not draw yet, or draws only approximately: the
//! accuracy check judges a page against the oracles only when it used none of them.

use std::fmt;

/// One thing a page used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feature {
    /// Text in a font this renderer cannot draw yet (a CFF, Type 1, composite or Type 3 font):
    /// it is drawn with a substitute, or not at all.
    Text,
    /// An image `XObject`, or an image's soft or explicit mask, in a format not decoded yet:
    /// DCT (JPEG), JPX (JPEG 2000), `CCITTFax` or JBIG2 (M5). It is not drawn.
    Image,
    /// An inline image in a format not decoded yet (M5). It is not drawn.
    InlineImage,
    /// A shading, with `sh` or as a pattern (M5).
    Shading,
    /// A pattern colour (M5).
    Pattern,
    /// A colour space beyond the device ones: Separation, `DeviceN`, Lab (M5).
    SpecialColour,
    /// A transparency group whose result differs from drawing its content directly: knockout,
    /// isolated, or drawn with an opacity below one (M6).
    TransparencyGroup,
    /// A soft mask (M6).
    SoftMask,
    /// A blend mode other than Normal (M6).
    BlendMode,
    /// A transfer function, or alpha-is-shape (M6).
    TransferFunction,
    /// Optional content (M7).
    OptionalContent,
    /// Annotations, which the oracles draw (M7).
    Annotations,
    /// An encrypted document, whose content cannot be decoded yet (M7).
    Encrypted,
    /// Content that could not be read to its end.
    Damaged,
    /// The page's work allowance ran out.
    Exhausted,
    /// Text in a font the document does not embed, drawn with a bundled substitute: the oracles
    /// substitute other fonts (URW in `MuPDF`, Foxit in `PDFium`), so pixels may differ.
    FontSubstituted,
    /// Text in a font that is not embedded and has no substitute (Symbol, `ZapfDingbats`): not
    /// drawn.
    FontMissing,
}

impl Feature {
    pub const ALL: [Self; 17] = [
        Self::Text,
        Self::Image,
        Self::InlineImage,
        Self::Shading,
        Self::Pattern,
        Self::SpecialColour,
        Self::TransparencyGroup,
        Self::SoftMask,
        Self::BlendMode,
        Self::TransferFunction,
        Self::OptionalContent,
        Self::Annotations,
        Self::Encrypted,
        Self::Damaged,
        Self::Exhausted,
        Self::FontSubstituted,
        Self::FontMissing,
    ];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::InlineImage => "inline-image",
            Self::Shading => "shading",
            Self::Pattern => "pattern",
            Self::SpecialColour => "special-colour",
            Self::TransparencyGroup => "transparency-group",
            Self::SoftMask => "soft-mask",
            Self::BlendMode => "blend-mode",
            Self::TransferFunction => "transfer-function",
            Self::OptionalContent => "optional-content",
            Self::Annotations => "annotations",
            Self::Encrypted => "encrypted",
            Self::Damaged => "damaged",
            Self::Exhausted => "exhausted",
            Self::FontSubstituted => "font-substituted",
            Self::FontMissing => "font-missing",
        }
    }

    fn bit(self) -> u32 {
        let index = Self::ALL.iter().position(|f| *f == self).unwrap_or(0);
        u32::try_from(index).ok().and_then(|i| 1u32.checked_shl(i)).unwrap_or(0)
    }
}

/// A set of features.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Features(u32);

impl Features {
    pub fn add(&mut self, f: Feature) {
        self.0 |= f.bit();
    }

    #[must_use]
    pub fn contains(&self, f: Feature) -> bool {
        self.0 & f.bit() != 0
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0 == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = Feature> + '_ {
        Feature::ALL.into_iter().filter(|f| self.contains(*f))
    }
}

impl fmt::Display for Features {
    /// The names, comma-separated; `-` for none.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return f.write_str("-");
        }
        let mut separator = "";
        for feature in self.iter() {
            f.write_str(separator)?;
            f.write_str(feature.name())?;
            separator = ",";
        }
        Ok(())
    }
}
