//! Pages as trees: what the schema allows, what it does not, and what markup compatibility leaves of a page.

#![expect(clippy::unwrap_used, clippy::panic, reason = "tests: a failure is a panic")]

mod common;

use common::zips::file;
use common::{MS, Parts, page};
use mainsheet_xps_syntax::{Attribute, Element, Error, Meter, NodeId, Package, Page, Tree, Value};

/// The namespace of ECMA-388's dialect.
const OPEN: &str = "http://schemas.openxps.org/oxps/v1.0";

fn read(markup: &str) -> Result<Page, Error> {
    let data = Parts::new(MS, &[markup]).write();
    Package::open(&data, &mut Meter::new(1 << 30))?.page(0, &mut Meter::new(1 << 30))
}

/// The rule by which a page with this content is refused.
fn rule(content: &str) -> &'static str {
    match read(&page(content)) {
        Err(Error::Refused(rule)) => rule,
        other => panic!("not refused: {content}: {other:?}"),
    }
}

/// The elements in the root, by name, and those in them.
fn shape(tree: &Tree, id: NodeId) -> String {
    let inside: Vec<_> = tree
        .children(id)
        .map(|(id, element)| match (element, tree.attribute(id, Attribute::Name)) {
            (Element::Canvas, name) => format!("{}({})", name.unwrap_or("canvas"), shape(tree, id)),
            (_, Some(name)) => name.to_owned(),
            (element, None) => format!("{element:?}"),
        })
        .collect();
    inside.join(" ")
}

fn shape_of(content: &str) -> String {
    let page = read(&page(content)).unwrap();
    shape(&page.tree, page.root)
}

/// The least that can stand where a brush must.
const BRUSH: &str = "<SolidColorBrush Color='#112233'/>";

#[test]
fn a_page_is_a_tree_with_all_that_was_said() {
    let page = read(&page(
        "<Path Name='a' Data='M 0,0' Fill='#112233'/><Canvas Name='c'><Path><Path.Fill><SolidColorBrush Color='#445566'/>\
         </Path.Fill></Path></Canvas><!-- no --><?pi no?>",
    ))
    .unwrap();
    let (tree, root) = (&page.tree, page.root);
    assert!(tree.part(root).is_some());
    assert_eq!(tree.element(root), Some(Element::FixedPage));
    assert_eq!(tree.attribute(root, Attribute::Width), Some("100"));
    assert_eq!(tree.attribute(root, Attribute::Fill), None);
    assert_eq!(shape(tree, root), "a c(Path)");
    let (path, _) = tree.children(root).next().unwrap();
    assert_eq!(tree.value(path, Attribute::Fill), Some(Value::Text("#112233")));
    assert_eq!(tree.value(path, Attribute::Stroke), None);
    let (canvas, _) = tree.children(root).nth(1).unwrap();
    let (inner, _) = tree.children(canvas).next().unwrap();
    // Said by an element, it is the brush in it.
    let Some(Value::Node(brush)) = tree.value(inner, Attribute::Fill) else { panic!("no brush") };
    assert_eq!(tree.element(brush), Some(Element::SolidColorBrush));
    assert_eq!(tree.attribute(brush, Attribute::Color), Some("#445566"));
    assert_eq!(tree.attribute(inner, Attribute::Fill), None);
}

#[test]
fn both_dialects_are_read_and_not_mixed() {
    let open = page("<Path/>").replace(MS, OPEN);
    let read_as = |namespace: &str, markup: &str| {
        let data = Parts::new(namespace, &[markup]).write();
        Package::open(&data, &mut Meter::new(1 << 30))
            .unwrap()
            .page(0, &mut Meter::new(1 << 30))
            .map(|_| ())
    };
    assert_eq!(read_as(OPEN, &open), Ok(()));
    assert_eq!(read_as(MS, &open), Err(Error::Refused("an element that is not known")));
    assert_eq!(read_as(OPEN, &page("")), Err(Error::Refused("an element that is not known")));
}

#[test]
fn nothing_is_said_twice_or_out_of_place() {
    let twice = "a property given twice, or out of its place";
    let fill = format!("<Path.Fill>{BRUSH}</Path.Fill>");
    assert_eq!(rule(&format!("<Path Fill='#112233'>{fill}</Path>")), twice);
    assert_eq!(rule(&format!("<Path>{fill}{fill}</Path>")), twice);
    let clip = "<Path.Clip><PathGeometry Figures='M 0,0'/></Path.Clip>";
    assert_eq!(rule(&format!("<Path>{fill}{clip}</Path>")), twice);
    assert_eq!(rule("<Canvas><Path/><Canvas.Clip><PathGeometry/></Canvas.Clip></Canvas>"), twice);
    let place = "an element where it may not be";
    for content in [
        "<SolidColorBrush Color='#112233'/>",
        "<Path><Path/></Path>",
        "<Glyphs.Fill/>",
        &format!("<Path><Glyphs.Fill>{BRUSH}</Glyphs.Fill></Path>"),
        &format!("<Path><Path.Fill>{BRUSH}{BRUSH}</Path.Fill></Path>"),
        "<Path><Path.Data><PathGeometry Figures='M 0,0'><PathFigure StartPoint='0,0'/></PathGeometry></Path.Data></Path>",
    ] {
        assert_eq!(rule(content), place, "{content}");
    }
    let lacks = "an element that lacks something";
    for content in [
        "<Path><Path.Fill/></Path>",
        "<Path><Path.Fill><LinearGradientBrush MappingMode='Absolute' StartPoint='0,0' EndPoint='1,1'/></Path.Fill></Path>",
        "<Path><Path.Fill><LinearGradientBrush MappingMode='Absolute' StartPoint='0,0' EndPoint='1,1'>\
         <LinearGradientBrush.GradientStops><GradientStop Offset='0' Color='#112233'/></LinearGradientBrush.GradientStops>\
         </LinearGradientBrush></Path.Fill></Path>",
    ] {
        assert_eq!(rule(content), lacks, "{content}");
    }
    // As a sample of Microsoft's own has it.
    assert_eq!(shape_of("<FixedPage.Resources/><Path/>"), "FixedPageResources Path");
}

#[test]
fn what_the_schema_does_not_know_is_refused() {
    assert_eq!(rule("<Rectangle/>"), "an element that is not known");
    assert_eq!(rule("<v:Path/>"), "an element that is not known");
    assert_eq!(rule("<Path xmlns=''/>"), "an element that is not known");
    let attribute = "an attribute that is not known";
    for content in [
        "<Path Colour='#112233'/>",
        "<Path v:Fill='#112233'/>",
        "<Path xml:id='a'/>",
        "<Path x:Name='a'/>",
        "<Canvas Stretch='Fill'/>",
        "<Canvas><Canvas.Resources><ResourceDictionary x:Key='a'/></Canvas.Resources></Canvas>",
    ] {
        assert_eq!(rule(content), attribute, "{content}");
    }
    let picture = "MappingMode='Absolute' ImageSource='a.png' Viewbox='0,0,1,1' Viewport='0,0,1,1' ViewboxUnits='Absolute' ViewportUnits='Absolute'";
    let brush = |attributes: &str| {
        format!("<Path><Path.Fill><ImageBrush {attributes}/></Path.Fill></Path>")
    };
    assert_eq!(rule(&brush(picture)), attribute);
    let picture = picture.replace("MappingMode='Absolute' ", "");
    assert_eq!(shape_of(&brush(&format!("Stretch='Fill' {picture}"))), "Path");
    let missing = "an attribute that must be there is not";
    assert_eq!(rule(&brush(&picture.replace("Viewbox='0,0,1,1' ", ""))), missing);
    assert_eq!(rule("<Glyphs FontUri='a' OriginX='0' OriginY='0'/>"), missing);
    let without = page("").replace("xml:lang='und'", "");
    assert_eq!(read(&without).unwrap_err(), Error::Refused(missing));
    for (space, is_right) in [("preserve", true), ("default", true), ("none", false)] {
        assert_eq!(
            read(&page(&format!("<Path xml:space='{space}'/>"))).is_ok(),
            is_right,
            "{space}"
        );
    }
    assert_eq!(rule("<Path x:Key='a'/>"), "a resource without a name, or a name on what is none");
    let silent = "letters that say nothing";
    for says in ["", "UnicodeString=''", "UnicodeString='{}'", "Indices=''", "Indices=',50'"] {
        assert_eq!(
            rule(&format!(
                "<Glyphs FontUri='a' OriginX='0' OriginY='0' FontRenderingEmSize='1' {says}/>"
            )),
            silent
        );
    }
    assert_eq!(rule("text"), "text between elements");
    assert_eq!(rule("<Path>&#65;</Path>"), "text between elements");
    let value = "a value that cannot be read";
    for content in [
        "Fill='red'",
        "Opacity='1.1'",
        "StrokeThickness='-1'",
        "StrokeMiterLimit='.5'",
        "Data='L 0,0'",
        "Name='1a'",
    ] {
        assert_eq!(rule(&format!("<Path {content}/>")), value, "{content}");
    }
    assert_eq!(read(&page("").replace("'100'", "'0.5'")).unwrap_err(), Error::Refused(value));
    let other = read("<Canvas xmlns='http://schemas.microsoft.com/xps/2005/06'/>").unwrap_err();
    assert_eq!(other, Error::Refused("a part with another element than its own"));
    let typed = format!("<!DOCTYPE FixedPage []>{}", page(""));
    assert_eq!(read(&typed).unwrap_err(), Error::Refused("a document type"));
}

#[test]
fn markup_is_utf_8_or_utf_16() {
    let text = page("<Path Name='é'/>");
    let read_bytes = |bytes: &[u8]| {
        let mut parts = Parts::new(MS, &[""]);
        parts.others = vec![file("d/p/1.fpage", bytes)];
        let data = parts.write();
        let page = Package::open(&data, &mut Meter::new(1 << 30))
            .unwrap()
            .page(0, &mut Meter::new(1 << 30))?;
        Ok(shape(&page.tree, page.root))
    };
    let little: Vec<u8> =
        "\u{feff}".encode_utf16().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    let big: Vec<u8> =
        "\u{feff}".encode_utf16().chain(text.encode_utf16()).flat_map(u16::to_be_bytes).collect();
    let unmarked: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    for bytes in
        [text.as_bytes(), &unmarked, &[b"\xEF\xBB\xBF", text.as_bytes()].concat(), &little, &big]
    {
        assert_eq!(read_bytes(bytes), Ok("é".to_owned()));
    }
    let latin = [b"<?xml version='1.0' encoding='iso-8859-1'?>", page("").as_bytes()].concat();
    assert_eq!(read_bytes(&latin), Err(Error::Refused("markup that is neither UTF-8 nor UTF-16")));
    assert!(matches!(read_bytes(&[text.as_bytes(), b"\xFF"].concat()), Err(Error::Xml(_))));
}

fn glyphs(more: &str) -> String {
    format!(
        "<Glyphs FontUri='a' FontRenderingEmSize='1' OriginX='0' OriginY='0' UnicodeString='a' {more}/>"
    )
}

fn figure(inside: &str) -> String {
    format!(
        "<Path><Path.Data><PathGeometry><PathFigure StartPoint='0,0'>{inside}</PathFigure></PathGeometry></Path.Data></Path>"
    )
}

fn path(name: &str, value: &str) -> String {
    format!("<Path {name}='{value}'/>")
}

fn arc(size: &str, sweep: &str) -> String {
    figure(&format!(
        "<ArcSegment Point='1,1' Size='{size}' RotationAngle='0' IsLargeArc='true' SweepDirection='{sweep}'/>"
    ))
}

fn picture(units: &str, tile: &str) -> String {
    format!(
        "<Path><Path.Fill><ImageBrush ImageSource='a' Viewbox='0,0,1,1' Viewport='0,0,1,1' ViewboxUnits='{units}' \
         ViewportUnits='Absolute' TileMode='{tile}'/></Path.Fill></Path>"
    )
}

fn gradient(spread: &str, mode: &str) -> String {
    let stop = "<GradientStop Offset='0' Color='#112233'/>";
    format!(
        "<Path><Path.Fill><LinearGradientBrush MappingMode='Absolute' StartPoint='0,0' EndPoint='1,1' SpreadMethod='{spread}' \
         ColorInterpolationMode='{mode}'><LinearGradientBrush.GradientStops>{stop}{stop}</LinearGradientBrush.GradientStops>\
         </LinearGradientBrush></Path.Fill></Path>"
    )
}

#[test]
fn values_that_the_schema_has_are_taken() {
    let right = [
        path("Opacity", "0"),
        path("Opacity", " 1 "),
        path("StrokeMiterLimit", "1"),
        path("StrokeThickness", "0"),
        path("Name", "_é1"),
        path("Name", "a\u{301}"),
        path("SnapsToDevicePixels", "true"),
        path("SnapsToDevicePixels", "false"),
        path("RenderTransform", "1,0,0,1,0,0"),
        path("StrokeDashArray", "1 2"),
        path("StrokeLineJoin", "Miter"),
        path("StrokeLineJoin", "Bevel"),
        path("StrokeLineJoin", "Round"),
        path("StrokeDashCap", "Flat"),
        path("StrokeDashCap", "Triangle"),
        path("StrokeStartLineCap", "Square"),
        path("StrokeEndLineCap", "Round"),
        "<Canvas RenderOptions.EdgeMode='Aliased'/>".to_owned(),
        glyphs("BidiLevel='61' CaretStops='0aF'"),
        glyphs(&format!("Indices='1{}'", ";1".repeat(4999))),
        glyphs("StyleSimulations='None'"),
        glyphs("StyleSimulations='ItalicSimulation'"),
        glyphs("StyleSimulations='BoldSimulation'"),
        glyphs("StyleSimulations='BoldItalicSimulation'"),
        figure("<PolyLineSegment Points='1,1'/>"),
        figure("<PolyBezierSegment Points='1,1 2,2 3,3 4,4 5,5 6,6'/>"),
        figure("<PolyQuadraticBezierSegment Points='1,1 2,2'/>"),
        arc("0,1", "Clockwise"),
        arc("1,1", "Counterclockwise"),
        picture("Absolute", "None"),
        picture("Absolute", "Tile"),
        picture("Absolute", "FlipX"),
        picture("Absolute", "FlipY"),
        picture("Absolute", "FlipXY"),
        gradient("Pad", "SRgbLinearInterpolation"),
        gradient("Reflect", "ScRgbLinearInterpolation"),
        gradient("Repeat", "SRgbLinearInterpolation"),
        "<Path><Path.Data><PathGeometry FillRule='EvenOdd' Figures='M 0,0'/></Path.Data></Path>"
            .to_owned(),
        "<Path><Path.Data><PathGeometry FillRule='NonZero'/></Path.Data></Path>".to_owned(),
    ];
    for content in right {
        let result = read(&page(&content));
        assert!(result.is_ok(), "{content}: {:?}", result.err());
    }
}

#[test]
fn values_that_it_does_not_have_are_refused() {
    let wrong = [
        path("Opacity", "-0.1"),
        path("StrokeMiterLimit", "0.99"),
        path("Name", "a-b"),
        path("Name", ""),
        path("SnapsToDevicePixels", "True"),
        path("RenderTransform", "1,0,0,1"),
        path("StrokeDashArray", "1"),
        path("StrokeLineJoin", "Mitre"),
        path("StrokeDashCap", "Butt"),
        path("StrokeStartLineCap", "flat"),
        path("OpacityMask", "#112233"),
        path("Fill", "{Other a}"),
        "<Canvas RenderOptions.EdgeMode='Smooth'/>".to_owned(),
        glyphs("BidiLevel='62'"),
        glyphs("BidiLevel='1.0'"),
        glyphs("BidiLevel='-1'"),
        glyphs("CaretStops='g'"),
        glyphs("Indices='a'"),
        glyphs(&format!("Indices='1{}'", ";1".repeat(5000))),
        glyphs("StyleSimulations='Bold'"),
        figure("<PolyLineSegment Points='1'/>"),
        figure("<PolyBezierSegment Points='1,1 2,2 3,3 4,4'/>"),
        figure("<PolyQuadraticBezierSegment Points='1,1 2,2 3,3'/>"),
        figure(&format!("<PolyLineSegment Points='1,1{}'/>", " 1,1".repeat(100_000))),
        arc("-1,1", "Clockwise"),
        arc("1,1", "clockwise"),
        picture("RelativeToBoundingBox", "None"),
        picture("Absolute", "Flip"),
        gradient("Mirror", "SRgbLinearInterpolation"),
        gradient("Pad", "Linear"),
        "<Path><Path.Data><PathGeometry FillRule='0' Figures='M 0,0'/></Path.Data></Path>"
            .to_owned(),
        "<Path><Path.Data><PathGeometry Figures='F1 M 0,0'/></Path.Data></Path>".to_owned(),
    ];
    for content in wrong {
        assert_eq!(rule(&content), "a value that cannot be read", "{content}");
    }
    let margins =
        |value: &str| read(&page("").replace("Width=", &format!("ContentBox='{value}' Width=")));
    assert!(margins("0,0,5,5").is_ok());
    assert_eq!(margins("-1,0,5,5").unwrap_err(), Error::Refused("a value that cannot be read"));
}

/// Two resources of a page: a brush and a figure.
fn with_resources(inside: &str, content: &str) -> String {
    format!(
        "<FixedPage.Resources><ResourceDictionary>{inside}</ResourceDictionary></FixedPage.Resources>{content}"
    )
}

/// The colour a path's fill has in the end.
fn fill_of(page: &Page, path: &str) -> String {
    fn find(tree: &Tree, id: NodeId, name: &str) -> Option<NodeId> {
        tree.children(id).find_map(|(id, _)| {
            if tree.attribute(id, Attribute::Name) == Some(name) {
                Some(id)
            } else {
                find(tree, id, name)
            }
        })
    }
    let path = find(&page.tree, page.root, path).unwrap();
    let Some(Value::Node(brush)) = page.tree.value(path, Attribute::Fill) else {
        panic!("no brush")
    };
    page.tree.attribute(brush, Attribute::Color).unwrap().to_owned()
}

#[test]
fn resources_are_found_from_the_nearest_outwards() {
    let brush =
        |key: &str, colour: &str| format!("<SolidColorBrush x:Key='{key}' Color='{colour}'/>");
    let inner = format!(
        "<Canvas><Canvas.Resources><ResourceDictionary>{}</ResourceDictionary></Canvas.Resources>\
         <Path Name='inside' Fill='{{StaticResource a}}'/><Path Name='outer' Fill='{{StaticResource b}}'/></Canvas>",
        brush("a", "#000002")
    );
    let content = format!("{inner}<Path Name='after' Fill='{{StaticResource a}}'/>");
    let two = format!("{}{}", brush("b", "#000003"), brush("a", "#000001"));
    let page = read(&page(&with_resources(&two, &content))).unwrap();
    assert_eq!(fill_of(&page, "inside"), "#000002");
    assert_eq!(fill_of(&page, "outer"), "#000003");
    assert_eq!(fill_of(&page, "after"), "#000001");
    let path = "<Path Fill='{StaticResource a}'/>";
    let missing = "a resource that is not there";
    assert_eq!(rule(path), missing);
    assert_eq!(rule(&with_resources(&brush("A", "#000001"), path)), missing);
    // Not one that comes later, and not itself.
    let visual = "<VisualBrush x:Key='a' Viewbox='0,0,1,1' Viewport='0,0,1,1' ViewboxUnits='Absolute' ViewportUnits='Absolute'>\
                  <VisualBrush.Visual><Path Fill='{StaticResource a}'/></VisualBrush.Visual></VisualBrush>";
    assert_eq!(rule(&with_resources(visual, "")), missing);
    let two = format!("{}{}", brush("a", "#000001"), brush("a", "#000001"));
    assert_eq!(rule(&with_resources(&two, "")), "two resources of one name");
    assert_eq!(
        rule(&with_resources(BRUSH, "")),
        "a resource without a name, or a name on what is none"
    );
    let figure = "<PathGeometry x:Key='a' Figures='M 0,0'/>";
    assert_eq!(rule(&with_resources(figure, path)), "a resource of another kind than is asked for");
    assert_eq!(
        shape_of(&with_resources(figure, "<Path Data='{StaticResource a}'/>")),
        "FixedPageResources Path"
    );
}

#[test]
fn a_dictionary_may_be_a_part_of_its_own() {
    let dictionary = |inside: &str| {
        format!(
            "<ResourceDictionary xmlns='{MS}' xmlns:x='{MS}/resourcedictionary-key'>{inside}</ResourceDictionary>"
        )
    };
    let brush = "<SolidColorBrush x:Key='a' Color='#00000A'/>";
    let read_with = |source: &str, part: &str, inside: &str| {
        let content = format!(
            "<FixedPage.Resources><ResourceDictionary Source='{source}'>{inside}</ResourceDictionary></FixedPage.Resources>\
             <Path Name='p' Fill='{{StaticResource a}}'/>"
        );
        let mut parts = Parts::new(MS, &[&page(&content)]);
        parts.others.push(file("d/r/a.dict", part.as_bytes()));
        parts.others.push(file("d/r/a.png", part.as_bytes()));
        let data = parts.write();
        let package = Package::open(&data, &mut Meter::new(1 << 30)).unwrap();
        let page = package.page(0, &mut Meter::new(1 << 30))?;
        Ok(fill_of(&page, "p"))
    };
    for source in ["/d/r/a.dict", "../r/a.dict", "/D/R/A.DICT", "/d/%72/a.dict"] {
        assert_eq!(read_with(source, &dictionary(brush), ""), Ok("#00000A".to_owned()), "{source}");
    }
    let whole = dictionary(brush);
    assert_eq!(
        read_with("/d/r/b.dict", &whole, ""),
        Err(Error::Missing("a dictionary of resources"))
    );
    assert_eq!(
        read_with("http://a/b.dict", &whole, ""),
        Err(Error::Missing("a dictionary of resources"))
    );
    let kind = Err(Error::Refused("a part that is not of the type it has to be"));
    assert_eq!(read_with("/d/r/a.png", &whole, ""), kind);
    let both = Err(Error::Refused("an element where it may not be"));
    assert_eq!(read_with("/d/r/a.dict", &whole, &brush.replace('a', "b")), both);
    let again = whole.replace("<ResourceDictionary ", "<ResourceDictionary Source='/d/r/a.dict' ");
    let name = Err(Error::Refused("a dictionary that names another, and is a part of its own"));
    assert_eq!(read_with("/d/r/a.dict", &again, ""), name);
    let deeper = "<Canvas x:Key='c'><Canvas.Resources><ResourceDictionary Source='/d/r/a.dict'/></Canvas.Resources></Canvas>";
    assert_eq!(read_with("/d/r/a.dict", &dictionary(deeper), ""), name);
    // What is in it may have dictionaries of its own, whose names are nobody else's (found by a reviewer: the page was
    // painted in the inner colour).
    let own = |key: &str| {
        let inner = "<Canvas.Resources><ResourceDictionary><SolidColorBrush x:Key='a' Color='#00000B'/></ResourceDictionary></Canvas.Resources>";
        format!("<Canvas x:Key='{key}'>{inner}<Path Fill='{{StaticResource a}}'/></Canvas>")
    };
    let after = dictionary(&format!("{brush}{}{}", own("c"), own("d")));
    assert_eq!(read_with("/d/r/a.dict", &after, ""), Ok("#00000A".to_owned()));
    let missing = Err(Error::Refused("a resource that is not there"));
    assert_eq!(read_with("/d/r/a.dict", &dictionary(&own("c")), ""), missing);
}

#[test]
fn a_dictionary_of_its_own_sees_nothing_of_the_page() {
    let read_with = |inside: &str| {
        let content = "<FixedPage.Resources><ResourceDictionary><SolidColorBrush x:Key='a' Color='#00000A'/></ResourceDictionary></FixedPage.Resources>\
             <Canvas><Canvas.Resources><ResourceDictionary Source='/a.dict'/></Canvas.Resources>\
             <Path Name='p' Fill='{StaticResource a}'/></Canvas>";
        let mut parts = Parts::new(MS, &[&page(content)]);
        let dictionary = format!(
            "<ResourceDictionary xmlns='{MS}' xmlns:x='{MS}/resourcedictionary-key'>{inside}</ResourceDictionary>"
        );
        parts.others.push(file("a.dict", dictionary.as_bytes()));
        let data = parts.write();
        Package::open(&data, &mut Meter::new(1 << 30))?
            .page(0, &mut Meter::new(1 << 30))
            .map(|page| fill_of(&page, "p"))
    };
    // The page's own is in sight again behind it.
    assert_eq!(read_with(""), Ok("#00000A".to_owned()));
    let uses = "<Path x:Key='b' Fill='{StaticResource a}'/>";
    assert_eq!(read_with(uses), Err(Error::Refused("a resource that is not there")));
    // Its own, those before it, it does see.
    let brush = "<SolidColorBrush x:Key='a' Color='#00000B'/>";
    assert_eq!(read_with(&format!("{brush}{uses}")), Ok("#00000B".to_owned()));
}

#[test]
fn of_choices_the_first_that_is_understood_is_taken() {
    let choices = |inside: &str| {
        format!("<mc:AlternateContent xmlns:o='{MS}'>{inside}</mc:AlternateContent>")
    };
    let choice = |requires: &str, name: &str| {
        format!("<mc:Choice Requires='{requires}'><Path Name='{name}'/></mc:Choice>")
    };
    let fallback = "<mc:Fallback><Path Name='f'/><Path Name='g'/></mc:Fallback>";
    let (known, unknown) = (choice("o", "a"), choice("o v", "b"));
    for (inside, wanted) in [
        (format!("{known}{unknown}{fallback}"), "a"),
        (format!("{unknown}{known}{fallback}"), "a"),
        (format!("{known}{known}"), "a"),
        (format!("{unknown}{fallback}"), "f g"),
        (unknown.clone(), ""),
        // Nobody looks at what is not taken.
        ("<mc:Choice Requires='v'>text<Nonsense a='1'/></mc:Choice><mc:Fallback/>".to_owned(), ""),
        (
            format!(
                "<mc:Choice Requires='o'>{}</mc:Choice>",
                choices(&format!("{unknown}{fallback}"))
            ),
            "f g",
        ),
    ] {
        assert_eq!(shape_of(&choices(&inside)), wanted, "{inside}");
        assert_eq!(
            shape_of(&format!("<Canvas Name='c'>{}</Canvas>", choices(&inside))),
            format!("c({wanted})")
        );
    }
    let order = "choices out of their order";
    for inside in [
        String::new(),
        fallback.to_owned(),
        format!("{known}{fallback}{known}"),
        format!("{known}{fallback}{fallback}"),
        format!("<mc:Else/>{known}"),
    ] {
        assert_eq!(rule(&choices(&inside)), order, "{inside}");
    }
    assert_eq!(rule("<mc:Choice Requires='v'/>"), order);
    assert_eq!(rule(&choices(&format!("<Path/>{known}"))), "something between choices");
    assert_eq!(rule(&choices(&choice("", "a"))), "a choice that requires nothing");
    assert_eq!(rule(&choices(&choice("w", "a"))), "a prefix that stands for nothing");
    assert_eq!(shape_of(&choices(&choice("mc o", "a"))), "a");
    // Attributes on these say nothing that is known.
    let unknown = "an attribute that is not known";
    assert_eq!(
        rule("<mc:AlternateContent Name='a'><mc:Choice Requires='v'/></mc:AlternateContent>"),
        unknown
    );
    assert_eq!(
        rule("<mc:AlternateContent xml:lang='a'><mc:Choice Requires='v'/></mc:AlternateContent>"),
        unknown
    );
    for wrong in ["Requires='v' Name='a'", "Requires='v' v:a='a'"] {
        assert_eq!(rule(&choices(&format!("<mc:Choice {wrong}/>"))), unknown, "{wrong}");
    }
    assert_eq!(rule(&choices(&format!("{known}<mc:Fallback Requires='v'/>"))), unknown);
    // What a choice says must be understood must be, whether it is taken or not.
    for requires in ["v", "o"] {
        let must =
            format!("<mc:Choice Requires='{requires}' mc:MustUnderstand='v'/><mc:Fallback/>");
        assert_eq!(rule(&choices(&must)), "it must be understood, and is not");
    }
    // The schema holds for what is left.
    let two = choices(&format!("<mc:Choice Requires='o'>{BRUSH}{BRUSH}</mc:Choice>"));
    assert_eq!(
        rule(&format!("<Path><Path.Fill>{two}</Path.Fill></Path>")),
        "an element where it may not be"
    );
}

#[test]
fn a_whole_page_may_be_a_choice() {
    let whole = |inside: &str| {
        format!(
            "<mc:AlternateContent xmlns:mc='http://schemas.openxmlformats.org/markup-compatibility/2006' xmlns:v='urn:other' \
             xmlns:o='{MS}'><mc:Choice Requires='v'><v:Page/></mc:Choice><mc:Fallback>{inside}</mc:Fallback></mc:AlternateContent>"
        )
    };
    let one = page("<Path Name='a'/>");
    let read_page = read(&whole(&one)).unwrap();
    assert_eq!(shape(&read_page.tree, read_page.root), "a");
    let two = read(&whole(&format!("{one}{one}"))).unwrap_err();
    assert_eq!(two, Error::Refused("a part with another element than its own"));
    assert_eq!(read(&whole("")).unwrap_err(), Error::Refused("a part without its element"));
}

#[test]
fn what_may_be_ignored_is_where_it_says_so() {
    let ignoring = |more: &str, inside: &str| {
        format!("<Canvas Name='c' mc:Ignorable='v' {more}>{inside}</Canvas>")
    };
    let inside = "<v:Extra><Path Name='x'/>text</v:Extra><Path Name='a' v:More='1'/>";
    assert_eq!(shape_of(&ignoring("", inside)), "c(a)");
    assert_eq!(shape_of(&ignoring("v:Self='1'", "")), "c()");
    let through = inside.replace("text", "");
    assert_eq!(shape_of(&ignoring("mc:ProcessContent='v:Extra'", &through)), "c(x a)");
    assert_eq!(shape_of(&ignoring("mc:ProcessContent='v:*'", &through)), "c(x a)");
    assert_eq!(shape_of(&ignoring("mc:ProcessContent='v:Other'", &through)), "c(a)");
    // Only there, and not behind it.
    let behind = format!("{}<v:Extra/>", ignoring("", ""));
    assert_eq!(rule(&behind), "an element that is not known");
    let behind = "<Path v:a='1' mc:Ignorable='v'/><Path v:a='1'/>";
    assert_eq!(rule(behind), "an attribute that is not known");
    // In what is passed over, it is not said for what comes after.
    let passed =
        ignoring("", "<v:Extra mc:Ignorable='w' xmlns:w='urn:w'/><w:More xmlns:w='urn:w'/>");
    assert_eq!(rule(&passed), "an element that is not known");
    assert_eq!(rule("<Canvas mc:Ignorable='w'/>"), "a prefix that stands for nothing");
    assert_eq!(
        rule("<Canvas mc:Other='v'/>"),
        "an attribute of markup compatibility that is not known"
    );
    let kept = "content to be kept of what is not to be ignored";
    assert_eq!(rule("<Canvas mc:ProcessContent='v:a'/>"), kept);
    assert_eq!(shape_of("<Canvas mc:ProcessContent='v:a' mc:Ignorable='v'/>"), "canvas()");
    assert_eq!(rule("<Canvas mc:MustUnderstand='v'/>"), "it must be understood, and is not");
    assert_eq!(
        rule("<Canvas mc:Ignorable='v' mc:MustUnderstand='v'/>"),
        "it must be understood, and is not"
    );
    assert_eq!(shape_of("<Canvas mc:MustUnderstand='x' mc:PreserveElements='v:a'/>"), "canvas()");
    // Said on what is passed over, it is no concern of ours.
    for more in ["mc:MustUnderstand='v'", "mc:Other='v'", "mc:PreserveElements='w:a'"] {
        assert_eq!(shape_of(&ignoring("", &format!("<v:Extra {more}/>"))), "c()", "{more}");
    }
    assert_eq!(
        shape_of(&ignoring("", "<v:Extra mc:ProcessContent='v:Extra'><Path Name='x'/></v:Extra>")),
        "c(x)"
    );
    // But only there: the next one like it is passed over whole.
    let two = "<v:Extra mc:ProcessContent='v:Extra'/><v:Extra><Path Name='x'/></v:Extra>";
    assert_eq!(shape_of(&ignoring("", two)), "c()");
    assert_eq!(rule("<Canvas mc:PreserveElements='w:a'/>"), "a prefix that stands for nothing");
    // The names of markup compatibility itself are known, as a sample of Microsoft's has it.
    assert_eq!(shape_of("<Canvas mc:MustUnderstand='x mc'/>"), "canvas()");
    // What this program knows is never ignored.
    let own = format!("<Canvas xmlns:o='{MS}' mc:Ignorable='o'><Nonsense/></Canvas>");
    assert_eq!(rule(&own), "an element that is not known");
}

/// The fuzz target's seeds: each a page, with a dictionary behind a zero byte; but for those that are pictures, and say so.
#[test]
#[expect(clippy::disallowed_methods, reason = "a test reads its committed seeds")]
fn the_seeds_are_right_pages() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/seeds/xps");
    let mut count = 0;
    for seed in std::fs::read_dir(dir).unwrap() {
        let path = seed.unwrap().path();
        if path.file_name().unwrap().to_str().unwrap().starts_with("picture-") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let (markup, dictionary) = text.split_once('\0').unwrap_or((&text, ""));
        let mut parts = Parts::new(MS, &[markup]);
        parts.types = parts
            .types
            .replace("Extension='png'", "Extension='d'")
            .replace("image/png", "application/vnd.ms-package.xps-resourcedictionary+xml");
        parts.others.push(file("d/p/a.d", dictionary.as_bytes()));
        let data = parts.write();
        let package = Package::open(&data, &mut Meter::new(1 << 30)).unwrap();
        assert!(package.page(0, &mut Meter::new(1 << 30)).is_ok(), "{}", path.display());
        count += 1;
    }
    assert!(count >= 4, "{count} seeds");
}
