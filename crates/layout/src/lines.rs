//! Lines: breaks inline content into them and places everything in each.

use crate::Pass;
use crate::block::{moved_by_height, static_place};
use crate::content::{Inline, ItemKind, ROOT, Shaped, has_edges};
use crate::fonts::{FontInfo, Heights};
use crate::fragment::{Edge, Fragment, Line, LineItem, Pending};
use crate::px::{Area, Pos, Px, Sides, pos};
use crate::space::{Frame, Space, border, length, margins, padding};
use crate::tree::{BoxId, Kind, Node, Part};
use std::rc::Rc;
use tb_css::properties::Style;
use tb_css::types::text::TabSize;
use tb_css::types::{
    Overflow, Position, TextAlign, TextAlignLast, TextOverflow, VerticalAlign, WhiteSpaceCollapse, WrapStyle,
};
use tb_dom::names;
use tb_text::{Kind as RunKind, Run, shape_simple};

/// The part of the content for one line.
#[derive(Clone, Copy, Debug)]
struct Cut {
    start: u32,
    end: u32,
    extras: (u32, u32),
    forced: bool,
    hyphen: bool,
}

#[derive(Debug)]
enum What {
    Text(Rc<Run>),
    Open,
    Close,
    Child(Rc<Fragment>, Sides),
    Out(BoxId),
}

/// Something in a line with its place.
#[derive(Debug)]
struct Piece {
    what: What,
    parent: u32,
    level: u8,
    x: Px,
    width: Px,
}

/// The vertical place of an inline box: its baseline relative to that of its group.
#[derive(Clone, Copy, Debug)]
struct Shift {
    index: u32,
    down: Px,
    group: usize,
}

/// Boxes that are aligned together: with the baseline, or the top or bottom of the line,
/// or with the text around by how high all of them are.
#[derive(Clone, Copy, Debug)]
struct Group {
    up: Px,
    down: Px,
    at: VerticalEdge,
    /// Where the baseline is relative to that of another group.
    outer: (usize, Px),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum VerticalEdge {
    Baseline,
    Top,
    Bottom,
    /// Half of the height of small letters above the baseline.
    Middle(Px),
    /// The height of the text around.
    TextTop(Px),
    TextBottom(Px),
}

/// What stays the same for all lines of a block.
struct Setting<'a> {
    inline: &'a Inline,
    shaped: &'a Shaped,
    style: &'a Rc<Style>,
    font: Rc<FontInfo>,
    /// The width for the content, and the height if it is known.
    width: Px,
    height: Option<Px>,
    indent: Px,
    /// Margin, border and padding of each inline box.
    edges: Vec<(Sides, Sides)>,
    children: Vec<Option<(Rc<Fragment>, Sides)>>,
    widths: Vec<Px>,
}

/// Where the last line has ended.
#[derive(Default)]
struct Cursor {
    item: usize,
    run: usize,
    extra: u32,
    open: Vec<u32>,
}

/// Distributes the height of a line around the characters.
fn lead(h: &Heights, line: Px) -> (Px, Px) {
    let half = Px::new(((line - h.ascent - h.descent).f() / 2.0).floor());
    let up = h.ascent + half;
    (up, line - up)
}

impl Pass<'_> {
    pub(crate) fn font_of(&self, n: &Node) -> Rc<FontInfo> {
        self.fonts.get(&n.style, n.language)
    }

    /// How far the first line is moved in. Lines after a block are not the first.
    fn indent(&self, n: &Node, width: Px) -> Px {
        let first = |p: BoxId| {
            let p = self.tree.get(p);
            let l = &p.children;
            let i = l.iter().find(|c| !self.tree.get(**c).is_out_of_flow());
            p.kind != Kind::Block || i.is_none_or(|i| std::ptr::eq(self.tree.get(*i), n))
        };
        let is_first = n.part != Part::Anonymous || n.parent.is_none_or(first);
        if is_first { length(&n.style.text.indent, width) } else { Px::ZERO }
    }

    /// Smallest and preferred width of the content.
    pub(crate) fn inline_sizes(&self, id: BoxId, inline: &Inline) -> (Px, Px) {
        let node = self.tree.get(id);
        let shaped = inline.shaped(&node.style, &self.font_of(node));
        let extra = |i: u32| -> (Px, Px) {
            let item = &inline.items[i as usize];
            match item.kind {
                ItemKind::Atomic(b) => self.contribution(b),
                ItemKind::Open | ItemKind::Close => {
                    let b = &inline.boxes[item.parent as usize];
                    let s = &b.style;
                    if b.is_cut(item.kind) {
                        return (Px::ZERO, Px::ZERO);
                    }
                    let e = margins(s, Px::ZERO) + border(s) + padding(s, Px::ZERO);
                    let left = (item.kind == ItemKind::Open) != s.is_rtl();
                    let w = if left { e.left } else { e.right };
                    (w, w)
                }
                _ => (Px::ZERO, Px::ZERO),
            }
        };
        let indent = self.indent(node, Px::ZERO);
        let (mut min, mut max) = (Px::ZERO, Px::ZERO);
        let mut line = indent;
        // Text is added up as it is when lines are made, so that it fits exactly.
        let mut sum = 0.0;
        let mut start = 0;
        // Edges after the last word of an element are added to its widest word.
        let mut texts = inline.items.iter().filter(|i| i.kind == ItemKind::Text && i.end > i.start).peekable();
        let mut widest = Px::ZERO;
        for (i, s) in shaped.segments.iter().enumerate() {
            let mut width = s.width;
            if s.has_tab {
                width = self.measure(inline, shaped, &node.style, start, s.end, (line + Px::new(sum)).f()).0;
            }
            let (mut small, mut large, mut after) = (Px::ZERO, Px::ZERO, Px::ZERO);
            for e in s.extras.0..s.extras.1 {
                let (a, b) = extra(shaped.extras[e as usize]);
                small += a;
                large += b;
                if inline.items[shaped.extras[e as usize] as usize].start >= s.end - u32::from(s.must) {
                    after += a.not_negative();
                }
            }
            let text = Px::up(if s.shrinks { s.smallest } else { width - s.trail });
            // Only the last element with text in here.
            let mut changed = false;
            while texts.next_if(|t| t.end < s.end - u32::from(s.must)).is_some() {
                changed = true;
            }
            widest = match changed {
                true if texts.peek().is_some_and(|t| t.start > start) => Px::ZERO,
                true => text,
                false => widest.max(text),
            };
            min = min.max(small + text + if i == 0 { indent } else { Px::ZERO });
            if !after.is_zero() {
                min = min.max(widest + after);
            }
            sum += width;
            line += large;
            max = max.max(line + Px::up(sum - s.trail + s.kept));
            if s.must {
                (line, sum) = (Px::ZERO, 0.0);
            }
            start = s.end;
        }
        (min.not_negative(), max.max(min))
    }

    /// The width of a part of the text at a place in the line, and of spaces at its end.
    fn measure(&self, inline: &Inline, shaped: &Shaped, block: &Rc<Style>, from: u32, to: u32, x: f32) -> (f32, f32) {
        let (from, to) = (from as usize, to as usize);
        let bytes = inline.text.as_bytes();
        let (mut width, mut trail) = (0.0, 0.0);
        let first = shaped.runs.partition_point(|r| r.end <= from);
        for r in shaped.runs[first..].iter().take_while(|r| r.start < to) {
            match r.kind {
                RunKind::Tab => {
                    width += self.tab(inline, shaped, block, r, x + width);
                    trail = 0.0;
                }
                RunKind::Text => {
                    for (start, _, w) in r.clusters() {
                        if start >= from && start < to {
                            width += w;
                            trail = if bytes[start] == b' ' { trail + w } else { 0.0 };
                        }
                    }
                }
                _ => trail = 0.0,
            }
        }
        (width, trail)
    }

    /// How wide a tab is that begins at `x`.
    fn tab(&self, inline: &Inline, shaped: &Shaped, block: &Rc<Style>, r: &Run, x: f32) -> f32 {
        let item = inline.items.iter().find(|i| i.end as usize > r.start && i.end > i.start);
        let style = item.map_or(block, |i| inline.style(i.parent, block));
        let t = &shaped.styles[r.style];
        let face = t.fonts.primary();
        let space = face.advance(face.font.glyph(32)) * t.size;
        let every = match &style.text.tab_size {
            TabSize::Spaces(n) => n * (space + t.letter_spacing + t.word_spacing),
            TabSize::Length(l) => l.resolve(0.0),
        };
        if every <= 0.0 {
            return 0.0;
        }
        let to_next = every - x.rem_euclid(every);
        // Next to nothing would look like a mistake.
        if to_next < space / 2.0 { to_next + every } else { to_next }
    }

    /// Lays out the lines of a block and returns the height of all.
    pub(crate) fn layout_lines(&self, f: &mut Fragment, id: BoxId, inline: &Inline, frame: &Frame, start: Pos) -> Px {
        let node = self.tree.get(id);
        let style = &node.style;
        let font = self.font_of(node);
        let shaped = inline.shaped(style, &font).clone();
        let width = frame.inner();
        let edges: Vec<(Sides, Sides)> = inline
            .boxes
            .iter()
            .map(|b| (margins(&b.style, width), border(&b.style) + padding(&b.style, width)))
            .collect();
        let mut children = Vec::with_capacity(shaped.extras.len());
        let mut widths = Vec::with_capacity(shaped.extras.len());
        for e in &shaped.extras {
            let item = &inline.items[*e as usize];
            let mut child = None;
            let w = match item.kind {
                ItemKind::Atomic(b) => {
                    let m = margins(&self.tree.get(b).style, width);
                    let part = self.layout(b, Space::new(width, frame.percent_height()).shrink());
                    let w = part.size.w + m.across();
                    child = Some((part, m));
                    w
                }
                k @ (ItemKind::Open | ItemKind::Close) if inline.boxes[item.parent as usize].is_cut(k) => Px::ZERO,
                ItemKind::Open | ItemKind::Close => {
                    let (m, inner) = &edges[item.parent as usize];
                    let left = (item.kind == ItemKind::Open) != inline.boxes[item.parent as usize].style.is_rtl();
                    if left { m.left + inner.left } else { m.right + inner.right }
                }
                _ => Px::ZERO,
            };
            children.push(child);
            widths.push(w);
        }
        f.inside_uses_height |= inline.boxes.iter().any(|b| moved_by_height(&b.style));
        let indent = self.indent(node, width);
        let height = frame.percent_height();
        let set = Setting { inline, shaped: &shaped, style, font, width, height, indent, edges, children, widths };
        let mut cuts = self.cut(&set, width);
        if style.text.wrap_style == WrapStyle::Balance && (2..=6).contains(&cuts.len()) {
            cuts = self.balance(&set, cuts);
        }
        let clamp =
            style.boxes.line_clamp.0.map(|n| n as usize).filter(|_| style.boxes.overflow_y != Overflow::Visible);
        let mut cursor = Cursor::default();
        let mut top = start.y;
        let last = cuts.len().saturating_sub(1);
        let mut height = Px::ZERO;
        for (n, cut) in cuts.iter().enumerate() {
            let cut_off = clamp.is_some_and(|c| f.lines.len() + 1 == c && n < last);
            let ended = clamp.is_some_and(|c| f.lines.len() >= c);
            let line = self.place(&set, cut, &mut cursor, f, pos(start.x, top), n == 0, n == last, cut_off);
            if let Some(line) = line {
                top = line.area.y1;
                f.lines.push(line);
                if !ended {
                    height = top - start.y;
                }
            }
        }
        f.first_baseline = f.lines.first().map(|l| l.baseline);
        let visible = clamp.map_or(f.lines.len(), |c| c.min(f.lines.len()));
        f.last_baseline = f.lines[..visible].last().map(|l| l.baseline);
        self.place_in_boxes(f, &set);
        height
    }

    /// Finds the narrowest width with the same number of lines.
    fn balance(&self, set: &Setting, cuts: Vec<Cut>) -> Vec<Cut> {
        let (mut low, mut high) = (set.width.half().f(), set.width.f());
        let lines = cuts.len();
        let mut best = cuts;
        while high - low > 1.0 {
            let middle = (low + high) / 2.0;
            let c = self.cut(set, Px::new(middle));
            if c.len() <= lines {
                (best, high) = (c, middle);
            } else {
                low = middle;
            }
        }
        best
    }

    /// Decides what goes into each line.
    fn cut(&self, set: &Setting, width: Px) -> Vec<Cut> {
        let segments = &set.shaped.segments;
        let extra = |r: std::ops::Range<u32>| -> f32 {
            set.widths[r.start as usize..r.end as usize].iter().map(|w| w.f()).sum()
        };
        // What is rounded for every piece of a line may add up to a little more.
        let limit = width.f() + 0.02;
        let mut out: Vec<Cut> = Vec::new();
        let (mut i, mut start, mut first_extra) = (0, 0u32, 0u32);
        while i < segments.len() {
            let first = i;
            let mut x = if out.is_empty() { set.indent.f() } else { 0.0 };
            // Positions without the spaces at the end.
            let mut before: Vec<f32> = Vec::new();
            let mut done = None;
            let (from, from_extra) = (start, first_extra);
            while i < segments.len() {
                let s = &segments[i];
                let own = i == first;
                let begin = if own { from } else { segments[i - 1].end };
                let inside = own && i > 0 && begin > segments[i - 1].end || own && i == 0 && begin > 0;
                let (w, trail) = if s.has_tab || inside {
                    self.measure(set.inline, set.shaped, set.style, begin, s.end, x)
                } else {
                    (s.width, s.trail)
                };
                let extras = if own { from_extra } else { s.extras.0 }..s.extras.1;
                let e = extra(extras.clone());
                // Edges after the last word count unless they are negative.
                let after = extras.clone().rev().take_while(|e| {
                    set.inline.items[set.shaped.extras[*e as usize] as usize].start >= s.end - u32::from(s.must)
                });
                let after: f32 = after.map(|e| set.widths[e as usize].f()).sum();
                // Those after a demanded break do not.
                let beyond = extras
                    .clone()
                    .rev()
                    .take_while(|e| s.must && set.inline.items[set.shaped.extras[*e as usize] as usize].start >= s.end);
                let beyond: f32 = beyond.map(|e| set.widths[e as usize].f()).sum();
                if x + e + w - trail - after.min(0.0) - beyond.max(0.0) > limit {
                    if !own {
                        break;
                    }
                    if s.emergency && w > 0.0 {
                        let (at, used) = self.break_word(set, begin, s.end, x, extras, limit);
                        if at < s.end {
                            let c =
                                Cut { start: from, end: at, extras: (from_extra, used), forced: false, hyphen: false };
                            done = Some(c);
                            (start, first_extra) = (at, used);
                            break;
                        }
                    }
                }
                x += e + w;
                before.push(x - trail);
                i += 1;
                if s.must {
                    break;
                }
            }
            if let Some(c) = done {
                out.push(c);
                continue;
            }
            // A hyphen has to fit too.
            if i < segments.len() && !segments[i - 1].must {
                let hyphen = |k: usize| segments[k].hyphen;
                let mut k = i;
                while k - 1 > first
                    && hyphen(k - 1)
                    && before[k - 1 - first] + self.hyphen(set, segments[k - 1].end).width > limit
                {
                    k -= 1;
                }
                i = k;
            }
            let last = &segments[i - 1];
            out.push(Cut {
                start: from,
                end: last.end,
                extras: (from_extra, last.extras.1),
                forced: last.must,
                hyphen: last.hyphen && i < segments.len(),
            });
            (start, first_extra) = (last.end, last.extras.1);
        }
        // Nothing follows the last break.
        out
    }

    /// Breaks within a word that is too long for a line of its own. Returns where, and how
    /// many of the extras come before.
    fn break_word(
        &self,
        set: &Setting,
        from: u32,
        to: u32,
        mut x: f32,
        extras: std::ops::Range<u32>,
        limit: f32,
    ) -> (u32, u32) {
        let (begin, end) = (from as usize, to as usize);
        let mut next = extras.start;
        let runs = &set.shaped.runs;
        let first = runs.partition_point(|r| r.end <= begin);
        // The last place for a break, and whether it is too late already.
        let mut last: Option<(u32, u32)> = None;
        let mut full = false;
        let bytes = set.inline.text.as_bytes();
        for r in runs[first..].iter().take_while(|r| r.start < end) {
            for (start, _, w) in r.clusters() {
                if start < begin || start >= end {
                    continue;
                }
                let mut taken = next;
                while taken < extras.end {
                    let item = &set.inline.items[set.shaped.extras[taken as usize] as usize];
                    if item.start as usize > start {
                        break;
                    }
                    x += set.widths[taken as usize].f();
                    taken += 1;
                    // Closing tags belong to what comes before.
                    if item.kind == ItemKind::Close {
                        next = taken;
                        full |= x > limit;
                    }
                }
                if full && let Some(found) = last {
                    return found;
                }
                if start > begin && bytes[start] != b' ' && set.inline.can_split(start, set.style) {
                    last = Some((start as u32, next));
                }
                // Spaces at the end can stick out.
                full |= x + w > limit && bytes[start] != b' ';
                if full && let Some(found) = last {
                    return found;
                }
                next = taken;
                x += w;
            }
        }
        // Edges after the word can be what is too much.
        x += set.widths[next as usize..extras.end as usize].iter().map(|w| w.f()).sum::<f32>();
        match last {
            Some(found) if x > limit => found,
            _ => (to, extras.end),
        }
    }

    fn hyphen(&self, set: &Setting, at: u32) -> Rc<Run> {
        let item = set.inline.items.iter().find(|i| i.end >= at && i.kind == ItemKind::Text);
        let font = item.map_or(&set.font, |i| set.inline.font(i.parent, &set.font));
        let text = if font.text.fonts.primary().font.glyph(0x2010) != 0 { "\u{2010}" } else { "-" };
        let mut runs = shape_simple(text, &font.text);
        runs.truncate(1);
        Rc::new(runs.pop().expect("one character"))
    }

    /// Collects what is in a line in the order of the text.
    fn collect(&self, set: &Setting, cut: &Cut, cursor: &mut Cursor, clipped: bool) -> Vec<Piece> {
        let (inline, shaped) = (set.inline, set.shaped);
        let text = &inline.text;
        let mut end = cut.end as usize;
        if text[..end].ends_with('\n') && end > cut.start as usize {
            end -= 1;
        }
        // The space at the end of a line vanishes.
        while end > cut.start as usize && text.as_bytes()[end - 1] == b' ' {
            let i = inline.items.partition_point(|i| (i.end as usize) < end);
            let item = inline.items[i..].iter().find(|i| i.end > i.start);
            let style = item.map_or(set.style, |i| inline.style(i.parent, set.style));
            if !matches!(style.text.collapse, WhiteSpaceCollapse::Collapse | WhiteSpaceCollapse::PreserveBreaks) {
                break;
            }
            end -= 1;
        }
        let mut out: Vec<Piece> = Vec::new();
        let mut x = Px::ZERO;
        let base = shaped.base;
        while cursor.item < inline.items.len() {
            let index = cursor.item;
            let item = &inline.items[index];
            if item.kind == ItemKind::Text {
                if item.start >= cut.end {
                    break;
                }
                let (from, to) = (item.start.max(cut.start) as usize, (item.end as usize).min(end));
                while cursor.run < shaped.runs.len() && shaped.runs[cursor.run].end <= from {
                    cursor.run += 1;
                }
                let mut r = cursor.run;
                while r < shaped.runs.len() && shaped.runs[r].start < to {
                    let run = &shaped.runs[r];
                    r += 1;
                    let mut run = match run.kind {
                        RunKind::Text if run.start >= from && run.end <= to => run.clone(),
                        RunKind::Text | RunKind::Tab => Rc::new(run.slice(text, &shaped.styles, from, to)),
                        _ => continue,
                    };
                    if run.kind == RunKind::Tab {
                        let w = self.tab(inline, shaped, set.style, &run, x.f());
                        Rc::make_mut(&mut run).width = w;
                    }
                    let width = Px::up(run.width);
                    out.push(Piece { level: run.level, what: What::Text(run), parent: item.parent, x, width });
                    x += width;
                }
                if item.end > cut.end {
                    break;
                }
                cursor.item += 1;
                continue;
            }
            // Other items are in the order of the extras.
            if cursor.extra >= cut.extras.1 {
                break;
            }
            let e = cursor.extra as usize;
            cursor.extra += 1;
            cursor.item += 1;
            let width = set.widths[e];
            let (what, level) = match item.kind {
                ItemKind::Open => {
                    cursor.open.push(item.parent);
                    (What::Open, base)
                }
                ItemKind::Close => {
                    cursor.open.pop();
                    (What::Close, base)
                }
                ItemKind::Out(b) => (What::Out(b), base),
                _ => {
                    let Some((part, m)) = &set.children[e] else { continue };
                    let run = shaped.runs.partition_point(|r| r.end <= item.start as usize);
                    let level = shaped.runs.get(run).map_or(base, |r| r.level);
                    (What::Child(part.clone(), *m), level)
                }
            };
            out.push(Piece { what, parent: item.parent, level, x, width });
            x += width;
        }
        if cut.hyphen && !clipped {
            let run = self.hyphen(set, cut.end);
            let last = out.iter().rev().find(|p| matches!(p.what, What::Text(_)));
            let (parent, level) = last.map_or((ROOT, base), |p| (p.parent, p.level));
            out.push(Piece { width: Px::up(run.width), what: What::Text(run), parent, level, x });
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn place(
        &self,
        set: &Setting,
        cut: &Cut,
        cursor: &mut Cursor,
        f: &mut Fragment,
        at: Pos,
        is_first: bool,
        is_last: bool,
        clipped: bool,
    ) -> Option<Line> {
        let inline = set.inline;
        let continued = cursor.open.clone();
        let mut pieces = self.collect(set, cut, cursor, clipped);
        let rtl = set.style.is_rtl();
        let empty = !cut.forced
            && !pieces.iter().any(|p| match p.what {
                What::Text(_) | What::Child(..) => true,
                What::Open => {
                    let b = &inline.boxes[p.parent as usize];
                    has_edges(&b.style) && !b.continued
                }
                What::Close => {
                    let b = &inline.boxes[p.parent as usize];
                    has_edges(&b.style) && !b.continues
                }
                What::Out(_) => false,
            });
        if empty {
            for p in &pieces {
                if let What::Out(id) = p.what {
                    let (x, edges) = static_place(&self.tree.get(id).style, set.width, rtl);
                    f.pending.push(Pending { id, at: at + pos(x, Px::ZERO), edges, inline: p.parent });
                }
            }
            return None;
        }

        // From left to right.
        let order = if set.shaped.mixed || set.shaped.base == 1 {
            visual_order(inline, &pieces, &continued, set.shaped.base)
        } else {
            (0..pieces.len()).collect()
        };
        let indent = if is_first { set.indent } else { Px::ZERO };
        let available = set.width - indent;
        let mut used: Px = pieces.iter().map(|p| p.width).sum();
        let hanging = self.hanging(set, &pieces, cut);
        let align = self.alignment(set.style, is_last || cut.forced, rtl);
        if align == TextAlign::Justify && !clipped && used - hanging < available {
            self.justify(set, &mut pieces, available - (used - hanging));
            used = pieces.iter().map(|p| p.width).sum();
        }
        let ellipsis = clipped
            || set.style.boxes.text_overflow == TextOverflow::Ellipsis
                && set.style.boxes.overflow_x != Overflow::Visible
                && used - hanging > available;
        let free = available - (used - hanging);
        // Lines that are too wide stick out where the text ends.
        let mut x = at.x
            + match align {
                TextAlign::Right if rtl => free,
                TextAlign::Right => free.not_negative(),
                TextAlign::Center if rtl && free < Px::ZERO => free,
                TextAlign::Center => free.not_negative().half(),
                _ if rtl => free.min(Px::ZERO),
                _ => Px::ZERO,
            };
        if !rtl {
            x += indent;
        }
        // Spaces that hang are on the left of text from right to left.
        if rtl {
            x -= hanging;
        }
        let left = x;
        for i in &order {
            pieces[*i].x = x;
            x += pieces[*i].width;
        }
        // What is left out keeps its place but is not shown.
        let hidden = if ellipsis { self.shorten(set, &mut pieces, &order, at.x) } else { Vec::new() };

        // Heights.
        let mut groups = vec![Group { up: Px::ZERO, down: Px::ZERO, at: VerticalEdge::Baseline, outer: (0, Px::ZERO) }];
        let mut shifts: Vec<Shift> = Vec::new();
        let strut = lead(&set.font.heights, set.font.line_height());
        (groups[0].up, groups[0].down) = strut;
        let include = |groups: &mut Vec<Group>, s: Shift, up: Px, down: Px| {
            let g = &mut groups[s.group];
            g.up = g.up.max(up - s.down);
            g.down = g.down.max(down + s.down);
        };
        let root = Shift { index: ROOT, down: Px::ZERO, group: 0 };
        // Boxes have numbers in the order in which they are opened.
        let find = |shifts: &[Shift], b: u32| shifts.binary_search_by_key(&b, |s| s.index).map_or(root, |i| shifts[i]);
        let mut boxes: Vec<u32> = continued.clone();
        boxes.extend(pieces.iter().filter(|p| matches!(p.what, What::Open)).map(|p| p.parent));
        debug_assert!(boxes.is_sorted());
        for b in &boxes {
            let own = &inline.boxes[*b as usize];
            let parent = find(&shifts, own.parent);
            let (up, down) = lead(&own.font.heights, own.font.line_height());
            let s = self.shift(set, &own.style, own.parent, parent, own.font.line_height(), &mut groups, *b);
            include(&mut groups, s, up, down);
            shifts.push(s);
        }
        let mut child_shifts: Vec<(usize, Shift)> = Vec::new();
        for (i, p) in pieces.iter().enumerate() {
            match &p.what {
                What::Text(run) => {
                    // Fonts that stand in for others can be higher.
                    let font = inline.font(p.parent, &set.font);
                    if font.line.is_none() && run.face.id != font.text.fonts.primary().id {
                        let h = Heights::of(&run.face, run.size);
                        let (up, down) = lead(&h, h.normal_line());
                        include(&mut groups, find(&shifts, p.parent), up, down);
                    }
                }
                What::Child(part, m) => {
                    let n = self.tree.get(part.id);
                    let base = self.baseline(n, part);
                    let up = base.unwrap_or(part.size.h + m.bottom) + m.top;
                    let down = part.size.h + m.down() - up;
                    let parent = find(&shifts, p.parent);
                    let line = self.font_of(n).line_height();
                    let s = self.shift(set, &n.style, p.parent, parent, line, &mut groups, u32::MAX - 1);
                    include(&mut groups, s, up, down);
                    child_shifts.push((i, Shift { down: s.down - up + m.top, ..s }));
                }
                _ => {}
            }
        }
        // From the inside out, as the whole height of the inner ones counts.
        for i in (1..groups.len()).rev() {
            let Group { up, down, at, outer } = groups[i];
            let by = match at {
                VerticalEdge::Middle(half_x) => (up - down).half() - half_x,
                VerticalEdge::TextTop(ascent) => up - ascent,
                VerticalEdge::TextBottom(descent) => descent - down,
                _ => continue,
            };
            let by = outer.1 + by;
            groups[i].outer.1 = by;
            let g = &mut groups[outer.0];
            g.up = g.up.max(up - by);
            g.down = g.down.max(down + by);
        }
        let (mut up, mut down) = (groups[0].up, groups[0].down);
        for g in &groups[1..] {
            let missing = (g.up + g.down - (up + down)).not_negative();
            match g.at {
                VerticalEdge::Bottom => up += missing,
                VerticalEdge::Top => down += missing,
                _ => {}
            }
        }
        let baseline = at.y + up;
        let bottom = baseline + down;
        let base_of = |s: Shift| {
            let (mut y, mut group) = (s.down, s.group);
            loop {
                let g = &groups[group];
                match g.at {
                    VerticalEdge::Baseline => return y + baseline,
                    VerticalEdge::Top => return y + at.y + g.up,
                    VerticalEdge::Bottom => return y + bottom - g.down,
                    _ => (y, group) = (y + g.outer.1, g.outer.0),
                }
            }
        };

        // Moves by a relative position of the boxes around.
        let mut moves: Vec<(u32, Pos)> = Vec::new();
        let moved = |moves: &[(u32, Pos)], b: u32| {
            moves.binary_search_by_key(&b, |m| m.0).map_or(Pos::default(), |i| moves[i].1)
        };
        for b in &boxes {
            let own = &inline.boxes[*b as usize];
            let outer = moved(&moves, own.parent);
            let by = crate::block::relative_offset(&own.style, set.width, set.height, rtl);
            moves.push((*b, outer + by));
        }
        let moved = |b: u32| moved(&moves, b);

        let area = Area { x0: left, y0: at.y, x1: x, y1: bottom };
        let mut line =
            Line { area, baseline, start: cut.start, end: cut.end, forced: cut.forced || is_last, items: Vec::new() };
        // Parts of inline boxes, from the outside in.
        let mut ranges = vec![(usize::MAX, 0); boxes.len()];
        for (at, i) in order.iter().enumerate() {
            let mut b = pieces[*i].parent;
            while b != ROOT {
                if let Ok(k) = boxes.binary_search(&b) {
                    ranges[k] = (at.min(ranges[k].0), at + 1);
                }
                b = inline.boxes[b as usize].parent;
            }
        }
        for (b, (from, to)) in boxes.iter().zip(ranges) {
            let part = order.get(from..to).unwrap_or_default();
            self.place_box(set, &mut line, *b, &pieces, part, base_of(find(&shifts, *b)), moved(*b));
        }
        line.items.sort_by_key(|i| match i {
            LineItem::Box { index, .. } => *index,
            _ => 0,
        });
        let mut items: Vec<LineItem> = Vec::with_capacity(pieces.len() + line.items.len());
        let mut own = std::mem::take(&mut line.items).into_iter().peekable();
        let mut child = child_shifts.iter();
        let mut is_hidden = vec![false; if hidden.is_empty() { 0 } else { pieces.len() }];
        for i in hidden {
            is_hidden[i] = true;
        }
        let is_hidden = |i: usize| is_hidden.get(i) == Some(&true);
        for (i, p) in pieces.into_iter().enumerate() {
            // Boxes come before what is in them.
            let inside = |b: u32| {
                let mut at = p.parent;
                while at != ROOT {
                    if at == b {
                        return true;
                    }
                    at = inline.boxes[at as usize].parent;
                }
                false
            };
            while let Some(LineItem::Box { index, .. }) = own.peek()
                && inside(*index)
            {
                items.extend(own.next());
            }
            match p.what {
                What::Text(run) if !is_hidden(i) => {
                    let y = base_of(find(&shifts, p.parent));
                    items.push(LineItem::Text { parent: p.parent, at: pos(p.x, y) + moved(p.parent), run });
                }
                What::Child(part, m) => {
                    let Some((_, s)) = child.next() else { continue };
                    if is_hidden(i) {
                        continue;
                    }
                    let n = self.tree.get(part.id);
                    let place = pos(p.x + m.left, base_of(*s)) + moved(p.parent);
                    let place = place + crate::block::relative_offset(&n.style, set.width, set.height, rtl);
                    items.push(LineItem::Child(f.children.len() as u32));
                    let from = f.pending.len();
                    f.push(place, part);
                    f.pending[from..].iter_mut().for_each(|q| q.inline = p.parent);
                }
                What::Out(id) => {
                    let own = &self.tree.get(id).style;
                    let (place, edges) = if own.was_inline {
                        let edge = if rtl { Edge::End } else { Edge::Start };
                        (pos(p.x, at.y) + moved(p.parent), (edge, Edge::Start))
                    } else {
                        // Below the line if there is something before it.
                        let any = items.iter().any(|i| matches!(i, LineItem::Text { .. } | LineItem::Child(_)));
                        let (x, edges) = static_place(own, set.width, rtl);
                        (pos(at.x + x, if any { bottom } else { at.y }), edges)
                    };
                    f.pending.push(Pending { id, at: place, edges, inline: p.parent });
                }
                _ => {}
            }
        }
        items.extend(own);
        line.items = items;
        Some(line)
    }

    /// The baseline of a box in a line, if it has one that counts.
    fn baseline(&self, n: &Node, part: &Fragment) -> Option<Px> {
        match n.kind {
            Kind::Block if n.style.is_scroll_container() => {
                let e = self.doc.element(n.node).map_or(names::EMPTY, |e| e.name);
                if matches!(e, names::BUTTON | names::INPUT) { part.last_baseline } else { None }
            }
            Kind::Block => part.last_baseline,
            // What is scrolled cannot have it outside.
            _ if n.style.is_scroll_container() => part.first_baseline.map(|b| b.within(Px::ZERO, part.size.h)),
            _ => part.first_baseline,
        }
    }

    /// Where an inline box or a child is relative to its parent.
    #[allow(clippy::too_many_arguments)]
    fn shift(
        &self,
        set: &Setting,
        s: &Style,
        parent: u32,
        outer: Shift,
        line: Px,
        groups: &mut Vec<Group>,
        index: u32,
    ) -> Shift {
        let font = set.inline.font(parent, &set.font);
        let size = font.text.size;
        let by = match &s.boxes.vertical_align {
            VerticalAlign::Baseline => Px::ZERO,
            VerticalAlign::Sub => Px::new(size / 5.0 + 1.0),
            VerticalAlign::Super => -Px::new(size / 3.0 + 1.0),
            VerticalAlign::Length(l) => -length(l, line),
            other => {
                let at = match other {
                    VerticalAlign::Middle => VerticalEdge::Middle(Px::near(font.half_x)),
                    VerticalAlign::TextTop => VerticalEdge::TextTop(font.heights.ascent),
                    VerticalAlign::TextBottom => VerticalEdge::TextBottom(font.heights.descent),
                    VerticalAlign::Top => VerticalEdge::Top,
                    _ => VerticalEdge::Bottom,
                };
                groups.push(Group { up: Px::MIN, down: Px::MIN, at, outer: (outer.group, outer.down) });
                return Shift { index, down: Px::ZERO, group: groups.len() - 1 };
            }
        };
        Shift { index, down: outer.down + by, group: outer.group }
    }

    /// Adds the parts of an inline box to a line. `order` has the pieces from the first to the last
    /// that belong to it, from left to right.
    #[allow(clippy::too_many_arguments)]
    fn place_box(&self, set: &Setting, line: &mut Line, b: u32, pieces: &[Piece], order: &[usize], y: Px, by: Pos) {
        let inline = set.inline;
        let own = &inline.boxes[b as usize];
        let (m, _) = &set.edges[b as usize];
        let inner = border(&own.style) + padding(&own.style, set.width);
        let rtl = own.style.is_rtl();
        let within = |mut p: u32| {
            while p != ROOT && p != b {
                p = inline.boxes[p as usize].parent;
            }
            p == b
        };
        let (y0, y1) = (y - own.font.heights.ascent - inner.top, y + own.font.heights.descent + inner.bottom);
        let mut range: Option<(Px, Px, bool, bool)> = None;
        let mut flush = |r: &mut Option<(Px, Px, bool, bool)>| {
            if let Some((x0, x1, left, right)) = r.take() {
                let area = Area { x0, y0, x1: x1.max(x0), y1 }.moved(by);
                line.items.push(LineItem::Box { index: b, area, first: left, last: right });
            }
        };
        for i in order {
            let p = &pieces[*i];
            if !within(p.parent) || matches!(p.what, What::Out(_)) {
                if !matches!(p.what, What::Out(_)) {
                    flush(&mut range);
                }
                continue;
            }
            let (mut x0, mut x1) = (p.x, p.x + p.width);
            let (mut left, mut right) = (false, false);
            // The margin is not part of the box.
            let edge = match p.what {
                What::Open if p.parent == b && !own.continued => Some(true),
                What::Close if p.parent == b && !own.continues => Some(false),
                _ => None,
            };
            if let Some(open) = edge {
                if open != rtl {
                    x0 += m.left;
                    left = true;
                } else {
                    x1 -= m.right;
                    right = true;
                }
            }
            range = Some(match range {
                Some((a, _, l, r)) => (a, x1, l || left, r || right),
                None => (x0, x1, left, right),
            });
        }
        flush(&mut range);
    }

    /// Positions boxes within inline boxes that have a position themselves.
    fn place_in_boxes(&self, f: &mut Fragment, set: &Setting) {
        let inline = set.inline;
        if !inline.boxes.iter().any(|b| b.style.boxes.position != Position::Static) {
            return;
        }
        let mut rest = Vec::new();
        let mut waiting = std::mem::take(&mut f.pending);
        while let Some(p) = waiting.pop() {
            let mut around = p.inline;
            while around != ROOT && inline.boxes[around as usize].style.boxes.position == Position::Static {
                around = inline.boxes[around as usize].parent;
            }
            if around == ROOT || self.tree.get(p.id).style.boxes.position == Position::Fixed {
                rest.push(p);
                continue;
            }
            // From the start of the first part to the end of the last.
            let mut area: Option<Area> = None;
            for i in f.lines.iter().flat_map(|l| &l.items) {
                if let LineItem::Box { index, area: a, .. } = i
                    && *index == around
                {
                    area = Some(area.map_or(*a, |o| Area { x0: o.x0, y0: o.y0, x1: a.x1, y1: a.y1 }));
                }
            }
            let Some(area) = area else {
                rest.push(p);
                continue;
            };
            let style = &inline.boxes[around as usize].style;
            let mut inner = area.inside(&border(style));
            inner.x1 = inner.x1.max(inner.x0);
            let c = self.layout_out(&p, inner, style.is_rtl());
            let from = f.pending.len();
            f.push(c.at, c.fragment);
            waiting.extend(f.pending.drain(from..).map(|q| Pending { inline: around, ..q }));
        }
        f.pending = rest;
    }

    fn alignment(&self, s: &Style, last: bool, rtl: bool) -> TextAlign {
        let mut align = s.text.align;
        if last {
            align = match (s.text.align_last, align) {
                (TextAlignLast::Auto, TextAlign::Justify) => TextAlign::Start,
                (TextAlignLast::Auto, a) => a,
                (TextAlignLast::Start, _) => TextAlign::Start,
                (TextAlignLast::End, _) => TextAlign::End,
                (TextAlignLast::Left, _) => TextAlign::Left,
                (TextAlignLast::Right, _) => TextAlign::Right,
                (TextAlignLast::Center, _) => TextAlign::Center,
                (TextAlignLast::Justify, _) => TextAlign::Justify,
            };
        }
        match align {
            TextAlign::Start | TextAlign::MatchParent if rtl => TextAlign::Right,
            TextAlign::Start | TextAlign::MatchParent => TextAlign::Left,
            TextAlign::End if rtl => TextAlign::Left,
            TextAlign::End => TextAlign::Right,
            a => a,
        }
    }

    /// The width of spaces at the end that are kept but do not count.
    fn hanging(&self, set: &Setting, pieces: &[Piece], cut: &Cut) -> Px {
        let mut out = Px::ZERO;
        for p in pieces.iter().rev() {
            match &p.what {
                What::Text(run) => {
                    let t = &set.inline.style(p.parent, set.style).text;
                    let hangs = t.collapse == WhiteSpaceCollapse::Preserve
                        && t.wrap == tb_css::types::WrapMode::Wrap
                        && !cut.forced;
                    if !hangs || run.kind != RunKind::Text || run.end > set.inline.text.len() {
                        break;
                    }
                    let part = &set.inline.text[run.start..run.end];
                    let spaces = part.len() - part.trim_end_matches(' ').len();
                    let from = run.end - spaces;
                    let w: f32 = run.clusters().filter(|c| c.0 >= from).map(|c| c.2).sum();
                    out += Px::new(w);
                    if spaces < part.len() {
                        break;
                    }
                }
                What::Child(..) => break,
                _ => {}
            }
        }
        out
    }

    /// Makes the spaces of a line wider.
    fn justify(&self, set: &Setting, pieces: &mut [Piece], free: Px) {
        let text = &set.inline.text;
        let is_gap = |run: &Run, at: usize| {
            run.kind == RunKind::Text && run.end <= text.len() && matches!(text.as_bytes().get(at), Some(b' '))
                || text[at..].starts_with('\u{a0}')
        };
        let mut count = 0;
        for p in pieces.iter() {
            if let What::Text(run) = &p.what {
                count += run.glyphs.iter().filter(|g| is_gap(run, g.cluster as usize)).count();
            }
        }
        if count == 0 {
            return;
        }
        let each = free.f() / count as f32;
        for p in pieces.iter_mut() {
            let What::Text(run) = &mut p.what else { continue };
            if !run.glyphs.iter().any(|g| is_gap(run, g.cluster as usize)) {
                continue;
            }
            let mut wide = Run::clone(run);
            for i in 0..wide.glyphs.len() {
                if is_gap(&wide, wide.glyphs[i].cluster as usize) {
                    wide.glyphs[i].advance += each;
                    wide.width += each;
                }
            }
            p.width = Px::new(wide.width);
            *run = Rc::new(wide);
        }
    }

    /// Replaces text that does not fit by an ellipsis. Returns the pieces that are not
    /// shown.
    fn shorten(&self, set: &Setting, pieces: &mut Vec<Piece>, order: &[usize], start: Px) -> Vec<usize> {
        let rtl = set.style.is_rtl();
        let mut runs = shape_simple("\u{2026}", &set.font.text);
        runs.truncate(1);
        let Some(dots) = runs.pop() else { return Vec::new() };
        let own = Px::up(dots.width);
        // From the side where the text begins: how far a place is from there.
        let limit = set.width - own;
        let distance = |x: Px, w: Px| if rtl { start + set.width - x } else { x + w - start };
        let mut hidden = Vec::new();
        let mut end = Px::ZERO;
        let sequence: Vec<usize> = if rtl { order.iter().rev().copied().collect() } else { order.to_vec() };
        let mut full = false;
        for i in sequence {
            let p = &mut pieces[i];
            if !matches!(p.what, What::Text(_) | What::Child(..)) {
                continue;
            }
            let reach = distance(p.x, p.width);
            if !full && reach <= limit {
                end = reach;
                continue;
            }
            if !full
                && let What::Text(run) = &mut p.what
                && run.is_rtl() == rtl
                && run.kind == RunKind::Text
            {
                let before = reach - p.width;
                let mut w = 0.0;
                let mut last = None;
                for c in run.clusters() {
                    w += c.2;
                    if before + Px::up(w) > limit {
                        break;
                    }
                    last = Some(c.1);
                }
                if let Some(to) = last {
                    let cut = run.slice(&set.inline.text, &set.shaped.styles, run.start, to);
                    let width = Px::up(cut.width);
                    if rtl {
                        p.x += p.width - width;
                    }
                    end = before + width;
                    p.width = width;
                    *run = Rc::new(cut);
                    full = true;
                    continue;
                }
            }
            full = true;
            hidden.push(i);
        }
        let x = if rtl { start + set.width - end - own } else { start + end };
        pieces.push(Piece { width: own, what: What::Text(Rc::new(dots)), parent: ROOT, level: set.shaped.base, x });
        hidden
    }
}

/// The order of the pieces from left to right. The edges of boxes are around whatever is
/// inside of them then.
fn visual_order(inline: &Inline, pieces: &[Piece], continued: &[u32], base: u8) -> Vec<usize> {
    let content: Vec<usize> =
        (0..pieces.len()).filter(|i| matches!(pieces[*i].what, What::Text(_) | What::Child(..))).collect();
    let levels: Vec<u8> = content.iter().map(|i| pieces[*i].level).collect();
    let mut order: Vec<usize> = tb_unicode::visual_order(&levels).into_iter().map(|i| content[i]).collect();
    // Next to what comes after in the text, or at its end. Edges count with the direction
    // of their box.
    let after = |order: &[usize], i: usize| -> usize {
        let next = order.iter().enumerate().filter(|(_, p)| **p > i).min_by_key(|(_, p)| **p);
        let is_rtl = |p: usize| match pieces[p].what {
            What::Open | What::Close => inline.boxes[pieces[p].parent as usize].style.is_rtl(),
            _ => pieces[p].level % 2 == 1,
        };
        match next {
            Some((at, p)) => at + usize::from(is_rtl(*p)),
            None if base == 0 => order.len(),
            None => 0,
        }
    };
    let mut boxes: Vec<u32> = continued.to_vec();
    boxes.extend(pieces.iter().filter(|p| matches!(p.what, What::Open)).map(|p| p.parent));
    let find = |b: u32, open: bool| {
        pieces.iter().position(|p| {
            p.parent == b && if open { matches!(p.what, What::Open) } else { matches!(p.what, What::Close) }
        })
    };
    // The inner ones first.
    for b in boxes.into_iter().rev() {
        let rtl = inline.boxes[b as usize].style.is_rtl();
        let (open, close) = (find(b, true), find(b, false));
        let (left, right) = if rtl { (close, open) } else { (open, close) };
        let within = |p: usize| {
            let mut at = pieces[p].parent;
            while at != ROOT && at != b {
                at = inline.boxes[at as usize].parent;
            }
            at == b
        };
        let first = order.iter().position(|p| within(*p));
        let last = order.iter().rposition(|p| within(*p));
        let (first, last) = match (first, last) {
            (Some(a), Some(z)) => (a, z + 1),
            _ => {
                let at = after(&order, open.or(close).unwrap_or(0));
                (at, at)
            }
        };
        if let Some(r) = right {
            order.insert(last, r);
        }
        if let Some(l) = left {
            order.insert(first, l);
        }
    }
    for i in (0..pieces.len()).filter(|i| matches!(pieces[*i].what, What::Out(_))) {
        order.insert(after(&order, i), i);
    }
    order
}
