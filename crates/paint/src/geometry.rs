//! Where boxes are in the window: with scrolling, transforms and boxes that stick to an
//! edge while others are scrolled.

use std::cell::RefCell;
use tb_css::properties::Style;
use tb_css::types::{AutoLength, Overflow, Position, ScrollbarWidth};
use tb_dom::{Document, NodeId, names};
use tb_gfx::{Point, Rect, Transform, pt};
use tb_layout::{Area, BoxId, Kind, Layout, transform_of};

/// A box that has been placed. Positions are in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Local {
    /// From the coordinates that the box has to the window.
    pub m: Transform,
    /// The corner of its border.
    pub at: Point,
}

/// A handle for scrolling, relative to its box in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub track: Rect,
    pub thumb: Rect,
}

/// The space that a handle for scrolling takes at the edge, on top of the content.
const BAR: f32 = 11.0;

pub struct Geometry<'a> {
    pub doc: &'a Document,
    pub layout: &'a Layout,
    /// How far elements are scrolled, in CSS pixels; the window is [`Document::ROOT`].
    scroll: &'a dyn Fn(NodeId) -> (f32, f32),
    /// Device pixels in a CSS pixel.
    pub scale: f32,
    known: RefCell<Vec<Option<Local>>>,
}

impl<'a> Geometry<'a> {
    pub fn new(
        doc: &'a Document,
        layout: &'a Layout,
        scroll: &'a dyn Fn(NodeId) -> (f32, f32),
        scale: f32,
    ) -> Geometry<'a> {
        Geometry { doc, layout, scroll, scale, known: RefCell::default() }
    }

    /// Where a box is.
    pub fn of(&self, id: BoxId) -> Local {
        if let Some(Some(l)) = self.known.borrow().get(id.index()) {
            return *l;
        }
        let l = self.find(id);
        let mut known = self.known.borrow_mut();
        if known.len() <= id.index() {
            known.resize(id.index() + 1, None);
        }
        known[id.index()] = Some(l);
        l
    }

    fn find(&self, id: BoxId) -> Local {
        let nowhere = Local { m: Transform::IDENTITY, at: Point::default() };
        if id == BoxId::VIEW {
            return nowhere;
        }
        let Some(p) = self.layout.placed(id) else { return nowhere };
        let k = self.scale;
        let outer = self.of(p.parent);
        let style = &self.layout.tree.get(id).style;
        let mut at = pt(outer.at.x + p.at.x.f() * k, outer.at.y + p.at.y.f() * k);
        if p.parent != BoxId::VIEW || style.boxes.position != Position::Fixed {
            let s = self.scrolled(p.parent);
            at = pt(at.x - s.x, at.y - s.y);
        }
        if style.boxes.position == Position::Sticky {
            let s = self.sticky(id, style);
            at = pt(at.x + s.x, at.y + s.y);
        }
        let size = p.fragment.size;
        let m = match transform_of(style, size.w.f(), size.h.f()) {
            Some(own) => outer.m.then_inner(&self.around(at, &own)),
            None => outer.m,
        };
        Local { m, at }
    }

    /// A transform of a box in CSS pixels as one of the coordinates around it.
    fn around(&self, at: Point, own: &Transform) -> Transform {
        let (x, y, k) = (at.x.round(), at.y.round(), self.scale);
        Transform::translate(x, y)
            .then_inner(&Transform::new(own.a, own.b, own.c, own.d, own.e * k, own.f * k))
            .then_inner(&Transform::translate(-x, -y))
    }

    /// How far the content of a box is scrolled, in device pixels.
    pub fn scrolled(&self, id: BoxId) -> Point {
        let node = self.layout.tree.get(id).node;
        if id != BoxId::VIEW && !self.scrolls(id) {
            return Point::default();
        }
        let (x, y) = (self.scroll)(if id == BoxId::VIEW { Document::ROOT } else { node });
        pt((x * self.scale).round(), (y * self.scale).round())
    }

    /// Whether the overflow of an element is that of the window.
    pub fn is_for_window(&self, id: BoxId) -> bool {
        let n = self.layout.tree.get(id);
        let Some(root) = self.doc.document_element() else { return false };
        if n.part != tb_layout::Part::Element {
            return false;
        }
        n.node == root || {
            let is_visible = |b: BoxId| {
                let s = &self.layout.tree.get(b).style.boxes;
                s.overflow_x == Overflow::Visible && s.overflow_y == Overflow::Visible
            };
            self.doc.is_element(n.node, names::BODY)
                && self.doc.parent(n.node) == Some(root)
                && matches!(self.layout.tree.place(root), tb_layout::Place::Box(b) if is_visible(b))
        }
    }

    /// Whether a box has a scroll offset of its own.
    pub fn scrolls(&self, id: BoxId) -> bool {
        let n = self.layout.tree.get(id);
        id == BoxId::VIEW || n.style.is_scroll_container() && n.kind != Kind::Replaced && !self.is_for_window(id)
    }

    /// The part that cuts off what overflows, which can be more than the box in a direction
    /// that is not cut off.
    pub fn clips(&self, id: BoxId) -> bool {
        let n = self.layout.tree.get(id);
        let b = &n.style.boxes;
        (b.overflow_x != Overflow::Visible || b.overflow_y != Overflow::Visible) && !self.is_for_window(id)
    }

    /// The closest box around another one that can be scrolled.
    pub fn scroller_of(&self, id: BoxId) -> BoxId {
        let mut at = id;
        while let Some(p) = self.layout.placed(at) {
            if at == BoxId::VIEW {
                break;
            }
            at = p.parent;
            if self.scrolls(at) {
                return at;
            }
        }
        BoxId::VIEW
    }

    fn sticky(&self, id: BoxId, style: &Style) -> Point {
        let Some(p) = self.layout.placed(id) else { return Point::default() };
        let k = self.scale;
        let scroller = self.scroller_of(id);
        let Some(outer) = self.layout.placed(scroller) else { return Point::default() };
        let base = self.of(scroller).at;
        // Relative to the window that the content is seen through.
        let window = outer.fragment.padding_area();
        let (left, top) = (base.x + window.x0.f() * k, base.y + window.y0.f() * k);
        let (w, h) = (window.size().w.f(), window.size().h.f());
        let to_window = |b: BoxId, r: Area| {
            let l = self.of(b);
            let s = self.scrolled(b);
            let r = r.rect();
            Rect::new(l.at.x + r.x * k - s.x - left, l.at.y + r.y * k - s.y - top, r.w * k, r.h * k)
        };
        let own = to_window(p.parent, Area::new(p.at, p.fragment.size));
        // It stays within the box around it, which is the whole table for its parts.
        let mut around = p.parent;
        while let Some(q) = self.layout.placed(around)
            && matches!(self.layout.tree.get(around).kind, Kind::Row | Kind::RowGroup)
        {
            around = q.parent;
        }
        let Some(q) = self.layout.placed(around) else { return Point::default() };
        let mut room = q.fragment.content_area();
        if self.scrolls(around) {
            let all = q.fragment.overflow;
            (room.x1, room.y1) = (room.x1.max(all.x1), room.y1.max(all.y1));
        }
        let room = to_window(around, room);
        let b = &style.boxes;
        let inset = |l: &AutoLength, base: f32| l.get().map(|l| l.resolve(base) * k);
        let margin = |l: &AutoLength| l.get().map_or(0.0, |l| l.resolve(q.fragment.size.w.f())) * k;
        let shift = |start: Option<f32>, end: Option<f32>, own: (f32, f32), room: (f32, f32), size: f32| {
            let mut d = 0.0f32;
            if let Some(e) = end {
                d = (size * k - e - own.1).min(0.0).max((room.0 - own.0).min(0.0));
            }
            if let Some(s) = start {
                d = d.max((s - own.0).max(0.0).min((room.1 - own.1).max(0.0)));
            }
            d
        };
        let x = shift(
            inset(&b.left, w),
            inset(&b.right, w),
            (own.x, own.right()),
            (room.x + margin(&b.margin_left), room.right() - margin(&b.margin_right)),
            w,
        );
        let y = shift(
            inset(&b.top, h),
            inset(&b.bottom, h),
            (own.y, own.bottom()),
            (room.y + margin(&b.margin_top), room.bottom() - margin(&b.margin_bottom)),
            h,
        );
        pt(x, y)
    }

    /// The areas of an element in the window, in CSS pixels.
    pub fn rects(&self, node: NodeId) -> Vec<Rect> {
        let areas = self.layout.areas(self.doc, node);
        areas.iter().map(|(b, a)| self.to_window(*b, *a)).collect()
    }

    /// The smallest rectangle around an area of a box, in CSS pixels of the window.
    pub fn to_window(&self, id: BoxId, area: Area) -> Rect {
        let l = self.of(id);
        let r = area.rect().scale(self.scale).translate(l.at.x, l.at.y);
        l.m.apply_rect(&r).scale(1.0 / self.scale)
    }

    /// From a point in the window to one relative to the border of a box, in CSS pixels.
    pub fn to_box(&self, id: BoxId, p: Point) -> Option<Point> {
        let l = self.of(id);
        let q = l.m.invert()?.apply(pt(p.x * self.scale, p.y * self.scale));
        Some(pt((q.x - l.at.x) / self.scale, (q.y - l.at.y) / self.scale))
    }

    /// The handle for scrolling in one direction, or `None` if there is nothing to scroll.
    pub fn bar(&self, id: BoxId, vertical: bool) -> Option<Bar> {
        if !self.scrolls(id) {
            return None;
        }
        let tree = &self.layout.tree;
        let b = &self.style_for_scrolling(id).boxes;
        let overflow = if vertical { b.overflow_y } else { b.overflow_x };
        if matches!(overflow, Overflow::Hidden | Overflow::Clip) || b.scrollbar_width == ScrollbarWidth::None {
            return None;
        }
        let ranges = self.scroll_range(id);
        let range = if vertical { ranges.1 } else { ranges.0 };
        if range < 0.5 {
            return None;
        }
        let r = self.layout.placed(id)?.fragment.padding_area().rect();
        let node = if id == BoxId::VIEW { Document::ROOT } else { tree.get(id).node };
        let offset = (self.scroll)(node);
        let offset = if vertical { offset.1 } else { offset.0 };
        // Leaves room for the other one.
        let other = if vertical { ranges.0 } else { ranges.1 };
        let corner = if other >= 0.5 { BAR } else { 0.0 };
        let (len, all) = if vertical { (r.h - corner, r.h + range) } else { (r.w - corner, r.w + range) };
        if len < 8.0 {
            return None;
        }
        let size = (len * (len / all)).max(28.0).min(len);
        let at = (offset / range).clamp(0.0, 1.0) * (len - size);
        Some(if vertical {
            let x = r.right() - BAR;
            Bar { track: Rect::new(x, r.y, BAR, len), thumb: Rect::new(x, r.y + at, BAR, size) }
        } else {
            let y = r.bottom() - BAR;
            Bar { track: Rect::new(r.x, y, len, BAR), thumb: Rect::new(r.x + at, y, size, BAR) }
        })
    }

    /// Those of the window belong to the elements that stand for it.
    fn style_for_scrolling(&self, id: BoxId) -> &Style {
        let tree = &self.layout.tree;
        let own = &tree.get(id).style;
        if id != BoxId::VIEW {
            return own;
        }
        let place = |n: Option<NodeId>| match tree.place(n?) {
            tb_layout::Place::Box(b) => Some(&tree.get(b).style),
            _ => None,
        };
        let hides = |s: &Style| s.boxes.overflow_y != Overflow::Visible || s.boxes.overflow_x != Overflow::Visible;
        let Some(root) = place(self.doc.document_element()) else { return own };
        if hides(root) { root } else { place(self.doc.body()).filter(|s| hides(s)).unwrap_or(root) }
    }

    /// What happens to the content that does not fit, across and down.
    pub fn overflow(&self, id: BoxId) -> (Overflow, Overflow) {
        let b = &self.style_for_scrolling(id).boxes;
        (b.overflow_x, b.overflow_y)
    }

    /// The largest offsets that a box can be scrolled to.
    pub fn scroll_range(&self, id: BoxId) -> (f32, f32) {
        let Some(p) = self.layout.placed(id) else { return (0.0, 0.0) };
        let (all, seen) = (p.fragment.overflow, p.fragment.padding_area());
        ((all.x1 - seen.x1).f().max(0.0), (all.y1 - seen.y1).f().max(0.0))
    }
}
