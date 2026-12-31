//! Custom properties and the functions that insert them and other texts into values.

use crate::tokens::{Parser, Token};
use std::rc::Rc;
use tb_dom::Atom;

/// The custom properties of an element. Those of its ancestors are shared.
#[derive(Clone, Debug, Default)]
pub struct Vars {
    /// Sorted by name. `None` hides one of an ancestor.
    own: Vec<(Atom, Option<Rc<str>>)>,
    parent: Option<Rc<Vars>>,
    depth: u32,
}

impl PartialEq for Vars {
    fn eq(&self, o: &Vars) -> bool {
        let same_parent = match (&self.parent, &o.parent) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b) || a == b,
            (None, None) => true,
            _ => false,
        };
        self.own == o.own && same_parent
    }
}

impl Vars {
    pub fn get(&self, name: Atom) -> Option<&Rc<str>> {
        let mut v = self;
        loop {
            if let Ok(i) = v.own.binary_search_by_key(&name, |e| e.0) {
                return v.own[i].1.as_ref();
            }
            v = v.parent.as_ref()?;
        }
    }

    /// Those of a child with some of its own.
    pub fn with(parent: &Rc<Vars>, mut own: Vec<(Atom, Option<Rc<str>>)>) -> Rc<Vars> {
        own.retain(|(n, v)| parent.get(*n) != v.as_ref());
        if own.is_empty() {
            return parent.clone();
        }
        own.sort_by_key(|e| e.0);
        if parent.depth < 8 {
            return Rc::new(Vars { own, parent: Some(parent.clone()), depth: parent.depth + 1 });
        }
        // Long chains are copied into one list.
        let mut all: Vec<(Atom, Option<Rc<str>>)> = parent.all().into_iter().map(|(n, v)| (n, Some(v))).collect();
        for (name, value) in own {
            match all.binary_search_by_key(&name, |e| e.0) {
                Ok(i) => all[i].1 = value,
                Err(i) => all.insert(i, (name, value)),
            }
        }
        all.retain(|e| e.1.is_some());
        Rc::new(Vars { own: all, parent: None, depth: 0 })
    }

    /// All of them, sorted.
    pub fn all(&self) -> Vec<(Atom, Rc<str>)> {
        let mut out: Vec<(Atom, Option<Rc<str>>)> = Vec::new();
        let mut v = Some(self);
        while let Some(at) = v {
            for (n, value) in &at.own {
                if let Err(i) = out.binary_search_by_key(n, |e| e.0) {
                    out.insert(i, (*n, value.clone()));
                }
            }
            v = at.parent.as_deref();
        }
        out.into_iter().filter_map(|(n, v)| Some((n, v?))).collect()
    }
}

/// Whether a value has to be completed before it can be read.
pub fn needs_substitution(p: Parser) -> bool {
    let text = p.rest();
    if !text.contains('(') || !["var(", "env(", "attr("].iter().any(|f| contains_ignoring_case(text, f)) {
        return false;
    }
    let mut p = p;
    loop {
        match p.next_raw() {
            Token::Function(f) if is_substitution(&f) => return true,
            Token::End => return false,
            _ => {}
        }
    }
}

fn contains_ignoring_case(s: &str, what: &str) -> bool {
    s.as_bytes().windows(what.len()).any(|w| w.eq_ignore_ascii_case(what.as_bytes()))
}
fn is_substitution(name: &str) -> bool {
    ["var", "env", "attr"].iter().any(|f| name.eq_ignore_ascii_case(f))
}

/// Where the inserted texts come from.
pub struct Sources<'a> {
    pub var: &'a mut dyn FnMut(Atom) -> Option<Rc<str>>,
    /// Attributes of the element.
    pub attribute: &'a dyn Fn(&str) -> Option<Rc<str>>,
    /// Values of the surroundings, such as `safe-area-inset-top`.
    pub env: &'a dyn Fn(&str) -> Option<String>,
}

const LIMIT: usize = 1 << 20;

/// Inserts variables and attributes. `None` if one is missing and has no replacement.
pub fn substitute(text: &str, sources: &mut Sources) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    substitute_into(Parser::new(text), sources, &mut out, 0).then_some(out)
}

fn push(out: &mut String, text: &str) {
    // Keeps what was separate from growing together.
    let joins = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '%' | '#' | '.' | '@' | '\\') || c > '\u{7f}';
    if out.chars().last().is_some_and(joins) && text.chars().next().is_some_and(|c| joins(c) || c == '(') {
        out.push_str("/**/");
    }
    out.push_str(text);
}

fn substitute_into(mut p: Parser, sources: &mut Sources, out: &mut String, depth: u32) -> bool {
    if depth > 32 {
        return false;
    }
    loop {
        let start = p.position();
        match p.next_raw() {
            Token::End => return out.len() < LIMIT,
            Token::Function(name) if is_substitution(&name) => {
                let mut inner = p.block();
                let found = if name.eq_ignore_ascii_case("var") {
                    let Some(var) = inner.ident().filter(|n| n.starts_with("--")) else { return false };
                    (sources.var)(Atom::new(&var)).map(|v| v.to_string())
                } else if name.eq_ignore_ascii_case("env") {
                    let Some(n) = inner.ident() else { return false };
                    (sources.env)(&n)
                } else {
                    let Some(value) = attribute(&mut inner, sources) else { return false };
                    value
                };
                match found {
                    Some(v) => push(out, v.trim()),
                    None => {
                        if !inner.comma() {
                            return false;
                        }
                        let mut fallback = String::new();
                        if !substitute_into(inner, sources, &mut fallback, depth + 1) {
                            return false;
                        }
                        push(out, fallback.trim());
                    }
                }
            }
            Token::Function(_) => {
                push(out, p.since(start));
                let inner = p.block();
                if !substitute_into(inner, sources, out, depth + 1) {
                    return false;
                }
                out.push(')');
            }
            _ => push(out, p.since(start)),
        }
        if out.len() > LIMIT {
            return false;
        }
    }
}

/// The value of `attr(name type)`: the outer `None` for a mistake.
fn attribute(p: &mut Parser, sources: &Sources) -> Option<Option<String>> {
    let name = p.ident()?;
    let value = (sources.attribute)(&name);
    let as_string = |v: Rc<str>| {
        let mut s = String::new();
        crate::tokens::write_string(&v, &mut s);
        s
    };
    if let Some(mut syntax) = p.function("type") {
        let types = syntax.rest().trim().to_string();
        syntax.skip();
        let fits = |v: &Rc<str>| crate::custom::Syntax::parse(&types).is_some_and(|s| s.accepts(v));
        return Some(value.filter(fits).map(|v| v.to_string()));
    }
    if p.word("raw-string") {
        return Some(value.map(as_string));
    }
    // A unit for a plain number.
    if p.peek() == Token::Delim('%') {
        p.next();
        return Some(value.filter(|v| v.trim().parse::<f32>().is_ok()).map(|v| format!("{}%", v.trim())));
    }
    if let Some(unit) = p.ident() {
        return Some(value.filter(|v| v.trim().parse::<f32>().is_ok()).map(|v| format!("{}{unit}", v.trim())));
    }
    // Without a type there is always a text.
    if value.is_none() && p.at_end() {
        return Some(Some("\"\"".into()));
    }
    Some(value.map(as_string))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insertion() {
        let run = |s: &str| {
            let mut sources = Sources {
                var: &mut |n| match n.as_str() {
                    "--a" => Some("10px".into()),
                    "--b" => Some(" a, b ".into()),
                    "--n" => Some("5".into()),
                    _ => None,
                },
                attribute: &|n| (n == "data-w").then(|| "42".into()),
                env: &|n| (n == "x").then(|| "1px".into()),
            };
            substitute(s, &mut sources).unwrap_or("missing".into())
        };
        assert_eq!(run("var(--a) solid"), "10px solid");
        assert_eq!(run("calc(var(--a) * 2)"), "calc(10px * 2)");
        assert_eq!(run("var(--n)px"), "5/**/px");
        assert_eq!(run("f(var(--b))"), "f(a, b)");
        assert_eq!(run("var(--c, var(--a))"), "10px");
        assert_eq!(run("var(--c,)"), "");
        assert_eq!(run("var(--c)"), "missing");
        assert_eq!(run("env(x) env(y, 2px)"), "1px 2px");
        assert_eq!(run("attr(data-w px) attr(data-w) attr(data-w type(<number>)) attr(q, 'z')"), "42px \"42\" 42 'z'");
        assert_eq!(run("'var(--a)'"), "'var(--a)'");
        assert!(needs_substitution(Parser::new("a VAR(--x)")) && !needs_substitution(Parser::new("'var(--x)'")));
    }

    #[test]
    fn inheritance() {
        let names = ["--x", "--y", "--z"].map(Atom::new);
        let v = |s: &str| Some(Rc::<str>::from(s));
        let root = Vars::with(&Rc::default(), vec![(names[0], v("1")), (names[1], v("2"))]);
        let same = Vars::with(&root, vec![(names[0], v("1"))]);
        assert!(Rc::ptr_eq(&root, &same));
        let mut child = Vars::with(&root, vec![(names[1], None), (names[2], v("3"))]);
        assert_eq!((child.get(names[0]), child.get(names[1])), (v("1").as_ref(), None));
        for i in 0..30 {
            child = Vars::with(&child, vec![(names[2], v(&i.to_string()))]);
        }
        assert_eq!(child.all(), [(names[0], "1".into()), (names[2], "29".into())]);
    }
}
