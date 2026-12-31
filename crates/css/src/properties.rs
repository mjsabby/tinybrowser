//! The properties: one table from which their names, the computed styles and the
//! functions to read, write and mix values are made.

use crate::color::CssColor;
use crate::length::{self, Context, Length};
use crate::tokens::Parser;
use crate::types::{paint::*, text::*, time::*, *};
use crate::vars::Vars;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;
use tb_gfx::Color;

macro_rules! choose {
    ($t:ty,) => {
        <$t as Css>::parse
    };
    ($t:ty, $f:expr) => {
        $f
    };
}

macro_rules! properties {
    ($(
        $(#[$gm:meta])*
        $group:ident $Group:ident $inherited:literal {
            $($field:ident $Name:ident $name:literal: $ty:ty = $initial:expr $(, $parse:expr)?;)*
        }
    )*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u16)]
        pub enum Property { $($($Name,)*)* }

        /// A value together with its property.
        #[derive(Clone, Debug, PartialEq)]
        pub enum Value { $($($Name($ty),)*)* }

        $(
            $(#[$gm])*
            #[derive(Clone, Debug, PartialEq)]
            pub struct $Group { $(pub $field: $ty,)* }
            impl Default for $Group {
                fn default() -> Self {
                    $Group { $($field: $initial,)* }
                }
            }
        )*

        /// The computed values of an element. Groups are shared as long as they are the same.
        #[derive(Clone, Debug, PartialEq)]
        pub struct Style {
            $(pub $group: Rc<$Group>,)*
            /// Custom properties.
            pub vars: Rc<Vars>,
            /// Whether the element would be in a line of text if it were not positioned or
            /// part of a flex box or grid.
            pub was_inline: bool,
        }

        impl Style {
            /// Calls `f` for all properties that differ.
            pub fn differences(&self, other: &Style, mut f: impl FnMut(Property)) {
                $(if !Rc::ptr_eq(&self.$group, &other.$group) {
                    $(if self.$group.$field != other.$group.$field {
                        f(Property::$Name);
                    })*
                })*
            }
            /// Takes over groups that are the same so that they need no more comparing.
            pub fn share(&mut self, other: &Style) {
                $(if !Rc::ptr_eq(&self.$group, &other.$group) && self.$group == other.$group {
                    self.$group = other.$group.clone();
                })*
                if !Rc::ptr_eq(&self.vars, &other.vars) && self.vars == other.vars {
                    self.vars = other.vars.clone();
                }
            }
            fn new() -> Style {
                Style { $($group: Rc::default(),)* vars: Rc::default(), was_inline: true }
            }
            /// The style to start from for a child.
            pub fn inherited(&self) -> Style {
                let initial = Style::initial();
                Style {
                    $($group: if $inherited { self.$group.clone() } else { initial.$group },)*
                    vars: self.vars.clone(),
                    was_inline: true,
                }
            }

            pub fn get(&self, p: Property) -> Value {
                match p { $($(Property::$Name => Value::$Name(self.$group.$field.clone()),)*)* }
            }
            pub fn set(&mut self, v: Value) {
                match v { $($(Value::$Name(v) => if self.$group.$field != v {
                    Rc::make_mut(&mut self.$group).$field = v;
                },)*)* }
            }
            /// Takes over one property of another style.
            pub fn copy(&mut self, p: Property, from: &Style) {
                match p { $($(Property::$Name => if self.$group.$field != from.$group.$field {
                    Rc::make_mut(&mut self.$group).$field = from.$group.$field.clone();
                },)*)* }
            }
            pub fn same(&self, p: Property, other: &Style) -> bool {
                match p { $($(Property::$Name => self.$group.$field == other.$group.$field,)*)* }
            }
            pub fn write(&self, p: Property, out: &mut String) {
                match p { $($(Property::$Name => self.$group.$field.write(out),)*)* }
            }
        }

        impl Value {
            pub fn property(&self) -> Property {
                match self { $($(Value::$Name(_) => Property::$Name,)*)* }
            }
            pub fn computed(&self, cx: &Context) -> Value {
                match self { $($(Value::$Name(v) => Value::$Name(Css::computed(v, cx)),)*)* }
            }
            pub fn write(&self, out: &mut String) {
                match self { $($(Value::$Name(v) => Css::write(v, out),)*)* }
            }
            /// Between two values of the same property.
            pub fn mix(&self, other: &Value, t: f32, current: Color) -> Option<Value> {
                match (self, other) {
                    $($((Value::$Name(a), Value::$Name(b)) => Css::mix(a, b, t, current).map(Value::$Name),)*)*
                    _ => None,
                }
            }
        }

        impl Property {
            pub const ALL: &'static [Property] = &[$($(Property::$Name,)*)*];
            pub const COUNT: usize = Self::ALL.len();
            const NAMES: &'static [&'static str] = &[$($($name,)*)*];
            const INHERITED: &'static [bool] = &[$($({ let _ = $name; $inherited },)*)*];

            pub fn parse(self, p: &mut Parser) -> Option<Value> {
                match self { $($(Property::$Name => {
                    let f: fn(&mut Parser) -> Option<$ty> = choose!($ty, $($parse)?);
                    f(p).map(Value::$Name)
                })*)* }
            }
        }
    };
}

const ZERO: Length = Length::ZERO;
const HALF: Length = Length::Percent(50.0);

fn positive(p: &mut Parser) -> Option<f32> {
    length::positive_number(p)
}
fn share(p: &mut Parser) -> Option<f32> {
    length::number_or_percentage(p).map(|v| v.clamp(0.0, 1.0))
}

properties! {
    font Font true {
        family FontFamily "font-family": List<FontFamily> = Rc::new([FontFamily::Generic("serif")]);
        size FontSize "font-size": Length = Length::Px(16.0), parse_font_size;
        weight FontWeight "font-weight": FontWeight = FontWeight::Number(400.0);
        stretch FontStretch "font-stretch": FontStretch = FontStretch(100.0);
        style FontStyle "font-style": FontStyle = FontStyle::Normal;
        features FontFeatures "font-feature-settings": FontSettings = FontSettings(Rc::new([])), FontSettings::parse_features;
        variations FontVariations "font-variation-settings": FontSettings = FontSettings(Rc::new([]));
        ligatures FontLigatures "font-variant-ligatures": Variant = Variant(0), Variant::parse_ligatures;
        numeric FontNumeric "font-variant-numeric": Variant = Variant(0);
        caps FontCaps "font-variant-caps": Caps = Caps::Normal;
        position FontPosition "font-variant-position": FontPosition = FontPosition::Normal;
        kerning FontKerning "font-kerning": Kerning = Kerning::Auto;
        optical_sizing FontOpticalSizing "font-optical-sizing": AutoNone = AutoNone::Auto;
        synthesis_weight FontSynthesisWeight "font-synthesis-weight": AutoNone = AutoNone::Auto;
        synthesis_style FontSynthesisStyle "font-synthesis-style": AutoNone = AutoNone::Auto;
        line_height LineHeight "line-height": LineHeight = LineHeight::Normal;
        letter_spacing LetterSpacing "letter-spacing": Length = ZERO, parse_spacing;
        word_spacing WordSpacing "word-spacing": Length = ZERO, parse_spacing;
    }
    /// Inherited properties that matter for painting but not for the layout.
    ink Ink true {
        color_scheme ColorScheme "color-scheme": ColorScheme = ColorScheme::NORMAL;
        color Color "color": CssColor = CssColor::BLACK;
        visibility Visibility "visibility": Visibility = Visibility::Visible;
        cursor Cursor "cursor": Cursor = Cursor::Auto, parse_cursor;
        pointer_events PointerEvents "pointer-events": PointerEvents = PointerEvents::Auto;
        user_select UserSelect "user-select": UserSelect = UserSelect::Auto;
        interactivity Interactivity "interactivity": Interactivity = Interactivity::Auto;
        caret_color CaretColor "caret-color": AutoColor = Auto::Auto;
        accent_color AccentColor "accent-color": AutoColor = Auto::Auto;
        scrollbar_color ScrollbarColor "scrollbar-color": ScrollbarColor = ScrollbarColor(None);
        text_shadow TextShadow "text-shadow": List<TextShadow> = Rc::new([]);
        underline_offset UnderlineOffset "text-underline-offset": AutoLength = Auto::Auto;
        underline_position UnderlinePosition "text-underline-position": UnderlinePosition = UnderlinePosition::Auto;
        skip_ink SkipInk "text-decoration-skip-ink": SkipInk = SkipInk::Auto;
        text_fill TextFill "-webkit-text-fill-color": CssColor = CssColor::Current;
        text_stroke TextStroke "-webkit-text-stroke-color": CssColor = CssColor::Current;
        text_stroke_width TextStrokeWidth "-webkit-text-stroke-width": Length = ZERO, parse_line_width;
        paint_order PaintOrder "paint-order": PaintOrder = PaintOrder { stroke_first: false };
        image_rendering ImageRendering "image-rendering": ImageRendering = ImageRendering::Auto;
    }
    text Text true {
        direction Direction "direction": Direction = Direction::Ltr;
        align TextAlign "text-align": TextAlign = TextAlign::Start;
        align_last TextAlignLast "text-align-last": TextAlignLast = TextAlignLast::Auto;
        indent TextIndent "text-indent": Length = ZERO;
        case TextTransform "text-transform": TextCase = TextCase::None;
        collapse WhiteSpaceCollapse "white-space-collapse": WhiteSpaceCollapse = WhiteSpaceCollapse::Collapse;
        wrap TextWrapMode "text-wrap-mode": WrapMode = WrapMode::Wrap;
        wrap_style TextWrapStyle "text-wrap-style": WrapStyle = WrapStyle::Auto;
        word_break WordBreak "word-break": WordBreak = WordBreak::Normal;
        overflow_wrap OverflowWrap "overflow-wrap": OverflowWrap = OverflowWrap::Normal;
        line_break LineBreak "line-break": LineBreak = LineBreak::Auto;
        hyphens Hyphens "hyphens": Hyphens = Hyphens::Manual;
        tab_size TabSize "tab-size": TabSize = TabSize::Spaces(8.0);
        list_type ListStyleType "list-style-type": ListStyle = ListStyle::Counter(CounterStyle::Disc);
        list_position ListStylePosition "list-style-position": ListPosition = ListPosition::Outside;
        list_image ListStyleImage "list-style-image": Image = Image::None;
        quotes Quotes "quotes": Quotes = Quotes::Auto;
        border_collapse BorderCollapse "border-collapse": BorderCollapse = BorderCollapse::Separate;
        border_spacing BorderSpacing "border-spacing": (Length, Length) = (ZERO, ZERO), |p| pair(p, length::positive_length);
        caption_side CaptionSide "caption-side": CaptionSide = CaptionSide::Top;
        empty_cells EmptyCells "empty-cells": EmptyCells = EmptyCells::Show;
    }
    svg Svg true {
        fill Fill "fill": SvgPaint = SvgPaint::Color(CssColor::BLACK);
        fill_opacity FillOpacity "fill-opacity": f32 = 1.0, share;
        fill_rule FillRule "fill-rule": FillRule = FillRule::NonZero;
        stroke Stroke "stroke": SvgPaint = SvgPaint::None;
        stroke_opacity StrokeOpacity "stroke-opacity": f32 = 1.0, share;
        stroke_width StrokeWidth "stroke-width": Length = Length::Px(1.0), parse_svg_length;
        stroke_linecap StrokeLinecap "stroke-linecap": LineCap = LineCap::Butt;
        stroke_linejoin StrokeLinejoin "stroke-linejoin": LineJoin = LineJoin::Miter;
        stroke_miterlimit StrokeMiterlimit "stroke-miterlimit": f32 = 4.0, positive;
        stroke_dasharray StrokeDasharray "stroke-dasharray": Dashes = Dashes(Rc::new([]));
        stroke_dashoffset StrokeDashoffset "stroke-dashoffset": Length = ZERO, parse_svg_offset;
        clip_rule ClipRule "clip-rule": FillRule = FillRule::NonZero;
        text_anchor TextAnchor "text-anchor": TextAnchor = TextAnchor::Start;
        dominant_baseline DominantBaseline "dominant-baseline": Baseline = Baseline::Auto;
        marker_start MarkerStart "marker-start": Reference = Reference(None);
        marker_mid MarkerMid "marker-mid": Reference = Reference(None);
        marker_end MarkerEnd "marker-end": Reference = Reference(None);
        shape_rendering ShapeRendering "shape-rendering": ShapeRendering = ShapeRendering::Auto;
    }
    boxes Boxes false {
        display Display "display": Display = Display::Inline;
        position Position "position": Position = Position::Static;
        top Top "top": AutoLength = Auto::Auto;
        right Right "right": AutoLength = Auto::Auto;
        bottom Bottom "bottom": AutoLength = Auto::Auto;
        left Left "left": AutoLength = Auto::Auto;
        width Width "width": Size = Size::Auto;
        height Height "height": Size = Size::Auto;
        min_width MinWidth "min-width": Size = Size::Auto;
        min_height MinHeight "min-height": Size = Size::Auto;
        max_width MaxWidth "max-width": Size = Size::None, Size::parse_max;
        max_height MaxHeight "max-height": Size = Size::None, Size::parse_max;
        box_sizing BoxSizing "box-sizing": BoxSizing = BoxSizing::Content;
        aspect_ratio AspectRatio "aspect-ratio": AspectRatio = AspectRatio { auto: true, ratio: None };
        margin_top MarginTop "margin-top": AutoLength = AutoLength::ZERO;
        margin_right MarginRight "margin-right": AutoLength = AutoLength::ZERO;
        margin_bottom MarginBottom "margin-bottom": AutoLength = AutoLength::ZERO;
        margin_left MarginLeft "margin-left": AutoLength = AutoLength::ZERO;
        padding_top PaddingTop "padding-top": Length = ZERO, length::positive_length_percentage;
        padding_right PaddingRight "padding-right": Length = ZERO, length::positive_length_percentage;
        padding_bottom PaddingBottom "padding-bottom": Length = ZERO, length::positive_length_percentage;
        padding_left PaddingLeft "padding-left": Length = ZERO, length::positive_length_percentage;
        overflow_x OverflowX "overflow-x": Overflow = Overflow::Visible;
        overflow_y OverflowY "overflow-y": Overflow = Overflow::Visible;
        text_overflow TextOverflow "text-overflow": TextOverflow = TextOverflow::Clip;
        line_clamp LineClamp "-webkit-line-clamp": LineClamp = LineClamp(None);
        vertical_align VerticalAlign "vertical-align": VerticalAlign = VerticalAlign::Baseline;
        unicode_bidi UnicodeBidi "unicode-bidi": UnicodeBidi = UnicodeBidi::Normal;
        table_layout TableLayout "table-layout": TableLayout = TableLayout::Auto;
        contain Contain "contain": Contain = Contain(0);
        content_visibility ContentVisibility "content-visibility": ContentVisibility = ContentVisibility::Visible;
        container_type ContainerType "container-type": ContainerType = ContainerType::Normal;
        container_name ContainerName "container-name": Names = Names(Rc::new([]));
        field_sizing FieldSizing "field-sizing": FieldSizing = FieldSizing::Fixed;
        appearance Appearance "appearance": Appearance = Appearance::None;
        scrollbar_width ScrollbarWidth "scrollbar-width": ScrollbarWidth = ScrollbarWidth::Auto;
        scrollbar_gutter ScrollbarGutter "scrollbar-gutter": ScrollbarGutter = ScrollbarGutter::Auto;
        content Content "content": Content = Content::Normal;
        counter_reset CounterReset "counter-reset": Counters = Counters(Rc::new([]));
        counter_increment CounterIncrement "counter-increment": Counters = Counters(Rc::new([])), Counters::parse_increment;
        counter_set CounterSet "counter-set": Counters = Counters(Rc::new([]));
    }
    flex Flex false {
        direction FlexDirection "flex-direction": FlexDirection = FlexDirection::Row;
        wrap FlexWrap "flex-wrap": FlexWrap = FlexWrap::Nowrap;
        grow FlexGrow "flex-grow": f32 = 0.0, positive;
        shrink FlexShrink "flex-shrink": f32 = 1.0, positive;
        basis FlexBasis "flex-basis": Size = Size::Auto, Size::parse_basis;
        order Order "order": i32 = 0;
        align_content AlignContent "align-content": Align = Align::NORMAL, Align::parse_content;
        align_items AlignItems "align-items": Align = Align::NORMAL, Align::parse_items;
        align_self AlignSelf "align-self": Align = Align::AUTO, Align::parse_self;
        justify_content JustifyContent "justify-content": Align = Align::NORMAL, Align::parse_content;
        justify_items JustifyItems "justify-items": Align = Align::NORMAL, Align::parse_items;
        justify_self JustifySelf "justify-self": Align = Align::AUTO, Align::parse_self;
        row_gap RowGap "row-gap": Gap = Gap(None);
        column_gap ColumnGap "column-gap": Gap = Gap(None);
        rows GridTemplateRows "grid-template-rows": GridTemplate = GridTemplate::None;
        columns GridTemplateColumns "grid-template-columns": GridTemplate = GridTemplate::None;
        areas GridTemplateAreas "grid-template-areas": GridAreas = GridAreas(Rc::new([]));
        auto_rows GridAutoRows "grid-auto-rows": List<Track> = Rc::new([Track::AUTO]);
        auto_columns GridAutoColumns "grid-auto-columns": List<Track> = Rc::new([Track::AUTO]);
        auto_flow GridAutoFlow "grid-auto-flow": GridFlow = GridFlow { column: false, dense: false };
        row_start GridRowStart "grid-row-start": GridLine = GridLine::Auto;
        row_end GridRowEnd "grid-row-end": GridLine = GridLine::Auto;
        column_start GridColumnStart "grid-column-start": GridLine = GridLine::Auto;
        column_end GridColumnEnd "grid-column-end": GridLine = GridLine::Auto;
    }
    /// What borders take of the layout. Without a style the width does not count.
    border Border false {
        top_style BorderTopStyle "border-top-style": BorderStyle = BorderStyle::None;
        right_style BorderRightStyle "border-right-style": BorderStyle = BorderStyle::None;
        bottom_style BorderBottomStyle "border-bottom-style": BorderStyle = BorderStyle::None;
        left_style BorderLeftStyle "border-left-style": BorderStyle = BorderStyle::None;
        top_width BorderTopWidth "border-top-width": Length = Length::Px(3.0), parse_line_width;
        right_width BorderRightWidth "border-right-width": Length = Length::Px(3.0), parse_line_width;
        bottom_width BorderBottomWidth "border-bottom-width": Length = Length::Px(3.0), parse_line_width;
        left_width BorderLeftWidth "border-left-width": Length = Length::Px(3.0), parse_line_width;
    }
    /// The look of borders and outlines.
    edge Edge false {
        top_color BorderTopColor "border-top-color": CssColor = CssColor::Current;
        right_color BorderRightColor "border-right-color": CssColor = CssColor::Current;
        bottom_color BorderBottomColor "border-bottom-color": CssColor = CssColor::Current;
        left_color BorderLeftColor "border-left-color": CssColor = CssColor::Current;
        top_left BorderTopLeftRadius "border-top-left-radius": Radius = Radius::ZERO;
        top_right BorderTopRightRadius "border-top-right-radius": Radius = Radius::ZERO;
        bottom_right BorderBottomRightRadius "border-bottom-right-radius": Radius = Radius::ZERO;
        bottom_left BorderBottomLeftRadius "border-bottom-left-radius": Radius = Radius::ZERO;
        outline_style OutlineStyle "outline-style": OutlineStyle = OutlineStyle::None;
        outline_width OutlineWidth "outline-width": Length = Length::Px(3.0), parse_line_width;
        outline_color OutlineColor "outline-color": AutoColor = Auto::Auto;
        outline_offset OutlineOffset "outline-offset": Length = ZERO, length::length;
    }
    background Background false {
        color BackgroundColor "background-color": CssColor = CssColor::TRANSPARENT;
        image BackgroundImage "background-image": List<Image> = Rc::new([Image::None]);
        x BackgroundPositionX "background-position-x": List<Along> = Rc::new([Along(Length::Percent(0.0))]);
        y BackgroundPositionY "background-position-y": List<Along> = Rc::new([Along(Length::Percent(0.0))]), Along::parse_y;
        size BackgroundSize "background-size": List<BackgroundSize> = Rc::new([BackgroundSize::Size(Auto::Auto, Auto::Auto)]);
        repeat BackgroundRepeat "background-repeat": List<RepeatStyle> = Rc::new([RepeatStyle(Repeat::Repeat, Repeat::Repeat)]);
        origin BackgroundOrigin "background-origin": List<BoxArea> = Rc::new([BoxArea::Padding]);
        clip BackgroundClip "background-clip": List<BoxArea> = Rc::new([BoxArea::Border]);
        attachment BackgroundAttachment "background-attachment": List<Attachment> = Rc::new([Attachment::Scroll]);
        blend BackgroundBlendMode "background-blend-mode": List<BlendMode> = Rc::new([BlendMode::Normal]);
    }
    effects Effects false {
        opacity Opacity "opacity": f32 = 1.0, share;
        z_index ZIndex "z-index": Option<i32> = None;
        transform Transform "transform": Transforms = Transforms(Rc::new([]));
        translate Translate "translate": Translate = Translate(None);
        rotate Rotate "rotate": Rotate = Rotate(None);
        scale Scale "scale": Scale = Scale(None);
        transform_origin TransformOrigin "transform-origin": Place = Place(HALF, HALF), Place::parse_origin;
        transform_box TransformBox "transform-box": TransformBox = TransformBox::View;
        filter Filter "filter": Filters = Filters(Rc::new([]));
        backdrop BackdropFilter "backdrop-filter": Filters = Filters(Rc::new([]));
        shadow BoxShadow "box-shadow": List<Shadow> = Rc::new([]);
        clip_path ClipPath "clip-path": ClipPath = ClipPath::None;
        blend MixBlendMode "mix-blend-mode": BlendMode = BlendMode::Normal;
        isolation Isolation "isolation": Isolation = Isolation::Auto;
        will_change WillChange "will-change": Names = Names(Rc::new([])), Names::parse_commas;
        mask_image MaskImage "mask-image": List<Image> = Rc::new([Image::None]);
        mask_x MaskPositionX "mask-position-x": List<Along> = Rc::new([Along(Length::Percent(0.0))]);
        mask_y MaskPositionY "mask-position-y": List<Along> = Rc::new([Along(Length::Percent(0.0))]), Along::parse_y;
        mask_size MaskSize "mask-size": List<BackgroundSize> = Rc::new([BackgroundSize::Size(Auto::Auto, Auto::Auto)]);
        mask_repeat MaskRepeat "mask-repeat": List<RepeatStyle> = Rc::new([RepeatStyle(Repeat::Repeat, Repeat::Repeat)]);
        mask_origin MaskOrigin "mask-origin": List<BoxArea> = Rc::new([BoxArea::Border]);
        mask_clip MaskClip "mask-clip": List<BoxArea> = Rc::new([BoxArea::Border]);
        mask_mode MaskMode "mask-mode": List<MaskMode> = Rc::new([MaskMode::Match]);
        mask_composite MaskComposite "mask-composite": List<MaskComposite> = Rc::new([MaskComposite::Add]);
        object_fit ObjectFit "object-fit": ObjectFit = ObjectFit::Fill;
        object_position ObjectPosition "object-position": Place = Place(HALF, HALF);
        decoration_line DecorationLine "text-decoration-line": DecorationLine = DecorationLine(0);
        decoration_style DecorationStyle "text-decoration-style": DecorationStyle = DecorationStyle::Solid;
        decoration_color DecorationColor "text-decoration-color": CssColor = CssColor::Current;
        decoration_thickness DecorationThickness "text-decoration-thickness": Thickness = Thickness::Auto;
        stop_color StopColor "stop-color": CssColor = CssColor::BLACK;
        stop_opacity StopOpacity "stop-opacity": f32 = 1.0, share;
        vector_effect VectorEffect "vector-effect": VectorEffect = VectorEffect::None;
    }
    /// How elements react to the user.
    behavior Behavior false {
        resize Resize "resize": Resize = Resize::None;
        touch_action TouchAction "touch-action": TouchAction = TouchAction::AUTO;
        scroll_behavior ScrollBehavior "scroll-behavior": ScrollBehavior = ScrollBehavior::Auto;
        overscroll_x OverscrollX "overscroll-behavior-x": Overscroll = Overscroll::Auto;
        overscroll_y OverscrollY "overscroll-behavior-y": Overscroll = Overscroll::Auto;
        scroll_margin_top ScrollMarginTop "scroll-margin-top": Length = ZERO, length::length;
        scroll_margin_right ScrollMarginRight "scroll-margin-right": Length = ZERO, length::length;
        scroll_margin_bottom ScrollMarginBottom "scroll-margin-bottom": Length = ZERO, length::length;
        scroll_margin_left ScrollMarginLeft "scroll-margin-left": Length = ZERO, length::length;
        scroll_padding_top ScrollPaddingTop "scroll-padding-top": AutoLength = Auto::Auto, AutoLength::parse_positive;
        scroll_padding_right ScrollPaddingRight "scroll-padding-right": AutoLength = Auto::Auto, AutoLength::parse_positive;
        scroll_padding_bottom ScrollPaddingBottom "scroll-padding-bottom": AutoLength = Auto::Auto, AutoLength::parse_positive;
        scroll_padding_left ScrollPaddingLeft "scroll-padding-left": AutoLength = Auto::Auto, AutoLength::parse_positive;
    }
    animation Animation false {
        name AnimationName "animation-name": List<AnimationName> = Rc::new([AnimationName("".into())]);
        duration AnimationDuration "animation-duration": List<Seconds> = Rc::new([Seconds(0.0)]), Seconds::parse_duration;
        easing AnimationTimingFunction "animation-timing-function": List<Easing> = Rc::new([Easing::EASE]);
        delay AnimationDelay "animation-delay": List<Seconds> = Rc::new([Seconds(0.0)]);
        iterations AnimationIterationCount "animation-iteration-count": List<Iterations> = Rc::new([Iterations(1.0)]);
        direction AnimationDirection "animation-direction": List<AnimationDirection> = Rc::new([AnimationDirection::Normal]);
        fill AnimationFillMode "animation-fill-mode": List<FillMode> = Rc::new([FillMode::None]);
        state AnimationPlayState "animation-play-state": List<PlayState> = Rc::new([PlayState::Running]);
        composition AnimationComposition "animation-composition": List<Composition> = Rc::new([Composition::Replace]);
        transition TransitionProperty "transition-property": List<TransitionTarget> = Rc::new([TransitionTarget::All]);
        transition_duration TransitionDuration "transition-duration": List<Seconds> = Rc::new([Seconds(0.0)]), Seconds::parse_duration;
        transition_easing TransitionTimingFunction "transition-timing-function": List<Easing> = Rc::new([Easing::EASE]);
        transition_delay TransitionDelay "transition-delay": List<Seconds> = Rc::new([Seconds(0.0)]);
        transition_behavior TransitionBehavior "transition-behavior": List<TransitionBehavior> = Rc::new([TransitionBehavior::Normal]);
    }
}

/// Pictures for the mouse pointer are not supported: takes the word at the end.
fn parse_cursor(p: &mut Parser) -> Option<Cursor> {
    while let Some(Image::Url(_)) = Image::parse(p) {
        length::number(p);
        length::number(p);
        if !p.comma() {
            return None;
        }
    }
    Cursor::parse(p)
}

/// Other names of properties. The flag says that left and right change places in text
/// from right to left.
const ALIASES: &[(&str, Property, bool)] = &[
    ("inline-size", Property::Width, false),
    ("block-size", Property::Height, false),
    ("min-inline-size", Property::MinWidth, false),
    ("min-block-size", Property::MinHeight, false),
    ("max-inline-size", Property::MaxWidth, false),
    ("max-block-size", Property::MaxHeight, false),
    ("inset-block-start", Property::Top, false),
    ("inset-block-end", Property::Bottom, false),
    ("inset-inline-start", Property::Left, true),
    ("inset-inline-end", Property::Right, true),
    ("margin-block-start", Property::MarginTop, false),
    ("margin-block-end", Property::MarginBottom, false),
    ("margin-inline-start", Property::MarginLeft, true),
    ("margin-inline-end", Property::MarginRight, true),
    ("padding-block-start", Property::PaddingTop, false),
    ("padding-block-end", Property::PaddingBottom, false),
    ("padding-inline-start", Property::PaddingLeft, true),
    ("padding-inline-end", Property::PaddingRight, true),
    ("border-block-start-width", Property::BorderTopWidth, false),
    ("border-block-end-width", Property::BorderBottomWidth, false),
    ("border-inline-start-width", Property::BorderLeftWidth, true),
    ("border-inline-end-width", Property::BorderRightWidth, true),
    ("border-block-start-style", Property::BorderTopStyle, false),
    ("border-block-end-style", Property::BorderBottomStyle, false),
    ("border-inline-start-style", Property::BorderLeftStyle, true),
    ("border-inline-end-style", Property::BorderRightStyle, true),
    ("border-block-start-color", Property::BorderTopColor, false),
    ("border-block-end-color", Property::BorderBottomColor, false),
    ("border-inline-start-color", Property::BorderLeftColor, true),
    ("border-inline-end-color", Property::BorderRightColor, true),
    ("border-start-start-radius", Property::BorderTopLeftRadius, true),
    ("border-start-end-radius", Property::BorderTopRightRadius, true),
    ("border-end-start-radius", Property::BorderBottomLeftRadius, true),
    ("border-end-end-radius", Property::BorderBottomRightRadius, true),
    ("overflow-inline", Property::OverflowX, false),
    ("overflow-block", Property::OverflowY, false),
    ("overscroll-behavior-inline", Property::OverscrollX, false),
    ("overscroll-behavior-block", Property::OverscrollY, false),
    ("scroll-margin-block-start", Property::ScrollMarginTop, false),
    ("scroll-margin-block-end", Property::ScrollMarginBottom, false),
    ("scroll-margin-inline-start", Property::ScrollMarginLeft, true),
    ("scroll-margin-inline-end", Property::ScrollMarginRight, true),
    ("scroll-padding-block-start", Property::ScrollPaddingTop, false),
    ("scroll-padding-block-end", Property::ScrollPaddingBottom, false),
    ("scroll-padding-inline-start", Property::ScrollPaddingLeft, true),
    ("scroll-padding-inline-end", Property::ScrollPaddingRight, true),
    ("font-width", Property::FontStretch, false),
    ("line-clamp", Property::LineClamp, false),
    ("word-wrap", Property::OverflowWrap, false),
    ("grid-row-gap", Property::RowGap, false),
    ("grid-column-gap", Property::ColumnGap, false),
    ("-webkit-appearance", Property::Appearance, false),
    ("-webkit-user-select", Property::UserSelect, false),
    ("-webkit-backdrop-filter", Property::BackdropFilter, false),
    ("-webkit-background-clip", Property::BackgroundClip, false),
    ("-webkit-mask-image", Property::MaskImage, false),
    ("-webkit-mask-size", Property::MaskSize, false),
    ("-webkit-mask-repeat", Property::MaskRepeat, false),
    ("-webkit-mask-clip", Property::MaskClip, false),
    ("-webkit-mask-origin", Property::MaskOrigin, false),
];

/// Properties of others that have no effect here and need no message.
pub fn is_ignored(name: &str) -> bool {
    matches!(
        name,
        "-webkit-font-smoothing"
            | "-moz-osx-font-smoothing"
            | "text-rendering"
            | "-webkit-tap-highlight-color"
            | "-webkit-text-size-adjust"
            | "text-size-adjust"
            | "-webkit-box-orient"
            | "-webkit-overflow-scrolling"
            | "-webkit-user-drag"
            | "-webkit-touch-callout"
            | "print-color-adjust"
            | "-webkit-print-color-adjust"
            | "forced-color-adjust"
            | "color-interpolation-filters"
            | "backface-visibility"
            | "transform-style"
            | "orphans"
            | "widows"
            | "break-inside"
            | "break-before"
            | "break-after"
            | "page-break-inside"
            | "scroll-snap-type"
            | "scroll-snap-align"
            | "scroll-snap-stop"
            | "view-transition-name"
            | "hyphenate-character"
            | "font-display"
            | "interpolate-size"
            | "contain-intrinsic-size"
            | "speak"
    )
}

impl Property {
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
    pub fn is_inherited(self) -> bool {
        Self::INHERITED[self as usize]
    }

    /// The property of a name in lower case, and whether it depends on the direction of
    /// the text.
    pub fn from_name(name: &str) -> Option<(Property, bool)> {
        static NAMES: OnceLock<HashMap<&'static str, (Property, bool)>> = OnceLock::new();
        let map = NAMES.get_or_init(|| {
            let own = Property::ALL.iter().map(|p| (p.name(), (*p, false)));
            own.chain(ALIASES.iter().map(|a| (a.0, (a.1, a.2)))).collect()
        });
        map.get(name).copied()
    }

    /// Whether transitions of `all` leave it out: it changes at once unless allowed.
    pub fn is_discrete(self) -> bool {
        use Property::*;
        matches!(self, Display | ContentVisibility | Content | Position | OverflowX | OverflowY)
    }

    /// The property on the other side, left for right.
    pub fn mirrored(self) -> Property {
        use Property::*;
        match self {
            Left => Right,
            Right => Left,
            MarginLeft => MarginRight,
            MarginRight => MarginLeft,
            PaddingLeft => PaddingRight,
            PaddingRight => PaddingLeft,
            BorderLeftWidth => BorderRightWidth,
            BorderRightWidth => BorderLeftWidth,
            BorderLeftStyle => BorderRightStyle,
            BorderRightStyle => BorderLeftStyle,
            BorderLeftColor => BorderRightColor,
            BorderRightColor => BorderLeftColor,
            BorderTopLeftRadius => BorderTopRightRadius,
            BorderTopRightRadius => BorderTopLeftRadius,
            BorderBottomLeftRadius => BorderBottomRightRadius,
            BorderBottomRightRadius => BorderBottomLeftRadius,
            ScrollMarginLeft => ScrollMarginRight,
            ScrollMarginRight => ScrollMarginLeft,
            ScrollPaddingLeft => ScrollPaddingRight,
            ScrollPaddingRight => ScrollPaddingLeft,
            p => p,
        }
    }
}

impl Value {
    /// The same value for the other side.
    pub fn mirrored(self) -> Value {
        use Value::*;
        match self {
            Left(v) => Right(v),
            Right(v) => Left(v),
            MarginLeft(v) => MarginRight(v),
            MarginRight(v) => MarginLeft(v),
            PaddingLeft(v) => PaddingRight(v),
            PaddingRight(v) => PaddingLeft(v),
            BorderLeftWidth(v) => BorderRightWidth(v),
            BorderRightWidth(v) => BorderLeftWidth(v),
            BorderLeftStyle(v) => BorderRightStyle(v),
            BorderRightStyle(v) => BorderLeftStyle(v),
            BorderLeftColor(v) => BorderRightColor(v),
            BorderRightColor(v) => BorderLeftColor(v),
            BorderTopLeftRadius(v) => BorderTopRightRadius(v),
            BorderTopRightRadius(v) => BorderTopLeftRadius(v),
            BorderBottomLeftRadius(v) => BorderBottomRightRadius(v),
            BorderBottomRightRadius(v) => BorderBottomLeftRadius(v),
            ScrollMarginLeft(v) => ScrollMarginRight(v),
            ScrollMarginRight(v) => ScrollMarginLeft(v),
            ScrollPaddingLeft(v) => ScrollPaddingRight(v),
            ScrollPaddingRight(v) => ScrollPaddingLeft(v),
            v => v,
        }
    }

    /// Completes relative addresses of pictures. Those of parts of the document stay.
    pub fn complete_urls(&mut self, join: &dyn Fn(&str) -> String) {
        let fix = |i: &mut Image| {
            if let Image::Url(u) = i
                && !u.starts_with('#')
            {
                *u = join(u).into();
            }
        };
        match self {
            Value::BackgroundImage(l) | Value::MaskImage(l) => {
                if l.iter().any(|i| matches!(i, Image::Url(_))) {
                    *l = l
                        .iter()
                        .cloned()
                        .map(|mut i| {
                            fix(&mut i);
                            i
                        })
                        .collect();
                }
            }
            Value::ListStyleImage(i) => fix(i),
            Value::Content(Content::Items(l)) => {
                *l = l
                    .iter()
                    .cloned()
                    .map(|mut c| {
                        if let ContentItem::Image(i) = &mut c {
                            fix(i);
                        }
                        c
                    })
                    .collect();
            }
            _ => {}
        }
    }
}

thread_local! {
    static INITIAL: Style = Style::new();
}

impl Style {
    /// The initial values of all properties.
    pub fn initial() -> Style {
        INITIAL.with(Style::clone)
    }

    pub fn is_rtl(&self) -> bool {
        self.text.direction == Direction::Rtl
    }
    pub fn font_size(&self) -> f32 {
        self.font.size.px().unwrap_or(16.0)
    }
    /// The value of `color`, which is what `currentcolor` stands for.
    pub fn color(&self) -> Color {
        self.ink.color.resolve(Color::BLACK)
    }
    /// A colour of this style to paint with.
    pub fn paint(&self, c: &CssColor) -> Color {
        c.resolve(self.color())
    }

    /// The widths of the borders: top, right, bottom and left.
    pub fn border_widths(&self) -> [f32; 4] {
        let b = &self.border;
        let width = |style: BorderStyle, w: &Length| {
            if matches!(style, BorderStyle::None | BorderStyle::Hidden) { 0.0 } else { w.px().unwrap_or(0.0) }
        };
        [
            width(b.top_style, &b.top_width),
            width(b.right_style, &b.right_width),
            width(b.bottom_style, &b.bottom_width),
            width(b.left_style, &b.left_width),
        ]
    }

    /// Whether what overflows is cut off, and can perhaps be scrolled.
    pub fn is_scroll_container(&self) -> bool {
        !matches!(self.boxes.overflow_x, Overflow::Visible | Overflow::Clip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table() {
        for (i, p) in Property::ALL.iter().enumerate() {
            assert_eq!(*p as usize, i);
            assert_eq!(Property::from_name(p.name()), Some((*p, false)));
            assert_eq!(p.mirrored().mirrored(), *p);
            assert_eq!(p.mirrored() != *p, Style::initial().get(*p).mirrored().property() != *p, "{p:?}");
            // Initial values can be written and read again.
            let mut s = String::new();
            Style::initial().write(*p, &mut s);
            let mut parser = Parser::new(&s);
            let v = p.parse(&mut parser).filter(|_| parser.at_end());
            let mut again = String::new();
            v.unwrap_or_else(|| panic!("{p:?}: {s}")).write(&mut again);
            assert_eq!(again, s, "{p:?}");
        }
        const { assert!(Property::COUNT > 200) };
        assert_eq!(Property::from_name("margin-inline-end"), Some((Property::MarginRight, true)));
        println!("{} properties, values of {} bytes", Property::COUNT, size_of::<Value>());
    }

    #[test]
    fn styles_share_groups() {
        let mut a = Style::initial();
        a.set(Value::FontSize(Length::Px(20.0)));
        a.set(Value::Width(Size::Length(Length::Px(5.0))));
        let mut b = a.inherited();
        assert!(Rc::ptr_eq(&a.font, &b.font));
        assert_eq!((b.font_size(), b.boxes.width.clone()), (20.0, Size::Auto));
        b.copy(Property::Width, &a);
        assert!(b.same(Property::Width, &a));
        b.set(Value::BorderTopWidth(Length::Px(2.0)));
        assert_eq!(b.border_widths(), [0.0; 4]);
        b.set(Value::BorderTopStyle(BorderStyle::Solid));
        assert_eq!(b.border_widths(), [2.0, 0.0, 0.0, 0.0]);
    }
}
