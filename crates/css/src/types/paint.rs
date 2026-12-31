//! Values of the properties of backgrounds, borders, effects and drawings.

use super::*;
use tb_gfx::{ColorSpace, HueMode, Transform};

// ---- images ----------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Image {
    None,
    Url(Rc<str>),
    Gradient(Rc<CssGradient>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extent {
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
}

const EXTENTS: &[(&str, Extent)] = &[
    ("closest-side", Extent::ClosestSide),
    ("farthest-side", Extent::FarthestSide),
    ("closest-corner", Extent::ClosestCorner),
    ("farthest-corner", Extent::FarthestCorner),
];

impl Extent {
    fn name(self) -> &'static str {
        EXTENTS[self as usize].0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum GradientShape {
    /// Degrees, 0 is up.
    Angle(f32),
    /// Towards a side or corner: -1, 0 or 1 for each direction.
    To(i8, i8),
    Circle(Extent),
    Ellipse(Extent),
    CircleOf(Length),
    EllipseOf(Length, Length),
    Conic(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum GradientStop {
    Color(CssColor, Option<Length>),
    /// Where the colours around it are mixed half and half.
    Hint(Length),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CssGradient {
    pub shape: GradientShape,
    pub center: Place,
    /// Positions in conic gradients are percentages of a turn.
    pub stops: Vec<GradientStop>,
    pub repeat: bool,
    pub space: Option<(ColorSpace, HueMode)>,
}

impl CssGradient {
    /// The space in which the colours are mixed.
    pub fn mixing(&self) -> (ColorSpace, HueMode) {
        self.space.unwrap_or_else(|| {
            let old = self.stops.iter().all(|s| match s {
                GradientStop::Color(c, _) => c.is_old_notation(),
                _ => true,
            });
            (if old { ColorSpace::Srgb } else { ColorSpace::Oklab }, HueMode::Shorter)
        })
    }

    fn parse(name: &str, p: &mut Parser) -> Option<CssGradient> {
        let name = name.strip_prefix("-webkit-").unwrap_or(name);
        let repeat = name.starts_with("repeating-");
        let kind = name.strip_prefix("repeating-").unwrap_or(name).strip_suffix("-gradient")?;
        let start = p.position();
        let mut space = None;
        if p.word("in") {
            space = Some(color::interpolation(p)?);
        }
        let mut center = Place::CENTER;
        let shape = match kind {
            "linear" => linear_shape(p)?,
            "radial" => radial_shape(p)?,
            "conic" => {
                let from = p.word("from");
                GradientShape::Conic(if from { angle_or_zero(p)? } else { 0.0 })
            }
            _ => return None,
        };
        if kind != "linear" && p.word("at") {
            center = Place::parse(p)?;
        }
        if space.is_none() && p.word("in") {
            space = Some(color::interpolation(p)?);
        }
        if p.position() != start && !p.comma() {
            return None;
        }
        let stops = stops(p, kind == "conic")?;
        Some(CssGradient { shape, center, stops, repeat, space })
    }

    fn computed(&self, cx: &Context) -> CssGradient {
        let shape = match &self.shape {
            GradientShape::CircleOf(l) => GradientShape::CircleOf(l.computed(cx)),
            GradientShape::EllipseOf(a, b) => GradientShape::EllipseOf(a.computed(cx), b.computed(cx)),
            s => s.clone(),
        };
        let stop = |s: &GradientStop| match s {
            GradientStop::Color(c, at) => GradientStop::Color(c.computed(cx), at.as_ref().map(|l| l.computed(cx))),
            GradientStop::Hint(l) => GradientStop::Hint(l.computed(cx)),
        };
        let stops = self.stops.iter().map(stop).collect();
        CssGradient { shape, stops, center: self.center.computed(cx), repeat: self.repeat, space: self.space }
    }

    fn write(&self, out: &mut String) {
        let mut parts: Vec<String> = Vec::new();
        let kind = match &self.shape {
            GradientShape::Angle(_) | GradientShape::To(..) => "linear",
            GradientShape::Conic(_) => "conic",
            _ => "radial",
        };
        match &self.shape {
            GradientShape::Angle(180.0) | GradientShape::To(0, 1) | GradientShape::Conic(0.0) => {}
            GradientShape::Ellipse(Extent::FarthestCorner) => {}
            GradientShape::Angle(a) => parts.push(to_text(a) + "deg"),
            GradientShape::To(x, y) => {
                let mut words = vec!["to"];
                words.extend(["left", "right"].get((*x as usize).wrapping_add(1) / 2).filter(|_| *x != 0));
                words.extend(["top", "bottom"].get((*y as usize).wrapping_add(1) / 2).filter(|_| *y != 0));
                parts.push(words.join(" "));
            }
            GradientShape::Conic(a) => parts.push(format!("from {}deg", to_text(a))),
            GradientShape::Circle(Extent::FarthestCorner) => parts.push("circle".into()),
            GradientShape::Circle(e) => parts.push(format!("circle {}", e.name())),
            GradientShape::Ellipse(e) => parts.push(e.name().into()),
            GradientShape::CircleOf(l) => parts.push(to_text(l)),
            GradientShape::EllipseOf(a, b) => parts.push(format!("{} {}", to_text(a), to_text(b))),
        }
        if self.center != Place::CENTER {
            parts.push(format!("at {}", to_text(&self.center)));
        }
        if let Some((space, hue)) = self.space {
            let hue = match hue {
                HueMode::Shorter => "",
                HueMode::Longer => " longer hue",
                HueMode::Increasing => " increasing hue",
                HueMode::Decreasing => " decreasing hue",
            };
            parts.push(format!("in {}{hue}", color::space_name(space)));
        }
        out.push_str(if self.repeat { "repeating-" } else { "" });
        out.push_str(kind);
        out.push_str("-gradient(");
        out.push_str(&parts.join(" "));
        for (i, s) in self.stops.iter().enumerate() {
            out.push_str(if i > 0 || !parts.is_empty() { ", " } else { "" });
            match s {
                GradientStop::Color(c, at) => {
                    c.write(out);
                    if let Some(at) = at {
                        out.push(' ');
                        at.write(out);
                    }
                }
                GradientStop::Hint(at) => at.write(out),
            }
        }
        out.push(')');
    }

    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        if self.stops.len() != o.stops.len() || self.repeat != o.repeat {
            return None;
        }
        let shape = match (&self.shape, &o.shape) {
            (GradientShape::Angle(x), GradientShape::Angle(y)) => GradientShape::Angle(x.mix(y, t, c)?),
            (GradientShape::Conic(x), GradientShape::Conic(y)) => GradientShape::Conic(x.mix(y, t, c)?),
            (GradientShape::CircleOf(x), GradientShape::CircleOf(y)) => GradientShape::CircleOf(x.mix(y, t)),
            (x, y) if x == y => x.clone(),
            _ => return None,
        };
        let stops = self.stops.iter().zip(&o.stops).map(|(x, y)| match (x, y) {
            (GradientStop::Color(x, None), GradientStop::Color(y, None)) => {
                Some(GradientStop::Color(x.mix(y, t, c), None))
            }
            (GradientStop::Color(x, Some(p)), GradientStop::Color(y, Some(q))) => {
                Some(GradientStop::Color(x.mix(y, t, c), Some(p.mix(q, t))))
            }
            (GradientStop::Hint(p), GradientStop::Hint(q)) => Some(GradientStop::Hint(p.mix(q, t))),
            _ => None,
        });
        let stops = stops.collect::<Option<Vec<_>>>()?;
        let center = Css::mix(&self.center, &o.center, t, c)?;
        Some(CssGradient { shape, center, stops, repeat: self.repeat, space: self.space })
    }
}

fn angle_or_zero(p: &mut Parser) -> Option<f32> {
    length::angle(p).or_else(|| p.attempt(|p| length::number(p).filter(|v| *v == 0.0)))
}

fn linear_shape(p: &mut Parser) -> Option<GradientShape> {
    if let Some(a) = length::angle(p) {
        return Some(GradientShape::Angle(a));
    }
    if !p.word("to") {
        return Some(GradientShape::Angle(180.0));
    }
    let (mut x, mut y) = (0, 0);
    loop {
        if x == 0 && p.word("left") {
            x = -1;
        } else if x == 0 && p.word("right") {
            x = 1;
        } else if y == 0 && p.word("top") {
            y = -1;
        } else if y == 0 && p.word("bottom") {
            y = 1;
        } else {
            return ((x, y) != (0, 0)).then_some(GradientShape::To(x, y));
        }
    }
}

fn radial_shape(p: &mut Parser) -> Option<GradientShape> {
    let (mut circle, mut ellipse, mut extent) = (false, false, None);
    let mut sizes = Vec::new();
    loop {
        if !circle && !ellipse && p.word("circle") {
            circle = true;
        } else if !circle && !ellipse && p.word("ellipse") {
            ellipse = true;
        } else if extent.is_none() && sizes.is_empty() {
            if let Some(e) = EXTENTS.iter().find(|e| p.word(e.0)) {
                extent = Some(e.1);
            } else if let Some(l) = length::positive_length_percentage(p) {
                sizes.push(l);
                sizes.extend(length::positive_length_percentage(p));
            } else {
                break;
            }
        } else {
            break;
        }
    }
    let extent = extent.unwrap_or(Extent::FarthestCorner);
    Some(match (&sizes[..], circle) {
        ([], true) => GradientShape::Circle(extent),
        ([], false) => GradientShape::Ellipse(extent),
        ([r], _) if !ellipse => GradientShape::CircleOf(r.clone()),
        ([a, b], false) => GradientShape::EllipseOf(a.clone(), b.clone()),
        _ => return None,
    })
}

fn stops(p: &mut Parser, conic: bool) -> Option<Vec<GradientStop>> {
    let place = |p: &mut Parser| {
        if !conic {
            return length::length_percentage(p);
        }
        p.attempt(|p| match length::angle(p) {
            Some(a) => Some(Length::Percent(a / 3.6)),
            None => length::length_percentage(p).filter(|l| matches!(l, Length::Percent(_) | Length::Px(0.0))),
        })
    };
    let mut stops = Vec::new();
    loop {
        let before = place(p);
        if let Some(c) = color::parse(p) {
            let at = before.or_else(|| place(p));
            let second = if at.is_some() { place(p) } else { None };
            stops.push(GradientStop::Color(c.clone(), at));
            if second.is_some() {
                stops.push(GradientStop::Color(c, second));
            }
        } else if matches!(stops.last(), Some(GradientStop::Color(..))) {
            stops.push(GradientStop::Hint(before?));
        } else {
            return None;
        }
        if !p.comma() {
            break;
        }
    }
    (p.at_end() && matches!(stops.last(), Some(GradientStop::Color(..)))).then_some(stops)
}

/// Takes the image for the highest resolution.
fn image_set(p: &mut Parser) -> Option<Image> {
    let mut best: Option<(f32, Image)> = None;
    p.list(|p| {
        let image = p.string_token().map(|s| Image::Url(s.into())).or_else(|| Image::parse(p))?;
        let mut density = 1.0;
        loop {
            if let Some(mut t) = p.function("type") {
                t.string_token()?;
            } else if let Token::Dimension(v, u) = p.peek() {
                p.next();
                density = if u.eq_ignore_ascii_case("dpi") { v / 96.0 } else { v };
            } else {
                break;
            }
        }
        if best.as_ref().is_none_or(|b| density > b.0) {
            best = Some((density, image));
        }
        Some(())
    })?;
    p.done(best?.1)
}

impl InList for Image {
    fn mix_lists(a: &[Self], b: &[Self], t: f32, c: Color) -> Option<Vec<Self>> {
        if a.len() != b.len() {
            return None;
        }
        a.iter().zip(b).map(|(a, b)| a.mix(b, t, c)).collect()
    }
}

impl Css for Image {
    fn parse(p: &mut Parser) -> Option<Self> {
        p.attempt(|p| match p.next() {
            Token::Ident(w) if w.eq_ignore_ascii_case("none") => Some(Image::None),
            Token::Url(u) => Some(Image::Url(u.into())),
            Token::Function(name) => {
                let mut f = p.block();
                let name = name.to_ascii_lowercase();
                match &*name {
                    "url" | "src" => {
                        let u = f.string_token()?;
                        f.done(Image::Url(u.into()))
                    }
                    "image-set" | "-webkit-image-set" => image_set(&mut f),
                    n if n.ends_with("-gradient") => CssGradient::parse(n, &mut f).map(|g| Image::Gradient(Rc::new(g))),
                    _ => None,
                }
            }
            _ => None,
        })
    }
    fn computed(&self, cx: &Context) -> Self {
        match self {
            Image::Gradient(g) => Image::Gradient(Rc::new(g.computed(cx))),
            i => i.clone(),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            Image::None => out.push_str("none"),
            Image::Url(u) => write_url(u, out),
            Image::Gradient(g) => g.write(out),
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        match (self, o) {
            (Image::Gradient(a), Image::Gradient(b)) => a.mix(b, t, c).map(|g| Image::Gradient(Rc::new(g))),
            (a, b) => (a == b).then(|| a.clone()),
        }
    }
}

fn write_url(u: &str, out: &mut String) {
    out.push_str("url(");
    write_string(u, out);
    out.push(')');
}

/// Reads only addresses.
fn url(p: &mut Parser) -> Option<Rc<str>> {
    p.attempt(|p| match Image::parse(p)? {
        Image::Url(u) => Some(u),
        _ => None,
    })
}

// ---- positions and backgrounds -----------------------------------------------------

/// A position as offsets from the left and top.
#[derive(Clone, Debug, PartialEq)]
pub struct Place(pub Length, pub Length);

impl Place {
    pub const CENTER: Place = Place(Length::Percent(50.0), Length::Percent(50.0));

    /// The point around which transforms happen. A third length is ignored.
    pub fn parse_origin(p: &mut Parser) -> Option<Place> {
        p.attempt(|p| {
            let start = *p;
            let place = Place::parse(p);
            if place.is_some() && (p.at_end() || length::length(p).is_some()) {
                return place;
            }
            *p = start;
            let two = [Part::parse(p)?, Part::parse(p)?];
            length::length(p)?;
            Place::from_parts(&two)
        })
    }
}

/// A part of a position.
enum Part {
    X(f32),
    Y(f32),
    Center,
    Offset(Length),
}

impl Part {
    fn parse(p: &mut Parser) -> Option<Part> {
        const WORDS: [(&str, Part); 5] = [
            ("left", Part::X(0.0)),
            ("right", Part::X(100.0)),
            ("top", Part::Y(0.0)),
            ("bottom", Part::Y(100.0)),
            ("center", Part::Center),
        ];
        let word = WORDS.into_iter().find(|w| p.word(w.0)).map(|w| w.1);
        word.or_else(|| length::length_percentage(p).map(Part::Offset))
    }
    fn plain(&self) -> Length {
        match self {
            Part::X(v) | Part::Y(v) => Length::Percent(*v),
            Part::Center => Length::Percent(50.0),
            Part::Offset(l) => l.clone(),
        }
    }
}

impl Place {
    fn from_parts(parts: &[Part]) -> Option<Self> {
        let center = || Length::Percent(50.0);
        match parts {
            [] => None,
            [y @ Part::Y(_)] => Some(Place(center(), y.plain())),
            [x] => Some(Place(x.plain(), center())),
            [y @ Part::Y(_), x @ (Part::X(_) | Part::Center)] | [y @ Part::Center, x @ Part::X(_)] => {
                Some(Place(x.plain(), y.plain()))
            }
            [Part::Y(_), _] | [_, Part::X(_)] => None,
            [x, y] => Some(Place(x.plain(), y.plain())),
            // With offsets from the sides.
            list => {
                let (mut x, mut y) = (None, None);
                let mut i = 0;
                while i < list.len() {
                    let offset = match list.get(i + 1) {
                        Some(Part::Offset(l)) => Some(l),
                        _ => None,
                    };
                    let place = |v: f32| match (v, offset) {
                        (v, None) => Length::Percent(v),
                        (0.0, Some(l)) => l.clone(),
                        (_, Some(l)) => l.from_end(),
                    };
                    match &list[i] {
                        Part::X(v) if x.is_none() => x = Some(place(*v)),
                        Part::Y(v) if y.is_none() => y = Some(place(*v)),
                        Part::Center if offset.is_none() => {}
                        _ => return None,
                    }
                    i += if offset.is_some() { 2 } else { 1 };
                }
                Some(Place(x.unwrap_or_else(center), y.unwrap_or_else(center)))
            }
        }
    }
}

impl Css for Place {
    fn parse(p: &mut Parser) -> Option<Self> {
        let mut parts = Vec::new();
        while parts.len() < 4
            && let Some(part) = Part::parse(p)
        {
            parts.push(part);
        }
        Self::from_parts(&parts)
    }
    fn computed(&self, cx: &Context) -> Self {
        Place(self.0.computed(cx), self.1.computed(cx))
    }
    fn write(&self, out: &mut String) {
        self.0.write(out);
        out.push(' ');
        self.1.write(out);
    }
    fn mix(&self, o: &Self, t: f32, _: Color) -> Option<Self> {
        Some(Place(self.0.mix(&o.0, t), self.1.mix(&o.1, t)))
    }
}

/// Where a background is along one axis, as offset from the left or top.
#[derive(Clone, Debug, PartialEq)]
pub struct Along(pub Length);

impl InList for Along {
    fn mix_lists(a: &[Self], b: &[Self], t: f32, c: Color) -> Option<Vec<Self>> {
        mix_repeating(a, b, t, c)
    }
}
impl Along {
    fn read(p: &mut Parser, start: &str, end: &str) -> Option<Self> {
        if p.word("center") {
            return Some(Along(Length::Percent(50.0)));
        }
        if p.word(start) {
            return Some(Along(length::length_percentage(p).unwrap_or(Length::Percent(0.0))));
        }
        if p.word(end) {
            return Some(Along(length::length_percentage(p).map_or(Length::Percent(100.0), |l| l.from_end())));
        }
        length::length_percentage(p).map(Along)
    }
    pub fn parse_y(p: &mut Parser) -> Option<List<Along>> {
        p.list(|p| Along::read(p, "top", "bottom")).map(Into::into)
    }
}
impl Css for Along {
    fn parse(p: &mut Parser) -> Option<Self> {
        Along::read(p, "left", "right")
    }
    fn computed(&self, cx: &Context) -> Self {
        Along(self.0.computed(cx))
    }
    fn write(&self, out: &mut String) {
        self.0.write(out);
    }
    fn mix(&self, o: &Self, t: f32, _: Color) -> Option<Self> {
        Some(Along(self.0.mix(&o.0, t)))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BackgroundSize {
    Cover,
    Contain,
    Size(AutoLength, AutoLength),
}

impl InList for BackgroundSize {
    fn mix_lists(a: &[Self], b: &[Self], t: f32, c: Color) -> Option<Vec<Self>> {
        mix_repeating(a, b, t, c)
    }
}
impl Css for BackgroundSize {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("cover") {
            return Some(BackgroundSize::Cover);
        }
        if p.word("contain") {
            return Some(BackgroundSize::Contain);
        }
        let w = AutoLength::parse_positive(p)?;
        Some(BackgroundSize::Size(w, AutoLength::parse_positive(p).unwrap_or(Auto::Auto)))
    }
    fn computed(&self, cx: &Context) -> Self {
        match self {
            BackgroundSize::Size(w, h) => BackgroundSize::Size(w.computed(cx), h.computed(cx)),
            s => s.clone(),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            BackgroundSize::Cover => out.push_str("cover"),
            BackgroundSize::Contain => out.push_str("contain"),
            BackgroundSize::Size(w, h) => {
                w.write(out);
                if !(w.is_auto() && h.is_auto()) {
                    out.push(' ');
                    h.write(out);
                }
            }
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        match (self, o) {
            (BackgroundSize::Size(a, b), BackgroundSize::Size(x, y)) => {
                Some(BackgroundSize::Size(a.mix(x, t, c)?, b.mix(y, t, c)?))
            }
            _ => None,
        }
    }
}

/// How a background repeats across and down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepeatStyle(pub Repeat, pub Repeat);

impl InList for RepeatStyle {}
impl Css for RepeatStyle {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("repeat-x") {
            return Some(RepeatStyle(Repeat::Repeat, Repeat::NoRepeat));
        }
        if p.word("repeat-y") {
            return Some(RepeatStyle(Repeat::NoRepeat, Repeat::Repeat));
        }
        pair(p, Repeat::parse).map(|(x, y)| RepeatStyle(x, y))
    }
    fn write(&self, out: &mut String) {
        match (self.0, self.1) {
            (Repeat::Repeat, Repeat::NoRepeat) => out.push_str("repeat-x"),
            (Repeat::NoRepeat, Repeat::Repeat) => out.push_str("repeat-y"),
            (x, y) => (x, y).write(out),
        }
    }
}

// ---- borders ---------------------------------------------------------------------

/// The width of a border; the names are lengths.
pub fn parse_line_width(p: &mut Parser) -> Option<Length> {
    let named = [("thin", 1.0), ("medium", 3.0), ("thick", 5.0)].into_iter().find(|n| p.word(n.0));
    named.map(|n| Length::Px(n.1)).or_else(|| length::positive_length(p))
}

/// The two radii of a corner.
#[derive(Clone, Debug, PartialEq)]
pub struct Radius(pub Length, pub Length);

impl Radius {
    pub const ZERO: Radius = Radius(Length::ZERO, Length::ZERO);
}
impl Css for Radius {
    fn parse(p: &mut Parser) -> Option<Self> {
        pair(p, length::positive_length_percentage).map(|(x, y)| Radius(x, y))
    }
    fn computed(&self, cx: &Context) -> Self {
        Radius(self.0.computed(cx), self.1.computed(cx))
    }
    fn write(&self, out: &mut String) {
        self.0.write(out);
        if self.0 != self.1 {
            out.push(' ');
            self.1.write(out);
        }
    }
    fn mix(&self, o: &Self, t: f32, _: Color) -> Option<Self> {
        Some(Radius(self.0.mix(&o.0, t), self.1.mix(&o.1, t)))
    }
}

/// Reads one to four values and extends them to all four sides.
pub fn four<T: Clone>(p: &mut Parser, f: impl Fn(&mut Parser) -> Option<T>) -> Option<[T; 4]> {
    let mut l = vec![f(p)?];
    while l.len() < 4
        && let Some(v) = f(p)
    {
        l.push(v);
    }
    let from = [[0, 0, 0, 0], [0, 1, 0, 1], [0, 1, 2, 1], [0, 1, 2, 3]][l.len() - 1];
    Some(from.map(|i| l[i].clone()))
}

/// Reads the radii of all corners: `1px 2px / 3px`.
pub fn parse_radii(p: &mut Parser) -> Option<[Radius; 4]> {
    let x = four(p, length::positive_length_percentage)?;
    let y = if p.slash() { four(p, length::positive_length_percentage)? } else { x.clone() };
    Some(std::array::from_fn(|i| Radius(x[i].clone(), y[i].clone())))
}

/// Writes four values with as few as possible.
pub fn write_sides<T: Css>(l: &[T; 4], out: &mut String) {
    let n = if l[3] != l[1] {
        4
    } else if l[2] != l[0] {
        3
    } else if l[1] != l[0] {
        2
    } else {
        1
    };
    for (i, v) in l[..n].iter().enumerate() {
        out.push_str(if i > 0 { " " } else { "" });
        v.write(out);
    }
}

pub fn write_radii(c: &[Radius; 4], out: &mut String) {
    let x = c.each_ref().map(|r| r.0.clone());
    let y = c.each_ref().map(|r| r.1.clone());
    write_sides(&x, out);
    if x != y {
        out.push_str(" / ");
        write_sides(&y, out);
    }
}

// ---- shadows ---------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Shadow {
    pub x: Length,
    pub y: Length,
    pub blur: Length,
    pub spread: Length,
    pub color: CssColor,
    pub inset: bool,
}

impl Shadow {
    fn read(p: &mut Parser, of_text: bool) -> Option<Shadow> {
        let (mut color, mut inset, mut lengths) = (None, false, Vec::new());
        loop {
            if !of_text && !inset && p.word("inset") {
                inset = true;
                continue;
            }
            if color.is_none()
                && let Some(c) = color::parse(p)
            {
                color = Some(c);
                continue;
            }
            if lengths.is_empty()
                && let Some(x) = length::length(p)
            {
                lengths = vec![x, length::length(p)?];
                lengths.extend(length::positive_length(p));
                if !of_text && lengths.len() == 3 {
                    lengths.extend(length::length(p));
                }
                continue;
            }
            break;
        }
        let mut l = lengths.into_iter();
        Some(Shadow {
            x: l.next()?,
            y: l.next()?,
            blur: l.next().unwrap_or(Length::ZERO),
            spread: l.next().unwrap_or(Length::ZERO),
            color: color.unwrap_or(CssColor::Current),
            inset,
        })
    }

    /// One that cannot be seen, to start from.
    fn neutral(inset: bool) -> Shadow {
        const ZERO: Length = Length::ZERO;
        Shadow { x: ZERO, y: ZERO, blur: ZERO, spread: ZERO, color: CssColor::TRANSPARENT, inset }
    }
}

impl InList for Shadow {
    const CAN_BE_NONE: bool = true;
    fn mix_lists(a: &[Self], b: &[Self], t: f32, c: Color) -> Option<Vec<Self>> {
        let mix = |i: usize| match (a.get(i), b.get(i)) {
            (Some(x), Some(y)) => x.mix(y, t, c),
            (Some(x), None) => x.mix(&Shadow::neutral(x.inset), t, c),
            (None, Some(y)) => Shadow::neutral(y.inset).mix(y, t, c),
            _ => None,
        };
        (0..a.len().max(b.len())).map(mix).collect()
    }
}

impl Css for Shadow {
    fn parse(p: &mut Parser) -> Option<Self> {
        Shadow::read(p, false)
    }
    fn computed(&self, cx: &Context) -> Self {
        Shadow {
            x: self.x.computed(cx),
            y: self.y.computed(cx),
            blur: self.blur.computed(cx),
            spread: self.spread.computed(cx),
            color: self.color.computed(cx),
            inset: self.inset,
        }
    }
    fn write(&self, out: &mut String) {
        self.color.write(out);
        for l in [&self.x, &self.y, &self.blur, &self.spread] {
            out.push(' ');
            l.write(out);
        }
        out.push_str(if self.inset { " inset" } else { "" });
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        (self.inset == o.inset).then(|| Shadow {
            x: self.x.mix(&o.x, t),
            y: self.y.mix(&o.y, t),
            blur: self.blur.mix(&o.blur, t),
            spread: self.spread.mix(&o.spread, t),
            color: self.color.mix(&o.color, t, c),
            inset: self.inset,
        })
    }
}

/// The shadow of text, which has no spread.
#[derive(Clone, Debug, PartialEq)]
pub struct TextShadow(pub Shadow);

impl InList for TextShadow {
    const CAN_BE_NONE: bool = true;
    fn mix_lists(a: &[Self], b: &[Self], t: f32, c: Color) -> Option<Vec<Self>> {
        let list = |l: &[Self]| l.iter().map(|s| s.0.clone()).collect::<Vec<_>>();
        Some(Shadow::mix_lists(&list(a), &list(b), t, c)?.into_iter().map(TextShadow).collect())
    }
}
impl Css for TextShadow {
    fn parse(p: &mut Parser) -> Option<Self> {
        Shadow::read(p, true).map(TextShadow)
    }
    fn computed(&self, cx: &Context) -> Self {
        TextShadow(self.0.computed(cx))
    }
    fn write(&self, out: &mut String) {
        self.0.color.write(out);
        for l in [&self.0.x, &self.0.y, &self.0.blur] {
            out.push(' ');
            l.write(out);
        }
    }
}

// ---- transforms --------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum TransformOp {
    Translate(Length, Length),
    Scale(f32, f32),
    /// Degrees.
    Rotate(f32),
    Skew(f32, f32),
    Matrix([f32; 6]),
}

impl TransformOp {
    fn matrix(&self, w: f32, h: f32) -> Transform {
        match self {
            TransformOp::Translate(x, y) => Transform::translate(x.resolve(w), y.resolve(h)),
            TransformOp::Scale(x, y) => Transform::scale(*x, *y),
            TransformOp::Rotate(a) => Transform::rotate(a.to_radians()),
            TransformOp::Skew(x, y) => Transform::new(1.0, y.to_radians().tan(), x.to_radians().tan(), 1.0, 0.0, 0.0),
            TransformOp::Matrix([a, b, c, d, e, f]) => Transform::new(*a, *b, *c, *d, *e, *f),
        }
    }

    fn parse(p: &mut Parser) -> Option<TransformOp> {
        let (name, mut f) = p.any_function()?;
        let f = &mut f;
        let factor = length::number_or_percentage;
        let place = length::length_percentage;
        let then = |f: &mut Parser| f.comma().then_some(());
        let op = match &*name.to_ascii_lowercase() {
            "translate" => {
                let x = place(f)?;
                TransformOp::Translate(x, if f.comma() { place(f)? } else { Length::ZERO })
            }
            "translatex" => TransformOp::Translate(place(f)?, Length::ZERO),
            "translatey" => TransformOp::Translate(Length::ZERO, place(f)?),
            // The third dimension is ignored.
            "translatez" => {
                length::length(f)?;
                TransformOp::Translate(Length::ZERO, Length::ZERO)
            }
            "translate3d" => {
                let x = place(f)?;
                then(f)?;
                let y = place(f)?;
                then(f)?;
                length::length(f)?;
                TransformOp::Translate(x, y)
            }
            "scale" => {
                let x = factor(f)?;
                TransformOp::Scale(x, if f.comma() { factor(f)? } else { x })
            }
            "scalex" => TransformOp::Scale(factor(f)?, 1.0),
            "scaley" => TransformOp::Scale(1.0, factor(f)?),
            "scale3d" => {
                let v = f.list(factor)?;
                (v.len() == 3).then(|| TransformOp::Scale(v[0], v[1]))?
            }
            "rotate" | "rotatez" => TransformOp::Rotate(angle_or_zero(f)?),
            "skew" => TransformOp::Skew(angle_or_zero(f)?, if f.comma() { angle_or_zero(f)? } else { 0.0 }),
            "skewx" => TransformOp::Skew(angle_or_zero(f)?, 0.0),
            "skewy" => TransformOp::Skew(0.0, angle_or_zero(f)?),
            "matrix" => TransformOp::Matrix(f.list(length::number)?.try_into().ok()?),
            _ => return None,
        };
        f.done(op)
    }

    fn mix(&self, o: &TransformOp, t: f32) -> Option<TransformOp> {
        use TransformOp::*;
        let m = |a: f32, b: f32| a + (b - a) * t;
        Some(match (self, o) {
            (Translate(a, b), Translate(c, d)) => Translate(a.mix(c, t), b.mix(d, t)),
            (Scale(a, b), Scale(c, d)) => Scale(m(*a, *c), m(*b, *d)),
            (Rotate(a), Rotate(b)) => Rotate(m(*a, *b)),
            (Skew(a, b), Skew(c, d)) => Skew(m(*a, *c), m(*b, *d)),
            (Matrix(a), Matrix(b)) => Matrix(mix_matrices(*a, *b, t)?),
            _ => return None,
        })
    }
    /// The operation of the same kind that does nothing.
    fn neutral(&self) -> TransformOp {
        match self {
            TransformOp::Translate(..) => TransformOp::Translate(Length::ZERO, Length::ZERO),
            TransformOp::Scale(..) => TransformOp::Scale(1.0, 1.0),
            TransformOp::Rotate(_) => TransformOp::Rotate(0.0),
            TransformOp::Skew(..) => TransformOp::Skew(0.0, 0.0),
            TransformOp::Matrix(_) => TransformOp::Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        }
    }
}

/// Mixes matrices by their translation, rotation, scale and skew.
fn mix_matrices(a: [f32; 6], b: [f32; 6], t: f32) -> Option<[f32; 6]> {
    // Translation, angle, scale along both axes and skew.
    let split = |[mut a, mut b, mut c, mut d, e, f]: [f32; 6]| {
        let det = a * d - b * c;
        if det == 0.0 {
            return None;
        }
        let sx = a.hypot(b);
        a /= sx;
        b /= sx;
        let mut skew = a * c + b * d;
        c -= a * skew;
        d -= b * skew;
        let sy = c.hypot(d).copysign(det);
        skew /= sy;
        Some([e, f, b.atan2(a).to_degrees(), sx, sy, skew])
    };
    let (p, mut q) = (split(a)?, split(b)?);
    // The shorter way around.
    if q[2] - p[2] > 180.0 {
        q[2] -= 360.0;
    } else if q[2] - p[2] < -180.0 {
        q[2] += 360.0;
    }
    let [e, f, angle, sx, sy, k]: [f32; 6] = std::array::from_fn(|i| p[i] + (q[i] - p[i]) * t);
    let (s, c) = angle.to_radians().sin_cos();
    Some([c * sx, s * sx, (c * k - s) * sy, (s * k + c) * sy, e, f])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Transforms(pub Rc<[TransformOp]>);

impl Transforms {
    /// The matrix for a box of this size.
    pub fn matrix(&self, w: f32, h: f32) -> Transform {
        self.0.iter().fold(Transform::IDENTITY, |m, op| m.then_inner(&op.matrix(w, h)))
    }
}

/// Writes a matrix as a function.
pub fn write_matrix(m: &Transform, out: &mut String) {
    let v = [m.a, m.b, m.c, m.d, m.e, m.f];
    out.push_str(&format!("matrix({})", v.each_ref().map(to_text).join(", ")));
}

impl Css for Transforms {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            return Some(Transforms(Rc::new([])));
        }
        let mut out = vec![TransformOp::parse(p)?];
        while !p.at_end() {
            out.push(TransformOp::parse(p)?);
        }
        Some(Transforms(out.into()))
    }
    fn computed(&self, cx: &Context) -> Self {
        let op = |o: &TransformOp| match o {
            TransformOp::Translate(x, y) => TransformOp::Translate(x.computed(cx), y.computed(cx)),
            o => o.clone(),
        };
        Transforms(self.0.iter().map(op).collect())
    }
    /// Written as functions; the resolved value is a matrix, which needs the size.
    fn write(&self, out: &mut String) {
        out.push_str(if self.0.is_empty() { "none" } else { "" });
        for (i, op) in self.0.iter().enumerate() {
            out.push_str(if i > 0 { " " } else { "" });
            let (name, args): (&str, Vec<String>) = match op {
                TransformOp::Translate(x, y) => ("translate", vec![to_text(x), to_text(y)]),
                TransformOp::Scale(x, y) if x == y => ("scale", vec![to_text(x)]),
                TransformOp::Scale(x, y) => ("scale", vec![to_text(x), to_text(y)]),
                TransformOp::Rotate(a) => ("rotate", vec![to_text(a) + "deg"]),
                TransformOp::Skew(x, y) => ("skew", vec![to_text(x) + "deg", to_text(y) + "deg"]),
                TransformOp::Matrix(m) => ("matrix", m.iter().map(to_text).collect()),
            };
            out.push_str(&format!("{name}({})", args.join(", ")));
        }
    }
    fn mix(&self, o: &Self, t: f32, _: Color) -> Option<Self> {
        let mut out = Vec::new();
        for i in 0..self.0.len().max(o.0.len()) {
            let (a, b) = (self.0.get(i), o.0.get(i));
            let from = a.cloned().or_else(|| b.map(TransformOp::neutral))?;
            let to = b.cloned().or_else(|| a.map(TransformOp::neutral))?;
            if let Some(m) = from.mix(&to, t) {
                out.push(m);
                continue;
            }
            // The rest as matrices. Percentages get lost here, which takes different
            // kinds of functions at the same place.
            let rest = |l: &[TransformOp]| {
                let m = Transforms(l.get(i..).unwrap_or(&[]).into()).matrix(0.0, 0.0);
                [m.a, m.b, m.c, m.d, m.e, m.f]
            };
            out.push(TransformOp::Matrix(mix_matrices(rest(&self.0), rest(&o.0), t)?));
            break;
        }
        Some(Transforms(out.into()))
    }
}

/// The `translate`, `rotate` and `scale` properties.
#[derive(Clone, Debug, PartialEq)]
pub struct Translate(pub Option<(Length, Length)>);
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rotate(pub Option<f32>);
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale(pub Option<(f32, f32)>);

impl Css for Translate {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            return Some(Translate(None));
        }
        let x = length::length_percentage(p)?;
        let y = length::length_percentage(p).unwrap_or(Length::ZERO);
        length::length(p);
        Some(Translate(Some((x, y))))
    }
    fn computed(&self, cx: &Context) -> Self {
        Translate(self.0.as_ref().map(|v| v.computed(cx)))
    }
    fn write(&self, out: &mut String) {
        let Some((x, y)) = &self.0 else { return out.push_str("none") };
        x.write(out);
        if !y.is_zero() {
            out.push(' ');
            y.write(out);
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        let zero = (Length::ZERO, Length::ZERO);
        self.0.as_ref().unwrap_or(&zero).mix(o.0.as_ref().unwrap_or(&zero), t, c).map(|v| Translate(Some(v)))
    }
}
impl Css for Rotate {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            return Some(Rotate(None));
        }
        p.word("z");
        length::angle(p).map(|a| Rotate(Some(a)))
    }
    fn write(&self, out: &mut String) {
        out.push_str(&self.0.map_or("none".into(), |a| to_text(&a) + "deg"));
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        self.0.unwrap_or(0.0).mix(&o.0.unwrap_or(0.0), t, c).map(|v| Rotate(Some(v)))
    }
}
impl Css for Scale {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            return Some(Scale(None));
        }
        let v = pair(p, length::number_or_percentage)?;
        length::number_or_percentage(p);
        Some(Scale(Some(v)))
    }
    fn write(&self, out: &mut String) {
        match self.0 {
            None => out.push_str("none"),
            Some(v) => v.write(out),
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        self.0.unwrap_or((1.0, 1.0)).mix(&o.0.unwrap_or((1.0, 1.0)), t, c).map(|v| Scale(Some(v)))
    }
}

// ---- filters ---------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum FilterOp {
    Blur(Length),
    Brightness(f32),
    Contrast(f32),
    Grayscale(f32),
    HueRotate(f32),
    Invert(f32),
    Opacity(f32),
    Saturate(f32),
    Sepia(f32),
    DropShadow(Shadow),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filters(pub Rc<[FilterOp]>);

impl FilterOp {
    fn parse(p: &mut Parser) -> Option<FilterOp> {
        let (name, mut f) = p.any_function()?;
        let f = &mut f;
        let amount = |f: &mut Parser, limit: f32| {
            if f.at_end() {
                return Some(1.0);
            }
            length::number_or_percentage(f).filter(|v| *v >= 0.0).map(|v| v.min(limit))
        };
        let op = match &*name.to_ascii_lowercase() {
            "blur" => FilterOp::Blur(if f.at_end() { Length::ZERO } else { length::positive_length(f)? }),
            "brightness" => FilterOp::Brightness(amount(f, f32::MAX)?),
            "contrast" => FilterOp::Contrast(amount(f, f32::MAX)?),
            "grayscale" => FilterOp::Grayscale(amount(f, 1.0)?),
            "invert" => FilterOp::Invert(amount(f, 1.0)?),
            "opacity" => FilterOp::Opacity(amount(f, 1.0)?),
            "saturate" => FilterOp::Saturate(amount(f, f32::MAX)?),
            "sepia" => FilterOp::Sepia(amount(f, 1.0)?),
            "hue-rotate" => FilterOp::HueRotate(if f.at_end() { 0.0 } else { angle_or_zero(f)? }),
            "drop-shadow" => FilterOp::DropShadow(Shadow::read(f, true)?),
            _ => return None,
        };
        f.done(op)
    }
    fn neutral(&self) -> FilterOp {
        match self {
            FilterOp::Blur(_) => FilterOp::Blur(Length::ZERO),
            FilterOp::Brightness(_) => FilterOp::Brightness(1.0),
            FilterOp::Contrast(_) => FilterOp::Contrast(1.0),
            FilterOp::Grayscale(_) => FilterOp::Grayscale(0.0),
            FilterOp::HueRotate(_) => FilterOp::HueRotate(0.0),
            FilterOp::Invert(_) => FilterOp::Invert(0.0),
            FilterOp::Opacity(_) => FilterOp::Opacity(1.0),
            FilterOp::Saturate(_) => FilterOp::Saturate(1.0),
            FilterOp::Sepia(_) => FilterOp::Sepia(0.0),
            FilterOp::DropShadow(_) => FilterOp::DropShadow(Shadow::neutral(false)),
        }
    }
    fn mix(&self, o: &FilterOp, t: f32, c: Color) -> Option<FilterOp> {
        use FilterOp::*;
        let m = |a: &f32, b: &f32| a + (b - a) * t;
        Some(match (self, o) {
            (Blur(a), Blur(b)) => Blur(a.mix(b, t)),
            (Brightness(a), Brightness(b)) => Brightness(m(a, b)),
            (Contrast(a), Contrast(b)) => Contrast(m(a, b)),
            (Grayscale(a), Grayscale(b)) => Grayscale(m(a, b)),
            (HueRotate(a), HueRotate(b)) => HueRotate(m(a, b)),
            (Invert(a), Invert(b)) => Invert(m(a, b)),
            (Opacity(a), Opacity(b)) => Opacity(m(a, b)),
            (Saturate(a), Saturate(b)) => Saturate(m(a, b)),
            (Sepia(a), Sepia(b)) => Sepia(m(a, b)),
            (DropShadow(a), DropShadow(b)) => DropShadow(a.mix(b, t, c)?),
            _ => return None,
        })
    }
}

impl Css for Filters {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            return Some(Filters(Rc::new([])));
        }
        let mut out = vec![FilterOp::parse(p)?];
        while !p.at_end() {
            out.push(FilterOp::parse(p)?);
        }
        Some(Filters(out.into()))
    }
    fn computed(&self, cx: &Context) -> Self {
        let op = |o: &FilterOp| match o {
            FilterOp::Blur(l) => FilterOp::Blur(l.computed(cx)),
            FilterOp::DropShadow(s) => FilterOp::DropShadow(s.computed(cx)),
            o => o.clone(),
        };
        Filters(self.0.iter().map(op).collect())
    }
    fn write(&self, out: &mut String) {
        out.push_str(if self.0.is_empty() { "none" } else { "" });
        for (i, op) in self.0.iter().enumerate() {
            out.push_str(if i > 0 { " " } else { "" });
            let (name, arg) = match op {
                FilterOp::Blur(l) => ("blur", to_text(l)),
                FilterOp::Brightness(v) => ("brightness", to_text(v)),
                FilterOp::Contrast(v) => ("contrast", to_text(v)),
                FilterOp::Grayscale(v) => ("grayscale", to_text(v)),
                FilterOp::HueRotate(v) => ("hue-rotate", to_text(v) + "deg"),
                FilterOp::Invert(v) => ("invert", to_text(v)),
                FilterOp::Opacity(v) => ("opacity", to_text(v)),
                FilterOp::Saturate(v) => ("saturate", to_text(v)),
                FilterOp::Sepia(v) => ("sepia", to_text(v)),
                FilterOp::DropShadow(s) => ("drop-shadow", to_text(&TextShadow(s.clone()))),
            };
            out.push_str(&format!("{name}({arg})"));
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        let pairs = (0..self.0.len().max(o.0.len())).map(|i| match (self.0.get(i), o.0.get(i)) {
            (Some(a), Some(b)) => a.mix(b, t, c),
            (Some(a), None) => a.mix(&a.neutral(), t, c),
            (None, Some(b)) => b.neutral().mix(b, t, c),
            _ => None,
        });
        pairs.collect::<Option<Vec<_>>>().map(|l| Filters(l.into()))
    }
}

// ---- clipping --------------------------------------------------------------------

/// The radius of a circle: a length or up to the closest or farthest side.
#[derive(Clone, Debug, PartialEq)]
pub enum ShapeRadius {
    Length(Length),
    Side(Extent),
}

impl Css for ShapeRadius {
    fn parse(p: &mut Parser) -> Option<Self> {
        let side = EXTENTS[..2].iter().find(|e| p.word(e.0)).map(|e| ShapeRadius::Side(e.1));
        side.or_else(|| length::positive_length_percentage(p).map(ShapeRadius::Length))
    }
    fn computed(&self, cx: &Context) -> Self {
        match self {
            ShapeRadius::Length(l) => ShapeRadius::Length(l.computed(cx)),
            s => s.clone(),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            ShapeRadius::Length(l) => l.write(out),
            ShapeRadius::Side(e) => out.push_str(e.name()),
        }
    }
    fn mix(&self, o: &Self, t: f32, _: Color) -> Option<Self> {
        match (self, o) {
            (ShapeRadius::Length(a), ShapeRadius::Length(b)) => Some(ShapeRadius::Length(a.mix(b, t))),
            (a, b) => (a == b).then(|| a.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Distances from the top, right, bottom and left.
    Inset([Length; 4], [Radius; 4]),
    Circle(ShapeRadius, Place),
    Ellipse(ShapeRadius, ShapeRadius, Place),
    Polygon(FillRule, Vec<(Length, Length)>),
    Path(FillRule, Rc<str>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ClipPath {
    None,
    Url(Rc<str>),
    Shape(Rc<Shape>, BoxArea),
}

impl Shape {
    /// The whole box.
    const ALL: Shape = Shape::Inset([const { Length::ZERO }; 4], [const { Radius::ZERO }; 4]);

    fn parse(p: &mut Parser) -> Option<Shape> {
        let (name, mut f) = p.any_function()?;
        let f = &mut f;
        let place = length::length_percentage;
        let rule = |f: &mut Parser| match FillRule::parse(f) {
            Some(r) => f.comma().then_some(r),
            None => Some(FillRule::NonZero),
        };
        let radius = |f: &mut Parser| ShapeRadius::parse(f).unwrap_or(ShapeRadius::Side(Extent::ClosestSide));
        let at = |f: &mut Parser| if f.word("at") { Place::parse(f) } else { Some(Place::CENTER) };
        let round = |f: &mut Parser| if f.word("round") { parse_radii(f) } else { Some([const { Radius::ZERO }; 4]) };
        let shape = match &*name.to_ascii_lowercase() {
            "inset" => Shape::Inset(four(f, place)?, round(f)?),
            "xywh" => {
                let (x, y, w, h) = (place(f)?, place(f)?, place(f)?, place(f)?);
                Shape::Inset([y.clone(), x.add(&w).from_end(), y.add(&h).from_end(), x], round(f)?)
            }
            "rect" => {
                let mut side = |end: bool| {
                    AutoLength::parse(f).map(|l| match l {
                        Auto::Set(l) if end => l.from_end(),
                        Auto::Set(l) => l,
                        Auto::Auto => Length::ZERO,
                    })
                };
                Shape::Inset([side(false)?, side(true)?, side(true)?, side(false)?], round(f)?)
            }
            "circle" => Shape::Circle(radius(f), at(f)?),
            "ellipse" => Shape::Ellipse(radius(f), radius(f), at(f)?),
            "polygon" => Shape::Polygon(rule(f)?, f.list(|p| Some((place(p)?, place(p)?)))?),
            "path" => Shape::Path(rule(f)?, f.string_token()?.into()),
            _ => return None,
        };
        f.done(shape)
    }

    fn computed(&self, cx: &Context) -> Shape {
        match self {
            Shape::Inset(l, c) => {
                Shape::Inset(l.each_ref().map(|l| l.computed(cx)), c.each_ref().map(|c| c.computed(cx)))
            }
            Shape::Circle(a, p) => Shape::Circle(a.computed(cx), p.computed(cx)),
            Shape::Ellipse(a, b, p) => Shape::Ellipse(a.computed(cx), b.computed(cx), p.computed(cx)),
            Shape::Polygon(rule, l) => Shape::Polygon(*rule, l.iter().map(|v| v.computed(cx)).collect()),
            s => s.clone(),
        }
    }

    fn write(&self, out: &mut String) {
        let rule = |r: &FillRule| if *r == FillRule::EvenOdd { "evenodd, " } else { "" };
        match self {
            Shape::Inset(l, c) => {
                out.push_str("inset(");
                write_sides(l, out);
                if c.iter().any(|r| *r != Radius::ZERO) {
                    out.push_str(" round ");
                    write_radii(c, out);
                }
            }
            Shape::Circle(r, at) => out.push_str(&format!("circle({} at {}", to_text(r), to_text(at))),
            Shape::Ellipse(a, b, at) => {
                out.push_str(&format!("ellipse({} {} at {}", to_text(a), to_text(b), to_text(at)));
            }
            Shape::Polygon(r, l) => {
                let points: Vec<String> = l.iter().map(|(x, y)| format!("{} {}", to_text(x), to_text(y))).collect();
                out.push_str(&format!("polygon({}{}", rule(r), points.join(", ")));
            }
            Shape::Path(r, d) => {
                out.push_str(&format!("path({}", rule(r)));
                write_string(d, out);
            }
        }
        out.push(')');
    }

    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        Some(match (self, o) {
            (Shape::Inset(a, p), Shape::Inset(b, q)) => Shape::Inset(
                std::array::from_fn(|i| a[i].mix(&b[i], t)),
                std::array::from_fn(|i| Css::mix(&p[i], &q[i], t, c).unwrap_or(Radius::ZERO)),
            ),
            (Shape::Circle(a, p), Shape::Circle(b, q)) => Shape::Circle(a.mix(b, t, c)?, Css::mix(p, q, t, c)?),
            (Shape::Ellipse(a, b, p), Shape::Ellipse(d, e, q)) => {
                Shape::Ellipse(a.mix(d, t, c)?, b.mix(e, t, c)?, Css::mix(p, q, t, c)?)
            }
            (Shape::Polygon(x, a), Shape::Polygon(y, b)) if x == y && a.len() == b.len() => {
                Shape::Polygon(*x, a.iter().zip(b).map(|(a, b)| a.mix(b, t, c)).collect::<Option<_>>()?)
            }
            _ => return None,
        })
    }
}

impl Css for ClipPath {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            return Some(ClipPath::None);
        }
        if let Some(u) = url(p) {
            return Some(ClipPath::Url(u));
        }
        let before = BoxArea::parse(p);
        let shape = p.attempt(Shape::parse);
        let area = before.or_else(|| BoxArea::parse(p));
        match (shape, area) {
            (Some(s), a) => Some(ClipPath::Shape(Rc::new(s), a.unwrap_or(BoxArea::Border))),
            (None, Some(a)) => Some(ClipPath::Shape(Rc::new(Shape::ALL), a)),
            _ => None,
        }
    }
    fn computed(&self, cx: &Context) -> Self {
        match self {
            ClipPath::Shape(s, a) => ClipPath::Shape(Rc::new(s.computed(cx)), *a),
            c => c.clone(),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            ClipPath::None => out.push_str("none"),
            ClipPath::Url(u) => write_url(u, out),
            ClipPath::Shape(s, a) => {
                s.write(out);
                if *a != BoxArea::Border {
                    out.push(' ');
                    a.write(out);
                }
            }
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        match (self, o) {
            (ClipPath::Shape(a, x), ClipPath::Shape(b, y)) if x == y => {
                a.mix(b, t, c).map(|s| ClipPath::Shape(Rc::new(s), *x))
            }
            _ => None,
        }
    }
}

// ---- drawings ---------------------------------------------------------------------

/// How shapes in SVG are filled.
#[derive(Clone, Debug, PartialEq)]
pub enum SvgPaint {
    None,
    Color(CssColor),
    /// A gradient or pattern by its address, and what to use without it.
    Url(Rc<str>, Option<CssColor>),
    ContextFill,
    ContextStroke,
}

impl Css for SvgPaint {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            Some(SvgPaint::None)
        } else if p.word("context-fill") {
            Some(SvgPaint::ContextFill)
        } else if p.word("context-stroke") {
            Some(SvgPaint::ContextStroke)
        } else if let Some(u) = url(p) {
            let fallback = if p.word("none") { None } else { color::parse(p) };
            Some(SvgPaint::Url(u, fallback))
        } else {
            color::parse(p).map(SvgPaint::Color)
        }
    }
    fn computed(&self, cx: &Context) -> Self {
        match self {
            SvgPaint::Color(c) => SvgPaint::Color(c.computed(cx)),
            SvgPaint::Url(u, f) => SvgPaint::Url(u.clone(), f.as_ref().map(|c| c.computed(cx))),
            s => s.clone(),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            SvgPaint::None => out.push_str("none"),
            SvgPaint::ContextFill => out.push_str("context-fill"),
            SvgPaint::ContextStroke => out.push_str("context-stroke"),
            SvgPaint::Color(c) => c.write(out),
            SvgPaint::Url(u, f) => {
                write_url(u, out);
                if let Some(f) = f {
                    out.push(' ');
                    f.write(out);
                }
            }
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        match (self, o) {
            (SvgPaint::Color(a), SvgPaint::Color(b)) => Some(SvgPaint::Color(a.mix(b, t, c))),
            _ => None,
        }
    }
}

/// Lengths for which plain numbers are allowed, as in attributes of SVG.
pub fn parse_svg_length(p: &mut Parser) -> Option<Length> {
    length::positive_number(p).map(Length::Px).or_else(|| length::positive_length_percentage(p))
}
pub fn parse_svg_offset(p: &mut Parser) -> Option<Length> {
    length::number(p).map(Length::Px).or_else(|| length::length_percentage(p))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dashes(pub Rc<[Length]>);

impl Css for Dashes {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            return Some(Dashes(Rc::new([])));
        }
        let mut out = vec![parse_svg_length(p)?];
        while !p.at_end() {
            p.comma();
            out.push(parse_svg_length(p)?);
        }
        Some(Dashes(out.into()))
    }
    fn computed(&self, cx: &Context) -> Self {
        Dashes(self.0.iter().map(|l| l.computed(cx)).collect())
    }
    fn write(&self, out: &mut String) {
        out.push_str(if self.0.is_empty() { "none" } else { "" });
        for (i, l) in self.0.iter().enumerate() {
            out.push_str(if i > 0 { ", " } else { "" });
            l.write(out);
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        mix_repeating(&self.0, &o.0, t, c).map(|l| Dashes(l.into()))
    }
}

/// `none` or the address of something in the document, such as a marker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference(pub Option<Rc<str>>);

impl Css for Reference {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") { Some(Reference(None)) } else { url(p).map(|u| Reference(Some(u))) }
    }
    fn write(&self, out: &mut String) {
        match &self.0 {
            None => out.push_str("none"),
            Some(u) => write_url(u, out),
        }
    }
}

/// Whether the stroke is drawn before the fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaintOrder {
    pub stroke_first: bool,
}

impl Css for PaintOrder {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("normal") {
            return Some(PaintOrder { stroke_first: false });
        }
        let mut words = Vec::new();
        while let Some(w) = p.ident() {
            let w = w.to_ascii_lowercase();
            if !matches!(&*w, "fill" | "stroke" | "markers") || words.contains(&w) {
                return None;
            }
            words.push(w);
        }
        let place = |n: &str| words.iter().position(|w| w == n).unwrap_or(9);
        (!words.is_empty()).then(|| PaintOrder { stroke_first: place("stroke") < place("fill") })
    }
    fn write(&self, out: &mut String) {
        out.push_str(if self.stroke_first { "stroke" } else { "normal" });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{mix, same};
    use super::*;

    #[test]
    fn painted_values() {
        same::<List<Image>>(&[
            ("linear-gradient(red, blue)", "linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255))"),
            (
                "linear-gradient(to left top, red 10% 20%, 30%, blue)",
                "linear-gradient(to left top, rgb(255, 0, 0) 10%, rgb(255, 0, 0) 20%, 30%, rgb(0, 0, 255))",
            ),
            ("linear-gradient(to right, red)", "linear-gradient(to right, rgb(255, 0, 0))"),
            (
                "radial-gradient(circle at right, red, blue), url(a.png)",
                "radial-gradient(circle at 100% 50%, rgb(255, 0, 0), rgb(0, 0, 255)), url(\"a.png\")",
            ),
            (
                "repeating-conic-gradient(from 45deg in oklch longer hue, red 0 90deg, blue)",
                "repeating-conic-gradient(from 45deg in oklch longer hue, rgb(255, 0, 0) 0px, rgb(255, 0, 0) 25%, \
                 rgb(0, 0, 255))",
            ),
            ("linear-gradient(red,)", "invalid"),
            ("linear-gradient(45deg)", "invalid"),
            ("image-set('a.png' 1x, 'b.png' 2x)", "url(\"b.png\")"),
        ]);
        same::<List<Shadow>>(&[
            ("0 1px 2px red, inset 0 0 0 1px", "rgb(255, 0, 0) 0px 1px 2px 0px, currentcolor 0px 0px 0px 1px inset"),
            ("none", "none"),
            ("1px", "invalid"),
        ]);
        same::<Place>(&[
            ("center", "50% 50%"),
            ("top right", "100% 0%"),
            ("right 10px bottom 20%", "calc(100% - 10px) 80%"),
            ("10px", "10px 50%"),
            ("bottom", "50% 100%"),
            ("top 10px", "invalid"),
        ]);
        same::<ClipPath>(&[
            ("inset(10px 20px round 5px)", "inset(10px 20px round 5px)"),
            ("circle(50%)", "circle(50% at 50% 50%)"),
            ("polygon(0 0, 100% 0, 50% 100%)", "polygon(0px 0px, 100% 0px, 50% 100%)"),
        ]);
        same::<Transforms>(&[
            ("translateX(10px) rotate(45deg)", "translate(10px, 0px) rotate(45deg)"),
            ("scale(2) skewX(0.5turn)", "scale(2) skew(180deg, 0deg)"),
        ]);
    }

    #[test]
    fn mixed() {
        assert_eq!(mix::<Transforms>("none", "rotate(90deg)", 0.5), "rotate(45deg)");
        assert_eq!(
            mix::<Transforms>("translateX(10px)", "translate(50%, 4px)", 0.5),
            "translate(calc(25% + 5px), 2px)"
        );
        assert_eq!(mix::<Transforms>("rotate(0deg)", "scale(3)", 0.5), "matrix(2, 0, 0, 2, 0, 0)");
        assert_eq!(mix::<Transforms>("matrix(1,0,0,-1,0,0)", "scale(3)", 0.0), "matrix(1, 0, 0, -1, 0, 0)");
        assert_eq!(mix::<List<Shadow>>("none", "0 0 10px red", 0.5), "rgba(255, 0, 0, 0.5) 0px 0px 5px 0px");
        assert_eq!(mix::<Filters>("blur(4px)", "none", 0.25), "blur(3px)");
        assert_eq!(mix::<ClipPath>("circle(10px)", "circle(50%)", 0.5), "circle(calc(25% + 5px) at 50% 50%)");
    }
}
