//! What a box is told about the space for it, and the sizes that follow from its style.

use crate::Pass;
use crate::block::moved_by_height;
use crate::fragment::Fragment;
use crate::px::{Px, Sides};
use crate::tree::{BoxId, Kind, Natural, Part};
use std::rc::Rc;
use tb_css::length::Length;
use tb_css::properties::Style;
use tb_css::types::{BoxSizing, Contain, ContainerType, Size};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Space {
    /// The inner size of the box around it, which percentages refer to. The height is
    /// only known if it does not follow from the content.
    pub width: Px,
    pub height: Option<Px>,
    /// Sizes of the whole box that have been decided already.
    pub fixed_width: Option<Px>,
    pub fixed_height: Option<Px>,
    /// Whether children can have a share of the fixed height.
    pub definite: bool,
    /// The height that the style asks for does not count.
    pub natural: bool,
    /// Without a width, be as narrow as the content allows.
    pub shrink: bool,
    /// Margins of what is inside stay there.
    pub apart: bool,
    /// Additional space above the content, for cells of tables.
    pub lead: Px,
    /// Other borders than those of the style, for cells that share them.
    pub borders: Option<Sides>,
}

impl Space {
    pub fn new(width: Px, height: Option<Px>) -> Space {
        Space {
            width,
            height,
            fixed_width: None,
            fixed_height: None,
            definite: true,
            natural: false,
            shrink: false,
            apart: true,
            lead: Px::ZERO,
            borders: None,
        }
    }
    pub fn shrink(self) -> Space {
        Space { shrink: true, ..self }
    }
    /// Whether a result for one is right for the other.
    pub fn fits(&self, f: &Fragment, o: &Space) -> bool {
        *self == *o || !f.uses_height && Space { height: o.height, ..*self } == *o
    }
}

/// The measures of a box before its content is known.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub border: Sides,
    pub padding: Sides,
    /// The width of the whole box.
    pub width: Px,
    /// The height of the content if it does not follow from the content itself.
    pub height: Option<Px>,
    /// The height follows from a ratio, so content that needs more gets it.
    pub soft: bool,
    /// Limits for the height of the content.
    pub min_height: Px,
    pub max_height: Px,
    pub uses_height: bool,
    /// Whether children can have a share of the height.
    pub definite: bool,
    /// The height that counts for the children of a box that is only there for the
    /// structure.
    pub outer_height: Option<Px>,
}

impl Frame {
    pub fn insets(&self) -> Sides {
        self.border + self.padding
    }
    /// The width of the content.
    pub fn inner(&self) -> Px {
        (self.width - self.insets().across()).not_negative()
    }
    pub fn content_height(&self, natural: Px) -> Px {
        let h = self.height.map_or(natural, |h| if self.soft { h.max(natural) } else { h });
        h.within(self.min_height, self.max_height)
    }
    /// What percentages of the heights of children refer to.
    pub fn percent_height(&self) -> Option<Px> {
        let own = self.height.filter(|_| self.definite).map(|h| h.within(self.min_height, self.max_height));
        own.or(self.outer_height)
    }
}

pub fn length(l: &Length, base: Px) -> Px {
    match l {
        Length::Px(v) => Px::new(*v),
        l => Px::new(l.resolve(base.f())),
    }
}

pub fn border(s: &Style) -> Sides {
    let [top, right, bottom, left] = s.border_widths().map(Px::new);
    Sides { top, right, bottom, left }
}
pub fn padding(s: &Style, width: Px) -> Sides {
    let b = &s.boxes;
    Sides {
        top: length(&b.padding_top, width).not_negative(),
        right: length(&b.padding_right, width).not_negative(),
        bottom: length(&b.padding_bottom, width).not_negative(),
        left: length(&b.padding_left, width).not_negative(),
    }
}
/// The margins with nothing for those that are `auto`.
pub fn margins(s: &Style, width: Px) -> Sides {
    let b = &s.boxes;
    let one = |m: &tb_css::types::AutoLength| m.get().map_or(Px::ZERO, |l| length(l, width));
    Sides {
        top: one(&b.margin_top),
        right: one(&b.margin_right),
        bottom: one(&b.margin_bottom),
        left: one(&b.margin_left),
    }
}

/// Whether sizes are for the content or for the box with its border.
fn extra(s: &Style, insets: Px) -> Px {
    if s.boxes.box_sizing == BoxSizing::Border { Px::ZERO } else { insets }
}

/// Width divided by height, for the box that `box-sizing` names.
pub fn ratio(s: &Style, natural: Option<&Natural>) -> Option<f32> {
    let r = &s.boxes.aspect_ratio;
    let own = r.ratio.map(|r| r.0 / r.1).filter(|r| r.is_finite() && *r > 0.0);
    match natural.and_then(|n| n.ratio) {
        Some(n) if r.auto => Some(n),
        _ => own,
    }
}

impl Pass<'_> {
    /// The width of the whole box for a value of `width` or its limits.
    fn width_for(&self, id: BoxId, size: &Size, space: &Space, insets: Px, margins: Px) -> Option<Px> {
        let s = &self.tree.get(id).style;
        let fill = || (space.width - margins).max(insets);
        Some(match size {
            Size::Length(l) => (length(l, space.width) + extra(s, insets)).max(insets),
            Size::MinContent => self.sizes_in(id, space.width).0,
            Size::MaxContent => self.sizes_in(id, space.width).1,
            Size::FitContent => {
                let (min, max) = self.sizes_in(id, space.width);
                fill().min(max).max(min)
            }
            Size::FitContentWithin(l) => {
                let (min, max) = self.sizes_in(id, space.width);
                (length(l, space.width) + extra(s, insets)).min(max).max(min)
            }
            Size::Stretch => fill(),
            Size::Auto | Size::None | Size::Content => return None,
        })
    }

    /// The value of `width` for the whole box unless it is `auto`.
    pub fn explicit_width(&self, id: BoxId, space: &Space, insets: Px, margins: Px) -> Option<Px> {
        self.width_for(id, &self.tree.get(id).style.boxes.width, space, insets, margins)
    }

    /// Smallest and largest width of the whole box.
    pub fn width_limits(&self, id: BoxId, space: &Space, insets: Px, margins: Px) -> (Px, Px) {
        let b = &self.tree.get(id).style.boxes;
        let min = self.width_for(id, &b.min_width, space, insets, margins).unwrap_or(insets);
        let max = self.width_for(id, &b.max_width, space, insets, margins).unwrap_or(Px::MAX);
        (min, max.max(min))
    }

    /// A height as size of the content, if it does not depend on the content.
    pub fn height_for(&self, s: &Style, size: &Size, space: &Space, frame: (Px, Px), uses: &mut bool) -> Option<Px> {
        let (insets, margins) = frame;
        let base = match size {
            Size::Length(l) if !l.has_percent() => Px::ZERO,
            Size::Length(_) | Size::Stretch => {
                *uses = true;
                space.height?
            }
            _ => return None,
        };
        Some(match size {
            Size::Length(l) => (length(l, base) + extra(s, insets) - insets).not_negative(),
            _ => (base - margins - insets).not_negative(),
        })
    }

    /// Decides the width of a box and what is known of its height.
    pub fn frame(&self, id: BoxId, space: &Space) -> Frame {
        let node = self.tree.get(id);
        let s = &node.style;
        let b = &s.boxes;
        let (border, padding) = (space.borders.unwrap_or_else(|| border(s)), padding(s, space.width));
        let insets = border + padding;
        let m = margins(s, space.width);
        let mut uses_height = moved_by_height(s);
        let ends = (insets.down(), m.down());
        let mut height = self.height_for(s, &b.height, space, ends, &mut uses_height).filter(|_| !space.natural);
        let mut min_height = self.height_for(s, &b.min_height, space, ends, &mut uses_height).unwrap_or(Px::ZERO);
        // The height of a cell is what it has at least.
        if node.kind == Kind::Cell
            && let Some(h) = height.take()
        {
            min_height = min_height.max(h);
        }
        let mut max_height = self.height_for(s, &b.max_height, space, ends, &mut uses_height).unwrap_or(Px::MAX);
        if space.natural {
            (min_height, max_height) = (Px::ZERO, Px::MAX);
        }
        let mut definite = height.is_some();
        if let Some(h) = space.fixed_height {
            height = Some((h - insets.down()).not_negative());
            definite = space.definite;
        }
        // Limits by the content only matter if something else decides about the height.
        if (height.is_some() || max_height != Px::MAX) && node.kind != Kind::Cell && !space.natural {
            let by_content = |size: &Size, limit: &mut Px| {
                if matches!(size, Size::MinContent | Size::MaxContent | Size::FitContent) {
                    *limit = self.natural_height(id, *space) - insets.down();
                }
            };
            by_content(&b.min_height, &mut min_height);
            by_content(&b.max_height, &mut max_height);
        }
        let max_height = max_height.max(min_height);
        let ratio = ratio(s, None).filter(|_| !space.natural || height.is_some());
        let border_box = b.box_sizing == BoxSizing::Border;
        let width = match space.fixed_width {
            // The columns decide for cells, whatever the padding is.
            Some(w) if node.kind == Kind::Cell => w,
            Some(w) => w.max(insets.across()),
            None => {
                let limits = || self.width_limits(id, space, insets.across(), m.across());
                let own = self.width_for(id, &b.width, space, insets.across(), m.across());
                let across = |r: f32, h: Px| {
                    let w = if border_box { (h + insets.down()).times(r) } else { h.times(r) + insets.across() };
                    w.max(insets.across())
                };
                let from_height = || {
                    let w = across(ratio?, height?.within(min_height, max_height));
                    // The content has to fit in there.
                    let flexible = b.min_width.is_auto() && !s.is_scroll_container();
                    Some(if flexible { w.max(self.sizes_in(id, space.width).0.min(limits().1)) } else { w })
                };
                let auto = || {
                    let fill = (space.width - m.across()).max(insets.across());
                    if !space.shrink && node.kind != Kind::Table {
                        return fill;
                    }
                    let (min, max) = self.sizes_in(id, space.width);
                    fill.min(max).max(min)
                };
                // Sizes by the content follow the height too.
                let by_content = matches!(b.width, Size::MinContent | Size::MaxContent | Size::FitContent);
                let own = own.filter(|_| !(by_content && ratio.is_some() && height.is_some()));
                let mut width = own.or_else(from_height).unwrap_or_else(auto);
                // Limits of the height count for the width too.
                if let Some(r) = ratio.filter(|_| b.width.length().is_none() && height.is_none()) {
                    let max = if max_height == Px::MAX { max_height } else { across(r, max_height) };
                    width = width.min(max).max(across(r, min_height));
                }
                let (min, max) = limits();
                width.within(min, max)
            }
        };
        // The height follows from the width if there is a ratio.
        let mut soft = false;
        if height.is_none()
            && let Some(r) = ratio
        {
            let across = if border_box { width } else { width - insets.across() };
            let h = across.times(1.0 / r) - if border_box { insets.down() } else { Px::ZERO };
            height = Some(h.not_negative().within(min_height, max_height));
            definite = true;
            soft = !s.is_scroll_container() && b.min_height.is_auto() && b.height.length().is_none();
        }
        let outer_height = space.height.filter(|_| node.part == Part::Anonymous && node.kind == Kind::Block);
        Frame { border, padding, width, height, soft, min_height, max_height, uses_height, definite, outer_height }
    }

    /// The height that a box has by its content alone.
    pub fn natural_height(&self, id: BoxId, space: Space) -> Px {
        self.layout(id, Space { natural: true, fixed_height: None, ..space }).size.h
    }

    /// Whether the content does not count for the size of the box.
    pub fn is_size_contained(&self, id: BoxId, across: bool) -> bool {
        let b = &self.tree.get(id).style.boxes;
        let bits = if across { Contain::SIZE | Contain::INLINE_SIZE } else { Contain::SIZE };
        b.contain.has(bits)
            || b.container_type == ContainerType::Size
            || across && b.container_type == ContainerType::InlineSize
    }

    /// The smallest and the preferred width of the whole box without limits from around.
    pub fn sizes(&self, id: BoxId) -> (Px, Px) {
        let node = self.tree.get(id);
        if let Some(s) = node.sizes.get() {
            return s;
        }
        let s = &node.style;
        let insets = border(s).across() + padding(s, Px::ZERO).across();
        let (min, max) = if node.kind == Kind::Replaced {
            self.replaced_sizes(id)
        } else if self.is_size_contained(id, true) {
            (Px::ZERO, Px::ZERO)
        } else {
            match node.kind {
                Kind::Flex => self.flex_sizes(id),
                Kind::Grid => self.grid_sizes(id),
                Kind::Table => self.table_sizes(id),
                _ => self.block_sizes(id),
            }
        };
        let own = if node.kind == Kind::Table { Px::ZERO } else { insets };
        let out = (min + own, max.max(min) + own);
        node.sizes.set(Some(out));
        out
    }

    /// The same with a padding that is a part of a certain width.
    pub fn sizes_in(&self, id: BoxId, width: Px) -> (Px, Px) {
        let (min, max) = self.sizes(id);
        let s = &self.tree.get(id).style;
        let more = padding(s, width).across() - padding(s, Px::ZERO).across();
        (min + more, max + more)
    }

    /// How much width a box asks for in the one around it, with its margins.
    pub fn contribution(&self, id: BoxId) -> (Px, Px) {
        let m = margins(&self.tree.get(id).style, Px::ZERO).across();
        let (min, max) = self.outer_sizes(id);
        (min + m, max + m)
    }

    /// The same without margins.
    pub fn outer_sizes(&self, id: BoxId) -> (Px, Px) {
        let node = self.tree.get(id);
        let s = &node.style;
        let b = &s.boxes;
        let insets = border(s).across() + padding(s, Px::ZERO).across();
        let fixed = |size: &Size| match size {
            Size::Length(l) if !l.has_percent() => {
                let l = (length(l, Px::ZERO) + extra(s, insets)).max(insets);
                Some((l, l))
            }
            Size::MinContent => Some((self.sizes(id).0, self.sizes(id).0)),
            Size::MaxContent => Some((self.sizes(id).1, self.sizes(id).1)),
            Size::FitContent => Some(self.sizes(id)),
            _ => None,
        };
        let by_ratio = node.kind != Kind::Replaced
            && b.width.length().is_none_or(|l| l.has_percent())
            && b.height.length().is_some_and(|l| !l.has_percent())
            && ratio(s, None).is_some();
        let (mut min, mut max) = match fixed(&b.width).filter(|_| !by_ratio) {
            Some(w) if node.kind != Kind::Table => w,
            Some((a, b)) => {
                let least = self.sizes(id).0;
                (a.max(least), b.max(least))
            }
            None => {
                let (mut min, mut max) = self.sizes(id);
                // From the height, if there is a ratio.
                if let (Some(r), Size::Length(h)) = (ratio(s, None), &b.height)
                    && by_ratio
                {
                    let ends = border(s).down() + padding(s, Px::ZERO).down();
                    let h = length(h, Px::ZERO);
                    let w = if b.box_sizing == BoxSizing::Border { h.max(ends).times(r) } else { h.times(r) + insets };
                    // The content has to fit in there.
                    let flexible = b.min_width.is_auto() && !s.is_scroll_container();
                    let w = if flexible { w.max(min) } else { w };
                    (min, max) = (w, w);
                }
                // Limits of the height count too.
                if let (Some(r), true, None) = (ratio(s, None), b.width.length().is_none(), b.height.length()) {
                    let ends = border(s).down() + padding(s, Px::ZERO).down();
                    let across = |size: &Size| {
                        let l = length(size.length().filter(|l| !l.has_percent())?, Px::ZERO);
                        Some(if b.box_sizing == BoxSizing::Border { l.max(ends).times(r) } else { l.times(r) + insets })
                    };
                    if let Some(l) = across(&b.max_height) {
                        (min, max) = (min.min(l), max.min(l));
                    }
                    if let Some(l) = across(&b.min_height) {
                        (min, max) = (min.max(l), max.max(l));
                    }
                }
                // What can be scaled can be as narrow as is needed.
                if node.kind == Kind::Replaced && b.width.length().is_some_and(|l| l.has_percent()) {
                    min = insets;
                }
                (min, max)
            }
        };
        if let Some(limit) = fixed(&b.max_width) {
            (min, max) = (min.min(limit.0), max.min(limit.1));
        } else if node.kind == Kind::Replaced && b.max_width.length().is_some_and(|l| l.has_percent()) {
            min = insets;
        }
        if let Some(limit) = fixed(&b.min_width) {
            (min, max) = (min.max(limit.0), max.max(limit.1));
        }
        (min, max)
    }

    /// Lays out a box, or finds the result of an earlier time.
    pub fn layout(&self, id: BoxId, space: Space) -> Rc<Fragment> {
        let node = self.tree.get(id);
        if let Some((_, f)) = node.cache.borrow().iter().find(|(s, f)| s.fits(f, &space)) {
            return f.clone();
        }
        let f = match node.kind {
            Kind::Replaced => self.layout_replaced(id, &space),
            Kind::Flex => self.layout_flex(id, &space),
            Kind::Grid => self.layout_grid(id, &space),
            Kind::Table => self.layout_table(id, &space),
            _ => self.layout_block(id, &space),
        };
        let f = Rc::new(self.finish(f));
        let mut cache = node.cache.borrow_mut();
        if cache.len() >= 6 {
            cache.remove(1);
        }
        cache.push((space, f.clone()));
        f
    }
}
