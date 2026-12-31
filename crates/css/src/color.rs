//! Colours as CSS writes them.

use crate::length::{self, Calc, Channels, Context, Kind, quantity, write_number};
use crate::tokens::{Parser, Token};
use std::rc::Rc;
use tb_gfx::{Color, ColorSpace, HueMode, mix_in_space};

/// A colour in the space it was given in.
#[derive(Clone, Copy, Debug)]
pub struct Absolute {
    /// `None` for colours in the old notations, which are written as `rgb()`.
    pub space: Option<ColorSpace>,
    /// NaN where a component is missing.
    pub c: [f32; 3],
    pub alpha: f32,
}

impl PartialEq for Absolute {
    fn eq(&self, o: &Absolute) -> bool {
        let same = |a: f32, b: f32| a == b || a.is_nan() && b.is_nan();
        self.space == o.space && same(self.alpha, o.alpha) && (0..3).all(|i| same(self.c[i], o.c[i]))
    }
}

impl From<Color> for Absolute {
    fn from(c: Color) -> Absolute {
        Absolute { space: None, c: [c.r, c.g, c.b], alpha: c.a }
    }
}

impl Absolute {
    pub fn color(&self) -> Color {
        match self.space {
            None => Color::new(self.c[0], self.c[1], self.c[2], self.alpha),
            Some(s) => Color::from_space(s, self.c, self.alpha),
        }
    }

    /// The components in another space.
    fn components(&self, space: ColorSpace) -> [f32; 3] {
        if self.space.unwrap_or(ColorSpace::Srgb) == space { self.c } else { self.color().to_space(space) }
    }

    pub fn write(&self, out: &mut String) {
        let Some(space) = self.space else {
            let [r, g, b, _] = self.color().to_rgba8();
            let alpha = self.alpha;
            out.push_str(if alpha < 1.0 { "rgba(" } else { "rgb(" });
            out.push_str(&format!("{r}, {g}, {b}"));
            if alpha < 1.0 {
                out.push_str(", ");
                // As few digits as give the same value of 8 bits.
                let byte = (alpha * 255.0).round();
                let short = (alpha * 100.0).round() / 100.0;
                let v = if (short * 255.0).round() == byte { short } else { (alpha * 1000.0).round() / 1000.0 };
                write_number(v, out);
            }
            return out.push(')');
        };
        let (start, scale) = match space {
            ColorSpace::Lab => ("lab(", 1.0),
            ColorSpace::Lch => ("lch(", 1.0),
            ColorSpace::Oklab => ("oklab(", 1.0),
            ColorSpace::Oklch => ("oklch(", 1.0),
            s => (SPACES.iter().find(|x| x.1 == s).map_or("srgb", |x| x.0), 1.0),
        };
        if !start.ends_with('(') {
            out.push_str("color(");
        }
        out.push_str(start);
        for (i, v) in self.c.iter().enumerate() {
            if i > 0 || !start.ends_with('(') {
                out.push(' ');
            }
            if v.is_nan() { out.push_str("none") } else { write_number(v * scale, out) }
        }
        if self.alpha.is_nan() {
            out.push_str(" / none");
        } else if self.alpha < 1.0 {
            out.push_str(" / ");
            write_number(self.alpha, out);
        }
        out.push(')');
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemColor {
    Canvas,
    CanvasText,
    LinkText,
    VisitedText,
    ActiveText,
    ButtonFace,
    ButtonText,
    ButtonBorder,
    Field,
    FieldText,
    Highlight,
    HighlightText,
    SelectedItem,
    SelectedItemText,
    Mark,
    MarkText,
    GrayText,
    AccentColor,
    AccentColorText,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CssColor {
    Absolute(Absolute),
    Current,
    System(SystemColor),
    LightDark(Rc<(CssColor, CssColor)>),
    Mix(Rc<Mix>),
    /// `rgb(from …)` with a colour that is not known yet: that colour, the function and
    /// the rest of its text.
    Relative(Rc<(CssColor, String, String)>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mix {
    space: ColorSpace,
    hue: HueMode,
    a: CssColor,
    b: CssColor,
    /// How much of `b`.
    t: f32,
    /// What the alpha is multiplied with.
    alpha: f32,
}

const SPACES: &[(&str, ColorSpace)] = &[
    ("srgb", ColorSpace::Srgb),
    ("srgb-linear", ColorSpace::SrgbLinear),
    ("display-p3", ColorSpace::DisplayP3),
    ("a98-rgb", ColorSpace::A98Rgb),
    ("prophoto-rgb", ColorSpace::ProPhotoRgb),
    ("rec2020", ColorSpace::Rec2020),
    ("xyz-d50", ColorSpace::XyzD50),
    ("xyz-d65", ColorSpace::XyzD65),
    ("xyz", ColorSpace::XyzD65),
];

impl CssColor {
    pub const BLACK: CssColor = CssColor::Absolute(Absolute { space: None, c: [0.0; 3], alpha: 1.0 });
    pub const TRANSPARENT: CssColor = CssColor::Absolute(Absolute { space: None, c: [0.0; 3], alpha: 0.0 });

    pub fn new(c: Color) -> CssColor {
        CssColor::Absolute(c.into())
    }

    /// The colour to paint with, given the value of `color`.
    pub fn resolve(&self, current: Color) -> Color {
        match self {
            CssColor::Absolute(a) => a.color(),
            _ => current,
        }
    }

    pub fn computed(&self, cx: &Context) -> CssColor {
        match self {
            CssColor::Absolute(_) | CssColor::Current => self.clone(),
            c => CssColor::Absolute(c.absolute(cx)),
        }
    }

    fn absolute(&self, cx: &Context) -> Absolute {
        match self {
            CssColor::Absolute(a) => *a,
            CssColor::Current => cx.color.into(),
            CssColor::System(s) => s.color(cx.dark).into(),
            CssColor::LightDark(p) => if cx.dark { &p.1 } else { &p.0 }.absolute(cx),
            CssColor::Mix(m) => m.apply(m.a.absolute(cx), m.b.absolute(cx)),
            CssColor::Relative(r) => {
                let origin = r.0.absolute(cx);
                match color_function(&r.1, &mut Parser::new(&r.2), Some(origin)) {
                    Some(CssColor::Absolute(a)) => a,
                    _ => Color::TRANSPARENT.into(),
                }
            }
        }
    }

    pub fn write(&self, out: &mut String) {
        match self {
            CssColor::Absolute(a) => a.write(out),
            CssColor::Current => out.push_str("currentcolor"),
            CssColor::System(s) => {
                out.push_str(SYSTEM.iter().find(|x| x.1 == *s).map_or("canvas", |x| x.0));
            }
            CssColor::LightDark(p) => {
                out.push_str("light-dark(");
                p.0.write(out);
                out.push_str(", ");
                p.1.write(out);
                out.push(')');
            }
            CssColor::Mix(m) => {
                out.push_str("color-mix(in ");
                out.push_str(space_name(m.space));
                out.push_str(", ");
                m.a.write(out);
                out.push(' ');
                write_number((1.0 - m.t) * m.alpha * 100.0, out);
                out.push_str("%, ");
                m.b.write(out);
                out.push(' ');
                write_number(m.t * m.alpha * 100.0, out);
                out.push_str("%)");
            }
            CssColor::Relative(r) => {
                out.push_str(&r.1);
                out.push_str("(from ");
                r.0.write(out);
                out.push(' ');
                out.push_str(&r.2);
                out.push(')');
            }
        }
    }

    /// Between two computed colours, for animations.
    pub fn mix(&self, other: &CssColor, t: f32, current: Color) -> CssColor {
        if self == other {
            return self.clone();
        }
        let abs = |c: &CssColor| match c {
            CssColor::Absolute(a) => *a,
            _ => current.into(),
        };
        let (a, b) = (abs(self), abs(other));
        let old = a.space.is_none() && b.space.is_none();
        let space = if old { ColorSpace::Srgb } else { ColorSpace::Oklab };
        let (c, alpha) =
            mix_in_space(space, HueMode::Shorter, (a.components(space), a.alpha), (b.components(space), b.alpha), t);
        let alpha = alpha.clamp(0.0, 1.0);
        CssColor::Absolute(if old {
            Absolute { space: None, c: c.map(|v| v.clamp(0.0, 1.0)), alpha }
        } else {
            Absolute { space: Some(space), c, alpha }
        })
    }

    pub fn is_old_notation(&self) -> bool {
        !matches!(self, CssColor::Absolute(Absolute { space: Some(_), .. }))
    }
}

pub fn space_name(s: ColorSpace) -> &'static str {
    match s {
        ColorSpace::Lab => "lab",
        ColorSpace::Lch => "lch",
        ColorSpace::Oklab => "oklab",
        ColorSpace::Oklch => "oklch",
        ColorSpace::Hsl => "hsl",
        ColorSpace::Hwb => "hwb",
        s => SPACES.iter().find(|x| x.1 == s).map_or("srgb", |x| x.0),
    }
}

impl Mix {
    fn apply(&self, a: Absolute, b: Absolute) -> Absolute {
        // Hues of the same family keep missing components.
        let part = |x: Absolute| (x.components(self.space), x.alpha);
        let (c, alpha) = mix_in_space(self.space, self.hue, part(a), part(b), self.t);
        let alpha = alpha * self.alpha;
        match self.space {
            // These have no notation of their own for results.
            ColorSpace::Hsl | ColorSpace::Hwb => {
                let c = Color::from_space(self.space, c, 1.0);
                Absolute { space: Some(ColorSpace::Srgb), c: [c.r, c.g, c.b], alpha }
            }
            s => Absolute { space: Some(s), c, alpha },
        }
    }
}

const SYSTEM: &[(&str, SystemColor)] = &[
    ("canvas", SystemColor::Canvas),
    ("canvastext", SystemColor::CanvasText),
    ("linktext", SystemColor::LinkText),
    ("visitedtext", SystemColor::VisitedText),
    ("activetext", SystemColor::ActiveText),
    ("buttonface", SystemColor::ButtonFace),
    ("buttontext", SystemColor::ButtonText),
    ("buttonborder", SystemColor::ButtonBorder),
    ("field", SystemColor::Field),
    ("fieldtext", SystemColor::FieldText),
    ("highlight", SystemColor::Highlight),
    ("highlighttext", SystemColor::HighlightText),
    ("selecteditem", SystemColor::SelectedItem),
    ("selecteditemtext", SystemColor::SelectedItemText),
    ("mark", SystemColor::Mark),
    ("marktext", SystemColor::MarkText),
    ("graytext", SystemColor::GrayText),
    ("accentcolor", SystemColor::AccentColor),
    ("accentcolortext", SystemColor::AccentColorText),
];

impl SystemColor {
    pub fn color(self, dark: bool) -> Color {
        use SystemColor::*;
        let (light, night) = match self {
            Canvas => (0xffffff, 0x121212),
            CanvasText | FieldText | ButtonText => (0x000000, 0xffffff),
            LinkText => (0x0000ee, 0x9e9eff),
            VisitedText => (0x551a8b, 0xd0adf0),
            ActiveText => (0xff0000, 0xff9e9e),
            ButtonFace => (0xefefef, 0x6b6b6b),
            ButtonBorder => (0x767676, 0x858585),
            Field => (0xffffff, 0x3b3b3b),
            Highlight => (0xb3d7ff, 0x3f638b),
            HighlightText => (0x000000, 0xffffff),
            SelectedItem => (0x1967d2, 0x99c8ff),
            SelectedItemText => (0xffffff, 0x3b3b3b),
            Mark => (0xffff00, 0xffff00),
            MarkText => (0x000000, 0x000000),
            GrayText => (0x808080, 0x808080),
            AccentColor => (0x0075ff, 0x99c8ff),
            AccentColorText => (0xffffff, 0x000000),
        };
        Color::hex(if dark { night } else { light })
    }
}

pub fn parse(p: &mut Parser) -> Option<CssColor> {
    p.attempt(|p| match p.next() {
        Token::Hash(h) => hex(&h).map(CssColor::new),
        Token::Ident(name) => named(&name.to_ascii_lowercase()),
        Token::Function(name) => {
            let mut inner = p.block();
            color_function(&name.to_ascii_lowercase(), &mut inner, None)
        }
        _ => None,
    })
}

/// Reads a whole text as a colour that does not depend on anything, as for a canvas.
pub fn parse_absolute(s: &str, current: Color, dark: bool) -> Option<Color> {
    let mut p = Parser::new(s);
    let c = parse(&mut p).filter(|_| p.at_end())?;
    let cx = Context { dark, color: current, ..Context::BASIC };
    Some(c.absolute(&cx).color())
}

fn hex(h: &str) -> Option<Color> {
    let digits: Vec<u8> = h.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
    let byte = |i: usize| match digits.len() {
        3 | 4 => digits.get(i).map(|d| d * 17),
        _ => digits.get(i * 2..i * 2 + 2).map(|d| d[0] * 16 + d[1]),
    };
    if !matches!(digits.len(), 3 | 4 | 6 | 8) {
        return None;
    }
    Some(Color::rgba8(byte(0)?, byte(1)?, byte(2)?, byte(3).unwrap_or(255)))
}

fn named(name: &str) -> Option<CssColor> {
    if let Ok(i) = NAMED.binary_search_by(|n| n.0.cmp(name)) {
        return Some(CssColor::new(Color::hex(NAMED[i].1)));
    }
    match name {
        "transparent" => Some(CssColor::TRANSPARENT),
        "currentcolor" => Some(CssColor::Current),
        _ => SYSTEM.iter().find(|s| s.0 == name).map(|s| CssColor::System(s.1)),
    }
}

/// Reads the `in oklch longer hue` of mixes and gradients, without the `in`.
pub fn interpolation(p: &mut Parser) -> Option<(ColorSpace, HueMode)> {
    let name = p.ident()?.to_ascii_lowercase();
    let space = match &*name {
        "lab" => ColorSpace::Lab,
        "lch" => ColorSpace::Lch,
        "oklab" => ColorSpace::Oklab,
        "oklch" => ColorSpace::Oklch,
        "hsl" => ColorSpace::Hsl,
        "hwb" => ColorSpace::Hwb,
        n => SPACES.iter().find(|s| s.0 == n)?.1,
    };
    let mut hue = HueMode::Shorter;
    if space.hue_index().is_some() {
        let modes = [
            ("shorter", HueMode::Shorter),
            ("longer", HueMode::Longer),
            ("increasing", HueMode::Increasing),
            ("decreasing", HueMode::Decreasing),
        ];
        if let Some(m) = modes.iter().find(|m| p.word(m.0)) {
            hue = m.1;
            if !p.word("hue") {
                return None;
            }
        }
    }
    Some((space, hue))
}

/// One component: a number, a percentage of `whole`, or `none`. The flag says whether it
/// was a percentage.
fn component(p: &mut Parser, whole: f32, names: Channels) -> Option<(f32, bool)> {
    if p.word("none") {
        return Some((f32::NAN, false));
    }
    match quantity(p, names)? {
        (Calc::Number(v), Kind::Number) => Some((v, false)),
        (Calc::Percent(v), _) => Some((v / 100.0 * whole, true)),
        _ => None,
    }
}

fn hue(p: &mut Parser, names: Channels) -> Option<f32> {
    if p.word("none") {
        return Some(f32::NAN);
    }
    match quantity(p, names)? {
        (Calc::Number(v) | Calc::Angle(v), _) if v.is_finite() => Some(v),
        _ => None,
    }
}

fn alpha_value(p: &mut Parser, names: Channels) -> Option<f32> {
    let (v, _) = component(p, 1.0, names)?;
    Some(if v.is_nan() { v } else { v.clamp(0.0, 1.0) })
}

fn color_function(name: &str, p: &mut Parser, origin: Option<Absolute>) -> Option<CssColor> {
    match name {
        "color-mix" => return color_mix(p),
        "light-dark" => {
            let a = parse(p)?;
            let b = p.comma().then(|| parse(p))??;
            return p.done(CssColor::LightDark(Rc::new((a, b))));
        }
        _ => {}
    }
    // The colour that the channels start from.
    let mut origin = origin;
    if origin.is_none() && p.word("from") {
        let c = parse(p)?;
        match c {
            CssColor::Absolute(a) => origin = Some(a),
            c => {
                // Checked with any colour, computed when it is known.
                let rest = p.rest().trim().to_string();
                color_function(name, &mut Parser::new(&rest), Some(Color::BLACK.into()))?;
                return Some(CssColor::Relative(Rc::new((c, name.to_string(), rest))));
            }
        }
    }
    let relative = origin.is_some();
    let (space, names): (ColorSpace, [&str; 3]) = match name {
        "rgb" | "rgba" => (ColorSpace::Srgb, ["r", "g", "b"]),
        "hsl" | "hsla" => (ColorSpace::Hsl, ["h", "s", "l"]),
        "hwb" => (ColorSpace::Hwb, ["h", "w", "b"]),
        "lab" => (ColorSpace::Lab, ["l", "a", "b"]),
        "oklab" => (ColorSpace::Oklab, ["l", "a", "b"]),
        "lch" => (ColorSpace::Lch, ["l", "c", "h"]),
        "oklch" => (ColorSpace::Oklch, ["l", "c", "h"]),
        "color" => {
            let n = p.ident()?.to_ascii_lowercase();
            let s = SPACES.iter().find(|s| s.0 == n)?.1;
            (s, if matches!(s, ColorSpace::XyzD50 | ColorSpace::XyzD65) { ["x", "y", "z"] } else { ["r", "g", "b"] })
        }
        _ => return None,
    };
    // In relative colours the names stand for the channels, in the units of the function.
    let scale = match name {
        "rgb" | "rgba" => [255.0; 3],
        "hsl" | "hsla" | "hwb" => [1.0, 100.0, 100.0],
        _ => [1.0; 3],
    };
    let mut channels: Vec<(&str, f32)> = Vec::new();
    if let Some(o) = origin {
        let c = o.components(space);
        channels.extend((0..3).map(|i| (names[i], if c[i].is_nan() { 0.0 } else { c[i] * scale[i] })));
        channels.push(("alpha", if o.alpha.is_nan() { 0.0 } else { o.alpha }));
    }
    let n: Channels = &channels;

    let mut old = false;
    let mut separate = |p: &mut Parser, first: bool| {
        if first {
            old = !relative && matches!(space, ColorSpace::Srgb | ColorSpace::Hsl) && name != "color" && p.comma();
            true
        } else {
            !old || p.comma()
        }
    };
    let c = match space {
        ColorSpace::Srgb if name != "color" => {
            let (r, pr) = component(p, 255.0, n)?;
            separate(p, true);
            let (g, pg) = component(p, 255.0, n)?;
            if !separate(p, false) {
                return None;
            }
            let (b, pb) = component(p, 255.0, n)?;
            if old && (pr != pg || pg != pb || r.is_nan() || g.is_nan() || b.is_nan()) {
                return None;
            }
            [r / 255.0, g / 255.0, b / 255.0]
        }
        ColorSpace::Hsl | ColorSpace::Hwb => {
            let h = hue(p, n)?;
            separate(p, true);
            let (s, ps) = component(p, 100.0, n)?;
            if !separate(p, false) {
                return None;
            }
            let (l, pl) = component(p, 100.0, n)?;
            if old && !(ps && pl) {
                return None;
            }
            [h, (s / 100.0).max(0.0), l / 100.0]
        }
        ColorSpace::Lab | ColorSpace::Oklab => {
            let ok = space == ColorSpace::Oklab;
            let (whole, side) = if ok { (1.0, 0.4) } else { (100.0, 125.0) };
            let l = component(p, whole, n)?.0;
            let l = if l.is_nan() { l } else { l.clamp(0.0, whole) };
            [l, component(p, side, n)?.0, component(p, side, n)?.0]
        }
        ColorSpace::Lch | ColorSpace::Oklch => {
            let ok = space == ColorSpace::Oklch;
            let (whole, side) = if ok { (1.0, 0.4) } else { (100.0, 150.0) };
            let l = component(p, whole, n)?.0;
            let c = component(p, side, n)?.0;
            let l = if l.is_nan() { l } else { l.clamp(0.0, whole) };
            let h = hue(p, n)?;
            [l, if c.is_nan() { c } else { c.max(0.0) }, h]
        }
        _ => [component(p, 1.0, n)?.0, component(p, 1.0, n)?.0, component(p, 1.0, n)?.0],
    };
    let mut alpha = origin.map_or(1.0, |o| o.alpha);
    if if old { p.comma() } else { p.slash() } {
        alpha = alpha_value(p, n)?;
    }
    if !p.at_end() || c.iter().any(|v| v.is_infinite()) {
        return None;
    }
    let absolute = match space {
        ColorSpace::Srgb | ColorSpace::Hsl | ColorSpace::Hwb if name != "color" => {
            if relative {
                let c = Color::from_space(space, c, alpha);
                Absolute { space: Some(ColorSpace::Srgb), c: [c.r, c.g, c.b], alpha }
            } else {
                let alpha = if alpha.is_nan() { 0.0 } else { alpha };
                let mut c = Color::from_space(space, c, alpha);
                // Rounded to what 8 bits can hold.
                for v in [&mut c.r, &mut c.g, &mut c.b] {
                    *v = (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
                }
                c.into()
            }
        }
        s => Absolute { space: Some(s), c, alpha },
    };
    Some(CssColor::Absolute(absolute))
}

fn color_mix(p: &mut Parser) -> Option<CssColor> {
    let (space, hue) = if p.word("in") {
        let i = interpolation(p)?;
        if !p.comma() {
            return None;
        }
        i
    } else {
        (ColorSpace::Oklab, HueMode::Shorter)
    };
    let part = |p: &mut Parser| {
        let share = |p: &mut Parser| length::percentage(p).filter(|v| (0.0..=100.0).contains(v));
        let before = share(p);
        let c = parse(p)?;
        Some((c, before.or_else(|| share(p))))
    };
    let (a, p1) = part(p)?;
    let (b, p2) = p.comma().then(|| part(p))??;
    let (p1, p2) = match (p1, p2) {
        (None, None) => (50.0, 50.0),
        (Some(x), None) => (x, 100.0 - x),
        (None, Some(y)) => (100.0 - y, y),
        (Some(x), Some(y)) => (x, y),
    };
    let total = p1 + p2;
    if total <= 0.0 || !p.at_end() {
        return None;
    }
    let mix = Mix { space, hue, t: p2 / total, alpha: (total / 100.0).min(1.0), a, b };
    Some(match (&mix.a, &mix.b) {
        (CssColor::Absolute(a), CssColor::Absolute(b)) => CssColor::Absolute(mix.apply(*a, *b)),
        _ => CssColor::Mix(Rc::new(mix)),
    })
}

const NAMED: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("grey", 0x808080),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn computed(s: &str) -> String {
        let cx = Context { dark: true, color: Color::hex(0x336699), ..Context::BASIC };
        let mut p = Parser::new(s);
        let Some(c) = parse(&mut p).filter(|_| p.at_end()) else { return "invalid".into() };
        let mut out = String::new();
        c.computed(&cx).write(&mut out);
        out
    }

    /// The expected texts are what Chromium computes.
    #[test]
    fn notations() {
        assert!(NAMED.is_sorted_by(|a, b| a.0 < b.0));
        for (input, want) in [
            ("#1a2b3c", "rgb(26, 43, 60)"),
            ("#F008", "rgba(255, 0, 0, 0.533)"),
            ("RebeccaPurple", "rgb(102, 51, 153)"),
            ("transparent", "rgba(0, 0, 0, 0)"),
            ("rgba(1, 2, 3, .5)", "rgba(1, 2, 3, 0.5)"),
            ("rgb(10% 20% 30% / 25%)", "rgba(26, 51, 77, 0.25)"),
            ("rgb(300 -5 12.6)", "rgb(255, 0, 13)"),
            ("hsl(120deg 100% 25%)", "rgb(0, 128, 0)"),
            ("hsl(200, 50%, 40%)", "rgb(51, 119, 153)"),
            ("hwb(90 10% 20%)", "rgb(115, 204, 26)"),
            ("oklch(70% 0.1 200 / 0.5)", "oklch(0.7 0.1 200 / 0.5)"),
            ("oklch(0.7 none 200)", "oklch(0.7 none 200)"),
            ("lab(50% 40 -20%)", "lab(50 40 -25)"),
            ("color(display-p3 1 0.5 0)", "color(display-p3 1 0.5 0)"),
            ("color(xyz 0.1 0.2 0.3)", "color(xyz-d65 0.1 0.2 0.3)"),
            ("color-mix(in srgb, red, blue)", "color(srgb 0.5 0 0.5)"),
            ("color-mix(in srgb, red 25%, currentcolor)", "color(srgb 0.4 0.3 0.45)"),
            ("color-mix(in srgb, white 20%, black 20%)", "color(srgb 0.5 0.5 0.5 / 0.4)"),
            ("light-dark(red, blue)", "rgb(0, 0, 255)"),
            ("rgb(from red r g 128)", "color(srgb 1 0 0.501961)"),
            ("rgb(from currentcolor calc(r * 2) g b / 50%)", "color(srgb 0.4 0.4 0.6 / 0.5)"),
            ("hsl(from #336699 h s calc(l + 10))", "color(srgb 0.25 0.5 0.75)"),
        ] {
            assert_eq!(computed(input), want, "{input}");
        }
        for bad in ["#12345", "rgb(1, 2 3)", "rgb(1 2)", "hsl(1, 2, 3)", "bluu", "color(foo 1 2 3)", "rgb(1 2 3 4)"] {
            assert_eq!(computed(bad), "invalid", "{bad}");
        }
    }

    #[test]
    fn animated() {
        let c = |s| parse(&mut Parser::new(s)).unwrap();
        let mut out = String::new();
        c("red").mix(&c("rgb(0 0 255 / 0)"), 0.5, Color::BLACK).write(&mut out);
        assert_eq!(out, "rgba(255, 0, 0, 0.5)");
    }
}
