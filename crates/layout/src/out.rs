//! Boxes that are not in the flow, and what is done with every box in the end.

use crate::Pass;
use crate::fragment::{Child, Edge, Fragment, LineItem, Pending};
use crate::px::{Area, Extent, Px, pos};
use crate::space::{Space, border, length, margins, padding};
use crate::tree::{BoxId, Kind, Part};
use tb_css::properties::Style;
use tb_css::styler::contains_fixed;
use tb_css::types::{Align, AlignValue, AutoLength, Overflow, Position, Size};
use tb_gfx::Transform;

/// The transform of a box of this size around its origin, if it has any.
pub fn transform_of(s: &Style, w: f32, h: f32) -> Option<Transform> {
    let e = &s.effects;
    if e.transform.0.is_empty() && e.translate.0.is_none() && e.rotate.0.is_none() && e.scale.0.is_none() {
        return None;
    }
    let (x, y) = (e.transform_origin.0.resolve(w), e.transform_origin.1.resolve(h));
    let mut m = Transform::translate(x, y);
    if let Some((tx, ty)) = &e.translate.0 {
        m = m.then_inner(&Transform::translate(tx.resolve(w), ty.resolve(h)));
    }
    if let Some(a) = e.rotate.0 {
        m = m.then_inner(&Transform::rotate(a.to_radians()));
    }
    if let Some((sx, sy)) = e.scale.0 {
        m = m.then_inner(&Transform::scale(sx, sy));
    }
    m = m.then_inner(&e.transform.matrix(w, h));
    Some(m.then_inner(&Transform::translate(-x, -y)))
}

/// How a box is aligned in the space between its insets.
fn aligned(a: Align) -> Option<Edge> {
    match a.value {
        AlignValue::Center => Some(Edge::Center),
        AlignValue::Start | AlignValue::SelfStart | AlignValue::FlexStart | AlignValue::Left => Some(Edge::Start),
        AlignValue::End | AlignValue::SelfEnd | AlignValue::FlexEnd | AlignValue::Right => Some(Edge::End),
        _ => None,
    }
}

impl Pass<'_> {
    /// Places boxes that are positioned in this one and finds out how far the content
    /// reaches.
    pub(crate) fn finish(&self, mut f: Fragment) -> Fragment {
        let node = self.tree.get(f.id);
        let is_view = f.id == BoxId::VIEW;
        let fixed = is_view || contains_fixed(&node.style);
        if (fixed || node.is_positioned()) && !f.pending.is_empty() {
            let area = f.padding_area();
            // More can turn up inside of those that are placed.
            let mut kept = Vec::new();
            while !f.pending.is_empty() {
                for p in std::mem::take(&mut f.pending) {
                    let is_fixed = self.tree.get(p.id).style.boxes.position == Position::Fixed;
                    if is_fixed && !fixed {
                        kept.push(p);
                    } else {
                        let c = self.layout_out(&p, area, node.style.is_rtl());
                        f.push(c.at, c.fragment);
                    }
                }
            }
            f.pending = kept;
        }
        if node.part == Part::Anonymous {
            f.uses_height |= f.inside_uses_height;
        }
        if node.style.is_scroll_container() {
            // What is scrolled cannot be aligned outside of the box.
            f.first_baseline = f.first_baseline.map(|b| b.within(Px::ZERO, f.size.h));
            f.last_baseline = f.last_baseline.map(|b| b.within(Px::ZERO, f.size.h));
        }
        f.overflow = self.overflow(&f);
        f
    }

    fn overflow(&self, f: &Fragment) -> Area {
        let node = self.tree.get(f.id);
        let is_view = f.id == BoxId::VIEW;
        let mut all = f.area();
        let scrolls = node.style.is_scroll_container();
        if scrolls || is_view {
            all = f.padding_area();
        }
        let mut content: Option<Area> = None;
        let mut add = |a: Area, flows: bool| {
            all = all.with(&a);
            if flows {
                content = Some(content.map_or(a, |c| c.with(&a)));
            }
        };
        for c in &f.children {
            let n = self.tree.get(c.fragment.id);
            let s = &n.style;
            if is_view && s.boxes.position == Position::Fixed {
                continue;
            }
            let own = c.fragment.area();
            let mut area = own;
            let o = c.fragment.overflow;
            if s.boxes.overflow_x == Overflow::Visible {
                (area.x0, area.x1) = (area.x0.min(o.x0), area.x1.max(o.x1));
            }
            if s.boxes.overflow_y == Overflow::Visible {
                (area.y0, area.y1) = (area.y0.min(o.y0), area.y1.max(o.y1));
            }
            let mut own = own;
            if let Some(m) = transform_of(s, own.x1.f(), own.y1.f()) {
                area = Area::from_rect(&m.apply_rect(&area.rect()));
                own = Area::from_rect(&m.apply_rect(&own.rect()));
            }
            if !n.is_out_of_flow() && scrolls {
                // Margins at the end count too.
                let m = margins(s, f.content_area().size().w);
                let mut outer = own;
                outer.x1 += m.right.not_negative();
                outer.y1 += m.bottom.not_negative();
                add(outer.moved(c.at), true);
            }
            add(area.moved(c.at), false);
        }
        for l in &f.lines {
            add(l.area, true);
            for i in &l.items {
                if let LineItem::Box { area, .. } = i {
                    add(*area, true);
                }
            }
        }
        // What is scrolled ends with the padding.
        if scrolls && let Some(mut c) = content {
            c.x1 += f.padding.right;
            c.y1 += f.padding.bottom;
            all = all.with(&c);
        }
        if scrolls || is_view {
            // There is no way to what is before the start.
            let own = f.padding_area();
            all.y0 = own.y0;
            if node.style.is_rtl() {
                all.x1 = own.x1;
            } else {
                all.x0 = own.x0;
            }
        }
        all
    }

    /// Lays out a box within the area that it is positioned in.
    pub(crate) fn layout_out(&self, p: &Pending, area: Area, rtl: bool) -> Child {
        let node = self.tree.get(p.id);
        let s = &node.style;
        let b = &s.boxes;
        let Extent { w, h } = area.size();
        let m = margins(s, w);
        let inset = |l: &AutoLength, base: Px| l.get().map(|l| length(l, base));
        let (left, right) = (inset(&b.left, w), inset(&b.right, w));
        let (top, bottom) = (inset(&b.top, h), inset(&b.bottom, h));
        let replaced = node.kind == Kind::Replaced;
        let insets = border(s) + padding(s, w);
        let mut space = Space::new(w, Some(h));
        let (justify, align) = (aligned(s.flex.justify_self), aligned(s.flex.align_self));
        let static_x = p.at.x - area.x0;
        if (b.width.is_auto() || b.width == Size::FitContent) && !replaced {
            let middle = left.is_none() && right.is_none() && p.edges.0 == Edge::Center;
            let available = match (left, right) {
                (Some(l), Some(r)) => (w - l - r).not_negative(),
                (Some(l), None) => w - l,
                (None, Some(r)) => w - r,
                (None, None) => match p.edges.0 {
                    Edge::Start => w - static_x,
                    Edge::End => static_x,
                    Edge::Center => w,
                },
            };
            let available = if middle { static_x.min(w - static_x) + static_x.min(w - static_x) } else { available };
            let available = (available - m.across()).max(insets.across());
            let both = left.is_some() && right.is_some();
            let stretch = both && justify.is_none() && node.kind != Kind::Table && b.width.is_auto();
            let has_ratio = b.aspect_ratio.ratio.is_some()
                && (b.height.length().is_some() || top.is_some() && bottom.is_some() && !stretch);
            let mut width = if stretch && !has_ratio { Some(available) } else { None };
            if width.is_none() && !has_ratio {
                let (min, max) = self.sizes_in(p.id, w);
                width = Some(available.min(max).max(min));
            }
            let limits = self.width_limits(p.id, &space, insets.across(), m.across());
            space.fixed_width = width.map(|v| v.within(limits.0, limits.1));
            space.shrink = true;
        }
        if let (true, false, Some(t), Some(e), None) = (b.height.is_auto(), replaced, top, bottom, align)
            && (b.aspect_ratio.ratio.is_none() || space.fixed_width.is_none())
        {
            let height = (h - t - e - m.down() - insets.down()).not_negative();
            let mut uses = false;
            let ends = (insets.down(), m.down());
            let limit = |size: &Size, uses: &mut bool| self.height_for(s, size, &space, ends, uses);
            let min = limit(&b.min_height, &mut uses).unwrap_or(Px::ZERO);
            let max = limit(&b.max_height, &mut uses).unwrap_or(Px::MAX).max(min);
            space.fixed_height = Some(height.within(min, max) + insets.down());
        }
        let part = self.layout(p.id, space);
        let size = part.size;
        // Along one axis: insets, margins with those that are `auto`, and the static place.
        #[derive(Clone, Copy)]
        struct Axis {
            whole: Px,
            size: Px,
            before: Option<Px>,
            after: Option<Px>,
            margins: (Px, Px),
            auto: (bool, bool),
            align: Option<Edge>,
            fallback: (Px, Edge),
            reverse: bool,
        }
        let place = |a: Axis| -> Px {
            let (m0, m1) = a.margins;
            match (a.before, a.after) {
                (Some(l), Some(r)) => {
                    let free = a.whole - l - r - a.size - m0 - m1;
                    // What is too large stays in the box around it, or begins where it should.
                    if let Some(e) = a.align.filter(|_| free < Px::ZERO && a.auto == (false, false)) {
                        let back = match e {
                            Edge::Start => Px::ZERO,
                            Edge::Center => free.half(),
                            Edge::End => free,
                        };
                        let first = l.min(Px::ZERO) + m0;
                        return if a.size + m0 + m1 > a.whole { first } else { (l + m0 + back).max(first) };
                    }
                    match a.auto {
                        (true, true) if free > Px::ZERO => l + free.half(),
                        (true, true) if a.reverse => l + free,
                        (true, false) => l + free,
                        (false, true) => l + m0,
                        _ => match a.align {
                            Some(Edge::Center) => l + m0 + free.half(),
                            Some(Edge::End) => l + m0 + free,
                            None if a.reverse => l + m0 + free,
                            _ => l + m0,
                        },
                    }
                }
                (Some(l), None) => l + m0,
                (None, Some(r)) => a.whole - r - m1 - a.size,
                (None, None) => match a.fallback.1 {
                    Edge::Start => a.fallback.0 + m0,
                    Edge::Center => a.fallback.0 + (m0 - m1 - a.size).half(),
                    Edge::End => a.fallback.0 - m1 - a.size,
                },
            }
        };
        let x = place(Axis {
            whole: w,
            size: size.w,
            before: left,
            after: right,
            margins: (m.left, m.right),
            auto: (b.margin_left.is_auto(), b.margin_right.is_auto()),
            align: justify,
            fallback: (static_x, p.edges.0),
            reverse: rtl,
        });
        let y = place(Axis {
            whole: h,
            size: size.h,
            before: top,
            after: bottom,
            margins: (m.top, m.bottom),
            auto: (b.margin_top.is_auto(), b.margin_bottom.is_auto()),
            align,
            fallback: (p.at.y - area.y0, p.edges.1),
            reverse: false,
        });
        Child { at: area.at() + pos(x, y), fragment: part }
    }
}
