//! The rules of OpenType fonts that replace glyphs (`GSUB`) and position them
//! (`GPOS`).

use crate::data::*;
use crate::font::{Face, Table, Tag};

/// A set of glyphs that may give a wrong yes but never a wrong no.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Digest([u64; 3]);

const SHIFTS: [u16; 3] = [4, 0, 9];

impl Digest {
    #[inline]
    pub fn add(&mut self, g: u16) {
        for (m, s) in self.0.iter_mut().zip(SHIFTS) {
            *m |= 1 << (g >> s & 63);
        }
    }
    fn add_range(&mut self, a: u16, b: u16) {
        for (m, s) in self.0.iter_mut().zip(SHIFTS) {
            if b < a {
                continue;
            }
            if (b >> s) - (a >> s) >= 63 {
                *m = !0;
            } else {
                let (from, to) = (1u64 << (a >> s & 63), 1u64 << (b >> s & 63));
                *m |= to.wrapping_add(to.wrapping_sub(from)).wrapping_sub(u64::from(to < from));
            }
        }
    }
    fn add_coverage(&mut self, t: &[u8]) {
        match u16(t, 0) {
            1 => (0..u16(t, 2) as usize).for_each(|i| self.add(u16(t, 4 + i * 2))),
            2 => (0..u16(t, 2) as usize).for_each(|i| self.add_range(u16(t, 4 + i * 6), u16(t, 6 + i * 6))),
            _ => {}
        }
    }
    #[inline]
    pub fn may_have(&self, g: u16) -> bool {
        self.0.iter().zip(SHIFTS).all(|(m, s)| m >> (g >> s & 63) & 1 != 0)
    }
    #[inline]
    fn may_meet(&self, other: &Digest) -> bool {
        self.0.iter().zip(other.0).all(|(a, b)| a & b != 0)
    }
    fn union(&mut self, other: &Digest) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a |= b;
        }
    }
}

/// The position of a glyph within a coverage table.
#[inline]
fn coverage(t: &[u8], g: u16) -> Option<usize> {
    let n = u16(t, 2) as usize;
    match u16(t, 0) {
        1 => search(n, g, |i| u16(t, 4 + i * 2)),
        2 => {
            let (mut lo, mut hi) = (0, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let at = 4 + mid * 6;
                if g > u16(t, at + 2) {
                    lo = mid + 1;
                } else if g < u16(t, at) {
                    hi = mid;
                } else {
                    return Some((u16(t, at + 4) + (g - u16(t, at))) as usize);
                }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn class_of(t: &[u8], g: u16) -> u16 {
    match u16(t, 0) {
        1 => {
            let start = u16(t, 2);
            if g >= start && g - start < u16(t, 4) { u16(t, 6 + (g - start) as usize * 2) } else { 0 }
        }
        2 => {
            let (mut lo, mut hi) = (0, u16(t, 2) as usize);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let at = 4 + mid * 6;
                if g > u16(t, at + 2) {
                    lo = mid + 1;
                } else if g < u16(t, at) {
                    hi = mid;
                } else {
                    return u16(t, at + 4);
                }
            }
            0
        }
        _ => 0,
    }
}

#[derive(Debug)]
struct Subtable {
    at: u32,
    kind: u8,
    digest: Digest,
}

#[derive(Debug)]
struct Lookup {
    flags: u16,
    /// The set of marks that count, if the flags say so.
    marks: u16,
    first: u32,
    count: u16,
    digest: Digest,
    reverse: bool,
}

/// The lookups of a `GSUB` or `GPOS` table.
#[derive(Debug, Default)]
pub(crate) struct Layout {
    lookups: Vec<Lookup>,
    subtables: Vec<Subtable>,
}

impl Layout {
    /// `extension` is the kind of lookup that points at others.
    pub fn new(t: &[u8], extension: u16) -> Self {
        let mut out = Self::default();
        let list_at = u16(t, 8) as usize;
        let list = if list_at == 0 { &[] } else { from(t, list_at) };
        for i in 0..u16(list, 0) as usize {
            let at = list_at + u16(list, 2 + i * 2) as usize;
            let l = from(t, at);
            let (kind, flags, count) = (u16(l, 0), u16(l, 2), u16(l, 4));
            let first = out.subtables.len() as u32;
            let mut digest = Digest::default();
            let mut reverse = false;
            for s in 0..count as usize {
                let mut at = at + u16(l, 6 + s * 2) as usize;
                let mut kind = kind;
                if kind == extension && u16(t, at) == 1 {
                    kind = u16(t, at + 2);
                    at = at.saturating_add(u32(t, at + 4) as usize);
                }
                if out.subtables.len() > 1 << 16 {
                    break;
                }
                reverse = extension == 7 && kind == 8;
                let sub = from(t, at);
                let mut own = Digest::default();
                let context = if extension == 7 { matches!(kind, 5 | 6) } else { matches!(kind, 7 | 8) };
                if context && u16(sub, 0) == 3 {
                    let chain = kind == if extension == 7 { 6 } else { 8 };
                    // The coverage of the first glyph of the sequence.
                    let first = if chain { 4 + u16(sub, 2) as usize * 2 + 2 } else { 6 };
                    own.add_coverage(offset16(sub, first).unwrap_or(&[]));
                } else {
                    own.add_coverage(offset16(sub, 2).unwrap_or(&[]));
                }
                digest.union(&own);
                out.subtables.push(Subtable { at: at.min(t.len()) as u32, kind: kind as u8, digest: own });
            }
            let marks = if flags & 0x10 != 0 { u16(l, 6 + count as usize * 2) } else { 0xffff };
            let count = (out.subtables.len() as u32 - first) as u16;
            out.lookups.push(Lookup { flags, marks, first, count, digest, reverse });
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.lookups.is_empty()
    }
}

/// The part of the table for a script and a language.
pub(crate) fn language_system<'a>(t: &'a [u8], scripts: &[Tag], language: Tag) -> Option<(&'a [u8], Tag)> {
    let list = offset16(t, 4)?;
    let count = u16(list, 0) as usize;
    let standard = [Tag::new(b"DFLT"), Tag::new(b"dflt"), Tag::new(b"latn")];
    let (at, tag) = scripts
        .iter()
        .chain(&standard)
        .find_map(|tag| (0..count).find(|i| u32(list, 2 + i * 6) == tag.0).map(|i| (6 + i * 6, *tag)))?;
    let script = offset16(list, at)?;
    let own = (0..u16(script, 2) as usize)
        .find(|i| u32(script, 4 + i * 6) == language.0)
        .and_then(|i| offset16(script, 8 + i * 6));
    Some((own.or_else(|| offset16(script, 0))?, tag))
}

/// The features of a language: `(tag, index)`, the required one first.
pub(crate) fn features(t: &[u8], system: &[u8]) -> Vec<(Tag, u16)> {
    let Some(list) = offset16(t, 6) else { return Vec::new() };
    let tag = |i: u16| Tag(u32(list, 2 + i as usize * 6));
    let mut out = Vec::new();
    let required = u16(system, 2);
    if required != 0xffff {
        out.push((Tag::default(), required));
    }
    out.extend((0..u16(system, 4) as usize).map(|i| u16(system, 6 + i * 2)).map(|i| (tag(i), i)));
    out
}

/// The lookups of a feature, which can depend on the position on the axes.
pub(crate) fn feature_lookups(t: &[u8], feature: u16, coords: &[f32], mut f: impl FnMut(u16)) {
    let mut table = offset16(t, 6).and_then(|list| offset16(list, 6 + feature as usize * 6)).unwrap_or(&[]);
    if u16(t, 2) >= 1
        && let Some(variations) = offset32(t, 10)
    {
        let applies = |set: &[u8]| {
            (0..u16(set, 0) as usize).all(|i| {
                let Some(c) = offset32(set, 2 + i * 4) else { return false };
                let v = coords.get(u16(c, 2) as usize).copied().unwrap_or(0.0);
                u16(c, 0) == 1 && v >= f2dot14(c, 4) && v <= f2dot14(c, 6)
            })
        };
        for i in 0..u32(variations, 4).min(1000) as usize {
            if !offset32(variations, 8 + i * 8).is_none_or(applies) {
                continue;
            }
            if let Some(s) = offset32(variations, 12 + i * 8)
                && let Some(k) = (0..u16(s, 4) as usize).find(|k| u16(s, 6 + k * 6) == feature)
            {
                table = offset32(s, 8 + k * 6).unwrap_or(&[]);
            }
            break;
        }
    }
    (0..u16(table, 2) as usize).for_each(|i| f(u16(table, 4 + i * 2)));
}

/// Glyph classes of `GDEF`.
pub(crate) const BASE: u8 = 1;
pub(crate) const LIGATURE: u8 = 2;
pub(crate) const MARK: u8 = 3;

pub(crate) mod flag {
    /// Breaking the line before this glyph could change its shape or position.
    pub const UNSAFE: u8 = 1;
    /// Removed, but still in the list.
    pub const GONE: u8 = 2;
    /// An invisible character that rules look past.
    pub const INVISIBLE: u8 = 4;
    /// A zero width non-joiner, which keeps ligatures from forming.
    pub const NON_JOINER: u8 = 8;
    /// Replaced one glyph with others.
    pub const MULTIPLIED: u8 = 16;
    /// `part` is the number of parts of this ligature.
    pub const LIGATED: u8 = 32;
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Info {
    pub glyph: u16,
    pub class: u8,
    pub mark_class: u8,
    pub flags: u8,
    /// Which features apply.
    pub mask: u8,
    /// Marks belong to a part of the ligature with this number.
    pub ligature: u8,
    pub part: u8,
    /// Byte position in the text.
    pub cluster: u32,
    pub cp: u32,
}

impl Info {
    fn parts(&self) -> u8 {
        if self.flags & flag::LIGATED != 0 { self.part.max(1) } else { 1 }
    }
    /// The part of a ligature a mark belongs to.
    fn part_of(&self) -> u8 {
        if self.flags & flag::LIGATED != 0 { 0 } else { self.part }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Pos {
    pub advance: f32,
    pub dx: f32,
    pub dy: f32,
    /// Distance to the glyph this one hangs on.
    pub attached: i32,
    pub cursive: bool,
}

/// A lookup with the glyphs it is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Step {
    pub lookup: u16,
    pub mask: u8,
    /// Which alternate to choose, from 1.
    pub value: u16,
}

pub(crate) struct Applier<'a> {
    pub face: &'a Face,
    pub table: &'a [u8],
    pub layout: &'a Layout,
    pub info: &'a mut Vec<Info>,
    /// Empty while glyphs are replaced.
    pub pos: &'a mut Vec<Pos>,
    pub positioning: bool,
    pub rtl: bool,
    pub ligatures: u8,
    flags: u16,
    marks: u16,
    value: u16,
    depth: u8,
    gone: bool,
    budget: usize,
    all: Digest,
}

const MAX_CONTEXT: usize = 64;

fn visible(g: &Info) -> bool {
    g.flags & flag::INVISIBLE == 0
}

impl<'a> Applier<'a> {
    pub fn new(face: &'a Face, positioning: bool, info: &'a mut Vec<Info>, pos: &'a mut Vec<Pos>, rtl: bool) -> Self {
        let (table, layout) = if positioning { (Table::Gpos, &face.font.gpos) } else { (Table::Gsub, &face.font.gsub) };
        let budget = info.len().saturating_mul(64).max(4096);
        let mut a = Applier {
            face,
            table: face.font.table(table),
            layout,
            info,
            pos,
            positioning,
            rtl,
            ligatures: 0,
            flags: 0,
            marks: 0,
            value: 1,
            depth: 0,
            gone: false,
            budget,
            all: Digest::default(),
        };
        a.survey();
        a
    }

    fn survey(&mut self) {
        self.all = Digest::default();
        for i in self.info.iter() {
            self.all.add(i.glyph);
        }
    }

    pub fn run(&mut self, step: &Step) {
        let layout = self.layout;
        let Some(lookup) = layout.lookups.get(step.lookup as usize) else { return };
        if !lookup.digest.may_meet(&self.all) {
            return;
        }
        (self.flags, self.marks, self.value) = (lookup.flags, lookup.marks, step.value);
        let applies = |s: &Self, i: usize| {
            let g = &s.info[i];
            lookup.digest.may_have(g.glyph) && g.mask & step.mask != 0 && g.flags & flag::GONE == 0 && !s.ignored(g)
        };
        if lookup.reverse {
            for i in (0..self.info.len()).rev() {
                if applies(self, i) {
                    self.apply(lookup, i);
                }
            }
        } else {
            let mut i = 0;
            while i < self.info.len() {
                if applies(self, i)
                    && let Some(next) = self.apply(lookup, i)
                {
                    i = next.max(i + 1);
                } else {
                    i += 1;
                }
            }
        }
        if self.gone {
            self.gone = false;
            self.info.retain(|g| g.flags & flag::GONE == 0);
        }
    }

    #[inline]
    fn ignored(&self, g: &Info) -> bool {
        self.flags & 0xff1e != 0 && self.ignored_slow(g)
    }

    fn ignored_slow(&self, g: &Info) -> bool {
        let f = self.flags;
        match g.class {
            BASE => f & 2 != 0,
            LIGATURE => f & 4 != 0,
            MARK => {
                if f & 8 != 0 {
                    return true;
                }
                if f & 0x10 != 0 {
                    let gdef = self.face.font.table(Table::Gdef);
                    let sets = offset16(gdef, 12).unwrap_or(&[]);
                    let set = offset32(sets, 4 + self.marks as usize * 4).unwrap_or(&[]);
                    return coverage(set, g.glyph).is_none();
                }
                f >> 8 != 0 && f >> 8 != g.mark_class as u16
            }
            _ => false,
        }
    }

    /// The next glyph that counts, if it passes the test.
    #[inline]
    fn find(&self, mut i: usize, forward: bool, context: bool, test: impl Fn(&Info) -> bool) -> Option<usize> {
        loop {
            if forward {
                i += 1;
            } else {
                i = i.wrapping_sub(1);
            }
            let g = self.info.get(i)?;
            if g.flags & flag::GONE != 0 || self.ignored(g) {
                continue;
            }
            if test(g) {
                return Some(i);
            }
            let blocks = g.flags & flag::NON_JOINER != 0 && !context && !self.positioning;
            if g.flags & flag::INVISIBLE == 0 || blocks {
                return None;
            }
        }
    }

    /// Notes that the glyphs from `a` to `b` depend on each other.
    fn connect(&mut self, a: usize, b: usize) {
        let Some(range) = self.info.get_mut(a..=b) else { return };
        let first = range.iter().map(|g| g.cluster).min().unwrap_or(0);
        for g in range {
            if g.cluster != first {
                g.flags |= flag::UNSAFE;
            }
        }
    }

    /// Applies a lookup at a position. Returns where to go on if it did anything.
    fn apply(&mut self, lookup: &Lookup, i: usize) -> Option<usize> {
        let layout = self.layout;
        let g = self.info[i].glyph;
        let first = lookup.first as usize;
        for s in &layout.subtables[first..first + lookup.count as usize] {
            if !s.digest.may_have(g) {
                continue;
            }
            self.budget = self.budget.saturating_sub(1);
            if self.budget == 0 {
                return None;
            }
            let table = self.table;
            let t = from(table, s.at as usize);
            let done = match (self.positioning, s.kind) {
                (false, 1) => self.single(t, i),
                (false, 2) => self.multiple(t, i),
                (false, 3) => self.alternate(t, i),
                (false, 4) => self.ligature(t, i),
                (false, 5) | (true, 7) => self.context(t, i),
                (false, 6) | (true, 8) => self.chain(t, i),
                (false, 8) => self.reverse_chain(t, i),
                (true, 1) => self.adjust(t, i),
                (true, 2) => self.pair(t, i),
                (true, 3) => self.cursive(t, i),
                (true, 4) => self.mark_to_base(t, i),
                (true, 5) => self.mark_to_ligature(t, i),
                (true, 6) => self.mark_to_mark(t, i),
                _ => None,
            };
            if done.is_some() {
                return done;
            }
        }
        None
    }

    // Replacing glyphs.

    fn replace(&mut self, i: usize, glyph: u16) {
        self.face.classify(&mut self.info[i], glyph);
        self.all.add(glyph);
    }

    fn single(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let g = self.info[i].glyph;
        let at = coverage(offset16(t, 2)?, g)?;
        let new = match u16(t, 0) {
            1 => g.wrapping_add(u16(t, 4)),
            2 if at < u16(t, 4) as usize => u16(t, 6 + at * 2),
            _ => return None,
        };
        self.replace(i, new);
        Some(i + 1)
    }

    fn multiple(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let at = coverage(offset16(t, 2)?, self.info[i].glyph)?;
        let seq = offset16(t, 6 + at * 2)?;
        let n = u16(seq, 0) as usize;
        if n == 0 {
            self.info[i].flags |= flag::GONE;
            self.gone = true;
            return Some(i + 1);
        }
        self.budget = self.budget.saturating_sub(n);
        let original = self.info[i];
        self.replace(i, u16(seq, 2));
        if n > 1 {
            let more: Vec<Info> = (0..n)
                .map(|k| {
                    let mut g = original;
                    self.face.classify(&mut g, u16(seq, 2 + k * 2));
                    self.all.add(g.glyph);
                    g.flags |= flag::MULTIPLIED;
                    if original.flags & flag::LIGATED == 0 {
                        g.part = k as u8;
                    }
                    g
                })
                .collect();
            self.info.splice(i..=i, more);
        }
        Some(i + n)
    }

    fn alternate(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let at = coverage(offset16(t, 2)?, self.info[i].glyph)?;
        let set = offset16(t, 6 + at * 2)?;
        if self.value == 0 || self.value > u16(set, 0) {
            return None;
        }
        self.replace(i, u16(set, self.value as usize * 2));
        Some(i + 1)
    }

    fn ligature(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let first = self.info[i];
        let at = coverage(offset16(t, 2)?, first.glyph)?;
        let set = offset16(t, 6 + at * 2)?;
        let mut places = [0usize; MAX_CONTEXT];
        places[0] = i;
        'next: for k in 0..u16(set, 0) as usize {
            let Some(l) = offset16(set, 2 + k * 2) else { continue };
            let n = u16(l, 2) as usize;
            if n == 0 || n > MAX_CONTEXT {
                continue;
            }
            for c in 1..n {
                let want = u16(l, 2 + c * 2);
                let Some(j) = self.find(places[c - 1], true, false, |g| g.glyph == want) else { continue 'next };
                // Marks on different parts of a ligature do not combine.
                let g = &self.info[j];
                if first.ligature != 0 && first.part_of() != 0 {
                    if g.ligature != first.ligature || g.part_of() != first.part_of() {
                        continue 'next;
                    }
                } else if g.ligature != 0 && g.part_of() != 0 && g.ligature != first.ligature {
                    continue 'next;
                }
                places[c] = j;
            }
            self.join(&places[..n], u16(l, 0));
            return Some(places[n - 1] + 1);
        }
        None
    }

    /// Replaces the glyphs at `places` with one.
    fn join(&mut self, places: &[usize], glyph: u16) {
        let (first, last) = (places[0], places[places.len() - 1]);
        if places.len() == 1 {
            return self.replace(first, glyph);
        }
        let only_marks_follow = places[1..].iter().all(|&p| self.info[p].class == MARK);
        let class = self.info[first].class;
        let is_ligature = !(only_marks_follow && matches!(class, BASE | MARK));
        let cluster = self.info[first..=last].iter().map(|g| g.cluster).min().unwrap_or(0);
        let id = if is_ligature {
            self.ligatures = self.ligatures % 255 + 1;
            self.ligatures
        } else {
            0
        };
        let mut last_id = self.info[first].ligature;
        let mut last_parts = self.info[first].parts();
        let mut so_far = last_parts;
        for pair in places.windows(2) {
            for g in &mut self.info[pair[0] + 1..pair[1]] {
                if is_ligature && g.flags & flag::GONE == 0 {
                    let part = if g.part_of() == 0 { last_parts } else { g.part_of() };
                    g.part = so_far - last_parts + part.min(last_parts);
                    g.ligature = id;
                    g.flags &= !flag::LIGATED;
                }
            }
            let g = &mut self.info[pair[1]];
            last_id = g.ligature;
            last_parts = g.parts();
            so_far = so_far.saturating_add(last_parts);
            g.flags |= flag::GONE;
        }
        if class != MARK && last_id != 0 {
            for g in &mut self.info[last + 1..] {
                if g.ligature != last_id || g.part_of() == 0 {
                    break;
                }
                g.part = so_far - last_parts + g.part.min(last_parts);
                g.ligature = id;
            }
        }
        for g in &mut self.info[first..=last] {
            g.cluster = cluster;
        }
        self.gone = true;
        self.replace(first, glyph);
        let has_class = self.face.has_classes();
        let g = &mut self.info[first];
        if is_ligature {
            g.ligature = id;
            g.part = so_far;
            g.flags |= flag::LIGATED;
            if !has_class {
                g.class = LIGATURE;
            }
        } else if !has_class {
            g.class = class;
        }
    }

    fn reverse_chain(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let at = coverage(offset16(t, 2)?, self.info[i].glyph)?;
        let before = u16(t, 4) as usize;
        let after_at = 6 + before * 2;
        let after = u16(t, after_at) as usize;
        let out = after_at + 2 + after * 2;
        if at >= u16(t, out) as usize {
            return None;
        }
        let covers = |at: usize| move |g: &Info| offset16(t, at).is_some_and(|c| coverage(c, g.glyph).is_some());
        let (mut a, mut b) = (i, i);
        for k in 0..before {
            a = self.find(a, false, true, covers(6 + k * 2))?;
        }
        for k in 0..after {
            b = self.find(b, true, true, covers(after_at + 2 + k * 2))?;
        }
        self.connect(a, b);
        self.replace(i, u16(t, out + 2 + at * 2));
        Some(i + 1)
    }

    // Rules that depend on the glyphs around.

    fn context(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let g = self.info[i].glyph;
        match u16(t, 0) {
            1 => {
                let at = coverage(offset16(t, 2)?, g)?;
                let set = offset16(t, 6 + at * 2)?;
                self.rules(set, i, false, |v, g| g.glyph == v, |v, g| g.glyph == v, |v, g| g.glyph == v)
            }
            2 => {
                coverage(offset16(t, 2)?, g)?;
                let classes = offset16(t, 4)?;
                let class = class_of(classes, g);
                let set = offset16(t, 8 + class as usize * 2).filter(|_| class < u16(t, 6))?;
                let test = |v, g: &Info| class_of(classes, g.glyph) == v;
                self.rules(set, i, false, test, test, test)
            }
            3 => {
                let (n, records) = (u16(t, 2) as usize, u16(t, 4) as usize);
                let covers =
                    |at: usize| move |g: &Info| offset16(t, at).is_some_and(|c| coverage(c, g.glyph).is_some());
                if n == 0 || n > MAX_CONTEXT || !covers(6)(&self.info[i]) {
                    return None;
                }
                let mut places = [i; MAX_CONTEXT];
                for k in 1..n {
                    places[k] = self.find(places[k - 1], true, false, covers(6 + k * 2))?;
                }
                self.connect(i, places[n - 1]);
                Some(self.nested(&places[..n], from(t, 6 + n * 2), records))
            }
            _ => None,
        }
    }

    fn chain(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let g = self.info[i].glyph;
        match u16(t, 0) {
            1 => {
                let at = coverage(offset16(t, 2)?, g)?;
                let set = offset16(t, 6 + at * 2)?;
                self.rules(set, i, true, |v, g| g.glyph == v, |v, g| g.glyph == v, |v, g| g.glyph == v)
            }
            2 => {
                coverage(offset16(t, 2)?, g)?;
                let [before, input, after] = [4, 6, 8].map(|at| offset16(t, at).unwrap_or(&[]));
                let class = class_of(input, g);
                let set = offset16(t, 12 + class as usize * 2).filter(|_| class < u16(t, 10))?;
                self.rules(
                    set,
                    i,
                    true,
                    |v, g| class_of(before, g.glyph) == v,
                    |v, g| class_of(input, g.glyph) == v,
                    |v, g| class_of(after, g.glyph) == v,
                )
            }
            3 => {
                let before = u16(t, 2) as usize;
                let input_at = 4 + before * 2;
                let n = u16(t, input_at) as usize;
                let after_at = input_at + 2 + n * 2;
                let after = u16(t, after_at) as usize;
                let records_at = after_at + 2 + after * 2;
                let covers =
                    |at: usize| move |g: &Info| offset16(t, at).is_some_and(|c| coverage(c, g.glyph).is_some());
                if n == 0 || n > MAX_CONTEXT || !covers(input_at + 2)(&self.info[i]) {
                    return None;
                }
                let mut places = [i; MAX_CONTEXT];
                for k in 1..n {
                    places[k] = self.find(places[k - 1], true, false, covers(input_at + 2 + k * 2))?;
                }
                let (mut a, mut b) = (i, places[n - 1]);
                for k in 0..before {
                    a = self.find(a, false, true, covers(4 + k * 2))?;
                }
                for k in 0..after {
                    b = self.find(b, true, true, covers(after_at + 2 + k * 2))?;
                }
                self.connect(a, b);
                Some(self.nested(&places[..n], from(t, records_at + 2), u16(t, records_at) as usize))
            }
            _ => None,
        }
    }

    /// Tries the rules of a set in turn.
    fn rules(
        &mut self,
        set: &[u8],
        i: usize,
        chain: bool,
        is_before: impl Fn(u16, &Info) -> bool,
        is_input: impl Fn(u16, &Info) -> bool,
        is_after: impl Fn(u16, &Info) -> bool,
    ) -> Option<usize> {
        let mut places = [i; MAX_CONTEXT];
        'next: for k in 0..u16(set, 0) as usize {
            let Some(rule) = offset16(set, 2 + k * 2) else { continue };
            let mut at = 0;
            let mut before = 0;
            if chain {
                before = u16(rule, 0) as usize;
                at = 2 + before * 2;
            }
            let n = u16(rule, at) as usize;
            if n == 0 || n > MAX_CONTEXT {
                continue;
            }
            let input_at = at + 2;
            at = input_at + (n - 1) * 2;
            let (mut records, mut after, mut after_at) = (0, 0, 0);
            if chain {
                after = u16(rule, at) as usize;
                after_at = at + 2;
                at = after_at + after * 2;
            } else {
                // The number of records comes before the glyphs.
                records = u16(rule, 2) as usize;
                at += 2;
            }
            let input_at = if chain { input_at } else { 4 };
            for c in 1..n {
                let want = u16(rule, input_at + (c - 1) * 2);
                match self.find(places[c - 1], true, false, |g| is_input(want, g)) {
                    Some(j) => places[c] = j,
                    None => continue 'next,
                }
            }
            let (mut a, mut b) = (i, places[n - 1]);
            for c in 0..before {
                let want = u16(rule, 2 + c * 2);
                match self.find(a, false, true, |g| is_before(want, g)) {
                    Some(j) => a = j,
                    None => continue 'next,
                }
            }
            for c in 0..after {
                let want = u16(rule, after_at + c * 2);
                match self.find(b, true, true, |g| is_after(want, g)) {
                    Some(j) => b = j,
                    None => continue 'next,
                }
            }
            if chain {
                records = u16(rule, at) as usize;
                at += 2;
            }
            self.connect(a, b);
            return Some(self.nested(&places[..n], from(rule, at), records));
        }
        None
    }

    /// Applies other lookups at some of the matched glyphs. Returns the end of the
    /// match.
    fn nested(&mut self, places: &[usize], records: &[u8], count: usize) -> usize {
        let end = places[places.len() - 1] + 1;
        if self.depth >= 6 {
            return end;
        }
        let mut places = places.to_vec();
        let mut end = end;
        let saved = (self.flags, self.marks, self.value);
        self.depth += 1;
        let layout = self.layout;
        for r in 0..count {
            let (place, lookup) = (u16(records, r * 4) as usize, u16(records, r * 4 + 2) as usize);
            let (Some(&i), Some(lookup)) = (places.get(place), layout.lookups.get(lookup)) else { continue };
            if self.info[i].flags & flag::GONE != 0 {
                continue;
            }
            (self.flags, self.marks) = (lookup.flags, lookup.marks);
            self.value = 1;
            let before = self.info.len();
            if self.ignored(&self.info[i]) {
                continue;
            }
            self.apply(lookup, i);
            let added = self.info.len() - before;
            if added > 0 {
                for p in &mut places {
                    if *p > i {
                        *p += added;
                    }
                }
                for k in 0..added {
                    places.insert(place + 1 + k, i + 1 + k);
                }
                end += added;
            }
            // Glyphs that became part of a ligature do not count any more.
            let info = &*self.info;
            places.retain(|&p| info[p].flags & flag::GONE == 0);
        }
        self.depth -= 1;
        (self.flags, self.marks, self.value) = saved;
        end
    }

    // Positioning glyphs.

    /// A number that can vary with the axes. `t` is what the offset is relative to.
    fn device(&self, t: &[u8], at: usize) -> f32 {
        if self.face.positions.is_empty() {
            return 0.0;
        }
        let Some(d) = offset16(t, at) else { return 0.0 };
        if u16(d, 4) != 0x8000 {
            return 0.0;
        }
        let gdef = self.face.font.table(Table::Gdef);
        self.face.positions.delta(offset32(gdef, 14).unwrap_or(&[]), u16(d, 0), u16(d, 2))
    }

    /// Reads a value record and adds it to a glyph. Returns whether it held
    /// anything but zeros.
    fn add_value(&mut self, t: &[u8], mut at: usize, format: u16, i: usize) -> bool {
        let mut v = [0.0; 4];
        for (k, v) in v.iter_mut().enumerate() {
            if format & 1 << k != 0 {
                *v = i16(t, at) as f32;
                at += 2;
            }
        }
        for (k, v) in v.iter_mut().enumerate() {
            if format & 0x10 << k != 0 {
                *v += self.device(t, at);
                at += 2;
            }
        }
        let p = &mut self.pos[i];
        p.dx += v[0];
        p.dy += v[1];
        p.advance += v[2];
        v != [0.0; 4]
    }

    fn adjust(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let at = coverage(offset16(t, 2)?, self.info[i].glyph)?;
        let format = u16(t, 4);
        let size = format.count_ones() as usize * 2;
        match u16(t, 0) {
            1 => self.add_value(t, 6, format, i),
            2 if at < u16(t, 6) as usize => self.add_value(t, 8 + at * size, format, i),
            _ => return None,
        };
        Some(i + 1)
    }

    fn pair(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let at = coverage(offset16(t, 2)?, self.info[i].glyph)?;
        let j = self.find(i, true, true, visible)?;
        let (f1, f2) = (u16(t, 4), u16(t, 6));
        let (s1, s2) = (f1.count_ones() as usize * 2, f2.count_ones() as usize * 2);
        let second = self.info[j].glyph;
        // Offsets within the values are relative to `base`.
        let (base, values) = match u16(t, 0) {
            1 => {
                let set = offset16(t, 10 + at * 2)?;
                let size = 2 + s1 + s2;
                let k = search(u16(set, 0) as usize, second, |k| u16(set, 2 + k * size))?;
                (set, 4 + k * size)
            }
            2 => {
                let c1 = class_of(offset16(t, 8)?, self.info[i].glyph) as usize;
                let c2 = class_of(offset16(t, 10)?, second) as usize;
                let (n1, n2) = (u16(t, 12) as usize, u16(t, 14) as usize);
                if c1 >= n1 || c2 >= n2 {
                    return None;
                }
                (t, 16 + (c1 * n2 + c2) * (s1 + s2))
            }
            _ => return None,
        };
        let first = self.add_value(base, values, f1, i);
        let second = f2 != 0 && self.add_value(base, values + s1, f2, j);
        if first || second {
            self.connect(i, j);
        }
        Some(if f2 != 0 { j + 1 } else { j })
    }

    fn anchor(&self, t: &[u8]) -> (f32, f32) {
        let (mut x, mut y) = (i16(t, 2) as f32, i16(t, 4) as f32);
        if u16(t, 0) == 3 {
            x += self.device(t, 6);
            y += self.device(t, 8);
        }
        (x, y)
    }

    fn cursive(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let cover = offset16(t, 2)?;
        let entry = offset16(t, 6 + coverage(cover, self.info[i].glyph)? * 4)?;
        let p = self.find(i, false, true, visible)?;
        let exit = offset16(t, 8 + coverage(cover, self.info[p].glyph)? * 4)?;
        self.connect(p, i);
        let ((entry_x, entry_y), (exit_x, exit_y)) = (self.anchor(entry), self.anchor(exit));
        if self.rtl {
            let d = exit_x + self.pos[p].dx;
            self.pos[p].advance -= d;
            self.pos[p].dx -= d;
            self.pos[i].advance = entry_x + self.pos[i].dx;
        } else {
            self.pos[p].advance = exit_x + self.pos[p].dx;
            let d = entry_x + self.pos[i].dx;
            self.pos[i].advance -= d;
            self.pos[i].dx -= d;
        }
        // One of them hangs on the other, depending on where the baseline stays.
        let (child, parent, dy) = if self.flags & 1 != 0 { (p, i, entry_y - exit_y) } else { (i, p, exit_y - entry_y) };
        self.reverse_links(child, parent);
        self.pos[child].attached = parent as i32 - child as i32;
        self.pos[child].cursive = true;
        self.pos[child].dy = dy;
        if self.pos[parent].attached == -self.pos[child].attached {
            self.pos[parent].attached = 0;
        }
        Some(i + 1)
    }

    /// Turns a chain of links around so that `i` becomes free.
    fn reverse_links(&mut self, i: usize, new_parent: usize) {
        let mut chain = vec![i];
        while let p = self.pos[chain[chain.len() - 1]]
            && p.attached != 0
            && p.cursive
            && chain.len() < 1000
        {
            let next = (chain[chain.len() - 1] as i32 + p.attached) as usize;
            if next == new_parent || next >= self.pos.len() {
                break;
            }
            chain.push(next);
        }
        for k in (1..chain.len()).rev() {
            let (child, parent) = (chain[k - 1], chain[k]);
            self.pos[parent].attached = child as i32 - parent as i32;
            self.pos[parent].cursive = true;
            self.pos[parent].dy = -self.pos[child].dy;
        }
        self.pos[i].attached = 0;
    }

    /// Hangs mark `i` on glyph `j`.
    fn attach(
        &mut self,
        marks: &[u8],
        mark: usize,
        anchors: &[u8],
        anchor_at: usize,
        i: usize,
        j: usize,
    ) -> Option<usize> {
        let mark_anchor = offset16(marks, 4 + mark * 4)?;
        let base = offset16(anchors, anchor_at)?;
        let ((mx, my), (bx, by)) = (self.anchor(mark_anchor), self.anchor(base));
        self.connect(j, i);
        let p = &mut self.pos[i];
        p.dx = bx - mx;
        p.dy = by - my;
        p.attached = j as i32 - i as i32;
        p.cursive = false;
        Some(i + 1)
    }

    /// The nearest glyph before that is not a mark.
    fn base_before(&mut self, i: usize) -> Option<usize> {
        let saved = self.flags;
        self.flags = 8;
        let mut at = i;
        let found = loop {
            let Some(j) = self.find(at, false, true, visible) else { break None };
            // Of the glyphs that replace one, marks belong to the first.
            let g = &self.info[j];
            let follows = g.flags & flag::MULTIPLIED != 0
                && g.part_of() != 0
                && j > 0
                && self.info[j - 1].flags & flag::MULTIPLIED != 0
                && self.info[j - 1].class != MARK
                && self.info[j - 1].ligature == g.ligature
                && self.info[j - 1].part_of() + 1 == g.part_of();
            if !follows {
                break Some(j);
            }
            at = j;
        };
        self.flags = saved;
        found
    }

    fn mark_to_base(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let mark = coverage(offset16(t, 2)?, self.info[i].glyph)?;
        let j = self.base_before(i)?;
        let base = coverage(offset16(t, 4)?, self.info[j].glyph)?;
        let (classes, marks, bases) = (u16(t, 6) as usize, offset16(t, 8)?, offset16(t, 10)?);
        let class = u16(marks, 2 + mark * 4) as usize;
        if class >= classes {
            return None;
        }
        self.attach(marks, mark, bases, 2 + (base * classes + class) * 2, i, j)
    }

    fn mark_to_ligature(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let mark = coverage(offset16(t, 2)?, self.info[i].glyph)?;
        let j = self.base_before(i)?;
        let lig = coverage(offset16(t, 4)?, self.info[j].glyph)?;
        let (classes, marks, ligatures) = (u16(t, 6) as usize, offset16(t, 8)?, offset16(t, 10)?);
        let ligature = offset16(ligatures, 2 + lig * 2)?;
        let parts = u16(ligature, 0) as usize;
        let class = u16(marks, 2 + mark * 4) as usize;
        if class >= classes || parts == 0 {
            return None;
        }
        let (m, l) = (&self.info[i], &self.info[j]);
        let part = if l.ligature != 0 && l.ligature == m.ligature && m.part_of() > 0 {
            parts.min(m.part_of() as usize)
        } else {
            parts
        };
        self.attach(marks, mark, ligature, 2 + ((part - 1) * classes + class) * 2, i, j)
    }

    fn mark_to_mark(&mut self, t: &[u8], i: usize) -> Option<usize> {
        let mark = coverage(offset16(t, 2)?, self.info[i].glyph)?;
        let saved = self.flags;
        self.flags &= !0xe;
        let before = self.find(i, false, true, visible);
        self.flags = saved;
        let j = before?;
        let (a, b) = (self.info[i], self.info[j]);
        if b.class != MARK {
            return None;
        }
        let together = if a.ligature == b.ligature {
            a.ligature == 0 || a.part_of() == b.part_of()
        } else {
            (a.ligature > 0 && a.part_of() == 0) || (b.ligature > 0 && b.part_of() == 0)
        };
        if !together {
            return None;
        }
        let base = coverage(offset16(t, 4)?, b.glyph)?;
        let (classes, marks, bases) = (u16(t, 6) as usize, offset16(t, 8)?, offset16(t, 10)?);
        let class = u16(marks, 2 + mark * 4) as usize;
        if class >= classes {
            return None;
        }
        self.attach(marks, mark, bases, 2 + (base * classes + class) * 2, i, j)
    }
}

/// Resolves where glyphs that hang on others end up.
pub(crate) fn finish(pos: &mut [Pos], rtl: bool) {
    fn settle(pos: &mut [Pos], i: usize, rtl: bool, depth: usize) {
        let Pos { attached, cursive, .. } = pos[i];
        if attached == 0 || depth > 256 {
            return;
        }
        pos[i].attached = 0;
        let j = (i as i32 + attached) as usize;
        if j >= pos.len() {
            return;
        }
        settle(pos, j, rtl, depth + 1);
        pos[i].dy += pos[j].dy;
        if cursive {
            return;
        }
        pos[i].dx += pos[j].dx;
        if rtl {
            let sum: f32 = pos[(j + 1).min(i + 1)..i + 1].iter().map(|p| p.advance).sum();
            pos[i].dx += sum;
        } else {
            let sum: f32 = pos[j.min(i)..i].iter().map(|p| p.advance).sum();
            pos[i].dx -= sum;
        }
    }
    for i in 0..pos.len() {
        settle(pos, i, rtl, 0);
    }
}

/// Kerning of old fonts, for one pair of glyphs.
pub(crate) fn kerning(kern: &[u8], a: u16, b: u16) -> f32 {
    let mut at = 4;
    let mut sum = 0.0;
    for _ in 0..u16(kern, 2).min(16) {
        let (len, coverage) = (u16(kern, at + 2) as usize, u16(kern, at + 4));
        if coverage & 0xff07 == 1 {
            let t = from(kern, at + 6);
            let key = (a as u32) << 16 | b as u32;
            if let Some(i) = search(u16(t, 0) as usize, key, |i| u32(t, 8 + i * 6)) {
                sum += i16(t, 12 + i * 6) as f32;
            }
        }
        at += len.max(6);
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests() {
        let mut d = Digest::default();
        d.add_range(100, 130);
        d.add(5000);
        assert!((100..=130).all(|g| d.may_have(g)) && d.may_have(5000));
        assert!(!d.may_have(300) && !d.may_have(20000));
        let mut wide = Digest::default();
        wide.add_range(60, 70);
        assert!((60..=70).all(|g| wide.may_have(g)));
        assert!(!wide.may_have(200));
        assert!(!wide.may_meet(&{
            let mut o = Digest::default();
            o.add(1000);
            o
        }));
    }
}
