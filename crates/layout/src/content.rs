//! Text and everything else that is put in lines: collects it from the document, handles
//! white space, shapes the text and finds the places where lines can be broken.

use crate::fonts::{FontInfo, Fonts};
use crate::tree::{BoxId, Part};
use std::cell::{Cell, OnceCell};
use std::rc::Rc;
use tb_css::properties::Style;
use tb_css::types::{self, Hyphens, OverflowWrap, TextCase, UnicodeBidi, WhiteSpaceCollapse, WrapMode};
use tb_dom::{Atom, NodeId};
use tb_text::{Kind, Run, TextStyle, shape_text};
use tb_unicode::{LineBreak, WordBreak};

/// Instead of the index of an inline box for what is directly in the block.
pub const ROOT: u32 = u32::MAX;

/// An element within lines, such as `<b>`.
#[derive(Clone, Debug)]
pub struct InlineBox {
    pub node: NodeId,
    pub part: Part,
    pub style: Rc<Style>,
    pub font: Rc<FontInfo>,
    pub parent: u32,
    /// Whether it began before or goes on after this content, with a block in between.
    pub continued: bool,
    pub continues: bool,
}

impl InlineBox {
    /// Whether the edge at a tag is missing, as the box goes on somewhere else.
    pub(crate) fn is_cut(&self, kind: ItemKind) -> bool {
        match kind {
            ItemKind::Open => self.continued,
            ItemKind::Close => self.continues,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Text,
    Open,
    Close,
    /// A box that takes part in a line as a whole.
    Atomic(BoxId),
    /// One that is not in the flow, but would be here.
    Out(BoxId),
}

#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub kind: ItemKind,
    /// The inline box around it, or the box itself for `Open` and `Close`.
    pub parent: u32,
    pub start: u32,
    pub end: u32,
}

/// Which part of a text node became which part of the content.
#[derive(Clone, Copy, Debug)]
pub struct Piece {
    pub node: u32,
    pub start: u32,
    pub len: u32,
    pub start_in_text: u32,
    pub len_in_text: u32,
}

/// The content of a block that consists of lines.
#[derive(Debug, Default)]
pub struct Inline {
    pub text: String,
    pub items: Vec<Item>,
    pub boxes: Vec<InlineBox>,
    /// The text nodes and where their characters are.
    pub nodes: Vec<NodeId>,
    pub pieces: Vec<Piece>,
    /// Whether characters could need the algorithm for two directions.
    pub has_rtl: bool,
    shaped: OnceCell<Rc<Shaped>>,
}

/// Text that is not broken inside.
#[derive(Clone, Copy, Debug, Default)]
pub struct Segment {
    pub end: u32,
    pub width: f32,
    /// How much of that are spaces at the end that do not count at the end of a line.
    pub trail: f32,
    /// How much of these still count for the preferred width, as they are not collapsed.
    pub kept: f32,
    /// The width of the widest cluster.
    pub smallest: f32,
    /// The range of what is not text.
    pub extras: (u32, u32),
    pub must: bool,
    pub hyphen: bool,
    pub has_tab: bool,
    /// Can be broken anywhere if nothing else helps.
    pub emergency: bool,
    /// That also counts for the smallest width.
    pub shrinks: bool,
}

#[derive(Debug)]
pub struct Shaped {
    pub runs: Vec<Rc<Run>>,
    pub styles: Vec<TextStyle>,
    pub segments: Vec<Segment>,
    /// Indices of items that are not text in the order of the segments.
    pub extras: Vec<u32>,
    /// The level of the paragraph.
    pub base: u8,
    /// Whether there are several directions.
    pub mixed: bool,
}

// ---- collecting ------------------------------------------------------------------------

/// Builds the content piece by piece.
pub struct Builder<'a> {
    pub inline: Inline,
    fonts: &'a Fonts,
    /// The inline boxes that are open.
    pub open: Vec<u32>,
    /// The text ends with a space that takes in further ones.
    space: bool,
    /// Whether something was added that makes a line.
    pub visible: bool,
}

impl<'a> Builder<'a> {
    pub fn new(fonts: &'a Fonts) -> Builder<'a> {
        Builder { inline: Inline::default(), fonts, open: Vec::new(), space: true, visible: false }
    }

    fn parent(&self) -> u32 {
        self.open.last().copied().unwrap_or(ROOT)
    }
    fn len(&self) -> u32 {
        self.inline.text.len() as u32
    }
    fn push(&mut self, kind: ItemKind, parent: u32, start: u32) {
        let end = self.len();
        if kind == ItemKind::Text
            && let Some(l) = self.inline.items.last_mut()
            && l.kind == ItemKind::Text
            && l.parent == parent
        {
            l.end = end;
            return;
        }
        self.inline.items.push(Item { kind, parent, start, end });
    }
    fn control(&mut self, c: char) {
        let start = self.len();
        self.inline.text.push(c);
        self.inline.has_rtl = true;
        self.push(ItemKind::Text, self.parent(), start);
    }

    pub fn open(&mut self, node: NodeId, part: Part, style: &Rc<Style>, language: Atom, continued: bool) {
        // Outside of the box, whose edges belong to what is inside.
        for c in bidi_controls(style).0 {
            self.control(*c);
        }
        let index = self.inline.boxes.len() as u32;
        self.inline.boxes.push(InlineBox {
            node,
            part,
            style: style.clone(),
            font: self.fonts.get(style, language),
            parent: self.parent(),
            continued,
            continues: false,
        });
        let at = self.len();
        self.inline.items.push(Item { kind: ItemKind::Open, parent: index, start: at, end: at });
        self.open.push(index);
        self.visible |= has_edges(style);
    }

    pub fn close(&mut self, continues: bool) {
        let Some(index) = self.open.pop() else { return };
        self.inline.boxes[index as usize].continues = continues;
        self.visible |= !continues && has_edges(&self.inline.boxes[index as usize].style);
        let at = self.len();
        self.inline.items.push(Item { kind: ItemKind::Close, parent: index, start: at, end: at });
        for c in bidi_controls(&self.inline.boxes[index as usize].style).1 {
            self.control(*c);
        }
    }

    pub fn atomic(&mut self, id: BoxId) {
        let at = self.len();
        self.inline.text.push('\u{fffc}');
        self.push(ItemKind::Atomic(id), self.parent(), at);
        self.space = false;
        self.visible = true;
    }
    pub fn out(&mut self, id: BoxId) {
        let at = self.len();
        self.push(ItemKind::Out(id), self.parent(), at);
    }

    /// A `<br>`.
    pub fn newline(&mut self, node: Option<NodeId>) {
        let start = self.len();
        self.inline.text.push('\n');
        self.push(ItemKind::Text, self.parent(), start);
        if let Some(n) = node {
            self.inline.nodes.push(n);
            self.add_piece(0, 0, start, 1);
        }
        self.space = true;
        self.visible = true;
    }

    /// Characters `start..start + len` of the current node are now `at..at + new`.
    fn add_piece(&mut self, start: usize, len: usize, at: u32, new: usize) {
        let node = self.inline.nodes.len() as u32 - 1;
        let same = len == new;
        if let Some(p) = self.inline.pieces.last_mut()
            && p.node == node
            && same
            && p.len == p.len_in_text
            && p.start + p.len == start as u32
            && p.start_in_text + p.len_in_text == at
        {
            p.len += len as u32;
            p.len_in_text += new as u32;
            return;
        }
        let (start, len) = (start as u32, len as u32);
        self.inline.pieces.push(Piece { node, start, len, start_in_text: at, len_in_text: new as u32 });
    }

    /// Adds the text of a node, or generated text without one.
    pub fn text(&mut self, node: Option<NodeId>, text: &str, style: &Style) {
        if text.is_empty() {
            return;
        }
        if let Some(n) = node {
            self.inline.nodes.push(n);
        }
        let mode = style.text.collapse;
        let keep = matches!(
            mode,
            WhiteSpaceCollapse::Preserve | WhiteSpaceCollapse::BreakSpaces | WhiteSpaceCollapse::PreserveSpaces
        );
        let keep_lines = matches!(
            mode,
            WhiteSpaceCollapse::Preserve | WhiteSpaceCollapse::BreakSpaces | WhiteSpaceCollapse::PreserveBreaks
        );
        let start = self.len();
        let case = style.text.case;
        self.inline.has_rtl |= tb_unicode::has_rtl(text);
        let bytes = text.as_bytes();
        let is_space = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c');
        let mut at = 0;
        while at < bytes.len() {
            // Everything up to the next white space.
            let word = bytes[at..].iter().take_while(|b| !is_space(**b)).count();
            if word > 0 {
                self.word(node.is_some(), text, at, at + word, case);
                at += word;
                self.space = false;
                self.visible = true;
                continue;
            }
            if keep {
                let b = bytes[at];
                let to = self.len();
                let c = if b == b'\n' && !keep_lines || b == b'\r' || b == b'\x0c' { ' ' } else { b as char };
                self.inline.text.push(c);
                if node.is_some() {
                    self.add_piece(at, 1, to, 1);
                }
                at += 1;
                self.space = false;
                self.visible = true;
                continue;
            }
            let all = bytes[at..].iter().take_while(|b| is_space(**b)).count();
            let lines = bytes[at..at + all].iter().filter(|b| **b == b'\n').count();
            if keep_lines && lines > 0 {
                // Spaces around the breaks disappear.
                if self.space && self.inline.text.ends_with(' ') && self.inline.text.len() as u32 > start {
                    self.inline.text.pop();
                }
                for (i, b) in bytes[at..at + all].iter().enumerate() {
                    if *b == b'\n' {
                        let to = self.len();
                        self.inline.text.push('\n');
                        if node.is_some() {
                            self.add_piece(at + i, 1, to, 1);
                        }
                    }
                }
                self.space = true;
                self.visible = true;
            } else if !self.space && !(lines > 0 && self.between_wide(text, at + all)) {
                let to = self.len();
                self.inline.text.push(' ');
                if node.is_some() {
                    self.add_piece(at, 1, to, 1);
                }
                self.space = true;
            }
            at += all;
        }
        if self.len() > start {
            self.push(ItemKind::Text, self.parent(), start);
        }
    }

    /// Whether a line break in the source is between characters that need no space.
    fn between_wide(&self, text: &str, next: usize) -> bool {
        let wide = |c: Option<char>| {
            c.is_some_and(|c| {
                let c = c as u32;
                c >= 0x2e80 && tb_unicode::is_wide(c) && !tb_unicode::is_emoji(c) && !(0xac00..0xd7b0).contains(&c)
            })
        };
        wide(self.inline.text.chars().next_back()) && wide(text[next..].chars().next())
    }

    fn word(&mut self, mapped: bool, text: &str, from: usize, to: usize, case: TextCase) {
        let word = &text[from..to];
        let at = self.len();
        if case == TextCase::None {
            self.inline.text.push_str(word);
            if mapped {
                self.add_piece(from, word.len(), at, word.len());
            }
            return;
        }
        let mut inside =
            !self.space && self.inline.text.chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '\'');
        for (i, c) in word.char_indices() {
            let at = self.len();
            match case {
                TextCase::Uppercase => self.inline.text.extend(c.to_uppercase()),
                TextCase::Lowercase => self.inline.text.extend(c.to_lowercase()),
                TextCase::Capitalize if !inside && c.is_alphabetic() => self.inline.text.extend(c.to_uppercase()),
                TextCase::FullWidth if ('!'..='~').contains(&c) => {
                    self.inline.text.push(char::from_u32(c as u32 + 0xfee0).unwrap_or(c));
                }
                _ => self.inline.text.push(c),
            }
            inside = c.is_alphanumeric() || matches!(c, '\'' | '\u{2019}');
            if mapped {
                self.add_piece(from + i, c.len_utf8(), at, self.inline.text.len() - at as usize);
            }
        }
    }

    /// Takes what has been collected. Boxes that are still open are closed and opened
    /// again in the next content.
    pub fn finish(&mut self) -> Inline {
        let open = self.open.clone();
        while !self.open.is_empty() {
            self.close(true);
        }
        let done = std::mem::take(&mut self.inline);
        self.space = true;
        self.visible = false;
        for index in open {
            let b = &done.boxes[index as usize];
            let (style, font) = (b.style.clone(), b.font.clone());
            let new = self.inline.boxes.len() as u32;
            let parent = self.parent();
            let part = b.part;
            self.inline.boxes.push(InlineBox {
                node: b.node,
                part,
                style,
                font,
                parent,
                continued: true,
                continues: false,
            });
            self.inline.items.push(Item { kind: ItemKind::Open, parent: new, start: 0, end: 0 });
            self.open.push(new);
        }
        done
    }
}

/// Whether an inline box takes space before or after its content.
pub fn has_edges(s: &Style) -> bool {
    let b = &s.boxes;
    let some = |l: &types::AutoLength| l.get().is_some_and(|l| !l.is_zero());
    some(&b.margin_left) || some(&b.margin_right) || !b.padding_left.is_zero() || !b.padding_right.is_zero() || {
        let w = s.border_widths();
        w[1] > 0.0 || w[3] > 0.0
    }
}

/// Characters that tell the algorithm for two directions about the box.
fn bidi_controls(s: &Style) -> (&'static [char], &'static [char]) {
    let rtl = s.is_rtl();
    match s.boxes.unicode_bidi {
        UnicodeBidi::Normal => (&[], &[]),
        UnicodeBidi::Embed => (if rtl { &['\u{202b}'] } else { &['\u{202a}'] }, &['\u{202c}']),
        UnicodeBidi::Isolate => (if rtl { &['\u{2067}'] } else { &['\u{2066}'] }, &['\u{2069}']),
        UnicodeBidi::Override => (if rtl { &['\u{202e}'] } else { &['\u{202d}'] }, &['\u{202c}']),
        UnicodeBidi::IsolateOverride => {
            (if rtl { &['\u{2068}', '\u{202e}'] } else { &['\u{2068}', '\u{202d}'] }, &['\u{202c}', '\u{2069}'])
        }
        UnicodeBidi::Plaintext => (&['\u{2068}'], &['\u{2069}']),
    }
}

// ---- shaping and breaking ----------------------------------------------------------------

impl Inline {
    pub fn style<'a>(&'a self, parent: u32, block: &'a Rc<Style>) -> &'a Rc<Style> {
        self.boxes.get(parent as usize).map_or(block, |b| &b.style)
    }

    pub fn font<'a>(&'a self, parent: u32, block: &'a Rc<FontInfo>) -> &'a Rc<FontInfo> {
        self.boxes.get(parent as usize).map_or(block, |b| &b.font)
    }

    /// The closest box around both, for what counts between two items.
    fn common(&self, mut a: u32, b: u32) -> u32 {
        while a != ROOT {
            let mut o = b;
            while o != ROOT {
                if o == a {
                    return a;
                }
                o = self.boxes[o as usize].parent;
            }
            a = self.boxes[a as usize].parent;
        }
        ROOT
    }

    /// Glyphs and segments, which do not depend on the width of lines.
    pub fn shaped(&self, style: &Rc<Style>, font: &Rc<FontInfo>) -> &Rc<Shaped> {
        self.shaped.get_or_init(|| Rc::new(self.shape(style, font)))
    }

    fn shape(&self, block: &Rc<Style>, font: &Rc<FontInfo>) -> Shaped {
        let text = &self.text;
        // Text in the same font is shaped together, even if the elements differ.
        let mut styles: Vec<TextStyle> = Vec::new();
        let mut spans: Vec<(usize, usize)> = Vec::new();
        let mut apart = false;
        for i in &self.items {
            match i.kind {
                ItemKind::Text => {
                    let f = &self.font(i.parent, font).text;
                    match styles.last() {
                        Some(l) if !apart && l == f => {}
                        _ => styles.push(f.clone()),
                    }
                    apart = false;
                    match spans.last_mut() {
                        Some(s) if s.1 == styles.len() - 1 => s.0 = i.end as usize,
                        _ => spans.push((i.end as usize, styles.len() - 1)),
                    }
                }
                ItemKind::Atomic(_) => {
                    if styles.is_empty() {
                        styles.push(font.text.clone());
                    }
                    spans.push((i.end as usize, styles.len() - 1));
                    apart = true;
                }
                _ => apart |= has_edges(&self.boxes.get(i.parent as usize).map_or(block, |b| &b.style).clone()),
            }
        }
        if styles.is_empty() {
            styles.push(font.text.clone());
        }
        let plain = block.boxes.unicode_bidi == UnicodeBidi::Plaintext;
        let base = match plain.then(|| tb_unicode::first_strong(text)).flatten() {
            Some(level) => level,
            None => u8::from(block.is_rtl()),
        };
        let mut levels = Vec::new();
        if self.has_rtl || base == 1 {
            // Every line that is forced to end is a paragraph.
            let mut start = 0;
            while start < text.len() {
                let end = text[start..].find('\n').map_or(text.len(), |i| start + i + 1);
                let level = if plain { tb_unicode::first_strong(&text[start..end]).unwrap_or(base) } else { base };
                levels.extend(tb_unicode::levels(&text[start..end], level).iter().map(|l| (start + l.0, l.1)));
                start = end;
            }
        }
        let mixed = levels.iter().any(|l| l.1 != 0);
        if levels.is_empty() {
            levels.push((text.len(), 0));
        }
        let runs = shape_text(text, &spans, &styles, &levels);
        let (segments, extras) = self.segments(block, &runs);
        let runs = runs.into_iter().map(Rc::new).collect();
        Shaped { runs, styles, segments, extras, base, mixed }
    }

    fn segments(&self, block: &Rc<Style>, runs: &[Run]) -> (Vec<Segment>, Vec<u32>) {
        let text = &self.text;
        let texts: Vec<&Item> = self.items.iter().filter(|i| i.end > i.start).collect();
        let style_of = |i: usize| -> &Rc<Style> { self.style(texts[i].parent, block) };
        // Where lines can be broken.
        let mut ends: Vec<(usize, bool)> = Vec::new();
        let wraps = |s: &Style| s.text.wrap == WrapMode::Wrap;
        if (0..texts.len()).any(|i| wraps(style_of(i))) {
            let current = Cell::new(0);
            let find = |at: usize| {
                let mut i = current.get();
                while texts[i].end as usize <= at && i + 1 < texts.len() {
                    i += 1;
                }
                current.set(i);
                i
            };
            let rules = |s: &Style| {
                let t = &s.text;
                let word = match t.word_break {
                    types::WordBreak::Normal | types::WordBreak::BreakWord => WordBreak::Normal,
                    types::WordBreak::BreakAll => WordBreak::BreakAll,
                    types::WordBreak::KeepAll => WordBreak::KeepAll,
                };
                let line = match t.line_break {
                    types::LineBreak::Auto | types::LineBreak::Normal => LineBreak::Normal,
                    types::LineBreak::Loose => LineBreak::Loose,
                    types::LineBreak::Strict => LineBreak::Strict,
                    types::LineBreak::Anywhere => LineBreak::Anywhere,
                };
                (word, line)
            };
            let options = |at: usize| {
                if texts[current.get()].start as usize > at {
                    current.set(0);
                }
                rules(style_of(find(at)))
            };
            let mut all: Vec<(usize, bool)> = Vec::new();
            tb_unicode::line_breaks(text, options, |at, must| all.push((at, must)));
            // Between spaces that are all kept there can be a break too.
            let mut i = 0;
            for (at, must) in all {
                while (texts[i].end as usize) < at {
                    i += 1;
                }
                let allowed = must || {
                    let (s, crossing) = match texts.get(i + 1) {
                        Some(next) if texts[i].end as usize == at && next.parent != texts[i].parent => {
                            (self.style(self.common(texts[i].parent, next.parent), block), true)
                        }
                        _ => (self.style(texts[i].parent, block), false),
                    };
                    let soft = text[..at].ends_with('\u{ad}') && s.text.hyphens == Hyphens::None;
                    // Between elements it matters what is right for the first.
                    let real = !crossing || options(at - 1) == options(at) || {
                        let first = options(at - 1);
                        let from = text[..at].char_indices().next_back().map_or(0, |c| c.0);
                        let to = at + text[at..].chars().next().map_or(0, char::len_utf8);
                        let mut any = false;
                        tb_unicode::line_breaks(&text[from..to], |_| first, |_, _| any = true);
                        any
                    };
                    wraps(s) && !soft && real
                };
                if allowed {
                    ends.push((at, must));
                }
            }
            if texts.iter().any(|t| self.style(t.parent, block).text.collapse == WhiteSpaceCollapse::BreakSpaces) {
                for t in &texts {
                    let s = self.style(t.parent, block);
                    if s.text.collapse == WhiteSpaceCollapse::BreakSpaces && wraps(s) {
                        let part = &text[t.start as usize..t.end as usize];
                        ends.extend(part.match_indices(' ').map(|m| (t.start as usize + m.0 + 1, false)));
                    }
                }
                ends.sort_by_key(|e| (e.0, !e.1));
                ends.dedup_by_key(|e| e.0);
                ends.retain(|e| e.0 < text.len());
            }
        } else {
            ends.extend(text.match_indices('\n').map(|m| (m.0 + 1, true)).filter(|e| e.0 < text.len()));
        }
        let mut segments: Vec<Segment> = Vec::with_capacity(ends.len() + 1);
        let mut start = 0;
        let mut item = 0;
        for (end, must) in ends.into_iter().chain([(text.len(), text.ends_with('\n'))]) {
            while item + 1 < texts.len() && texts[item].end as usize <= start {
                item += 1;
            }
            let mut s = Segment { end: end as u32, must, ..Segment::default() };
            if item < texts.len() {
                for i in (item..texts.len()).take_while(|i| (texts[*i].start as usize) < end) {
                    let style = style_of(i);
                    let breaks = breaks_words(style);
                    s.emergency |= breaks;
                    s.shrinks |= shrinks(style);
                }
                let part = &text[start..end];
                s.hyphen = part.ends_with('\u{ad}') && !must;
                s.has_tab = part.contains('\t');
            }
            segments.push(s);
            start = end;
        }
        self.measure(block, runs, &texts, &mut segments);
        let extras = self.assign_extras(&mut segments);
        (segments, extras)
    }

    /// Adds up the widths of clusters.
    fn measure(&self, block: &Rc<Style>, runs: &[Run], texts: &[&Item], segments: &mut [Segment]) {
        let bytes = self.text.as_bytes();
        let (mut i, mut item) = (0, 0);
        // The part of a word up to the next place where it can be split.
        let mut chunk = 0.0;
        for r in runs {
            if r.kind != Kind::Text {
                while segments[i].end as usize <= r.start {
                    i += 1;
                }
                (segments[i].trail, segments[i].kept) = (0.0, 0.0);
                chunk = 0.0;
                continue;
            }
            for (start, _, width) in r.clusters() {
                while segments[i].end as usize <= start {
                    i += 1;
                    chunk = 0.0;
                }
                let s = &mut segments[i];
                s.width += width;
                let mut kept = false;
                let mut space = matches!(bytes[start], b' ') || bytes[start..].starts_with("\u{3000}".as_bytes());
                if space {
                    while item + 1 < texts.len() && texts[item].end as usize <= start {
                        item += 1;
                    }
                    let style = self.style(texts[item].parent, block);
                    space = style.text.collapse != WhiteSpaceCollapse::BreakSpaces;
                    kept = style.text.collapse == WhiteSpaceCollapse::Preserve;
                }
                if space {
                    s.trail += width;
                    s.kept += if kept { width } else { 0.0 };
                } else {
                    (s.trail, s.kept) = (0.0, 0.0);
                    if s.shrinks && start > 0 {
                        while item + 1 < texts.len() && (texts[item].end as usize) < start {
                            item += 1;
                        }
                        if shrinks(self.style(texts[item].parent, block)) {
                            chunk = 0.0;
                        }
                    }
                    chunk += width;
                    s.smallest = s.smallest.max(chunk);
                }
            }
        }
    }

    /// Decides to which segments boxes and tags belong: closing tags to what comes before,
    /// opening ones to what follows unless there is a closing one first.
    fn assign_extras(&self, segments: &mut Vec<Segment>) -> Vec<u32> {
        let mut extras: Vec<u32> = Vec::new();
        let mut waiting: Vec<u32> = Vec::new();
        let mut counts = vec![0u32; segments.len()];
        let mut current = 0;
        for (n, i) in self.items.iter().enumerate() {
            let n = n as u32;
            // Nothing that begins there can stay before a line break that is demanded.
            let ended = segments[current].must && i.start >= segments[current].end;
            match i.kind {
                ItemKind::Text | ItemKind::Atomic(_) if i.end > i.start => {
                    while segments[current].end <= i.start {
                        current += 1;
                    }
                    counts[current] += waiting.len() as u32;
                    extras.append(&mut waiting);
                    if i.kind != ItemKind::Text {
                        extras.push(n);
                        counts[current] += 1;
                    }
                    while segments[current].end < i.end {
                        current += 1;
                    }
                }
                ItemKind::Close if !ended || waiting.is_empty() => {
                    counts[current] += waiting.len() as u32 + 1;
                    extras.append(&mut waiting);
                    extras.push(n);
                }
                ItemKind::Out(_) if waiting.is_empty() && !ended => {
                    extras.push(n);
                    counts[current] += 1;
                }
                _ => waiting.push(n),
            }
        }
        if !waiting.is_empty() {
            if segments.last().is_some_and(|s| s.must) {
                segments.push(Segment { end: self.text.len() as u32, ..Segment::default() });
                counts.push(0);
            }
            let last = counts.len() - 1;
            counts[last] += waiting.len() as u32;
            extras.append(&mut waiting);
        }
        let mut at = 0;
        for (s, n) in segments.iter_mut().zip(counts) {
            s.extras = (at, at + n);
            at += n;
        }
        extras
    }

    /// Whether a word can be broken before this position if it is too long.
    pub(crate) fn can_split(&self, at: usize, block: &Rc<Style>) -> bool {
        let texts = |i: &&Item| i.end > i.start;
        let i = self.items.partition_point(|i| (i.end as usize) < at);
        // Between two elements the first one decides.
        let item = self.items[i..].iter().find(texts);
        item.is_some_and(|i| breaks_words(self.style(i.parent, block)))
    }

    /// Finds where a position in a text node is in the content.
    pub fn offset_of(&self, node: NodeId, offset: usize) -> Option<usize> {
        let index = self.nodes.iter().position(|n| *n == node)? as u32;
        let offset = offset as u32;
        let mut last = None;
        for p in self.pieces.iter().filter(|p| p.node == index) {
            if offset < p.start {
                return Some(p.start_in_text as usize);
            }
            if offset <= p.start + p.len {
                let inside = if p.len == p.len_in_text {
                    offset - p.start
                } else if offset == p.start {
                    0
                } else {
                    p.len_in_text
                };
                // The start of the next piece is as good if this one is at its end.
                last = Some((p.start_in_text + inside) as usize);
                if offset < p.start + p.len {
                    return last;
                }
                continue;
            }
            last = Some((p.start_in_text + p.len_in_text) as usize);
        }
        last
    }

    /// Finds the text node and the position there for a position in the content.
    pub fn node_at(&self, offset: usize) -> Option<(NodeId, usize)> {
        let offset = offset as u32;
        let i = self.pieces.partition_point(|p| p.start_in_text + p.len_in_text < offset);
        let p = self.pieces.get(i).or(self.pieces.last())?;
        let inside = offset.saturating_sub(p.start_in_text).min(p.len_in_text);
        let inside = if p.len == p.len_in_text {
            inside
        } else if inside == 0 {
            0
        } else {
            p.len
        };
        Some((self.nodes[p.node as usize], (p.start + inside) as usize))
    }
}

fn breaks_words(s: &Style) -> bool {
    let t = &s.text;
    t.wrap == WrapMode::Wrap && (t.overflow_wrap != OverflowWrap::Normal || t.word_break == types::WordBreak::BreakWord)
}

/// Whether that counts for the smallest width.
fn shrinks(s: &Style) -> bool {
    breaks_words(s) && s.text.overflow_wrap != OverflowWrap::BreakWord
}
