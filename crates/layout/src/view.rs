//! The layout of a whole document and what can be asked about it.

use crate::Pass;
use crate::block::relative_offset;
use crate::fonts::Fonts;
use crate::fragment::{Fragment, LineItem};
use crate::px::{Area, Extent, Pos, Px};
use crate::space::Space;
use crate::tree::{BoxId, Host, Place, Placement, Tree};
use std::rc::Rc;
use tb_css::styler::{Damage, Styler};
use tb_css::types::ContainerType;
use tb_dom::{Change, Document, NodeId};

#[derive(Default)]
pub struct Layout {
    pub tree: Tree,
    pub fonts: Rc<Fonts>,
    root: Option<Rc<Fragment>>,
    viewport: Extent,
}

impl Layout {
    /// Takes over what has changed in the document and in styles.
    pub fn update(
        &mut self,
        doc: &Document,
        styler: &Styler,
        host: &dyn Host,
        changes: &[Change],
        damage: &[(NodeId, Damage)],
    ) {
        self.tree.update(doc, styler, &self.fonts, host, changes, damage);
    }

    /// Everything again with other fonts.
    pub fn renew(&mut self, doc: &Document, styler: &Styler, host: &dyn Host) {
        self.fonts.forget();
        self.tree.renew(doc, styler, &self.fonts, host);
    }

    /// The natural size of a replaced element is different now.
    pub fn resized(&mut self, node: NodeId) {
        match self.tree.place(node) {
            Place::Box(b) | Place::Inline(b, _) => self.tree.invalidate(b),
            _ => {}
        }
    }

    /// Computes all positions. Returns whether there is something new.
    pub fn run(&mut self, doc: &Document, host: &dyn Host, width: f32, height: f32) -> bool {
        let viewport = Extent { w: Px::new(width), h: Px::new(height) };
        self.viewport = viewport;
        let pass = Pass { tree: &self.tree, doc, fonts: &self.fonts, host };
        let space = Space {
            fixed_width: Some(viewport.w),
            fixed_height: Some(viewport.h),
            ..Space::new(viewport.w, Some(viewport.h))
        };
        let f = pass.layout(BoxId::VIEW, space);
        if self.root.as_ref().is_some_and(|r| Rc::ptr_eq(r, &f)) {
            return false;
        }
        self.root = Some(f.clone());
        // Only what has another result than before needs to be looked at.
        let mut stack = vec![(f, BoxId::VIEW, Pos::default())];
        while let Some((f, parent, at)) = stack.pop() {
            let n = self.tree.get_mut(f.id);
            let old = n.placed.replace(Placement { fragment: f.clone(), parent, at });
            let same = old.as_ref().is_some_and(|p| Rc::ptr_eq(&p.fragment, &f));
            if !same {
                // What was in there may be nowhere now.
                for c in old.iter().flat_map(|p| &p.fragment.children) {
                    let id = c.fragment.id;
                    if self.tree.exists(id) && self.tree.get(id).placed.as_ref().is_some_and(|p| p.parent == f.id) {
                        self.tree.get_mut(id).placed = None;
                    }
                }
                stack.extend(f.children.iter().map(|c| (c.fragment.clone(), f.id, c.at)));
            }
        }
        true
    }

    pub fn root(&self) -> Option<&Rc<Fragment>> {
        self.root.as_ref()
    }

    pub fn placed(&self, id: BoxId) -> Option<&Placement> {
        if self.tree.exists(id) { self.tree.get(id).placed.as_ref() } else { None }
    }

    /// The areas of an element, each relative to a box.
    pub fn areas(&self, doc: &Document, node: NodeId) -> Vec<(BoxId, Area)> {
        match self.tree.place(node) {
            Place::None | Place::Contents => Vec::new(),
            Place::Around => {
                doc.children(node).flat_map(|c| self.areas(doc, c)).map(|(b, _)| (b, self.strip(b))).collect()
            }
            Place::Box(b) => self.placed(b).map(|p| (b, p.fragment.area())).into_iter().collect(),
            Place::Inline(first, _) => {
                let mut out = Vec::new();
                self.inline_areas(doc, first, node, &mut out);
                out
            }
        }
    }

    /// The box whose lines a text is in.
    pub fn box_of_text(&self, doc: &Document, text: NodeId) -> Option<BoxId> {
        let has = |b: &BoxId| self.tree.get(*b).inline.as_ref().is_some_and(|i| i.nodes.contains(&text));
        let block = doc.ancestors(text).find_map(|a| match self.tree.place(a) {
            Place::Box(b) | Place::Inline(b, _) => Some(b),
            _ => None,
        })?;
        if has(&block) {
            return Some(block);
        }
        let n = self.tree.get(block);
        let outer = if n.part == crate::Part::Anonymous { n.parent? } else { block };
        self.tree.get(outer).children.iter().copied().find(has)
    }

    /// The areas of a part of a text, by its bytes, relative to a box.
    pub fn text_areas(&self, doc: &Document, text: NodeId, from: usize, to: usize) -> Vec<(BoxId, Area)> {
        let Some(b) = self.box_of_text(doc, text) else { return Vec::new() };
        let n = self.tree.get(b);
        let (Some(inline), Some(placed)) = (&n.inline, &n.placed) else { return Vec::new() };
        let (Some(a), Some(z)) = (inline.offset_of(text, from), inline.offset_of(text, to)) else { return Vec::new() };
        if a == z {
            return crate::caret::caret(inline, &placed.fragment, a, from == 0).map(|a| (b, a)).into_iter().collect();
        }
        crate::caret::areas(inline, &placed.fragment, a, z).into_iter().map(|a| (b, a)).collect()
    }

    /// The text and the position in it, in bytes, that is nearest to a point in a box.
    pub fn text_at(&self, b: BoxId, x: f32, y: f32) -> Option<(NodeId, usize)> {
        let n = self.tree.get(b);
        let (inline, placed) = (n.inline.as_ref()?, n.placed.as_ref()?);
        let (offset, _) = crate::caret::offset_at(inline, &placed.fragment, x, y)?;
        inline.node_at(offset)
    }

    /// The area of a block for an inline element around it: the whole width that is there,
    /// and without a position of its own.
    fn strip(&self, b: BoxId) -> Area {
        let Some(p) = self.placed(b) else { return Area::default() };
        let n = self.tree.get(b);
        let Some(around) = self.placed(p.parent) else { return p.fragment.area() };
        let (inner, rtl) = (around.fragment.content_area(), self.tree.get(p.parent).style.is_rtl());
        let offset = |s| relative_offset(s, inner.size().w, None, rtl);
        let moved = n.within.iter().map(|s| offset(s)).fold(Pos::default(), |a, b| a + b);
        let area = p.fragment.area();
        let x = moved.x - p.at.x;
        Area { x0: inner.x0 + x, x1: inner.x1 + x, ..area.moved(-offset(&n.style)) }
    }

    /// The parts of an inline element and the blocks in it, in all boxes that go on with it.
    fn inline_areas(&self, doc: &Document, first: BoxId, node: NodeId, out: &mut Vec<(BoxId, Area)>) {
        let n = self.tree.get(first);
        let siblings = match n.parent {
            Some(p) if n.part == crate::Part::Anonymous => &self.tree.get(p).children[..],
            _ => &[],
        };
        let mut start = siblings.iter().position(|b| *b == first).unwrap_or(0);
        // Blocks can come before the first part.
        while start > 0 && {
            let b = self.tree.get(siblings[start - 1]);
            b.part != crate::Part::Anonymous && doc.contains(node, b.node)
        } {
            start -= 1;
        }
        let mut at = Some(siblings.get(start).copied().unwrap_or(first));
        let mut next = siblings.iter().skip(start + 1);
        while let Some(b) = at {
            let n = self.tree.get(b);
            let index = n.inline.as_ref().and_then(|i| {
                i.boxes
                    .iter()
                    .position(|x| x.node == node && x.part == crate::Part::Element)
                    .map(|x| (x as u32, i.boxes[x].continues))
            });
            let Some(p) = &n.placed else { break };
            match index {
                Some((index, continues)) => {
                    for i in p.fragment.lines.iter().flat_map(|l| &l.items) {
                        if let LineItem::Box { index: i, area, .. } = i
                            && *i == index
                        {
                            out.push((b, *area));
                        }
                    }
                    if !continues {
                        break;
                    }
                }
                // A block between two parts.
                None if n.part != crate::Part::Anonymous && !doc.contains(node, n.node) => break,
                None => out.push((b, self.strip(b))),
            }
            at = next.next().copied();
        }
    }

    /// Sizes of elements that queries can refer to.
    pub fn containers(&self) -> Vec<(NodeId, (f32, f32))> {
        let all = self.tree.nodes.iter().flatten().filter(|n| n.style.boxes.container_type != ContainerType::Normal);
        all.filter_map(|n| {
            let s = n.placed.as_ref()?.fragment.content_area().size();
            Some((n.node, (s.w.f(), s.h.f())))
        })
        .collect()
    }
}
