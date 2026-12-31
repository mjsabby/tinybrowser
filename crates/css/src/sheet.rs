//! Style sheets and their rules.

use crate::condition::{ContainerQuery, Media, supports, syntax};
use crate::custom::{Registration, Syntax};
use crate::declaration::{Block, Join};
use crate::length;
use crate::selector::{self, List};
use crate::tokens::{Parser, Token};
use crate::types::{Css, paint::Image, text::FontStretch, text::FontWeight};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use tb_dom::Atom;

/// A mistake in a style sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub text: String,
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Default)]
pub struct Sheet {
    pub rules: RefCell<Vec<Rule>>,
    /// The address of the sheet or of the document it is in.
    pub base: Rc<str>,
    pub media: RefCell<Media>,
    pub disabled: Cell<bool>,
    pub messages: Vec<Message>,
    /// Goes up when scripts change the rules.
    pub version: Cell<u32>,
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub kind: RuleKind,
    pub text: Rc<str>,
    /// Tells rules apart, also after others have been added or removed.
    pub id: u64,
}

impl Rule {
    fn new(kind: RuleKind, text: Rc<str>) -> Rule {
        thread_local!(static NEXT: Cell<u64> = const { Cell::new(1) });
        Rule { kind, text, id: NEXT.replace(NEXT.get() + 1) }
    }

    /// The rules inside.
    pub fn rules(&self) -> &[Rule] {
        use RuleKind::*;
        match &self.kind {
            Style { rules: r, .. } | Media(_, r) | Supports(_, r) | Container(_, r) => r,
            Layer(_, r) | Scope(_, r) | StartingStyle(r) => r,
            _ => &[],
        }
    }

    pub fn rules_mut(&mut self) -> Option<&mut Vec<Rule>> {
        use RuleKind::*;
        match &mut self.kind {
            Style { rules: r, .. } | Media(_, r) | Supports(_, r) | Container(_, r) => Some(r),
            Layer(_, r) | Scope(_, r) | StartingStyle(r) => Some(r),
            _ => None,
        }
    }

    /// The rule as it is now.
    pub fn write(&self, out: &mut String) {
        let RuleKind::Style { selectors, block, rules } = &self.kind else {
            if self.rules().is_empty() {
                out.push_str(&self.text);
                return;
            }
            // What is before the rules has not been changed.
            out.push_str(self.text.split('{').next().unwrap_or("").trim_end());
            out.push_str(" {");
            for r in self.rules() {
                out.push_str("\n  ");
                r.write(out);
            }
            out.push_str("\n}");
            return;
        };
        selector::write_list(selectors, out);
        out.push_str(" { ");
        let own = block.write();
        out.push_str(&own);
        if !own.is_empty() {
            out.push(' ');
        }
        for r in rules {
            r.write(out);
            out.push(' ');
        }
        out.push('}');
    }
}

fn find_rule(rules: &mut [Rule], id: u64) -> Option<&mut Rule> {
    for r in rules {
        if r.id == id {
            return Some(r);
        }
        if let Some(r) = r.rules_mut().and_then(|l| find_rule(l, id)) {
            return Some(r);
        }
    }
    None
}

#[derive(Clone, Debug)]
pub enum RuleKind {
    Style {
        selectors: List,
        block: Rc<Block>,
        rules: Vec<Rule>,
    },
    Media(Media, Vec<Rule>),
    Supports(bool, Vec<Rule>),
    Container(Rc<ContainerQuery>, Vec<Rule>),
    /// A layer without a name differs from all others.
    Layer(Option<Path>, Vec<Rule>),
    /// Only gives the order of layers.
    LayerOrder(Vec<Path>),
    Scope(Rc<Scope>, Vec<Rule>),
    StartingStyle(Vec<Rule>),
    Import(Rc<Import>),
    Keyframes(Rc<Keyframes>),
    FontFace(Rc<FontFace>),
    Property(Rc<Registration>),
}

/// The name of a layer: `a.b`.
pub type Path = Rc<[Atom]>;

#[derive(Debug)]
pub struct Import {
    pub url: Rc<str>,
    pub media: Media,
    /// Set if the sheet goes into a layer, perhaps without a name.
    pub layer: Option<Option<Path>>,
    pub supported: bool,
    /// The sheet once it is loaded.
    pub sheet: OnceCell<Rc<Sheet>>,
}

#[derive(Debug)]
pub struct Scope {
    pub start: Option<List>,
    pub end: Option<List>,
}

#[derive(Debug)]
pub struct Keyframes {
    pub name: Rc<str>,
    /// Sorted by offset, from 0 to 1.
    pub frames: Vec<(f32, Rc<Block>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FontSource {
    Url(Rc<str>),
    Local(Rc<str>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontFace {
    pub family: Rc<str>,
    pub sources: Vec<FontSource>,
    pub weight: (f32, f32),
    pub stretch: (f32, f32),
    /// The angle for oblique faces; italic ones have none.
    pub style: FaceStyle,
    /// Empty for all characters.
    pub ranges: Vec<(u32, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FaceStyle {
    Normal,
    Italic,
    Oblique(f32),
}

impl Default for Media {
    fn default() -> Self {
        Media::from_text("")
    }
}

struct Reader<'a> {
    base: &'a Rc<str>,
    join: Join<'a>,
    messages: Vec<(usize, String)>,
    /// Set after anything that must come after imports.
    begun: bool,
}

impl Sheet {
    /// Reads a style sheet. Relative addresses in it are completed by `join`.
    pub fn parse(text: &str, base: &Rc<str>, join: Join) -> Sheet {
        let mut r = Reader { base, join, messages: Vec::new(), begun: false };
        let mut p = Parser::new(text);
        let mut rules = Vec::new();
        r.items(&mut p, None, &mut Block::default(), &mut rules, true);
        // Positions are known now; lines are counted once for all.
        let start = Parser::new(text);
        let messages = r.messages.into_iter().map(|(at, text)| {
            let (line, column) = start.line_of(at);
            Message { text, line, column }
        });
        Sheet { rules: RefCell::new(rules), base: base.clone(), messages: messages.collect(), ..Default::default() }
    }

    /// The sheets that have to be loaded.
    pub fn imports(&self) -> Vec<Rc<Import>> {
        let rules = self.rules.borrow();
        let imports = rules.iter().filter_map(|r| match &r.kind {
            RuleKind::Import(i) if i.supported => Some(i.clone()),
            _ => None,
        });
        imports.collect()
    }

    /// Does something with a rule, which may be inside of others.
    pub fn with_rule<T>(&self, id: u64, f: impl FnOnce(&mut Rule) -> T) -> Option<T> {
        find_rule(&mut self.rules.borrow_mut(), id).map(f)
    }

    /// Has to be called after a rule was changed.
    pub fn touch(&self) {
        self.version.set(self.version.get() + 1);
    }

    /// Adds a rule from a script, to the sheet or to a rule of it.
    /// Returns what is wrong inside of the rule.
    pub fn insert(&self, text: &str, inside: Option<u64>, at: usize, join: Join) -> Result<Vec<Message>, String> {
        let Sheet { rules: new, messages, .. } = Sheet::parse(text, &self.base, join);
        let new = new.into_inner();
        let mut rules = self.rules.borrow_mut();
        if new.len() != 1 {
            let why = messages.into_iter().next().map(|m| m.text);
            return Err(why.unwrap_or_else(|| "expected exactly one rule".into()));
        }
        let Some(rules) = list_in(&mut rules, inside).filter(|r| at <= r.len()) else {
            return Err("there is no such place in the sheet".into());
        };
        rules.splice(at..at, new);
        self.touch();
        Ok(messages)
    }

    pub fn remove(&self, inside: Option<u64>, at: usize) -> bool {
        let mut rules = self.rules.borrow_mut();
        let Some(rules) = list_in(&mut rules, inside).filter(|r| at < r.len()) else { return false };
        rules.remove(at);
        self.touch();
        true
    }
}

/// The rules of a sheet or those inside of one of its rules.
fn list_in(rules: &mut Vec<Rule>, inside: Option<u64>) -> Option<&mut Vec<Rule>> {
    match inside {
        Some(id) => find_rule(rules, id)?.rules_mut(),
        None => Some(rules),
    }
}

impl Reader<'_> {
    /// Reads rules, and declarations if there is a selector around them, up to the end.
    /// Declarations before the first rule go to `block`.
    fn items(&mut self, p: &mut Parser, parent: Option<&List>, block: &mut Block, rules: &mut Vec<Rule>, top: bool) {
        let mut own = std::mem::take(block);
        let mut first = true;
        loop {
            p.space();
            let start = p.position();
            match p.peek() {
                Token::End => break,
                Token::Semicolon | Token::Bad => {
                    p.next();
                    if parent.is_none() {
                        self.messages.push((start, "there is nothing to end here".into()));
                    }
                    continue;
                }
                Token::At(name) => {
                    p.next();
                    let name = name.to_ascii_lowercase();
                    self.flush(parent, &mut own, block, rules, &mut first);
                    let mut prelude = p.until(|t| matches!(t, Token::Semicolon | Token::Open(b'{')));
                    let body = (p.next() == Token::Open(b'{')).then(|| p.block());
                    let kind = self.at_rule(&name, &mut prelude, body, parent, top, start).unwrap_or_else(|m| {
                        self.messages.push((start, m));
                        None
                    });
                    if let Some(kind) = kind {
                        self.begun |= !matches!(kind, RuleKind::Import(_) | RuleKind::LayerOrder(_));
                        rules.push(Rule::new(kind, p.since(start).trim().into()));
                    }
                }
                _ => {
                    // A declaration ends before a brace, unless it is a custom property.
                    let mut q = *p;
                    let custom = matches!(q.peek(), Token::Ident(n) if n.starts_with("--"));
                    let mut prelude = q.until(|t| match t {
                        Token::Semicolon => parent.is_some(),
                        Token::Open(b'{') => !custom,
                        _ => false,
                    });
                    if q.next() != Token::Open(b'{') {
                        *p = q;
                        if parent.is_some() {
                            let messages = &mut self.messages;
                            own.parse_one(&mut prelude, Some(self.base), self.join, &mut |at, m| {
                                messages.push((at, m));
                            });
                        } else {
                            self.messages.push((start, "expected “{” after the selector".into()));
                        }
                        continue;
                    }
                    self.begun = true;
                    let mut body = q.block();
                    *p = q;
                    self.flush(parent, &mut own, block, rules, &mut first);
                    match selector::parse_nested(&mut prelude, parent) {
                        Ok(selectors) => {
                            let mut inner = Block::default();
                            let mut nested = Vec::new();
                            self.items(&mut body, Some(&selectors), &mut inner, &mut nested, false);
                            let kind = RuleKind::Style { selectors, block: Rc::new(inner), rules: nested };
                            rules.push(Rule::new(kind, p.since(start).trim().into()));
                        }
                        Err(m) => self.messages.push((start, m)),
                    }
                }
            }
        }
        self.flush(parent, &mut own, block, rules, &mut first);
    }

    /// Puts away the declarations read so far, before a rule.
    fn flush(
        &mut self,
        parent: Option<&List>,
        own: &mut Block,
        block: &mut Block,
        rules: &mut Vec<Rule>,
        first: &mut bool,
    ) {
        let own = std::mem::take(own);
        if std::mem::replace(first, false) {
            *block = own;
        } else if !own.is_empty()
            && let Some(selectors) = parent
        {
            let text = own.write().into();
            let kind = RuleKind::Style { selectors: selectors.clone(), block: Rc::new(own), rules: Vec::new() };
            rules.push(Rule::new(kind, text));
        }
    }

    /// The rules in the braces of a rule that groups others.
    fn group(&mut self, body: Option<Parser>, parent: Option<&List>) -> Vec<Rule> {
        let mut rules = Vec::new();
        let mut block = Block::default();
        if let Some(mut body) = body {
            self.items(&mut body, parent, &mut block, &mut rules, false);
        }
        if !block.is_empty()
            && let Some(selectors) = parent
        {
            let text = block.write().into();
            let kind = RuleKind::Style { selectors: selectors.clone(), block: Rc::new(block), rules: Vec::new() };
            rules.insert(0, Rule::new(kind, text));
        }
        rules
    }

    fn at_rule(
        &mut self,
        name: &str,
        prelude: &mut Parser,
        body: Option<Parser>,
        parent: Option<&List>,
        top: bool,
        start: usize,
    ) -> Result<Option<RuleKind>, String> {
        let wrong = |m: &str| Err(m.to_string());
        Ok(Some(match name {
            "media" => {
                let media = Media::parse(prelude);
                if media.is_unknown() {
                    self.messages.push((start, format!("the media query “{}” is not supported", media.text)));
                }
                RuleKind::Media(media, self.group(body, parent))
            }
            "supports" => RuleKind::Supports(supports(prelude), self.group(body, parent)),
            "container" => match ContainerQuery::parse(prelude) {
                Some(q) => RuleKind::Container(Rc::new(q), self.group(body, parent)),
                None => return wrong("wrong condition in @container"),
            },
            "layer" => {
                let names = if prelude.at_end() { Some(Vec::new()) } else { prelude.list(layer_name) };
                match (names.filter(|_| prelude.at_end()), body) {
                    (Some(l), None) if !l.is_empty() => RuleKind::LayerOrder(l),
                    (Some(mut l), body @ Some(_)) if l.len() < 2 => RuleKind::Layer(l.pop(), self.group(body, parent)),
                    _ => return wrong("wrong name in @layer"),
                }
            }
            "scope" => {
                let part = |p: &mut Parser| -> Result<Option<List>, String> {
                    if !p.accept(&Token::Open(b'(')) {
                        return Ok(None);
                    }
                    selector::parse(&mut p.block()).map(Some)
                };
                let start = match part(prelude) {
                    Ok(s) => s,
                    Err(m) => return wrong(&m),
                };
                let end = if prelude.word("to") { part(prelude) } else { Ok(None) };
                match end {
                    Ok(end) if prelude.at_end() => {
                        RuleKind::Scope(Rc::new(Scope { start, end }), self.group(body, None))
                    }
                    Ok(_) => return wrong("wrong selectors in @scope"),
                    Err(m) => return wrong(&m),
                }
            }
            "starting-style" => RuleKind::StartingStyle(self.group(body, parent)),
            "import" if top => {
                if self.begun {
                    return wrong("@import has to come before all other rules");
                }
                match import(prelude, self.join) {
                    Some(i) => RuleKind::Import(Rc::new(i)),
                    None => return wrong("wrong address in @import"),
                }
            }
            "keyframes" | "-webkit-keyframes" => {
                let Some(name) = prelude.ident().or_else(|| prelude.string_token()) else {
                    return wrong("@keyframes needs a name");
                };
                let frames = self.keyframes(&mut body.ok_or("expected “{”")?);
                RuleKind::Keyframes(Rc::new(Keyframes { name: (&*name).into(), frames }))
            }
            "font-face" => match self.font_face(&mut body.ok_or("expected “{”")?) {
                Some(f) => RuleKind::FontFace(Rc::new(f)),
                None => return wrong("@font-face needs a font-family and a src"),
            },
            "property" => {
                let Some(name) = prelude.ident().filter(|n| n.starts_with("--")) else {
                    return wrong("@property needs the name of a custom property");
                };
                match registration(Atom::new(&name), &mut body.ok_or("expected “{”")?) {
                    Some(r) => RuleKind::Property(Rc::new(r)),
                    None => return wrong("@property needs a syntax, inherits and a fitting initial-value"),
                }
            }
            "charset" => return Ok(None),
            _ if name.starts_with('-') => return Ok(None),
            _ => return wrong(&format!("@{name} is not supported")),
        }))
    }

    fn keyframes(&mut self, p: &mut Parser) -> Vec<(f32, Rc<Block>)> {
        let mut out: Vec<(f32, Rc<Block>)> = Vec::new();
        while p.peek() != Token::End {
            let start = p.position();
            let mut prelude = p.until(|t| *t == Token::Open(b'{'));
            if p.next() == Token::End {
                break;
            }
            let mut body = p.block();
            let offsets = prelude.list(|p| {
                if p.word("from") {
                    return Some(0.0);
                }
                if p.word("to") {
                    return Some(1.0);
                }
                match p.next() {
                    Token::Percent(v) if (0.0..=100.0).contains(&v) => Some(v / 100.0),
                    _ => None,
                }
            });
            let Some(offsets) = offsets.filter(|_| prelude.at_end()) else {
                self.messages.push((start, "expected percentages from 0% to 100%".into()));
                continue;
            };
            let messages = &mut self.messages;
            let mut block = Block::parse(&mut body, Some(self.base), self.join, &mut |at, m| messages.push((at, m)));
            block.declarations.retain(|d| !d.important);
            let block = Rc::new(block);
            out.extend(offsets.into_iter().map(|o| (o, block.clone())));
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    fn font_face(&mut self, p: &mut Parser) -> Option<FontFace> {
        let mut f = FontFace::default();
        while p.peek() != Token::End {
            if p.accept(&Token::Semicolon) {
                continue;
            }
            let mut one = p.until(|t| *t == Token::Semicolon);
            one.space();
            let start = one.position();
            let name = one.ident()?.to_ascii_lowercase();
            one.accept(&Token::Colon).then_some(())?;
            if descriptor(&mut f, &name, &mut one, self.join).is_none() || !one.at_end() {
                self.messages.push((start, format!("wrong or unsupported value for “{name}” in @font-face")));
            }
        }
        (!f.family.is_empty() && !f.sources.is_empty()).then_some(f)
    }
}

impl Default for FontFace {
    fn default() -> FontFace {
        FontFace {
            family: "".into(),
            sources: Vec::new(),
            weight: (400.0, 400.0),
            stretch: (100.0, 100.0),
            style: FaceStyle::Normal,
            ranges: Vec::new(),
        }
    }
}

impl FontFace {
    /// Sets a descriptor by its text. Returns whether it is valid.
    pub fn set(&mut self, name: &str, text: &str, join: Join) -> bool {
        let mut p = Parser::new(text);
        descriptor(self, name, &mut p, join).is_some() && p.at_end()
    }
}

fn layer_name(p: &mut Parser) -> Option<Path> {
    let mut path = vec![Atom::new(&p.ident()?)];
    while p.peek_raw() == Token::Delim('.') {
        p.next_raw();
        path.push(Atom::new(&p.ident()?));
    }
    Some(path.into())
}

fn import(p: &mut Parser, join: Join) -> Option<Import> {
    let url = match p.attempt(Image::parse) {
        Some(Image::Url(u)) => u,
        _ => Rc::from(&*p.string_token()?),
    };
    let mut layer = None;
    if let Some(mut f) = p.function("layer") {
        layer = Some(Some(layer_name(&mut f)?));
    } else if p.word("layer") {
        layer = Some(None);
    }
    let mut supported = true;
    if let Some(mut f) = p.function("supports") {
        let mut whole = f;
        supported = supports(&mut f) || {
            // A declaration without brackets.
            let name = whole.ident();
            whole.accept(&Token::Colon) && name.is_some_and(|n| crate::condition::supports_declaration(&n, whole))
        };
    }
    Some(Import { url: join(&url).into(), media: Media::parse(p), layer, supported, sheet: OnceCell::new() })
}

fn registration(name: Atom, p: &mut Parser) -> Option<Registration> {
    let (mut s, mut inherits, mut initial) = (None, None, None);
    while p.peek() != Token::End {
        if p.accept(&Token::Semicolon) {
            continue;
        }
        let mut one = p.until(|t| *t == Token::Semicolon);
        let descriptor = one.ident()?.to_ascii_lowercase();
        one.accept(&Token::Colon).then_some(())?;
        match &*descriptor {
            "syntax" => s = Some(syntax(&mut one)?),
            "inherits" => inherits = Some(one.word("true")),
            "initial-value" => initial = Some(Rc::from(one.rest().trim())),
            _ => {}
        }
    }
    let syntax: Syntax = s?;
    let fits = match &initial {
        Some(v) => syntax.accepts(v),
        None => syntax.is_any(),
    };
    fits.then_some(Registration { name, syntax, inherits: inherits?, initial })
}

fn descriptor(f: &mut FontFace, name: &str, p: &mut Parser, join: Join) -> Option<()> {
    match name {
        "font-family" => {
            f.family = match p.string_token() {
                Some(s) => (&*s).into(),
                None => {
                    let mut words = Vec::new();
                    while let Some(w) = p.ident() {
                        words.push(w.to_string());
                    }
                    (!words.is_empty()).then(|| words.join(" ").into())?
                }
            };
        }
        "src" => {
            let sources = p.list(|p| {
                if let Some(mut l) = p.function("local") {
                    let name = l.string_token().or_else(|| l.ident())?;
                    return Some(Some(FontSource::Local((&*name).into())));
                }
                let Image::Url(url) = Image::parse(p)? else { return None };
                let mut known = true;
                if let Some(mut format) = p.function("format") {
                    let name = format.string_token().or_else(|| format.ident())?.to_ascii_lowercase();
                    let name = name.trim_end_matches("-variations");
                    known = ["woff2", "woff", "truetype", "opentype", "collection"].contains(&name);
                }
                if let Some(mut tech) = p.function("tech") {
                    let list = tech.list(|p| p.ident().map(|i| i.to_string()))?;
                    known = known
                        && list.iter().all(|t| matches!(&**t, "variations" | "palettes") || t.starts_with("color-"));
                }
                Some(known.then(|| FontSource::Url(join(&url).into())))
            })?;
            f.sources = sources.into_iter().flatten().collect();
        }
        "font-weight" => {
            if p.word("auto") {
                f.weight = (1.0, 1000.0);
                return Some(());
            }
            let number = |p: &mut Parser| match FontWeight::parse(p)? {
                FontWeight::Number(n) => Some(n),
                _ => None,
            };
            let a = number(p)?;
            let b = if p.at_end() { a } else { number(p)? };
            f.weight = (a.min(b), a.max(b));
        }
        "font-stretch" | "font-width" => {
            let a = FontStretch::parse(p)?.0;
            let b = if p.at_end() { a } else { FontStretch::parse(p)?.0 };
            f.stretch = (a.min(b), a.max(b));
        }
        "font-style" => {
            f.style = if p.word("normal") {
                FaceStyle::Normal
            } else if p.word("italic") {
                FaceStyle::Italic
            } else if p.word("oblique") {
                let a = length::angle(p).unwrap_or(14.0);
                FaceStyle::Oblique(length::angle(p).unwrap_or(a))
            } else {
                return None;
            };
        }
        "unicode-range" => {
            let text = p.rest().trim();
            while !matches!(p.next_raw(), Token::End) {}
            for part in text.split(',') {
                let part = part.trim();
                let range = part.strip_prefix("U+").or_else(|| part.strip_prefix("u+"))?;
                let hex = |s: &str| u32::from_str_radix(s, 16).ok();
                f.ranges.push(match range.split_once('-') {
                    Some((a, b)) => (hex(a)?, hex(b)?),
                    None => (hex(&range.replace('?', "0"))?, hex(&range.replace('?', "F"))?),
                });
            }
        }
        // Text is shown at once in another font and changes when the font has arrived.
        "font-display" => {
            p.ident()?;
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(s: &str) -> Sheet {
        Sheet::parse(s, &"b".into(), &|u| format!("b/{u}"))
    }

    fn outline(rules: &[Rule], out: &mut String) {
        for r in rules {
            match &r.kind {
                RuleKind::Style { selectors, block, rules } => {
                    selector::write_list(selectors, out);
                    out.push_str(&format!("{{{}}} ", block.write()));
                    outline(rules, out);
                }
                RuleKind::Media(m, l) => {
                    out.push_str(&format!("@media {}[", m.text));
                    outline(l, out);
                    out.push_str("] ");
                }
                RuleKind::Layer(n, l) => {
                    out.push_str(&format!("@layer {}[", n.as_ref().map_or(0, |n| n.len())));
                    outline(l, out);
                    out.push_str("] ");
                }
                _ => out.push_str("? "),
            }
        }
    }

    #[test]
    fn rules() {
        for (s, want) in [
            ("a{color:red}", "a{color: rgb(255, 0, 0);} "),
            ("a{width:1px;&:hover{width:2px}height:3px}", "a{width: 1px;} a:hover{width: 2px;} a{height: 3px;} "),
            (
                ".a{ b:hover{top:0} @media (width>1px){left:0; c{right:0}} }",
                ".a{} .a b:hover{top: 0px;} @media (width>1px)[.a{left: 0px;} .a c{right: 0px;} ] ",
            ),
            ("@layer a.b{x{top:0}}", "@layer 2[x{top: 0px;} ] "),
            ("a{--x:{a:b};top:0}", "a{top: 0px; --x: {a:b};} "),
            ("/* c */ a { } b { top: 1px }", "a{} b{top: 1px;} "),
        ] {
            let s = sheet(s);
            let mut out = String::new();
            outline(&s.rules.borrow(), &mut out);
            assert_eq!(out, want);
        }
    }

    #[test]
    fn at_rules() {
        let s = sheet(
            "@import 'x.css' layer(a) screen;\n@font-face{font-family:My Font;src:local('A'),url(f.woff2) format('woff2'),\
             url(f.eot) format('embedded-opentype');font-weight:100 900;unicode-range:U+0-7F,U+4??}\n\
             @keyframes k{from,50%{top:0}to{top:1px}}\n@property --p{syntax:'<length>';inherits:false;initial-value:1px}\n\
             @page{}\n@import 'late.css';\na:foo{}\nb{colour:red}",
        );
        let messages: Vec<String> = s.messages.iter().map(|m| format!("{}:{} {}", m.line, m.column, m.text)).collect();
        assert_eq!(
            messages,
            [
                "5:1 @page is not supported",
                "6:1 @import has to come before all other rules",
                "7:1 the pseudo-class :foo is not supported",
                "8:3 the property “colour” is not supported"
            ]
        );
        let imports = s.imports();
        assert_eq!(
            (&*imports[0].url, imports[0].layer.is_some(), &*imports[0].media.text),
            ("b/x.css", true, "screen")
        );
        let rules = s.rules.borrow();
        let RuleKind::FontFace(f) = &rules[1].kind else { panic!() };
        assert_eq!((&*f.family, f.weight, f.sources.len()), ("My Font", (100.0, 900.0), 2));
        assert_eq!(f.ranges, [(0, 0x7f), (0x400, 0x4ff)]);
        let RuleKind::Keyframes(k) = &rules[2].kind else { panic!() };
        assert_eq!(k.frames.iter().map(|f| f.0).collect::<Vec<_>>(), [0.0, 0.5, 1.0]);
        let RuleKind::Property(r) = &rules[3].kind else { panic!() };
        assert!(!r.inherits && r.initial.as_deref() == Some("1px"));
    }

    #[test]
    fn scripts() {
        let s = sheet("a{}");
        let same = |u: &str| u.to_string();
        assert!(s.insert("b{top:0}", None, 1, &same).is_ok() && s.insert("c{", None, 5, &same).is_err());
        assert_eq!(&*s.rules.borrow()[1].text, "b{top:0}");
        assert!(s.remove(None, 0) && !s.remove(None, 1));
    }
}
