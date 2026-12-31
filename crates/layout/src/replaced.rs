//! Boxes with content that has a size of its own, such as images.

use crate::Pass;
use crate::fragment::{Flow, Fragment, Strut};
use crate::px::{Extent, Px};
use crate::space::{Space, border, margins, padding, ratio};
use crate::tree::{Baseline, BoxId, Natural, Part, Symbol};
use tb_css::types::BoxSizing;

impl Pass<'_> {
    pub fn natural(&self, id: BoxId) -> Natural {
        let n = self.tree.get(id);
        let exact = |w: f32, h: f32| Natural { width: Some(w), height: Some(h), ..Natural::default() };
        if let Some(symbol) = &n.symbol {
            // The size of the character that is drawn as a shape.
            let font = self.fonts.get(&n.style, n.language);
            let (ascent, height) = (font.heights.ascent.f(), font.line_height().f());
            let above = ((height - (font.heights.ascent + font.heights.descent).f()) / 2.0).floor();
            let w = match symbol {
                Symbol::Triangle(_) => (font.text.size * 0.66).round() + 4.0,
                _ => ((ascent * 2.0 / 3.0).floor() + 1.0).div_euclid(2.0) + 2.0,
            };
            let mut natural = exact(w, height);
            natural.baseline = Some(Baseline::FromTop(above + ascent));
            return natural;
        }
        if let Some(i) = &n.image {
            let mut natural = self.host.image(i, &n.style);
            if n.part == Part::Marker && natural.width.is_none() {
                // Gradients as marks are as large as the text.
                let size = self.fonts.get(&n.style, n.language).heights.ascent.f() / 2.0;
                natural = exact(size, size);
            }
            return natural;
        }
        self.host.natural(n.node, &n.style)
    }

    /// The width of the content for a style without one.
    pub(crate) fn replaced_sizes(&self, id: BoxId) -> (Px, Px) {
        let s = &self.tree.get(id).style;
        let natural = self.natural(id);
        let r = ratio(s, Some(&natural));
        let insets = border(s) + padding(s, Px::ZERO);
        let mut no = false;
        let space = Space::new(Px::ZERO, None);
        let limit = |size, no: &mut bool| self.height_for(s, size, &space, (insets.down(), Px::ZERO), no);
        let height = limit(&s.boxes.height, &mut no);
        let w = match (height, r) {
            (Some(h), Some(r)) => h.times(r),
            _ => {
                let mut w = natural.width.map(Px::new).or_else(|| Some(Px::new(natural.height? * r?)));
                // Limits of the height scale the width too.
                if let (Some(own), Some(r)) = (w, r) {
                    let h = own.times(1.0 / r);
                    let max = limit(&s.boxes.max_height, &mut no).unwrap_or(Px::MAX);
                    let min = limit(&s.boxes.min_height, &mut no).unwrap_or(Px::ZERO);
                    if h > max || h < min {
                        w = Some(h.within(min, max).times(r));
                    }
                }
                w.unwrap_or(Px::int(300))
            }
        };
        (w, w)
    }

    pub(crate) fn layout_replaced(&self, id: BoxId, space: &Space) -> Fragment {
        let node = self.tree.get(id);
        let s = &node.style;
        let b = &s.boxes;
        let natural = self.natural(id);
        let r = ratio(s, Some(&natural)).or_else(|| Some(natural.width? / natural.height?)).filter(|r| *r > 0.0);
        // Something without any size of its own does not keep that of others.
        let r = if natural.ratio.is_none() && b.aspect_ratio.ratio.is_none() { None } else { r };
        let own_ratio = b.aspect_ratio.ratio.is_some() && (!b.aspect_ratio.auto || natural.ratio.is_none());
        let (own, pad) = (border(s), padding(s, space.width));
        let insets = own + pad;
        let m = margins(s, space.width);
        let mut uses = false;
        let ends = (insets.down(), m.down());
        let min_h = self.height_for(s, &b.min_height, space, ends, &mut uses).unwrap_or(Px::ZERO);
        let max_h = self.height_for(s, &b.max_height, space, ends, &mut uses).unwrap_or(Px::MAX).max(min_h);
        let (min_w, max_w) = self.width_limits(id, space, insets.across(), m.across());
        let (min_w, max_w) = (min_w - insets.across(), max_w - insets.across());
        let fixed = space.fixed_width.map(|w| (w - insets.across()).not_negative());
        let width = fixed.or_else(|| {
            let w = self.explicit_width(id, space, insets.across(), m.across())?;
            Some((w - insets.across()).within(min_w, max_w))
        });
        let height = space.fixed_height.map(|h| (h - insets.down()).not_negative());
        let height =
            height.or_else(|| Some(self.height_for(s, &b.height, space, ends, &mut uses)?.within(min_h, max_h)));
        // A ratio by the style can be for the box with its border.
        let outer = own_ratio && b.box_sizing == BoxSizing::Border;
        let down = |w: Px, r: f32| {
            if outer { ((w + insets.across()).times(1.0 / r) - insets.down()).not_negative() } else { w.times(1.0 / r) }
        };
        let across = |h: Px, r: f32| {
            if outer { ((h + insets.down()).times(r) - insets.across()).not_negative() } else { h.times(r) }
        };
        let own_width = || {
            let w = natural.width.map(Px::new).or_else(|| Some(Px::new(natural.height? * r?)));
            // With nothing but a ratio it takes the space there is.
            w.unwrap_or_else(|| match r {
                Some(_) if natural.height.is_none() && !space.width.is_zero() => {
                    (space.width - m.across() - insets.across()).not_negative()
                }
                _ => Px::int(300),
            })
        };
        let own_height = |w: Px| match r {
            Some(r) => down(w, r),
            None => natural.height.map_or(Px::int(150), Px::new),
        };
        let (w, h) = match (width, height) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, own_height(w).within(min_h, max_h)),
            (None, Some(h)) => (r.map_or_else(own_width, |r| across(h, r)).within(min_w, max_w), h),
            (None, None) => {
                let w = own_width();
                let limited = w.within(min_w, max_w);
                let h = match (natural.height, limited == w && !own_ratio) {
                    (Some(h), true) if natural.width.is_some() => Px::new(h),
                    _ => own_height(limited),
                };
                let last = h.within(min_h, max_h);
                match r {
                    Some(r) if last != h => (across(last, r).within(min_w, max_w), last),
                    _ => (limited, last),
                }
            }
        };
        let size = Extent { w: w + insets.across(), h: h + insets.down() };
        let mut f = Fragment::new(id, size, own, pad);
        f.uses_height = uses;
        f.flow = Flow { top: Strut::new(m.top), bottom: Strut::new(m.bottom), through: false };
        let baseline = natural.baseline.map(|b| match b {
            Baseline::FromMiddle(v) => insets.top + h.half() + Px::new(v),
            Baseline::FromTop(v) => insets.top + Px::new(v),
        });
        (f.first_baseline, f.last_baseline) = (baseline, baseline);
        f
    }
}
