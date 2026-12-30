//! The backtracking matcher.
//!
//! Choice points and undo records for captures and loop registers share one
//! explicit stack, so deep backtracking costs heap rather than native stack.

use super::compile::{Inst, One, canonicalize};
use super::{Program, TooComplex, UNSET};
use crate::string::StrView;

enum Entry {
    Choice {
        pc: u32,
        pos: u32,
    },
    Capture {
        slot: u32,
        old: u32,
    },
    Reg {
        slot: u32,
        old: u32,
    },
    /// A greedy single-character run that can still give characters back.
    Run {
        pc: u32,
        pos: u32,
        min: u32,
    },
    /// A lazy run at instruction `pc` that can still take `left` more.
    Lazy {
        pc: u32,
        pos: u32,
        left: u32,
    },
}

/// Buffers reused between matches.
#[derive(Default)]
pub struct Scratch {
    stack: Vec<Entry>,
    caps: Vec<u32>,
    regs: Vec<u32>,
    steps: u64,
}

impl Scratch {
    /// Start and end offsets of each group after a successful match.
    pub fn captures(&self) -> &[u32] {
        &self.caps
    }
}

const MAX_STEPS: u64 = 1 << 28;
const MAX_STACK: usize = 32 << 20;

trait Input: Copy {
    fn len(self) -> usize;
    fn unit(self, i: usize) -> u32;
}

impl Input for &[u8] {
    #[inline(always)]
    fn len(self) -> usize {
        <[u8]>::len(self)
    }
    #[inline(always)]
    fn unit(self, i: usize) -> u32 {
        self[i] as u32
    }
}

impl Input for &[u16] {
    #[inline(always)]
    fn len(self) -> usize {
        <[u16]>::len(self)
    }
    #[inline(always)]
    fn unit(self, i: usize) -> u32 {
        self[i] as u32
    }
}

struct Matcher<'a, I> {
    p: &'a Program,
    s: I,
    m: &'a mut Scratch,
}

impl Program {
    /// Finds the first match at or after `start` (exactly at `start` if sticky).
    pub fn exec(&self, s: StrView<'_>, start: usize, sticky: bool, m: &mut Scratch) -> Result<bool, TooComplex> {
        m.steps = 0;
        match s {
            StrView::Latin1(b) => Matcher { p: self, s: b, m }.search(start, sticky),
            StrView::Wide(w) => Matcher { p: self, s: w, m }.search(start, sticky),
        }
    }
}

impl<I: Input> Matcher<'_, I> {
    fn search(&mut self, start: usize, sticky: bool) -> Result<bool, TooComplex> {
        let n = self.s.len();
        self.m.regs.clear();
        self.m.regs.resize(self.p.registers, 0);
        let mut at = start;
        loop {
            if !sticky {
                if let Some(f) = &self.p.first {
                    while at < n {
                        let u = self.s.unit(at);
                        if if u < 256 { f.low[u as usize] } else { f.wide } {
                            break;
                        }
                        at += 1;
                    }
                    if at >= n {
                        return Ok(false);
                    }
                }
            }
            if self.p.anchored && at > 0 {
                return Ok(false);
            }
            self.m.stack.clear();
            self.m.caps.clear();
            self.m.caps.resize(self.p.groups * 2, UNSET);
            if self.run(0, at)?.is_some() {
                return Ok(true);
            }
            if sticky || at >= n {
                return Ok(false);
            }
            at += if self.p.unicode { self.next(at).1 - at } else { 1 };
        }
    }

    /// The character starting at `i` and the offset after it.
    #[inline(always)]
    fn next(&self, i: usize) -> (u32, usize) {
        let u = self.s.unit(i);
        if self.p.unicode && u & 0xfc00 == 0xd800 && i + 1 < self.s.len() {
            let lo = self.s.unit(i + 1);
            if lo & 0xfc00 == 0xdc00 {
                return (0x10000 + ((u - 0xd800) << 10) + (lo - 0xdc00), i + 2);
            }
        }
        (u, i + 1)
    }
    /// The character ending at `i` and the offset where it starts.
    #[inline(always)]
    fn prev(&self, i: usize) -> (u32, usize) {
        let u = self.s.unit(i - 1);
        if self.p.unicode && u & 0xfc00 == 0xdc00 && i > 1 {
            let hi = self.s.unit(i - 2);
            if hi & 0xfc00 == 0xd800 {
                return (0x10000 + ((hi - 0xd800) << 10) + (u - 0xdc00), i - 2);
            }
        }
        (u, i - 1)
    }
    #[inline(always)]
    fn matches(&self, m: One, c: u32) -> bool {
        match m {
            One::Char(x) => c == x,
            One::CharI(x) => c == x || canonicalize(c, self.p.unicode) == x,
            One::Class(k) => self.p.classes[k as usize].contains(c),
            One::Any => true,
            One::NotNewline => !matches!(c, 10 | 13 | 0x2028 | 0x2029),
        }
    }
    fn is_word_at(&self, i: usize, icase: bool) -> bool {
        let c = self.s.unit(i);
        (c < 0x80 && ((c as u8).is_ascii_alphanumeric() || c == '_' as u32)) || (icase && (c == 0x17f || c == 0x212a))
    }
    fn is_newline(&self, i: usize) -> bool {
        matches!(self.s.unit(i), 10 | 13 | 0x2028 | 0x2029)
    }

    fn set_capture(&mut self, slot: u32, v: u32) {
        let old = std::mem::replace(&mut self.m.caps[slot as usize], v);
        if old != v {
            self.m.stack.push(Entry::Capture { slot, old });
        }
    }
    fn set_reg(&mut self, slot: u32, v: u32) {
        let old = std::mem::replace(&mut self.m.regs[slot as usize], v);
        if old != v {
            self.m.stack.push(Entry::Reg { slot, old });
        }
    }

    /// Consumes up to `max` characters matching `m` from `pos`.
    #[inline]
    fn take(&self, m: One, pos: usize, max: u32) -> (usize, u32) {
        let (n, mut at, mut count) = (self.s.len(), pos, 0);
        while count < max && at < n {
            let (c, next) = self.next(at);
            if !self.matches(m, c) {
                break;
            }
            at = next;
            count += 1;
        }
        (at, count)
    }

    /// Runs from `pc` until `Accept`, returning the end position. On failure
    /// the stack is back at its original height with all effects undone.
    fn run(&mut self, pc: usize, pos: usize) -> Result<Option<usize>, TooComplex> {
        let base = self.m.stack.len();
        let n = self.s.len();
        let p = self.p;
        let (mut pc, mut pos) = (pc, pos);
        'step: loop {
            self.m.steps += 1;
            if self.m.stack.len() > MAX_STACK || self.m.steps > MAX_STEPS {
                return Err(TooComplex);
            }
            let ok = match &p.code[pc] {
                Inst::One(m) => {
                    if pos < n {
                        let (c, next) = self.next(pos);
                        let hit = self.matches(*m, c);
                        if hit {
                            pos = next;
                        }
                        hit
                    } else {
                        false
                    }
                }
                Inst::OneBack(m) => {
                    if pos > 0 {
                        let (c, prev) = self.prev(pos);
                        let hit = self.matches(*m, c);
                        if hit {
                            pos = prev;
                        }
                        hit
                    } else {
                        false
                    }
                }
                Inst::Run { m, min, max, greedy } => {
                    let (at, count) = self.take(*m, pos, if *greedy { *max } else { *min });
                    if count < *min {
                        false
                    } else {
                        if *greedy && count > *min {
                            // The least position to give back down to.
                            let low = if *min == 0 { pos } else { self.take(*m, pos, *min).0 };
                            self.m.stack.push(Entry::Run { pc: pc as u32, pos: at as u32, min: low as u32 });
                        } else if !*greedy && max > min {
                            self.m.stack.push(Entry::Lazy { pc: pc as u32, pos: at as u32, left: max - min });
                        }
                        pos = at;
                        true
                    }
                }
                Inst::Split(a, b) => {
                    self.m.stack.push(Entry::Choice { pc: *b, pos: pos as u32 });
                    pc = *a as usize;
                    continue 'step;
                }
                Inst::Jmp(t) => {
                    pc = *t as usize;
                    continue 'step;
                }
                Inst::Save(slot) => {
                    self.set_capture(*slot, pos as u32);
                    true
                }
                Inst::ClearGroups(from, to) => {
                    for slot in from * 2..to * 2 {
                        self.set_capture(slot, UNSET);
                    }
                    true
                }
                Inst::SetReg(r) => {
                    self.set_reg(*r, 0);
                    true
                }
                Inst::Loop { count, min, max, greedy, exit } => {
                    let done = self.m.regs[*count as usize];
                    if done >= *max {
                        pc = *exit as usize;
                        continue 'step;
                    }
                    if done >= *min {
                        if *greedy {
                            self.m.stack.push(Entry::Choice { pc: *exit, pos: pos as u32 });
                        } else {
                            // Retrying enters the body.
                            self.m.stack.push(Entry::Lazy { pc: pc as u32, pos: pos as u32, left: 0 });
                            pc = *exit as usize;
                            continue 'step;
                        }
                    }
                    self.set_reg(count + 1, pos as u32);
                    true
                }
                Inst::Next { count, min, top } => {
                    let done = self.m.regs[*count as usize];
                    if done >= *min && self.m.regs[*count as usize + 1] == pos as u32 {
                        false
                    } else {
                        self.set_reg(*count, done.saturating_add(1));
                        pc = *top as usize;
                        continue 'step;
                    }
                }
                Inst::LineStart(multi) => pos == 0 || (*multi && self.is_newline(pos - 1)),
                Inst::LineEnd(multi) => pos == n || (*multi && self.is_newline(pos)),
                Inst::Word { expect, icase } => {
                    let a = pos > 0 && self.is_word_at(pos - 1, *icase);
                    let b = pos < n && self.is_word_at(pos, *icase);
                    (a != b) == *expect
                }
                Inst::Look { negate, end } => {
                    let height = self.m.stack.len();
                    let found = self.run(pc + 1, pos)?.is_some();
                    if found {
                        if *negate {
                            self.unwind(height);
                            false
                        } else {
                            // Commit: drop alternatives but remember how to undo captures.
                            let mut keep = height;
                            for i in height..self.m.stack.len() {
                                if let Entry::Capture { .. } | Entry::Reg { .. } = self.m.stack[i] {
                                    self.m.stack.swap(keep, i);
                                    keep += 1;
                                }
                            }
                            self.m.stack.truncate(keep);
                            pc = *end as usize;
                            continue 'step;
                        }
                    } else if *negate {
                        pc = *end as usize;
                        continue 'step;
                    } else {
                        false
                    }
                }
                Inst::BackRef { groups, icase, back } => {
                    let range = groups.iter().find_map(|&g| {
                        let (a, b) = (self.m.caps[g as usize * 2], self.m.caps[g as usize * 2 + 1]);
                        (a != UNSET && b != UNSET).then_some((a as usize, b as usize))
                    });
                    match range {
                        None => true,
                        Some((a, b)) => {
                            let len = b - a;
                            let fits = if *back { pos >= len } else { pos + len <= n };
                            let from = if *back { pos.wrapping_sub(len) } else { pos };
                            let same = fits
                                && (0..len).all(|i| {
                                    let (x, y) = (self.s.unit(a + i), self.s.unit(from + i));
                                    x == y
                                        || (*icase
                                            && canonicalize(x, self.p.unicode) == canonicalize(y, self.p.unicode))
                                });
                            if same {
                                pos = if *back { from } else { pos + len };
                            }
                            same
                        }
                    }
                }
                Inst::Accept => return Ok(Some(pos)),
            };
            if ok {
                pc += 1;
                continue;
            }
            // Backtrack.
            loop {
                if self.m.stack.len() == base {
                    return Ok(None);
                }
                match self.m.stack.pop() {
                    None => return Ok(None),
                    Some(Entry::Choice { pc: c, pos: q }) => {
                        pc = c as usize;
                        pos = q as usize;
                        continue 'step;
                    }
                    Some(Entry::Capture { slot, old }) => self.m.caps[slot as usize] = old,
                    Some(Entry::Reg { slot, old }) => self.m.regs[slot as usize] = old,
                    Some(Entry::Run { pc: c, pos: q, min }) => {
                        let mut at = self.prev(q as usize).1;
                        // Skip ends the next literal cannot follow.
                        if let Inst::One(One::Char(want)) = &p.code[c as usize + 1] {
                            if *want < 0x10000 {
                                while at > min as usize && self.s.unit(at) != *want {
                                    at = self.prev(at).1;
                                }
                            }
                        }
                        if at > min as usize {
                            self.m.stack.push(Entry::Run { pc: c, pos: at as u32, min });
                        }
                        pc = c as usize + 1;
                        pos = at;
                        continue 'step;
                    }
                    Some(Entry::Lazy { pc: c, pos: q, left }) => match &p.code[c as usize] {
                        Inst::Run { m, .. } => {
                            let (at, count) = self.take(*m, q as usize, 1);
                            if count == 1 {
                                if left > 1 {
                                    let left = if left == u32::MAX { left } else { left - 1 };
                                    self.m.stack.push(Entry::Lazy { pc: c, pos: at as u32, left });
                                }
                                pc = c as usize + 1;
                                pos = at;
                                continue 'step;
                            }
                        }
                        Inst::Loop { count, .. } => {
                            self.set_reg(count + 1, q);
                            pc = c as usize + 1;
                            pos = q as usize;
                            continue 'step;
                        }
                        _ => {}
                    },
                }
            }
        }
    }

    /// Undoes everything above a stack height.
    fn unwind(&mut self, height: usize) {
        while self.m.stack.len() > height {
            match self.m.stack.pop() {
                Some(Entry::Capture { slot, old }) => self.m.caps[slot as usize] = old,
                Some(Entry::Reg { slot, old }) => self.m.regs[slot as usize] = old,
                _ => {}
            }
        }
    }
}
