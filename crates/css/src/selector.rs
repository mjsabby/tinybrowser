//! Selectors: reading and matching them.

use crate::tokens::{Parser, Token, write_string};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use tb_dom::{Atom, Document, Element, Namespace, NodeId, names, state};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pseudo {
    Before,
    After,
    Marker,
    Placeholder,
    Selection,
    Backdrop,
    FileButton,
    SliderTrack,
    SliderThumb,
    ProgressBar,
    ProgressValue,
}

impl Pseudo {
    const NAMES: &'static [(&'static str, Pseudo)] = &[
        ("before", Pseudo::Before),
        ("after", Pseudo::After),
        ("marker", Pseudo::Marker),
        ("placeholder", Pseudo::Placeholder),
        ("selection", Pseudo::Selection),
        ("backdrop", Pseudo::Backdrop),
        ("file-selector-button", Pseudo::FileButton),
        ("slider-track", Pseudo::SliderTrack),
        ("slider-thumb", Pseudo::SliderThumb),
        ("-webkit-slider-runnable-track", Pseudo::SliderTrack),
        ("-webkit-slider-thumb", Pseudo::SliderThumb),
        ("-webkit-progress-bar", Pseudo::ProgressBar),
        ("-webkit-progress-value", Pseudo::ProgressValue),
    ];

    pub fn from_name(name: &str) -> Option<Pseudo> {
        Self::NAMES.iter().find(|n| n.0.eq_ignore_ascii_case(name)).map(|n| n.1)
    }
    pub fn name(self) -> &'static str {
        Self::NAMES.iter().find(|n| n.1 == self).map_or("", |n| n.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combinator {
    Descendant,
    Child,
    Next,
    Subsequent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Exists,
    Equals,
    /// One of the words.
    Includes,
    /// The value or its beginning before a hyphen.
    Dash,
    Prefix,
    Suffix,
    Contains,
}

/// `an + b`, counted from the end and among elements of the same type or matching a list.
#[derive(Clone, Debug, PartialEq)]
pub struct Nth {
    pub a: i32,
    pub b: i32,
    pub from_end: bool,
    pub of_type: bool,
    pub of: Option<List>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// The name as written and in lower case.
    Type(Atom, Atom),
    Id(Rc<str>),
    Class(Atom),
    Attribute {
        /// As written and in lower case.
        name: (Atom, Atom),
        operator: Operator,
        value: Rc<str>,
        ignore_case: bool,
    },
    /// Any of these bits of [`state`].
    State(u32),
    /// None of the first bits, for elements that have all of the others.
    NoState(u32, u32),
    Root,
    Empty,
    Nth(Rc<Nth>),
    OnlyChild,
    OnlyOfType,
    Is(List),
    Not(List),
    /// Each ends with a combinator and the anchor.
    Has(List),
    Anchor,
    Scope,
    Link,
    Disabled,
    Enabled,
    Required,
    Optional,
    ReadOnly,
    ReadWrite,
    Open,
    Lang(Rc<[Rc<str>]>),
    Dir(bool),
    Never,
    Combinator(Combinator),
}

/// One selector. The parts are those of the last compound first.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Selector {
    pub parts: Vec<Part>,
    pub pseudo: Option<Pseudo>,
    /// States that the pseudo-element itself has to be in.
    pub pseudo_state: u32,
    /// Numbers of ids, classes and types, ten bits each.
    pub specificity: u32,
}

pub type List = Rc<[Selector]>;

const ID: u32 = 1 << 20;
const CLASS: u32 = 1 << 10;
const TYPE: u32 = 1;

fn add(a: u32, b: u32) -> u32 {
    let field = |s: u32| ((a >> s & 1023) + (b >> s & 1023)).min(1023) << s;
    field(20) | field(10) | field(0)
}

fn highest(l: &[Selector]) -> u32 {
    l.iter().map(|s| s.specificity).max().unwrap_or(0)
}

pub type Error = String;

/// How a list is read.
#[derive(Clone, Copy, Default)]
struct Options<'a> {
    /// What `&` stands for.
    parent: Option<&'a List>,
    /// Selectors may begin with a combinator and are relative to the parent.
    nested: bool,
    /// Relative to the anchor of `:has`.
    has: bool,
    inner: bool,
    /// Set when `&` appears.
    used: Option<&'a Cell<bool>>,
}

/// Reads a list of selectors. All of it must be correct.
pub fn parse(p: &mut Parser) -> Result<List, Error> {
    list(p, Options::default())
}

/// Reads the selectors of a rule inside of another.
pub fn parse_nested(p: &mut Parser, parent: Option<&List>) -> Result<List, Error> {
    list(p, Options { parent, nested: parent.is_some(), ..Default::default() })
}

pub fn parse_text(s: &str) -> Result<List, Error> {
    parse(&mut Parser::new(s))
}

fn list(p: &mut Parser, o: Options) -> Result<List, Error> {
    let mut out = Vec::new();
    loop {
        out.extend(one(p, o)?);
        if !p.comma() {
            break;
        }
    }
    if !p.at_end() {
        return Err(format!("unexpected “{}” in selector", p.rest().trim().chars().take(20).collect::<String>()));
    }
    Ok(out.into())
}

/// Leaves out what is wrong, as `:is` and `:where` do.
fn forgiving(p: &mut Parser, o: Options) -> List {
    let mut out = Vec::new();
    loop {
        let mut part = p.until(|t| *t == Token::Comma);
        if let Ok(Some(s)) = one(&mut part, o)
            && part.at_end()
        {
            out.push(s);
        }
        if !p.comma() {
            return out.into();
        }
    }
}

/// Reads one selector; `None` for one with parts of other browsers, which never matches.
fn one(p: &mut Parser, o: Options) -> Result<Option<Selector>, Error> {
    // Compounds from left to right with the combinator before them.
    let mut compounds: Vec<(Option<Combinator>, Vec<Part>)> = Vec::new();
    let mut s = Selector::default();
    let mut foreign = false;
    let used = Cell::new(false);
    let o = if o.nested { Options { used: Some(&used), ..o } } else { o };
    p.space();
    loop {
        let combinator = match p.peek() {
            Token::Delim('>') => Some(Combinator::Child),
            Token::Delim('+') => Some(Combinator::Next),
            Token::Delim('~') => Some(Combinator::Subsequent),
            _ => None,
        };
        if combinator.is_some() {
            p.next();
            p.space();
            if compounds.is_empty() && !o.has && !o.nested {
                return Err("a selector cannot begin with a combinator".into());
            }
        }
        if s.pseudo.is_some() || foreign {
            return Err("nothing can follow a pseudo-element".into());
        }
        let mut parts = Vec::new();
        let leftmost = compounds.is_empty() && combinator.is_none() && !o.has;
        compound(p, &mut parts, &mut s, &mut foreign, leftmost, o)?;
        if parts.is_empty() && s.pseudo.is_none() && !foreign {
            let what = p.next();
            return Err(match what {
                Token::End | Token::Comma => "a selector is missing".into(),
                t => format!("unexpected {t:?} in selector"),
            });
        }
        let first = compounds.is_empty();
        compounds.push((combinator.or((!first).then_some(Combinator::Descendant)), parts));
        let spaced = p.space();
        match p.peek() {
            Token::End | Token::Comma => break,
            Token::Delim('>' | '+' | '~') => {}
            _ if spaced => {}
            t => return Err(format!("unexpected {t:?} in selector")),
        }
    }
    if foreign {
        return Ok(None);
    }
    // Relative ones begin with the parent or anchor.
    if o.has || o.nested && (!used.get() || compounds[0].0.is_some()) {
        compounds[0].0.get_or_insert(Combinator::Descendant);
        let mut parts = Vec::new();
        if o.has {
            parts.push(Part::Anchor);
        } else {
            s.specificity = add(s.specificity, parent(&mut parts, true, o));
        }
        compounds.insert(0, (None, parts));
    }
    for (combinator, parts) in compounds.into_iter().rev() {
        s.parts.extend(parts);
        s.parts.extend(combinator.map(Part::Combinator));
    }
    Ok(Some(s))
}

/// Puts in what `&` stands for and returns its specificity.
fn parent(parts: &mut Vec<Part>, leftmost: bool, o: Options) -> u32 {
    if let Some(u) = o.used {
        u.set(true);
    }
    let Some(l) = o.parent else {
        parts.push(Part::Scope);
        return 0;
    };
    // A single one can become part of the selector if nothing is to the left of it.
    if let [s] = &l[..]
        && s.pseudo.is_none()
        && (leftmost || !s.parts.iter().any(|p| matches!(p, Part::Combinator(_))))
        && !o.inner
    {
        parts.extend(s.parts.iter().cloned());
        return s.specificity;
    }
    parts.push(Part::Is(l.clone()));
    highest(l)
}

fn compound(
    p: &mut Parser,
    parts: &mut Vec<Part>,
    s: &mut Selector,
    foreign: &mut bool,
    leftmost: bool,
    o: Options,
) -> Result<(), Error> {
    let mut parents = 0;
    loop {
        let before = *p;
        let token = p.next_raw();
        let count = match token {
            Token::Ident(name) if parts.is_empty() && s.pseudo.is_none() => {
                parts.push(Part::Type(Atom::new(&name), Atom::new(&name.to_ascii_lowercase())));
                TYPE
            }
            Token::Delim('*') if parts.is_empty() && s.pseudo.is_none() => {
                // Any namespace.
                if p.peek() == Token::Delim('|') {
                    p.next_raw();
                    continue;
                }
                parts.push(Part::Type(names::ANY, names::ANY));
                0
            }
            Token::Delim('&') => {
                parents += 1;
                0
            }
            Token::Hash(value) => {
                parts.push(Part::Id(value.into()));
                ID
            }
            Token::Delim('.') => {
                let Token::Ident(name) = p.next_raw() else { return Err("expected a class after “.”".into()) };
                parts.push(Part::Class(Atom::new(&name)));
                CLASS
            }
            Token::Open(b'[') => {
                let mut inner = p.block();
                parts.push(attribute(&mut inner).ok_or("wrong attribute in selector")?);
                CLASS
            }
            Token::Colon => {
                let double = p.peek_raw() == Token::Colon;
                if double {
                    p.next_raw();
                }
                pseudo(p, double, parts, s, foreign, o)?
            }
            _ => {
                *p = before;
                break;
            }
        };
        s.specificity = add(s.specificity, count);
    }
    for i in 0..parents {
        let mut own = Vec::new();
        s.specificity = add(s.specificity, parent(&mut own, leftmost && i == 0, o));
        // The compound of the parent comes first, what is to its left last.
        let end = own.iter().position(|p| matches!(p, Part::Combinator(_))).unwrap_or(own.len());
        parts.extend(own.split_off(end));
        parts.splice(0..0, own);
    }
    Ok(())
}

fn attribute(p: &mut Parser) -> Option<Part> {
    if p.accept(&Token::Delim('*')) {
        p.accept(&Token::Delim('|')).then_some(())?;
    }
    let name = p.ident()?;
    let name = (Atom::new(&name), Atom::new(&name.to_ascii_lowercase()));
    if p.at_end() {
        return Some(Part::Attribute { name, operator: Operator::Exists, value: "".into(), ignore_case: false });
    }
    let operator = match p.next() {
        Token::Delim('=') => Operator::Equals,
        Token::Delim(c) => {
            (p.next_raw() == Token::Delim('=')).then_some(())?;
            match c {
                '~' => Operator::Includes,
                '|' => Operator::Dash,
                '^' => Operator::Prefix,
                '$' => Operator::Suffix,
                '*' => Operator::Contains,
                _ => return None,
            }
        }
        _ => return None,
    };
    let value = match p.next() {
        Token::Ident(v) | Token::Str(v) => v,
        _ => return None,
    };
    let sensitive = p.word("s");
    // Values of some attributes of HTML are words without case.
    let words = ["type", "dir", "method", "rel", "lang", "disabled", "checked", "align", "media"];
    let ignore_case = p.word("i") || !sensitive && words.contains(&name.1.as_str());
    p.done(Part::Attribute { name, operator, value: (&*value).into(), ignore_case })
}

fn nth(p: &mut Parser, from_end: bool, of_type: bool, o: Options) -> Result<Nth, Error> {
    let start = p.position();
    let mut end = start;
    let mut of = None;
    loop {
        match p.next_raw() {
            Token::End => break,
            Token::Ident(w) if w.eq_ignore_ascii_case("of") && !of_type => {
                of = Some(list(p, Options { nested: false, has: false, inner: true, ..o })?);
                break;
            }
            _ => end = p.position(),
        }
    }
    let text = p.text(start, end);
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    let wrong = || format!("“{text}” is not of the form an+b");
    let (a, b) = match &*text {
        "odd" => (2, 1),
        "even" => (2, 0),
        t => match t.split_once('n') {
            None => (0, t.parse().map_err(|_| wrong())?),
            Some((a, b)) => {
                let a = match a {
                    "" | "+" => 1,
                    "-" => -1,
                    a => a.parse().map_err(|_| wrong())?,
                };
                (a, if b.is_empty() { 0 } else { b.parse().map_err(|_| wrong())? })
            }
        },
    };
    Ok(Nth { a, b, from_end, of_type, of })
}

/// Reads what follows the colons and returns its specificity.
fn pseudo(
    p: &mut Parser,
    double: bool,
    parts: &mut Vec<Part>,
    s: &mut Selector,
    foreign: &mut bool,
    o: Options,
) -> Result<u32, Error> {
    let inner = Options { nested: false, has: false, inner: true, ..o };
    match p.next_raw() {
        Token::Ident(name) => {
            let name = name.to_ascii_lowercase();
            if double || matches!(&*name, "before" | "after") {
                if let Some(e) = Pseudo::from_name(&name) {
                    s.pseudo = Some(e);
                    return Ok(TYPE);
                }
                if name.starts_with('-') {
                    *foreign = true;
                    return Ok(0);
                }
                return Err(format!("the pseudo-element ::{name} is not supported"));
            }
            let first = |from_end, of_type| Part::Nth(Rc::new(Nth { a: 0, b: 1, from_end, of_type, of: None }));
            let part = match &*name {
                "hover" => Part::State(state::HOVER),
                "active" => Part::State(state::ACTIVE),
                "focus" => Part::State(state::FOCUS),
                "focus-visible" => Part::State(state::FOCUS_VISIBLE),
                "focus-within" => Part::State(state::FOCUS_WITHIN),
                "checked" => Part::State(state::CHECKED),
                "indeterminate" => Part::State(state::INDETERMINATE),
                "placeholder-shown" => Part::State(state::PLACEHOLDER_SHOWN),
                "invalid" => Part::State(state::INVALID),
                "valid" => Part::NoState(state::INVALID, state::VALIDATES),
                "user-invalid" => Part::State(state::USER_INVALID),
                "user-valid" => Part::NoState(state::USER_INVALID, state::VALIDATES),
                "target" => Part::State(state::TARGET),
                "modal" => Part::State(state::MODAL),
                "popover-open" => Part::State(state::POPOVER_OPEN),
                "fullscreen" => Part::State(state::FULLSCREEN),
                "root" => Part::Root,
                "empty" => Part::Empty,
                "first-child" => first(false, false),
                "last-child" => first(true, false),
                "only-child" => Part::OnlyChild,
                "first-of-type" => first(false, true),
                "last-of-type" => first(true, true),
                "only-of-type" => Part::OnlyOfType,
                "scope" => Part::Scope,
                "link" | "any-link" => Part::Link,
                "disabled" => Part::Disabled,
                "enabled" => Part::Enabled,
                "required" => Part::Required,
                "optional" => Part::Optional,
                "read-only" => Part::ReadOnly,
                "read-write" => Part::ReadWrite,
                "open" => Part::Open,
                "defined" => return Ok(CLASS),
                "visited" | "autofill" | "-webkit-autofill" | "picture-in-picture" | "paused" | "playing" | "muted" => {
                    Part::Never
                }
                _ if name.starts_with('-') => {
                    *foreign = true;
                    return Ok(0);
                }
                _ => return Err(format!("the pseudo-class :{name} is not supported")),
            };
            if s.pseudo.is_some() {
                let Part::State(bits) = part else {
                    return Err(format!(":{name} cannot follow a pseudo-element"));
                };
                s.pseudo_state |= bits;
            } else {
                parts.push(part);
            }
            Ok(CLASS)
        }
        Token::Function(name) => {
            let name = name.to_ascii_lowercase();
            let mut f = p.block();
            if s.pseudo.is_some() || double {
                if name.starts_with('-') {
                    *foreign = true;
                    return Ok(0);
                }
                return Err(format!("{name}() is not supported here"));
            }
            let (part, count) = match &*name {
                "is" | "where" | "-webkit-any" | "matches" => {
                    let l = forgiving(&mut f, inner);
                    let count = if name == "where" { 0 } else { highest(&l) };
                    (Part::Is(l), count)
                }
                "not" => {
                    let l = list(&mut f, inner)?;
                    let count = highest(&l);
                    (Part::Not(l), count)
                }
                "has" => {
                    let l = list(&mut f, Options { has: true, ..inner })?;
                    let count = highest(&l);
                    (Part::Has(l), count)
                }
                "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
                    let n = nth(&mut f, name.starts_with("nth-last"), name.ends_with("type"), inner)?;
                    let count = add(CLASS, n.of.as_deref().map_or(0, highest));
                    (Part::Nth(Rc::new(n)), count)
                }
                "lang" => {
                    let l = f.list(|p| p.ident().or_else(|| p.string_token()).map(|s| s.to_ascii_lowercase().into()));
                    (Part::Lang(l.ok_or("wrong language in :lang()")?.into()), CLASS)
                }
                "dir" => {
                    let rtl = f.word("rtl");
                    if !rtl && !f.word("ltr") {
                        return Err(":dir() needs ltr or rtl".into());
                    }
                    (Part::Dir(rtl), CLASS)
                }
                _ => return Err(format!("the pseudo-class :{name}() is not supported")),
            };
            parts.push(part);
            Ok(count)
        }
        _ => Err("expected a name after “:”".into()),
    }
}

// ---- writing ---------------------------------------------------------------------

pub fn write_list(l: &[Selector], out: &mut String) {
    for (i, s) in l.iter().enumerate() {
        out.push_str(if i > 0 { ", " } else { "" });
        s.write(out);
    }
}

impl Selector {
    /// The compounds from left to right with the combinators before them.
    fn compounds(&self) -> Vec<(Option<Combinator>, &[Part])> {
        let mut out = Vec::new();
        let mut start = 0;
        for (i, p) in self.parts.iter().enumerate() {
            if let Part::Combinator(c) = p {
                out.push((Some(*c), &self.parts[start..i]));
                start = i + 1;
            }
        }
        out.push((None, &self.parts[start..]));
        out.reverse();
        out
    }

    pub fn write(&self, out: &mut String) {
        let mut first = true;
        for (combinator, parts) in self.compounds() {
            if parts == [Part::Anchor] {
                continue;
            }
            let c = match combinator {
                Some(Combinator::Descendant) if first => "",
                Some(Combinator::Child) if first => "> ",
                Some(Combinator::Next) if first => "+ ",
                Some(Combinator::Subsequent) if first => "~ ",
                Some(Combinator::Descendant) => " ",
                Some(Combinator::Child) => " > ",
                Some(Combinator::Next) => " + ",
                Some(Combinator::Subsequent) => " ~ ",
                None => "",
            };
            out.push_str(c);
            first = false;
            // Types come first.
            let (types, others): (Vec<_>, Vec<_>) = parts.iter().partition(|p| matches!(p, Part::Type(..)));
            types.into_iter().chain(others).for_each(|p| p.write(out));
        }
        if let Some(p) = self.pseudo {
            out.push_str("::");
            out.push_str(p.name());
            write_states(self.pseudo_state, out);
        }
    }
}

const STATES: &[(u32, &str)] = &[
    (state::HOVER, "hover"),
    (state::ACTIVE, "active"),
    (state::FOCUS, "focus"),
    (state::FOCUS_VISIBLE, "focus-visible"),
    (state::FOCUS_WITHIN, "focus-within"),
    (state::CHECKED, "checked"),
    (state::INDETERMINATE, "indeterminate"),
    (state::PLACEHOLDER_SHOWN, "placeholder-shown"),
    (state::INVALID, "invalid"),
    (state::USER_INVALID, "user-invalid"),
    (state::TARGET, "target"),
    (state::MODAL, "modal"),
    (state::POPOVER_OPEN, "popover-open"),
    (state::FULLSCREEN, "fullscreen"),
];

fn write_states(bits: u32, out: &mut String) {
    for (_, name) in STATES.iter().filter(|s| bits & s.0 != 0) {
        out.push(':');
        out.push_str(name);
    }
}

impl Part {
    fn write(&self, out: &mut String) {
        use crate::tokens::write_ident;
        let list = |name: &str, l: &List, out: &mut String| {
            out.push_str(name);
            write_list(l, out);
            out.push(')');
        };
        match self {
            Part::Type(n, _) if *n == names::ANY => out.push('*'),
            Part::Type(n, _) => write_ident(n.as_str(), out),
            Part::Id(n) => {
                out.push('#');
                write_ident(n, out);
            }
            Part::Class(n) => {
                out.push('.');
                write_ident(n.as_str(), out);
            }
            Part::Attribute { name, operator, value, ignore_case } => {
                out.push('[');
                out.push_str(name.0.as_str());
                let op = match operator {
                    Operator::Exists => return out.push(']'),
                    Operator::Equals => "=",
                    Operator::Includes => "~=",
                    Operator::Dash => "|=",
                    Operator::Prefix => "^=",
                    Operator::Suffix => "$=",
                    Operator::Contains => "*=",
                };
                out.push_str(op);
                write_string(value, out);
                out.push_str(if *ignore_case && name.1.as_str() != "type" { " i]" } else { "]" });
            }
            Part::State(bits) => write_states(*bits, out),
            Part::NoState(bits, _) => out.push_str(if *bits == state::INVALID { ":valid" } else { ":user-valid" }),
            Part::Nth(n) => {
                let kind = if n.of_type { "of-type" } else { "child" };
                let last = if n.from_end { "last-" } else { "" };
                if (n.a, n.b, &n.of) == (0, 1, &None) {
                    let first = if n.from_end { "last" } else { "first" };
                    return out.push_str(&format!(":{first}-{kind}"));
                }
                let (a, b) = (n.a, n.b);
                let formula = match (a, b) {
                    (0, b) => b.to_string(),
                    (a, b) => {
                        let a = match a {
                            1 => "n".into(),
                            -1 => "-n".into(),
                            a => format!("{a}n"),
                        };
                        if b == 0 { a } else { format!("{a}{b:+}") }
                    }
                };
                out.push_str(&format!(":nth-{last}{kind}({formula}"));
                if let Some(of) = &n.of {
                    out.push_str(" of ");
                    write_list(of, out);
                }
                out.push(')');
            }
            Part::Is(l) => list(":is(", l, out),
            Part::Not(l) => list(":not(", l, out),
            Part::Has(l) => list(":has(", l, out),
            Part::Lang(l) => out.push_str(&format!(":lang({})", l.join(", "))),
            Part::Dir(rtl) => out.push_str(if *rtl { ":dir(rtl)" } else { ":dir(ltr)" }),
            Part::Root => out.push_str(":root"),
            Part::Empty => out.push_str(":empty"),
            Part::OnlyChild => out.push_str(":only-child"),
            Part::OnlyOfType => out.push_str(":only-of-type"),
            Part::Scope => out.push_str(":scope"),
            Part::Link => out.push_str(":link"),
            Part::Disabled => out.push_str(":disabled"),
            Part::Enabled => out.push_str(":enabled"),
            Part::Required => out.push_str(":required"),
            Part::Optional => out.push_str(":optional"),
            Part::ReadOnly => out.push_str(":read-only"),
            Part::ReadWrite => out.push_str(":read-write"),
            Part::Open => out.push_str(":open"),
            Part::Never => out.push_str(":visited"),
            Part::Anchor | Part::Combinator(_) => {}
        }
    }
}

// ---- matching --------------------------------------------------------------------

/// What the style of the children of an element depends on.
pub mod depends {
    /// On the elements before them.
    pub const BEFORE: u8 = 1;
    /// On the elements after them.
    pub const AFTER: u8 = 2;
    /// Not only of the children but also what is in them.
    pub const DEEP: u8 = 4;
    /// The element itself depends on whether it is empty.
    pub const EMPTY: u8 = 8;
}

/// What was found out while matching, valid as long as the document does not change.
#[derive(Default)]
pub struct Cache {
    version: Cell<u64>,
    /// For each element the version, its number among its siblings and their number.
    numbers: RefCell<Vec<(u64, u32, u32)>>,
    /// The same among siblings of the same type or in a list, by its address.
    others: RefCell<HashMap<(usize, NodeId), (u32, u32)>>,
    has: RefCell<HashMap<(usize, NodeId), bool>>,
    /// The bits of [`depends`] for each element.
    pub flags: RefCell<Vec<u8>>,
}

impl Cache {
    fn check(&self, doc: &Document) {
        if self.version.replace(doc.version) != doc.version {
            self.others.borrow_mut().clear();
            self.has.borrow_mut().clear();
        }
    }
    /// Forgets results that depend on addresses of selectors.
    pub fn clear(&self) {
        self.others.borrow_mut().clear();
        self.has.borrow_mut().clear();
    }
    fn mark(&self, node: Option<NodeId>, bits: u8) {
        let Some(n) = node else { return };
        let mut flags = self.flags.borrow_mut();
        if flags.len() <= n.index() {
            flags.resize(n.index() + 64, 0);
        }
        flags[n.index()] |= bits;
    }
    pub fn flags_of(&self, n: NodeId) -> u8 {
        self.flags.borrow().get(n.index()).copied().unwrap_or(0)
    }
}

/// Why a selector does not match.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Miss {
    /// Other elements further up or before might.
    Here,
    /// No other element can.
    Everywhere,
}

#[derive(Clone, Copy)]
pub struct Matcher<'a> {
    pub doc: &'a Document,
    pub cache: &'a Cache,
    /// What `:scope` stands for. Without it, it is the root.
    pub scope: Option<NodeId>,
    anchor: Option<NodeId>,
}

impl<'a> Matcher<'a> {
    pub fn new(doc: &'a Document, cache: &'a Cache, scope: Option<NodeId>) -> Matcher<'a> {
        cache.check(doc);
        Matcher { doc, cache, scope, anchor: None }
    }

    pub fn matches_any(&self, l: &[Selector], node: NodeId) -> bool {
        l.iter().any(|s| s.pseudo.is_none() && self.matches(s, node))
    }

    /// Whether the element is, or has the pseudo-element, that is asked for.
    pub fn matches(&self, s: &Selector, node: NodeId) -> bool {
        self.run(&s.parts, node, false).is_ok()
    }

    /// `up` says that the element is not the one that is styled but further up or before.
    fn run(&self, parts: &[Part], node: NodeId, up: bool) -> Result<(), Miss> {
        for (i, part) in parts.iter().enumerate() {
            let Part::Combinator(c) = part else {
                if !self.part(part, node, up) {
                    return Err(Miss::Here);
                }
                continue;
            };
            let rest = &parts[i + 1..];
            let doc = self.doc;
            return match c {
                Combinator::Child => match doc.parent_element(node) {
                    Some(p) => self.run(rest, p, true),
                    // The anchor of :has may be the document itself.
                    None => Err(Miss::Everywhere),
                },
                Combinator::Descendant => {
                    let mut at = doc.parent_element(node);
                    while let Some(a) = at {
                        match self.run(rest, a, true) {
                            Err(Miss::Here) => at = doc.parent_element(a),
                            r => return r,
                        }
                    }
                    Err(Miss::Everywhere)
                }
                Combinator::Next | Combinator::Subsequent => {
                    let deep = if up { depends::DEEP } else { 0 };
                    self.cache.mark(doc.parent(node), depends::BEFORE | deep);
                    let mut at = doc.previous_element(node);
                    while let Some(a) = at {
                        match self.run(rest, a, true) {
                            Err(Miss::Here) if *c == Combinator::Subsequent => at = doc.previous_element(a),
                            r => return r,
                        }
                    }
                    Err(Miss::Here)
                }
            };
        }
        Ok(())
    }

    fn part(&self, part: &Part, node: NodeId, up: bool) -> bool {
        let doc = self.doc;
        let Some(e) = doc.element(node) else { return false };
        let deep = if up { depends::DEEP } else { 0 };
        match part {
            Part::Type(name, lower) => {
                *name == names::ANY || if e.namespace == Namespace::Html { *lower == e.name } else { *name == e.name }
            }
            Part::Id(id) => e.id().is_some_and(|i| i == id),
            Part::Class(c) => e.classes.contains(c),
            Part::Attribute { name, operator, value, ignore_case } => {
                let name = if e.namespace == Namespace::Html { name.1 } else { name.0 };
                e.attribute(name).is_some_and(|v| compare(v, *operator, value, *ignore_case))
            }
            Part::State(bits) => e.state & bits != 0,
            Part::NoState(bits, needed) => e.state & bits == 0 && e.state & needed == *needed,
            Part::Root => doc.parent(node) == Some(Document::ROOT),
            Part::Empty => {
                self.cache.mark(Some(node), depends::EMPTY);
                doc.children(node).all(|c| match &doc.node(c).data {
                    tb_dom::Data::Text(t) => t.is_empty(),
                    tb_dom::Data::Element(_) => false,
                    _ => true,
                })
            }
            Part::Nth(n) => {
                let side = if n.from_end { depends::AFTER } else { depends::BEFORE };
                let both = if n.of.is_some() { depends::AFTER | depends::BEFORE } else { side };
                self.cache.mark(doc.parent(node), both | deep);
                // The most common case needs no counting.
                if (n.a, n.b, n.of_type, n.of.is_none()) == (0, 1, false, true) {
                    let next = if n.from_end { doc.next_element(node) } else { doc.previous_element(node) };
                    return next.is_none();
                }
                let (from_start, count) = match (&n.of, n.of_type) {
                    (None, false) => self.number(node),
                    (None, true) => self.number_among(node, e.name.as_str().as_ptr() as usize, &|c| {
                        doc.element(c).is_some_and(|o| o.name == e.name && o.namespace == e.namespace)
                    }),
                    (Some(l), _) => {
                        if !self.matches_any(l, node) {
                            return false;
                        }
                        self.number_among(node, l.as_ptr() as usize, &|c| self.matches_any(l, c))
                    }
                };
                let i = if n.from_end { count + 1 - from_start } else { from_start } as i32;
                match n.a {
                    0 => i == n.b,
                    a => (i - n.b) % a == 0 && (i - n.b) / a >= 0,
                }
            }
            Part::OnlyChild => {
                self.cache.mark(doc.parent(node), depends::BEFORE | depends::AFTER | deep);
                doc.next_element(node).is_none() && doc.previous_element(node).is_none()
            }
            Part::OnlyOfType => {
                self.cache.mark(doc.parent(node), depends::BEFORE | depends::AFTER | deep);
                let same = |c: &NodeId| *c != node && doc.element(*c).is_some_and(|o| o.name == e.name);
                doc.parent(node).is_none_or(|p| !doc.element_children(p).any(|c| same(&c)))
            }
            Part::Is(l) => l.iter().any(|s| s.pseudo.is_none() && self.run(&s.parts, node, up).is_ok()),
            Part::Not(l) => !l.iter().any(|s| s.pseudo.is_none() && self.run(&s.parts, node, up).is_ok()),
            Part::Has(l) => {
                let key = (l.as_ptr() as usize, node);
                if let Some(v) = self.cache.has.borrow().get(&key) {
                    return *v;
                }
                let v = l.iter().any(|s| self.has(s, node));
                self.cache.has.borrow_mut().insert(key, v);
                v
            }
            Part::Anchor => self.anchor == Some(node),
            Part::Scope => match self.scope {
                Some(s) => s == node,
                None => doc.parent(node) == Some(Document::ROOT),
            },
            Part::Link => matches!(e.name, names::A | names::AREA) && e.has_attribute(names::HREF),
            Part::Disabled => is_disabled(doc, node),
            Part::Enabled => can_be_disabled(e) && !is_disabled(doc, node),
            Part::Required => takes_input(e) && e.has_attribute(names::REQUIRED),
            Part::Optional => takes_input(e) && !e.has_attribute(names::REQUIRED),
            Part::ReadWrite => is_editable(doc, node),
            Part::ReadOnly => !is_editable(doc, node),
            Part::Open => {
                matches!(e.name, names::DETAILS | names::DIALOG | names::SELECT) && e.has_attribute(names::OPEN)
            }
            Part::Lang(l) => {
                let language = doc.language(node).map(|v| v.to_ascii_lowercase()).unwrap_or_default();
                l.iter().any(|w| {
                    let w = w.strip_prefix("*-").unwrap_or(w);
                    compare(&language, Operator::Dash, w, false)
                })
            }
            Part::Dir(rtl) => is_rtl(doc, node) == *rtl,
            Part::Never | Part::Combinator(_) => false,
        }
    }

    /// The number of an element among its siblings, from 1, and their number.
    fn number(&self, node: NodeId) -> (u32, u32) {
        let version = self.doc.version + 1;
        if let Some((v, i, n)) = self.cache.numbers.borrow().get(node.index())
            && *v == version
        {
            return (*i, *n);
        }
        let Some(parent) = self.doc.parent(node) else { return (1, 1) };
        let count = self.doc.element_children(parent).count() as u32;
        let mut numbers = self.cache.numbers.borrow_mut();
        if numbers.len() < self.doc.capacity() {
            numbers.resize(self.doc.capacity(), (0, 0, 0));
        }
        let mut own = (1, 1);
        for (i, c) in self.doc.element_children(parent).enumerate() {
            numbers[c.index()] = (version, i as u32 + 1, count);
            if c == node {
                own = (i as u32 + 1, count);
            }
        }
        own
    }

    fn number_among(&self, node: NodeId, key: usize, fits: &dyn Fn(NodeId) -> bool) -> (u32, u32) {
        if let Some(v) = self.cache.others.borrow().get(&(key, node)) {
            return *v;
        }
        let Some(parent) = self.doc.parent(node) else { return (1, 1) };
        let all: Vec<NodeId> = self.doc.element_children(parent).filter(|c| fits(*c)).collect();
        let mut own = (1, 1);
        let mut others = self.cache.others.borrow_mut();
        for (i, c) in all.iter().enumerate() {
            let v = (i as u32 + 1, all.len() as u32);
            others.insert((key, *c), v);
            if *c == node {
                own = v;
            }
        }
        own
    }

    fn has(&self, s: &Selector, anchor: NodeId) -> bool {
        let m = Matcher { anchor: Some(anchor), ..*self };
        let doc = self.doc;
        let n = s.parts.iter().filter(|p| matches!(p, Part::Combinator(_))).count();
        let first = s.parts.iter().rev().find_map(|p| match p {
            Part::Combinator(c) => Some(*c),
            _ => None,
        });
        let fits = |c: NodeId| m.run(&s.parts, c, true).is_ok();
        match first {
            Some(Combinator::Child) if n == 1 => doc.element_children(anchor).any(fits),
            Some(Combinator::Child | Combinator::Descendant) => doc.descendants(anchor).any(fits),
            _ => {
                let mut next = doc.next_element(anchor);
                while let Some(e) = next {
                    if fits(e) || n > 1 && doc.descendants(e).any(fits) {
                        return true;
                    }
                    if first == Some(Combinator::Next) && n == 1 {
                        return false;
                    }
                    next = doc.next_element(e);
                }
                false
            }
        }
    }
}

fn compare(value: &str, operator: Operator, wanted: &str, ignore_case: bool) -> bool {
    if ignore_case && operator != Operator::Exists {
        return compare(&value.to_ascii_lowercase(), operator, &wanted.to_ascii_lowercase(), false);
    }
    match operator {
        Operator::Exists => true,
        Operator::Equals => value == wanted,
        Operator::Includes => value.split_ascii_whitespace().any(|w| w == wanted),
        Operator::Dash => value.strip_prefix(wanted).is_some_and(|rest| rest.is_empty() || rest.starts_with('-')),
        Operator::Prefix => !wanted.is_empty() && value.starts_with(wanted),
        Operator::Suffix => !wanted.is_empty() && value.ends_with(wanted),
        Operator::Contains => !wanted.is_empty() && value.contains(wanted),
    }
}

fn can_be_disabled(e: &Element) -> bool {
    use names::*;
    e.namespace == Namespace::Html
        && matches!(e.name, BUTTON | INPUT | SELECT | TEXTAREA | OPTGROUP | OPTION | FIELDSET)
}
fn takes_input(e: &Element) -> bool {
    e.namespace == Namespace::Html && matches!(e.name, names::INPUT | names::SELECT | names::TEXTAREA)
}

/// Whether a control is switched off, by itself or by what it is in.
pub fn is_disabled(doc: &Document, node: NodeId) -> bool {
    let Some(e) = doc.element(node).filter(|e| can_be_disabled(e)) else { return false };
    if e.has_attribute(names::DISABLED) {
        return true;
    }
    let mut child = node;
    for a in doc.ancestors(node) {
        let off = |name| doc.is_element(a, name) && doc.has_attribute(a, names::DISABLED);
        if e.name == names::OPTION && off(names::OPTGROUP) {
            return true;
        }
        if off(names::FIELDSET) && e.name != names::OPTION {
            // The first legend stays usable.
            let legend = doc.element_children(a).find(|c| doc.is_element(*c, names::LEGEND));
            if legend != Some(child) {
                return true;
            }
        }
        child = a;
    }
    false
}

fn is_editable(doc: &Document, node: NodeId) -> bool {
    let Some(e) = doc.element(node) else { return false };
    if e.is_html(names::TEXTAREA) || e.is_html(names::INPUT) {
        let kind = e.attribute(names::TYPE).map(|t| t.to_ascii_lowercase()).unwrap_or_default();
        let fixed = ["checkbox", "radio", "button", "submit", "reset", "range", "color", "file", "hidden", "image"];
        return !fixed.contains(&&*kind) && !e.has_attribute(names::READONLY) && !is_disabled(doc, node);
    }
    is_content_editable(doc, node)
}

/// Whether the user can change the text in an element that is not a form field.
pub fn is_content_editable(doc: &Document, node: NodeId) -> bool {
    std::iter::once(node)
        .chain(doc.ancestors(node))
        .find_map(|n| doc.attribute(n, names::CONTENTEDITABLE).map(|v| !v.eq_ignore_ascii_case("false")))
        .unwrap_or(false)
}

/// The direction of the text in an element as given by the `dir` attributes.
pub fn is_rtl(doc: &Document, node: NodeId) -> bool {
    for n in std::iter::once(node).chain(doc.ancestors(node)) {
        let Some(e) = doc.element(n) else { continue };
        let Some(dir) = e.attribute(names::DIR) else {
            // Isolates find out by themselves.
            if e.is_html(names::BDI) {
                return first_is_rtl(doc, n);
            }
            continue;
        };
        match &*dir.to_ascii_lowercase() {
            "rtl" => return true,
            "ltr" => return false,
            "auto" => return first_is_rtl(doc, n),
            _ => {}
        }
    }
    false
}

/// Whether the first letter with a direction is from right to left.
pub fn first_is_rtl(doc: &Document, node: NodeId) -> bool {
    if let Some(e) = doc.element(node).filter(|e| takes_input(e))
        && let Some(v) = e.attribute(names::VALUE)
    {
        return tb_unicode::first_strong(v) == Some(1);
    }
    let mut at = doc.node(node).first_child;
    while let Some(n) = at {
        if let Some(level) = doc.node(n).text().and_then(tb_unicode::first_strong) {
            return level == 1;
        }
        let skip = doc.element(n).is_some_and(|e| {
            matches!(e.name, names::BDI | names::SCRIPT | names::STYLE | names::TEXTAREA) || e.has_attribute(names::DIR)
        });
        at = if skip { doc.next_skipping(node, n) } else { doc.next_in(node, n) };
    }
    false
}

/// The elements in `top` that match, in the order of the document.
pub fn select(doc: &Document, l: &List, top: NodeId, only_first: bool) -> Vec<NodeId> {
    // A single id is looked up.
    if let [s] = &l[..]
        && let [Part::Id(id)] = &s.parts[..]
        && s.pseudo.is_none()
        && only_first
        && doc.node(top).connected
    {
        let found = doc.by_id(id).filter(|n| *n != top && doc.contains(top, *n));
        return found.into_iter().collect();
    }
    let cache = Cache::default();
    let scope = doc.element(top).is_some().then_some(top);
    let m = Matcher::new(doc, &cache, scope);
    let found = doc.descendants(top).filter(|n| doc.element(*n).is_some() && m.matches_any(l, *n));
    if only_first { found.take(1).collect() } else { found.collect() }
}

/// Whether the element matches one of the selectors.
pub fn matches(doc: &Document, l: &List, node: NodeId, scope: Option<NodeId>) -> bool {
    let cache = Cache::default();
    Matcher::new(doc, &cache, scope).matches_any(l, node)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(doc: &Document, s: &str) -> String {
        let l = match parse_text(s) {
            Ok(l) => l,
            Err(e) => return format!("error: {e}"),
        };
        let ids: Vec<&str> = select(doc, &l, Document::ROOT, false)
            .iter()
            .map(|n| doc.element(*n).unwrap().id().map_or("?", |i| i))
            .collect();
        ids.join(" ")
    }

    #[test]
    fn selecting() {
        let (doc, messages) = tb_dom::html::parse(
            "<!DOCTYPE html><html id=html lang=en-GB><head id=head><title id=t>x</title></head><body id=body>\
             <ul id=u class='a b'><li id=l1><li id=l2 class=x>2<li id=l3>3<p id=p>p</p><li id=l4 class=x>4</ul>\
             <form id=f><fieldset id=fs disabled><input id=i1 required type=TEXT></fieldset><input id=i2 readonly>\
             <a id=k href=x data-n='one two'>k</a></form><svg id=s><linearGradient id=g /></svg></body></html>",
        );
        assert!(messages.is_empty(), "{messages:?}");
        for (selector, want) in [
            ("li", "l1 l2 l3 l4"),
            ("LI.x", "l2 l4"),
            ("ul > li:first-child", "l1"),
            ("li:nth-child(odd)", "l1 l3"),
            ("li:nth-child(2n of .x)", "l4"),
            ("li:nth-last-child(-n + 2)", "l3 l4"),
            ("li:nth-child(n+2):nth-child(-n+3)", "l2 l3"),
            ("li:empty", "l1"),
            ("li + li.x", "l2 l4"),
            ("li ~ .x", "l2 l4"),
            ("#l1 ~ li:not(.x)", "l3"),
            (".a.b p, #i2", "p i2"),
            ("html body ul p", "p"),
            ("ul:has(> li > p) > .x", "l2 l4"),
            ("li:has(+ .x)", "l1 l3"),
            ("li:has(~ li p)", "l1 l2"),
            ("body:has(#g) > ul", "u"),
            ("[data-n~=two]", "k"),
            ("[data-n^='one'][href]", "k"),
            ("[type=text]", "i1"),
            ("[type='text' s]", ""),
            (":disabled", "fs i1"),
            ("input:enabled", "i2"),
            ("input:required, :link", "i1 k"),
            (":read-write", ""),
            ("lineargradient", ""),
            ("linearGradient", "g"),
            (":root", "html"),
            (":is(ul, form) > :where(li, a)", "l1 l2 l3 l4 k"),
            (":lang(en) > head", "head"),
            ("li:not(:first-child, :last-child)", "l2 l3"),
            ("li:only-of-type, p:only-child", "p"),
            ("*|ul", "u"),
            ("li::before", ""),
            ("li:foo", "error: the pseudo-class :foo is not supported"),
            ("li,", "error: a selector is missing"),
            ("> li", "error: a selector cannot begin with a combinator"),
            (":is(li:foo, p)", "p"),
        ] {
            assert_eq!(found(&doc, selector), want, "{selector}");
        }
        let ul = doc.by_id("u").unwrap();
        let scoped = select(&doc, &parse_text(":scope > .x").unwrap(), ul, true);
        assert_eq!(scoped, [doc.by_id("l2").unwrap()]);
    }

    #[test]
    fn specificity_and_text() {
        for (s, a, b, c) in [
            ("a", 0, 0, 1),
            ("#a .b[c]:hover p::before", 1, 3, 2),
            (":is(#a, p) :where(#b)", 1, 0, 0),
            (":not(.a, p):nth-child(2 of #x)", 1, 2, 0),
        ] {
            let l = parse_text(s).unwrap();
            assert_eq!(l[0].specificity, a * ID + b * CLASS + c, "{s}");
        }
        for s in [
            "ul > li:first-child, a.b#c[d=\"e\"]::before",
            "a + b ~ c:not(.x, .y):nth-child(2n+1 of .z)",
            "a:has(> b, + c):hover",
            "input::slider-thumb:hover",
        ] {
            let mut out = String::new();
            write_list(&parse_text(s).unwrap(), &mut out);
            assert_eq!(out, s);
        }
    }

    #[test]
    fn nesting() {
        let nested = |parent: &str, s: &str| {
            let outer = parse_text(parent).unwrap();
            let mut out = String::new();
            match parse_nested(&mut Parser::new(s), Some(&outer)) {
                Ok(l) => write_list(&l, &mut out),
                Err(e) => out = e,
            }
            out
        };
        assert_eq!(nested(".a", ".b"), ".a .b");
        assert_eq!(nested(".a", "&:hover, > p"), ".a:hover, .a > p");
        assert_eq!(nested("p .a", "&.b"), "p .a.b");
        assert_eq!(nested(".a", ".c & + &"), ".c .a + .a");
        assert_eq!(nested(".a, .b", "&:hover"), ":is(.a, .b):hover");
        assert_eq!(nested("div .a", "p &"), "p :is(div .a)");
        assert_eq!(nested(".a", ":not(&) b"), ":not(:is(.a)) b");
        assert_eq!(nested(".a", "a:is(b, &)"), "a:is(b, :is(.a))");
    }
}
