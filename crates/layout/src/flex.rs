//! Flex boxes. Sizes along the main axis are those of whole boxes.

use crate::Pass;
use crate::fragment::{Edge, Fragment, Pending};
use crate::px::{Extent, Pos, Px, Sides, pos};
use crate::space::{Frame, Space, border, length, margins, padding, ratio};
use crate::tree::{BoxId, Kind};
use std::rc::Rc;
use tb_css::properties::Style;
use tb_css::types::{Align, AlignValue, BoxSizing, FlexDirection, FlexWrap, Size};

struct Item {
    id: BoxId,
    style: Rc<Style>,
    margins: Sides,
    insets: Sides,
    /// The size before anything is flexible, and with its limits.
    base: Px,
    wanted: Px,
    min: Px,
    max: Px,
    size: Px,
    frozen: bool,
    align: Align,
    part: Option<Rc<Fragment>>,
    /// Where it goes along the main and the cross axis.
    main: Px,
    cross: Px,
}

/// Which axis is the main one and in which direction it goes.
#[derive(Clone, Copy)]
struct Axes {
    row: bool,
    /// From right to left or from bottom to top.
    reverse: bool,
    cross_reverse: bool,
    /// The style asks for the other direction than that of the text.
    back: bool,
    wrap_back: bool,
    rtl: bool,
}

impl Axes {
    fn of(s: &Style) -> Axes {
        let d = s.flex.direction;
        let row = matches!(d, FlexDirection::Row | FlexDirection::RowReverse);
        let back = matches!(d, FlexDirection::RowReverse | FlexDirection::ColumnReverse);
        let wrap_back = s.flex.wrap == FlexWrap::WrapReverse;
        let rtl = s.is_rtl();
        Axes { row, reverse: back != (row && rtl), cross_reverse: wrap_back != (!row && rtl), back, wrap_back, rtl }
    }
    fn main(&self, s: &Sides) -> Px {
        if self.row { s.across() } else { s.down() }
    }
    fn cross(&self, s: &Sides) -> Px {
        if self.row { s.down() } else { s.across() }
    }
    fn main_start(&self, s: &Sides) -> Px {
        match (self.row, self.reverse) {
            (true, false) => s.left,
            (true, true) => s.right,
            (false, false) => s.top,
            (false, true) => s.bottom,
        }
    }
    fn cross_start(&self, s: &Sides) -> Px {
        match (self.row, self.cross_reverse) {
            (true, false) => s.top,
            (true, true) => s.bottom,
            (false, false) => s.left,
            (false, true) => s.right,
        }
    }
    fn main_of(&self, e: Extent) -> Px {
        if self.row { e.w } else { e.h }
    }
    fn cross_of(&self, e: Extent) -> Px {
        if self.row { e.h } else { e.w }
    }
}

/// Space before the first item and between items for values like `space-between`.
pub(crate) fn distribute(a: Align, free: Px, count: usize, reverse: bool) -> (Px, Px) {
    use AlignValue::*;
    let n = count.max(1) as i32;
    let part = |k: i32| Px::new(free.f() / k as f32);
    let start = if reverse { free } else { Px::ZERO };
    let end = if reverse { Px::ZERO } else { free };
    if free < Px::ZERO && (a.safe || matches!(a.value, SpaceAround | SpaceEvenly)) {
        return (start, Px::ZERO);
    }
    match a.value {
        Center => (free.half(), Px::ZERO),
        FlexEnd => (free, Px::ZERO),
        End | Right | SelfEnd | LastBaseline => (end, Px::ZERO),
        Start | Left | SelfStart => (start, Px::ZERO),
        SpaceBetween if count > 1 && free > Px::ZERO => (Px::ZERO, part(n - 1)),
        SpaceAround => (part(2 * n), part(n)),
        SpaceEvenly => (part(n + 1), part(n + 1)),
        _ => (Px::ZERO, Px::ZERO),
    }
}

impl Pass<'_> {
    fn flex_items(&self, id: BoxId) -> Vec<BoxId> {
        let node = self.tree.get(id);
        let mut items: Vec<BoxId> =
            node.children.iter().copied().filter(|c| !self.tree.get(*c).is_out_of_flow()).collect();
        if items.iter().any(|c| self.tree.get(*c).style.flex.order != 0) {
            items.sort_by_key(|c| self.tree.get(*c).style.flex.order);
        }
        items
    }

    pub(crate) fn flex_sizes(&self, id: BoxId) -> (Px, Px) {
        let s = &self.tree.get(id).style;
        let axes = Axes::of(s);
        let items = self.flex_items(id);
        let gap = s.flex.column_gap.0.as_ref().map_or(Px::ZERO, |g| length(g, Px::ZERO));
        let (mut min, mut max) = (Px::ZERO, Px::ZERO);
        let height =
            s.boxes.height.length().filter(|l| !l.has_percent() && axes.row && s.flex.wrap == FlexWrap::Nowrap);
        let height = height.map(|l| {
            let extra = if s.boxes.box_sizing == BoxSizing::Border {
                border(s).down() + padding(s, Px::ZERO).down()
            } else {
                Px::ZERO
            };
            length(l, Px::ZERO) - extra
        });
        for (i, c) in items.iter().enumerate() {
            let (a, b) = height
                .and_then(|h| self.by_height(*c, s, h))
                .unwrap_or_else(|| if axes.row { self.flex_share(*c) } else { self.contribution(*c) });
            if !axes.row {
                (min, max) = (min.max(a), max.max(b));
                continue;
            }
            let gap = if i > 0 { gap } else { Px::ZERO };
            max += b + gap;
            min = if s.flex.wrap == FlexWrap::Nowrap { min + a + gap } else { min.max(a) };
        }
        (min, max)
    }

    /// What an item adds to the width of a row, which can be less than its content if it
    /// does not grow, or more if it does not shrink.
    fn flex_share(&self, id: BoxId) -> (Px, Px) {
        let n = self.tree.get(id);
        let s = &n.style;
        let b = &s.boxes;
        let m = margins(s, Px::ZERO).across();
        let insets = border(s).across() + padding(s, Px::ZERO).across();
        let extra = if b.box_sizing == BoxSizing::Border { Px::ZERO } else { insets };
        let fixed = |size: &Size| {
            let l = size.length().filter(|l| !l.has_percent())?;
            Some((length(l, Px::ZERO) + extra).max(insets))
        };
        let (mut min, mut max) = self.outer_sizes(id);
        let basis = &s.flex.basis;
        let base = match basis {
            // A share of a width that is not known yet counts as no size at all.
            Size::Length(l) if l.has_percent() => fixed(&b.width).map_or((min, max), |w| (w, w)),
            Size::Auto => fixed(&b.width).map_or((min, max), |w| (w, w)),
            basis => fixed(basis).map_or_else(|| self.sizes(id), |w| (w, w)),
        };
        if s.flex.grow == 0.0 {
            (min, max) = (min.min(base.0), max.min(base.1));
        }
        if s.flex.shrink == 0.0 {
            (min, max) = (min.max(base.0), max.max(base.1));
        }
        let most = fixed(&b.max_width).unwrap_or(Px::MAX);
        let least = match &b.min_width {
            Size::Auto if s.is_scroll_container() => insets,
            Size::Auto => {
                let content = self.sizes(id).0;
                fixed(&b.width).map_or(content, |w| w.min(content))
            }
            Size::MinContent => self.sizes(id).0,
            Size::MaxContent => self.sizes(id).1,
            size => fixed(size).unwrap_or(insets),
        };
        let least = if b.min_width.is_auto() { least.min(most) } else { least };
        let limit = |v: Px| v.min(most).max(least);
        (limit(min) + m, limit(max) + m)
    }

    /// The width of an item with a ratio that is as high as the row.
    fn by_height(&self, id: BoxId, parent: &Style, height: Px) -> Option<(Px, Px)> {
        let n = self.tree.get(id);
        let s = &n.style;
        let r = ratio(s, (n.kind == Kind::Replaced).then(|| self.natural(id)).as_ref())?;
        let stretched = matches!(self_align(s, parent).value, AlignValue::Stretch);
        if !stretched || !s.boxes.width.is_auto() || !s.boxes.height.is_auto() {
            return None;
        }
        let m = margins(s, Px::ZERO);
        let insets = border(s) + padding(s, Px::ZERO);
        let border_box = s.boxes.box_sizing == BoxSizing::Border;
        let limit = |size: &Size| {
            let l = length(size.length().filter(|l| !l.has_percent())?, Px::ZERO);
            Some(if border_box { l.max(insets.down()) } else { l + insets.down() })
        };
        let (min, max) = (limit(&s.boxes.min_height), limit(&s.boxes.max_height));
        let h = (height - m.down()).min(max.unwrap_or(Px::MAX)).max(min.unwrap_or(Px::ZERO));
        let w = if s.boxes.box_sizing == BoxSizing::Border && n.kind != Kind::Replaced {
            h.not_negative().times(r)
        } else {
            (h - insets.down()).not_negative().times(r) + insets.across()
        };
        // The content has to fit in there.
        let flexible = s.boxes.min_width.is_auto() && !s.is_scroll_container() && n.kind != Kind::Replaced;
        let w = if flexible { w.max(self.sizes(id).0) } else { w };
        Some((w + m.across(), w + m.across()))
    }

    pub(crate) fn layout_flex(&self, id: BoxId, space: &Space) -> Fragment {
        let node = self.tree.get(id);
        let s = &node.style;
        let axes = Axes::of(s);
        let frame = self.frame(id, space);
        // In rows items are stretched to the height by a ratio, whatever is in them.
        let soft_row = frame.soft && axes.row;
        let insets = frame.insets();
        let inner = frame.inner();
        let mut f = Fragment::new(id, Extent { w: frame.width, h: Px::ZERO }, frame.border, frame.padding);
        f.uses_height = frame.uses_height;
        let height = if frame.soft && !axes.row {
            None
        } else {
            frame.height.map(|h| h.within(frame.min_height, frame.max_height))
        };
        // The height that children can have a share of.
        let share = frame.percent_height();
        let gap = |g: &Option<tb_css::length::Length>, base: Option<Px>| {
            g.as_ref().map_or(Px::ZERO, |g| length(g, base.unwrap_or(Px::ZERO)))
        };
        f.inside_uses_height = s.flex.row_gap.0.as_ref().is_some_and(|g| g.has_percent());
        let (row_gap, column_gap) = (gap(&s.flex.row_gap.0, share), gap(&s.flex.column_gap.0, Some(inner)));
        let (main_gap, cross_gap) = if axes.row { (column_gap, row_gap) } else { (row_gap, column_gap) };
        let single = s.flex.wrap == FlexWrap::Nowrap;
        let main_size = if axes.row { Some(inner) } else { height };
        // How far a column can reach before it wraps.
        let limit = main_size.unwrap_or(if axes.row { inner } else { frame.max_height });

        let mut items: Vec<Item> =
            self.flex_items(id).into_iter().map(|c| self.flex_item(c, s, &frame, axes, share, single)).collect();
        f.inside_uses_height |=
            !axes.row && items.iter().any(|i| i.style.flex.basis.length().is_some_and(|l| l.has_percent()));

        // Lines.
        let mut lines: Vec<(usize, usize)> = Vec::new();
        let (mut start, mut sum) = (0, Px::ZERO);
        for (i, item) in items.iter().enumerate() {
            let size = item.wanted + axes.main(&item.margins);
            let more = if i > start { sum + main_gap + size } else { size };
            if !single && i > start && more > limit {
                lines.push((start, i));
                (start, sum) = (i, size);
            } else {
                sum = more;
            }
        }
        if start < items.len() {
            lines.push((start, items.len()));
        }

        // Sizes along the main axis.
        let mut natural_main = Px::ZERO;
        for (a, b) in &lines {
            let line = &items[*a..*b];
            let gaps = Px::new(main_gap.f() * (line.len() - 1) as f32);
            natural_main = natural_main.max(line.iter().map(|i| i.wanted + axes.main(&i.margins)).sum::<Px>() + gaps);
        }
        let main = match main_size {
            Some(m) => m,
            None => frame.content_height(natural_main),
        };
        for (a, b) in &lines {
            let gaps = Px::new(main_gap.f() * (b - a - 1) as f32);
            flexible(&mut items[*a..*b], main - gaps, axes);
        }

        // Sizes along the cross axis.
        let cross_size = if axes.row { height } else { Some(inner) };
        let stretches = |i: &Item| {
            let b = &i.style.boxes;
            let (auto, margins) = if axes.row {
                (b.height.is_auto(), (b.margin_top.is_auto(), b.margin_bottom.is_auto()))
            } else {
                (b.width.is_auto(), (b.margin_left.is_auto(), b.margin_right.is_auto()))
            };
            matches!(i.align.value, AlignValue::Stretch | AlignValue::Normal) && auto && margins == (false, false)
        };
        let lay_out = |i: &Item, cross: Option<Px>| -> Rc<Fragment> {
            let mut space = Space::new(inner, share);
            if axes.row {
                space.fixed_width = Some(i.size);
                space.fixed_height = cross;
            } else {
                space.fixed_height = Some(i.size);
                space.fixed_width = cross;
                space.shrink = true;
                let basis = &i.style.flex.basis;
                let basis = if basis.is_auto() { &i.style.boxes.height } else { basis };
                space.definite = share.is_some() || basis.length().is_some_and(|l| !l.has_percent());
            }
            self.layout(i.id, space)
        };
        let limits = |i: &Item| -> (Px, Px) {
            let space = Space::new(inner, share);
            if !axes.row {
                return self.width_limits(i.id, &space, i.insets.across(), i.margins.across());
            }
            let ends = (i.insets.down(), i.margins.down());
            let mut uses = false;
            let one = |size: &Size, uses: &mut bool| match size {
                Size::MinContent | Size::MaxContent | Size::FitContent => {
                    Some(self.natural_height(i.id, Space { fixed_width: Some(i.size), ..space }))
                }
                size => self.height_for(&i.style, size, &space, ends, uses).map(|h| h + i.insets.down()),
            };
            let min = one(&i.style.boxes.min_height, &mut uses).unwrap_or(i.insets.down());
            let max = one(&i.style.boxes.max_height, &mut uses).unwrap_or(Px::MAX);
            (min, max.max(min))
        };
        for i in &mut items {
            // In a single column the width is known already.
            let cross = match (axes.row, single, stretches(i)) {
                (false, true, true) => {
                    let (min, max) = limits(i);
                    Some((inner - i.margins.across()).within(min, max))
                }
                (true, true, true) if height.is_some() => {
                    let (min, max) = limits(i);
                    Some((height.unwrap_or_default() - i.margins.down()).within(min, max))
                }
                _ => None,
            };
            i.part = Some(lay_out(i, cross));
        }
        let baseline_of = |i: &Item| -> Px {
            let part = i.part.as_ref().expect("laid out");
            i.margins.top + part.first_baseline.unwrap_or(part.size.h)
        };
        let mut crosses: Vec<Px> = Vec::new();
        for (a, b) in &lines {
            let (mut size, mut up, mut down) = (Px::ZERO, Px::MIN, Px::MIN);
            for i in &items[*a..*b] {
                let own = axes.cross_of(i.part.as_ref().expect("laid out").size) + axes.cross(&i.margins);
                if axes.row && i.align.value == AlignValue::Baseline {
                    let b = baseline_of(i);
                    up = up.max(b);
                    down = down.max(own - b);
                } else {
                    size = size.max(own);
                }
            }
            crosses.push(if up == Px::MIN { size } else { size.max(up + down) });
        }
        if single && let Some(c) = crosses.first_mut() {
            *c = match cross_size {
                Some(size) if soft_row => size.max(*c),
                Some(size) => size,
                None => frame.content_height(*c),
            };
        }
        let gaps = Px::new(cross_gap.f() * crosses.len().saturating_sub(1) as f32);
        let natural_cross = crosses.iter().copied().sum::<Px>() + gaps;
        let cross = match cross_size {
            Some(size) if soft_row => size.max(natural_cross),
            Some(size) => size,
            None => frame.content_height(natural_cross),
        };
        let mut content = s.flex.align_content;
        let mut free = cross - natural_cross;
        if !single && matches!(content.value, AlignValue::Stretch | AlignValue::Normal) && free > Px::ZERO {
            let n = crosses.len().max(1);
            let each = Px::new(free.f() / n as f32);
            crosses.iter_mut().for_each(|c| *c += each);
            free = Px::ZERO;
        }
        if single {
            (free, content) = (Px::ZERO, Align::NORMAL);
        }
        let (mut at_cross, between_lines) = distribute(content, free, crosses.len(), axes.wrap_back);

        // Places.
        for ((a, b), size) in lines.iter().zip(&crosses) {
            let line = &mut items[*a..*b];
            for i in line.iter_mut() {
                // Parts of the height only have a meaning now that it is known.
                let done = i.part.as_ref().is_some_and(|p| {
                    let same = axes.cross_of(p.size) + axes.cross(&i.margins) == *size;
                    same && !(axes.row && (height.is_none() || !single) && p.inside_uses_height)
                });
                if stretches(i) && !done {
                    let (min, max) = limits(i);
                    i.part = Some(lay_out(i, Some((*size - axes.cross(&i.margins)).within(min, max))));
                }
            }
            // In several columns items are as wide as is right for their column.
            for i in line.iter_mut().filter(|i| !axes.row && !single && !stretches(i)) {
                if !matches!(i.style.boxes.width, Size::Auto | Size::FitContent) {
                    continue;
                }
                if self.tree.get(i.id).kind == Kind::Replaced || i.style.boxes.aspect_ratio.ratio.is_some() {
                    continue;
                }
                let (least, most) = self.sizes_in(i.id, inner);
                let (min, max) = limits(i);
                let w = (*size - i.margins.across()).min(most).max(least).within(min, max);
                i.part = Some(lay_out(i, Some(w)));
            }
            // Baselines from the side where the line begins.
            let baseline_in = |i: &Item| {
                let whole = axes.cross_of(i.part.as_ref().expect("laid out").size) + axes.cross(&i.margins);
                if axes.cross_reverse { whole - baseline_of(i) } else { baseline_of(i) }
            };
            let up = line
                .iter()
                .filter(|i| axes.row && i.align.value == AlignValue::Baseline)
                .map(baseline_in)
                .fold(Px::ZERO, Px::max);
            let gaps = Px::new(main_gap.f() * (line.len() - 1) as f32);
            let used: Px = line.iter().map(|i| i.size + axes.main(&i.margins)).sum::<Px>() + gaps;
            let mut free = main - used;
            // Margins take the space before anything else.
            let autos: usize =
                line.iter().map(|i| main_autos(&i.style, axes)).map(|a| usize::from(a.0) + usize::from(a.1)).sum();
            let mut share = Px::ZERO;
            if autos > 0 && free > Px::ZERO {
                share = Px::new(free.f() / autos as f32);
                free = Px::ZERO;
            }
            let justify = physical(s.flex.justify_content, axes);
            let (mut at, between) = distribute(justify, free, line.len(), axes.back);
            for i in line.iter_mut() {
                let auto = main_autos(&i.style, axes);
                if auto.0 {
                    at += share;
                }
                i.main = at + axes.main_start(&i.margins);
                at += i.size + axes.main(&i.margins) + main_gap + between;
                if auto.1 {
                    at += share;
                }
                let part = i.part.as_ref().expect("laid out");
                let own = axes.cross_of(part.size);
                let free = *size - own - axes.cross(&i.margins);
                let before = match cross_autos(&i.style, axes) {
                    (true, true) => free.not_negative().half(),
                    (true, false) => free.not_negative(),
                    (false, true) => Px::ZERO,
                    _ => {
                        use AlignValue::*;
                        let free = if i.align.safe { free.not_negative() } else { free };
                        match i.align.value {
                            Center => free.half(),
                            FlexEnd => free,
                            End | SelfEnd | LastBaseline if axes.wrap_back => Px::ZERO,
                            End | SelfEnd | LastBaseline => free,
                            Start | SelfStart if axes.wrap_back => free,
                            Baseline if axes.row => up - baseline_in(i),
                            _ => Px::ZERO,
                        }
                    }
                };
                i.cross = at_cross + before + axes.cross_start(&i.margins);
            }
            at_cross += *size + cross_gap + between_lines;
        }

        let content_height = if axes.row { cross } else { main };
        let inner_size = Extent { w: inner, h: content_height };
        let origin = insets.start();
        // Without relative positions, for the baselines.
        let mut still = Vec::with_capacity(items.len());
        for i in &items {
            let part = i.part.clone().expect("laid out");
            let main_at =
                if axes.reverse { axes.main_of(inner_size) - i.main - axes.main_of(part.size) } else { i.main };
            let cross_at = if axes.cross_reverse {
                axes.cross_of(inner_size) - i.cross - axes.cross_of(part.size)
            } else {
                i.cross
            };
            let at = if axes.row { pos(main_at, cross_at) } else { pos(cross_at, main_at) };
            still.push(at.y + origin.y);
            let at = at + origin + crate::block::relative_offset(&i.style, inner, share, s.is_rtl());
            f.push(at, part);
        }
        // Baselines: of an aligned item in the first line, or of the first item.
        let (first, last) = if axes.wrap_back { (lines.last(), lines.first()) } else { (lines.first(), lines.last()) };
        if let Some((a, b)) = first {
            let line = &items[*a..*b];
            let i = line.iter().position(|i| axes.row && i.align.value == AlignValue::Baseline).unwrap_or(0) + a;
            let c = &f.children[f.children.len() - items.len() + i];
            f.first_baseline = Some(still[i] + c.fragment.first_baseline.unwrap_or(c.fragment.size.h));
            let i = last.map_or(0, |l| l.0);
            let c = &f.children[f.children.len() - items.len() + i];
            f.last_baseline = Some(still[i] + c.fragment.last_baseline.unwrap_or(c.fragment.size.h));
        }
        for c in node.children.iter().filter(|c| self.tree.get(**c).is_out_of_flow()) {
            let own = &self.tree.get(*c).style;
            let justify = distribute(physical(s.flex.justify_content, axes), Px::int(2), 1, axes.back).0;
            let align = self_align(own, s);
            let edge = |half: Px, reverse: bool| match (half.f() as i32, reverse) {
                (0, false) | (2, true) => Edge::Start,
                (1, _) => Edge::Center,
                _ => Edge::End,
            };
            let main_edge = edge(justify, axes.reverse);
            let cross_edge = match align.value {
                AlignValue::Center => Edge::Center,
                AlignValue::FlexEnd if axes.cross_reverse => Edge::Start,
                AlignValue::End | AlignValue::FlexEnd | AlignValue::SelfEnd => Edge::End,
                _ if axes.cross_reverse => Edge::End,
                _ => Edge::Start,
            };
            let edges = if axes.row { (main_edge, cross_edge) } else { (cross_edge, main_edge) };
            f.pending.push(pending_at(*c, origin, inner_size, edges));
        }
        f.size.h = content_height + insets.down();
        f
    }

    fn flex_item(
        &self,
        id: BoxId,
        parent: &Style,
        frame: &Frame,
        axes: Axes,
        height: Option<Px>,
        single: bool,
    ) -> Item {
        let node = self.tree.get(id);
        let s = node.style.clone();
        let inner = frame.inner();
        let m = margins(&s, inner);
        let insets = border(&s) + padding(&s, inner);
        let space = Space::new(inner, height);
        let mut align = self_align(&s, parent);
        let b = &s.boxes;
        if align.value == AlignValue::Baseline && (b.margin_top.is_auto() || b.margin_bottom.is_auto()) {
            align.value = AlignValue::FlexStart;
        }
        let extra = if b.box_sizing == BoxSizing::Border { Px::ZERO } else { axes.main(&insets) };
        let least = axes.main(&insets);
        let base_size = if axes.row { Some(inner) } else { height };
        // Lengths along the main axis as size of the whole box.
        let resolve = |size: &Size| -> Option<Px> {
            match size {
                Size::Length(l) => {
                    let base = if l.has_percent() { base_size? } else { Px::ZERO };
                    Some((length(l, base) + extra).max(least))
                }
                Size::Stretch => Some((base_size? - axes.main(&m)).max(least)),
                _ => None,
            }
        };
        let own = if axes.row { &b.width } else { &b.height };
        // The width of an item in a column.
        let cross_width = || {
            let stretch = matches!(align.value, AlignValue::Stretch | AlignValue::Normal)
                && b.width.is_auto()
                && !b.margin_left.is_auto()
                && !b.margin_right.is_auto();
            if single && stretch {
                let (min, max) = self.width_limits(id, &space, insets.across(), m.across());
                Some((inner - m.across()).within(min, max))
            } else {
                None
            }
        };
        let content = |natural: bool| -> Px {
            if axes.row {
                let (min, max) = self.sizes_in(id, inner);
                return if natural { max } else { min };
            }
            self.natural_height(id, Space { fixed_width: cross_width(), shrink: true, ..space })
        };
        let keyword = |size: &Size| match size {
            Size::MinContent => Some(content(false)),
            Size::MaxContent => Some(content(true)),
            Size::FitContent if axes.row => {
                let (min, max) = self.sizes_in(id, inner);
                Some((inner - m.across()).min(max).max(min))
            }
            Size::FitContent => Some(content(true)),
            _ => None,
        };
        // From the size across, if there is a ratio.
        let natural = if node.kind == Kind::Replaced { Some(self.natural(id)) } else { None };
        let r = ratio(&s, natural.as_ref());
        let from_ratio = || -> Option<Px> {
            let r = r?;
            let border_box = b.box_sizing == BoxSizing::Border && node.kind != Kind::Replaced;
            let across = if axes.row {
                let stretched =
                    matches!(align.value, AlignValue::Stretch | AlignValue::Normal) && b.height.is_auto() && single;
                let limit = |size: &Size| match size {
                    Size::Length(l) if !l.has_percent() => Some(length(l, Px::ZERO)),
                    Size::Length(l) => height.map(|h| length(l, h)),
                    _ => None,
                };
                let (min, max) = (limit(&b.min_height).unwrap_or(Px::ZERO), limit(&b.max_height).unwrap_or(Px::MAX));
                let within = |h: Px| h.within(min, max.max(min));
                let h = match (&b.height, height) {
                    (Size::Length(l), _) if !l.has_percent() => within(length(l, Px::ZERO)),
                    (Size::Length(l), Some(h)) => within(length(l, h)),
                    (_, Some(h)) if stretched => {
                        within((h - m.down() - if border_box { Px::ZERO } else { insets.down() }).not_negative())
                    }
                    _ => return None,
                };
                let h = if border_box || b.box_sizing == BoxSizing::Content || !b.height.length().is_some() {
                    h
                } else {
                    (h - insets.down()).not_negative()
                };
                h.times(r)
            } else {
                let w = match (&b.width, cross_width()) {
                    (Size::Length(l), _) => {
                        let w = length(l, inner);
                        if b.box_sizing == BoxSizing::Border && !border_box { w - insets.across() } else { w }
                    }
                    (_, w) => {
                        let w = w.unwrap_or_else(|| {
                            let (min, max) = self.sizes_in(id, inner);
                            let limits = self.width_limits(id, &space, insets.across(), m.across());
                            (inner - m.across()).min(max).max(min).within(limits.0, limits.1)
                        });
                        w - if border_box { Px::ZERO } else { insets.across() }
                    }
                };
                w.not_negative().times(1.0 / r)
            };
            Some((across + if border_box { Px::ZERO } else { least }).max(least))
        };
        // Limits across count for the content too.
        let limited = |size: Px| {
            let Some(r) = r else { return size };
            let border_box = b.box_sizing == BoxSizing::Border && node.kind != Kind::Replaced;
            let (r, base) = if axes.row { (r, height) } else { (1.0 / r, Some(inner)) };
            let limit = |v: &Size| {
                let v = match v {
                    Size::Length(l) if !l.has_percent() => length(l, Px::ZERO),
                    Size::Length(l) => length(l, base?),
                    _ => return None,
                };
                Some((v.times(r) + if border_box { Px::ZERO } else { least }).max(least))
            };
            let (min, max) = if axes.row { (&b.min_height, &b.max_height) } else { (&b.min_width, &b.max_width) };
            size.min(limit(max).unwrap_or(Px::MAX)).max(limit(min).unwrap_or(least))
        };
        let basis = &s.flex.basis;
        let by_content = matches!(own, Size::MinContent | Size::MaxContent | Size::FitContent);
        let specified = resolve(own).or_else(|| from_ratio().filter(|_| by_content)).or_else(|| keyword(own));
        let base = resolve(basis)
            .or_else(|| keyword(basis))
            .or_else(|| if basis.is_auto() { specified } else { None })
            .or_else(from_ratio)
            .unwrap_or_else(|| limited(content(true)));
        let (min_size, max_size) = if axes.row { (&b.min_width, &b.max_width) } else { (&b.min_height, &b.max_height) };
        let max = resolve(max_size).or_else(|| keyword(max_size)).unwrap_or(Px::MAX);
        let min = match min_size {
            Size::Auto if s.is_scroll_container() => least,
            // No smaller than the content, unless that is what the style asks for.
            Size::Auto => {
                let sized = if by_content && r.is_some() { resolve(own) } else { specified };
                if node.kind == Kind::Table {
                    content(false)
                } else if sized.is_some_and(|v| v <= least) {
                    least
                } else {
                    let mut c = limited(content(false));
                    if sized.is_none()
                        && let Some(r) = from_ratio()
                    {
                        c = if node.kind == Kind::Replaced || !axes.row && b.height.length().is_some() {
                            r
                        } else {
                            r.max(content(false))
                        };
                    }
                    sized.map_or(c, |v| v.min(c)).min(max)
                }
            }
            size => resolve(size).or_else(|| keyword(size)).unwrap_or(least),
        };
        let max = max.max(min);
        Item {
            id,
            style: s,
            margins: m,
            insets,
            base,
            wanted: base.within(min, max),
            min,
            max,
            size: base,
            frozen: false,
            align,
            part: None,
            main: Px::ZERO,
            cross: Px::ZERO,
        }
    }
}

/// A box out of the flow where a single item would be.
pub(crate) fn pending_at(id: BoxId, origin: Pos, size: Extent, edges: (Edge, Edge)) -> Pending {
    let along = |e: Edge, size: Px| match e {
        Edge::Start => Px::ZERO,
        Edge::Center => size.half(),
        Edge::End => size,
    };
    let at = origin + pos(along(edges.0, size.w), along(edges.1, size.h));
    Pending { id, at, edges, inline: u32::MAX }
}

/// How an item is aligned, with what the container says for all.
pub(crate) fn self_align(s: &Style, parent: &Style) -> Align {
    let a = if s.flex.align_self.value == AlignValue::Auto { parent.flex.align_items } else { s.flex.align_self };
    if a.value == AlignValue::Normal { Align::new(AlignValue::Stretch) } else { a }
}

/// `left` and `right` only mean something along a row.
fn physical(a: Align, axes: Axes) -> Align {
    match a.value {
        AlignValue::Left | AlignValue::Right if !axes.row => Align { value: AlignValue::Start, ..a },
        AlignValue::Left if axes.rtl => Align { value: AlignValue::End, ..a },
        AlignValue::Right if axes.rtl => Align { value: AlignValue::Start, ..a },
        _ => a,
    }
}

fn main_autos(s: &Style, axes: Axes) -> (bool, bool) {
    let b = &s.boxes;
    let (a, z) = if axes.row { (&b.margin_left, &b.margin_right) } else { (&b.margin_top, &b.margin_bottom) };
    if axes.reverse { (z.is_auto(), a.is_auto()) } else { (a.is_auto(), z.is_auto()) }
}
fn cross_autos(s: &Style, axes: Axes) -> (bool, bool) {
    let b = &s.boxes;
    let (a, z) = if axes.row { (&b.margin_top, &b.margin_bottom) } else { (&b.margin_left, &b.margin_right) };
    if axes.cross_reverse { (z.is_auto(), a.is_auto()) } else { (a.is_auto(), z.is_auto()) }
}

/// Lets the items of a line grow or shrink to fill the space.
fn flexible(items: &mut [Item], space: Px, axes: Axes) {
    let outer = |i: &Item, size: Px| size + axes.main(&i.margins);
    let wanted: Px = items.iter().map(|i| outer(i, i.wanted)).sum();
    let grow = wanted < space;
    let factor = |i: &Item| if grow { i.style.flex.grow } else { i.style.flex.shrink };
    for i in items.iter_mut() {
        i.frozen = factor(i) == 0.0 || if grow { i.base > i.wanted } else { i.base < i.wanted };
        i.size = if i.frozen { i.wanted } else { i.base };
    }
    let free = |items: &[Item]| -> Px {
        space - items.iter().map(|i| outer(i, if i.frozen { i.size } else { i.base })).sum::<Px>()
    };
    let first = free(items);
    while items.iter().any(|i| !i.frozen) {
        let mut left = free(items).f();
        let factors: f32 = items.iter().filter(|i| !i.frozen).map(factor).sum();
        if factors < 1.0 && (first.f() * factors).abs() < left.abs() {
            left = first.f() * factors;
        }
        let scaled = |i: &Item| (i.base - axes.main(&i.insets)).f() * i.style.flex.shrink;
        let all: f32 = if grow { factors } else { items.iter().filter(|i| !i.frozen).map(scaled).sum() };
        let mut violation = Px::ZERO;
        let mut sizes = Vec::with_capacity(items.len());
        // Shares are rounded so that they add up to the whole.
        let (mut given, mut exact) = (Px::ZERO, 0.0f32);
        for i in items.iter() {
            if i.frozen {
                sizes.push((i.size, Px::ZERO));
                continue;
            }
            let part = if grow { i.style.flex.grow } else { scaled(i) };
            exact += if left != 0.0 && all > 0.0 { left * part / all } else { 0.0 };
            let share = Px::near(exact) - given;
            given += share;
            let size = i.base + share;
            let limited = size.within(i.min, i.max);
            violation += limited - size;
            sizes.push((limited, limited - size));
        }
        for (i, (size, v)) in items.iter_mut().zip(sizes) {
            if i.frozen {
                continue;
            }
            i.size = size;
            i.frozen =
                violation.is_zero() || violation > Px::ZERO && v > Px::ZERO || violation < Px::ZERO && v < Px::ZERO;
        }
    }
}
