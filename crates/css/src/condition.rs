//! Conditions of `@media`, `@container` and `@supports`.

use crate::custom::Syntax;
use crate::length::{self, Context, Kind, Length};
use crate::properties::Property;
use crate::selector;
use crate::shorthand::Shorthand;
use crate::tokens::{Parser, Token};
use crate::vars::Vars;
use std::rc::Rc;
use tb_dom::Atom;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparison {
    Less,
    LessOrEqual,
    Equal,
    GreaterOrEqual,
    Greater,
}

impl Comparison {
    fn holds(self, a: f32, b: f32) -> bool {
        // Rounding must not make the difference.
        let equal = (a - b).abs() < 1e-3;
        match self {
            Comparison::Less => a < b && !equal,
            Comparison::LessOrEqual => a < b || equal,
            Comparison::Equal => equal,
            Comparison::GreaterOrEqual => a > b || equal,
            Comparison::Greater => a > b && !equal,
        }
    }
    fn mirrored(self) -> Comparison {
        match self {
            Comparison::Less => Comparison::Greater,
            Comparison::LessOrEqual => Comparison::GreaterOrEqual,
            Comparison::Equal => Comparison::Equal,
            Comparison::GreaterOrEqual => Comparison::LessOrEqual,
            Comparison::Greater => Comparison::Less,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Operand {
    Length(Length),
    Number(f32),
    /// Dots per pixel.
    Resolution(f32),
    Word(Rc<str>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Condition {
    Not(Box<Condition>),
    All(Vec<Condition>),
    Any(Vec<Condition>),
    /// The feature with no value: whether it is there at all.
    Has(Rc<str>),
    Compare(Rc<str>, Comparison, Operand),
    /// A custom property of the container, perhaps with a value.
    Style(Atom, Option<Rc<str>>),
    Known(bool),
    Unknown,
}

/// The value of a feature.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Actual {
    /// Pixels.
    Length(f32),
    Number(f32),
    Resolution(f32),
    Word(&'static str),
}

/// What conditions are checked against.
pub struct Facts<'a> {
    pub feature: &'a dyn Fn(&str) -> Option<Actual>,
    pub context: &'a Context<'a>,
    pub vars: Option<&'a Vars>,
}

impl Condition {
    /// Whether it holds; `None` if that cannot be known.
    pub fn eval(&self, f: &Facts) -> Option<bool> {
        match self {
            Condition::Not(c) => c.eval(f).map(|v| !v),
            Condition::All(l) => {
                let mut all = Some(true);
                for c in l {
                    match c.eval(f) {
                        Some(false) => return Some(false),
                        None => all = None,
                        _ => {}
                    }
                }
                all
            }
            Condition::Any(l) => {
                let mut any = Some(false);
                for c in l {
                    match c.eval(f) {
                        Some(true) => return Some(true),
                        None => any = None,
                        _ => {}
                    }
                }
                any
            }
            Condition::Has(name) => Some(match (f.feature)(name)? {
                Actual::Length(v) | Actual::Number(v) | Actual::Resolution(v) => v != 0.0,
                Actual::Word(w) => !matches!(w, "none" | "no-preference"),
            }),
            Condition::Compare(name, c, value) => match ((f.feature)(name)?, value) {
                (Actual::Length(a), Operand::Length(b)) => Some(c.holds(a, b.computed(f.context).px()?)),
                (Actual::Length(a), Operand::Number(0.0)) => Some(c.holds(a, 0.0)),
                (Actual::Number(a), Operand::Number(b)) => Some(c.holds(a, *b)),
                (Actual::Resolution(a), Operand::Resolution(b)) => Some(c.holds(a, *b)),
                (Actual::Word(a), Operand::Word(b)) => Some(a == &**b),
                _ => None,
            },
            Condition::Style(name, value) => {
                let own = f.vars?.get(*name);
                Some(match (own, value) {
                    (own, None) => own.is_some(),
                    (Some(a), Some(b)) => a.trim() == b.trim(),
                    _ => false,
                })
            }
            Condition::Known(v) => Some(*v),
            Condition::Unknown => None,
        }
    }
}

/// Reads `not`, `and`, `or` and brackets around what `leaf` reads.
fn combined(p: &mut Parser, leaf: &dyn Fn(&mut Parser) -> Option<Condition>) -> Option<Condition> {
    let single = |p: &mut Parser| -> Option<Condition> {
        if let Some(c) = leaf(p) {
            return Some(c);
        }
        match p.peek() {
            Token::Open(b'(') => {
                p.next();
                let inner = p.block();
                let mut nested = inner;
                Some(combined(&mut nested, leaf).filter(|_| nested.at_end()).unwrap_or(Condition::Unknown))
            }
            Token::Function(_) => {
                p.next();
                p.block();
                Some(Condition::Unknown)
            }
            _ => None,
        }
    };
    if p.word("not") {
        return single(p).map(|c| Condition::Not(Box::new(c)));
    }
    let first = single(p)?;
    let mut l = vec![first];
    if p.word("and") {
        l.push(single(p)?);
        while p.word("and") {
            l.push(single(p)?);
        }
        return Some(Condition::All(l));
    }
    if p.word("or") {
        l.push(single(p)?);
        while p.word("or") {
            l.push(single(p)?);
        }
        return Some(Condition::Any(l));
    }
    l.pop()
}

fn operand(p: &mut Parser) -> Option<Operand> {
    if let Some(r) = p.attempt(ratio) {
        return Some(Operand::Number(r));
    }
    if let Some((c, kind)) = p.attempt(|p| length::quantity(p, &[]).filter(|q| q.1 == Kind::Length)) {
        debug_assert!(kind == Kind::Length);
        return Some(Operand::Length(Length::Calc(Rc::new(c))));
    }
    p.attempt(|p| match p.next() {
        Token::Dimension(v, unit) => Some(Operand::Resolution(match &*unit.to_ascii_lowercase() {
            "dppx" | "x" => v,
            "dpi" => v / 96.0,
            "dpcm" => v * 2.54 / 96.0,
            _ => return None,
        })),
        Token::Number { value, .. } => Some(Operand::Number(value)),
        Token::Ident(w) => Some(Operand::Word(w.to_ascii_lowercase().into())),
        _ => None,
    })
}

fn ratio(p: &mut Parser) -> Option<f32> {
    let a = length::number(p)?;
    p.slash().then_some(())?;
    Some(a / length::number(p)?)
}

fn comparison(p: &mut Parser) -> Option<Comparison> {
    p.attempt(|p| {
        let Token::Delim(c) = p.next() else { return None };
        let equal = c != '=' && p.peek_raw() == Token::Delim('=');
        if equal {
            p.next_raw();
        }
        match (c, equal) {
            ('<', false) => Some(Comparison::Less),
            ('<', true) => Some(Comparison::LessOrEqual),
            ('>', false) => Some(Comparison::Greater),
            ('>', true) => Some(Comparison::GreaterOrEqual),
            ('=', _) => Some(Comparison::Equal),
            _ => None,
        }
    })
}

/// Reads what is in the brackets of a media or container feature.
fn feature(p: &mut Parser) -> Option<Condition> {
    let start = *p;
    if let Some(name) = p.ident() {
        let name = name.to_ascii_lowercase();
        let name = match &*name {
            "-webkit-min-device-pixel-ratio" => "min--webkit-device-pixel-ratio".into(),
            "-webkit-max-device-pixel-ratio" => "max--webkit-device-pixel-ratio".into(),
            _ => name,
        };
        if p.at_end() {
            return Some(Condition::Has(name.into()));
        }
        if p.accept(&Token::Colon) {
            let (name, c) = match (name.strip_prefix("min-"), name.strip_prefix("max-")) {
                (Some(n), _) => (n, Comparison::GreaterOrEqual),
                (_, Some(n)) => (n, Comparison::LessOrEqual),
                _ => (&*name, Comparison::Equal),
            };
            let value = operand(p)?;
            return p.done(Condition::Compare(name.into(), c, value));
        }
        if let Some(c) = comparison(p) {
            let value = operand(p)?;
            return p.done(Condition::Compare(name.into(), c, value));
        }
    }
    *p = start;
    let first = operand(p)?;
    let c = comparison(p)?;
    let name: Rc<str> = p.ident()?.to_ascii_lowercase().into();
    let left = Condition::Compare(name.clone(), c.mirrored(), first);
    if p.at_end() {
        return Some(left);
    }
    let c = comparison(p)?;
    let second = operand(p)?;
    p.done(Condition::All(vec![left, Condition::Compare(name, c, second)]))
}

fn bracketed_feature(p: &mut Parser) -> Option<Condition> {
    p.attempt(|p| {
        p.accept(&Token::Open(b'(')).then_some(())?;
        feature(&mut p.block())
    })
}

/// One query of a media list.
#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    pub text: Rc<str>,
    queries: Vec<Condition>,
}

impl Media {
    /// Reads a list up to the end. Wrong parts never apply.
    pub fn parse(p: &mut Parser) -> Media {
        p.space();
        let text: Rc<str> = p.rest().trim().into();
        let mut queries = Vec::new();
        while !p.at_end() {
            let mut one = p.until(|t| *t == Token::Comma);
            p.comma();
            queries.push(Media::query(&mut one).filter(|_| one.at_end()).unwrap_or(Condition::Unknown));
        }
        Media { text, queries }
    }

    pub fn from_text(s: &str) -> Media {
        Media::parse(&mut Parser::new(s))
    }

    fn query(p: &mut Parser) -> Option<Condition> {
        if let Some(c) = p.attempt(|p| combined(p, &bracketed_feature).filter(|_| p.at_end())) {
            return Some(c);
        }
        let not = p.word("not");
        if !not {
            p.word("only");
        }
        let kind = p.ident()?;
        let fits = Condition::Known(["all", "screen"].iter().any(|k| kind.eq_ignore_ascii_case(k)));
        let mut all = vec![fits];
        while p.word("and") {
            if p.word("not") {
                all.push(Condition::Not(Box::new(bracketed_feature(p)?)));
            } else {
                all.push(bracketed_feature(p).or_else(|| combined(p, &bracketed_feature))?);
            }
        }
        let c = Condition::All(all);
        Some(if not { Condition::Not(Box::new(c)) } else { c })
    }

    pub fn is_unknown(&self) -> bool {
        self.queries.contains(&Condition::Unknown)
    }

    /// No list at all always applies.
    pub fn holds(&self, device: &Device) -> bool {
        self.queries.is_empty() || device.check(|f| self.queries.iter().any(|q| q.eval(f) == Some(true)))
    }
}

/// The screen and the wishes of the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// In CSS pixels.
    pub viewport: (f32, f32),
    pub screen: (f32, f32),
    /// Device pixels for each CSS pixel.
    pub scale: f32,
    pub dark: bool,
    pub reduced_motion: bool,
    pub more_contrast: bool,
    /// The pointer is a mouse rather than a finger.
    pub mouse: bool,
    /// Space at the edges that is covered: top, right, bottom and left.
    pub safe_area: [f32; 4],
}

impl Default for Device {
    fn default() -> Self {
        Device {
            viewport: (1024.0, 768.0),
            screen: (1024.0, 768.0),
            scale: 1.0,
            dark: false,
            reduced_motion: false,
            more_contrast: false,
            mouse: true,
            safe_area: [0.0; 4],
        }
    }
}

impl Device {
    fn check<T>(&self, f: impl FnOnce(&Facts) -> T) -> T {
        let context = Context { viewport: self.viewport, container: self.viewport, dark: self.dark, ..Context::BASIC };
        f(&Facts { feature: &|n| self.feature(n), context: &context, vars: None })
    }

    fn feature(&self, name: &str) -> Option<Actual> {
        let (w, h) = self.viewport;
        let word = |yes: bool, a: &'static str, b: &'static str| Actual::Word(if yes { a } else { b });
        Some(match name {
            "width" => Actual::Length(w),
            "height" => Actual::Length(h),
            "device-width" => Actual::Length(self.screen.0),
            "device-height" => Actual::Length(self.screen.1),
            "aspect-ratio" => Actual::Number(w / h.max(1.0)),
            "device-aspect-ratio" => Actual::Number(self.screen.0 / self.screen.1.max(1.0)),
            "orientation" => word(h >= w, "portrait", "landscape"),
            "resolution" | "-webkit-device-pixel-ratio" => {
                if name == "resolution" {
                    Actual::Resolution(self.scale)
                } else {
                    Actual::Number(self.scale)
                }
            }
            "prefers-color-scheme" => word(self.dark, "dark", "light"),
            "prefers-reduced-motion" => word(self.reduced_motion, "reduce", "no-preference"),
            "prefers-contrast" => word(self.more_contrast, "more", "no-preference"),
            "prefers-reduced-transparency" | "prefers-reduced-data" => Actual::Word("no-preference"),
            "hover" | "any-hover" => word(self.mouse, "hover", "none"),
            "pointer" | "any-pointer" => word(self.mouse, "fine", "coarse"),
            "color" => Actual::Number(8.0),
            "color-index" | "monochrome" | "grid" => Actual::Number(0.0),
            "color-gamut" => Actual::Word("srgb"),
            "dynamic-range" => Actual::Word("standard"),
            "display-mode" => Actual::Word("standalone"),
            "update" => Actual::Word("fast"),
            "scripting" => Actual::Word("enabled"),
            "forced-colors" | "inverted-colors" => Actual::Word("none"),
            "overflow-block" | "overflow-inline" => Actual::Word("scroll"),
            _ => return None,
        })
    }

    /// The value for `env()`.
    pub fn env(&self, name: &str) -> Option<String> {
        let side =
            ["top", "right", "bottom", "left"].iter().position(|s| name.strip_prefix("safe-area-inset-") == Some(s))?;
        Some(format!("{}px", self.safe_area[side]))
    }
}

/// The condition of `@container`.
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerQuery {
    pub name: Option<Rc<str>>,
    pub condition: Condition,
}

impl ContainerQuery {
    pub fn parse(p: &mut Parser) -> Option<ContainerQuery> {
        let name = p.attempt(|p| p.ident().filter(|n| !n.eq_ignore_ascii_case("not")).map(Rc::from));
        let leaf = |p: &mut Parser| {
            if let Some(mut s) = p.function("style") {
                return Some(combined(&mut s, &style_feature).or_else(|| style(&mut s)).unwrap_or(Condition::Unknown));
            }
            bracketed_feature(p)
        };
        let condition = if p.at_end() { Condition::Known(true) } else { combined(p, &leaf)? };
        p.done(ContainerQuery { name, condition })
    }

    /// Whether the sizes along both axes matter.
    pub fn needs(&self) -> (bool, bool) {
        fn walk(c: &Condition, out: &mut (bool, bool)) {
            match c {
                Condition::Not(c) => walk(c, out),
                Condition::All(l) | Condition::Any(l) => l.iter().for_each(|c| walk(c, out)),
                Condition::Has(n) | Condition::Compare(n, ..) => match &**n {
                    "width" | "inline-size" => out.0 = true,
                    "height" | "block-size" => out.1 = true,
                    _ => *out = (true, true),
                },
                _ => {}
            }
        }
        let mut out = (false, false);
        walk(&self.condition, &mut out);
        out
    }

    pub fn holds(&self, size: (f32, f32), context: &Context, vars: &Vars) -> bool {
        let (w, h) = size;
        let feature = |n: &str| {
            Some(match n {
                "width" | "inline-size" => Actual::Length(w),
                "height" | "block-size" => Actual::Length(h),
                "aspect-ratio" => Actual::Number(w / h.max(1e-6)),
                "orientation" => Actual::Word(if h >= w { "portrait" } else { "landscape" }),
                _ => return None,
            })
        };
        self.condition.eval(&Facts { feature: &feature, context, vars: Some(vars) }) == Some(true)
    }
}

fn style(p: &mut Parser) -> Option<Condition> {
    let name = p.ident().filter(|n| n.starts_with("--"))?;
    let name = Atom::new(&name);
    if p.at_end() {
        return Some(Condition::Style(name, None));
    }
    p.accept(&Token::Colon).then_some(())?;
    p.space();
    Some(Condition::Style(name, Some(p.rest().trim().into())))
}
fn style_feature(p: &mut Parser) -> Option<Condition> {
    p.attempt(|p| {
        p.accept(&Token::Open(b'(')).then_some(())?;
        style(&mut p.block())
    })
}

/// Whether all of this is supported.
pub fn supports(p: &mut Parser) -> bool {
    let leaf = |p: &mut Parser| {
        p.attempt(|p| match p.next() {
            Token::Open(b'(') => {
                let mut inner = p.block();
                let name = inner.ident()?;
                inner.accept(&Token::Colon).then_some(())?;
                Some(Condition::Known(supports_declaration(&name, inner)))
            }
            Token::Function(f) if f.eq_ignore_ascii_case("selector") => {
                Some(Condition::Known(selector::parse(&mut p.block()).is_ok()))
            }
            Token::Function(f) if f.eq_ignore_ascii_case("font-format") => {
                let known = ["woff", "woff2", "truetype", "opentype"];
                let name = p.block().ident()?;
                Some(Condition::Known(known.iter().any(|k| name.eq_ignore_ascii_case(k))))
            }
            _ => None,
        })
    };
    let facts = Facts { feature: &|_| None, context: &Context::BASIC, vars: None };
    combined(p, &leaf).filter(|_| p.at_end()).and_then(|c| c.eval(&facts)) == Some(true)
}

/// Whether a property exists and can have a value.
pub fn supports_declaration(name: &str, value: Parser) -> bool {
    if name.starts_with("--") {
        return true;
    }
    let name = name.to_ascii_lowercase();
    let mut p = value;
    if crate::vars::needs_substitution(value) || crate::declaration::is_wide_keyword(value) {
        return Property::from_name(&name).is_some() || Shorthand::from_name(&name).is_some() || name == "all";
    }
    match (Property::from_name(&name), Shorthand::from_name(&name)) {
        (Some((q, _)), _) => q.parse(&mut p).is_some() && p.at_end(),
        (_, Some(s)) => s.parse(&mut p).is_some(),
        _ => false,
    }
}

/// Reads the text of `@property`'s syntax, which has to be a string.
pub(crate) fn syntax(p: &mut Parser) -> Option<Syntax> {
    Syntax::parse(&p.string_token()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media() {
        let d = Device { viewport: (800.0, 600.0), scale: 2.0, ..Device::default() };
        for (q, want) in [
            ("", true),
            ("screen", true),
            ("print", false),
            ("not print", true),
            ("only screen and (min-width: 800px)", true),
            ("(min-width: 50em) and (max-height: 599px)", false),
            ("(width >= 800px)", true),
            ("(400px < width < 800px)", false),
            ("(400px <= width <= 800px)", true),
            ("(min-width: 900px), (orientation: landscape)", true),
            ("(prefers-color-scheme: dark)", false),
            ("not (prefers-color-scheme: dark)", true),
            ("(prefers-reduced-motion)", false),
            ("(hover) and (pointer: fine)", true),
            ("(min-resolution: 192dpi)", true),
            ("(-webkit-min-device-pixel-ratio: 1.5)", true),
            ("(aspect-ratio: 4/3)", true),
            ("(min-width: calc(10em + 1px))", true),
            ("((width > 1px) or (height < 1px)) and (color)", true),
            ("(foo: bar)", false),
            ("not (foo: bar)", false),
            ("screen and", false),
        ] {
            assert_eq!(Media::from_text(q).holds(&d), want, "{q}");
        }
    }

    #[test]
    fn supported() {
        for (q, want) in [
            ("(display: grid)", true),
            ("(display: nonsense)", false),
            ("not (display: nonsense)", true),
            ("(--a: b) and (margin: 1px 2px)", true),
            ("selector(:has(a)) or (foo: bar)", true),
            ("selector(:foo)", false),
            ("(color: var(--x))", true),
        ] {
            assert_eq!(supports(&mut Parser::new(q)), want, "{q}");
        }
    }

    #[test]
    fn containers() {
        let q = |s: &str| ContainerQuery::parse(&mut Parser::new(s)).unwrap();
        let context = Context { font_size: 10.0, ..Context::BASIC };
        let vars = Vars::with(&Rc::default(), vec![(Atom::new("--wide"), Some("yes".into()))]);
        let holds = |s: &str| q(s).holds((400.0, 200.0), &context, &vars);
        assert!(holds("(min-width: 40em)") && !holds("(width < 40em)") && holds("side (inline-size > 300px)"));
        assert!(holds("style(--wide: yes)") && holds("style(--wide)") && !holds("style(--wide: no)"));
        assert_eq!(q("side (inline-size > 300px)").name.as_deref(), Some("side"));
        assert_eq!((q("(width > 1px)").needs(), q("style(--a)").needs()), ((true, false), (false, false)));
    }
}
