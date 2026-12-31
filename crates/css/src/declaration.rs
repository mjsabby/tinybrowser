//! Declarations: properties with the values given to them, in rules and `style`
//! attributes.

use crate::properties::{Property, Value, is_ignored};
use crate::shorthand::{self, Shorthand};
use crate::tokens::{Parser, Token, write_ident};
use crate::vars::needs_substitution;
use std::rc::Rc;
use tb_dom::Atom;

/// Words that every property accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wide {
    Initial,
    Inherit,
    Unset,
    Revert,
    RevertLayer,
}

impl Wide {
    const NAMES: [(&'static str, Wide); 5] = [
        ("initial", Wide::Initial),
        ("inherit", Wide::Inherit),
        ("unset", Wide::Unset),
        ("revert", Wide::Revert),
        ("revert-layer", Wide::RevertLayer),
    ];
    fn parse(mut p: Parser) -> Option<Wide> {
        let w = Self::NAMES.iter().find(|n| p.word(n.0))?.1;
        p.done(w)
    }
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize].0
    }
}

pub fn is_wide_keyword(p: Parser) -> bool {
    Wide::parse(p).is_some()
}

/// The text of a value that can only be read when the variables in it are known.
#[derive(Debug, PartialEq)]
pub struct Pending {
    pub text: Rc<str>,
    /// Set if the text is that of a shorthand.
    pub shorthand: Option<&'static str>,
    /// Where relative addresses start.
    pub base: Option<Rc<str>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Specified {
    Value(Value),
    Wide(Wide),
    Pending(Rc<Pending>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    pub property: Property,
    pub value: Specified,
    pub important: bool,
    /// Left stands for the start of the line and right for its end.
    pub relative: bool,
}

/// A custom property.
#[derive(Clone, Debug, PartialEq)]
pub struct Custom {
    pub name: Atom,
    pub value: CustomValue,
    pub important: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CustomValue {
    /// The text and whether it needs substitution itself.
    Text(Rc<str>, bool),
    Wide(Wide),
}

/// The declarations in one pair of braces.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub declarations: Vec<Declaration>,
    pub custom: Vec<Custom>,
}

/// Completes addresses relative to the style sheet.
pub type Join<'a> = &'a dyn Fn(&str) -> String;

/// What a name in a declaration is.
enum Target {
    Property(Property, bool),
    Shorthand(&'static Shorthand),
    All,
    Custom(Atom),
}

impl Target {
    fn find(name: &str) -> Option<Target> {
        if name.starts_with("--") {
            return Some(Target::Custom(Atom::new(name)));
        }
        let lower = name.to_ascii_lowercase();
        if lower == "all" {
            return Some(Target::All);
        }
        if let Some((p, relative)) = Property::from_name(&lower) {
            return Some(Target::Property(p, relative));
        }
        Shorthand::from_name(&lower).map(Target::Shorthand)
    }
}

/// What `all` does not touch.
fn is_exempt(p: Property) -> bool {
    matches!(p, Property::Direction | Property::UnicodeBidi)
}

impl Block {
    /// Reads declarations up to the end, handing on what is wrong with its position.
    pub fn parse(p: &mut Parser, base: Option<&Rc<str>>, join: Join, report: &mut dyn FnMut(usize, String)) -> Block {
        let mut block = Block::default();
        while p.peek() != Token::End {
            if p.accept(&Token::Semicolon) {
                continue;
            }
            let mut one = p.until(|t| *t == Token::Semicolon);
            block.parse_one(&mut one, base, join, report);
        }
        block
    }

    /// Reads the `style` attribute of an element.
    pub fn parse_attribute(text: &str, join: Join, report: &mut dyn FnMut(usize, String)) -> Block {
        Block::parse(&mut Parser::new(text), None, join, report)
    }

    /// Reads one declaration.
    pub fn parse_one(
        &mut self,
        p: &mut Parser,
        base: Option<&Rc<str>>,
        join: Join,
        report: &mut dyn FnMut(usize, String),
    ) {
        p.space();
        let at = p.position();
        let Some(name) = p.ident() else {
            return report(at, "expected a property".into());
        };
        if !p.accept(&Token::Colon) {
            return report(at, format!("expected “:” after “{name}”"));
        }
        p.space();
        let (value, important) = split_important(*p);
        if let Err(message) = self.declare(&name, value, important, base, join) {
            report(at, message);
        }
    }

    /// Adds a declaration from its parts.
    fn declare(
        &mut self,
        name: &str,
        value: Parser,
        important: bool,
        base: Option<&Rc<str>>,
        join: Join,
    ) -> Result<(), String> {
        let Some(target) = Target::find(name) else {
            let lower = name.to_ascii_lowercase();
            if is_ignored(&lower) || ["-moz-", "-ms-", "-o-", "-khtml-"].iter().any(|v| lower.starts_with(v)) {
                return Ok(());
            }
            return Err(format!("the property “{name}” is not supported"));
        };
        let text = value.rest().trim();
        if let Target::Custom(name) = target {
            let value = match Wide::parse(value) {
                Some(w) => CustomValue::Wide(w),
                None => CustomValue::Text(text.into(), needs_substitution(value)),
            };
            self.custom.retain(|c| c.name != name || (c.important && !important));
            if !self.custom.iter().any(|c| c.name == name) {
                self.custom.push(Custom { name, value, important });
            }
            return Ok(());
        }
        let (all, relative): (&[Property], bool) = match &target {
            Target::Property(p, relative) => (std::slice::from_ref(p), *relative),
            Target::Shorthand(s) => (s.longhands, s.relative),
            _ => (Property::ALL, false),
        };
        let mut put = |property: Property, value: Specified| {
            self.set(Declaration { property, value, important, relative });
        };
        let wide = Wide::parse(value);
        if wide.is_some() || needs_substitution(value) {
            let shorthand = match &target {
                Target::Shorthand(s) => Some(s.name),
                _ => None,
            };
            let specified = match wide {
                Some(w) => Specified::Wide(w),
                None => Specified::Pending(Rc::new(Pending { text: text.into(), shorthand, base: base.cloned() })),
            };
            for p in all.iter().filter(|p| !matches!(target, Target::All) || !is_exempt(**p)) {
                put(*p, specified.clone());
            }
            return Ok(());
        }
        let wrong = || {
            if text.is_empty() {
                return format!("“{name}” has no value");
            }
            format!("“{text}” is not a valid value for “{name}”")
        };
        let mut p = value;
        match target {
            Target::Property(q, _) => {
                let mut v = q.parse(&mut p).filter(|_| p.at_end()).ok_or_else(wrong)?;
                v.complete_urls(join);
                put(q, Specified::Value(v));
            }
            Target::Shorthand(s) => {
                for mut v in s.parse(&mut p).ok_or_else(wrong)? {
                    v.complete_urls(join);
                    put(v.property(), Specified::Value(v));
                }
            }
            _ => return Err(wrong()),
        }
        Ok(())
    }

    /// Puts a declaration at the end and removes an earlier one of the same property.
    fn set(&mut self, d: Declaration) {
        if let Some(i) = self.declarations.iter().position(|o| o.property == d.property && o.relative == d.relative) {
            if self.declarations[i].important && !d.important {
                return;
            }
            self.declarations.remove(i);
        }
        self.declarations.push(d);
    }

    // ---- access from scripts ---------------------------------------------------------

    pub fn is_empty(&self) -> bool {
        self.declarations.is_empty() && self.custom.is_empty()
    }

    fn text_of(&self, p: Property, relative: bool) -> Option<(String, bool)> {
        let d = self.declarations.iter().rev().find(|d| d.property == p && d.relative == relative)?;
        Some((d.text(), d.important))
    }

    /// The text of a property and whether it is important.
    pub fn get(&self, name: &str) -> Option<(String, bool)> {
        match Target::find(name)? {
            Target::Custom(n) => {
                let c = self.custom.iter().find(|c| c.name == n)?;
                Some((c.text().into(), c.important))
            }
            Target::Property(p, relative) => self.text_of(p, relative).or_else(|| self.text_of(p, false)),
            Target::Shorthand(s) => self.get_shorthand(s),
            Target::All => None,
        }
    }

    fn get_shorthand(&self, s: &'static Shorthand) -> Option<(String, bool)> {
        let all: Vec<&Declaration> = s
            .longhands
            .iter()
            .map(|p| self.declarations.iter().rev().find(|d| d.property == *p && d.relative == s.relative))
            .collect::<Option<_>>()?;
        let important = all[0].important;
        if all.iter().any(|d| d.important != important) {
            return None;
        }
        // All the same word, or the same text with variables.
        match &all[0].value {
            Specified::Wide(w) => {
                return all.iter().all(|d| d.value == Specified::Wide(*w)).then(|| (w.name().into(), important));
            }
            Specified::Pending(p) if p.shorthand == Some(s.name) => {
                let same = |d: &&Declaration| matches!(&d.value, Specified::Pending(o) if Rc::ptr_eq(o, p));
                return all.iter().all(same).then(|| (p.text.to_string(), important));
            }
            _ => {}
        }
        if all.iter().any(|d| !matches!(d.value, Specified::Value(_))) {
            return None;
        }
        let text = shorthand::write(s, &|p| all.iter().find(|d| d.property == p).map(|d| d.text()))?;
        Some((text, important))
    }

    /// Sets a property from scripts. An empty text removes it. Returns whether anything
    /// changed.
    pub fn set_text(&mut self, name: &str, text: &str, important: bool, join: Join) -> bool {
        let before = self.clone();
        if text.trim().is_empty() {
            self.remove(name);
        } else {
            let p = Parser::new(text);
            // The word is only allowed as an argument of its own here.
            if split_important(p).1 {
                return false;
            }
            if important {
                self.remove(name);
            }
            // Scripts replace what is important.
            let mut other = Block::default();
            if other.declare(name, p, important, None, join).is_err() {
                *self = before;
                return false;
            }
            for d in other.declarations {
                match self.declarations.iter_mut().find(|o| o.property == d.property && o.relative == d.relative) {
                    Some(o) => *o = d,
                    None => self.declarations.push(d),
                }
            }
            for c in other.custom {
                match self.custom.iter_mut().find(|o| o.name == c.name) {
                    Some(o) => *o = c,
                    None => self.custom.push(c),
                }
            }
        }
        *self != before
    }

    pub fn remove(&mut self, name: &str) {
        match Target::find(name) {
            Some(Target::Custom(n)) => self.custom.retain(|c| c.name != n),
            Some(Target::Property(p, relative)) => {
                self.declarations.retain(|d| d.property != p || d.relative != relative);
            }
            Some(Target::Shorthand(s)) => {
                self.declarations.retain(|d| !s.longhands.contains(&d.property) || d.relative != s.relative);
            }
            Some(Target::All) => self.declarations.retain(|d| is_exempt(d.property)),
            None => {}
        }
    }

    /// The names in order, as scripts see them.
    pub fn names(&self) -> Vec<&'static str> {
        let own = self.declarations.iter().map(|d| d.property.name());
        own.chain(self.custom.iter().map(|c| c.name.as_str())).collect()
    }

    /// All declarations as text, with shorthands where possible.
    pub fn write(&self) -> String {
        const PREFERRED: &[&str] = &[
            "margin",
            "padding",
            "inset",
            "border",
            "border-width",
            "border-style",
            "border-color",
            "border-top",
            "border-right",
            "border-bottom",
            "border-left",
            "border-radius",
            "font",
            "background",
            "flex",
            "flex-flow",
            "gap",
            "overflow",
            "outline",
            "text-decoration",
            "list-style",
            "transition",
            "animation",
            "grid-area",
            "grid-row",
            "grid-column",
            "grid",
            "grid-template",
            "place-content",
            "place-items",
            "place-self",
            "white-space",
            "text-wrap",
            "container",
            "mask",
            "font-variant",
            "font-synthesis",
            "scroll-margin",
            "scroll-padding",
            "overscroll-behavior",
            "background-position",
            "mask-position",
            "margin-inline",
            "margin-block",
            "padding-inline",
            "padding-block",
            "inset-inline",
            "inset-block",
        ];
        let mut out = String::new();
        let mut done: Vec<Property> = Vec::new();
        let mut put = |name: &str, (text, important): (String, bool)| {
            out.push_str(if out.is_empty() { "" } else { " " });
            if name.starts_with("--") {
                write_ident(name, &mut out)
            } else {
                out.push_str(name)
            }
            out.push_str(": ");
            out.push_str(&text);
            out.push_str(if important { " !important;" } else { ";" });
        };
        for d in &self.declarations {
            if done.contains(&d.property) {
                continue;
            }
            let shorthands = PREFERRED.iter().filter_map(|n| Shorthand::from_name(n));
            let fitting = shorthands
                .filter(|s| s.longhands.contains(&d.property) && s.relative == d.relative)
                .find_map(|s| self.get_shorthand(s).map(|t| (s, t)));
            match fitting {
                Some((s, text)) => {
                    done.extend(s.longhands);
                    put(s.name, text);
                }
                None => put(d.name(), (d.text(), d.important)),
            }
        }
        for c in &self.custom {
            put(c.name.as_str(), (c.text().into(), c.important));
        }
        out
    }
}

impl Declaration {
    pub fn text(&self) -> String {
        match &self.value {
            Specified::Value(v) => {
                let mut s = String::new();
                v.write(&mut s);
                s
            }
            Specified::Wide(w) => w.name().into(),
            // Longhands of a shorthand with variables have no text of their own.
            Specified::Pending(p) if p.shorthand.is_some() => String::new(),
            Specified::Pending(p) => p.text.to_string(),
        }
    }
    fn name(&self) -> &'static str {
        if self.relative {
            return logical_name(self.property);
        }
        self.property.name()
    }
}

fn logical_name(p: Property) -> &'static str {
    use Property::*;
    match p {
        Left => "inset-inline-start",
        Right => "inset-inline-end",
        MarginLeft => "margin-inline-start",
        MarginRight => "margin-inline-end",
        PaddingLeft => "padding-inline-start",
        PaddingRight => "padding-inline-end",
        BorderLeftWidth => "border-inline-start-width",
        BorderRightWidth => "border-inline-end-width",
        BorderLeftStyle => "border-inline-start-style",
        BorderRightStyle => "border-inline-end-style",
        BorderLeftColor => "border-inline-start-color",
        BorderRightColor => "border-inline-end-color",
        BorderTopLeftRadius => "border-start-start-radius",
        BorderTopRightRadius => "border-start-end-radius",
        BorderBottomLeftRadius => "border-end-start-radius",
        BorderBottomRightRadius => "border-end-end-radius",
        ScrollMarginLeft => "scroll-margin-inline-start",
        ScrollMarginRight => "scroll-margin-inline-end",
        ScrollPaddingLeft => "scroll-padding-inline-start",
        ScrollPaddingRight => "scroll-padding-inline-end",
        p => p.name(),
    }
}

impl Custom {
    pub fn text(&self) -> &str {
        match &self.value {
            CustomValue::Text(t, _) => t,
            CustomValue::Wide(w) => w.name(),
        }
    }
}

/// Takes `!important` off the end.
fn split_important(p: Parser) -> (Parser, bool) {
    let mut q = p;
    let value = q.until(|t| *t == Token::Delim('!'));
    let mut rest = q;
    if rest.accept(&Token::Delim('!')) && rest.word("important") && rest.at_end() { (value, true) } else { (p, false) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(s: &str) -> (Block, Vec<String>) {
        let mut messages = Vec::new();
        let b = Block::parse_attribute(s, &|u| format!("base/{u}"), &mut |at, m| messages.push(format!("{at}: {m}")));
        (b, messages)
    }

    #[test]
    fn reading_and_writing() {
        for (s, want) in [
            ("color:red;width : 10px", "color: rgb(255, 0, 0); width: 10px;"),
            ("margin: 1px 2px; margin-left: 3px", "margin: 1px 2px 1px 3px;"),
            ("margin: 1px !important; margin: 2px", "margin: 1px !important;"),
            ("margin: var(--x) 2px", "margin: var(--x) 2px;"),
            ("--a: b  c ; --a:{d}", "--a: {d};"),
            ("border: 1px solid", "border: 1px solid currentcolor;"),
            (
                "background: url(a.png)",
                "background: rgba(0, 0, 0, 0) url(\"base/a.png\") repeat scroll 0% 0% / auto padding-box border-box;",
            ),
            ("padding: inherit", "padding: inherit;"),
            ("margin-inline: 1px 2px", "margin-inline: 1px 2px;"),
        ] {
            let (b, messages) = block(s);
            assert!(messages.is_empty(), "{messages:?}");
            assert_eq!(b.write(), want);
        }
        let (b, messages) = block("colr: red; color: redd; zoom; width: 1px; ; -moz-x: y; height:");
        assert_eq!(b.write(), "width: 1px;");
        assert_eq!(
            messages,
            [
                "0: the property “colr” is not supported",
                "11: “redd” is not a valid value for “color”",
                "24: expected “:” after “zoom”",
                "55: “height” has no value"
            ]
        );
    }

    #[test]
    fn scripts() {
        let (mut b, _) = block("color: red; margin: 1px");
        let same = |u: &str| u.to_string();
        assert!(b.set_text("width", "5px", false, &same) && !b.set_text("width", "5px", false, &same));
        assert!(!b.set_text("width", "red", false, &same) && !b.set_text("width", "6px !important", false, &same));
        assert_eq!(b.get("margin"), Some(("1px".into(), false)));
        assert_eq!(b.get("margin-top"), Some(("1px".into(), false)));
        assert!(b.set_text("margin-top", "", false, &same));
        assert_eq!(b.get("margin"), None);
        assert!(b.set_text("--x", "1", false, &same));
        assert_eq!(b.get("--x"), Some(("1".into(), false)));
        assert_eq!(b.names(), ["color", "margin-right", "margin-bottom", "margin-left", "width", "--x"]);
        let (b, _) = block("all: unset; color: red");
        assert_eq!(b.declarations.len(), Property::COUNT - 2);
    }
}
