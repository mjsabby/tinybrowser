//! Pattern tree to matcher code.

use super::parse::{ClassItem, ClassSet, Node, Tree};
use super::{Flags, Program};
use crate::string::is_space;

/// Matches exactly one character.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum One {
    Char(u32),
    /// Compares case-folded; the operand is folded already.
    CharI(u32),
    Class(u32),
    Any,
    NotNewline,
}

#[derive(Clone, Debug)]
pub(super) enum Inst {
    One(One),
    /// Backward variant for lookbehind.
    OneBack(One),
    /// Loop over a single-character matcher.
    Run {
        m: One,
        min: u32,
        max: u32,
        greedy: bool,
    },
    /// Try the first target, then the second.
    Split(u32, u32),
    Jmp(u32),
    Save(u32),
    ClearGroups(u32, u32),
    /// Zeroes a loop counter.
    SetReg(u32),
    /// Decides whether to iterate again: `count` and the next register (start
    /// position of the iteration) belong to the loop; the body follows.
    Loop {
        count: u32,
        min: u32,
        max: u32,
        greedy: bool,
        exit: u32,
    },
    /// Ends an iteration, rejecting empty ones beyond the minimum.
    Next {
        count: u32,
        min: u32,
        top: u32,
    },
    LineStart(bool),
    LineEnd(bool),
    Word {
        expect: bool,
        icase: bool,
    },
    /// The body follows and ends with `Accept`; matching resumes at `end`.
    Look {
        negate: bool,
        end: u32,
    },
    BackRef {
        groups: Box<[u32]>,
        icase: bool,
        back: bool,
    },
    Accept,
}

/// Character class with a fast path for Latin-1.
#[derive(Debug)]
pub(super) struct Class {
    low: [u64; 4],
    set: ClassSet,
    icase: bool,
    unicode: bool,
}

/// Set of first code units a match can start with.
#[derive(Clone, Debug)]
pub(super) struct FirstSet {
    pub low: [bool; 256],
    pub wide: bool,
}

/// Case-folds one character the way `i` matching does.
pub(super) fn canonicalize(cp: u32, unicode: bool) -> u32 {
    if cp < 0x80 {
        let c = cp as u8;
        // Folding to lower or to upper case is equivalent for comparisons.
        return if unicode { c.to_ascii_lowercase() } else { c.to_ascii_uppercase() } as u32;
    }
    if unicode {
        return tb_unicode::simple_fold(cp);
    }
    let Some(c) = char::from_u32(cp) else { return cp };
    let mut it = c.to_uppercase();
    match (it.next(), it.next()) {
        // A non-ASCII character never matches an ASCII one.
        (Some(u), None) if (u as u32) >= 0x80 => u as u32,
        _ => cp,
    }
}

fn is_word(cp: u32) -> bool {
    cp < 0x80 && ((cp as u8).is_ascii_alphanumeric() || cp == '_' as u32)
}

impl ClassSet {
    fn has(&self, cp: u32) -> bool {
        let mut hit = self.items.iter().any(|i| match i {
            ClassItem::Range(a, b) => (*a..=*b).contains(&cp),
            ClassItem::Digit(yes) => (0x30..=0x39).contains(&cp) == *yes,
            ClassItem::WordChar(yes) => is_word(cp) == *yes,
            ClassItem::Space(yes) => (cp < 0x10000 && is_space(cp as u16)) == *yes,
            ClassItem::Prop(p, yes) => p.contains(cp) == *yes,
            ClassItem::Nested(s) => s.has(cp),
        });
        for (intersect, s) in &self.ops {
            hit = hit && s.has(cp) == *intersect;
        }
        hit != self.negate
    }
}

/// Characters equal to `cp` up to case, itself included.
fn case_variants(cp: u32, unicode: bool, mut f: impl FnMut(u32) -> bool) -> bool {
    if f(cp) {
        return true;
    }
    let Some(c) = char::from_u32(cp) else { return false };
    let folded = canonicalize(cp, unicode);
    let single = |mut it: Box<dyn Iterator<Item = char>>| match (it.next(), it.next()) {
        (Some(c), None) => Some(c as u32),
        _ => None,
    };
    let lower = single(Box::new(c.to_lowercase()));
    let upper = single(Box::new(c.to_uppercase()));
    let mut candidates = vec![lower, upper, Some(folded)];
    // A few letters have a third form.
    candidates.extend(match folded {
        0x73 | 0x53 => vec![Some(0x17f)],
        0x6b | 0x4b => vec![Some(0x212a)],
        0xe5 | 0xc5 => vec![Some(0x212b)],
        0x3c3 | 0x3a3 => vec![Some(0x3c2)],
        0x3c9 | 0x3a9 => vec![Some(0x2126)],
        0x3bc | 0x39c => vec![Some(0xb5)],
        _ => vec![],
    });
    candidates.into_iter().flatten().any(|v| v != cp && canonicalize(v, unicode) == folded && f(v))
}

impl Class {
    fn new(set: ClassSet, icase: bool, unicode: bool) -> Class {
        let mut c = Class { low: [0; 4], set, icase, unicode };
        for cp in 0..256u32 {
            if c.slow(cp) {
                c.low[cp as usize >> 6] |= 1 << (cp & 63);
            }
        }
        c
    }
    #[cold]
    fn slow(&self, cp: u32) -> bool {
        if !self.icase {
            return self.set.has(cp);
        }
        // The complement applies after folding.
        let negate = self.set.negate;
        case_variants(cp, self.unicode, |v| self.set.has(v) != negate) != negate
    }
    #[inline]
    pub(super) fn contains(&self, cp: u32) -> bool {
        if cp < 256 { self.low[cp as usize >> 6] >> (cp & 63) & 1 != 0 } else { self.slow(cp) }
    }
}

struct Compiler {
    code: Vec<Inst>,
    classes: Vec<Class>,
    registers: u32,
    unicode: bool,
    icase: bool,
    multiline: bool,
    dot_all: bool,
    back: bool,
}

pub(super) fn compile(tree: Tree, flags: Flags) -> Program {
    let mut c = Compiler {
        code: Vec::new(),
        classes: Vec::new(),
        registers: 0,
        unicode: flags.full_unicode(),
        icase: flags.ignore_case,
        multiline: flags.multiline,
        dot_all: flags.dot_all,
        back: false,
    };
    c.emit(Inst::Save(0));
    c.node(&tree.root);
    c.emit(Inst::Save(1));
    c.emit(Inst::Accept);
    let mut first = FirstSet { low: [false; 256], wide: false };
    let filtered = !c.first(&tree.root, &mut first) && !(first.wide && first.low.iter().all(|&b| b));
    let anchored = !flags.multiline && starts_with_anchor(&tree.root);
    Program {
        code: c.code,
        classes: c.classes,
        groups: tree.groups as usize,
        names: tree.names,
        registers: c.registers as usize,
        unicode: c.unicode,
        first: filtered.then_some(first),
        anchored,
    }
}

fn starts_with_anchor(n: &Node) -> bool {
    match n {
        Node::LineStart => true,
        Node::Seq(l) => l.first().is_some_and(starts_with_anchor),
        Node::Group { node, .. } => starts_with_anchor(node),
        Node::Alt(l) => l.iter().all(starts_with_anchor),
        _ => false,
    }
}

impl Compiler {
    fn emit(&mut self, i: Inst) -> usize {
        self.code.push(i);
        self.code.len() - 1
    }
    fn here(&self) -> u32 {
        self.code.len() as u32
    }

    fn class(&mut self, set: &ClassSet) -> One {
        let c = Class::new(set.clone(), self.icase, self.unicode);
        self.classes.push(c);
        One::Class(self.classes.len() as u32 - 1)
    }

    /// The node as a single-character matcher, if it is one.
    fn one(&mut self, n: &Node) -> Option<One> {
        Some(match n {
            Node::Char(c) if self.icase => {
                let f = canonicalize(*c, self.unicode);
                // Skip folding when the character has no case at all.
                if case_variants(*c, self.unicode, |v| v != *c) { One::CharI(f) } else { One::Char(*c) }
            }
            Node::Char(c) => One::Char(*c),
            Node::Any if self.dot_all => One::Any,
            Node::Any => One::NotNewline,
            Node::Class(set) => {
                let set = set.clone();
                self.class(&set)
            }
            _ => return None,
        })
    }

    fn node(&mut self, n: &Node) {
        if let Some(m) = self.one(n) {
            self.emit(if self.back { Inst::OneBack(m) } else { Inst::One(m) });
            return;
        }
        match n {
            Node::Empty | Node::Char(_) | Node::Any | Node::Class(_) | Node::NamedRef(_) => {}
            Node::Seq(list) => {
                if self.back {
                    list.iter().rev().for_each(|n| self.node(n));
                } else {
                    list.iter().for_each(|n| self.node(n));
                }
            }
            Node::Alt(list) => {
                let mut ends = Vec::new();
                for (i, n) in list.iter().enumerate() {
                    if i + 1 == list.len() {
                        self.node(n);
                        break;
                    }
                    let split = self.emit(Inst::Split(0, 0));
                    self.node(n);
                    ends.push(self.emit(Inst::Jmp(0)));
                    self.code[split] = Inst::Split(split as u32 + 1, self.here());
                }
                let end = self.here();
                for e in ends {
                    self.code[e] = Inst::Jmp(end);
                }
            }
            Node::Group { index, node } => {
                let (a, b) = if self.back { (1, 0) } else { (0, 1) };
                self.emit(Inst::Save(index * 2 + a));
                self.node(node);
                self.emit(Inst::Save(index * 2 + b));
            }
            Node::Repeat { node, min, max, greedy, first_group, last_group } => {
                self.repeat(node, *min, *max, *greedy, (*first_group, *last_group))
            }
            Node::Look { node, behind, negate } => {
                let at = self.emit(Inst::Look { negate: *negate, end: 0 });
                let back = std::mem::replace(&mut self.back, *behind);
                self.node(node);
                self.back = back;
                self.emit(Inst::Accept);
                self.code[at] = Inst::Look { negate: *negate, end: self.here() };
            }
            Node::LineStart => {
                self.emit(Inst::LineStart(self.multiline));
            }
            Node::LineEnd => {
                self.emit(Inst::LineEnd(self.multiline));
            }
            Node::Word(expect) => {
                self.emit(Inst::Word { expect: *expect, icase: self.icase && self.unicode });
            }
            Node::BackRef(groups) => {
                let (icase, back) = (self.icase, self.back);
                self.emit(Inst::BackRef { groups: groups.clone().into(), icase, back });
            }
            Node::Modified { node, flags } => {
                let saved = (self.icase, self.multiline, self.dot_all);
                self.icase = flags[0].unwrap_or(self.icase);
                self.multiline = flags[1].unwrap_or(self.multiline);
                self.dot_all = flags[2].unwrap_or(self.dot_all);
                self.node(node);
                (self.icase, self.multiline, self.dot_all) = saved;
            }
        }
    }

    fn repeat(&mut self, node: &Node, min: u32, max: u32, greedy: bool, groups: (u32, u32)) {
        if max == 0 {
            return;
        }
        if !self.back {
            if let Some(m) = self.one(node) {
                self.emit(Inst::Run { m, min, max, greedy });
                return;
            }
        }
        let clear = |c: &mut Self| {
            if groups.1 > groups.0 {
                c.emit(Inst::ClearGroups(groups.0, groups.1));
            }
        };
        let can_be_empty = self.nullable(node);
        if !can_be_empty && min == 0 && (max == u32::MAX || max == 1) {
            // Plain star or option without bookkeeping.
            let split = self.emit(Inst::Split(0, 0));
            clear(self);
            self.node(node);
            if max > 1 {
                self.emit(Inst::Jmp(split as u32));
            }
            let (body, end) = (split as u32 + 1, self.here());
            self.code[split] = if greedy { Inst::Split(body, end) } else { Inst::Split(end, body) };
            return;
        }
        let count = self.registers;
        self.registers += 2;
        self.emit(Inst::SetReg(count));
        let top = self.emit(Inst::Loop { count, min, max, greedy, exit: 0 });
        clear(self);
        self.node(node);
        self.emit(Inst::Next { count, min, top: top as u32 });
        let exit = self.here();
        self.code[top] = Inst::Loop { count, min, max, greedy, exit };
    }

    fn nullable(&self, n: &Node) -> bool {
        match n {
            Node::Char(_) | Node::Any | Node::Class(_) => false,
            Node::Seq(l) => l.iter().all(|n| self.nullable(n)),
            Node::Alt(l) => l.iter().any(|n| self.nullable(n)),
            Node::Group { node, .. } | Node::Modified { node, .. } => self.nullable(node),
            Node::Repeat { node, min, .. } => *min == 0 || self.nullable(node),
            _ => true,
        }
    }

    /// Adds the characters `n` can start with. Returns true if it can match
    /// without consuming anything, so that what follows matters too.
    fn first(&mut self, n: &Node, out: &mut FirstSet) -> bool {
        match n {
            Node::Char(c) => {
                let icase = self.icase;
                case_variants(*c, self.unicode, |v| {
                    if icase || v == *c {
                        match out.low.get_mut(v as usize) {
                            Some(b) => *b = true,
                            None => out.wide = true,
                        }
                    }
                    false
                });
                false
            }
            Node::Any => {
                out.low = [true; 256];
                if !self.dot_all {
                    out.low[10] = false;
                    out.low[13] = false;
                }
                out.wide = true;
                false
            }
            Node::Class(set) => {
                let c = Class::new(set.clone(), self.icase, self.unicode);
                for i in 0..256 {
                    out.low[i] |= c.contains(i as u32);
                }
                out.wide = true;
                false
            }
            Node::Seq(l) => l.iter().all(|n| self.first(n, out)),
            Node::Alt(l) => l.iter().fold(false, |any, n| self.first(n, out) | any),
            Node::Group { node, .. } => self.first(node, out),
            Node::Modified { node, flags } => {
                let saved = (self.icase, self.dot_all);
                self.icase = flags[0].unwrap_or(self.icase);
                self.dot_all = flags[2].unwrap_or(self.dot_all);
                let r = self.first(node, out);
                (self.icase, self.dot_all) = saved;
                r
            }
            Node::Repeat { node, min, max, .. } => *max == 0 || self.first(node, out) || *min == 0,
            Node::BackRef(_) | Node::NamedRef(_) => {
                out.low = [true; 256];
                out.wide = true;
                true
            }
            Node::Empty | Node::Look { .. } | Node::LineStart | Node::LineEnd | Node::Word(_) => true,
        }
    }
}
