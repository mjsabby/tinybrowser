//! Blocks below each other, whose margins collapse.

use crate::Pass;
use crate::flex::distribute;
use crate::fragment::{Edge, Flow, Fragment, Pending, Strut};
use crate::grid::along;
use crate::px::{Area, Extent, Px, Sides, pos};
use crate::space::{Frame, Space, length, margins};
use crate::tree::{BoxId, Kind, Node, Part, Symbol};
use tb_css::properties::Style;
use tb_css::types::{
    Align, AlignValue, AutoLength, Contain, ContainerType, ContentVisibility, Display, Overflow, Position,
};
use tb_dom::{Namespace, names};

/// Whether the margins of what is inside of a box stay there.
pub fn is_apart(n: &Node) -> bool {
    let b = &n.style.boxes;
    n.kind != Kind::Block
        || matches!(b.display, Display::FlowRoot | Display::InlineBlock)
        || matches!(b.position, Position::Absolute | Position::Fixed)
        || !matches!(b.overflow_x, Overflow::Visible | Overflow::Clip)
        || b.contain.has(Contain::LAYOUT | Contain::PAINT | Contain::SIZE | Contain::INLINE_SIZE)
        || b.container_type != ContainerType::Normal
        || b.content_visibility != ContentVisibility::Visible
        || n.style.flex.align_content.value != AlignValue::Normal
}

/// Where a box goes across the space for it.
pub fn place_across(s: &Style, space: Px, width: Px, rtl: bool) -> Px {
    let m = margins(s, space);
    let free = space - width - m.across();
    let start = if rtl { space - m.right - width } else { m.left };
    if free <= Px::ZERO {
        return start;
    }
    match (s.boxes.margin_left.is_auto(), s.boxes.margin_right.is_auto()) {
        (true, true) => free.half(),
        (true, false) => free,
        (false, true) => m.left,
        _ => start,
    }
}

/// How a block is aligned across if it does not fill the space.
fn across(s: &Style, parent: &Style) -> Option<Align> {
    let a = if s.flex.justify_self.value == AlignValue::Auto { parent.flex.justify_items } else { s.flex.justify_self };
    let fills = matches!(a.value, AlignValue::Auto | AlignValue::Normal | AlignValue::Stretch | AlignValue::Baseline);
    (!fills && !s.boxes.margin_left.is_auto() && !s.boxes.margin_right.is_auto()).then_some(a)
}

/// Where a box out of the flow is attached at a static position.
fn edge(a: Align) -> Edge {
    match a.value {
        AlignValue::Center => Edge::Center,
        AlignValue::End | AlignValue::SelfEnd | AlignValue::FlexEnd | AlignValue::Right => Edge::End,
        _ => Edge::Start,
    }
}

/// The static position across of a box out of the flow, and the edges that go there.
pub(crate) fn static_place(s: &Style, width: Px, rtl: bool) -> (Px, (Edge, Edge)) {
    let side = match edge(s.flex.justify_self) {
        Edge::Start if rtl => Edge::End,
        Edge::End if rtl => Edge::Start,
        side => side,
    };
    let x = match side {
        Edge::Start => Px::ZERO,
        Edge::Center => width.half(),
        Edge::End => width,
    };
    (x, (side, edge(s.flex.align_self)))
}

/// Whether a box is moved by a part of the height.
pub(crate) fn moved_by_height(s: &Style) -> bool {
    let percent = |l: &AutoLength| l.get().is_some_and(|l| l.has_percent());
    s.boxes.position == Position::Relative && (percent(&s.boxes.top) || percent(&s.boxes.bottom))
}

/// How far a box with a relative position is moved.
pub fn relative_offset(s: &Style, width: Px, height: Option<Px>, rtl: bool) -> crate::Pos {
    let b = &s.boxes;
    if b.position != Position::Relative {
        return crate::Pos::default();
    }
    let one = |l: &tb_css::types::AutoLength, base: Option<Px>| match (l.get(), base) {
        (Some(l), None) if l.has_percent() => None,
        (Some(l), base) => Some(length(l, base.unwrap_or(Px::ZERO))),
        _ => None,
    };
    let (left, right) = (one(&b.left, Some(width)), one(&b.right, Some(width)));
    let x = match (left, right) {
        (Some(_), Some(r)) if rtl => -r,
        (Some(l), _) => l,
        (None, Some(r)) => -r,
        _ => Px::ZERO,
    };
    let y = one(&b.top, height).or_else(|| one(&b.bottom, height).map(|v| -v)).unwrap_or(Px::ZERO);
    pos(x, y)
}

impl Pass<'_> {
    pub(crate) fn block_sizes(&self, id: BoxId) -> (Px, Px) {
        let node = self.tree.get(id);
        if let Some(inline) = &node.inline {
            return self.inline_sizes(id, inline);
        }
        let mut out = (Px::ZERO, Px::ZERO);
        for c in &node.children {
            if self.tree.get(*c).is_out_of_flow() {
                continue;
            }
            let (min, max) = self.contribution(*c);
            out = (out.0.max(min), out.1.max(max));
        }
        out
    }

    pub(crate) fn layout_block(&self, id: BoxId, space: &Space) -> Fragment {
        let node = self.tree.get(id);
        let s = &node.style;
        let frame = self.frame(id, space);
        let insets = frame.insets();
        let mut f = Fragment::new(id, Extent { w: frame.width, h: Px::ZERO }, frame.border, frame.padding);
        f.uses_height = frame.uses_height;
        let is_root = node.parent == Some(BoxId::VIEW);
        let apart = space.apart || is_apart(node) || is_root || id == BoxId::VIEW;
        let own = margins(s, space.width);
        let start = pos(insets.left, insets.top + space.lead);

        let element = self
            .doc
            .element(node.node)
            .filter(|e| node.part == Part::Element && e.namespace == Namespace::Html)
            .map(|e| e.name);
        let mut natural;
        let mut flow = Flow { top: Strut::new(own.top), bottom: Strut::new(own.bottom), through: false };
        if let Some(inline) = &node.inline {
            natural = self.layout_lines(&mut f, id, inline, &frame, start);
            flow.through = f.lines.is_empty() && self.can_collapse(node, &frame, &insets, apart, natural);
        } else if element == Some(names::FIELDSET) {
            natural = self.layout_fieldset(&mut f, node, &frame, &insets);
        } else {
            natural = self.layout_flow(&mut f, node, &frame, start, apart, &mut flow, own);
        }
        if let Some(m) = node.marker {
            self.place_marker(&mut f, m, &frame, start, &mut natural);
            flow.through = false;
        }
        if self.is_size_contained(id, false) {
            natural = Px::ZERO;
        }
        let height = frame.content_height(natural + space.lead);
        f.natural = natural + insets.down();
        // The text of a button is in its middle.
        let content = s.flex.align_content;
        if matches!(element, Some(names::BUTTON | names::INPUT)) && height > natural {
            f.shift(Fragment::down((height - natural).half()));
        } else if content.value != AlignValue::Normal {
            f.shift(Fragment::down(distribute(content, height - natural, 1, false).0));
        }
        f.size.h = height + insets.down();
        f.flow = flow;
        f
    }

    /// Whether the margins above and below an empty box touch.
    fn can_collapse(&self, node: &Node, frame: &Frame, insets: &Sides, apart: bool, natural: Px) -> bool {
        !apart
            && insets.down().is_zero()
            && natural.is_zero()
            && frame.height.is_none_or(|h| h.within(frame.min_height, frame.max_height).is_zero())
            && frame.min_height.is_zero()
            && node.marker.is_none()
    }

    /// The space for a block in the flow.
    fn child_space(&self, c: &Node, frame: &Frame, parent: &Style) -> Space {
        let mut space = Space::new(frame.inner(), frame.percent_height());
        space.shrink = across(&c.style, parent).is_some();
        Space { apart: is_apart(c) || c.parent == Some(BoxId::VIEW), ..space }
    }

    fn layout_flow(
        &self,
        f: &mut Fragment,
        node: &Node,
        frame: &Frame,
        start: crate::Pos,
        apart: bool,
        flow: &mut Flow,
        own: Sides,
    ) -> Px {
        let rtl = node.style.is_rtl();
        let insets = frame.insets();
        let open_top = !apart && insets.top.is_zero();
        let open_bottom = !apart && insets.bottom.is_zero() && (frame.height.is_none() || frame.soft);
        let mut strut = if open_top { Strut::new(own.top) } else { Strut::default() };
        // Whether there is something that margins do not go through.
        let mut started = !open_top;
        let mut y = Px::ZERO;
        for &c in &node.children {
            let child = self.tree.get(c);
            if child.is_out_of_flow() {
                let at = y + if started { strut.sum() } else { Px::ZERO };
                let (x, edges) = static_place(&child.style, frame.inner(), rtl);
                f.pending.push(Pending { id: c, at: start + pos(x, at), edges, inline: u32::MAX });
                continue;
            }
            let space = self.child_space(child, frame, &node.style);
            let part = self.layout(c, space);
            let cs = &child.style;
            let m = margins(cs, frame.inner());
            let inner = if space.apart {
                Flow { top: Strut::new(m.top), bottom: Strut::new(m.bottom), through: false }
            } else {
                part.flow
            };
            strut = strut.with(inner.top);
            let at;
            if inner.through {
                at = y + if started { strut.sum() } else { Px::ZERO };
                strut = strut.with(inner.bottom);
            } else {
                if started {
                    y += strut.sum();
                } else {
                    flow.top = strut;
                    started = true;
                }
                at = y;
                y += part.size.h;
                strut = inner.bottom;
            }
            let x = match across(cs, &node.style) {
                Some(a) => along(a, frame.inner() - part.size.w, (m.left, m.right), (false, false), rtl, cs.is_rtl()),
                None => place_across(cs, frame.inner(), part.size.w, rtl),
            };
            let still = start + pos(x, at);
            let mut place = still + relative_offset(cs, frame.inner(), frame.percent_height(), rtl);
            for s in &child.within {
                f.inside_uses_height |= moved_by_height(s);
                place = place + relative_offset(s, frame.inner(), frame.percent_height(), rtl);
            }
            if f.first_baseline.is_none() {
                f.first_baseline = part.first_baseline.map(|b| still.y + b);
            }
            let last = match child.kind {
                _ if cs.is_scroll_container() => Some(part.size.h + m.bottom),
                Kind::Block => part.last_baseline,
                _ => part.first_baseline,
            };
            if let Some(b) = last {
                f.last_baseline = Some(still.y + b);
            }
            f.push(place, part);
        }
        if !started {
            flow.top = strut;
            flow.through = self.can_collapse(node, frame, &insets, apart, Px::ZERO);
            return Px::ZERO;
        }
        if open_bottom {
            let h = frame.content_height(y);
            if h == y && !frame.soft {
                flow.bottom = strut.with(Strut::new(own.bottom));
            }
            return y;
        }
        (y + strut.sum()).not_negative()
    }

    /// The heading of a field set sits in its border.
    fn layout_fieldset(&self, f: &mut Fragment, node: &Node, frame: &Frame, insets: &Sides) -> Px {
        let is_legend = |b: &&BoxId| {
            let n = self.tree.get(**b);
            n.part == Part::Element
                && !n.is_out_of_flow()
                && self.doc.element(n.node).is_some_and(|e| e.name == names::LEGEND)
        };
        let legend = node.children.iter().find(is_legend).copied();
        let mut above = Px::ZERO;
        if let Some(l) = legend {
            let s = &self.tree.get(l).style;
            let part = self.layout(l, Space::new(frame.inner(), None).shrink());
            let x = insets.left + place_across(s, frame.inner(), part.size.w, node.style.is_rtl());
            let m = margins(s, frame.inner());
            above = (part.size.h + m.bottom - frame.border.top).not_negative();
            f.legend = Some(Area::new(pos(x, m.top), part.size));
            f.push(pos(x, m.top), part);
        }
        // Everything else as if the heading was not there.
        let rest =
            Node { children: node.children.iter().copied().filter(|c| Some(*c) != legend).collect(), ..node.bare() };
        let start = pos(insets.left, insets.top + above);
        above + self.layout_flow(f, &rest, frame, start, true, &mut Flow::default(), Sides::default())
    }

    /// Puts the mark of an item of a list next to its first line, which has to be as low
    /// as the mark is high.
    fn place_marker(&self, f: &mut Fragment, id: BoxId, frame: &Frame, start: crate::Pos, natural: &mut Px) {
        let m = self.tree.get(id);
        let part = self.layout(id, Space::new(frame.inner(), None).shrink());
        let own = part.last_baseline.unwrap_or(part.size.h);
        let baseline = match f.first_baseline {
            Some(b) => {
                let down = (start.y + own - b).not_negative();
                f.shift(Fragment::down(down));
                *natural += down;
                b + down
            }
            None => {
                // The mark alone makes a line.
                let quirk = if self.tree.get(f.id).children.is_empty() { Px::ZERO } else { frame.insets().down() };
                *natural = (*natural).max(part.size.h - quirk);
                f.first_baseline = Some(start.y + own);
                f.last_baseline = f.last_baseline.or(f.first_baseline);
                start.y + own
            }
        };
        let w = part.size.w;
        let (before, after) = self.marker_margins(m, w);
        let rtl = self.tree.get(f.id).style.is_rtl();
        let x = if rtl { start.x + frame.inner() - before - w } else { start.x + before };
        let _ = after;
        f.push(pos(x, baseline - own), part);
    }

    /// Margins of a mark outside of the item, before and after it.
    pub(crate) fn marker_margins(&self, m: &Node, width: Px) -> (Px, Px) {
        let font = self.fonts.get(&m.style, m.language);
        let ascent = font.heights.ascent.f();
        match &m.symbol {
            Some(Symbol::Triangle(_)) => (-width, Px::ZERO),
            Some(_) => {
                let offset = Px::new((ascent * 2.0 / 3.0).floor());
                (-offset - Px::int(8), offset + Px::int(8) - width)
            }
            None if m.image.is_some() => (-width - Px::int(7), Px::int(7)),
            None => (-width, Px::ZERO),
        }
    }
}

impl Node {
    /// The same box without anything in it.
    fn bare(&self) -> Node {
        let mut n = Node::plain(self.node, self.part, self.kind, self.style.clone(), self.language);
        n.parent = self.parent;
        n
    }
}
