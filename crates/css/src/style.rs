//! What an element looks like: every property that is known, what it says at first, and whether what is within has it too.

use crate::value::{Address, Colour, Em, Length, Paint, Px, Size, Unit, Written};
use crate::{Error, Meter, spend, units};
use std::rc::Rc;

/// An x is so high for the size of its letters, and a zero half as wide: so it is in Liberation Serif, and for fonts that
/// nobody looked into the standard allows about that.
const X_HEIGHT: f64 = 0.459;

/// Units of work for a style, and for each declaration that makes it.
const STYLE_WORK: u64 = 200;
const SET_WORK: u64 = 20;
/// For one that sets every property, twice; and for a step of a transform.
const ALL_WORK: u64 = 900;
const TURN_WORK: u64 = 10;

/// What lengths go by that are not the element's own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Base {
    /// The size of letters that a book has if it says nothing.
    pub letters: Px,
    /// The page's width and height.
    pub page: (Px, Px),
}

/// What a value goes by when it is worked out.
#[derive(Debug)]
pub struct Around<'s> {
    parent: &'s Style,
    /// The size of the element's own letters.
    letters: Em,
    root: Em,
    base: &'s Base,
}

/// A value as it is written, which can be worked out.
pub trait Specified {
    type Computed;
    fn compute(&self, around: &Around<'_>) -> Self::Computed;
}

impl Length {
    fn pixels(self, around: &Around<'_>) -> f64 {
        let unit = match self.unit {
            Unit::Px => 1.0,
            Unit::Em => around.letters.pixels(),
            Unit::Ex => around.letters.pixels() * X_HEIGHT,
            Unit::Ch => around.letters.pixels() / 2.0,
            Unit::Rem => around.root.pixels(),
            Unit::Vw => around.base.page.0.pixels() / 100.0,
            Unit::Vh => around.base.page.1.pixels() / 100.0,
        };
        self.number * unit
    }
}

impl Specified for Length {
    type Computed = Px;
    fn compute(&self, around: &Around<'_>) -> Px {
        Px::cut(self.pixels(around))
    }
}

/// What stands between letters or words.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spacing(pub Length);

impl Specified for Spacing {
    type Computed = Em;
    fn compute(&self, around: &Around<'_>) -> Em {
        Em::new(self.0.pixels(around))
    }
}

impl Specified for Written {
    type Computed = Size;
    fn compute(&self, around: &Around<'_>) -> Size {
        match self {
            Self::Auto => Size::Auto,
            Self::Length(length) => Size::Fixed(length.compute(around)),
            Self::Percent(percent) => Size::Percent(*percent),
        }
    }
}

impl<A: Specified, B: Specified> Specified for (A, B) {
    type Computed = (A::Computed, B::Computed);
    fn compute(&self, around: &Around<'_>) -> Self::Computed {
        (self.0.compute(around), self.1.compute(around))
    }
}

/// The size of letters as it is written.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FontSize {
    /// So many times what a book has if it says nothing.
    Named(f64),
    /// So many times that of the parent.
    Times(f64),
    Length(Length),
}

impl Specified for FontSize {
    type Computed = Em;
    fn compute(&self, around: &Around<'_>) -> Em {
        Em::new(match self {
            Self::Named(times) => around.base.letters.pixels() * times,
            Self::Times(times) => around.parent.font_size.pixels() * times,
            Self::Length(length) => length.pixels(around),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontWeight {
    Is(u16),
    Bolder,
    Lighter,
}

impl Specified for FontWeight {
    type Computed = u16;
    fn compute(&self, around: &Around<'_>) -> u16 {
        // The steps of CSS Fonts 4 §2.2.1.
        match (self, around.parent.font_weight) {
            (Self::Is(weight), _) => *weight,
            (Self::Bolder, ..350) => 400,
            (Self::Bolder, ..550) => 700,
            (Self::Bolder, weight) => weight.max(900),
            (Self::Lighter, weight @ ..100) => weight,
            (Self::Lighter, ..550) => 100,
            (Self::Lighter, ..750) => 400,
            (Self::Lighter, _) => 700,
        }
    }
}

/// The height of a line as it is written.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WrittenHeight {
    Normal,
    Times(f64),
    Size(Written),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeight {
    /// What the font says.
    Normal,
    /// Of the letters' size, wherever it is inherited to.
    Times(f64),
    Fixed(Px),
}

impl Specified for WrittenHeight {
    type Computed = LineHeight;
    fn compute(&self, around: &Around<'_>) -> LineHeight {
        match self {
            Self::Normal | Self::Size(Written::Auto) => LineHeight::Normal,
            Self::Times(times) => LineHeight::Times(*times),
            // (Other lengths are cut to the part below, and this one is rounded, as browsers have it.)
            Self::Size(Written::Length(length)) => {
                LineHeight::Fixed(Px::new(length.pixels(around)))
            }
            Self::Size(Written::Percent(percent)) => {
                LineHeight::Fixed(Px::new(around.letters.pixels() * percent / 100.0))
            }
        }
    }
}

/// How an element stands to its line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Align<S> {
    Baseline,
    Sub,
    Super,
    Top,
    TextTop,
    Middle,
    Bottom,
    TextBottom,
    /// So much higher; percent of the line's height.
    Raised(S),
}

impl Specified for Align<Written> {
    type Computed = Align<Size>;
    fn compute(&self, around: &Around<'_>) -> Align<Size> {
        match self {
            Self::Baseline => Align::Baseline,
            Self::Sub => Align::Sub,
            Self::Super => Align::Super,
            Self::Top => Align::Top,
            Self::TextTop => Align::TextTop,
            Self::Middle => Align::Middle,
            Self::Bottom => Align::Bottom,
            Self::TextBottom => Align::TextBottom,
            Self::Raised(size) => Align::Raised(size.compute(around)),
        }
    }
}

/// How large a picture behind an element is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BackgroundSize<S> {
    /// As large as covers all, and as large as is seen whole.
    Cover,
    Contain,
    Is(S, S),
}

impl Specified for BackgroundSize<Written> {
    type Computed = BackgroundSize<Size>;
    fn compute(&self, around: &Around<'_>) -> BackgroundSize<Size> {
        match self {
            Self::Cover => BackgroundSize::Cover,
            Self::Contain => BackgroundSize::Contain,
            Self::Is(width, height) => {
                BackgroundSize::Is(width.compute(around), height.compute(around))
            }
        }
    }
}

/// A step of a transform, in the plane, as it is written.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Turn {
    Move(Written, Written),
    Matrix([f64; 6]),
}

/// All steps of a transform together, however many there are: a point of a box goes through `matrix`, and is moved by so much of the box's width
/// and so much of its height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turned {
    pub matrix: [f64; 6],
    pub of_width: (f64, f64),
    pub of_height: (f64, f64),
}

impl Turned {
    /// Where nothing is done.
    pub const STILL: Self = Self {
        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        of_width: (0.0, 0.0),
        of_height: (0.0, 0.0),
    };

    /// This one behind another step, which is done first.
    fn then(self, turn: &Turn, around: &Around<'_>) -> Self {
        let [x_to_x, x_to_y, y_to_x, y_to_y, right, below] = self.matrix;
        let through = |x: f64, y: f64| (x_to_x * x + y_to_x * y, x_to_y * x + y_to_y * y);
        let sum = |one: (f64, f64), other: (f64, f64)| (one.0 + other.0, one.1 + other.1);
        let whole = |across: (f64, f64), down: (f64, f64), by: (f64, f64)| {
            let (right, below) = sum((right, below), by);
            [across.0, across.1, down.0, down.1, right, below]
        };
        match turn {
            Turn::Move(x, y) => {
                // A part of the box, and a length.
                let parts = |size: Size| match size {
                    Size::Auto => (0.0, 0.0),
                    Size::Fixed(px) => (0.0, px.pixels()),
                    Size::Percent(percent) => (percent / 100.0, 0.0),
                };
                let ((wide, x), (high, y)) = (parts(x.compute(around)), parts(y.compute(around)));
                Self {
                    matrix: whole((x_to_x, x_to_y), (y_to_x, y_to_y), through(x, y)),
                    of_width: sum(self.of_width, through(wide, 0.0)),
                    of_height: sum(self.of_height, through(0.0, high)),
                }
            }
            Turn::Matrix(own) => {
                let [xx, xy, yx, yy, moved_x, moved_y] = *own;
                let by = through(moved_x, moved_y);
                Self { matrix: whole(through(xx, xy), through(yx, yy), by), ..self }
            }
        }
    }
}

impl Specified for Rc<[Turn]> {
    type Computed = Option<Turned>;
    fn compute(&self, around: &Around<'_>) -> Option<Turned> {
        let all = self.iter().fold(Turned::STILL, |all, turn| all.then(turn, around));
        (!self.is_empty()).then_some(all)
    }
}

/// Values that come out as they are written.
macro_rules! as_written {
    ($($name:ty),* $(,)?) => {
        $(impl Specified for $name {
            type Computed = Self;
            fn compute(&self, _: &Around<'_>) -> Self {
                self.clone()
            }
        })*
    };
}

/// Words that a property may have for its value.
macro_rules! words {
    ($($(#[$doc:meta])* $name:ident { $($word:ident),* $(,)? })*) => {
        $($(#[$doc])* #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name { $($word),* }
        as_written!($name);)*
    };
}

words! {
    Display {
        None, Block, Inline, InlineBlock, ListItem, Table, InlineTable, TableRow, TableRowGroup, TableHeaderGroup,
        TableFooterGroup, TableCell, TableCaption, TableColumn, TableColumnGroup,
    }
    Position { Static, Relative, Absolute, Fixed }
    Float { None, Left, Right }
    Clear { None, Left, Right, Both }
    /// The last is that of `<center>`: blocks that are narrower than their room stand in the middle too, and not only lines.
    TextAlign { Start, End, Left, Right, Center, Justify, CenterAll }
    TextTransform { None, Capitalize, Uppercase, Lowercase }
    WhiteSpace { Normal, Pre, Nowrap, PreWrap, PreLine }
    Direction { Ltr, Rtl }
    ListStyle {
        None, Disc, Circle, Square, Decimal, DecimalLeadingZero, LowerRoman, UpperRoman, LowerAlpha, UpperAlpha,
        LowerGreek,
    }
    BorderStyle { None, Hidden, Solid, Double, Dotted, Dashed, Groove, Ridge, Inset, Outset }
    /// Before, behind or within what a page may not end, or must.
    PageBreak { Auto, Avoid, Always }
    CaptionSide { Top, Bottom }
}

/// Lines at letters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Decoration {
    pub under: bool,
    pub over: bool,
    pub through: bool,
}

/// A font that is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Family {
    Named(Rc<str>),
    Serif,
    SansSerif,
    Monospace,
    Cursive,
    Fantasy,
}

/// The marks of a quotation, one pair for each depth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Quotes {
    /// As the language has them.
    Auto,
    None,
    Pairs(Rc<[(Rc<str>, Rc<str>)]>),
}

/// What stands before or behind an element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// Nothing: then there is no such box.
    None,
    Parts(Rc<[ContentPart]>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentPart {
    Text(Rc<str>),
    /// The value of the element's attribute.
    Attribute(Rc<str>),
    Picture(Address),
    /// The mark that opens or closes a quotation; or none, but the depth is another.
    OpenQuote {
        is_shown: bool,
    },
    CloseQuote {
        is_shown: bool,
    },
}

as_written!(
    bool,
    u16,
    Colour,
    Paint,
    Decoration,
    Rc<[Family]>,
    Quotes,
    Content,
    Option<Address>,
    Option<i32>,
);

/// Takes what is meant for an inherited property, or for another.
macro_rules! by_group {
    (inherited, $inherited:expr, $own:expr) => {
        $inherited
    };
    (own, $inherited:expr, $own:expr) => {
        $own
    };
}

/// The one list of all properties. Of each: whether it is inherited, its name, its field, how it is written, and what it is
/// at first.
macro_rules! properties {
    ($($(#[$doc:meta])* $group:ident $name:ident $field:ident: $written:ty = $first:expr;)*) => {
        /// All that is known of how an element looks.
        #[derive(Debug, Clone, PartialEq)]
        pub struct Style {
            $($(#[$doc])* pub $field: <$written as Specified>::Computed,)*
            /// Whether the size of the letters goes back to a fixed one: then it is not made smaller for a fixed pitch.
            has_fixed_letters: bool,
        }

        /// A property.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Property { $($name),* }

        /// A property with its value, or with one that any may have.
        #[derive(Debug, Clone, PartialEq)]
        pub enum Set {
            $($name($written),)*
            As(Property, Wide),
            /// Every property but the direction of writing.
            All(Wide),
        }

        impl Property {
            const ALL: &'static [Self] = &[$(Self::$name),*];
        }

        impl Style {
            fn first(base: &Base) -> Self {
                let mut style = Self { $($field: $first,)* has_fixed_letters: false };
                style.font_size = base.letters.into();
                style
            }

            /// What an element is like that nothing is said of.
            fn within(&self, first: &Self) -> Self {
                Self {
                    $($field: by_group!($group, self.$field.clone(), first.$field.clone()),)*
                    has_fixed_letters: self.has_fixed_letters,
                }
            }

            fn take(&mut self, property: Property, wide: Wide, parent: &Self, first: &Self) {
                match property {
                    $(Property::$name => {
                        let from = match wide {
                            Wide::Inherit => parent,
                            Wide::Initial => first,
                            Wide::Unset => by_group!($group, parent, first),
                        };
                        self.$field.clone_from(&from.$field);
                    })*
                }
            }

            fn set(&mut self, set: &Set, around: &Around<'_>, first: &Self) {
                match set {
                    $(Set::$name(value) => self.$field = value.compute(around),)*
                    Set::As(property, wide) => self.take(*property, *wide, around.parent, first),
                    Set::All(wide) => {
                        for property in Property::ALL {
                            // (The letters' size was worked out before.)
                            if !matches!(property, Property::Direction | Property::FontSize) {
                                self.take(*property, *wide, around.parent, first);
                            }
                        }
                    }
                }
            }
        }
    };
}

/// Values that every property may have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wide {
    Inherit,
    Initial,
    /// The one or the other, as the property is inherited or not.
    Unset,
}

/// How wide a border is if nobody says so: `medium`.
pub(crate) const MEDIUM: f64 = 3.0;

properties! {
    inherited Color color: Colour = Colour::BLACK;
    inherited FontFamily font_family: Rc<[Family]> = Rc::from([Family::Serif]);
    inherited FontSize font_size: FontSize = Em::default();
    /// From 1 to 1000: 400 is plain, 700 bold.
    inherited FontWeight font_weight: FontWeight = 400;
    inherited Italic is_italic: bool = false;
    inherited SmallCaps has_small_capitals: bool = false;
    inherited LineHeight line_height: WrittenHeight = LineHeight::Normal;
    inherited LetterSpacing letter_spacing: Spacing = Em::default();
    inherited WordSpacing word_spacing: Spacing = Em::default();
    inherited TextAlign text_align: TextAlign = TextAlign::Start;
    inherited TextIndent text_indent: Written = Size::NONE;
    inherited TextTransform text_transform: TextTransform = TextTransform::None;
    inherited WhiteSpace white_space: WhiteSpace = WhiteSpace::Normal;
    /// Whether a word that is longer than its line is broken; and whether any word may be broken anywhere.
    inherited BreakLong breaks_long_words: bool = false;
    inherited BreakAll breaks_all_words: bool = false;
    inherited Direction direction: Direction = Direction::Ltr;
    inherited ListStyle list_style: ListStyle = ListStyle::Disc;
    inherited ListInside is_list_inside: bool = false;
    inherited Visible is_visible: bool = true;
    inherited BorderCollapse has_collapsed_borders: bool = false;
    /// Between cells: across, and down.
    inherited BorderSpacing border_spacing: (Length, Length) = (Px::default(), Px::default());
    inherited CaptionSide caption_side: CaptionSide = CaptionSide::Top;
    /// How many lines must stay together at the end of a page, and at the beginning of the next.
    inherited Orphans orphans: u16 = 2;
    inherited Widows widows: u16 = 2;
    inherited Quotes quotes: Quotes = Quotes::Auto;
    own Display display: Display = Display::Inline;
    own Position position: Position = Position::Static;
    own Float float: Float = Float::None;
    own Clear clear: Clear = Clear::None;
    own MarginTop margin_top: Written = Size::NONE;
    own MarginRight margin_right: Written = Size::NONE;
    own MarginBottom margin_bottom: Written = Size::NONE;
    own MarginLeft margin_left: Written = Size::NONE;
    own PaddingTop padding_top: Written = Size::NONE;
    own PaddingRight padding_right: Written = Size::NONE;
    own PaddingBottom padding_bottom: Written = Size::NONE;
    own PaddingLeft padding_left: Written = Size::NONE;
    own BorderTopWidth border_top_width: Length = Px::new(MEDIUM);
    own BorderRightWidth border_right_width: Length = Px::new(MEDIUM);
    own BorderBottomWidth border_bottom_width: Length = Px::new(MEDIUM);
    own BorderLeftWidth border_left_width: Length = Px::new(MEDIUM);
    own BorderTopStyle border_top_style: BorderStyle = BorderStyle::None;
    own BorderRightStyle border_right_style: BorderStyle = BorderStyle::None;
    own BorderBottomStyle border_bottom_style: BorderStyle = BorderStyle::None;
    own BorderLeftStyle border_left_style: BorderStyle = BorderStyle::None;
    own BorderTopColor border_top_color: Paint = Paint::Text;
    own BorderRightColor border_right_color: Paint = Paint::Text;
    own BorderBottomColor border_bottom_color: Paint = Paint::Text;
    own BorderLeftColor border_left_color: Paint = Paint::Text;
    own Width width: Written = Size::Auto;
    own Height height: Written = Size::Auto;
    own MinWidth min_width: Written = Size::NONE;
    own MinHeight min_height: Written = Size::NONE;
    /// [`Size::Auto`] is as large as you like.
    own MaxWidth max_width: Written = Size::Auto;
    own MaxHeight max_height: Written = Size::Auto;
    /// Whether a width has the border and what is within it in it.
    own BorderBox is_border_box: bool = false;
    own VerticalAlign vertical_align: Align<Written> = Align::Baseline;
    own BackgroundColor background_color: Paint = Paint::Is(Colour::CLEAR);
    own BackgroundImage background_image: Option<Address> = None;
    /// Across, and down.
    own BackgroundRepeat background_repeat: (bool, bool) = (true, true);
    own BackgroundPosition background_position: (Written, Written) = (Size::Percent(0.0), Size::Percent(0.0));
    own BackgroundSize background_size: BackgroundSize<Written> = BackgroundSize::Is(Size::Auto, Size::Auto);
    own Clipped is_clipped: bool = false;
    own TextDecoration text_decoration: Decoration = Decoration::default();
    own BreakBefore break_before: PageBreak = PageBreak::Auto;
    own BreakAfter break_after: PageBreak = PageBreak::Auto;
    own BreakInside break_inside: PageBreak = PageBreak::Auto;
    own Top top: Written = Size::Auto;
    own Right right: Written = Size::Auto;
    own Bottom bottom: Written = Size::Auto;
    own Left left: Written = Size::Auto;
    own ZIndex z_index: Option<i32> = None;
    own Transform transform: Rc<[Turn]> = None;
    own TransformOrigin transform_origin: (Written, Written) = (Size::Percent(50.0), Size::Percent(50.0));
    own FixedTable is_fixed_table: bool = false;
    own Content content: Content = Content::None;
}

impl Style {
    /// Whether a typewriter's letters are all that is asked for.
    fn is_typewriter(&self) -> bool {
        *self.font_family == [Family::Monospace]
    }
}

/// Works out the styles of a chapter's elements, each from its parent's.
#[derive(Debug)]
pub struct Styler {
    base: Base,
    first: Style,
    /// The size of the root's letters, for `rem`.
    root: Em,
}

impl Styler {
    #[must_use]
    pub fn new(base: Base) -> Self {
        Self { base, first: Style::first(&base), root: base.letters.into() }
    }

    /// What the root is in.
    #[must_use]
    pub fn first(&self) -> &Style {
        &self.first
    }

    /// Says that this was the style of the root.
    pub fn set_root(&mut self, style: &Style) {
        self.root = style.font_size;
    }

    /// The style of an element, or of something of it, below a parent. Of the declarations the later count.
    ///
    /// # Errors
    /// [`Error::WorkLimit`].
    pub fn style<'d>(
        &self,
        parent: &Style,
        sets: impl Iterator<Item = &'d Set> + Clone,
        meter: &mut Meter,
    ) -> Result<Style, Error> {
        spend(meter, STYLE_WORK)?;
        for set in sets.clone() {
            let more = if let Set::Transform(turns) = set {
                units(turns.len(), TURN_WORK)
            } else if matches!(set, Set::All(_)) {
                ALL_WORK
            } else {
                0
            };
            spend(meter, more.saturating_add(SET_WORK))?;
        }
        let mut style = parent.within(&self.first);
        // First the size of the letters, which others go by; its own `em` is the parent's.
        let mut around =
            Around { parent, letters: parent.font_size, root: self.root, base: &self.base };
        for set in sets.clone() {
            if let Set::FontSize(size) = set {
                style.font_size = size.compute(&around);
                style.has_fixed_letters = match size {
                    FontSize::Named(_) => false,
                    FontSize::Times(_) => parent.has_fixed_letters,
                    FontSize::Length(length) => match length.unit {
                        Unit::Em | Unit::Ex | Unit::Ch => parent.has_fixed_letters,
                        Unit::Px | Unit::Rem | Unit::Vw | Unit::Vh => true,
                    },
                };
            } else if let Set::As(Property::FontSize, wide) | Set::All(wide) = set {
                let from = if *wide == Wide::Initial { &self.first } else { parent };
                style.font_size = from.font_size;
                style.has_fixed_letters = from.has_fixed_letters;
            }
            // (Whose letters they are counts below.)
            if matches!(set, Set::FontFamily(_) | Set::As(Property::FontFamily, _) | Set::All(_)) {
                style.set(set, &around, &self.first);
            }
        }
        // All readers show a typewriter's letters at 13 pixels where others have 16, unless their size is a fixed one.
        if !style.has_fixed_letters && style.is_typewriter() != parent.is_typewriter() {
            let times = if style.is_typewriter() { 13.0 / 16.0 } else { 16.0 / 13.0 };
            style.font_size = Em::new(style.font_size.pixels() * times);
        }
        around.letters = style.font_size;
        for set in sets {
            if !matches!(set, Set::FontSize(_) | Set::As(Property::FontSize, _)) {
                style.set(set, &around, &self.first);
            }
        }
        style.settle();
        Ok(style)
    }
}

impl Style {
    /// What follows from other properties (CSS 2.1 §9.7 and §8.5.1).
    fn settle(&mut self) {
        if matches!(self.position, Position::Absolute | Position::Fixed) {
            self.float = Float::None;
        }
        let stands_alone = self.float != Float::None
            || matches!(self.position, Position::Absolute | Position::Fixed);
        if stands_alone {
            self.display = match self.display {
                Display::None => Display::None,
                Display::Table | Display::InlineTable => Display::Table,
                Display::ListItem => Display::ListItem,
                Display::Block
                | Display::Inline
                | Display::InlineBlock
                | Display::TableRow
                | Display::TableRowGroup
                | Display::TableHeaderGroup
                | Display::TableFooterGroup
                | Display::TableCell
                | Display::TableCaption
                | Display::TableColumn
                | Display::TableColumnGroup => Display::Block,
            };
        }
        for (style, width) in [
            (self.border_top_style, &mut self.border_top_width),
            (self.border_right_style, &mut self.border_right_width),
            (self.border_bottom_style, &mut self.border_bottom_width),
            (self.border_left_style, &mut self.border_left_width),
        ] {
            if matches!(style, BorderStyle::None | BorderStyle::Hidden) {
                *width = Px::default();
            } else if *width > Px::default() {
                // As in all readers a line has whole pixels: at least one.
                *width = Px::new(width.pixels().floor().max(1.0));
            }
        }
    }
}
