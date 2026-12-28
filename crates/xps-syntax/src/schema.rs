//! What may stand where: the elements and attributes of ECMA-388's schemas (annex A), as tables. Made from the
//! schema's own text (2026-12-28) and read against it.

/// Names, and the values that stand for them.
macro_rules! names {
    ($(#[$doc:meta])* $kind:ident { $($name:ident = $text:literal,)* }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $kind { $($name,)* }

        impl $kind {
            /// The one of this name.
            pub(crate) fn of(name: &str) -> Option<Self> {
                match name {
                    $($text => Some(Self::$name),)*
                    _ => None,
                }
            }
        }
    };
}

/// What an attribute's value has to be; [`crate::values::check`] says what each means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Type {
    Absolute,
    AtLeastOne,
    BidiLevel,
    Bool,
    Box,
    Cap,
    CaretStops,
    Color,
    ColorMode,
    ColorOrReference,
    Dashes,
    EdgeMode,
    Extent,
    Figures,
    FillRule,
    GeometryOrReference,
    Indices,
    Join,
    Margins,
    Matrix,
    MatrixOrReference,
    Name,
    NotNegative,
    Number,
    Picture,
    Point,
    PointPairs,
    PointTriples,
    Points,
    Reference,
    Share,
    Simulations,
    Spread,
    Sweep,
    Text,
    TileMode,
    Unicode,
    Uri,
}

/// An attribute an element may have.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Allowed {
    pub(crate) attribute: Attribute,
    pub(crate) kind: Type,
    pub(crate) is_needed: bool,
}

const fn may(attribute: Attribute, kind: Type) -> Allowed {
    Allowed { attribute, kind, is_needed: false }
}

const fn must(attribute: Attribute, kind: Type) -> Allowed {
    Allowed { attribute, kind, is_needed: true }
}

/// What may stand in an element: properties first, each once and in this order, and then `least` to `most` of
/// `rest`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Content {
    pub(crate) properties: &'static [Element],
    pub(crate) needed: &'static [Element],
    pub(crate) rest: &'static [Element],
    pub(crate) least: u32,
    pub(crate) most: u32,
}

/// No bound but those of the whole page.
const MANY: u32 = u32::MAX;

const fn one(rest: &'static [Element]) -> Content {
    Content { properties: &[], needed: &[], rest, least: 1, most: 1 }
}

const NOTHING: Content = Content { properties: &[], needed: &[], rest: &[], least: 0, most: 0 };
const ONE_MATRIX: Content = one(&[Element::MatrixTransform]);
const ONE_GEOMETRY: Content = one(&[Element::PathGeometry]);
/// (The schema asks for one. A sample of Microsoft's own has none, and Microsoft's picture of it.)
const ONE_DICTIONARY: Content = Content { least: 0, ..one(&[Element::ResourceDictionary]) };
const ONE_BRUSH: Content = one(&[
    Element::ImageBrush,
    Element::LinearGradientBrush,
    Element::RadialGradientBrush,
    Element::SolidColorBrush,
    Element::VisualBrush,
]);

names! {
    /// The elements of the two schemas, `Owner.Property` ones too.
    Element {
        MatrixTransform = "MatrixTransform",
        SolidColorBrush = "SolidColorBrush",
        ImageBrush = "ImageBrush",
        VisualBrush = "VisualBrush",
        LinearGradientBrush = "LinearGradientBrush",
        RadialGradientBrush = "RadialGradientBrush",
        Glyphs = "Glyphs",
        Path = "Path",
        Canvas = "Canvas",
        GradientStop = "GradientStop",
        ResourceDictionary = "ResourceDictionary",
        PathGeometry = "PathGeometry",
        PathFigure = "PathFigure",
        PolyLineSegment = "PolyLineSegment",
        ArcSegment = "ArcSegment",
        PolyBezierSegment = "PolyBezierSegment",
        PolyQuadraticBezierSegment = "PolyQuadraticBezierSegment",
        FixedPage = "FixedPage",
        FixedDocument = "FixedDocument",
        PageContent = "PageContent",
        FixedDocumentSequence = "FixedDocumentSequence",
        DocumentReference = "DocumentReference",
        LinkTarget = "LinkTarget",
        PageContentLinkTargets = "PageContent.LinkTargets",
        ImageBrushTransform = "ImageBrush.Transform",
        VisualBrushTransform = "VisualBrush.Transform",
        LinearGradientBrushTransform = "LinearGradientBrush.Transform",
        RadialGradientBrushTransform = "RadialGradientBrush.Transform",
        PathGeometryTransform = "PathGeometry.Transform",
        GlyphsRenderTransform = "Glyphs.RenderTransform",
        PathRenderTransform = "Path.RenderTransform",
        CanvasRenderTransform = "Canvas.RenderTransform",
        VisualBrushVisual = "VisualBrush.Visual",
        LinearGradientBrushGradientStops = "LinearGradientBrush.GradientStops",
        RadialGradientBrushGradientStops = "RadialGradientBrush.GradientStops",
        GlyphsClip = "Glyphs.Clip",
        PathClip = "Path.Clip",
        CanvasClip = "Canvas.Clip",
        GlyphsOpacityMask = "Glyphs.OpacityMask",
        PathOpacityMask = "Path.OpacityMask",
        CanvasOpacityMask = "Canvas.OpacityMask",
        GlyphsFill = "Glyphs.Fill",
        PathFill = "Path.Fill",
        PathData = "Path.Data",
        PathStroke = "Path.Stroke",
        CanvasResources = "Canvas.Resources",
        FixedPageResources = "FixedPage.Resources",
    }
}

names! {
    /// The attributes without a prefix.
    Attribute {
        AutomationPropertiesHelpText = "AutomationProperties.HelpText",
        AutomationPropertiesName = "AutomationProperties.Name",
        BidiLevel = "BidiLevel",
        BleedBox = "BleedBox",
        CaretStops = "CaretStops",
        Center = "Center",
        Clip = "Clip",
        Color = "Color",
        ColorInterpolationMode = "ColorInterpolationMode",
        ContentBox = "ContentBox",
        Data = "Data",
        DeviceFontName = "DeviceFontName",
        EndPoint = "EndPoint",
        Figures = "Figures",
        Fill = "Fill",
        FillRule = "FillRule",
        FixedPageNavigateUri = "FixedPage.NavigateUri",
        FontRenderingEmSize = "FontRenderingEmSize",
        FontUri = "FontUri",
        GradientOrigin = "GradientOrigin",
        Height = "Height",
        ImageSource = "ImageSource",
        Indices = "Indices",
        IsClosed = "IsClosed",
        IsFilled = "IsFilled",
        IsLargeArc = "IsLargeArc",
        IsSideways = "IsSideways",
        IsStroked = "IsStroked",
        MappingMode = "MappingMode",
        Matrix = "Matrix",
        Name = "Name",
        Offset = "Offset",
        Opacity = "Opacity",
        OpacityMask = "OpacityMask",
        OriginX = "OriginX",
        OriginY = "OriginY",
        Point = "Point",
        Points = "Points",
        RadiusX = "RadiusX",
        RadiusY = "RadiusY",
        RenderOptionsEdgeMode = "RenderOptions.EdgeMode",
        RenderTransform = "RenderTransform",
        RotationAngle = "RotationAngle",
        Size = "Size",
        SnapsToDevicePixels = "SnapsToDevicePixels",
        Source = "Source",
        SpreadMethod = "SpreadMethod",
        StartPoint = "StartPoint",
        Stroke = "Stroke",
        StrokeDashArray = "StrokeDashArray",
        StrokeDashCap = "StrokeDashCap",
        StrokeDashOffset = "StrokeDashOffset",
        StrokeEndLineCap = "StrokeEndLineCap",
        StrokeLineJoin = "StrokeLineJoin",
        StrokeMiterLimit = "StrokeMiterLimit",
        StrokeStartLineCap = "StrokeStartLineCap",
        StrokeThickness = "StrokeThickness",
        StyleSimulations = "StyleSimulations",
        SweepDirection = "SweepDirection",
        TileMode = "TileMode",
        Transform = "Transform",
        UnicodeString = "UnicodeString",
        Viewbox = "Viewbox",
        ViewboxUnits = "ViewboxUnits",
        Viewport = "Viewport",
        ViewportUnits = "ViewportUnits",
        Visual = "Visual",
        Width = "Width",
    }
}

const MATRIX_TRANSFORM: &[Allowed] = &[must(Attribute::Matrix, Type::Matrix)];
const SOLID_COLOR_BRUSH: &[Allowed] =
    &[may(Attribute::Opacity, Type::Share), must(Attribute::Color, Type::Color)];
const IMAGE_BRUSH: &[Allowed] = &[
    may(Attribute::Opacity, Type::Share),
    may(Attribute::Transform, Type::MatrixOrReference),
    must(Attribute::Viewbox, Type::Box),
    must(Attribute::Viewport, Type::Box),
    may(Attribute::TileMode, Type::TileMode),
    must(Attribute::ViewboxUnits, Type::Absolute),
    must(Attribute::ViewportUnits, Type::Absolute),
    must(Attribute::ImageSource, Type::Picture),
];
const VISUAL_BRUSH: &[Allowed] = &[
    may(Attribute::Opacity, Type::Share),
    may(Attribute::Transform, Type::MatrixOrReference),
    must(Attribute::Viewbox, Type::Box),
    must(Attribute::Viewport, Type::Box),
    may(Attribute::TileMode, Type::TileMode),
    must(Attribute::ViewboxUnits, Type::Absolute),
    must(Attribute::ViewportUnits, Type::Absolute),
    may(Attribute::Visual, Type::Reference),
];
const LINEAR_GRADIENT_BRUSH: &[Allowed] = &[
    may(Attribute::Opacity, Type::Share),
    may(Attribute::ColorInterpolationMode, Type::ColorMode),
    may(Attribute::SpreadMethod, Type::Spread),
    must(Attribute::MappingMode, Type::Absolute),
    may(Attribute::Transform, Type::MatrixOrReference),
    must(Attribute::StartPoint, Type::Point),
    must(Attribute::EndPoint, Type::Point),
];
const RADIAL_GRADIENT_BRUSH: &[Allowed] = &[
    may(Attribute::Opacity, Type::Share),
    may(Attribute::ColorInterpolationMode, Type::ColorMode),
    may(Attribute::SpreadMethod, Type::Spread),
    must(Attribute::MappingMode, Type::Absolute),
    may(Attribute::Transform, Type::MatrixOrReference),
    must(Attribute::Center, Type::Point),
    must(Attribute::GradientOrigin, Type::Point),
    must(Attribute::RadiusX, Type::NotNegative),
    must(Attribute::RadiusY, Type::NotNegative),
];
const GLYPHS: &[Allowed] = &[
    may(Attribute::BidiLevel, Type::BidiLevel),
    may(Attribute::CaretStops, Type::CaretStops),
    may(Attribute::DeviceFontName, Type::Unicode),
    may(Attribute::Fill, Type::ColorOrReference),
    must(Attribute::FontRenderingEmSize, Type::NotNegative),
    must(Attribute::FontUri, Type::Uri),
    must(Attribute::OriginX, Type::Number),
    must(Attribute::OriginY, Type::Number),
    may(Attribute::IsSideways, Type::Bool),
    may(Attribute::Indices, Type::Indices),
    may(Attribute::UnicodeString, Type::Unicode),
    may(Attribute::StyleSimulations, Type::Simulations),
    may(Attribute::RenderTransform, Type::MatrixOrReference),
    may(Attribute::Clip, Type::GeometryOrReference),
    may(Attribute::Opacity, Type::Share),
    may(Attribute::OpacityMask, Type::Reference),
    may(Attribute::Name, Type::Name),
    may(Attribute::FixedPageNavigateUri, Type::Uri),
];
const PATH: &[Allowed] = &[
    may(Attribute::Data, Type::GeometryOrReference),
    may(Attribute::Fill, Type::ColorOrReference),
    may(Attribute::RenderTransform, Type::MatrixOrReference),
    may(Attribute::Clip, Type::GeometryOrReference),
    may(Attribute::Opacity, Type::Share),
    may(Attribute::OpacityMask, Type::Reference),
    may(Attribute::Stroke, Type::ColorOrReference),
    may(Attribute::StrokeDashArray, Type::Dashes),
    may(Attribute::StrokeDashCap, Type::Cap),
    may(Attribute::StrokeDashOffset, Type::Number),
    may(Attribute::StrokeEndLineCap, Type::Cap),
    may(Attribute::StrokeStartLineCap, Type::Cap),
    may(Attribute::StrokeLineJoin, Type::Join),
    may(Attribute::StrokeMiterLimit, Type::AtLeastOne),
    may(Attribute::StrokeThickness, Type::NotNegative),
    may(Attribute::Name, Type::Name),
    may(Attribute::FixedPageNavigateUri, Type::Uri),
    may(Attribute::AutomationPropertiesName, Type::Text),
    may(Attribute::AutomationPropertiesHelpText, Type::Text),
    may(Attribute::SnapsToDevicePixels, Type::Bool),
];
const CANVAS: &[Allowed] = &[
    may(Attribute::RenderTransform, Type::MatrixOrReference),
    may(Attribute::Clip, Type::GeometryOrReference),
    may(Attribute::Opacity, Type::Share),
    may(Attribute::OpacityMask, Type::Reference),
    may(Attribute::Name, Type::Name),
    may(Attribute::RenderOptionsEdgeMode, Type::EdgeMode),
    may(Attribute::FixedPageNavigateUri, Type::Uri),
    may(Attribute::AutomationPropertiesName, Type::Text),
    may(Attribute::AutomationPropertiesHelpText, Type::Text),
];
const GRADIENT_STOP: &[Allowed] =
    &[must(Attribute::Color, Type::Color), must(Attribute::Offset, Type::Number)];
const RESOURCE_DICTIONARY: &[Allowed] = &[may(Attribute::Source, Type::Uri)];
const PATH_GEOMETRY: &[Allowed] = &[
    may(Attribute::Figures, Type::Figures),
    may(Attribute::FillRule, Type::FillRule),
    may(Attribute::Transform, Type::MatrixOrReference),
];
const PATH_FIGURE: &[Allowed] = &[
    may(Attribute::IsClosed, Type::Bool),
    must(Attribute::StartPoint, Type::Point),
    may(Attribute::IsFilled, Type::Bool),
];
const POLY_LINE_SEGMENT: &[Allowed] =
    &[must(Attribute::Points, Type::Points), may(Attribute::IsStroked, Type::Bool)];
const ARC_SEGMENT: &[Allowed] = &[
    must(Attribute::Point, Type::Point),
    must(Attribute::Size, Type::Extent),
    must(Attribute::RotationAngle, Type::Number),
    must(Attribute::IsLargeArc, Type::Bool),
    must(Attribute::SweepDirection, Type::Sweep),
    may(Attribute::IsStroked, Type::Bool),
];
const POLY_BEZIER_SEGMENT: &[Allowed] =
    &[must(Attribute::Points, Type::PointTriples), may(Attribute::IsStroked, Type::Bool)];
const POLY_QUADRATIC_BEZIER_SEGMENT: &[Allowed] =
    &[must(Attribute::Points, Type::PointPairs), may(Attribute::IsStroked, Type::Bool)];
const FIXED_PAGE: &[Allowed] = &[
    must(Attribute::Width, Type::AtLeastOne),
    must(Attribute::Height, Type::AtLeastOne),
    may(Attribute::ContentBox, Type::Margins),
    may(Attribute::BleedBox, Type::Box),
    may(Attribute::Name, Type::Name),
];
const PAGE_CONTENT: &[Allowed] = &[
    must(Attribute::Source, Type::Uri),
    may(Attribute::Width, Type::AtLeastOne),
    may(Attribute::Height, Type::AtLeastOne),
];
const DOCUMENT_REFERENCE: &[Allowed] = &[must(Attribute::Source, Type::Uri)];
const LINK_TARGET: &[Allowed] = &[must(Attribute::Name, Type::Name)];

/// The attributes an element may have, those with a prefix apart.
pub(crate) fn attributes(element: Element) -> &'static [Allowed] {
    match element {
        Element::MatrixTransform => MATRIX_TRANSFORM,
        Element::SolidColorBrush => SOLID_COLOR_BRUSH,
        Element::ImageBrush => IMAGE_BRUSH,
        Element::VisualBrush => VISUAL_BRUSH,
        Element::LinearGradientBrush => LINEAR_GRADIENT_BRUSH,
        Element::RadialGradientBrush => RADIAL_GRADIENT_BRUSH,
        Element::Glyphs => GLYPHS,
        Element::Path => PATH,
        Element::Canvas => CANVAS,
        Element::GradientStop => GRADIENT_STOP,
        Element::ResourceDictionary => RESOURCE_DICTIONARY,
        Element::PathGeometry => PATH_GEOMETRY,
        Element::PathFigure => PATH_FIGURE,
        Element::PolyLineSegment => POLY_LINE_SEGMENT,
        Element::ArcSegment => ARC_SEGMENT,
        Element::PolyBezierSegment => POLY_BEZIER_SEGMENT,
        Element::PolyQuadraticBezierSegment => POLY_QUADRATIC_BEZIER_SEGMENT,
        Element::FixedPage => FIXED_PAGE,
        Element::PageContent => PAGE_CONTENT,
        Element::DocumentReference => DOCUMENT_REFERENCE,
        Element::LinkTarget => LINK_TARGET,
        Element::FixedDocument
        | Element::FixedDocumentSequence
        | Element::PageContentLinkTargets
        | Element::ImageBrushTransform
        | Element::VisualBrushTransform
        | Element::LinearGradientBrushTransform
        | Element::RadialGradientBrushTransform
        | Element::PathGeometryTransform
        | Element::GlyphsRenderTransform
        | Element::PathRenderTransform
        | Element::CanvasRenderTransform
        | Element::VisualBrushVisual
        | Element::LinearGradientBrushGradientStops
        | Element::RadialGradientBrushGradientStops
        | Element::GlyphsClip
        | Element::PathClip
        | Element::CanvasClip
        | Element::GlyphsOpacityMask
        | Element::PathOpacityMask
        | Element::CanvasOpacityMask
        | Element::GlyphsFill
        | Element::PathFill
        | Element::PathData
        | Element::PathStroke
        | Element::CanvasResources
        | Element::FixedPageResources => &[],
    }
}

const IMAGE_BRUSH_CONTENT: Content = Content {
    properties: &[Element::ImageBrushTransform],
    needed: &[],
    rest: &[],
    least: 0,
    most: 0,
};

const VISUAL_BRUSH_CONTENT: Content = Content {
    properties: &[Element::VisualBrushTransform, Element::VisualBrushVisual],
    needed: &[],
    rest: &[],
    least: 0,
    most: 0,
};

const LINEAR_CONTENT: Content = Content {
    properties: &[Element::LinearGradientBrushTransform, Element::LinearGradientBrushGradientStops],
    needed: &[Element::LinearGradientBrushGradientStops],
    rest: &[],
    least: 0,
    most: 0,
};

const RADIAL_CONTENT: Content = Content {
    properties: &[Element::RadialGradientBrushTransform, Element::RadialGradientBrushGradientStops],
    needed: &[Element::RadialGradientBrushGradientStops],
    rest: &[],
    least: 0,
    most: 0,
};

const GLYPHS_CONTENT: Content = Content {
    properties: &[
        Element::GlyphsRenderTransform,
        Element::GlyphsClip,
        Element::GlyphsOpacityMask,
        Element::GlyphsFill,
    ],
    needed: &[],
    rest: &[],
    least: 0,
    most: 0,
};

const PATH_CONTENT: Content = Content {
    properties: &[
        Element::PathRenderTransform,
        Element::PathClip,
        Element::PathOpacityMask,
        Element::PathFill,
        Element::PathStroke,
        Element::PathData,
    ],
    needed: &[],
    rest: &[],
    least: 0,
    most: 0,
};

const CANVAS_CONTENT: Content = Content {
    properties: &[
        Element::CanvasResources,
        Element::CanvasRenderTransform,
        Element::CanvasClip,
        Element::CanvasOpacityMask,
    ],
    needed: &[],
    rest: &[Element::Path, Element::Glyphs, Element::Canvas],
    least: 0,
    most: MANY,
};

const RESOURCE_DICTIONARY_CONTENT: Content = Content {
    properties: &[],
    needed: &[],
    rest: &[
        Element::ImageBrush,
        Element::LinearGradientBrush,
        Element::RadialGradientBrush,
        Element::VisualBrush,
        Element::SolidColorBrush,
        Element::MatrixTransform,
        Element::PathGeometry,
        Element::Path,
        Element::Glyphs,
        Element::Canvas,
    ],
    least: 0,
    most: MANY,
};

const PATH_GEOMETRY_CONTENT: Content = Content {
    properties: &[Element::PathGeometryTransform],
    needed: &[],
    rest: &[Element::PathFigure],
    least: 0,
    most: MANY,
};

const PATH_FIGURE_CONTENT: Content = Content {
    properties: &[],
    needed: &[],
    rest: &[
        Element::PolyLineSegment,
        Element::PolyBezierSegment,
        Element::ArcSegment,
        Element::PolyQuadraticBezierSegment,
    ],
    least: 0,
    most: MANY,
};

const FIXED_PAGE_CONTENT: Content = Content {
    properties: &[Element::FixedPageResources],
    needed: &[],
    rest: &[Element::Path, Element::Glyphs, Element::Canvas],
    least: 0,
    most: MANY,
};

const FIXED_DOCUMENT_CONTENT: Content =
    Content { properties: &[], needed: &[], rest: &[Element::PageContent], least: 1, most: MANY };

const PAGE_CONTENT_CONTENT: Content = Content {
    properties: &[Element::PageContentLinkTargets],
    needed: &[],
    rest: &[],
    least: 0,
    most: 0,
};

const FIXED_DOCUMENT_SEQUENCE_CONTENT: Content = Content {
    properties: &[],
    needed: &[],
    rest: &[Element::DocumentReference],
    least: 1,
    most: MANY,
};

const LINK_TARGETS_CONTENT: Content =
    Content { properties: &[], needed: &[], rest: &[Element::LinkTarget], least: 1, most: MANY };

const ONE_VISUAL_CONTENT: Content = Content {
    properties: &[],
    needed: &[],
    rest: &[Element::Path, Element::Glyphs, Element::Canvas],
    least: 1,
    most: 1,
};

/// What may stand in an element.
pub(crate) fn content(element: Element) -> Content {
    match element {
        Element::MatrixTransform
        | Element::SolidColorBrush
        | Element::GradientStop
        | Element::PolyLineSegment
        | Element::ArcSegment
        | Element::PolyBezierSegment
        | Element::PolyQuadraticBezierSegment
        | Element::DocumentReference
        | Element::LinkTarget => NOTHING,
        Element::ImageBrush => IMAGE_BRUSH_CONTENT,
        Element::VisualBrush => VISUAL_BRUSH_CONTENT,
        Element::LinearGradientBrush => LINEAR_CONTENT,
        Element::RadialGradientBrush => RADIAL_CONTENT,
        Element::Glyphs => GLYPHS_CONTENT,
        Element::Path => PATH_CONTENT,
        Element::Canvas => CANVAS_CONTENT,
        Element::ResourceDictionary => RESOURCE_DICTIONARY_CONTENT,
        Element::PathGeometry => PATH_GEOMETRY_CONTENT,
        Element::PathFigure => PATH_FIGURE_CONTENT,
        Element::FixedPage => FIXED_PAGE_CONTENT,
        Element::FixedDocument => FIXED_DOCUMENT_CONTENT,
        Element::PageContent => PAGE_CONTENT_CONTENT,
        Element::FixedDocumentSequence => FIXED_DOCUMENT_SEQUENCE_CONTENT,
        Element::PageContentLinkTargets => LINK_TARGETS_CONTENT,
        Element::ImageBrushTransform
        | Element::VisualBrushTransform
        | Element::LinearGradientBrushTransform
        | Element::RadialGradientBrushTransform
        | Element::PathGeometryTransform
        | Element::GlyphsRenderTransform
        | Element::PathRenderTransform
        | Element::CanvasRenderTransform => ONE_MATRIX,
        Element::VisualBrushVisual => ONE_VISUAL_CONTENT,
        Element::LinearGradientBrushGradientStops | Element::RadialGradientBrushGradientStops => {
            Content {
                properties: &[],
                needed: &[],
                rest: &[Element::GradientStop],
                least: 2,
                most: MANY,
            }
        }
        Element::GlyphsClip | Element::PathClip | Element::CanvasClip | Element::PathData => {
            ONE_GEOMETRY
        }
        Element::GlyphsOpacityMask
        | Element::PathOpacityMask
        | Element::CanvasOpacityMask
        | Element::GlyphsFill
        | Element::PathFill
        | Element::PathStroke => ONE_BRUSH,
        Element::CanvasResources | Element::FixedPageResources => ONE_DICTIONARY,
    }
}

/// The attribute that says the same as an `Owner.Property` element.
pub(crate) fn property(element: Element) -> Option<Attribute> {
    match element {
        Element::MatrixTransform
        | Element::SolidColorBrush
        | Element::ImageBrush
        | Element::VisualBrush
        | Element::LinearGradientBrush
        | Element::RadialGradientBrush
        | Element::Glyphs
        | Element::Path
        | Element::Canvas
        | Element::GradientStop
        | Element::ResourceDictionary
        | Element::PathGeometry
        | Element::PathFigure
        | Element::PolyLineSegment
        | Element::ArcSegment
        | Element::PolyBezierSegment
        | Element::PolyQuadraticBezierSegment
        | Element::FixedPage
        | Element::FixedDocument
        | Element::PageContent
        | Element::FixedDocumentSequence
        | Element::DocumentReference
        | Element::LinkTarget
        | Element::PageContentLinkTargets
        | Element::LinearGradientBrushGradientStops
        | Element::RadialGradientBrushGradientStops
        | Element::CanvasResources
        | Element::FixedPageResources => None,
        Element::ImageBrushTransform
        | Element::VisualBrushTransform
        | Element::LinearGradientBrushTransform
        | Element::RadialGradientBrushTransform
        | Element::PathGeometryTransform => Some(Attribute::Transform),
        Element::GlyphsRenderTransform
        | Element::PathRenderTransform
        | Element::CanvasRenderTransform => Some(Attribute::RenderTransform),
        Element::VisualBrushVisual => Some(Attribute::Visual),
        Element::GlyphsClip | Element::PathClip | Element::CanvasClip => Some(Attribute::Clip),
        Element::GlyphsOpacityMask | Element::PathOpacityMask | Element::CanvasOpacityMask => {
            Some(Attribute::OpacityMask)
        }
        Element::GlyphsFill | Element::PathFill => Some(Attribute::Fill),
        Element::PathData => Some(Attribute::Data),
        Element::PathStroke => Some(Attribute::Stroke),
    }
}

/// The element whose content an attribute may name as a resource: `Fill` of a path may name what `Path.Fill` may hold.
pub(crate) fn holder(element: Element, attribute: Attribute) -> Option<Element> {
    match (element, attribute) {
        (Element::ImageBrush, Attribute::Transform) => Some(Element::ImageBrushTransform),
        (Element::VisualBrush, Attribute::Transform) => Some(Element::VisualBrushTransform),
        (Element::LinearGradientBrush, Attribute::Transform) => {
            Some(Element::LinearGradientBrushTransform)
        }
        (Element::RadialGradientBrush, Attribute::Transform) => {
            Some(Element::RadialGradientBrushTransform)
        }
        (Element::PathGeometry, Attribute::Transform) => Some(Element::PathGeometryTransform),
        (Element::Glyphs, Attribute::RenderTransform) => Some(Element::GlyphsRenderTransform),
        (Element::Path, Attribute::RenderTransform) => Some(Element::PathRenderTransform),
        (Element::Canvas, Attribute::RenderTransform) => Some(Element::CanvasRenderTransform),
        (Element::VisualBrush, Attribute::Visual) => Some(Element::VisualBrushVisual),
        (Element::Glyphs, Attribute::Clip) => Some(Element::GlyphsClip),
        (Element::Path, Attribute::Clip) => Some(Element::PathClip),
        (Element::Canvas, Attribute::Clip) => Some(Element::CanvasClip),
        (Element::Glyphs, Attribute::OpacityMask) => Some(Element::GlyphsOpacityMask),
        (Element::Path, Attribute::OpacityMask) => Some(Element::PathOpacityMask),
        (Element::Canvas, Attribute::OpacityMask) => Some(Element::CanvasOpacityMask),
        (Element::Glyphs, Attribute::Fill) => Some(Element::GlyphsFill),
        (Element::Path, Attribute::Fill) => Some(Element::PathFill),
        (Element::Path, Attribute::Data) => Some(Element::PathData),
        (Element::Path, Attribute::Stroke) => Some(Element::PathStroke),
        (_, _) => None,
    }
}
