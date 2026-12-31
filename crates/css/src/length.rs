//! Lengths, other quantities and the mathematical functions of CSS.

use crate::tokens::{Parser, Token};
use std::cell::Cell;
use std::rc::Rc;

/// Units of length that depend on something. Absolute ones become pixels at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Em,
    Rem,
    Ex,
    Rex,
    Ch,
    Rch,
    Cap,
    Rcap,
    Ic,
    Ric,
    Lh,
    Rlh,
    Vw,
    Vh,
    Vmin,
    Vmax,
    Cqw,
    Cqh,
    Cqmin,
    Cqmax,
}

const UNITS: &[(&str, Unit)] = &[
    ("em", Unit::Em),
    ("rem", Unit::Rem),
    ("ex", Unit::Ex),
    ("rex", Unit::Rex),
    ("ch", Unit::Ch),
    ("rch", Unit::Rch),
    ("cap", Unit::Cap),
    ("rcap", Unit::Rcap),
    ("ic", Unit::Ic),
    ("ric", Unit::Ric),
    ("lh", Unit::Lh),
    ("rlh", Unit::Rlh),
    ("vw", Unit::Vw),
    ("vh", Unit::Vh),
    ("vi", Unit::Vw),
    ("vb", Unit::Vh),
    ("vmin", Unit::Vmin),
    ("vmax", Unit::Vmax),
    ("cqw", Unit::Cqw),
    ("cqh", Unit::Cqh),
    ("cqi", Unit::Cqw),
    ("cqb", Unit::Cqh),
    ("cqmin", Unit::Cqmin),
    ("cqmax", Unit::Cqmax),
];

impl Unit {
    pub fn name(self) -> &'static str {
        UNITS.iter().find(|u| u.1 == self).map_or("", |u| u.0)
    }
}

/// What relative units and colours are relative to.
pub struct Context<'a> {
    pub font_size: f32,
    pub root_font_size: f32,
    /// Width and height of the viewport.
    pub viewport: (f32, f32),
    /// Those of the closest containers.
    pub container: (f32, f32),
    /// Sizes of characters and lines: takes `Ex`, `Ch`, `Cap`, `Ic` or `Lh` and whether of
    /// the root.
    pub font: &'a dyn Fn(Unit, bool) -> f32,
    pub dark: bool,
    pub color: tb_gfx::Color,
    /// Takes note of what was asked for: [`VIEWPORT`](Self::VIEWPORT) and
    /// [`CONTAINER`](Self::CONTAINER).
    pub used: Option<&'a Cell<u8>>,
}

impl Context<'static> {
    /// For values outside of elements.
    pub const BASIC: Context<'static> = Context {
        font_size: 16.0,
        root_font_size: 16.0,
        viewport: (0.0, 0.0),
        container: (0.0, 0.0),
        font: &|unit, _| if matches!(unit, Unit::Lh | Unit::Cap | Unit::Ic) { 16.0 } else { 8.0 },
        dark: false,
        color: tb_gfx::Color::BLACK,
        used: None,
    };
}

impl Context<'_> {
    pub const VIEWPORT: u8 = 1;
    pub const CONTAINER: u8 = 2;

    pub fn px(&self, v: f32, unit: Unit) -> f32 {
        if let Some(used) = self.used
            && unit as u8 >= Unit::Vw as u8
        {
            let bit = if unit as u8 >= Unit::Cqw as u8 { Self::CONTAINER } else { Self::VIEWPORT };
            used.set(used.get() | bit);
        }
        let (vw, vh) = self.viewport;
        let (cw, ch) = self.container;
        v * match unit {
            Unit::Em => self.font_size,
            Unit::Rem => self.root_font_size,
            Unit::Ex | Unit::Ch | Unit::Cap | Unit::Ic => (self.font)(unit, false),
            Unit::Rex => (self.font)(Unit::Ex, true),
            Unit::Rch => (self.font)(Unit::Ch, true),
            Unit::Rcap => (self.font)(Unit::Cap, true),
            Unit::Ric => (self.font)(Unit::Ic, true),
            Unit::Lh => (self.font)(Unit::Lh, false),
            Unit::Rlh => (self.font)(Unit::Lh, true),
            Unit::Vw => vw / 100.0,
            Unit::Vh => vh / 100.0,
            Unit::Vmin => vw.min(vh) / 100.0,
            Unit::Vmax => vw.max(vh) / 100.0,
            Unit::Cqw => cw / 100.0,
            Unit::Cqh => ch / 100.0,
            Unit::Cqmin => cw.min(ch) / 100.0,
            Unit::Cqmax => cw.max(ch) / 100.0,
        }
    }
}

/// A length or percentage.
#[derive(Clone, Debug, PartialEq)]
pub enum Length {
    Px(f32),
    /// 100 for the whole.
    Percent(f32),
    Unit(f32, Unit),
    Calc(Rc<Calc>),
}

impl Length {
    pub const ZERO: Length = Length::Px(0.0);

    /// The size in pixels for a computed length.
    pub fn resolve(&self, base: f32) -> f32 {
        match self {
            Length::Px(v) => *v,
            Length::Percent(p) => base * p / 100.0,
            Length::Unit(..) => 0.0,
            Length::Calc(c) => {
                let v = c.eval(base);
                if v.is_nan() { 0.0 } else { v.clamp(-1e9, 1e9) }
            }
        }
    }
    pub fn has_percent(&self) -> bool {
        match self {
            Length::Percent(_) => true,
            Length::Calc(c) => c.has_percent(),
            _ => false,
        }
    }
    /// The pixels if that does not depend on anything.
    pub fn px(&self) -> Option<f32> {
        match self {
            Length::Px(v) => Some(*v),
            _ => None,
        }
    }
    pub fn is_zero(&self) -> bool {
        matches!(self, Length::Px(0.0) | Length::Percent(0.0))
    }

    pub fn computed(&self, cx: &Context) -> Length {
        match self {
            Length::Unit(v, u) => Length::Px(cx.px(*v, *u)),
            Length::Calc(c) => Length::from_calc(c.fold(Some(cx))),
            l => l.clone(),
        }
    }

    pub(crate) fn from_calc(c: Calc) -> Length {
        let finite = |v: f32| if v.is_nan() { 0.0 } else { v.clamp(-3.4e7, 3.4e7) };
        match c {
            Calc::Px(v) => Length::Px(finite(v)),
            Calc::Percent(v) => Length::Percent(finite(v)),
            Calc::Unit(v, u) => Length::Unit(finite(v), u),
            c => Length::Calc(Rc::new(c)),
        }
    }
    fn to_calc(&self) -> Calc {
        match self {
            Length::Px(v) => Calc::Px(*v),
            Length::Percent(v) => Calc::Percent(*v),
            Length::Unit(v, u) => Calc::Unit(*v, *u),
            Length::Calc(c) => (**c).clone(),
        }
    }

    pub fn mix(&self, other: &Length, t: f32) -> Length {
        match (self, other) {
            (Length::Px(a), Length::Px(b)) => Length::Px(a + (b - a) * t),
            (Length::Percent(a), Length::Percent(b)) => Length::Percent(a + (b - a) * t),
            _ => {
                let part = |l: &Length, k: f32| Calc::Product(vec![l.to_calc(), Calc::Number(k)]);
                Length::from_calc(Calc::Sum(vec![part(self, 1.0 - t), part(other, t)]).fold(None))
            }
        }
    }
    pub fn add(&self, other: &Length) -> Length {
        Length::from_calc(Calc::Sum(vec![self.to_calc(), other.to_calc()]).fold(None))
    }
    /// `100% - self`.
    pub fn from_end(&self) -> Length {
        let minus = Calc::Product(vec![self.to_calc(), Calc::Number(-1.0)]);
        Length::from_calc(Calc::Sum(vec![Calc::Percent(100.0), minus]).fold(None))
    }

    pub fn write(&self, out: &mut String) {
        match self {
            Length::Calc(c) => c.write_outer(out),
            l => l.to_calc().write(out),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Number,
    Length,
    Percent,
    /// A length with percentages in it.
    Mixed,
    Angle,
    Time,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    Nearest,
    Up,
    Down,
    ToZero,
}

/// A calculation. What does not depend on anything is computed when it is read.
#[derive(Clone, Debug, PartialEq)]
pub enum Calc {
    Number(f32),
    Px(f32),
    Percent(f32),
    Unit(f32, Unit),
    /// Degrees.
    Angle(f32),
    /// Seconds.
    Time(f32),
    Sum(Vec<Calc>),
    Product(Vec<Calc>),
    Invert(Box<Calc>),
    Min(Vec<Calc>),
    Max(Vec<Calc>),
    Hypot(Vec<Calc>),
    Round(Rounding, Box<[Calc; 2]>),
    Mod(Box<[Calc; 2]>),
    Rem(Box<[Calc; 2]>),
    Abs(Box<Calc>),
    Sign(Box<Calc>),
}

fn round_to(how: Rounding, a: f32, b: f32) -> f32 {
    if b == 0.0 || a.is_nan() || b.is_nan() || a.is_infinite() {
        return if a.is_infinite() && !b.is_infinite() { a } else { f32::NAN };
    }
    let b = b.abs();
    if b.is_infinite() {
        return match how {
            Rounding::Up if a > 0.0 => f32::INFINITY,
            Rounding::Down if a < 0.0 => f32::NEG_INFINITY,
            _ => 0.0,
        };
    }
    let q = (a as f64) / (b as f64);
    let q = match how {
        Rounding::Nearest => (q + 0.5).floor(),
        Rounding::Up => q.ceil(),
        Rounding::Down => q.floor(),
        Rounding::ToZero => q.trunc(),
    };
    (q * b as f64) as f32
}

impl Calc {
    /// The value of a leaf, whatever its unit.
    fn leaf(&self) -> Option<f32> {
        match self {
            Calc::Number(v) | Calc::Px(v) | Calc::Percent(v) | Calc::Unit(v, _) | Calc::Angle(v) | Calc::Time(v) => {
                Some(*v)
            }
            _ => None,
        }
    }
    fn with_value(&self, v: f32) -> Calc {
        match self {
            Calc::Px(_) => Calc::Px(v),
            Calc::Percent(_) => Calc::Percent(v),
            Calc::Unit(_, u) => Calc::Unit(v, *u),
            Calc::Angle(_) => Calc::Angle(v),
            Calc::Time(_) => Calc::Time(v),
            _ => Calc::Number(v),
        }
    }
    fn same_unit(&self, other: &Calc) -> bool {
        match (self, other) {
            (Calc::Unit(_, a), Calc::Unit(_, b)) => a == b,
            _ => self.leaf().is_some() && std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    pub fn kind(&self) -> Option<Kind> {
        let same = |list: &[Calc]| {
            let mut kinds = list.iter().map(Calc::kind);
            let first = kinds.next()??;
            kinds.try_fold(first, |a, b| match (a, b?) {
                (a, b) if a == b => Some(a),
                (Kind::Length | Kind::Percent | Kind::Mixed, Kind::Length | Kind::Percent | Kind::Mixed) => {
                    Some(Kind::Mixed)
                }
                _ => None,
            })
        };
        match self {
            Calc::Number(_) => Some(Kind::Number),
            Calc::Px(_) | Calc::Unit(..) => Some(Kind::Length),
            Calc::Percent(_) => Some(Kind::Percent),
            Calc::Angle(_) => Some(Kind::Angle),
            Calc::Time(_) => Some(Kind::Time),
            Calc::Sum(l) | Calc::Min(l) | Calc::Max(l) | Calc::Hypot(l) => same(l),
            Calc::Product(l) => l.iter().try_fold(Kind::Number, |a, b| match (a, b.kind()?) {
                (Kind::Number, k) | (k, Kind::Number) => Some(k),
                _ => None,
            }),
            Calc::Invert(c) => (c.kind()? == Kind::Number).then_some(Kind::Number),
            Calc::Round(_, l) | Calc::Mod(l) | Calc::Rem(l) => same(&l[..]),
            Calc::Abs(c) => c.kind(),
            Calc::Sign(c) => c.kind().map(|_| Kind::Number),
        }
    }

    fn has_percent(&self) -> bool {
        match self {
            Calc::Percent(_) => true,
            Calc::Sum(l) | Calc::Product(l) | Calc::Min(l) | Calc::Max(l) | Calc::Hypot(l) => {
                l.iter().any(Calc::has_percent)
            }
            Calc::Round(_, l) | Calc::Mod(l) | Calc::Rem(l) => l.iter().any(Calc::has_percent),
            Calc::Invert(c) | Calc::Abs(c) | Calc::Sign(c) => c.has_percent(),
            _ => false,
        }
    }

    /// The value with percentages of `base`.
    fn eval(&self, base: f32) -> f32 {
        let fold = |l: &[Calc], f: fn(f32, f32) -> f32| l.iter().map(|c| c.eval(base)).reduce(f).unwrap_or(0.0);
        match self {
            Calc::Number(v) | Calc::Px(v) | Calc::Angle(v) | Calc::Time(v) => *v,
            Calc::Unit(..) => 0.0,
            Calc::Percent(p) => base * p / 100.0,
            Calc::Sum(l) => fold(l, |a, b| a + b),
            Calc::Product(l) => fold(l, |a, b| a * b),
            Calc::Min(l) => fold(l, f32::min),
            Calc::Max(l) => fold(l, f32::max),
            Calc::Hypot(l) => fold(l, f32::hypot).abs(),
            Calc::Invert(c) => 1.0 / c.eval(base),
            Calc::Round(how, l) => round_to(*how, l[0].eval(base), l[1].eval(base)),
            Calc::Mod(l) => {
                let (a, b) = (l[0].eval(base), l[1].eval(base));
                a - b * (a / b).floor()
            }
            Calc::Rem(l) => l[0].eval(base) % l[1].eval(base),
            Calc::Abs(c) => c.eval(base).abs(),
            Calc::Sign(c) => {
                let v = c.eval(base);
                if v == 0.0 { v } else { v.signum() }
            }
        }
    }

    /// Computes what can be computed and brings the rest into a simple form.
    pub(crate) fn fold(&self, cx: Option<&Context>) -> Calc {
        let all = |l: &[Calc]| l.iter().map(|c| c.fold(cx)).collect::<Vec<_>>();
        // Functions of values with one unit can be computed.
        let ready = |l: &[Calc]| {
            l.iter().all(|c| c.same_unit(&l[0]) && !matches!(c, Calc::Percent(_)))
                && l.iter().all(|c| c.leaf().is_some())
        };
        let value = |l: &[Calc], i: usize| l[i].leaf().unwrap_or(0.0);
        match self {
            Calc::Unit(v, u) => match cx {
                Some(cx) => Calc::Px(cx.px(*v, *u)),
                None => self.clone(),
            },
            Calc::Sum(l) => {
                let mut parts: Vec<Calc> = Vec::new();
                let mut stack = all(l);
                stack.reverse();
                while let Some(c) = stack.pop() {
                    if let Calc::Sum(inner) = c {
                        stack.extend(inner.into_iter().rev());
                        continue;
                    }
                    match parts.iter_mut().find(|p| p.same_unit(&c)) {
                        Some(p) => *p = p.with_value(p.leaf().unwrap_or(0.0) + c.leaf().unwrap_or(0.0)),
                        None => parts.push(c),
                    }
                }
                // Zero lengths vanish next to others.
                if parts.len() > 1 && parts.iter().any(|p| !matches!(p, Calc::Px(0.0))) {
                    parts.retain(|p| !matches!(p, Calc::Px(0.0)));
                }
                // Percentages come first, as when written.
                parts.sort_by_key(|p| match p {
                    Calc::Number(_) => 0,
                    Calc::Percent(_) => 1,
                    Calc::Px(_) | Calc::Unit(..) => 2,
                    _ => 3,
                });
                if parts.len() == 1 { parts.remove(0) } else { Calc::Sum(parts) }
            }
            Calc::Product(l) => {
                let mut number = 1.0;
                let mut others = Vec::new();
                for c in all(l) {
                    match c {
                        Calc::Number(v) => number *= v,
                        Calc::Product(inner) => others.extend(inner),
                        c => others.push(c),
                    }
                }
                others.retain(|c| match c {
                    Calc::Number(v) => {
                        number *= v;
                        false
                    }
                    _ => true,
                });
                match (&others[..], number) {
                    ([], _) => Calc::Number(number),
                    ([c], _) if c.leaf().is_some() => c.with_value(c.leaf().unwrap_or(0.0) * number),
                    ([Calc::Sum(parts)], _) => {
                        let parts = parts.iter().map(|p| Calc::Product(vec![p.clone(), Calc::Number(number)]));
                        Calc::Sum(parts.collect()).fold(cx)
                    }
                    ([c], 1.0) => c.clone(),
                    _ => {
                        if number != 1.0 {
                            others.push(Calc::Number(number));
                        }
                        Calc::Product(others)
                    }
                }
            }
            Calc::Invert(c) => match c.fold(cx) {
                Calc::Number(v) => Calc::Number(1.0 / v),
                c => Calc::Invert(Box::new(c)),
            },
            Calc::Min(l) | Calc::Max(l) | Calc::Hypot(l) => {
                let l = all(l);
                if ready(&l) {
                    let f: fn(f32, f32) -> f32 = match self {
                        Calc::Min(_) => f32::min,
                        Calc::Max(_) => f32::max,
                        _ => f32::hypot,
                    };
                    let v = l.iter().filter_map(Calc::leaf).reduce(f).unwrap_or(0.0);
                    return l[0].with_value(if matches!(self, Calc::Hypot(_)) { v.abs() } else { v });
                }
                match self {
                    _ if l.len() == 1 && !matches!(self, Calc::Hypot(_)) => l[0].clone(),
                    Calc::Min(_) => Calc::Min(l),
                    Calc::Max(_) => Calc::Max(l),
                    _ => Calc::Hypot(l),
                }
            }
            Calc::Round(how, l) => {
                let l = [l[0].fold(cx), l[1].fold(cx)];
                if ready(&l) {
                    return l[0].with_value(round_to(*how, value(&l, 0), value(&l, 1)));
                }
                Calc::Round(*how, Box::new(l))
            }
            Calc::Mod(l) | Calc::Rem(l) => {
                let l = [l[0].fold(cx), l[1].fold(cx)];
                let floor = matches!(self, Calc::Mod(_));
                if ready(&l) {
                    let (a, b) = (value(&l, 0), value(&l, 1));
                    return l[0].with_value(if floor { a - b * (a / b).floor() } else { a % b });
                }
                if floor { Calc::Mod(Box::new(l)) } else { Calc::Rem(Box::new(l)) }
            }
            Calc::Abs(c) => {
                let c = c.fold(cx);
                match (&c, c.leaf()) {
                    (Calc::Percent(_), _) | (_, None) => Calc::Abs(Box::new(c)),
                    (_, Some(v)) => c.with_value(v.abs()),
                }
            }
            Calc::Sign(c) => {
                let c = c.fold(cx);
                match (&c, c.leaf()) {
                    (Calc::Percent(_), _) | (_, None) => Calc::Sign(Box::new(c)),
                    (_, Some(v)) => Calc::Number(if v == 0.0 { v } else { v.signum() }),
                }
            }
            c => c.clone(),
        }
    }

    /// Writes a calculation as a value of its own.
    pub fn write_outer(&self, out: &mut String) {
        if self.leaf().is_some_and(f32::is_finite) || self.is_function() {
            return self.write(out);
        }
        out.push_str("calc(");
        self.write(out);
        out.push(')');
    }

    fn is_function(&self) -> bool {
        self.leaf().is_none() && !matches!(self, Calc::Sum(_) | Calc::Product(_) | Calc::Invert(_))
    }

    fn write(&self, out: &mut String) {
        let mut function = |name: &str, args: &[Calc]| {
            out.push_str(name);
            for (i, a) in args.iter().enumerate() {
                out.push_str(if i > 0 { ", " } else { "" });
                a.write(out);
            }
            out.push(')');
        };
        match self {
            Calc::Min(l) => function("min(", l),
            Calc::Max(l) => function("max(", l),
            Calc::Hypot(l) => function("hypot(", l),
            Calc::Mod(l) => function("mod(", &l[..]),
            Calc::Rem(l) => function("rem(", &l[..]),
            Calc::Abs(c) => function("abs(", std::slice::from_ref(c)),
            Calc::Sign(c) => function("sign(", std::slice::from_ref(c)),
            Calc::Round(how, l) => {
                let name = match how {
                    Rounding::Nearest => "round(",
                    Rounding::Up => "round(up, ",
                    Rounding::Down => "round(down, ",
                    Rounding::ToZero => "round(to-zero, ",
                };
                function(name, &l[..]);
            }
            Calc::Sum(l) => {
                for (i, c) in l.iter().enumerate() {
                    let negative = c.leaf().is_some_and(|v| v < 0.0);
                    if i > 0 {
                        out.push_str(if negative { " - " } else { " + " });
                    }
                    if negative && i > 0 {
                        c.with_value(-c.leaf().unwrap_or(0.0)).write(out);
                    } else {
                        c.write(out);
                    }
                }
            }
            Calc::Product(l) => {
                for (i, c) in l.iter().enumerate() {
                    if i > 0 && !matches!(c, Calc::Invert(_)) {
                        out.push_str(" * ");
                    }
                    match c {
                        Calc::Sum(_) => {
                            out.push('(');
                            c.write(out);
                            out.push(')');
                        }
                        c => c.write(out),
                    }
                }
            }
            Calc::Invert(c) => {
                out.push_str(" / ");
                c.write(out);
            }
            _ => {
                let v = self.leaf().unwrap_or(0.0);
                if v.is_finite() {
                    write_number(v, out);
                } else {
                    out.push_str(if v.is_nan() {
                        "NaN * 1"
                    } else if v > 0.0 {
                        "infinity * 1"
                    } else {
                        "-infinity * 1"
                    });
                }
                out.push_str(match self {
                    Calc::Px(_) => "px",
                    Calc::Percent(_) => "%",
                    Calc::Unit(_, u) => u.name(),
                    Calc::Angle(_) => "deg",
                    Calc::Time(_) => "s",
                    _ => "",
                });
            }
        }
    }
}

/// Writes a number with up to six digits, as browsers do.
pub fn write_number(v: f32, out: &mut String) {
    let v = if v == 0.0 { 0.0 } else { v };
    let digits = if v == 0.0 { 0 } else { (v.abs() as f64).log10().floor() as i32 };
    if !(-6..21).contains(&digits) {
        let s = format!("{:.5e}", v);
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let m = if m.contains('.') { m.trim_end_matches('0').trim_end_matches('.') } else { m };
        out.push_str(m);
        out.push_str(if e.starts_with('-') { "e" } else { "e+" });
        out.push_str(e);
        return;
    }
    let decimals = (5 - digits).max(0) as usize;
    let s = if digits > 5 {
        let k = 10f64.powi(digits - 5);
        format!("{:.0}", (v as f64 / k).round() * k)
    } else {
        format!("{:.*}", decimals, v as f64)
    };
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
    out.push_str(if s == "-0" { "0" } else { s });
}

/// The quantity a dimension stands for.
fn dimension(v: f32, unit: &str) -> Option<Calc> {
    let mut lower = [0u8; 8];
    let unit = unit.as_bytes();
    if unit.len() > 8 {
        return None;
    }
    lower[..unit.len()].copy_from_slice(unit);
    lower.make_ascii_lowercase();
    let name = std::str::from_utf8(&lower[..unit.len()]).ok()?;
    let px = |k: f64| Some(Calc::Px((v as f64 * k) as f32));
    match name {
        "px" => return Some(Calc::Px(v)),
        "cm" => return px(96.0 / 2.54),
        "mm" => return px(96.0 / 25.4),
        "q" => return px(96.0 / 101.6),
        "in" => return px(96.0),
        "pc" => return px(16.0),
        "pt" => return px(96.0 / 72.0),
        "deg" => return Some(Calc::Angle(v)),
        "grad" => return Some(Calc::Angle(v * 0.9)),
        "rad" => return Some(Calc::Angle(v.to_degrees())),
        "turn" => return Some(Calc::Angle(v * 360.0)),
        "s" => return Some(Calc::Time(v)),
        "ms" => return Some(Calc::Time(v / 1000.0)),
        _ => {}
    }
    let find = |name: &str| UNITS.iter().find(|u| u.0 == name).map(|u| Calc::Unit(v, u.1));
    find(name).or_else(|| match (name.as_bytes().first()?, name.as_bytes().get(1)?) {
        // Small, large and dynamic viewports are the same here.
        (b's' | b'l' | b'd', b'v') => find(&name[1..]),
        _ => None,
    })
}

/// Names that stand for numbers, such as the channels of a colour.
pub type Channels<'a> = &'a [(&'a str, f32)];

/// Reads a value: a number, a dimension or a function.
fn value(p: &mut Parser, names: Channels) -> Option<Calc> {
    match p.next() {
        Token::Number { value, .. } => Some(Calc::Number(value)),
        Token::Percent(v) => Some(Calc::Percent(v)),
        Token::Dimension(v, unit) => dimension(v, &unit),
        Token::Open(b'(') => {
            let mut inner = p.block();
            let v = sum(&mut inner, names)?;
            inner.done(v)
        }
        Token::Function(name) => {
            let mut inner = p.block();
            let v = function(&name.to_ascii_lowercase(), &mut inner, names)?;
            inner.done(v)
        }
        Token::Ident(s) => match &*s.to_ascii_lowercase() {
            "e" => Some(Calc::Number(std::f32::consts::E)),
            "pi" => Some(Calc::Number(std::f32::consts::PI)),
            "infinity" => Some(Calc::Number(f32::INFINITY)),
            "-infinity" => Some(Calc::Number(f32::NEG_INFINITY)),
            "nan" => Some(Calc::Number(f32::NAN)),
            name => names.iter().find(|n| n.0 == name).map(|n| Calc::Number(n.1)),
        },
        _ => None,
    }
}

fn product(p: &mut Parser, names: Channels) -> Option<Calc> {
    let mut parts = vec![value(p, names)?];
    loop {
        if p.accept(&Token::Delim('*')) {
            parts.push(value(p, names)?);
        } else if p.accept(&Token::Delim('/')) {
            let by = value(p, names)?.fold(None);
            // Dividing by the same unit gives a number.
            if let (Some(a), Some(b)) = (parts.last().map(|l| l.fold(None)), by.leaf())
                && a.same_unit(&by)
                && !matches!(by, Calc::Number(_))
            {
                *parts.last_mut()? = Calc::Number(a.leaf()? / b);
            } else {
                parts.push(Calc::Invert(Box::new(by)));
            }
        } else {
            return Some(if parts.len() == 1 { parts.remove(0) } else { Calc::Product(parts) });
        }
    }
}

fn sum(p: &mut Parser, names: Channels) -> Option<Calc> {
    let mut parts = vec![product(p, names)?];
    loop {
        // The signs need space on both sides.
        let sign = p.attempt(|p| {
            if !p.space() {
                return None;
            }
            let sign = match p.next_raw() {
                Token::Delim('+') => 1.0,
                Token::Delim('-') => -1.0,
                _ => return None,
            };
            p.space().then_some(sign)
        });
        let Some(sign) = sign else {
            return Some(if parts.len() == 1 { parts.remove(0) } else { Calc::Sum(parts) });
        };
        let part = product(p, names)?;
        parts.push(if sign < 0.0 { Calc::Product(vec![part, Calc::Number(-1.0)]) } else { part });
    }
}

fn function(name: &str, p: &mut Parser, names: Channels) -> Option<Calc> {
    let list = |p: &mut Parser| p.list(|p| sum(p, names));
    let number = |p: &mut Parser| match sum(p, names)?.fold(None) {
        Calc::Number(v) => Some(v),
        _ => None,
    };
    // Angles may be given as numbers in radians.
    let radians = |p: &mut Parser| match sum(p, names)?.fold(None) {
        Calc::Number(v) => Some(v),
        Calc::Angle(v) => Some(v.to_radians()),
        _ => None,
    };
    let degrees = |v: f32| Some(Calc::Angle(v.to_degrees()));
    let pair = |mut l: Vec<Calc>| {
        let b = l.pop()?;
        let a = l.pop()?;
        l.is_empty().then(|| Box::new([a, b]))
    };
    match name {
        "calc" | "-webkit-calc" => sum(p, names),
        "min" => Some(Calc::Min(list(p)?)),
        "max" => Some(Calc::Max(list(p)?)),
        "hypot" => Some(Calc::Hypot(list(p)?)),
        "clamp" => {
            let bound = |p: &mut Parser| if p.word("none") { Some(None) } else { sum(p, names).map(Some) };
            let low = bound(p)?;
            let v = p.comma().then(|| sum(p, names))??;
            let high = p.comma().then(|| bound(p))??;
            let v = match high {
                Some(h) => Calc::Min(vec![v, h]),
                None => v,
            };
            Some(match low {
                Some(l) => Calc::Max(vec![l, v]),
                None => v,
            })
        }
        "round" => {
            let how = [
                ("nearest", Rounding::Nearest),
                ("up", Rounding::Up),
                ("down", Rounding::Down),
                ("to-zero", Rounding::ToZero),
            ];
            let how = how.iter().find(|h| p.word(h.0)).map(|h| h.1);
            if how.is_some() && !p.comma() {
                return None;
            }
            let mut l = list(p)?;
            if l.len() == 1 {
                l.push(Calc::Number(1.0));
            }
            Some(Calc::Round(how.unwrap_or(Rounding::Nearest), pair(l)?))
        }
        "mod" => Some(Calc::Mod(pair(list(p)?)?)),
        "rem" => Some(Calc::Rem(pair(list(p)?)?)),
        "abs" => Some(Calc::Abs(Box::new(sum(p, names)?))),
        "sign" => Some(Calc::Sign(Box::new(sum(p, names)?))),
        "sin" => Some(Calc::Number(radians(p)?.sin())),
        "cos" => Some(Calc::Number(radians(p)?.cos())),
        "tan" => Some(Calc::Number(radians(p)?.tan())),
        "asin" => degrees(number(p)?.asin()),
        "acos" => degrees(number(p)?.acos()),
        "atan" => degrees(number(p)?.atan()),
        "atan2" => {
            let l = list(p)?.iter().map(|c| c.fold(None)).collect::<Vec<_>>();
            match &l[..] {
                [a, b] if a.same_unit(b) => degrees(a.leaf()?.atan2(b.leaf()?)),
                _ => None,
            }
        }
        "pow" => {
            let a = number(p)?;
            let b = p.comma().then(|| number(p))??;
            Some(Calc::Number(a.powf(b)))
        }
        "sqrt" => Some(Calc::Number(number(p)?.sqrt())),
        "exp" => Some(Calc::Number(number(p)?.exp())),
        "log" => {
            let a = number(p)?;
            let base = if p.comma() { Some(number(p)?) } else { None };
            Some(Calc::Number(base.map_or(a.ln(), |b| a.ln() / b.ln())))
        }
        _ => None,
    }
}

const MATH: &[&str] = &[
    "calc", "min", "max", "clamp", "round", "mod", "rem", "abs", "sign", "sin", "cos", "tan", "asin", "acos", "atan",
    "atan2", "pow", "sqrt", "hypot", "exp", "log",
];

/// Reads a number, dimension or mathematical function.
pub fn quantity(p: &mut Parser, names: Channels) -> Option<(Calc, Kind)> {
    p.attempt(|p| {
        let c = match p.peek() {
            Token::Function(f) if MATH.iter().any(|m| f.eq_ignore_ascii_case(m)) => value(p, names)?,
            Token::Number { .. } | Token::Percent(_) | Token::Dimension(..) => value(p, names)?,
            Token::Ident(_) if !names.is_empty() => value(p, names)?,
            _ => return None,
        };
        let kind = c.kind()?;
        Some((c.fold(None), kind))
    })
}

/// Reads one kind of quantity.
fn of_kind(p: &mut Parser, accept: impl Fn(Kind) -> bool) -> Option<Calc> {
    p.attempt(|p| quantity(p, &[]).filter(|q| accept(q.1)).map(|q| q.0))
}

/// A length or percentage. Zero needs no unit.
pub fn length_percentage(p: &mut Parser) -> Option<Length> {
    p.attempt(|p| match quantity(p, &[])? {
        (Calc::Number(0.0), _) => Some(Length::Px(0.0)),
        (c, Kind::Length | Kind::Percent | Kind::Mixed) => Some(Length::from_calc(c)),
        _ => None,
    })
}
pub fn length(p: &mut Parser) -> Option<Length> {
    p.attempt(|p| match quantity(p, &[])? {
        (Calc::Number(0.0), _) => Some(Length::Px(0.0)),
        (c, Kind::Length) => Some(Length::from_calc(c)),
        _ => None,
    })
}
/// Negative results of calculations count as zero, others are mistakes.
fn not_negative(p: &mut Parser, parse: fn(&mut Parser) -> Option<Length>) -> Option<Length> {
    p.attempt(|p| {
        let calculated = matches!(p.peek(), Token::Function(_));
        match parse(p)? {
            Length::Percent(v) if v < 0.0 && calculated => Some(Length::Percent(0.0)),
            Length::Px(v) | Length::Unit(v, _) if v < 0.0 && calculated => Some(Length::Px(0.0)),
            Length::Px(v) | Length::Percent(v) | Length::Unit(v, _) if v < 0.0 => None,
            l => Some(l),
        }
    })
}
pub fn positive_length_percentage(p: &mut Parser) -> Option<Length> {
    not_negative(p, length_percentage)
}
pub fn positive_length(p: &mut Parser) -> Option<Length> {
    not_negative(p, length)
}

pub fn number(p: &mut Parser) -> Option<f32> {
    of_kind(p, |k| k == Kind::Number)?.leaf()
}
pub fn positive_number(p: &mut Parser) -> Option<f32> {
    p.attempt(|p| number(p).filter(|v| *v >= 0.0))
}
pub fn integer(p: &mut Parser) -> Option<i32> {
    p.attempt(|p| match p.peek() {
        Token::Number { integer: false, .. } => None,
        _ => number(p).map(|v| (v + 0.5).floor() as i32),
    })
}
/// A percentage, or a number of which 1 is the whole. The result is the number.
pub fn number_or_percentage(p: &mut Parser) -> Option<f32> {
    match of_kind(p, |k| matches!(k, Kind::Number | Kind::Percent))? {
        Calc::Number(v) => Some(v),
        Calc::Percent(v) => Some(v / 100.0),
        _ => None,
    }
}
pub fn percentage(p: &mut Parser) -> Option<f32> {
    of_kind(p, |k| k == Kind::Percent)?.leaf()
}
/// An angle in degrees.
pub fn angle(p: &mut Parser) -> Option<f32> {
    of_kind(p, |k| k == Kind::Angle)?.leaf()
}
/// Seconds.
pub fn time(p: &mut Parser) -> Option<f32> {
    of_kind(p, |k| k == Kind::Time)?.leaf()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTEXT: Context = Context {
        font_size: 10.0,
        viewport: (800.0, 600.0),
        container: (400.0, 300.0),
        font: &|_, _| 5.0,
        ..Context::BASIC
    };

    fn show(s: &str) -> (String, String, f32) {
        let mut p = Parser::new(s);
        let l = length_percentage(&mut p).filter(|_| p.at_end());
        let Some(l) = l else { return ("invalid".into(), String::new(), 0.0) };
        let (mut a, mut b) = (String::new(), String::new());
        l.write(&mut a);
        let c = l.computed(&CONTEXT);
        c.write(&mut b);
        (a, b, c.resolve(200.0))
    }

    #[test]
    fn lengths() {
        for (input, specified, computed, used) in [
            ("1in", "96px", "96px", 96.0),
            ("0", "0px", "0px", 0.0),
            ("2EM", "2em", "20px", 20.0),
            ("50vw", "50vw", "400px", 400.0),
            ("10dvh", "10vh", "60px", 60.0),
            ("calc(1px + 2px * 3)", "7px", "7px", 7.0),
            ("calc(10px + 50%)", "calc(50% + 10px)", "calc(50% + 10px)", 110.0),
            ("calc((100% - 2em) / 3)", "calc(33.3333% - 0.666667em)", "calc(33.3333% - 6.66667px)", 60.0),
            ("calc(100% - (1em + 5px))", "calc(100% - 1em - 5px)", "calc(100% - 15px)", 185.0),
            ("min(50%, 80px)", "min(50%, 80px)", "min(50%, 80px)", 80.0),
            ("clamp(1rem, 2vw + 1em, 3rem)", "max(1rem, min(2vw + 1em, 3rem))", "26px", 26.0),
            ("max(10px, 2em)", "max(10px, 2em)", "20px", 20.0),
            ("round(up, 101%, 25px)", "round(up, 101%, 25px)", "round(up, 101%, 25px)", 225.0),
            ("calc(sin(90deg) * 10px)", "10px", "10px", 10.0),
            ("calc(10px * (6px / 3px))", "20px", "20px", 20.0),
            ("abs(-3em)", "3em", "30px", 30.0),
            ("mod(18px, 5px)", "3px", "3px", 3.0),
            ("calc(pi * 1px)", "3.14159px", "3.14159px", std::f32::consts::PI),
        ] {
            let (a, b, v) = show(input);
            assert_eq!((a.as_str(), b.as_str()), (specified, computed), "{input}");
            assert!((v - used).abs() < 0.01, "{input}: {v}");
        }
        for bad in ["5", "calc(1px+2px)", "calc(1px * 2px)", "calc(1px + 1)", "1deg", "calc(1px", "foo(1px)", "min()"] {
            let s = show(bad).0;
            assert!(s == "invalid" || bad == "calc(1px", "{bad} gave {s}");
        }
    }

    #[test]
    fn numbers() {
        let n = |s: &str| number(&mut Parser::new(s));
        assert_eq!(
            (n("calc(1 / 4)"), n("sqrt(16)"), n("pow(2, 3)"), n("1px")),
            (Some(0.25), Some(4.0), Some(8.0), None)
        );
        assert_eq!(integer(&mut Parser::new("1.5")), None);
        assert_eq!(integer(&mut Parser::new("calc(1.5)")), Some(2));
        assert_eq!(number_or_percentage(&mut Parser::new("30%")), Some(0.3));
        assert_eq!(angle(&mut Parser::new("0.25turn")), Some(90.0));
        assert_eq!(time(&mut Parser::new("calc(1s + 500ms)")), Some(1.5));
        assert!((angle(&mut Parser::new("atan2(1px, 1px)")).unwrap() - 45.0).abs() < 1e-4);
        for (v, s) in [
            (0.1 + 0.2, "0.3"),
            (1e-7, "1e-7"),
            (0.000123456789, "0.000123457"),
            (1234567.0, "1234570"),
            (-0.0, "0"),
            (100.0, "100"),
            (16777216.0, "16777200"),
            (33.333332, "33.3333"),
        ] {
            let mut out = String::new();
            write_number(v, &mut out);
            assert_eq!(out, s);
        }
    }

    #[test]
    fn mixing() {
        let l = |s| length_percentage(&mut Parser::new(s)).unwrap();
        assert_eq!(l("10px").mix(&l("20px"), 0.25), Length::Px(12.5));
        let m = l("10px").mix(&l("50%"), 0.5);
        assert_eq!(m.resolve(100.0), 30.0);
        assert_eq!(l("10%").from_end().resolve(200.0), 180.0);
        assert_eq!(l("10%").add(&l("5px")).resolve(200.0), 25.0);
    }
}
