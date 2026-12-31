//! Positions between characters: where they are, and which one is at a point.

use crate::Pass;
use crate::content::{Builder, Inline};
use crate::fonts::Fonts;
use crate::fragment::{Fragment, Line, LineItem};
use crate::px::{Area, Px};
use crate::space::Space;
use crate::tree::{BoxId, Host, Inner, Natural, Tree};
use std::rc::Rc;
use tb_css::properties::Style;
use tb_css::types::paint::Image;
use tb_dom::{Atom, Document, NodeId};
use tb_text::Run;

type Runs<'a> = Vec<(Px, &'a Rc<Run>)>;

/// The runs of a line from left to right.
fn runs(line: &Line) -> Runs<'_> {
    let run = |i| match i {
        &LineItem::Text { at, ref run, .. } if run.end > run.start => Some((at.x, run)),
        _ => None,
    };
    line.items.iter().filter_map(run).collect()
}

/// The line with a position. At the end of one line and the start of the next, `later`
/// decides.
pub fn line_of(fragment: &Fragment, offset: usize, later: bool) -> Option<usize> {
    let lines = &fragment.lines;
    let i = lines.partition_point(|l| l.end as usize <= offset);
    if i == lines.len() {
        return i.checked_sub(1);
    }
    let is_start = i > 0 && lines[i].start as usize == offset;
    Some(if is_start && !later && !lines[i - 1].forced { i - 1 } else { i })
}

/// The place of a position in the content of a fragment: an area without width.
pub fn caret(inline: &Inline, fragment: &Fragment, offset: usize, later: bool) -> Option<Area> {
    let line = &fragment.lines[line_of(fragment, offset, later)?];
    let runs = runs(line);
    // After what comes before is better than in front of what follows, unless a line
    // starts here.
    let ends = runs.iter().find(|r| r.1.end == offset);
    let has = runs.iter().find(|r| r.1.start <= offset && offset < r.1.end);
    let x = match has.filter(|h| h.1.start < offset || ends.is_none()).or(ends) {
        Some((x, run)) => *x + Px::new(run.position(&inline.text, offset)),
        None if offset <= line.start as usize => runs.first().map_or(line.area.x0, |r| r.0),
        None => runs.last().map_or(line.area.x0, |r| r.0 + Px::new(r.1.width)),
    };
    Some(Area { x0: x, x1: x, ..line.area })
}

/// The position nearest to a point, relative to the fragment, and whether it belongs to the
/// line that starts there.
pub fn offset_at(inline: &Inline, fragment: &Fragment, x: f32, y: f32) -> Option<(usize, bool)> {
    let lines = &fragment.lines;
    let i = lines.partition_point(|l| l.area.y1.f() <= y).min(lines.len().checked_sub(1)?);
    Some(offset_in_line(inline, &lines[i], x))
}

/// The same within one line.
pub fn offset_in_line(inline: &Inline, line: &Line, x: f32) -> (usize, bool) {
    let runs = runs(line);
    let last = runs.len().saturating_sub(1);
    for (i, (left, run)) in runs.iter().enumerate() {
        if x < left.f() + run.width || i == last {
            let at = (x - left.f()).clamp(0.0, run.width);
            let o = run.offset_at(&inline.text, at);
            // Not beyond a line break.
            let end = line.end as usize;
            let text = inline.text.get(line.start as usize..end).unwrap_or("");
            let end = end - (text.len() - text.trim_end_matches('\n').len());
            let o = o.min(end);
            return (o, o == line.start as usize);
        }
    }
    (line.start as usize, true)
}

/// The areas of a part of the content.
pub fn areas(inline: &Inline, fragment: &Fragment, from: usize, to: usize) -> Vec<Area> {
    let mut out: Vec<Area> = Vec::new();
    for line in fragment.lines.iter().filter(|l| from < l.end as usize && to > l.start as usize) {
        let first = out.len();
        for (left, run) in runs(line) {
            let (a, b) = (from.max(run.start), to.min(run.end));
            if a >= b {
                continue;
            }
            let (a, b) = (run.position(&inline.text, a), run.position(&inline.text, b));
            let (x0, x1) = (left + Px::new(a.min(b)), left + Px::new(a.max(b)));
            match out[first..].last_mut() {
                Some(l) if l.x1 == x0 => l.x1 = x1,
                _ => out.push(Area { x0, x1, ..line.area }),
            }
        }
    }
    out
}

/// A text on its own, such as in a form field.
pub struct TextBlock {
    tree: Tree,
    pub fragment: Rc<Fragment>,
    /// Without what is added at the end to get a line there.
    len: usize,
}

struct NoHost;
impl Host for NoHost {
    fn inner(&self, _: &Document, _: NodeId) -> Inner {
        Inner::Children
    }
    fn natural(&self, _: NodeId, _: &Style) -> Natural {
        Natural::default()
    }
    fn image(&self, _: &Image, _: &Style) -> Natural {
        Natural::default()
    }
}

impl TextBlock {
    /// Lays out a text whose white space is kept. Only inherited properties of the style
    /// have an effect.
    pub fn new(fonts: &Fonts, doc: &Document, text: &str, style: &Style, language: Atom, width: f32) -> TextBlock {
        let style = crate::tree::anonymous(style, tb_css::types::Display::Block);
        let mut b = Builder::new(fonts);
        b.text(None, text, &style);
        if text.is_empty() || text.ends_with('\n') {
            b.text(None, "\u{200b}", &style);
        }
        let mut tree = Tree::default();
        let node = tree.get_mut(BoxId::VIEW);
        node.inline = Some(Box::new(b.finish()));
        node.style = style;
        node.language = language;
        let pass = Pass { tree: &tree, doc, fonts, host: &NoHost };
        let width = Px::new(width);
        let space = Space { fixed_width: Some(width), ..Space::new(width, None) };
        let fragment = pass.layout(BoxId::VIEW, space);
        TextBlock { tree, fragment, len: text.len() }
    }

    pub fn inline(&self) -> &Inline {
        self.tree.get(BoxId::VIEW).inline.as_ref().expect("text has content")
    }
    pub fn style(&self) -> &Rc<Style> {
        &self.tree.get(BoxId::VIEW).style
    }
    pub fn height(&self) -> f32 {
        self.fragment.size.h.f()
    }
    /// How far the longest line goes.
    pub fn width(&self) -> f32 {
        self.fragment.lines.iter().map(|l| l.area.x1.f()).fold(0.0, f32::max)
    }
    pub fn baseline(&self) -> f32 {
        self.fragment.first_baseline.map_or(0.0, |b| b.f())
    }
    /// The place of a position: from the left and the top, and the height.
    pub fn caret(&self, offset: usize, later: bool) -> (f32, f32, f32) {
        let a = caret(self.inline(), &self.fragment, offset.min(self.len), later).unwrap_or_default();
        (a.x0.f(), a.y0.f(), a.size().h.f())
    }
    pub fn offset_at(&self, x: f32, y: f32) -> (usize, bool) {
        let (o, later) = offset_at(self.inline(), &self.fragment, x, y).unwrap_or_default();
        (o.min(self.len), later)
    }
    pub fn line_of(&self, offset: usize, later: bool) -> usize {
        line_of(&self.fragment, offset.min(self.len), later).unwrap_or(0)
    }
    /// The text between the ends of a line, without a line break at its end.
    pub fn line(&self, i: usize) -> (usize, usize) {
        let l = &self.fragment.lines[i.min(self.fragment.lines.len() - 1)];
        let (start, end) = (l.start as usize, (l.end as usize).min(self.len));
        let text = self.inline().text.get(start..end).unwrap_or("");
        (start, start + text.trim_end_matches('\n').len())
    }
    pub fn lines(&self) -> usize {
        self.fragment.lines.len()
    }
}
