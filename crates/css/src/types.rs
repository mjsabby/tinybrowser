//! The types of property values: what they have in common, keywords, boxes and grids.
//! Those of text, painting and animation are in the modules within.

pub mod paint;
pub mod text;
pub mod time;

use crate::color::{self, CssColor};
use crate::length::{self, Context, Length, write_number};
use crate::tokens::{Parser, Token, write_ident, write_string};
use std::rc::Rc;
use tb_gfx::Color;

/// A value that can be read, computed, written and animated.
pub trait Css: Clone + PartialEq {
    fn parse(p: &mut Parser) -> Option<Self>;
    /// Turns relative lengths and colours into absolute ones.
    fn computed(&self, _: &Context) -> Self {
        self.clone()
    }
    fn write(&self, out: &mut String);
    /// A value between two; `None` if there is nothing in between. The colour is what
    /// `currentcolor` stands for.
    fn mix(&self, _: &Self, _: f32, _: Color) -> Option<Self> {
        None
    }
}

pub fn to_text(v: &impl Css) -> String {
    let mut s = String::new();
    v.write(&mut s);
    s
}

/// Values separated by commas. An empty list is `none`.
pub type List<T> = Rc<[T]>;

/// Types that come in lists.
pub trait InList: Css {
    const CAN_BE_NONE: bool = false;
    const SEPARATOR: &'static str = ", ";
    fn mix_lists(_: &[Self], _: &[Self], _: f32, _: Color) -> Option<Vec<Self>> {
        None
    }
}

impl<T: InList> Css for List<T> {
    fn parse(p: &mut Parser) -> Option<Self> {
        if T::CAN_BE_NONE && p.word("none") {
            return Some(Rc::new([]));
        }
        if T::SEPARATOR == " " {
            let mut out = vec![T::parse(p)?];
            while let Some(v) = T::parse(p) {
                out.push(v);
            }
            return Some(out.into());
        }
        p.list(T::parse).map(Into::into)
    }
    fn computed(&self, cx: &Context) -> Self {
        self.iter().map(|v| v.computed(cx)).collect()
    }
    fn write(&self, out: &mut String) {
        if self.is_empty() {
            out.push_str("none");
        }
        for (i, v) in self.iter().enumerate() {
            out.push_str(if i > 0 { T::SEPARATOR } else { "" });
            v.write(out);
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        T::mix_lists(self, o, t, c).map(Into::into)
    }
}

/// Mixes lists that repeat until both have the same length, as those of backgrounds.
pub(crate) fn mix_repeating<T: Css>(a: &[T], b: &[T], t: f32, c: Color) -> Option<Vec<T>> {
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let mut n = a.len().max(b.len());
    while !(n.is_multiple_of(a.len()) && n.is_multiple_of(b.len())) {
        n += 1;
        if n > 64 {
            return None;
        }
    }
    (0..n).map(|i| a[i % a.len()].mix(&b[i % b.len()], t, c)).collect()
}

macro_rules! keywords {
    ($($(#[$m:meta])* $name:ident { $($v:ident $s:literal $(| $alias:literal)*),* $(,)? })*) => { $(
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($v),* }
        impl $name {
            pub fn from_name(s: &str) -> Option<Self> {
                $(if s.eq_ignore_ascii_case($s) $(|| s.eq_ignore_ascii_case($alias))* { return Some(Self::$v) })*
                None
            }
            pub fn name(self) -> &'static str {
                match self { $(Self::$v => $s),* }
            }
        }
        impl Css for $name {
            fn parse(p: &mut Parser) -> Option<Self> {
                p.attempt(|p| Self::from_name(&p.ident()?))
            }
            fn write(&self, out: &mut String) {
                out.push_str(self.name());
            }
        }
    )* };
}

keywords! {
    Position { Static "static", Relative "relative", Absolute "absolute", Fixed "fixed", Sticky "sticky" }
    BoxSizing { Content "content-box", Border "border-box" }
    Overflow { Visible "visible", Hidden "hidden", Clip "clip", Scroll "scroll", Auto "auto" | "overlay" }
    Visibility { Visible "visible", Hidden "hidden", Collapse "collapse" }
    Direction { Ltr "ltr", Rtl "rtl" }
    UnicodeBidi {
        Normal "normal", Embed "embed", Isolate "isolate", Override "bidi-override",
        IsolateOverride "isolate-override", Plaintext "plaintext",
    }
    /// The last is for table headings: centred unless something else was inherited.
    TextAlign {
        Start "start", End "end", Left "left", Right "right", Center "center", Justify "justify",
        MatchParent "match-parent", InternalCenter "-internal-th-center",
    }
    TextAlignLast {
        Auto "auto", Start "start", End "end", Left "left", Right "right", Center "center", Justify "justify",
    }
    TextCase {
        None "none", Uppercase "uppercase", Lowercase "lowercase", Capitalize "capitalize", FullWidth "full-width",
    }
    WhiteSpaceCollapse {
        Collapse "collapse", Preserve "preserve", PreserveBreaks "preserve-breaks", PreserveSpaces "preserve-spaces",
        BreakSpaces "break-spaces",
    }
    WrapMode { Wrap "wrap", Nowrap "nowrap" }
    WrapStyle { Auto "auto", Balance "balance", Pretty "pretty", Stable "stable" }
    WordBreak { Normal "normal", BreakAll "break-all", KeepAll "keep-all", BreakWord "break-word" }
    OverflowWrap { Normal "normal", BreakWord "break-word", Anywhere "anywhere" }
    LineBreak { Auto "auto", Loose "loose", Normal "normal", Strict "strict", Anywhere "anywhere" }
    Hyphens { None "none", Manual "manual", Auto "auto" }
    TextOverflow { Clip "clip", Ellipsis "ellipsis" }
    ListPosition { Outside "outside", Inside "inside" }
    PointerEvents {
        Auto "auto", None "none", VisiblePainted "visiblepainted", VisibleFill "visiblefill",
        VisibleStroke "visiblestroke", Visible "visible", Painted "painted", Fill "fill", Stroke "stroke", All "all",
        BoundingBox "bounding-box",
    }
    UserSelect { Auto "auto", None "none", Text "text", All "all", Contain "contain" }
    BorderCollapse { Separate "separate", Collapse "collapse" }
    CaptionSide { Top "top", Bottom "bottom" }
    EmptyCells { Show "show", Hide "hide" }
    TableLayout { Auto "auto", Fixed "fixed" }
    ImageRendering { Auto "auto" | "smooth" | "high-quality", Pixelated "pixelated" | "crisp-edges" }
    FlexDirection { Row "row", RowReverse "row-reverse", Column "column", ColumnReverse "column-reverse" }
    FlexWrap { Nowrap "nowrap", Wrap "wrap", WrapReverse "wrap-reverse" }
    BorderStyle {
        None "none", Hidden "hidden", Dotted "dotted", Dashed "dashed", Solid "solid", Double "double",
        Groove "groove", Ridge "ridge", Inset "inset", Outset "outset",
    }
    OutlineStyle {
        None "none", Auto "auto", Dotted "dotted", Dashed "dashed", Solid "solid", Double "double", Groove "groove",
        Ridge "ridge", Inset "inset", Outset "outset",
    }
    ObjectFit { Fill "fill", Contain "contain", Cover "cover", None "none", ScaleDown "scale-down" }
    DecorationStyle { Solid "solid", Double "double", Dotted "dotted", Dashed "dashed", Wavy "wavy" }
    SkipInk { Auto "auto", None "none", All "all" }
    UnderlinePosition { Auto "auto", FromFont "from-font", Under "under" }
    Resize { None "none", Both "both", Horizontal "horizontal", Vertical "vertical", Block "block", Inline "inline" }
    Appearance {
        None "none",
        Auto "auto" | "button" | "checkbox" | "listbox" | "menulist" | "meter" | "progress-bar" | "radio"
            | "searchfield" | "textarea" | "menulist-button",
        Textfield "textfield", BaseSelect "base-select",
    }
    FieldSizing { Fixed "fixed", Content "content" }
    ContentVisibility { Visible "visible", Auto "auto", Hidden "hidden" }
    ContainerType { Normal "normal", Size "size", InlineSize "inline-size" }
    Isolation { Auto "auto", Isolate "isolate" }
    ScrollBehavior { Auto "auto", Smooth "smooth" }
    Overscroll { Auto "auto", Contain "contain", None "none" }
    ScrollbarWidth { Auto "auto", Thin "thin", None "none" }
    ScrollbarGutter { Auto "auto", Stable "stable" }
    FillRule { NonZero "nonzero", EvenOdd "evenodd" }
    LineCap { Butt "butt", Round "round", Square "square" }
    LineJoin { Miter "miter", Round "round", Bevel "bevel" }
    TextAnchor { Start "start", Middle "middle", End "end" }
    Baseline {
        Auto "auto", Alphabetic "alphabetic", Middle "middle", Central "central", Hanging "hanging",
        TextTop "text-before-edge" | "text-top", TextBottom "text-after-edge" | "text-bottom",
        Mathematical "mathematical", Ideographic "ideographic",
    }
    VectorEffect { None "none", NonScalingStroke "non-scaling-stroke" }
    ShapeRendering {
        Auto "auto", OptimizeSpeed "optimizespeed", CrispEdges "crispedges", GeometricPrecision "geometricprecision",
    }
    TransformBox {
        View "view-box", Fill "fill-box", Stroke "stroke-box", Border "border-box", Content "content-box",
    }
    MaskMode { Match "match-source", Alpha "alpha", Luminance "luminance" }
    MaskComposite { Add "add", Subtract "subtract", Intersect "intersect", Exclude "exclude" }
    BoxArea {
        Border "border-box", Padding "padding-box", Content "content-box", Text "text", Fill "fill-box",
        Stroke "stroke-box", View "view-box", NoClip "no-clip",
    }
    Attachment { Scroll "scroll", Fixed "fixed", Local "local" }
    PlayState { Running "running", Paused "paused" }
    AnimationDirection {
        Normal "normal", Reverse "reverse", Alternate "alternate", AlternateReverse "alternate-reverse",
    }
    FillMode { None "none", Forwards "forwards", Backwards "backwards", Both "both" }
    Composition { Replace "replace", Add "add", Accumulate "accumulate" }
    TransitionBehavior { Normal "normal", Discrete "allow-discrete" }
    Kerning { Auto "auto", Normal "normal", None "none" }
    AutoNone { Auto "auto", None "none" }
    Caps {
        Normal "normal", Small "small-caps", AllSmall "all-small-caps", Petite "petite-caps",
        AllPetite "all-petite-caps", Unicase "unicase", Titling "titling-caps",
    }
    FontPosition { Normal "normal", Sub "sub", Super "super" }
    Cursor {
        Auto "auto", Default "default", None "none", ContextMenu "context-menu", Help "help", Pointer "pointer",
        Progress "progress", Wait "wait", Cell "cell", Crosshair "crosshair", Text "text",
        VerticalText "vertical-text", Alias "alias", Copy "copy", Move "move", NoDrop "no-drop",
        NotAllowed "not-allowed", Grab "grab" | "-webkit-grab", Grabbing "grabbing" | "-webkit-grabbing",
        EResize "e-resize", NResize "n-resize", NeResize "ne-resize", NwResize "nw-resize", SResize "s-resize",
        SeResize "se-resize", SwResize "sw-resize", WResize "w-resize", EwResize "ew-resize", NsResize "ns-resize",
        NeswResize "nesw-resize", NwseResize "nwse-resize", ColResize "col-resize", RowResize "row-resize",
        AllScroll "all-scroll", ZoomIn "zoom-in", ZoomOut "zoom-out",
    }
    BlendMode {
        Normal "normal", Multiply "multiply", Screen "screen", Overlay "overlay", Darken "darken", Lighten "lighten",
        ColorDodge "color-dodge", ColorBurn "color-burn", HardLight "hard-light", SoftLight "soft-light",
        Difference "difference", Exclusion "exclusion", Hue "hue", Saturation "saturation", Color "color",
        Luminosity "luminosity", PlusLighter "plus-lighter",
    }
    Interactivity { Auto "auto", Inert "inert" }
    Repeat { Repeat "repeat", Space "space", Round "round", NoRepeat "no-repeat" }
}

impl BlendMode {
    pub fn to_gfx(self) -> tb_gfx::BlendMode {
        match self {
            BlendMode::Normal => tb_gfx::BlendMode::SourceOver,
            BlendMode::PlusLighter => tb_gfx::BlendMode::Plus,
            m => tb_gfx::BlendMode::from_name(m.name()).unwrap_or(tb_gfx::BlendMode::SourceOver),
        }
    }
}

macro_rules! in_lists {
    ($($t:ty),*) => { $(impl InList for $t {})* };
}
in_lists!(BoxArea, Attachment, BlendMode, MaskMode, MaskComposite);
in_lists!(PlayState, AnimationDirection, FillMode, Composition, TransitionBehavior);

// ---- numbers ---------------------------------------------------------------------

impl Css for f32 {
    fn parse(p: &mut Parser) -> Option<f32> {
        length::number(p)
    }
    fn write(&self, out: &mut String) {
        write_number(*self, out);
    }
    fn mix(&self, o: &f32, t: f32, _: Color) -> Option<f32> {
        Some(self + (o - self) * t)
    }
}

impl Css for i32 {
    fn parse(p: &mut Parser) -> Option<i32> {
        length::integer(p)
    }
    fn write(&self, out: &mut String) {
        out.push_str(&self.to_string());
    }
    fn mix(&self, o: &i32, t: f32, _: Color) -> Option<i32> {
        Some((*self as f32 + (*o - *self) as f32 * t + 0.5).floor() as i32)
    }
}

/// A number that can also be `auto`.
impl Css for Option<i32> {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("auto") { Some(None) } else { length::integer(p).map(Some) }
    }
    fn write(&self, out: &mut String) {
        match self {
            Some(v) => v.write(out),
            None => out.push_str("auto"),
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        self.as_ref()?.mix(o.as_ref()?, t, c).map(Some)
    }
}

impl Css for Length {
    fn parse(p: &mut Parser) -> Option<Length> {
        length::length_percentage(p)
    }
    fn computed(&self, cx: &Context) -> Length {
        self.computed(cx)
    }
    fn write(&self, out: &mut String) {
        self.write(out);
    }
    fn mix(&self, o: &Length, t: f32, _: Color) -> Option<Length> {
        Some(self.mix(o, t))
    }
}

/// Reads two values, the second repeating the first if it is left out.
pub fn pair<T: Clone>(p: &mut Parser, f: impl Fn(&mut Parser) -> Option<T>) -> Option<(T, T)> {
    let a = f(p)?;
    let b = f(p).unwrap_or_else(|| a.clone());
    Some((a, b))
}

impl<T: Css> Css for (T, T) {
    fn parse(p: &mut Parser) -> Option<Self> {
        pair(p, T::parse)
    }
    fn computed(&self, cx: &Context) -> Self {
        (self.0.computed(cx), self.1.computed(cx))
    }
    fn write(&self, out: &mut String) {
        self.0.write(out);
        if self.0 != self.1 {
            out.push(' ');
            self.1.write(out);
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        Some((self.0.mix(&o.0, t, c)?, self.1.mix(&o.1, t, c)?))
    }
}

impl Css for CssColor {
    fn parse(p: &mut Parser) -> Option<CssColor> {
        color::parse(p)
    }
    fn computed(&self, cx: &Context) -> CssColor {
        self.computed(cx)
    }
    fn write(&self, out: &mut String) {
        self.write(out);
    }
    fn mix(&self, o: &CssColor, t: f32, c: Color) -> Option<CssColor> {
        Some(self.mix(o, t, c))
    }
}

/// `auto` or something else.
#[derive(Clone, Debug, PartialEq)]
pub enum Auto<T> {
    Auto,
    Set(T),
}

pub type AutoLength = Auto<Length>;
pub type AutoColor = Auto<CssColor>;

impl<T> Auto<T> {
    pub fn is_auto(&self) -> bool {
        matches!(self, Auto::Auto)
    }
    pub fn get(&self) -> Option<&T> {
        match self {
            Auto::Set(v) => Some(v),
            Auto::Auto => None,
        }
    }
}

impl<T: Css> Css for Auto<T> {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("auto") { Some(Auto::Auto) } else { T::parse(p).map(Auto::Set) }
    }
    fn computed(&self, cx: &Context) -> Self {
        match self {
            Auto::Auto => Auto::Auto,
            Auto::Set(v) => Auto::Set(v.computed(cx)),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            Auto::Auto => out.push_str("auto"),
            Auto::Set(v) => v.write(out),
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        self.get()?.mix(o.get()?, t, c).map(Auto::Set)
    }
}

impl AutoLength {
    pub const ZERO: AutoLength = Auto::Set(Length::ZERO);
    /// The size with percentages of `base`, unless it is `auto`.
    pub fn resolve(&self, base: f32) -> Option<f32> {
        self.get().map(|l| l.resolve(base))
    }
    pub fn parse_positive(p: &mut Parser) -> Option<Self> {
        if p.word("auto") { Some(Auto::Auto) } else { length::positive_length_percentage(p).map(Auto::Set) }
    }
}

// ---- boxes -----------------------------------------------------------------------

/// How a box takes part in its surroundings and how it lays out its contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    None,
    Contents,
    Block,
    FlowRoot,
    Inline,
    InlineBlock,
    ListItem,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    Table,
    InlineTable,
    TableRowGroup,
    TableHeaderGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    TableColumn,
    TableColumnGroup,
    TableCaption,
}

const DISPLAYS: &[(&str, Display)] = &[
    ("none", Display::None),
    ("contents", Display::Contents),
    ("block", Display::Block),
    ("flow-root", Display::FlowRoot),
    ("inline", Display::Inline),
    ("inline-block", Display::InlineBlock),
    ("list-item", Display::ListItem),
    ("flex", Display::Flex),
    ("inline-flex", Display::InlineFlex),
    ("grid", Display::Grid),
    ("inline-grid", Display::InlineGrid),
    ("table", Display::Table),
    ("inline-table", Display::InlineTable),
    ("table-row-group", Display::TableRowGroup),
    ("table-header-group", Display::TableHeaderGroup),
    ("table-footer-group", Display::TableFooterGroup),
    ("table-row", Display::TableRow),
    ("table-cell", Display::TableCell),
    ("table-column", Display::TableColumn),
    ("table-column-group", Display::TableColumnGroup),
    ("table-caption", Display::TableCaption),
    // Only used together with a limit on the number of lines.
    ("-webkit-box", Display::FlowRoot),
];

impl Display {
    pub fn is_inline_level(self) -> bool {
        use Display::*;
        matches!(self, Inline | InlineBlock | InlineFlex | InlineGrid | InlineTable)
    }
    /// What the box becomes as an item of a flex box or grid, or with an absolute position.
    pub fn blockified(self) -> Display {
        use Display::*;
        match self {
            Inline | InlineBlock => Block,
            InlineFlex => Flex,
            InlineGrid => Grid,
            InlineTable => Table,
            d if d.is_table_part() => Block,
            d => d,
        }
    }
    pub fn is_table_part(self) -> bool {
        self as u8 >= Display::TableRowGroup as u8
    }
    pub fn is_flex(self) -> bool {
        matches!(self, Display::Flex | Display::InlineFlex)
    }
    pub fn is_grid(self) -> bool {
        matches!(self, Display::Grid | Display::InlineGrid)
    }
    pub fn is_table(self) -> bool {
        matches!(self, Display::Table | Display::InlineTable)
    }
}

impl Css for Display {
    fn parse(p: &mut Parser) -> Option<Display> {
        p.attempt(|p| {
            let first = p.ident()?.to_ascii_lowercase();
            if let Some(second) = p.ident() {
                let second = second.to_ascii_lowercase();
                let outer_last = matches!(&*second, "block" | "inline");
                let (outer, inner) = if outer_last { (second, first) } else { (first, second) };
                return Some(match (&*outer, &*inner) {
                    ("block", "flow") => Display::Block,
                    ("block", "flow-root") => Display::FlowRoot,
                    ("block", "flex") => Display::Flex,
                    ("block", "grid") => Display::Grid,
                    ("block", "table") => Display::Table,
                    ("inline", "flow") => Display::Inline,
                    ("inline", "flow-root") => Display::InlineBlock,
                    ("inline", "flex") => Display::InlineFlex,
                    ("inline", "grid") => Display::InlineGrid,
                    ("inline", "table") => Display::InlineTable,
                    _ => return None,
                });
            }
            DISPLAYS.iter().find(|d| d.0 == first).map(|d| d.1)
        })
    }
    fn write(&self, out: &mut String) {
        out.push_str(DISPLAYS.iter().find(|d| d.1 == *self).map_or("", |d| d.0));
    }
}

/// A width or height.
#[derive(Clone, Debug, PartialEq)]
pub enum Size {
    Auto,
    /// Of the largest size: no limit.
    None,
    Length(Length),
    MinContent,
    MaxContent,
    FitContent,
    FitContentWithin(Length),
    Stretch,
    /// Of `flex-basis`.
    Content,
}

impl Size {
    pub fn is_auto(&self) -> bool {
        *self == Size::Auto
    }
    pub fn length(&self) -> Option<&Length> {
        match self {
            Size::Length(l) => Some(l),
            _ => None,
        }
    }

    fn keyword(p: &mut Parser) -> Option<Size> {
        p.attempt(|p| {
            Some(match &*p.ident()?.to_ascii_lowercase() {
                "min-content" => Size::MinContent,
                "max-content" => Size::MaxContent,
                "fit-content" => Size::FitContent,
                "stretch" | "-webkit-fill-available" | "-moz-available" => Size::Stretch,
                _ => return None,
            })
        })
    }
    /// For the largest width and height.
    pub fn parse_max(p: &mut Parser) -> Option<Size> {
        if p.word("none") { Some(Size::None) } else { Size::parse(p).filter(|s| !s.is_auto()) }
    }
    pub fn parse_basis(p: &mut Parser) -> Option<Size> {
        if p.word("content") { Some(Size::Content) } else { Size::parse(p) }
    }
}

impl Css for Size {
    fn parse(p: &mut Parser) -> Option<Size> {
        if p.word("auto") {
            return Some(Size::Auto);
        }
        if let Some(mut inner) = p.function("fit-content") {
            let l = length::positive_length_percentage(&mut inner)?;
            return inner.done(Size::FitContentWithin(l));
        }
        Size::keyword(p).or_else(|| length::positive_length_percentage(p).map(Size::Length))
    }
    fn computed(&self, cx: &Context) -> Size {
        match self {
            Size::Length(l) => Size::Length(l.computed(cx)),
            Size::FitContentWithin(l) => Size::FitContentWithin(l.computed(cx)),
            s => s.clone(),
        }
    }
    fn write(&self, out: &mut String) {
        let word = match self {
            Size::Auto => "auto",
            Size::None => "none",
            Size::MinContent => "min-content",
            Size::MaxContent => "max-content",
            Size::FitContent => "fit-content",
            Size::Stretch => "stretch",
            Size::Content => "content",
            Size::Length(l) => return l.write(out),
            Size::FitContentWithin(l) => {
                out.push_str("fit-content(");
                l.write(out);
                ")"
            }
        };
        out.push_str(word);
    }
    fn mix(&self, o: &Size, t: f32, _: Color) -> Option<Size> {
        Some(Size::Length(self.length()?.mix(o.length()?, t)))
    }
}

/// The space between the rows and columns of flex boxes and grids. `None` is `normal`.
#[derive(Clone, Debug, PartialEq)]
pub struct Gap(pub Option<Length>);

impl Css for Gap {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("normal") { Some(Gap(None)) } else { length::positive_length_percentage(p).map(|l| Gap(Some(l))) }
    }
    fn computed(&self, cx: &Context) -> Self {
        Gap(self.0.as_ref().map(|l| l.computed(cx)))
    }
    fn write(&self, out: &mut String) {
        match &self.0 {
            None => out.push_str("normal"),
            Some(l) => l.write(out),
        }
    }
    fn mix(&self, o: &Self, t: f32, _: Color) -> Option<Self> {
        Some(Gap(Some(self.0.as_ref()?.mix(o.0.as_ref()?, t))))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AspectRatio {
    /// Prefer the ratio of an image.
    pub auto: bool,
    pub ratio: Option<(f32, f32)>,
}

impl Css for AspectRatio {
    fn parse(p: &mut Parser) -> Option<Self> {
        let mut auto = p.word("auto");
        let mut ratio = None;
        if let Some(w) = length::positive_number(p) {
            ratio = Some((w, if p.slash() { length::positive_number(p)? } else { 1.0 }));
        }
        auto = auto || p.word("auto");
        (auto || ratio.is_some()).then_some(AspectRatio { auto, ratio })
    }
    fn write(&self, out: &mut String) {
        if self.auto {
            out.push_str("auto");
        }
        if let Some((w, h)) = self.ratio {
            out.push_str(if self.auto { " " } else { "" });
            write_number(w, out);
            out.push_str(" / ");
            write_number(h, out);
        }
    }
    fn mix(&self, o: &Self, t: f32, _: Color) -> Option<Self> {
        let ((a, b), (c, d)) = (self.ratio?, o.ratio?);
        if self.auto || o.auto {
            return None;
        }
        let r = ((a / b).ln() * (1.0 - t) + (c / d).ln() * t).exp();
        Some(AspectRatio { auto: false, ratio: Some((r, 1.0)) })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum VerticalAlign {
    Baseline,
    Sub,
    Super,
    TextTop,
    TextBottom,
    Middle,
    Top,
    Bottom,
    Length(Length),
}

const VERTICAL: &[(&str, VerticalAlign)] = &[
    ("baseline", VerticalAlign::Baseline),
    ("sub", VerticalAlign::Sub),
    ("super", VerticalAlign::Super),
    ("text-top", VerticalAlign::TextTop),
    ("text-bottom", VerticalAlign::TextBottom),
    ("middle", VerticalAlign::Middle),
    ("top", VerticalAlign::Top),
    ("bottom", VerticalAlign::Bottom),
];

impl Css for VerticalAlign {
    fn parse(p: &mut Parser) -> Option<Self> {
        let word = VERTICAL.iter().find(|v| p.word(v.0)).map(|v| v.1.clone());
        word.or_else(|| length::length_percentage(p).map(VerticalAlign::Length))
    }
    fn computed(&self, cx: &Context) -> Self {
        match self {
            // Percentages are of the height of the line.
            VerticalAlign::Length(l) => {
                let l = l.computed(cx);
                let line = if l.has_percent() { (cx.font)(length::Unit::Lh, false) } else { 0.0 };
                VerticalAlign::Length(Length::Px(l.resolve(line)))
            }
            v => v.clone(),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            VerticalAlign::Length(l) => l.write(out),
            v => out.push_str(VERTICAL.iter().find(|x| x.1 == *v).map_or("", |x| x.0)),
        }
    }
    fn mix(&self, o: &Self, t: f32, _: Color) -> Option<Self> {
        match (self, o) {
            (VerticalAlign::Length(a), VerticalAlign::Length(b)) => Some(VerticalAlign::Length(a.mix(b, t))),
            _ => None,
        }
    }
}

/// Reads several different words, each a bit.
pub(crate) fn bits(p: &mut Parser, words: &[(&str, u8)]) -> Option<u8> {
    let mut all = 0;
    while let Some(w) = words.iter().find(|w| w.1 & all == 0 && p.word(w.0)) {
        all |= w.1;
    }
    (all != 0).then_some(all)
}
pub(crate) fn write_bits(v: u8, words: &[(&str, u8)], none: &str, out: &mut String) {
    let chosen: Vec<&str> = words.iter().filter(|w| v & w.1 != 0).map(|w| w.0).collect();
    out.push_str(if chosen.is_empty() { none } else { "" });
    out.push_str(&chosen.join(" "));
}

/// Bits for `contain`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contain(pub u8);

impl Contain {
    pub const SIZE: u8 = 1;
    pub const INLINE_SIZE: u8 = 2;
    pub const LAYOUT: u8 = 4;
    pub const STYLE: u8 = 8;
    pub const PAINT: u8 = 16;
    const WORDS: &[(&str, u8)] = &[
        ("size", Self::SIZE),
        ("inline-size", Self::INLINE_SIZE),
        ("layout", Self::LAYOUT),
        ("style", Self::STYLE),
        ("paint", Self::PAINT),
    ];
    pub fn has(self, bits: u8) -> bool {
        self.0 & bits != 0
    }
}

impl Css for Contain {
    fn parse(p: &mut Parser) -> Option<Self> {
        let content = Contain::LAYOUT | Contain::STYLE | Contain::PAINT;
        Some(Contain(if p.word("none") {
            0
        } else if p.word("strict") {
            content | Contain::SIZE
        } else if p.word("content") {
            content
        } else {
            bits(p, Contain::WORDS)?
        }))
    }
    fn write(&self, out: &mut String) {
        match self.0 {
            28 => out.push_str("content"),
            29 => out.push_str("strict"),
            v => write_bits(v, Contain::WORDS, "none", out),
        }
    }
}

/// Names separated by spaces or commas, such as those of containers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Names(pub Rc<[Rc<str>]>);

impl Names {
    /// For `will-change`, where commas separate and `auto` is nothing.
    pub fn parse_commas(p: &mut Parser) -> Option<Self> {
        if p.word("auto") {
            return Some(Names(Rc::new([])));
        }
        p.list(|p| p.ident().map(Rc::from)).map(|l| Names(l.into()))
    }
    pub fn has(&self, name: &str) -> bool {
        self.0.iter().any(|n| **n == *name)
    }
}

impl Css for Names {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            return Some(Names(Rc::new([])));
        }
        let mut out = Vec::new();
        while let Some(n) = p.ident() {
            out.push(n.into());
        }
        (!out.is_empty()).then(|| Names(out.into()))
    }
    fn write(&self, out: &mut String) {
        out.push_str(if self.0.is_empty() { "none" } else { "" });
        for (i, n) in self.0.iter().enumerate() {
            out.push_str(if i > 0 { " " } else { "" });
            write_ident(n, out);
        }
    }
}

// ---- flex boxes and grids ----------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignValue {
    Auto,
    Normal,
    Stretch,
    Baseline,
    LastBaseline,
    Start,
    End,
    Center,
    FlexStart,
    FlexEnd,
    SelfStart,
    SelfEnd,
    Left,
    Right,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Align {
    pub value: AlignValue,
    /// Go back to the start rather than cut something off there.
    pub safe: bool,
}

const ALIGNS: &[(&str, AlignValue)] = &[
    ("auto", AlignValue::Auto),
    ("normal", AlignValue::Normal),
    ("stretch", AlignValue::Stretch),
    ("baseline", AlignValue::Baseline),
    ("last baseline", AlignValue::LastBaseline),
    ("start", AlignValue::Start),
    ("end", AlignValue::End),
    ("center", AlignValue::Center),
    ("flex-start", AlignValue::FlexStart),
    ("flex-end", AlignValue::FlexEnd),
    ("self-start", AlignValue::SelfStart),
    ("self-end", AlignValue::SelfEnd),
    ("left", AlignValue::Left),
    ("right", AlignValue::Right),
    ("space-between", AlignValue::SpaceBetween),
    ("space-around", AlignValue::SpaceAround),
    ("space-evenly", AlignValue::SpaceEvenly),
];

impl Align {
    pub const fn new(value: AlignValue) -> Align {
        Align { value, safe: false }
    }
    pub const NORMAL: Align = Align::new(AlignValue::Normal);
    pub const AUTO: Align = Align::new(AlignValue::Auto);

    /// For `align-content` and `justify-content`.
    pub fn parse_content(p: &mut Parser) -> Option<Align> {
        use AlignValue::*;
        p.attempt(|p| Align::parse(p).filter(|a| !matches!(a.value, Auto | SelfStart | SelfEnd)))
    }
    /// For `align-self` and `justify-self`.
    pub fn parse_self(p: &mut Parser) -> Option<Align> {
        use AlignValue::*;
        p.attempt(|p| Align::parse(p).filter(|a| !matches!(a.value, SpaceBetween | SpaceAround | SpaceEvenly)))
    }
    pub fn parse_items(p: &mut Parser) -> Option<Align> {
        p.word("legacy");
        p.attempt(|p| Align::parse_self(p).filter(|a| a.value != AlignValue::Auto))
    }
}

impl Css for Align {
    fn parse(p: &mut Parser) -> Option<Self> {
        let safe = p.word("safe");
        let forced = !safe && p.word("unsafe");
        if p.word("first") {
            return p.word("baseline").then_some(Align::new(AlignValue::Baseline));
        }
        if p.word("last") {
            return p.word("baseline").then_some(Align::new(AlignValue::LastBaseline));
        }
        let value = p.attempt(|p| {
            let w = p.ident()?.to_ascii_lowercase();
            ALIGNS.iter().find(|a| a.0 == w).map(|a| a.1)
        })?;
        use AlignValue::*;
        let positional =
            !matches!(value, Auto | Normal | Stretch | Baseline | SpaceBetween | SpaceAround | SpaceEvenly);
        (positional || !(safe || forced)).then_some(Align { value, safe })
    }
    fn write(&self, out: &mut String) {
        out.push_str(if self.safe { "safe " } else { "" });
        out.push_str(ALIGNS.iter().find(|a| a.1 == self.value).map_or("", |a| a.0));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Breadth {
    Auto,
    MinContent,
    MaxContent,
    Length(Length),
    /// Only as the largest size.
    Fraction(f32),
}

impl Breadth {
    fn read(p: &mut Parser, fractions: bool) -> Option<Breadth> {
        for (w, b) in
            [("auto", Breadth::Auto), ("min-content", Breadth::MinContent), ("max-content", Breadth::MaxContent)]
        {
            if p.word(w) {
                return Some(b);
            }
        }
        let fraction = p.attempt(|p| match p.next() {
            Token::Dimension(v, u) if fractions && u.eq_ignore_ascii_case("fr") && v >= 0.0 => Some(v),
            _ => None,
        });
        fraction.map(Breadth::Fraction).or_else(|| length::positive_length_percentage(p).map(Breadth::Length))
    }
}

impl Css for Breadth {
    fn parse(p: &mut Parser) -> Option<Self> {
        Breadth::read(p, true)
    }
    fn computed(&self, cx: &Context) -> Breadth {
        match self {
            Breadth::Length(l) => Breadth::Length(l.computed(cx)),
            b => b.clone(),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            Breadth::Auto => out.push_str("auto"),
            Breadth::MinContent => out.push_str("min-content"),
            Breadth::MaxContent => out.push_str("max-content"),
            Breadth::Length(l) => l.write(out),
            Breadth::Fraction(v) => {
                write_number(*v, out);
                out.push_str("fr");
            }
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        match (self, o) {
            (Breadth::Length(a), Breadth::Length(b)) => Some(Breadth::Length(a.mix(b, t))),
            (Breadth::Fraction(a), Breadth::Fraction(b)) => a.mix(b, t, c).map(Breadth::Fraction),
            (a, b) => (a == b).then(|| a.clone()),
        }
    }
}

/// The size of a row or column of a grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub min: Breadth,
    pub max: Breadth,
    /// The limit of `fit-content()`.
    pub fit: Option<Length>,
}

impl Track {
    pub const AUTO: Track = Track { min: Breadth::Auto, max: Breadth::Auto, fit: None };
}

impl InList for Track {
    const SEPARATOR: &'static str = " ";
}

impl Css for Track {
    fn parse(p: &mut Parser) -> Option<Self> {
        if let Some(mut f) = p.function("minmax") {
            let min = Breadth::read(&mut f, false)?;
            let max = f.comma().then(|| Breadth::parse(&mut f))??;
            return f.done(Track { min, max, fit: None });
        }
        if let Some(mut f) = p.function("fit-content") {
            let l = length::positive_length_percentage(&mut f)?;
            return f.done(Track { fit: Some(l), ..Track::AUTO });
        }
        let max = Breadth::parse(p)?;
        // A fraction alone may not become smaller than the contents.
        let min = if matches!(max, Breadth::Fraction(_)) { Breadth::Auto } else { max.clone() };
        Some(Track { min, max, fit: None })
    }
    fn computed(&self, cx: &Context) -> Self {
        let fit = self.fit.as_ref().map(|l| l.computed(cx));
        Track { min: self.min.computed(cx), max: self.max.computed(cx), fit }
    }
    fn write(&self, out: &mut String) {
        if let Some(l) = &self.fit {
            out.push_str("fit-content(");
            l.write(out);
        } else if self.min == self.max || matches!((&self.min, &self.max), (Breadth::Auto, Breadth::Fraction(_))) {
            return self.max.write(out);
        } else {
            out.push_str("minmax(");
            self.min.write(out);
            out.push_str(", ");
            self.max.write(out);
        }
        out.push(')');
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        Some(Track { min: self.min.mix(&o.min, t, c)?, max: self.max.mix(&o.max, t, c)?, fit: self.fit.clone() })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatCount {
    Times(u32),
    AutoFill,
    AutoFit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TrackItem {
    /// Names of the line here.
    Names(Vec<Rc<str>>),
    Track(Track),
    Repeat(RepeatCount, Vec<TrackItem>),
}

impl TrackItem {
    pub(crate) fn parse_all(p: &mut Parser, nested: bool) -> Option<Vec<TrackItem>> {
        let mut out = Vec::new();
        while !p.at_end() && p.peek() != Token::Delim('/') {
            if let Some(names) = line_names(p) {
                out.push(TrackItem::Names(names));
            } else if !nested && let Some(mut f) = p.function("repeat") {
                let count = if f.word("auto-fill") {
                    RepeatCount::AutoFill
                } else if f.word("auto-fit") {
                    RepeatCount::AutoFit
                } else {
                    RepeatCount::Times(length::integer(&mut f).filter(|n| *n > 0)?.min(10_000) as u32)
                };
                let inner = f.comma().then(|| TrackItem::parse_all(&mut f, true))??;
                f.done(())?;
                out.push(TrackItem::Repeat(count, inner));
            } else {
                out.push(TrackItem::Track(Track::parse(p)?));
            }
        }
        out.iter().any(|t| !matches!(t, TrackItem::Names(_))).then_some(out)
    }
    fn computed(&self, cx: &Context) -> TrackItem {
        match self {
            TrackItem::Track(t) => TrackItem::Track(t.computed(cx)),
            TrackItem::Repeat(n, l) => TrackItem::Repeat(*n, l.iter().map(|t| t.computed(cx)).collect()),
            t => t.clone(),
        }
    }
    fn write_all(list: &[TrackItem], out: &mut String) {
        for (i, t) in list.iter().enumerate() {
            out.push_str(if i > 0 { " " } else { "" });
            match t {
                TrackItem::Names(n) => write_line_names(n, out),
                TrackItem::Track(t) => t.write(out),
                TrackItem::Repeat(n, l) => {
                    out.push_str("repeat(");
                    match n {
                        RepeatCount::Times(n) => out.push_str(&n.to_string()),
                        RepeatCount::AutoFill => out.push_str("auto-fill"),
                        RepeatCount::AutoFit => out.push_str("auto-fit"),
                    }
                    out.push_str(", ");
                    TrackItem::write_all(l, out);
                    out.push(')');
                }
            }
        }
    }
}

pub fn line_names(p: &mut Parser) -> Option<Vec<Rc<str>>> {
    p.attempt(|p| {
        if p.next() != Token::Open(b'[') {
            return None;
        }
        let mut b = p.block();
        let mut names = Vec::new();
        while let Some(n) = b.ident() {
            names.push(n.into());
        }
        b.done(names)
    })
}
pub fn write_line_names(names: &[Rc<str>], out: &mut String) {
    out.push('[');
    for (i, n) in names.iter().enumerate() {
        out.push_str(if i > 0 { " " } else { "" });
        write_ident(n, out);
    }
    out.push(']');
}

/// The rows or columns of a grid.
#[derive(Clone, Debug, PartialEq)]
pub enum GridTemplate {
    None,
    Tracks(Rc<[TrackItem]>),
    /// Uses those of the grid around it; with additional names for the lines.
    Subgrid(Rc<[Vec<Rc<str>>]>),
}

impl Css for GridTemplate {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            return Some(GridTemplate::None);
        }
        if p.word("subgrid") {
            let mut names = Vec::new();
            while let Some(n) = line_names(p) {
                names.push(n);
            }
            return Some(GridTemplate::Subgrid(names.into()));
        }
        TrackItem::parse_all(p, false).map(|l| GridTemplate::Tracks(l.into()))
    }
    fn computed(&self, cx: &Context) -> Self {
        match self {
            GridTemplate::Tracks(l) => GridTemplate::Tracks(l.iter().map(|t| t.computed(cx)).collect()),
            t => t.clone(),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            GridTemplate::None => out.push_str("none"),
            GridTemplate::Tracks(l) => TrackItem::write_all(l, out),
            GridTemplate::Subgrid(names) => {
                out.push_str("subgrid");
                for n in names.iter() {
                    out.push(' ');
                    write_line_names(n, out);
                }
            }
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        let (GridTemplate::Tracks(a), GridTemplate::Tracks(b)) = (self, o) else { return None };
        let items = a.iter().zip(b.iter()).map(|(a, b)| match (a, b) {
            (TrackItem::Track(a), TrackItem::Track(b)) => a.mix(b, t, c).map(TrackItem::Track),
            (a, b) => (a == b).then(|| a.clone()),
        });
        let items: Vec<TrackItem> = items.collect::<Option<_>>()?;
        (a.len() == b.len()).then(|| GridTemplate::Tracks(items.into()))
    }
}

/// Names of areas by row and column, `None` where a dot is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridAreas(pub Rc<[Vec<Option<Rc<str>>>]>);

impl GridAreas {
    pub fn row(s: &str) -> Vec<Option<Rc<str>>> {
        s.split_ascii_whitespace().map(|w| (!w.starts_with('.')).then(|| w.into())).collect()
    }
    /// Checks that all rows have the same length and that areas are rectangles.
    pub fn new(rows: Vec<Vec<Option<Rc<str>>>>) -> Option<GridAreas> {
        let width = rows.first()?.len();
        if width == 0 || rows.iter().any(|r| r.len() != width) {
            return None;
        }
        let areas = GridAreas(rows.into());
        for (y, row) in areas.0.iter().enumerate() {
            for (x, name) in row.iter().enumerate() {
                let Some(name) = name else { continue };
                let (r0, r1, c0, c1) = areas.find(name)?;
                let inside = y >= r0 && y < r1 && x >= c0 && x < c1;
                let full = (r0..r1).all(|r| areas.0[r][c0..c1].iter().all(|n| n.as_ref() == Some(name)));
                if !inside || !full {
                    return None;
                }
            }
        }
        Some(areas)
    }
    /// First row, end of rows, first column and end of columns of an area.
    pub fn find(&self, name: &str) -> Option<(usize, usize, usize, usize)> {
        let is = |n: &Option<Rc<str>>| n.as_deref() == Some(name);
        let r0 = self.0.iter().position(|r| r.iter().any(is))?;
        let c0 = self.0[r0].iter().position(is)?;
        let c1 = c0 + self.0[r0][c0..].iter().take_while(|n| is(n)).count();
        let r1 = r0 + self.0[r0..].iter().take_while(|r| is(&r[c0])).count();
        Some((r0, r1, c0, c1))
    }
}

impl Css for GridAreas {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            return Some(GridAreas(Rc::new([])));
        }
        let mut rows = Vec::new();
        while let Some(s) = p.string_token() {
            rows.push(GridAreas::row(&s));
        }
        GridAreas::new(rows)
    }
    fn write(&self, out: &mut String) {
        out.push_str(if self.0.is_empty() { "none" } else { "" });
        for (i, r) in self.0.iter().enumerate() {
            out.push_str(if i > 0 { " " } else { "" });
            let words: Vec<&str> = r.iter().map(|n| n.as_deref().unwrap_or(".")).collect();
            write_string(&words.join(" "), out);
        }
    }
}

/// Where an item of a grid begins or ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GridLine {
    Auto,
    Name(Rc<str>),
    Line(i32, Option<Rc<str>>),
    Span(u32, Option<Rc<str>>),
}

impl Css for GridLine {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("auto") {
            return Some(GridLine::Auto);
        }
        let mut span = false;
        let mut number = None;
        let mut name: Option<Rc<str>> = None;
        loop {
            if !span && p.word("span") {
                span = true;
            } else if number.is_none()
                && let Some(n) = length::integer(p)
            {
                number = Some(n);
            } else if name.is_none()
                && let Some(n) = p.ident()
            {
                name = Some(n.into());
            } else {
                break;
            }
        }
        match (span, number, name) {
            (false, Some(0), _) | (false, None, None) | (true, None, None) => None,
            (true, Some(n), _) if n < 1 => None,
            (true, n, name) => Some(GridLine::Span(n.unwrap_or(1).min(10_000) as u32, name)),
            (false, Some(n), name) => Some(GridLine::Line(n.clamp(-10_000, 10_000), name)),
            (false, None, Some(name)) => Some(GridLine::Name(name)),
        }
    }
    fn write(&self, out: &mut String) {
        let name = match self {
            GridLine::Auto => return out.push_str("auto"),
            GridLine::Name(n) => return write_ident(n, out),
            GridLine::Line(n, name) => {
                out.push_str(&n.to_string());
                name
            }
            GridLine::Span(n, name) => {
                out.push_str("span");
                if *n != 1 || name.is_none() {
                    out.push_str(&format!(" {n}"));
                }
                name
            }
        };
        if let Some(name) = name {
            out.push(' ');
            write_ident(name, out);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridFlow {
    pub column: bool,
    pub dense: bool,
}

impl Css for GridFlow {
    fn parse(p: &mut Parser) -> Option<Self> {
        let mut dense = p.word("dense");
        let row = p.word("row");
        let column = !row && p.word("column");
        dense = dense || p.word("dense");
        (row || column || dense).then_some(GridFlow { column, dense })
    }
    fn write(&self, out: &mut String) {
        out.push_str(match (self.column, self.dense) {
            (false, false) => "row",
            (false, true) => "row dense",
            (true, false) => "column",
            (true, true) => "column dense",
        });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Reads each text and compares how it is written again.
    pub fn same<T: Css>(cases: &[(&str, &str)]) {
        for (input, want) in cases {
            let mut p = Parser::new(input);
            let got = T::parse(&mut p).filter(|_| p.at_end()).map(|v| to_text(&v));
            assert_eq!(got.as_deref().unwrap_or("invalid"), *want, "{input}");
        }
    }

    pub fn mix<T: Css>(a: &str, b: &str, t: f32) -> String {
        let v = |s| T::parse(&mut Parser::new(s)).unwrap();
        v(a).mix(&v(b), t, Color::BLACK).map_or("none".into(), |v| to_text(&v))
    }

    #[test]
    fn layout_values() {
        same::<Display>(&[("Inline Flex", "inline-flex"), ("block", "block"), ("run-in", "invalid")]);
        same::<Size>(&[("fit-content(20px)", "fit-content(20px)"), ("-1px", "invalid"), ("stretch", "stretch")]);
        same::<AspectRatio>(&[("16/9", "16 / 9"), ("auto 2", "auto 2 / 1"), ("auto", "auto")]);
        same::<Align>(&[
            ("safe center", "safe center"),
            ("last baseline", "last baseline"),
            ("safe normal", "invalid"),
        ]);
        same::<GridTemplate>(&[
            ("[a] 1fr repeat(2, [b] minmax(0, 1fr)) [c d]", "[a] 1fr repeat(2, [b] minmax(0px, 1fr)) [c d]"),
            ("repeat(auto-fill, minmax(100px, 1fr))", "repeat(auto-fill, minmax(100px, 1fr))"),
            ("minmax(1fr, 10px)", "invalid"),
        ]);
        same::<GridAreas>(&[("'a a' 'b .'", "\"a a\" \"b .\""), ("'a b' 'b a'", "invalid"), ("'a' 'a b'", "invalid")]);
        same::<GridLine>(&[("span 2", "span 2"), ("2 / 3", "invalid"), ("foo", "foo"), ("0", "invalid"), ("-1", "-1")]);
        same::<GridFlow>(&[("dense column", "column dense"), ("row", "row"), ("row column", "invalid")]);
        assert_eq!(mix::<GridTemplate>("0fr auto", "1fr auto", 0.5), "0.5fr auto");
        assert_eq!(mix::<Display>("none", "block", 0.25), "none");
        assert!(Display::TableCaption.is_table_part() && !Display::InlineTable.is_table_part());
    }
}
