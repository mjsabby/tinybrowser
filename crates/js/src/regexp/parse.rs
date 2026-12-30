//! Pattern syntax.

use super::Flags;
use crate::string::StrView;
use tb_unicode::{Category, Script};

#[derive(Debug, Clone)]
pub(super) enum Node {
    Empty,
    Char(u32),
    Any,
    Class(ClassSet),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Group {
        index: u32,
        node: Box<Node>,
    },
    Repeat {
        node: Box<Node>,
        min: u32,
        max: u32,
        greedy: bool,
        first_group: u32,
        last_group: u32,
    },
    Look {
        node: Box<Node>,
        behind: bool,
        negate: bool,
    },
    LineStart,
    LineEnd,
    Word(bool),
    BackRef(Vec<u32>),
    NamedRef(String),
    /// `(?i-m:…)`: new values for the `i`, `m` and `s` flags where given.
    Modified {
        node: Box<Node>,
        flags: [Option<bool>; 3],
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Prop {
    Category(Category),
    Group(u8),
    Script(Script),
    Ascii,
    AnyChar,
    Assigned,
    Alphabetic,
    Uppercase,
    Lowercase,
    WhiteSpace,
    HexDigit,
    AsciiHexDigit,
    IdStart,
    IdContinue,
    Emoji,
    EmojiPresentation,
    EmojiModifier,
    ExtendedPictographic,
    Ideographic,
    Math,
    Dash,
    Diacritic,
    DefaultIgnorable,
}

#[derive(Debug, Clone)]
pub(super) enum ClassItem {
    Range(u32, u32),
    Digit(bool),
    WordChar(bool),
    Space(bool),
    Prop(Prop, bool),
    Nested(ClassSet),
}

#[derive(Debug, Clone, Default)]
pub(super) struct ClassSet {
    pub items: Vec<ClassItem>,
    /// Further operands (v flag): `true` intersects, `false` subtracts.
    pub ops: Vec<(bool, ClassSet)>,
    pub negate: bool,
}

pub(super) struct Tree {
    pub root: Node,
    pub groups: u32,
    pub names: Vec<(String, Vec<u32>)>,
}

struct Parser {
    p: Vec<u32>,
    pos: usize,
    unicode: bool,
    sets: bool,
    groups: u32,
    /// `(name, group, path of alternatives it is in)`.
    names: Vec<(String, u32, Vec<(u32, u32)>)>,
    has_names: bool,
    path: Vec<(u32, u32)>,
    disjunctions: u32,
    refs: Vec<u32>,
    depth: u32,
}

type PResult<T> = Result<T, String>;

pub(super) fn parse(pattern: StrView<'_>, flags: Flags) -> PResult<Tree> {
    let unicode = flags.full_unicode();
    let p: Vec<u32> = if unicode { pattern.code_points().collect() } else { pattern.units().map(u32::from).collect() };
    let has_names = p.windows(4).any(|w| w[..3] == [0x28, 0x3f, 0x3c] && w[3] != 0x3d && w[3] != 0x21);
    let mut ps = Parser {
        p,
        pos: 0,
        unicode,
        sets: flags.unicode_sets,
        groups: 1,
        names: Vec::new(),
        has_names,
        path: Vec::new(),
        disjunctions: 0,
        refs: Vec::new(),
        depth: 0,
    };
    let mut root = ps.disjunction()?;
    if ps.pos < ps.p.len() {
        return Err("Unmatched ')'".into());
    }
    if ps.refs.iter().any(|&r| r >= ps.groups) {
        return Err("Invalid escape".into());
    }
    let mut names: Vec<(String, Vec<u32>)> = Vec::new();
    for (n, g, _) in &ps.names {
        match names.iter_mut().find(|e| e.0 == *n) {
            Some(e) => e.1.push(*g),
            None => names.push((n.clone(), vec![*g])),
        }
    }
    resolve_names(&mut root, &names)?;
    Ok(Tree { root, groups: ps.groups, names })
}

fn resolve_names(n: &mut Node, names: &[(String, Vec<u32>)]) -> PResult<()> {
    match n {
        Node::NamedRef(name) => match names.iter().find(|e| e.0 == *name) {
            Some(e) => *n = Node::BackRef(e.1.clone()),
            None => return Err("Invalid named capture referenced".into()),
        },
        Node::Seq(l) | Node::Alt(l) => l.iter_mut().try_for_each(|n| resolve_names(n, names))?,
        Node::Group { node, .. }
        | Node::Repeat { node, .. }
        | Node::Look { node, .. }
        | Node::Modified { node, .. } => resolve_names(node, names)?,
        _ => {}
    }
    Ok(())
}

const fn c(ch: char) -> u32 {
    ch as u32
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.p.get(self.pos).and_then(|&u| char::from_u32(u))
    }
    fn at(&self, ch: char) -> bool {
        self.p.get(self.pos) == Some(&c(ch))
    }
    fn eat(&mut self, ch: char) -> bool {
        let hit = self.at(ch);
        self.pos += hit as usize;
        hit
    }
    fn looking_at(&self, s: &str) -> bool {
        s.chars().enumerate().all(|(i, ch)| self.p.get(self.pos + i) == Some(&c(ch)))
    }
    fn eat_str(&mut self, s: &str) -> bool {
        let hit = self.looking_at(s);
        if hit {
            self.pos += s.len();
        }
        hit
    }

    fn disjunction(&mut self) -> PResult<Node> {
        self.depth += 1;
        if self.depth > 250 {
            return Err("Regular expression is nested too deeply".into());
        }
        self.disjunctions += 1;
        let id = self.disjunctions;
        let mut alts = Vec::new();
        loop {
            self.path.push((id, alts.len() as u32));
            let node = self.alternative()?;
            self.path.pop();
            alts.push(node);
            if !self.eat('|') {
                break;
            }
        }
        self.depth -= 1;
        Ok(if alts.len() == 1 { alts.remove(0) } else { Node::Alt(alts) })
    }

    fn alternative(&mut self) -> PResult<Node> {
        let mut seq = Vec::new();
        while self.pos < self.p.len() && !self.at('|') && !self.at(')') {
            let first_group = self.groups;
            let (node, quantifiable) = self.term()?;
            seq.push(self.quantifier(node, quantifiable, first_group)?);
        }
        Ok(match seq.len() {
            0 => Node::Empty,
            1 => seq.remove(0),
            _ => Node::Seq(seq),
        })
    }

    fn quantifier(&mut self, node: Node, quantifiable: bool, first_group: u32) -> PResult<Node> {
        let start = self.pos;
        let (min, max) = match self.peek() {
            Some('*') => (0, u32::MAX),
            Some('+') => (1, u32::MAX),
            Some('?') => (0, 1),
            Some('{') => match self.braces()? {
                Some(r) => r,
                None => return Ok(node),
            },
            _ => return Ok(node),
        };
        if self.pos == start {
            self.pos += 1;
        }
        if !quantifiable {
            return Err("Nothing to repeat".into());
        }
        let greedy = !self.eat('?');
        Ok(Node::Repeat { node: Box::new(node), min, max, greedy, first_group, last_group: self.groups })
    }

    /// `{n}`, `{n,}` or `{n,m}`; `None` if the brace is literal text.
    fn braces(&mut self) -> PResult<Option<(u32, u32)>> {
        let start = self.pos;
        self.pos += 1;
        let min = self.decimal();
        let mut max = min;
        if min.is_some() && self.eat(',') {
            max = if self.at('}') { Some(u32::MAX) } else { self.decimal() };
        }
        match (min, max) {
            (Some(min), Some(max)) if self.eat('}') => {
                if max < min {
                    return Err("numbers out of order in {} quantifier".into());
                }
                Ok(Some((min, max)))
            }
            _ if self.unicode => Err("Incomplete quantifier".into()),
            _ => {
                self.pos = start;
                Ok(None)
            }
        }
    }
    fn decimal(&mut self) -> Option<u32> {
        let start = self.pos;
        let mut n = 0u32;
        while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
            n = n.saturating_mul(10).saturating_add(d);
            self.pos += 1;
        }
        if self.pos == start { None } else { Some(n) }
    }

    /// Parses one term; the flag says whether a quantifier may follow.
    fn term(&mut self) -> PResult<(Node, bool)> {
        let ch = self.p[self.pos];
        let Some(cc) = char::from_u32(ch) else {
            self.pos += 1;
            return Ok((Node::Char(ch), true));
        };
        self.pos += 1;
        Ok(match cc {
            '^' => (Node::LineStart, false),
            '$' => (Node::LineEnd, false),
            '.' => (Node::Any, true),
            '(' => return self.group(),
            '[' => (Node::Class(self.class()?), true),
            '\\' => return self.atom_escape(),
            '*' | '+' | '?' => return Err("Nothing to repeat".into()),
            '{' | '}' | ']' if self.unicode => return Err("Lone quantifier brackets".into()),
            '{' => {
                self.pos -= 1;
                if self.braces()?.is_some() {
                    return Err("Nothing to repeat".into());
                }
                self.pos += 1;
                (Node::Char(ch), true)
            }
            _ => (Node::Char(ch), true),
        })
    }

    fn group(&mut self) -> PResult<(Node, bool)> {
        if !self.eat('?') {
            let index = self.groups;
            self.groups += 1;
            let node = Box::new(self.disjunction()?);
            self.close()?;
            return Ok((Node::Group { index, node }, true));
        }
        for (text, behind, negate) in [("=", false, false), ("!", false, true), ("<=", true, false), ("<!", true, true)]
        {
            if self.eat_str(text) {
                let node = Box::new(self.disjunction()?);
                self.close()?;
                return Ok((Node::Look { node, behind, negate }, false));
            }
        }
        if self.eat('<') {
            let name = self.group_name()?;
            let index = self.groups;
            self.groups += 1;
            // The same name is fine in alternatives that cannot both match.
            let clash = self.names.iter().any(|(n, _, path)| {
                *n == name && !path.iter().any(|(id, alt)| self.path.iter().any(|(i, a)| i == id && a != alt))
            });
            if clash {
                return Err("Duplicate capture group name".into());
            }
            self.names.push((name, index, self.path.clone()));
            let node = Box::new(self.disjunction()?);
            self.close()?;
            return Ok((Node::Group { index, node }, true));
        }
        if self.eat(':') {
            let node = self.disjunction()?;
            self.close()?;
            return Ok((node, true));
        }
        // Modifiers: `(?ims-ims:`.
        let (mut on, mut off) = (String::new(), String::new());
        let mut minus = false;
        loop {
            match self.peek() {
                Some(m @ ('i' | 'm' | 's')) if !on.contains(m) && !off.contains(m) => {
                    if minus {
                        off.push(m)
                    } else {
                        on.push(m)
                    }
                }
                Some('-') if !minus => minus = true,
                Some(':') if !on.is_empty() || !off.is_empty() => break,
                _ => return Err("Invalid group".into()),
            }
            self.pos += 1;
        }
        self.pos += 1;
        let node = Box::new(self.disjunction()?);
        self.close()?;
        let flags = ['i', 'm', 's'].map(|m| {
            if on.contains(m) {
                Some(true)
            } else if off.contains(m) {
                Some(false)
            } else {
                None
            }
        });
        Ok((Node::Modified { node, flags }, true))
    }

    fn close(&mut self) -> PResult<()> {
        if self.eat(')') { Ok(()) } else { Err("Unterminated group".into()) }
    }

    fn group_name(&mut self) -> PResult<String> {
        let mut units: Vec<u16> = Vec::new();
        loop {
            let Some(&u) = self.p.get(self.pos) else { return Err("Invalid capture group name".into()) };
            self.pos += 1;
            if u == c('>') {
                break;
            }
            let u = if u == c('\\') {
                if !self.eat('u') {
                    return Err("Invalid Unicode escape".into());
                }
                self.unicode_escape(true)?.ok_or("Invalid Unicode escape")?
            } else {
                u
            };
            match char::from_u32(u) {
                Some(ch) => units.extend(ch.encode_utf16(&mut [0; 2]).iter()),
                None => units.push(u as u16),
            }
        }
        let name = String::from_utf16(&units).map_err(|_| "Invalid capture group name")?;
        let mut chars = name.chars();
        let start = |ch: char| ch == '$' || ch == '_' || tb_unicode::is_id_start(ch as u32);
        let rest =
            |ch: char| ch == '$' || ch == '\u{200c}' || ch == '\u{200d}' || tb_unicode::is_id_continue(ch as u32);
        if !chars.next().is_some_and(start) || !chars.all(rest) {
            return Err("Invalid capture group name".into());
        }
        Ok(name)
    }

    fn atom_escape(&mut self) -> PResult<(Node, bool)> {
        match self.peek() {
            None => return Err("\\ at end of pattern".into()),
            Some('b') => {
                self.pos += 1;
                return Ok((Node::Word(true), false));
            }
            Some('B') => {
                self.pos += 1;
                return Ok((Node::Word(false), false));
            }
            Some('1'..='9') => {
                let start = self.pos;
                let n = self.decimal().unwrap_or(0);
                // Outside unicode mode, a number no group has is a legacy octal
                // or identity escape.
                if self.unicode || n < self.count_groups() {
                    self.refs.push(n);
                    return Ok((Node::BackRef(vec![n]), true));
                }
                self.pos = start;
                return Err("Invalid escape".into());
            }
            Some('k') if self.unicode || self.has_names => {
                self.pos += 1;
                if !self.eat('<') {
                    return Err("Invalid named reference".into());
                }
                let n = self.group_name()?;
                return Ok((Node::NamedRef(n), true));
            }
            _ => {}
        }
        if let Some(item) = self.class_escape()? {
            return Ok((Node::Class(ClassSet { items: vec![item], ..ClassSet::default() }), true));
        }
        Ok((Node::Char(self.char_escape(false)?), true))
    }

    /// Total number of groups in the pattern, for telling references from
    /// legacy escapes.
    fn count_groups(&self) -> u32 {
        let (mut n, mut i, mut in_class) = (1, 0, false);
        while i < self.p.len() {
            match char::from_u32(self.p[i]) {
                Some('\\') => i += 1,
                Some('[') => in_class = true,
                Some(']') => in_class = false,
                Some('(') if !in_class => {
                    let q = self.p.get(i + 1) == Some(&c('?'));
                    let named = self.p.get(i + 2) == Some(&c('<'))
                        && !matches!(self.p.get(i + 3).and_then(|&u| char::from_u32(u)), Some('=' | '!'));
                    n += (!q || named) as u32;
                }
                _ => {}
            }
            i += 1;
        }
        n
    }

    /// `\d`, `\W`, `\p{…}` and friends, valid inside and outside classes.
    fn class_escape(&mut self) -> PResult<Option<ClassItem>> {
        let item = match self.peek() {
            Some('d') => ClassItem::Digit(true),
            Some('D') => ClassItem::Digit(false),
            Some('w') => ClassItem::WordChar(true),
            Some('W') => ClassItem::WordChar(false),
            Some('s') => ClassItem::Space(true),
            Some('S') => ClassItem::Space(false),
            Some(p @ ('p' | 'P')) if self.unicode => {
                self.pos += 1;
                if !self.eat('{') {
                    return Err("Invalid property name".into());
                }
                let mut name = String::new();
                loop {
                    match self.peek() {
                        Some('}') => break,
                        Some(ch) => name.push(ch),
                        None => return Err("Invalid property name".into()),
                    }
                    self.pos += 1;
                }
                self.pos += 1;
                let prop = property(&name).ok_or("Invalid property name")?;
                return Ok(Some(ClassItem::Prop(prop, p == 'p')));
            }
            _ => return Ok(None),
        };
        self.pos += 1;
        Ok(Some(item))
    }

    /// Character escape after the backslash.
    fn char_escape(&mut self, in_class: bool) -> PResult<u32> {
        let u = *self.p.get(self.pos).ok_or("\\ at end of pattern")?;
        self.pos += 1;
        let Some(ch) = char::from_u32(u) else { return Ok(u) };
        Ok(match ch {
            't' => 9,
            'n' => 10,
            'v' => 11,
            'f' => 12,
            'r' => 13,
            'b' if in_class => 8,
            '-' if in_class && self.unicode => u,
            '0' if !self.peek().is_some_and(|c| c.is_ascii_digit()) => 0,
            '0' if !self.unicode => {
                // Legacy octal.
                let mut n = 0;
                for _ in 0..2 {
                    match self.peek().and_then(|c| c.to_digit(8)) {
                        Some(d) => {
                            n = n * 8 + d;
                            self.pos += 1;
                        }
                        None => break,
                    }
                }
                n
            }
            'c' => match self.peek() {
                Some(l) if l.is_ascii_alphabetic() => {
                    self.pos += 1;
                    l as u32 % 32
                }
                _ if self.unicode => return Err("Invalid unicode escape".into()),
                _ => {
                    self.pos -= 1;
                    c('\\')
                }
            },
            'x' => {
                let hex = self.hex(2);
                match hex {
                    Some(n) => n,
                    None if self.unicode => return Err("Invalid escape".into()),
                    None => u,
                }
            }
            'u' => match self.unicode_escape(self.unicode)? {
                Some(n) => n,
                None if self.unicode => return Err("Invalid Unicode escape".into()),
                None => u,
            },
            '^' | '$' | '\\' | '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '/' => u,
            '&' | '!' | '#' | '%' | ',' | ':' | ';' | '<' | '=' | '>' | '@' | '`' | '~' | '-'
                if self.sets && in_class =>
            {
                u
            }
            _ if self.unicode => return Err("Invalid escape".into()),
            'k' if self.has_names => return Err("Invalid named reference".into()),
            _ => u,
        })
    }

    fn hex(&mut self, digits: usize) -> Option<u32> {
        let mut n = 0;
        for i in 0..digits {
            n = n * 16 + self.p.get(self.pos + i).and_then(|&u| char::from_u32(u)?.to_digit(16))?;
        }
        self.pos += digits;
        Some(n)
    }

    /// After `\u`.
    fn unicode_escape(&mut self, full: bool) -> PResult<Option<u32>> {
        if full && self.eat('{') {
            let mut n = 0u32;
            let start = self.pos;
            while let Some(d) = self.peek().and_then(|c| c.to_digit(16)) {
                n = n * 16 + d;
                if n > 0x10ffff {
                    return Err("Undefined Unicode code-point".into());
                }
                self.pos += 1;
            }
            if self.pos == start || !self.eat('}') {
                return Err("Invalid Unicode escape".into());
            }
            return Ok(Some(n));
        }
        let Some(hi) = self.hex(4) else { return Ok(None) };
        if full && (0xd800..0xdc00).contains(&hi) && self.looking_at("\\u") {
            let save = self.pos;
            self.pos += 2;
            match self.hex(4) {
                Some(lo) if (0xdc00..0xe000).contains(&lo) => {
                    return Ok(Some(0x10000 + ((hi - 0xd800) << 10) + (lo - 0xdc00)));
                }
                _ => self.pos = save,
            }
        }
        Ok(Some(hi))
    }

    /// Character class, after the opening bracket.
    fn class(&mut self) -> PResult<ClassSet> {
        self.depth += 1;
        if self.depth > 250 {
            return Err("Regular expression is nested too deeply".into());
        }
        let mut set = ClassSet { negate: self.eat('^'), ..ClassSet::default() };
        loop {
            if self.pos >= self.p.len() {
                return Err("Unterminated character class".into());
            }
            if self.eat(']') {
                self.depth -= 1;
                return Ok(set);
            }
            if self.sets && (self.looking_at("--") || self.looking_at("&&")) {
                let intersect = self.at('&');
                self.pos += 2;
                let item = self.class_atom()?;
                let operand = match item {
                    ClassItem::Nested(s) => s,
                    i => ClassSet { items: vec![i], ..ClassSet::default() },
                };
                set.ops.push((intersect, operand));
                continue;
            }
            let from = self.class_atom()?;
            let ClassItem::Range(lo, _) = from else {
                set.items.push(from);
                continue;
            };
            let is_range =
                self.at('-') && self.p.get(self.pos + 1).is_some_and(|&n| n != c(']') && !(self.sets && n == c('-')));
            if !is_range {
                set.items.push(from);
                continue;
            }
            self.pos += 1;
            match self.class_atom()? {
                ClassItem::Range(hi, _) => {
                    if hi < lo {
                        return Err("Range out of order in character class".into());
                    }
                    set.items.push(ClassItem::Range(lo, hi));
                }
                _ if self.unicode => return Err("Invalid character class".into()),
                other => {
                    set.items.extend([from, ClassItem::Range(c('-'), c('-')), other]);
                }
            }
        }
    }

    fn class_atom(&mut self) -> PResult<ClassItem> {
        let u = *self.p.get(self.pos).ok_or("Unterminated character class")?;
        self.pos += 1;
        if u == c('[') && self.sets {
            return Ok(ClassItem::Nested(self.class()?));
        }
        if u != c('\\') {
            return Ok(ClassItem::Range(u, u));
        }
        if let Some(item) = self.class_escape()? {
            return Ok(item);
        }
        let u = self.char_escape(true)?;
        Ok(ClassItem::Range(u, u))
    }
}

fn property(name: &str) -> Option<Prop> {
    if let Some((key, value)) = name.split_once('=') {
        return match key {
            "Script" | "sc" | "Script_Extensions" | "scx" => script_by_name(value).map(Prop::Script),
            "General_Category" | "gc" => general_category(value),
            _ => None,
        };
    }
    Some(match name {
        "ASCII" => Prop::Ascii,
        "Any" => Prop::AnyChar,
        "Assigned" => Prop::Assigned,
        "Alphabetic" | "Alpha" => Prop::Alphabetic,
        "Uppercase" | "Upper" => Prop::Uppercase,
        "Lowercase" | "Lower" => Prop::Lowercase,
        "White_Space" | "space" => Prop::WhiteSpace,
        "Hex_Digit" | "Hex" => Prop::HexDigit,
        "ASCII_Hex_Digit" | "AHex" => Prop::AsciiHexDigit,
        "ID_Start" | "IDS" | "XID_Start" | "XIDS" => Prop::IdStart,
        "ID_Continue" | "IDC" | "XID_Continue" | "XIDC" => Prop::IdContinue,
        "Emoji" => Prop::Emoji,
        "Emoji_Presentation" | "EPres" => Prop::EmojiPresentation,
        "Emoji_Modifier" | "EMod" => Prop::EmojiModifier,
        "Extended_Pictographic" | "ExtPict" => Prop::ExtendedPictographic,
        "Ideographic" | "Ideo" => Prop::Ideographic,
        "Math" => Prop::Math,
        "Dash" => Prop::Dash,
        "Diacritic" | "Dia" => Prop::Diacritic,
        "Default_Ignorable_Code_Point" | "DI" => Prop::DefaultIgnorable,
        _ => return general_category(name),
    })
}

fn script_by_name(s: &str) -> Option<Script> {
    let long = match s {
        "Latn" => "Latin",
        "Grek" => "Greek",
        "Cyrl" => "Cyrillic",
        "Hani" => "Han",
        "Hira" => "Hiragana",
        "Kana" => "Katakana",
        "Hang" => "Hangul",
        "Arab" => "Arabic",
        "Hebr" => "Hebrew",
        "Deva" => "Devanagari",
        "Zyyy" => "Common",
        "Zinh" => "Inherited",
        s => s,
    };
    Script::from_name(long)
}

fn general_category(s: &str) -> Option<Prop> {
    use Category::*;
    let cat = match s {
        "Lu" | "Uppercase_Letter" => Lu,
        "Ll" | "Lowercase_Letter" => Ll,
        "Lt" | "Titlecase_Letter" => Lt,
        "Lm" | "Modifier_Letter" => Lm,
        "Lo" | "Other_Letter" => Lo,
        "Mn" | "Nonspacing_Mark" => Mn,
        "Mc" | "Spacing_Mark" => Mc,
        "Me" | "Enclosing_Mark" => Me,
        "Nd" | "Decimal_Number" | "digit" => Nd,
        "Nl" | "Letter_Number" => Nl,
        "No" | "Other_Number" => No,
        "Pc" | "Connector_Punctuation" => Pc,
        "Pd" | "Dash_Punctuation" => Pd,
        "Ps" | "Open_Punctuation" => Ps,
        "Pe" | "Close_Punctuation" => Pe,
        "Pi" | "Initial_Punctuation" => Pi,
        "Pf" | "Final_Punctuation" => Pf,
        "Po" | "Other_Punctuation" => Po,
        "Sm" | "Math_Symbol" => Sm,
        "Sc" | "Currency_Symbol" => Sc,
        "Sk" | "Modifier_Symbol" => Sk,
        "So" | "Other_Symbol" => So,
        "Zs" | "Space_Separator" => Zs,
        "Zl" | "Line_Separator" => Zl,
        "Zp" | "Paragraph_Separator" => Zp,
        "Cc" | "Control" | "cntrl" => Cc,
        "Cf" | "Format" => Cf,
        "Cs" | "Surrogate" => Cs,
        "Co" | "Private_Use" => Co,
        "Cn" | "Unassigned" => Cn,
        "L" | "Letter" => return Some(Prop::Group(b'L')),
        "LC" | "Cased_Letter" => return Some(Prop::Group(b'l')),
        "M" | "Mark" | "Combining_Mark" => return Some(Prop::Group(b'M')),
        "N" | "Number" => return Some(Prop::Group(b'N')),
        "P" | "Punctuation" | "punct" => return Some(Prop::Group(b'P')),
        "S" | "Symbol" => return Some(Prop::Group(b'S')),
        "Z" | "Separator" => return Some(Prop::Group(b'Z')),
        "C" | "Other" => return Some(Prop::Group(b'C')),
        _ => return None,
    };
    Some(Prop::Category(cat))
}

impl Prop {
    pub(super) fn contains(self, cp: u32) -> bool {
        use Category::*;
        let cat = || tb_unicode::category(cp);
        match self {
            Prop::Category(k) => cat() == k,
            Prop::Group(g) => {
                let k = cat();
                match g {
                    b'L' => k.is_letter(),
                    b'l' => matches!(k, Lu | Ll | Lt),
                    b'M' => k.is_mark(),
                    b'N' => k.is_number(),
                    b'P' => k.is_punctuation(),
                    b'S' => k.is_symbol(),
                    b'Z' => matches!(k, Zs | Zl | Zp),
                    _ => matches!(k, Cc | Cf | Cs | Co | Cn),
                }
            }
            Prop::Script(s) => tb_unicode::script(cp) == s,
            Prop::Ascii => cp < 0x80,
            Prop::AnyChar => true,
            Prop::Assigned => cat() != Cn,
            Prop::Alphabetic => char::from_u32(cp).is_some_and(char::is_alphabetic),
            Prop::Uppercase => char::from_u32(cp).is_some_and(char::is_uppercase),
            Prop::Lowercase => char::from_u32(cp).is_some_and(char::is_lowercase),
            Prop::WhiteSpace => char::from_u32(cp).is_some_and(char::is_whitespace),
            Prop::HexDigit => {
                let cp = if (0xff00..0xff5f).contains(&cp) { cp - 0xfee0 } else { cp };
                char::from_u32(cp).is_some_and(|c| c.is_ascii_hexdigit())
            }
            Prop::AsciiHexDigit => char::from_u32(cp).is_some_and(|c| c.is_ascii_hexdigit()),
            Prop::IdStart => tb_unicode::is_id_start(cp),
            Prop::IdContinue => tb_unicode::is_id_continue(cp),
            Prop::Emoji => tb_unicode::is_emoji(cp),
            Prop::EmojiPresentation => tb_unicode::is_emoji_presentation(cp),
            Prop::EmojiModifier => (0x1f3fb..=0x1f3ff).contains(&cp),
            Prop::ExtendedPictographic => tb_unicode::is_extended_pictographic(cp),
            Prop::Ideographic => tb_unicode::script(cp) == Script::Han && cat() != Po,
            Prop::Math => cat() == Sm || matches!(cp, 0x5e | 0x2032..=0x2034 | 0x2040),
            Prop::Dash => cat() == Pd || matches!(cp, 0x2212 | 0x2053),
            Prop::Diacritic => tb_unicode::is_diacritic(cp),
            Prop::DefaultIgnorable => tb_unicode::is_default_ignorable(cp),
        }
    }
}
