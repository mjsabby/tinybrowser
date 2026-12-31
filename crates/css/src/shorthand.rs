//! Properties that set several others.

use crate::color::{self, CssColor};
use crate::length::{self, Length};
use crate::properties::{Property, Style, Value};
use crate::tokens::{Parser, Token};
use crate::types::{paint::*, text::*, time::*, *};
use std::rc::Rc;

pub struct Shorthand {
    pub name: &'static str,
    /// The properties it sets, all of them.
    pub longhands: &'static [Property],
    /// Left and right are start and end of the line.
    pub relative: bool,
    /// Gives a value for each of the properties, in any order.
    parse: fn(&mut Parser, &mut Vec<Value>) -> Option<()>,
}

impl Shorthand {
    pub fn from_name(name: &str) -> Option<&'static Shorthand> {
        // Not many, and names of longhands are looked up first.
        SHORTHANDS.iter().find(|s| s.name == name)
    }

    /// Reads a value. The result has one for each of the properties.
    pub fn parse(&self, p: &mut Parser) -> Option<Vec<Value>> {
        let mut out = Vec::with_capacity(self.longhands.len());
        (self.parse)(p, &mut out)?;
        if !p.at_end() {
            return None;
        }
        // What is not mentioned goes back to the initial value.
        let initial = Style::initial();
        for l in self.longhands {
            if !out.iter().any(|v| v.property() == *l) {
                out.push(initial.get(*l));
            }
        }
        Some(out)
    }
}

/// Reads values for four sides, given in the order of the properties.
macro_rules! sides {
    ($p:ident, $out:ident, $a:ident $b:ident $c:ident $d:ident, $f:expr) => {{
        let [t, r, b, l] = four($p, $f)?;
        $out.extend([Value::$a(t), Value::$b(r), Value::$c(b), Value::$d(l)]);
        Some(())
    }};
}
/// Reads one or two values.
macro_rules! two {
    ($p:ident, $out:ident, $a:ident $b:ident, $f:expr) => {{
        let (a, b) = pair($p, $f)?;
        $out.extend([Value::$a(a), Value::$b(b)]);
        Some(())
    }};
}

type Line = (Length, BorderStyle, CssColor);

/// The width, style and colour of a border in any order.
fn line(p: &mut Parser) -> Option<Line> {
    let (mut width, mut style, mut color) = (None, None, None);
    let mut any = false;
    loop {
        if width.is_none()
            && let Some(w) = parse_line_width(p)
        {
            width = Some(w);
        } else if style.is_none()
            && let Some(s) = BorderStyle::parse(p)
        {
            style = Some(s);
        } else if color.is_none()
            && let Some(c) = color::parse(p)
        {
            color = Some(c);
        } else {
            break;
        }
        any = true;
    }
    any.then(|| {
        (width.unwrap_or(Length::Px(3.0)), style.unwrap_or(BorderStyle::None), color.unwrap_or(CssColor::Current))
    })
}

macro_rules! lines {
    ($p:ident, $out:ident, $($w:ident $s:ident $c:ident),*) => {{
        let (w, s, c) = line($p)?;
        $($out.extend([Value::$w(w.clone()), Value::$s(s), Value::$c(c.clone())]);)*
        Some(())
    }};
}

fn length_percentage(p: &mut Parser) -> Option<Length> {
    length::positive_length_percentage(p)
}

const SHORTHANDS: &[Shorthand] = &[
    Shorthand {
        name: "margin",
        longhands: &[Property::MarginTop, Property::MarginRight, Property::MarginBottom, Property::MarginLeft],
        relative: false,
        parse: |p, out| sides!(p, out, MarginTop MarginRight MarginBottom MarginLeft, AutoLength::parse),
    },
    Shorthand {
        name: "margin-inline",
        longhands: &[Property::MarginLeft, Property::MarginRight],
        relative: true,
        parse: |p, out| two!(p, out, MarginLeft MarginRight, AutoLength::parse),
    },
    Shorthand {
        name: "margin-block",
        longhands: &[Property::MarginTop, Property::MarginBottom],
        relative: false,
        parse: |p, out| two!(p, out, MarginTop MarginBottom, AutoLength::parse),
    },
    Shorthand {
        name: "padding",
        longhands: &[Property::PaddingTop, Property::PaddingRight, Property::PaddingBottom, Property::PaddingLeft],
        relative: false,
        parse: |p, out| sides!(p, out, PaddingTop PaddingRight PaddingBottom PaddingLeft, length_percentage),
    },
    Shorthand {
        name: "padding-inline",
        longhands: &[Property::PaddingLeft, Property::PaddingRight],
        relative: true,
        parse: |p, out| two!(p, out, PaddingLeft PaddingRight, length_percentage),
    },
    Shorthand {
        name: "padding-block",
        longhands: &[Property::PaddingTop, Property::PaddingBottom],
        relative: false,
        parse: |p, out| two!(p, out, PaddingTop PaddingBottom, length_percentage),
    },
    Shorthand {
        name: "inset",
        longhands: &[Property::Top, Property::Right, Property::Bottom, Property::Left],
        relative: false,
        parse: |p, out| sides!(p, out, Top Right Bottom Left, AutoLength::parse),
    },
    Shorthand {
        name: "inset-inline",
        longhands: &[Property::Left, Property::Right],
        relative: true,
        parse: |p, out| two!(p, out, Left Right, AutoLength::parse),
    },
    Shorthand {
        name: "inset-block",
        longhands: &[Property::Top, Property::Bottom],
        relative: false,
        parse: |p, out| two!(p, out, Top Bottom, AutoLength::parse),
    },
    Shorthand {
        name: "border",
        longhands: &[
            Property::BorderTopWidth,
            Property::BorderRightWidth,
            Property::BorderBottomWidth,
            Property::BorderLeftWidth,
            Property::BorderTopStyle,
            Property::BorderRightStyle,
            Property::BorderBottomStyle,
            Property::BorderLeftStyle,
            Property::BorderTopColor,
            Property::BorderRightColor,
            Property::BorderBottomColor,
            Property::BorderLeftColor,
        ],
        relative: false,
        parse: |p, out| {
            lines!(
                p, out,
                BorderTopWidth BorderTopStyle BorderTopColor,
                BorderRightWidth BorderRightStyle BorderRightColor,
                BorderBottomWidth BorderBottomStyle BorderBottomColor,
                BorderLeftWidth BorderLeftStyle BorderLeftColor
            )
        },
    },
    Shorthand {
        name: "border-top",
        longhands: &[Property::BorderTopWidth, Property::BorderTopStyle, Property::BorderTopColor],
        relative: false,
        parse: |p, out| lines!(p, out, BorderTopWidth BorderTopStyle BorderTopColor),
    },
    Shorthand {
        name: "border-right",
        longhands: &[Property::BorderRightWidth, Property::BorderRightStyle, Property::BorderRightColor],
        relative: false,
        parse: |p, out| lines!(p, out, BorderRightWidth BorderRightStyle BorderRightColor),
    },
    Shorthand {
        name: "border-bottom",
        longhands: &[Property::BorderBottomWidth, Property::BorderBottomStyle, Property::BorderBottomColor],
        relative: false,
        parse: |p, out| lines!(p, out, BorderBottomWidth BorderBottomStyle BorderBottomColor),
    },
    Shorthand {
        name: "border-left",
        longhands: &[Property::BorderLeftWidth, Property::BorderLeftStyle, Property::BorderLeftColor],
        relative: false,
        parse: |p, out| lines!(p, out, BorderLeftWidth BorderLeftStyle BorderLeftColor),
    },
    Shorthand {
        name: "border-block-start",
        longhands: &[Property::BorderTopWidth, Property::BorderTopStyle, Property::BorderTopColor],
        relative: false,
        parse: |p, out| lines!(p, out, BorderTopWidth BorderTopStyle BorderTopColor),
    },
    Shorthand {
        name: "border-block-end",
        longhands: &[Property::BorderBottomWidth, Property::BorderBottomStyle, Property::BorderBottomColor],
        relative: false,
        parse: |p, out| lines!(p, out, BorderBottomWidth BorderBottomStyle BorderBottomColor),
    },
    Shorthand {
        name: "border-inline-start",
        longhands: &[Property::BorderLeftWidth, Property::BorderLeftStyle, Property::BorderLeftColor],
        relative: true,
        parse: |p, out| lines!(p, out, BorderLeftWidth BorderLeftStyle BorderLeftColor),
    },
    Shorthand {
        name: "border-inline-end",
        longhands: &[Property::BorderRightWidth, Property::BorderRightStyle, Property::BorderRightColor],
        relative: true,
        parse: |p, out| lines!(p, out, BorderRightWidth BorderRightStyle BorderRightColor),
    },
    Shorthand {
        name: "border-block",
        longhands: &[
            Property::BorderTopWidth,
            Property::BorderTopStyle,
            Property::BorderTopColor,
            Property::BorderBottomWidth,
            Property::BorderBottomStyle,
            Property::BorderBottomColor,
        ],
        relative: false,
        parse: |p, out| {
            lines!(p, out, BorderTopWidth BorderTopStyle BorderTopColor,
                BorderBottomWidth BorderBottomStyle BorderBottomColor)
        },
    },
    Shorthand {
        name: "border-inline",
        longhands: &[
            Property::BorderLeftWidth,
            Property::BorderLeftStyle,
            Property::BorderLeftColor,
            Property::BorderRightWidth,
            Property::BorderRightStyle,
            Property::BorderRightColor,
        ],
        relative: true,
        parse: |p, out| {
            lines!(p, out, BorderLeftWidth BorderLeftStyle BorderLeftColor,
                BorderRightWidth BorderRightStyle BorderRightColor)
        },
    },
    Shorthand {
        name: "border-width",
        longhands: &[
            Property::BorderTopWidth,
            Property::BorderRightWidth,
            Property::BorderBottomWidth,
            Property::BorderLeftWidth,
        ],
        relative: false,
        parse: |p, out| sides!(p, out, BorderTopWidth BorderRightWidth BorderBottomWidth BorderLeftWidth, parse_line_width),
    },
    Shorthand {
        name: "border-style",
        longhands: &[
            Property::BorderTopStyle,
            Property::BorderRightStyle,
            Property::BorderBottomStyle,
            Property::BorderLeftStyle,
        ],
        relative: false,
        parse: |p, out| sides!(p, out, BorderTopStyle BorderRightStyle BorderBottomStyle BorderLeftStyle, BorderStyle::parse),
    },
    Shorthand {
        name: "border-color",
        longhands: &[
            Property::BorderTopColor,
            Property::BorderRightColor,
            Property::BorderBottomColor,
            Property::BorderLeftColor,
        ],
        relative: false,
        parse: |p, out| sides!(p, out, BorderTopColor BorderRightColor BorderBottomColor BorderLeftColor, color::parse),
    },
    Shorthand {
        name: "border-inline-width",
        longhands: &[Property::BorderLeftWidth, Property::BorderRightWidth],
        relative: true,
        parse: |p, out| two!(p, out, BorderLeftWidth BorderRightWidth, parse_line_width),
    },
    Shorthand {
        name: "border-inline-style",
        longhands: &[Property::BorderLeftStyle, Property::BorderRightStyle],
        relative: true,
        parse: |p, out| two!(p, out, BorderLeftStyle BorderRightStyle, BorderStyle::parse),
    },
    Shorthand {
        name: "border-inline-color",
        longhands: &[Property::BorderLeftColor, Property::BorderRightColor],
        relative: true,
        parse: |p, out| two!(p, out, BorderLeftColor BorderRightColor, color::parse),
    },
    Shorthand {
        name: "border-block-width",
        longhands: &[Property::BorderTopWidth, Property::BorderBottomWidth],
        relative: false,
        parse: |p, out| two!(p, out, BorderTopWidth BorderBottomWidth, parse_line_width),
    },
    Shorthand {
        name: "border-block-style",
        longhands: &[Property::BorderTopStyle, Property::BorderBottomStyle],
        relative: false,
        parse: |p, out| two!(p, out, BorderTopStyle BorderBottomStyle, BorderStyle::parse),
    },
    Shorthand {
        name: "border-block-color",
        longhands: &[Property::BorderTopColor, Property::BorderBottomColor],
        relative: false,
        parse: |p, out| two!(p, out, BorderTopColor BorderBottomColor, color::parse),
    },
    Shorthand {
        name: "border-radius",
        longhands: &[
            Property::BorderTopLeftRadius,
            Property::BorderTopRightRadius,
            Property::BorderBottomRightRadius,
            Property::BorderBottomLeftRadius,
        ],
        relative: false,
        parse: |p, out| {
            let [a, b, c, d] = parse_radii(p)?;
            out.extend([
                Value::BorderTopLeftRadius(a),
                Value::BorderTopRightRadius(b),
                Value::BorderBottomRightRadius(c),
                Value::BorderBottomLeftRadius(d),
            ]);
            Some(())
        },
    },
    Shorthand {
        name: "outline",
        longhands: &[Property::OutlineWidth, Property::OutlineStyle, Property::OutlineColor],
        relative: false,
        parse: outline,
    },
    Shorthand {
        name: "overflow",
        longhands: &[Property::OverflowX, Property::OverflowY],
        relative: false,
        parse: |p, out| two!(p, out, OverflowX OverflowY, Overflow::parse),
    },
    Shorthand {
        name: "overscroll-behavior",
        longhands: &[Property::OverscrollX, Property::OverscrollY],
        relative: false,
        parse: |p, out| two!(p, out, OverscrollX OverscrollY, Overscroll::parse),
    },
    Shorthand {
        name: "scroll-margin",
        longhands: &[
            Property::ScrollMarginTop,
            Property::ScrollMarginRight,
            Property::ScrollMarginBottom,
            Property::ScrollMarginLeft,
        ],
        relative: false,
        parse: |p, out| sides!(p, out, ScrollMarginTop ScrollMarginRight ScrollMarginBottom ScrollMarginLeft, length::length),
    },
    Shorthand {
        name: "scroll-padding",
        longhands: &[
            Property::ScrollPaddingTop,
            Property::ScrollPaddingRight,
            Property::ScrollPaddingBottom,
            Property::ScrollPaddingLeft,
        ],
        relative: false,
        parse: |p, out| {
            sides!(p, out, ScrollPaddingTop ScrollPaddingRight ScrollPaddingBottom ScrollPaddingLeft,
                AutoLength::parse_positive)
        },
    },
    Shorthand {
        name: "gap",
        longhands: &[Property::RowGap, Property::ColumnGap],
        relative: false,
        parse: |p, out| two!(p, out, RowGap ColumnGap, Gap::parse),
    },
    Shorthand {
        name: "grid-gap",
        longhands: &[Property::RowGap, Property::ColumnGap],
        relative: false,
        parse: |p, out| two!(p, out, RowGap ColumnGap, Gap::parse),
    },
    Shorthand {
        name: "place-content",
        longhands: &[Property::AlignContent, Property::JustifyContent],
        relative: false,
        parse: |p, out| two!(p, out, AlignContent JustifyContent, Align::parse_content),
    },
    Shorthand {
        name: "place-items",
        longhands: &[Property::AlignItems, Property::JustifyItems],
        relative: false,
        parse: |p, out| two!(p, out, AlignItems JustifyItems, Align::parse_items),
    },
    Shorthand {
        name: "place-self",
        longhands: &[Property::AlignSelf, Property::JustifySelf],
        relative: false,
        parse: |p, out| two!(p, out, AlignSelf JustifySelf, Align::parse_self),
    },
    Shorthand {
        name: "flex",
        longhands: &[Property::FlexGrow, Property::FlexShrink, Property::FlexBasis],
        relative: false,
        parse: flex,
    },
    Shorthand {
        name: "flex-flow",
        longhands: &[Property::FlexDirection, Property::FlexWrap],
        relative: false,
        parse: |p, out| {
            let mut wrap = FlexWrap::parse(p);
            let direction = FlexDirection::parse(p);
            wrap = wrap.or_else(|| FlexWrap::parse(p));
            out.extend(direction.map(Value::FlexDirection));
            out.extend(wrap.map(Value::FlexWrap));
            (!out.is_empty()).then_some(())
        },
    },
    Shorthand {
        name: "grid-row",
        longhands: &[Property::GridRowStart, Property::GridRowEnd],
        relative: false,
        parse: |p, out| {
            let [a, b] = grid_lines(p)?;
            out.extend([Value::GridRowStart(a), Value::GridRowEnd(b)]);
            Some(())
        },
    },
    Shorthand {
        name: "grid-column",
        longhands: &[Property::GridColumnStart, Property::GridColumnEnd],
        relative: false,
        parse: |p, out| {
            let [a, b] = grid_lines(p)?;
            out.extend([Value::GridColumnStart(a), Value::GridColumnEnd(b)]);
            Some(())
        },
    },
    Shorthand {
        name: "grid-area",
        longhands: &[Property::GridRowStart, Property::GridColumnStart, Property::GridRowEnd, Property::GridColumnEnd],
        relative: false,
        parse: |p, out| {
            let [a, b, c, d] = grid_lines(p)?;
            out.extend([
                Value::GridRowStart(a),
                Value::GridColumnStart(b),
                Value::GridRowEnd(c),
                Value::GridColumnEnd(d),
            ]);
            Some(())
        },
    },
    Shorthand {
        name: "grid-template",
        longhands: &[Property::GridTemplateRows, Property::GridTemplateColumns, Property::GridTemplateAreas],
        relative: false,
        parse: grid_template,
    },
    Shorthand {
        name: "grid",
        longhands: &[
            Property::GridTemplateRows,
            Property::GridTemplateColumns,
            Property::GridTemplateAreas,
            Property::GridAutoRows,
            Property::GridAutoColumns,
            Property::GridAutoFlow,
        ],
        relative: false,
        parse: grid,
    },
    Shorthand {
        name: "font",
        longhands: &[
            Property::FontStyle,
            Property::FontWeight,
            Property::FontStretch,
            Property::FontCaps,
            Property::FontSize,
            Property::LineHeight,
            Property::FontFamily,
            Property::FontLigatures,
            Property::FontNumeric,
            Property::FontPosition,
            Property::FontKerning,
            Property::FontFeatures,
            Property::FontVariations,
            Property::FontOpticalSizing,
        ],
        relative: false,
        parse: font,
    },
    Shorthand {
        name: "font-variant",
        longhands: &[Property::FontLigatures, Property::FontNumeric, Property::FontCaps, Property::FontPosition],
        relative: false,
        parse: font_variant,
    },
    Shorthand {
        name: "font-synthesis",
        longhands: &[Property::FontSynthesisWeight, Property::FontSynthesisStyle],
        relative: false,
        parse: |p, out| {
            let none = p.word("none");
            let (mut weight, mut style) = (false, false);
            while !none && !p.at_end() {
                match &*p.ident()?.to_ascii_lowercase() {
                    "weight" => weight = true,
                    "style" => style = true,
                    "small-caps" | "position" => {}
                    _ => return None,
                }
            }
            let v = |on: bool| if on { AutoNone::Auto } else { AutoNone::None };
            out.extend([Value::FontSynthesisWeight(v(weight)), Value::FontSynthesisStyle(v(style))]);
            Some(())
        },
    },
    Shorthand {
        name: "list-style",
        longhands: &[Property::ListStyleType, Property::ListStylePosition, Property::ListStyleImage],
        relative: false,
        parse: list_style,
    },
    Shorthand {
        name: "text-decoration",
        longhands: &[
            Property::DecorationLine,
            Property::DecorationStyle,
            Property::DecorationColor,
            Property::DecorationThickness,
        ],
        relative: false,
        parse: text_decoration,
    },
    Shorthand {
        name: "text-wrap",
        longhands: &[Property::TextWrapMode, Property::TextWrapStyle],
        relative: false,
        parse: |p, out| {
            let mut mode = WrapMode::parse(p);
            let style = WrapStyle::parse(p);
            mode = mode.or_else(|| WrapMode::parse(p));
            out.extend(mode.map(Value::TextWrapMode));
            out.extend(style.map(Value::TextWrapStyle));
            (!out.is_empty()).then_some(())
        },
    },
    Shorthand {
        name: "white-space",
        longhands: &[Property::WhiteSpaceCollapse, Property::TextWrapMode],
        relative: false,
        parse: white_space,
    },
    Shorthand {
        name: "-webkit-text-stroke",
        longhands: &[Property::TextStrokeWidth, Property::TextStroke],
        relative: false,
        parse: |p, out| {
            let mut width = parse_line_width(p);
            let color = color::parse(p);
            width = width.or_else(|| parse_line_width(p));
            out.extend(width.map(Value::TextStrokeWidth));
            out.extend(color.map(Value::TextStroke));
            (!out.is_empty()).then_some(())
        },
    },
    Shorthand {
        name: "marker",
        longhands: &[Property::MarkerStart, Property::MarkerMid, Property::MarkerEnd],
        relative: false,
        parse: |p, out| {
            let r = Reference::parse(p)?;
            out.extend([Value::MarkerStart(r.clone()), Value::MarkerMid(r.clone()), Value::MarkerEnd(r)]);
            Some(())
        },
    },
    Shorthand {
        name: "background-position",
        longhands: &[Property::BackgroundPositionX, Property::BackgroundPositionY],
        relative: false,
        parse: |p, out| {
            let l = p.list(Place::parse)?;
            out.push(Value::BackgroundPositionX(l.iter().map(|v| Along(v.0.clone())).collect()));
            out.push(Value::BackgroundPositionY(l.iter().map(|v| Along(v.1.clone())).collect()));
            Some(())
        },
    },
    Shorthand {
        name: "background",
        longhands: &[
            Property::BackgroundColor,
            Property::BackgroundImage,
            Property::BackgroundPositionX,
            Property::BackgroundPositionY,
            Property::BackgroundSize,
            Property::BackgroundRepeat,
            Property::BackgroundOrigin,
            Property::BackgroundClip,
            Property::BackgroundAttachment,
        ],
        relative: false,
        parse: |p, out| {
            let l = layers(p, false)?;
            out.extend([
                Value::BackgroundColor(l.last()?.color.clone().unwrap_or(CssColor::TRANSPARENT)),
                Value::BackgroundImage(l.iter().map(|l| l.image.clone()).collect()),
                Value::BackgroundPositionX(l.iter().map(|l| Along(l.place.0.clone())).collect()),
                Value::BackgroundPositionY(l.iter().map(|l| Along(l.place.1.clone())).collect()),
                Value::BackgroundSize(l.iter().map(|l| l.size.clone()).collect()),
                Value::BackgroundRepeat(l.iter().map(|l| l.repeat).collect()),
                Value::BackgroundOrigin(l.iter().map(|l| l.origin.unwrap_or(BoxArea::Padding)).collect()),
                Value::BackgroundClip(l.iter().map(|l| l.clip.or(l.origin).unwrap_or(BoxArea::Border)).collect()),
                Value::BackgroundAttachment(l.iter().map(|l| l.attachment).collect()),
            ]);
            Some(())
        },
    },
    Shorthand { name: "mask", longhands: MASK, relative: false, parse: mask },
    Shorthand { name: "-webkit-mask", longhands: MASK, relative: false, parse: mask },
    Shorthand {
        name: "mask-position",
        longhands: &[Property::MaskPositionX, Property::MaskPositionY],
        relative: false,
        parse: |p, out| {
            let l = p.list(Place::parse)?;
            out.push(Value::MaskPositionX(l.iter().map(|v| Along(v.0.clone())).collect()));
            out.push(Value::MaskPositionY(l.iter().map(|v| Along(v.1.clone())).collect()));
            Some(())
        },
    },
    Shorthand {
        name: "container",
        longhands: &[Property::ContainerName, Property::ContainerType],
        relative: false,
        parse: |p, out| {
            out.push(Value::ContainerName(Names::parse(p)?));
            if p.slash() {
                out.push(Value::ContainerType(ContainerType::parse(p)?));
            }
            Some(())
        },
    },
    Shorthand {
        name: "transition",
        longhands: &[
            Property::TransitionProperty,
            Property::TransitionDuration,
            Property::TransitionTimingFunction,
            Property::TransitionDelay,
            Property::TransitionBehavior,
        ],
        relative: false,
        parse: transition,
    },
    Shorthand {
        name: "animation",
        longhands: &[
            Property::AnimationName,
            Property::AnimationDuration,
            Property::AnimationTimingFunction,
            Property::AnimationDelay,
            Property::AnimationIterationCount,
            Property::AnimationDirection,
            Property::AnimationFillMode,
            Property::AnimationPlayState,
        ],
        relative: false,
        parse: animation,
    },
];

const MASK: &[Property] = &[
    Property::MaskImage,
    Property::MaskPositionX,
    Property::MaskPositionY,
    Property::MaskSize,
    Property::MaskRepeat,
    Property::MaskOrigin,
    Property::MaskClip,
    Property::MaskMode,
    Property::MaskComposite,
];

fn outline(p: &mut Parser, out: &mut Vec<Value>) -> Option<()> {
    let (mut width, mut style, mut color) = (None, None, None);
    loop {
        if width.is_none()
            && let Some(w) = parse_line_width(p)
        {
            width = Some(w);
        } else if style.is_none()
            && let Some(s) = OutlineStyle::parse(p)
        {
            style = Some(s);
        } else if color.is_none()
            && let Some(c) = AutoColor::parse(p)
        {
            color = Some(c);
        } else {
            break;
        }
    }
    out.extend(width.map(Value::OutlineWidth));
    out.extend(style.map(Value::OutlineStyle));
    out.extend(color.map(Value::OutlineColor));
    (!out.is_empty()).then_some(())
}

fn flex(p: &mut Parser, out: &mut Vec<Value>) -> Option<()> {
    let zero = Size::Length(Length::Percent(0.0));
    let (mut grow, mut shrink, mut basis) = (1.0, 1.0, None);
    if p.word("none") {
        (grow, shrink, basis) = (0.0, 0.0, Some(Size::Auto));
    } else {
        let mut numbers = false;
        loop {
            // A zero without a unit is a factor and not a width, unless there are two before it.
            if !numbers && let Some(g) = length::positive_number(p) {
                grow = g;
                shrink = length::positive_number(p).unwrap_or(1.0);
                numbers = true;
            } else if basis.is_none()
                && let Some(b) = Size::parse_basis(p)
            {
                basis = Some(b);
            } else {
                break;
            }
        }
        if !numbers && basis.is_none() {
            return None;
        }
    }
    out.extend([Value::FlexGrow(grow), Value::FlexShrink(shrink), Value::FlexBasis(basis.unwrap_or(zero))]);
    Some(())
}

/// Reads up to `N` lines of a grid separated by slashes. A missing one is the same as
/// that two places before if that is a name.
fn grid_lines<const N: usize>(p: &mut Parser) -> Option<[GridLine; N]> {
    let mut l = vec![GridLine::parse(p)?];
    while l.len() < N && p.slash() {
        l.push(GridLine::parse(p)?);
    }
    while l.len() < N {
        let from = &l[l.len().saturating_sub(2) * usize::from(l.len() > 1)];
        l.push(if matches!(from, GridLine::Name(_)) { from.clone() } else { GridLine::Auto });
    }
    l.try_into().ok()
}

fn grid_template(p: &mut Parser, out: &mut Vec<Value>) -> Option<()> {
    if p.attempt(|p| (p.word("none") && p.at_end()).then_some(())).is_some() {
        return Some(());
    }
    // Rows with names of areas.
    if let Some(()) = p.attempt(|p| {
        let (mut rows, mut areas) = (Vec::new(), Vec::new());
        let mut names: Vec<Rc<str>> = Vec::new();
        while !p.at_end() && p.peek() != Token::Delim('/') {
            if let Some(n) = line_names(p) {
                names.extend(n);
                continue;
            }
            areas.push(GridAreas::row(&p.string_token()?));
            if !names.is_empty() {
                rows.push(TrackItem::Names(std::mem::take(&mut names)));
            }
            rows.push(TrackItem::Track(Track::parse(p).unwrap_or(Track::AUTO)));
        }
        if !names.is_empty() {
            rows.push(TrackItem::Names(names));
        }
        let columns = if p.slash() { GridTemplate::parse(p)? } else { GridTemplate::None };
        out.extend([
            Value::GridTemplateAreas(GridAreas::new(areas)?),
            Value::GridTemplateRows(GridTemplate::Tracks(rows.into())),
            Value::GridTemplateColumns(columns),
        ]);
        Some(())
    }) {
        return Some(());
    }
    let rows = GridTemplate::parse(p)?;
    let columns = p.slash().then(|| GridTemplate::parse(p))??;
    out.extend([Value::GridTemplateRows(rows), Value::GridTemplateColumns(columns)]);
    Some(())
}

fn grid(p: &mut Parser, out: &mut Vec<Value>) -> Option<()> {
    let flow = |p: &mut Parser| {
        let mut dense = p.word("dense");
        let found = p.word("auto-flow");
        dense = dense || p.word("dense");
        found.then_some(dense)
    };
    if let Some(dense) = p.attempt(flow) {
        let rows = if p.peek() == Token::Delim('/') { Rc::new([Track::AUTO]) } else { List::<Track>::parse(p)? };
        let columns = p.slash().then(|| GridTemplate::parse(p))??;
        out.extend([
            Value::GridAutoFlow(GridFlow { column: false, dense }),
            Value::GridAutoRows(rows),
            Value::GridTemplateColumns(columns),
        ]);
        return Some(());
    }
    let start = *p;
    if grid_template(p, out).is_some() && p.at_end() {
        return Some(());
    }
    out.clear();
    *p = start;
    let rows = GridTemplate::parse(p)?;
    let dense = p.slash().then(|| flow(p))??;
    let columns = if p.at_end() { Rc::new([Track::AUTO]) } else { List::<Track>::parse(p)? };
    out.extend([
        Value::GridTemplateRows(rows),
        Value::GridAutoFlow(GridFlow { column: true, dense }),
        Value::GridAutoColumns(columns),
    ]);
    Some(())
}

fn font(p: &mut Parser, out: &mut Vec<Value>) -> Option<()> {
    for _ in 0..4 {
        if p.word("normal") {
            continue;
        }
        let taken = |out: &[Value], q: Property| out.iter().any(|v| v.property() == q);
        if !taken(out, Property::FontStyle)
            && let Some(s) = FontStyle::parse(p)
        {
            out.push(Value::FontStyle(s));
        } else if !taken(out, Property::FontWeight)
            && let Some(w) = p.attempt(FontWeight::parse)
        {
            out.push(Value::FontWeight(w));
        } else if !taken(out, Property::FontCaps) && p.word("small-caps") {
            out.push(Value::FontCaps(Caps::Small));
        } else if !taken(out, Property::FontStretch)
            && let Token::Ident(_) = p.peek()
            && let Some(s) = FontStretch::parse(p)
        {
            out.push(Value::FontStretch(s));
        } else {
            break;
        }
    }
    out.push(Value::FontSize(parse_font_size(p)?));
    if p.slash() {
        out.push(Value::LineHeight(LineHeight::parse(p)?));
    }
    out.push(Value::FontFamily(List::parse(p)?));
    Some(())
}

fn font_variant(p: &mut Parser, out: &mut Vec<Value>) -> Option<()> {
    if p.word("normal") {
        return Some(());
    }
    if p.word("none") {
        out.push(Value::FontLigatures(Variant::parse_ligatures(&mut Parser::new("none"))?));
        return Some(());
    }
    let (mut ligatures, mut numeric) = (Variant(0), Variant(0));
    while !p.at_end() {
        if let Some(v) = Variant::parse_ligatures(p) {
            ligatures.0 |= v.0;
        } else if let Some(v) = Variant::parse(p) {
            numeric.0 |= v.0;
        } else if let Some(c) = Caps::parse(p) {
            out.push(Value::FontCaps(c));
        } else {
            out.push(Value::FontPosition(FontPosition::parse(p)?));
        }
    }
    out.extend([Value::FontLigatures(ligatures), Value::FontNumeric(numeric)]);
    Some(())
}

fn list_style(p: &mut Parser, out: &mut Vec<Value>) -> Option<()> {
    let (mut kind, mut position, mut image) = (None, None, None);
    let mut nones = 0;
    while !p.at_end() {
        if p.word("none") {
            nones += 1;
        } else if position.is_none()
            && let Some(v) = ListPosition::parse(p)
        {
            position = Some(v);
        } else if kind.is_none()
            && let Some(v) = ListStyle::parse(p)
        {
            kind = Some(v);
        } else if image.is_none() {
            image = Some(Image::parse(p)?);
        } else {
            return None;
        }
    }
    let none = ListStyle::Counter(CounterStyle::None);
    if nones > 0 && kind.is_none() {
        kind = Some(none);
        nones -= 1;
    }
    if nones > 0 && image.is_some() || nones > 1 {
        return None;
    }
    out.extend(kind.map(Value::ListStyleType));
    out.extend(position.map(Value::ListStylePosition));
    out.extend(image.map(Value::ListStyleImage));
    (!out.is_empty()).then_some(())
}

fn text_decoration(p: &mut Parser, out: &mut Vec<Value>) -> Option<()> {
    while !p.at_end() {
        let v = if let Some(v) = DecorationLine::parse(p) {
            Value::DecorationLine(v)
        } else if let Some(v) = DecorationStyle::parse(p) {
            Value::DecorationStyle(v)
        } else if let Some(v) = Thickness::parse(p) {
            Value::DecorationThickness(v)
        } else {
            Value::DecorationColor(color::parse(p)?)
        };
        if out.iter().any(|o| o.property() == v.property()) {
            return None;
        }
        out.push(v);
    }
    (!out.is_empty()).then_some(())
}

fn white_space(p: &mut Parser, out: &mut Vec<Value>) -> Option<()> {
    use WhiteSpaceCollapse as C;
    use WrapMode as M;
    const OLD: &[(&str, C, M)] = &[
        ("normal", C::Collapse, M::Wrap),
        ("pre", C::Preserve, M::Nowrap),
        ("pre-wrap", C::Preserve, M::Wrap),
        ("pre-line", C::PreserveBreaks, M::Wrap),
    ];
    if let Some(o) = OLD.iter().find(|o| p.word(o.0)) {
        out.extend([Value::WhiteSpaceCollapse(o.1), Value::TextWrapMode(o.2)]);
        return Some(());
    }
    let mut mode = M::parse(p);
    let collapse = C::parse(p);
    mode = mode.or_else(|| M::parse(p));
    out.extend(collapse.map(Value::WhiteSpaceCollapse));
    out.extend(mode.map(Value::TextWrapMode));
    (!out.is_empty()).then_some(())
}

/// One layer of a background or mask.
struct Layer {
    image: Image,
    place: Place,
    size: BackgroundSize,
    repeat: RepeatStyle,
    origin: Option<BoxArea>,
    clip: Option<BoxArea>,
    attachment: Attachment,
    color: Option<CssColor>,
    mode: MaskMode,
    composite: MaskComposite,
}

fn layers(p: &mut Parser, of_mask: bool) -> Option<Vec<Layer>> {
    p.list(|p| {
        let mut l = Layer {
            image: Image::None,
            place: Place(Length::Percent(0.0), Length::Percent(0.0)),
            size: BackgroundSize::Size(Auto::Auto, Auto::Auto),
            repeat: RepeatStyle(Repeat::Repeat, Repeat::Repeat),
            origin: None,
            clip: None,
            attachment: Attachment::Scroll,
            color: None,
            mode: MaskMode::Match,
            composite: MaskComposite::Add,
        };
        // Each part may appear once.
        let mut seen = [false; 6];
        let mut any = false;
        loop {
            if !seen[0]
                && let Some(i) = Image::parse(p)
            {
                (l.image, seen[0]) = (i, true);
            } else if !seen[1]
                && let Some(at) = p.attempt(Place::parse)
            {
                (l.place, seen[1]) = (at, true);
                if p.slash() {
                    l.size = BackgroundSize::parse(p)?;
                }
            } else if !seen[2]
                && let Some(r) = RepeatStyle::parse(p)
            {
                (l.repeat, seen[2]) = (r, true);
            } else if l.clip.is_none()
                && let Some(b) = BoxArea::parse(p)
            {
                if l.origin.is_none() && b != BoxArea::Text { l.origin = Some(b) } else { l.clip = Some(b) }
            } else if !of_mask
                && !seen[3]
                && let Some(a) = Attachment::parse(p)
            {
                (l.attachment, seen[3]) = (a, true);
            } else if !of_mask
                && l.color.is_none()
                && let Some(c) = color::parse(p)
            {
                l.color = Some(c);
            } else if of_mask
                && !seen[4]
                && let Some(m) = MaskMode::parse(p)
            {
                (l.mode, seen[4]) = (m, true);
            } else if of_mask
                && !seen[5]
                && let Some(c) = MaskComposite::parse(p)
            {
                (l.composite, seen[5]) = (c, true);
            } else {
                break;
            }
            any = true;
        }
        // Only the last layer has a colour.
        (any && (l.color.is_none() || p.at_end())).then_some(l)
    })
}

fn mask(p: &mut Parser, out: &mut Vec<Value>) -> Option<()> {
    let l = layers(p, true)?;
    out.extend([
        Value::MaskImage(l.iter().map(|l| l.image.clone()).collect()),
        Value::MaskPositionX(l.iter().map(|l| Along(l.place.0.clone())).collect()),
        Value::MaskPositionY(l.iter().map(|l| Along(l.place.1.clone())).collect()),
        Value::MaskSize(l.iter().map(|l| l.size.clone()).collect()),
        Value::MaskRepeat(l.iter().map(|l| l.repeat).collect()),
        Value::MaskOrigin(l.iter().map(|l| l.origin.unwrap_or(BoxArea::Border)).collect()),
        Value::MaskClip(l.iter().map(|l| l.clip.or(l.origin).unwrap_or(BoxArea::Border)).collect()),
        Value::MaskMode(l.iter().map(|l| l.mode).collect()),
        Value::MaskComposite(l.iter().map(|l| l.composite).collect()),
    ]);
    Some(())
}

fn transition(p: &mut Parser, out: &mut Vec<Value>) -> Option<()> {
    struct One {
        target: Option<TransitionTarget>,
        times: Vec<Seconds>,
        easing: Option<Easing>,
        behavior: Option<TransitionBehavior>,
    }
    let mut none = false;
    let list = p.list(|p| {
        let mut o = One { target: None, times: Vec::new(), easing: None, behavior: None };
        let mut any = false;
        loop {
            if o.times.len() < 2
                && let Some(t) = Seconds::parse(p)
            {
                o.times.push(t);
            } else if o.easing.is_none()
                && let Some(e) = p.attempt(Easing::parse)
            {
                o.easing = Some(e);
            } else if o.behavior.is_none()
                && let Some(b) = TransitionBehavior::parse(p)
            {
                o.behavior = Some(b);
            } else if !none && o.target.is_none() && p.word("none") {
                none = true;
            } else if o.target.is_none()
                && let Some(t) = p.attempt(TransitionTarget::parse)
            {
                o.target = Some(t);
            } else {
                break;
            }
            any = true;
        }
        any.then_some(o)
    })?;
    if none && list.len() > 1 {
        return None;
    }
    let time = |o: &One, i: usize| o.times.get(i).copied().unwrap_or(Seconds(0.0));
    out.extend([
        Value::TransitionProperty(if none {
            Rc::new([])
        } else {
            list.iter().map(|o| o.target.clone().unwrap_or(TransitionTarget::All)).collect()
        }),
        Value::TransitionDuration(list.iter().map(|o| time(o, 0)).collect()),
        Value::TransitionDelay(list.iter().map(|o| time(o, 1)).collect()),
        Value::TransitionTimingFunction(list.iter().map(|o| o.easing.clone().unwrap_or(Easing::EASE)).collect()),
        Value::TransitionBehavior(list.iter().map(|o| o.behavior.unwrap_or(TransitionBehavior::Normal)).collect()),
    ]);
    Some(())
}

fn animation(p: &mut Parser, out: &mut Vec<Value>) -> Option<()> {
    #[derive(Default)]
    struct One {
        name: Option<AnimationName>,
        times: Vec<Seconds>,
        easing: Option<Easing>,
        count: Option<Iterations>,
        direction: Option<AnimationDirection>,
        fill: Option<FillMode>,
        state: Option<PlayState>,
    }
    let list = p.list(|p| {
        let mut o = One::default();
        let mut any = false;
        loop {
            if o.times.len() < 2
                && let Some(t) = Seconds::parse(p)
            {
                o.times.push(t);
            } else if o.easing.is_none()
                && let Some(e) = p.attempt(Easing::parse)
            {
                o.easing = Some(e);
            } else if o.count.is_none()
                && let Some(c) = Iterations::parse(p)
            {
                o.count = Some(c);
            } else if o.direction.is_none()
                && let Some(d) = AnimationDirection::parse(p)
            {
                o.direction = Some(d);
            } else if o.fill.is_none()
                && let Some(f) = FillMode::parse(p)
            {
                o.fill = Some(f);
            } else if o.state.is_none()
                && let Some(s) = PlayState::parse(p)
            {
                o.state = Some(s);
            } else if o.name.is_none()
                && let Some(n) = AnimationName::parse(p)
            {
                o.name = Some(n);
            } else {
                break;
            }
            any = true;
        }
        any.then_some(o)
    })?;
    let time = |o: &One, i: usize| o.times.get(i).copied().unwrap_or(Seconds(0.0));
    out.extend([
        Value::AnimationName(list.iter().map(|o| o.name.clone().unwrap_or(AnimationName("".into()))).collect()),
        Value::AnimationDuration(list.iter().map(|o| time(o, 0)).collect()),
        Value::AnimationDelay(list.iter().map(|o| time(o, 1)).collect()),
        Value::AnimationTimingFunction(list.iter().map(|o| o.easing.clone().unwrap_or(Easing::EASE)).collect()),
        Value::AnimationIterationCount(list.iter().map(|o| o.count.unwrap_or(Iterations(1.0))).collect()),
        Value::AnimationDirection(list.iter().map(|o| o.direction.unwrap_or(AnimationDirection::Normal)).collect()),
        Value::AnimationFillMode(list.iter().map(|o| o.fill.unwrap_or(FillMode::None)).collect()),
        Value::AnimationPlayState(list.iter().map(|o| o.state.unwrap_or(PlayState::Running)).collect()),
    ]);
    Some(())
}

/// Writes a shorthand from the texts of its longhands. `None` if they cannot be put
/// together.
pub fn write(s: &Shorthand, get: &dyn Fn(Property) -> Option<String>) -> Option<String> {
    let l: Vec<String> = s.longhands.iter().map(|p| get(*p)).collect::<Option<_>>()?;
    let sides = |l: &[String]| {
        let n = if l[3] != l[1] {
            4
        } else if l[2] != l[0] {
            3
        } else if l[1] != l[0] {
            2
        } else {
            1
        };
        l[..n].join(" ")
    };
    let same = |l: &[String]| l.iter().all(|v| *v == l[0]);
    let joined = |between: &str| if same(&l) { l[0].clone() } else { l.join(between) };
    Some(match s.name {
        "margin" | "padding" | "inset" | "border-width" | "border-style" | "border-color" | "scroll-margin"
        | "scroll-padding" => sides(&l),
        "border" => {
            if !same(&l[..4]) || !same(&l[4..8]) || !same(&l[8..]) {
                return None;
            }
            [&*l[0], &*l[4], &*l[8]].join(" ")
        }
        "border-radius" => {
            let split = |v: &String| match v.split_once(' ') {
                Some((a, b)) if !v.contains('(') => (a.to_string(), b.to_string()),
                _ => (v.clone(), v.clone()),
            };
            let (x, y): (Vec<String>, Vec<String>) = l.iter().map(split).unzip();
            if x == y { sides(&x) } else { format!("{} / {}", sides(&x), sides(&y)) }
        }
        n if n.ends_with("-inline") || n.ends_with("-block") || n.starts_with("place-") => joined(" "),
        "gap" | "grid-gap" | "overflow" | "overscroll-behavior" => joined(" "),
        "grid-row" | "grid-column" => {
            if l[1] == "auto" {
                l[0].clone()
            } else {
                l.join(" / ")
            }
        }
        "white-space" => match (&*l[0], &*l[1]) {
            ("collapse", "wrap") => "normal".into(),
            ("collapse", "nowrap") => "nowrap".into(),
            ("preserve", "nowrap") => "pre".into(),
            ("preserve", "wrap") => "pre-wrap".into(),
            ("preserve-breaks", "wrap") => "pre-line".into(),
            ("break-spaces", "wrap") => "break-spaces".into(),
            (a, b) => format!("{a} {b}"),
        },
        "text-wrap" => match (&*l[0], &*l[1]) {
            (mode, "auto") => mode.into(),
            ("wrap", style) => style.into(),
            (a, b) => format!("{a} {b}"),
        },
        "text-decoration" => {
            let defaults = ["", "solid", "currentcolor", "auto"];
            let parts: Vec<&str> = l.iter().zip(defaults).filter(|(v, d)| v != d).map(|(v, _)| &**v).collect();
            parts.join(" ")
        }
        "font" => {
            // Style, weight, size/height and family; the rest has to be normal.
            let mut parts: Vec<String> = [(&l[0], "normal"), (&l[3], "normal"), (&l[1], "400")]
                .iter()
                .filter(|v| v.0 != v.1)
                .map(|v| v.0.clone())
                .collect();
            parts.push(if l[5] == "normal" { l[4].clone() } else { format!("{} / {}", l[4], l[5]) });
            parts.push(l[6].clone());
            parts.join(" ")
        }
        "container" => {
            if l[1] == "normal" {
                l[0].clone()
            } else {
                l.join(" / ")
            }
        }
        "background" => {
            if s.longhands[1..].iter().zip(&l[1..]).all(|(p, v)| initial_text(*p) == *v) {
                return Some(l[0].clone());
            }
            let layers = written_layers(&l[1..])?;
            let last = layers.len() - 1;
            let write = |(i, v): (usize, &Vec<&str>)| {
                let color = if i == last { format!("{} ", l[0]) } else { String::new() };
                format!("{color}{} {} {} {} {} / {} {} {}", v[0], v[4], v[7], v[1], v[2], v[3], v[5], v[6])
            };
            layers.iter().enumerate().map(write).collect::<Vec<_>>().join(", ")
        }
        "grid" => {
            let plain = l[3] == "auto" && l[4] == "auto" && l[5] == "row";
            match (&*l[0], &*l[1], &*l[2]) {
                ("none", "none", "none") if plain => "none".into(),
                (rows, columns, "none") if plain => format!("{rows} / {columns}"),
                ("none", columns, "none") if l[4] == "auto" && !l[5].starts_with("column") => {
                    format!(
                        "{} {} / {columns}",
                        l[5].replace("row", "auto-flow").replace("dense", "auto-flow dense"),
                        l[3]
                    )
                }
                (rows, "none", "none") if l[3] == "auto" && l[5].starts_with("column") => {
                    format!("{rows} / {} {}", l[5].replace("column", "auto-flow"), l[4])
                }
                _ => return None,
            }
        }
        "grid-area" => {
            // An end that is the default for its start is left out.
            let implied = |start: &str| match start.starts_with(|c: char| c.is_ascii_digit() || c == '-') {
                false if start != "auto" && !start.starts_with("span") => start.to_string(),
                _ => "auto".to_string(),
            };
            let mut n = 4;
            if l[3] == implied(&l[1]) {
                n = 3;
                if l[2] == implied(&l[0]) {
                    n = if l[1] == implied(&l[0]) { 1 } else { 2 };
                }
            }
            l[..n].join(" / ")
        }
        "grid-template" => l.join(" / "),
        // Only what differs from the initial value.
        "transition" | "animation" | "mask" | "-webkit-mask" => {
            let first = s.longhands.iter().map(|p| initial_text(*p)).collect::<Vec<_>>();
            // The name of an animation comes last, as it could be any word.
            let order: Vec<usize> = match s.name {
                "animation" => (1..l.len()).chain([0]).collect(),
                _ => (0..l.len()).collect(),
            };
            let write = |v: &Vec<&str>| {
                let duration = |i: usize| s.name != "mask" && i == 1 && v[3] != first[3];
                let parts = order.iter().filter(|i| v[**i] != first[**i] || duration(**i)).map(|i| v[*i]);
                let text = parts.collect::<Vec<_>>().join(" ");
                if text.is_empty() { first[0].clone() } else { text }
            };
            written_layers(&l)?.iter().map(write).collect::<Vec<_>>().join(", ")
        }
        _ => l.join(" "),
    })
}

fn initial_text(p: Property) -> String {
    let mut out = String::new();
    Style::initial().write(p, &mut out);
    out
}

/// The values of longhands that are lists, put together for each layer.
fn written_layers(l: &[String]) -> Option<Vec<Vec<&str>>> {
    let lists: Vec<Vec<&str>> = l.iter().map(|v| split_list(v)).collect();
    let n = lists[0].len();
    (0..n).map(|i| lists.iter().map(|v| Some(v[i % v.len()])).collect()).collect()
}

/// Splits a text at the commas that are not inside of brackets or quotes.
fn split_list(s: &str) -> Vec<&str> {
    let (mut depth, mut start, mut quoted) = (0, 0, false);
    let mut out = Vec::new();
    for (i, c) in s.bytes().enumerate() {
        match c {
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[start..].trim());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(name: &str, text: &str) -> String {
        let s = Shorthand::from_name(name).unwrap();
        let Some(values) = s.parse(&mut Parser::new(text)) else { return "invalid".into() };
        let mut out = Vec::new();
        for p in s.longhands {
            let v = values.iter().find(|v| v.property() == *p).unwrap();
            let mut t = String::new();
            v.write(&mut t);
            let mut i = String::new();
            Style::initial().write(*p, &mut i);
            if t != i {
                out.push(format!("{}:{t}", p.name()));
            }
        }
        out.join("; ")
    }

    #[test]
    fn expansion() {
        for (name, text, want) in [
            ("margin", "1px auto", "margin-top:1px; margin-right:auto; margin-bottom:1px; margin-left:auto"),
            ("border-top", "red solid", "border-top-style:solid; border-top-color:rgb(255, 0, 0)"),
            (
                "border-radius",
                "1px / 2px 3px",
                "border-top-left-radius:1px 2px; border-top-right-radius:1px 3px; \
                border-bottom-right-radius:1px 2px; border-bottom-left-radius:1px 3px",
            ),
            ("flex", "1", "flex-grow:1; flex-basis:0%"),
            ("flex", "none", "flex-shrink:0"),
            ("flex", "2 2 10px", "flex-grow:2; flex-shrink:2; flex-basis:10px"),
            ("flex", "auto", "flex-grow:1"),
            ("grid-area", "a", "grid-row-start:a; grid-column-start:a; grid-row-end:a; grid-column-end:a"),
            ("grid-column", "1 / -1", "grid-column-start:1; grid-column-end:-1"),
            (
                "grid-template",
                "'a b' 1fr 'c c' / auto 2fr",
                "grid-template-rows:1fr auto; \
                grid-template-columns:auto 2fr; grid-template-areas:\"a b\" \"c c\"",
            ),
            (
                "grid",
                "auto-flow dense 10px / 1fr",
                "grid-template-columns:1fr; grid-auto-rows:10px; grid-auto-flow:dense",
            ),
            ("grid", "none / 1fr 2fr", "grid-template-columns:1fr 2fr"),
            (
                "font",
                "italic 600 12px/1.5 Inter, serif",
                "font-style:italic; font-weight:600; font-size:12px; \
                line-height:1.5; font-family:Inter, serif",
            ),
            ("font", "12px", "invalid"),
            ("list-style", "none", "list-style-type:none"),
            ("list-style", "square inside", "list-style-type:square; list-style-position:inside"),
            (
                "text-decoration",
                "underline wavy red 2px",
                "text-decoration-line:underline; \
                text-decoration-style:wavy; text-decoration-color:rgb(255, 0, 0); text-decoration-thickness:2px",
            ),
            ("white-space", "pre-wrap", "white-space-collapse:preserve"),
            ("white-space", "nowrap", "text-wrap-mode:nowrap"),
            ("background", "red", "background-color:rgb(255, 0, 0)"),
            (
                "background",
                "url(a) center / cover no-repeat, blue",
                "background-color:rgb(0, 0, 255); \
                background-image:url(\"a\"), none; background-position-x:50%, 0%; background-position-y:50%, 0%; \
                background-size:cover, auto; background-repeat:no-repeat, repeat; \
                background-origin:padding-box, padding-box; background-clip:border-box, border-box; \
                background-attachment:scroll, scroll",
            ),
            ("background", "blue, red", "invalid"),
            (
                "transition",
                "opacity .2s ease-in 1s, all",
                "transition-property:opacity, all; \
                transition-duration:0.2s, 0s; transition-timing-function:ease-in, ease; transition-delay:1s, 0s; \
                transition-behavior:normal, normal",
            ),
            (
                "animation",
                "spin 1s linear infinite",
                "animation-name:spin; animation-duration:1s; \
                animation-timing-function:linear; animation-iteration-count:infinite",
            ),
            ("container", "side / inline-size", "container-name:side; container-type:inline-size"),
        ] {
            assert_eq!(expand(name, text), want, "{name}: {text}");
        }
    }

    #[test]
    fn written() {
        let again = |name: &str, text: &str| {
            let s = Shorthand::from_name(name).unwrap();
            let values = s.parse(&mut Parser::new(text)).unwrap();
            write(s, &|p| {
                let mut t = String::new();
                values.iter().find(|v| v.property() == p)?.write(&mut t);
                Some(t)
            })
        };
        for (name, text) in [
            ("margin", "1px 2px 3px"),
            ("border", "1px solid rgb(1, 2, 3)"),
            ("border-radius", "1px 2px / 3px"),
            ("gap", "1px"),
            ("white-space", "pre"),
            ("grid-column", "1 / span 2"),
            ("background", "rgb(1, 2, 3)"),
            ("text-decoration", "underline"),
        ] {
            assert_eq!(again(name, text).as_deref(), Some(text));
        }
        for s in SHORTHANDS {
            assert!(!s.longhands.is_empty() && Property::from_name(s.name).is_none(), "{}", s.name);
        }
    }
}
