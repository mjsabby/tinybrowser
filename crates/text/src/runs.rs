//! Lines of text with several fonts, scripts and directions: cuts text into runs that
//! can be shaped at once, and finds positions in the result.

use crate::db::FontSet;
use crate::font::{Face, Tag};
use crate::shape::{self, Glyph, Input, NOTHING};
use std::sync::Arc;
use tb_unicode::Script;

/// Everything about a piece of text that decides about its glyphs.
#[derive(Clone, Debug)]
pub struct TextStyle {
    pub fonts: Arc<FontSet>,
    /// In pixels.
    pub size: f32,
    /// In order of precedence.
    pub features: Vec<(Tag, u16)>,
    pub language: Tag,
    pub letter_spacing: f32,
    pub word_spacing: f32,
}

impl PartialEq for TextStyle {
    fn eq(&self, o: &TextStyle) -> bool {
        Arc::ptr_eq(&self.fonts, &o.fonts)
            && self.size == o.size
            && self.features == o.features
            && self.language == o.language
            && self.letter_spacing == o.letter_spacing
            && self.word_spacing == o.word_spacing
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    /// A tab character; how wide it is depends on where it is.
    Tab,
    Newline,
    /// U+FFFC, which stands for something that is not text.
    Object,
}

/// A piece of text in one font, style and direction. Glyphs are in the order they are
/// shown, from left to right, and measured in pixels.
#[derive(Clone, Debug)]
pub struct Run {
    pub kind: Kind,
    /// Byte offsets in the text.
    pub start: usize,
    pub end: usize,
    /// Odd for text from right to left.
    pub level: u8,
    pub style: usize,
    pub script: Script,
    pub face: Arc<Face>,
    pub size: f32,
    pub glyphs: Vec<Glyph>,
    pub width: f32,
}

/// Cuts text into runs and shapes them. `spans` are the ends of pieces with the index
/// of their style, `levels` the result of [`tb_unicode::levels`]. The runs are in the
/// order of the text.
pub fn shape_text(text: &str, spans: &[(usize, usize)], styles: &[TextStyle], levels: &[(usize, u8)]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    let bytes = text.as_bytes();
    let (mut spans, mut levels) = (spans.iter().copied(), levels.iter().copied());
    let mut span = spans.next().unwrap_or((text.len(), 0));
    let mut level = levels.next().unwrap_or((text.len(), 0));
    let mut script = first_script(text);
    let mut current: Option<Run> = None;
    let mut at = 0;
    while at < bytes.len() {
        while span.0 <= at {
            span = spans.next().unwrap_or((text.len(), span.1));
        }
        while level.0 <= at {
            level = levels.next().unwrap_or((text.len(), level.1));
        }
        let limit = span.0.min(level.0);
        let style = &styles[span.1];
        let b = bytes[at];
        let single = b < 0x80 && bytes.get(at + 1).is_none_or(|n| *n < 0x80);
        let end = if single { at + 1 } else { tb_unicode::next_grapheme(text, at).min(limit) };
        let cluster = &text[at..end];
        let kind = match b {
            b'\t' => Kind::Tab,
            b'\n' => Kind::Newline,
            0xef if cluster == "\u{fffc}" => Kind::Object,
            _ => Kind::Text,
        };
        let own = if single && !b.is_ascii_alphabetic() {
            script
        } else {
            let own = tb_unicode::script(cluster.chars().next().map_or(0, u32::from));
            if matches!(own, Script::Common | Script::Inherited) || is_east_asian(own) && is_east_asian(script) {
                script
            } else {
                own
            }
        };
        script = own;
        let fast = single && style.fonts.ascii && (0x20..0x7f).contains(&b);
        let face = if fast || kind != Kind::Text { None } else { Some(style.fonts.face_for(cluster)) };
        let face = face.as_ref().unwrap_or(style.fonts.primary());
        match &mut current {
            Some(r)
                if kind == Kind::Text
                    && r.kind == Kind::Text
                    && r.style == span.1
                    && r.level == level.1
                    && r.script == own
                    && r.face.id == face.id =>
            {
                r.end = end
            }
            _ => {
                if let Some(r) = current.take() {
                    out.push(r.shaped(text, styles));
                }
                current = Some(Run {
                    kind,
                    start: at,
                    end,
                    level: level.1,
                    style: span.1,
                    script: own,
                    face: face.clone(),
                    size: style.size,
                    glyphs: Vec::new(),
                    width: 0.0,
                });
            }
        }
        at = end;
        // Most text goes on like this for a while.
        if fast && let Some(r) = &mut current {
            let more = bytes[at..limit]
                .iter()
                .take_while(|&&b| (0x20..0x7f).contains(&b) && (!b.is_ascii_alphabetic() || script == Script::Latin));
            let mut n = more.count();
            // The last one could belong to a mark that follows.
            if n > 0 && bytes.get(at + n).is_some_and(|b| *b >= 0x80) {
                n -= 1;
            }
            at += n;
            r.end = at;
        }
    }
    if let Some(r) = current {
        out.push(r.shaped(text, styles));
    }
    out
}

fn first_script(text: &str) -> Script {
    let real = |s: &Script| !matches!(s, Script::Common | Script::Inherited | Script::Unknown);
    text.chars().take(200).map(|c| tb_unicode::script(c as u32)).find(real).unwrap_or(Script::Common)
}

/// Text in these scripts is usually mixed.
fn is_east_asian(s: Script) -> bool {
    matches!(s, Script::Han | Script::Hiragana | Script::Katakana | Script::Bopomofo)
}

impl Run {
    pub fn is_rtl(&self) -> bool {
        self.level % 2 == 1
    }

    fn shaped(mut self, text: &str, styles: &[TextStyle]) -> Run {
        if self.kind != Kind::Text {
            return self;
        }
        let style = &styles[self.style];
        let spacing = if shape::is_cursive(self.script) { 0.0 } else { style.letter_spacing };
        let mut features = style.features.clone();
        if spacing != 0.0 {
            features.extend([(Tag::new(b"liga"), 0), (Tag::new(b"clig"), 0)]);
        }
        let input = Input {
            text,
            start: self.start,
            end: self.end,
            rtl: self.is_rtl(),
            script: self.script,
            language: style.language,
            features: &features,
        };
        self.glyphs.clear();
        self.face.shape(&input, &mut self.glyphs);
        let scale = self.size / self.face.font.units;
        for g in &mut self.glyphs {
            (g.advance, g.dx, g.dy) = (g.advance * scale, g.dx * scale, g.dy * scale);
        }
        if spacing != 0.0 || style.word_spacing != 0.0 {
            let rtl = self.is_rtl();
            let n = self.glyphs.len();
            for i in 0..n {
                let cluster = self.glyphs[i].cluster;
                // Space goes after the last glyph in the direction of reading.
                let last = if rtl {
                    i == 0 || self.glyphs[i - 1].cluster != cluster
                } else {
                    i + 1 == n || self.glyphs[i + 1].cluster != cluster
                };
                if !last {
                    continue;
                }
                let c = text[cluster as usize..].chars().next().unwrap_or(' ');
                let word = if matches!(c, ' ' | '\u{a0}') { style.word_spacing } else { 0.0 };
                let letter = if self.glyphs[i].id == NOTHING { 0.0 } else { spacing };
                self.glyphs[i].advance += word + letter;
                if rtl {
                    self.glyphs[i].dx += word + letter;
                }
            }
        }
        self.width = self.glyphs.iter().map(|g| g.advance).sum();
        self
    }

    /// The parts of the run that cannot be separated, in the order of the text: start,
    /// end and width.
    pub fn clusters(&self) -> Clusters<'_> {
        let at = if self.is_rtl() { self.glyphs.len() } else { 0 };
        Clusters { run: self, at }
    }

    /// Distance from where reading starts to a position in the text.
    pub fn position(&self, text: &str, offset: usize) -> f32 {
        if offset >= self.end {
            return self.width;
        }
        let mut x = 0.0;
        for (start, end, width) in self.clusters() {
            if offset <= start {
                break;
            }
            if offset < end {
                // Within a ligature.
                let parts = tb_unicode::grapheme_boundaries(&text[start..end]);
                let before = parts.iter().filter(|p| start + **p < offset).count();
                return x + width * before as f32 / (parts.len() - 1).max(1) as f32;
            }
            x += width;
        }
        x
    }

    /// The position in the text nearest to a distance from where reading starts.
    pub fn offset_at(&self, text: &str, x: f32) -> usize {
        let mut left = x;
        for (start, end, width) in self.clusters() {
            if left < width {
                let parts = tb_unicode::grapheme_boundaries(&text[start..end]);
                let n = parts.len() - 1;
                let i = (left.max(0.0) / width * n as f32).round() as usize;
                return start + parts[i.min(n)];
            }
            left -= width;
        }
        self.end
    }

    /// Whether the glyphs stay the same when the text is cut here.
    pub fn is_safe(&self, offset: usize) -> bool {
        if offset <= self.start || offset >= self.end {
            return true;
        }
        let at = offset as u32;
        let i = if self.is_rtl() {
            let n = self.glyphs.partition_point(|g| g.cluster >= at);
            n.checked_sub(1)
        } else {
            Some(self.glyphs.partition_point(|g| g.cluster < at))
        };
        i.and_then(|i| self.glyphs.get(i)).is_some_and(|g| g.cluster == at && g.safe)
    }

    /// The part between two positions, shaped again if needed.
    pub fn slice(&self, text: &str, styles: &[TextStyle], from: usize, to: usize) -> Run {
        let (from, to) = (from.max(self.start), to.min(self.end));
        let part = |glyphs: Vec<Glyph>| Run {
            start: from,
            end: to,
            width: glyphs.iter().map(|g| g.advance).sum(),
            glyphs,
            face: self.face.clone(),
            ..*self
        };
        if self.kind != Kind::Text || (from, to) == (self.start, self.end) {
            return part(self.glyphs.clone());
        }
        if !self.is_safe(from) || !self.is_safe(to) {
            return part(Vec::new()).shaped(text, styles);
        }
        let inside = |g: &Glyph| (from..to).contains(&(g.cluster as usize));
        let first = self.glyphs.iter().position(inside).unwrap_or(0);
        let count = self.glyphs[first..].iter().take_while(|g| inside(g)).count();
        part(self.glyphs[first..first + count].to_vec())
    }
}

pub struct Clusters<'a> {
    run: &'a Run,
    at: usize,
}

impl Iterator for Clusters<'_> {
    type Item = (usize, usize, f32);

    fn next(&mut self) -> Option<Self::Item> {
        let g = &self.run.glyphs;
        let mut width = 0.0;
        if self.run.is_rtl() {
            let cluster = g.get(self.at.checked_sub(1)?)?.cluster;
            while self.at > 0 && g[self.at - 1].cluster == cluster {
                self.at -= 1;
                width += g[self.at].advance;
            }
            let end = if self.at > 0 { g[self.at - 1].cluster as usize } else { self.run.end };
            Some((cluster as usize, end, width))
        } else {
            let cluster = g.get(self.at)?.cluster;
            while let Some(n) = g.get(self.at).filter(|n| n.cluster == cluster) {
                width += n.advance;
                self.at += 1;
            }
            let end = g.get(self.at).map_or(self.run.end, |n| n.cluster as usize);
            Some((cluster as usize, end, width))
        }
    }
}

/// Shapes a short text in one style.
pub fn shape_simple(text: &str, style: &TextStyle) -> Vec<Run> {
    shape_directed(text, style, tb_unicode::first_strong(text) == Some(1))
}

/// Shapes a short text in one style with the direction of its paragraph.
pub fn shape_directed(text: &str, style: &TextStyle, rtl: bool) -> Vec<Run> {
    let base = rtl as u8;
    let levels = if rtl {
        tb_unicode::levels(text, base)
    } else if tb_unicode::has_rtl(text) {
        tb_unicode::levels(text, base)
    } else {
        vec![(text.len(), 0)]
    };
    shape_text(text, &[(text.len(), 0)], std::slice::from_ref(style), &levels)
}
