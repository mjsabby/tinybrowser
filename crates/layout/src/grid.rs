//! Grids: puts items into rows and columns and finds the sizes of those.

use crate::Pass;
use crate::flex::{distribute, pending_at, self_align};
use crate::fragment::{Edge, Fragment, GridInfo};
use crate::px::{Extent, Px, pos};
use crate::space::{Space, border, length, margins, padding, ratio};
use crate::tree::{BoxId, Kind};
use std::rc::Rc;
use tb_css::length::Length;
use tb_css::properties::Style;
use tb_css::types::{
    Align, AlignValue, BoxSizing, Breadth, GridAreas, GridLine, GridTemplate, Position, RepeatCount, Size, Track,
    TrackItem,
};

/// Rows or columns of the template with the names of the lines between them.
#[derive(Default)]
struct Template {
    tracks: Vec<Track>,
    names: Vec<Vec<Rc<str>>>,
    /// The tracks that vanish if they are empty.
    fit: std::ops::Range<usize>,
}

/// An item with its cells: the first and the end of columns and rows.
#[derive(Clone, Debug)]
struct Item {
    id: BoxId,
    style: Rc<Style>,
    columns: (usize, usize),
    rows: (usize, usize),
}

/// A track while sizes are being found.
#[derive(Clone, Debug)]
struct Sizing {
    min: Breadth,
    max: Breadth,
    fit: Option<Px>,
    base: Px,
    limit: Px,
    /// The limit was not known before the items that are looked at.
    open: bool,
    /// Nothing is in it and it takes no space.
    collapsed: bool,
}

/// What an item asks of its tracks.
#[derive(Clone, Copy, Debug)]
struct Wish {
    start: usize,
    end: usize,
    /// Without any content.
    floor: Px,
    /// The least is that of the content, as the style does not name one.
    auto: bool,
    /// The least, and with the content as narrow or as wide as it can be.
    least: Px,
    small: Px,
    large: Px,
}

/// The space for all tracks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Room {
    Known(Px),
    /// As much as is needed.
    Free,
    /// For the smallest and the preferred width.
    Small,
    Large,
}

impl Template {
    fn new(t: &GridTemplate, room: Option<Px>, gap: Px, least: Px) -> Template {
        let mut out = Template { names: vec![Vec::new()], ..Template::default() };
        let GridTemplate::Tracks(items) = t else { return out };
        let mut fixed = Px::ZERO;
        let mut count = 0;
        let size = |t: &Track| -> Px {
            let one = |b: &Breadth| match b {
                Breadth::Length(l) if room.is_some() || !l.has_percent() => Some(length(l, room.unwrap_or(Px::ZERO))),
                _ => None,
            };
            let (min, max) = (one(&t.min), one(&t.max));
            max.map(|m| m.max(min.unwrap_or(Px::ZERO))).or(min).unwrap_or(Px::ZERO)
        };
        for i in items.iter() {
            match i {
                TrackItem::Track(t) => {
                    fixed += size(t);
                    count += 1;
                }
                TrackItem::Repeat(RepeatCount::Times(n), l) => {
                    for t in l {
                        if let TrackItem::Track(t) = t {
                            fixed += Px::new(size(t).f() * *n as f32);
                            count += *n as usize;
                        }
                    }
                }
                _ => {}
            }
        }
        for i in items.iter() {
            match i {
                TrackItem::Track(t) => out.push(t),
                TrackItem::Names(n) => out.name(n),
                TrackItem::Repeat(times, l) => {
                    let times = match times {
                        RepeatCount::Times(n) => *n as usize,
                        auto => {
                            let own = l.iter().filter_map(|t| match t {
                                TrackItem::Track(t) => Some(size(t)),
                                _ => None,
                            });
                            let own: Vec<Px> = own.collect();
                            let each: Px = own.iter().copied().sum::<Px>() + Px::new(gap.f() * own.len() as f32);
                            let taken = fixed + Px::new(gap.f() * count as f32);
                            let n = match room {
                                _ if each <= Px::ZERO => 1,
                                Some(r) => ((r + gap - taken).raw() / each.raw()).max(1) as usize,
                                // As many as are needed for the smallest size.
                                None => {
                                    ((least + gap - taken).raw() as f32 / each.raw() as f32).ceil().max(1.0) as usize
                                }
                            };
                            let n = n.min(1000);
                            if *auto == RepeatCount::AutoFit {
                                out.fit = out.tracks.len()..out.tracks.len() + n * own.len();
                            }
                            n
                        }
                    };
                    for _ in 0..times {
                        for t in l {
                            match t {
                                TrackItem::Track(t) => out.push(t),
                                TrackItem::Names(n) => out.name(n),
                                TrackItem::Repeat(..) => {}
                            }
                        }
                    }
                }
            }
        }
        out
    }
    fn push(&mut self, t: &Track) {
        self.tracks.push(t.clone());
        self.names.push(Vec::new());
    }
    fn name(&mut self, n: &[Rc<str>]) {
        let last = self.names.len() - 1;
        self.names[last].extend_from_slice(n);
    }
    /// Lines with the names of areas, and tracks for all of them.
    fn add_areas(&mut self, areas: &GridAreas, columns: bool) {
        let size = if columns { areas.0.first().map_or(0, |r| r.len()) } else { areas.0.len() };
        while self.names.len() <= size {
            self.names.push(Vec::new());
        }
        let mut seen: Vec<&Rc<str>> = Vec::new();
        for name in areas.0.iter().flatten().flatten() {
            if seen.contains(&name) {
                continue;
            }
            seen.push(name);
            if let Some((r0, r1, c0, c1)) = areas.find(name) {
                let (a, b) = if columns { (c0, c1) } else { (r0, r1) };
                self.names[a].push(format!("{name}-start").into());
                self.names[b].push(format!("{name}-end").into());
            }
        }
    }
    /// The number of tracks that are named or have a size.
    fn count(&self) -> usize {
        self.names.len() - 1
    }

    /// The index of a line, which can be before the first one.
    fn line(&self, n: i32, name: Option<&str>) -> i32 {
        let count = self.count() as i32;
        let Some(name) = name else {
            return if n > 0 { n - 1 } else { count + 1 + n };
        };
        let has = |i: i32| {
            usize::try_from(i).ok().and_then(|i| self.names.get(i)).is_some_and(|l| l.iter().any(|x| **x == *name))
        };
        // Lines that are not in the template have all names.
        let mut left = n.abs();
        if n > 0 {
            for i in 0..=count {
                left -= i32::from(has(i));
                if left == 0 {
                    return i;
                }
            }
            count + left
        } else {
            for i in (0..=count).rev() {
                left -= i32::from(has(i));
                if left == 0 {
                    return i;
                }
            }
            -left
        }
    }

    /// The lines that are given for a box out of the flow.
    fn lines(&self, start: &GridLine, end: &GridLine) -> (Option<i32>, Option<i32>) {
        let auto = |l: &GridLine| matches!(l, GridLine::Auto | GridLine::Span(..));
        let within = |l: i32| Some(l).filter(|l| (0..=self.count() as i32).contains(l));
        let (a, span) = self.resolve(start, end);
        match (a, auto(start), auto(end)) {
            (Some(a), false, true) if *end == GridLine::Auto => (within(a), None),
            (Some(a), true, false) if *start == GridLine::Auto => (None, within(a + span as i32)),
            (Some(a), ..) => (within(a), within(a + span as i32)),
            _ => (None, None),
        }
    }

    /// Where an item begins and ends as far as that is given: the start and the number of
    /// tracks.
    fn resolve(&self, start: &GridLine, end: &GridLine) -> (Option<i32>, usize) {
        let named = |n: &Rc<str>, suffix: &str| {
            let full = format!("{n}{suffix}");
            let found = self.names.iter().position(|l| l.iter().any(|x| **x == *full));
            found.map_or_else(|| self.line(1, Some(n)), |i| i as i32)
        };
        let fixed = |l: &GridLine, suffix: &str| match l {
            GridLine::Name(n) => Some(named(n, suffix)),
            GridLine::Line(n, name) => Some(self.line(*n, name.as_deref())),
            _ => None,
        };
        let (a, b) = (fixed(start, "-start"), fixed(end, "-end"));
        let span = |l: &GridLine| match l {
            GridLine::Span(n, None) => Some(*n as usize),
            GridLine::Span(_, Some(_)) => Some(1),
            _ => None,
        };
        // A span up to a line with a name.
        let to_name = |from: i32, l: &GridLine, step: i32| -> Option<i32> {
            let GridLine::Span(n, Some(name)) = l else { return None };
            let (mut left, mut i) = (*n, from);
            let count = self.count() as i32;
            while left > 0 {
                i += step;
                let has = i < 0 || i > count || self.names[i as usize].contains(name);
                left -= u32::from(has);
            }
            Some(i)
        };
        match (a, b) {
            (Some(a), Some(b)) if a < b => (Some(a), (b - a) as usize),
            (Some(a), Some(b)) if a > b => (Some(b), (a - b) as usize),
            (Some(a), Some(_)) => (Some(a), 1),
            (Some(a), None) => {
                let to = to_name(a, end, 1);
                (Some(a), to.map_or(span(end).unwrap_or(1), |t| (t - a) as usize))
            }
            (None, Some(b)) => {
                let from = to_name(b, start, -1).unwrap_or(b - span(start).unwrap_or(1) as i32);
                (Some(from), (b - from) as usize)
            }
            (None, None) => (None, span(start).or(span(end)).unwrap_or(1)),
        }
    }
}

/// Which cells are taken.
#[derive(Default)]
struct Cells {
    /// By the axis that is filled last.
    lines: Vec<Vec<bool>>,
}

impl Cells {
    fn is_free(&self, major: (usize, usize), minor: (usize, usize)) -> bool {
        (major.0..major.1.min(self.lines.len()))
            .all(|l| self.lines[l].iter().skip(minor.0).take(minor.1 - minor.0).all(|c| !c))
    }
    fn take(&mut self, major: (usize, usize), minor: (usize, usize)) {
        if self.lines.len() < major.1 {
            self.lines.resize(major.1, Vec::new());
        }
        for l in &mut self.lines[major.0..major.1] {
            if l.len() < minor.1 {
                l.resize(minor.1, false);
            }
            l[minor.0..minor.1].fill(true);
        }
    }
}

struct Placed {
    items: Vec<Item>,
    columns: Vec<Track>,
    rows: Vec<Track>,
    collapsed: (Vec<bool>, Vec<bool>),
    /// Boxes out of the flow with the first and last lines of their columns and rows.
    out: Vec<(BoxId, [Option<usize>; 4])>,
}

impl Pass<'_> {
    /// Finds the cells of all items.
    fn grid_place(&self, id: BoxId, width: Option<Px>, height: Option<Px>, gaps: (Px, Px), least: Px) -> Placed {
        let node = self.tree.get(id);
        let g = &node.style.flex;
        let mut columns = Template::new(&g.columns, width, gaps.0, least);
        let mut rows = Template::new(&g.rows, height, gaps.1, Px::ZERO);
        columns.add_areas(&g.areas, true);
        rows.add_areas(&g.areas, false);
        let by_column = g.auto_flow.column;
        struct Wanted {
            id: BoxId,
            style: Rc<Style>,
            /// The axis that is filled last, and the other one.
            major: (Option<i32>, usize),
            minor: (Option<i32>, usize),
        }
        let mut wanted: Vec<Wanted> = Vec::new();
        let mut out = Vec::new();
        for c in &node.children {
            let n = self.tree.get(*c);
            let i = &n.style.flex;
            if n.is_out_of_flow() {
                let (a, b) = columns.lines(&i.column_start, &i.column_end);
                let (c0, d) = rows.lines(&i.row_start, &i.row_end);
                out.push((*c, [a, b, c0, d]));
                continue;
            }
            let column = columns.resolve(&i.column_start, &i.column_end);
            let row = rows.resolve(&i.row_start, &i.row_end);
            let (major, minor) = if by_column { (column, row) } else { (row, column) };
            wanted.push(Wanted { id: *c, style: n.style.clone(), major, minor });
        }
        if wanted.iter().any(|w| w.style.flex.order != 0) {
            wanted.sort_by_key(|w| w.style.flex.order);
        }
        // Tracks before the first line of the template.
        let before = |f: &dyn Fn(&Wanted) -> Option<i32>| {
            wanted.iter().filter_map(f).min().unwrap_or(0).min(0).unsigned_abs() as usize
        };
        let lead_major = before(&|w| w.major.0);
        let lead_minor = before(&|w| w.minor.0);
        let (major_t, minor_t) = if by_column { (&columns, &rows) } else { (&rows, &columns) };
        let mut minor_count = minor_t.count() + lead_minor;
        for w in &wanted {
            let end = w.minor.0.map_or(0, |s| (s + lead_minor as i32) as usize) + w.minor.1;
            minor_count = minor_count.max(end);
        }
        let minor_count = minor_count.max(1);
        let mut cells = Cells::default();
        let mut found: Vec<Option<((usize, usize), (usize, usize))>> = vec![None; wanted.len()];
        let at = |v: i32, lead: usize| (v + lead as i32) as usize;
        for (w, f) in wanted.iter().zip(&mut found) {
            if let (Some(a), Some(b)) = (w.major.0, w.minor.0) {
                let (a, b) = (at(a, lead_major), at(b, lead_minor));
                let p = ((a, a + w.major.1), (b, b + w.minor.1));
                cells.take(p.0, p.1);
                *f = Some(p);
            }
        }
        // Those with a fixed line on the axis that is filled last.
        let mut cursors: std::collections::HashMap<usize, usize> = Default::default();
        for (w, f) in wanted.iter().zip(&mut found) {
            if let (Some(a), None) = (w.major.0, w.minor.0) {
                let a = at(a, lead_major);
                let major = (a, a + w.major.1);
                let mut b = if g.auto_flow.dense { 0 } else { cursors.get(&a).copied().unwrap_or(0) };
                while !cells.is_free(major, (b, b + w.minor.1)) {
                    b += 1;
                }
                let p = (major, (b, b + w.minor.1));
                cells.take(p.0, p.1);
                cursors.insert(a, p.1.1);
                *f = Some(p);
            }
        }
        let minor_count = found.iter().flatten().map(|p| p.1.1).fold(minor_count, usize::max);
        // The rest goes where there is space.
        let mut cursor = (0, 0);
        for (w, f) in wanted.iter().zip(&mut found) {
            if f.is_some() {
                continue;
            }
            if g.auto_flow.dense {
                cursor = (0, 0);
            }
            let span = (w.major.1, w.minor.1);
            let p = match w.minor.0 {
                Some(b) => {
                    let b = at(b, lead_minor);
                    if b < cursor.1 {
                        cursor.0 += 1;
                    }
                    while !cells.is_free((cursor.0, cursor.0 + span.0), (b, b + span.1)) {
                        cursor.0 += 1;
                    }
                    cursor.1 = b;
                    ((cursor.0, cursor.0 + span.0), (b, b + span.1))
                }
                None => loop {
                    if cursor.1 + span.1 > minor_count && cursor.1 > 0 {
                        cursor = (cursor.0 + 1, 0);
                    }
                    let p = ((cursor.0, cursor.0 + span.0), (cursor.1, cursor.1 + span.1));
                    if cells.is_free(p.0, p.1) {
                        break p;
                    }
                    cursor.1 += 1;
                },
            };
            cells.take(p.0, p.1);
            cursor = (p.0.0, p.1.1);
            *f = Some(p);
        }
        let mut items = Vec::with_capacity(wanted.len());
        let (mut major_end, mut minor_end) = (major_t.count() + lead_major, minor_t.count() + lead_minor);
        for (w, f) in wanted.into_iter().zip(found) {
            let (major, minor) = f.expect("placed");
            major_end = major_end.max(major.1);
            minor_end = minor_end.max(minor.1);
            let (columns, rows) = if by_column { (major, minor) } else { (minor, major) };
            items.push(Item { id: w.id, style: w.style, columns, rows });
        }
        let (lead_c, lead_r) = if by_column { (lead_major, lead_minor) } else { (lead_minor, lead_major) };
        let (end_c, end_r) = if by_column { (major_end, minor_end) } else { (minor_end, major_end) };
        // Tracks that are not in the template.
        let fill = |t: &Template, auto: &[Track], lead: usize, end: usize| -> Vec<Track> {
            let n = auto.len();
            (0..end)
                .map(|i| {
                    if i < lead {
                        return auto[(n - (lead - i) % n) % n].clone();
                    }
                    let i = i - lead;
                    t.tracks.get(i).cloned().unwrap_or_else(|| auto[(i - t.tracks.len()) % n].clone())
                })
                .collect()
        };
        let empty = |t: &Template, lead: usize, end: usize, span: &dyn Fn(&Item) -> (usize, usize)| -> Vec<bool> {
            let mut out = vec![false; end];
            for i in t.fit.clone() {
                let i = i + lead;
                out[i] = !items.iter().any(|x| span(x).0 <= i && i < span(x).1);
            }
            out
        };
        let collapsed = (empty(&columns, lead_c, end_c, &|i| i.columns), empty(&rows, lead_r, end_r, &|i| i.rows));
        let shifted = |l: Option<i32>, lead: usize| l.map(|l| l as usize + lead);
        let out = out.into_iter().map(|(id, [a, b, c, d])| {
            (id, [shifted(a, lead_c), shifted(b, lead_c), shifted(c, lead_r), shifted(d, lead_r)])
        });
        Placed {
            out: out.collect(),
            columns: fill(&columns, &g.auto_columns, lead_c, end_c),
            rows: fill(&rows, &g.auto_rows, lead_r, end_r),
            collapsed,
            items,
        }
    }

    /// What an item asks of its columns.
    fn column_wish(&self, i: &Item) -> Wish {
        let (small, large) = self.contribution(i.id);
        let m = margins(&i.style, Px::ZERO).across();
        let b = &i.style.boxes;
        let insets = border(&i.style).across() + padding(&i.style, Px::ZERO).across();
        let own = !b.width.is_auto() && b.width.length().is_none_or(|l| !l.has_percent());
        let least = if own {
            small
        } else if let Size::Length(l) = &b.min_width {
            let extra = if b.box_sizing == BoxSizing::Border { Px::ZERO } else { insets };
            let min = if l.has_percent() { Px::ZERO } else { length(l, Px::ZERO) };
            (min + extra).max(insets) + m
        } else if i.style.is_scroll_container() && b.min_width.is_auto() {
            insets + m
        } else {
            small
        };
        let auto = !own && b.min_width.is_auto();
        Wish { start: i.columns.0, end: i.columns.1, floor: insets + m, auto, least: least.min(small), small, large }
    }

    pub(crate) fn grid_sizes(&self, id: BoxId) -> (Px, Px) {
        let s = &self.tree.get(id).style;
        let gap = s.flex.column_gap.0.as_ref().map_or(Px::ZERO, |g| length(g, Px::ZERO));
        let own = |size: &Size| size.length().filter(|l| !l.has_percent()).map_or(Px::ZERO, |l| length(l, Px::ZERO));
        let least = own(&s.boxes.min_width);
        let placed = self.grid_place(id, None, None, (gap, Px::ZERO), least);
        let wishes: Vec<Wish> = placed.items.iter().map(|i| self.column_wish(i)).collect();
        let total = |room| {
            let t =
                size_tracks(&placed.columns, &placed.collapsed.0, &wishes, room, None, gap, false, (Px::ZERO, Px::MAX));
            positions(&t, gap, Px::ZERO, Px::ZERO).1
        };
        (total(Room::Small), total(Room::Large))
    }

    pub(crate) fn layout_grid(&self, id: BoxId, space: &Space) -> Fragment {
        let node = self.tree.get(id);
        let s = &node.style;
        let frame = self.frame(id, space);
        let insets = frame.insets();
        let inner = frame.inner();
        let height = if frame.soft { None } else { frame.height.map(|h| h.within(frame.min_height, frame.max_height)) };
        let mut f = Fragment::new(id, Extent { w: frame.width, h: Px::ZERO }, frame.border, frame.padding);
        f.uses_height = frame.uses_height;
        let gap =
            |g: &Option<Length>, base: Option<Px>| g.as_ref().map_or(Px::ZERO, |g| length(g, base.unwrap_or(Px::ZERO)));
        let (row_gap, column_gap) = (gap(&s.flex.row_gap.0, height), gap(&s.flex.column_gap.0, Some(inner)));
        let placed = self.grid_place(id, Some(inner), height, (column_gap, row_gap), Px::ZERO);
        let stretches = |a: Align| matches!(a.value, AlignValue::Normal | AlignValue::Stretch);

        let wishes: Vec<Wish> = placed.items.iter().map(|i| self.column_wish(i)).collect();
        let columns = size_tracks(
            &placed.columns,
            &placed.collapsed.0,
            &wishes,
            Room::Known(inner),
            Some(inner),
            column_gap,
            stretches(s.flex.justify_content),
            (Px::ZERO, Px::MAX),
        );
        let (_, total) = positions(&columns, column_gap, Px::ZERO, Px::ZERO);
        let rtl = s.is_rtl();
        let live = columns.iter().filter(|t| !t.collapsed).count();
        let (before, between) = distribute(s.flex.justify_content, inner - total, live, false);
        let (xs, _) = positions(&columns, column_gap, before, between);

        // Heights of the items in their columns.
        let area = |lines: &[(Px, Px)], span: (usize, usize)| -> (Px, Px) { (lines[span.0].0, lines[span.1 - 1].1) };
        let mut wishes: Vec<Wish> = Vec::with_capacity(placed.items.len());
        let mut baselines: Vec<Option<Px>> = Vec::with_capacity(placed.items.len());
        for i in &placed.items {
            let (x0, x1) = area(&xs, i.columns);
            let part = self.grid_item(i, s, x1 - x0, None);
            let m = margins(&i.style, x1 - x0);
            let own = part.size.h + m.down();
            let b = &i.style.boxes;
            let edges = border(&i.style).down() + padding(&i.style, x1 - x0).down();
            let given = b.height.length().is_some_and(|l| !l.has_percent());
            let least = if given {
                own
            } else if let Size::Length(l) = &b.min_height {
                let extra = if b.box_sizing == BoxSizing::Border { Px::ZERO } else { edges };
                let min = if l.has_percent() { Px::ZERO } else { length(l, Px::ZERO) };
                (min + extra).max(edges) + m.down()
            } else if i.style.is_scroll_container() {
                edges + m.down()
            } else {
                own
            };
            let least = least.min(own);
            let is_baseline = self_align(&i.style, s).value == AlignValue::Baseline;
            baselines.push(is_baseline.then(|| m.top + part.first_baseline.unwrap_or(part.size.h)));
            let auto = !given && b.min_height.is_auto();
            let floor = edges + m.down();
            wishes.push(Wish { start: i.rows.0, end: i.rows.1, floor, auto, least, small: own, large: own });
        }
        // Items on a common baseline need more space above.
        let mut shims = vec![Px::ZERO; placed.items.len()];
        for (n, i) in placed.items.iter().enumerate() {
            let Some(own) = baselines[n] else { continue };
            let same =
                placed.items.iter().zip(&baselines).filter(|(o, _)| o.rows.0 == i.rows.0).filter_map(|(_, b)| *b);
            shims[n] = same.fold(own, Px::max) - own;
            let w = &mut wishes[n];
            (w.least, w.small, w.large) = (w.least + shims[n], w.small + shims[n], w.large + shims[n]);
        }
        let size_rows = |height: Option<Px>, row_gap: Px| {
            size_tracks(
                &placed.rows,
                &placed.collapsed.1,
                &wishes,
                height.map_or(Room::Free, Room::Known),
                height,
                row_gap,
                stretches(s.flex.align_content),
                (frame.min_height, frame.max_height),
            )
        };
        let mut row_gap = row_gap;
        let mut rows = size_rows(height, row_gap);
        let (_, mut total) = positions(&rows, row_gap, Px::ZERO, Px::ZERO);
        // Parts of a height that is only known now.
        let percent = |b: &Breadth| matches!(b, Breadth::Length(l) if l.has_percent());
        let tracks = || placed.rows.iter().any(|t| percent(&t.min) || percent(&t.max));
        let share_gap = s.flex.row_gap.0.as_ref().is_some_and(|g| g.has_percent());
        if height.is_none() && !frame.soft && (share_gap || tracks()) {
            let known = frame.content_height(total);
            row_gap = gap(&s.flex.row_gap.0, Some(known));
            rows = size_rows(Some(known), row_gap);
            f.size.h = known;
        }
        // The height from a ratio is there for all rows if they do not need more.
        if let Some(h) = frame.height.filter(|h| frame.soft && total < *h) {
            rows = size_rows(Some(h), row_gap);
            total = positions(&rows, row_gap, Px::ZERO, Px::ZERO).1;
        }
        let content = if f.size.h.is_zero() { frame.content_height(total) } else { f.size.h };
        let total = positions(&rows, row_gap, Px::ZERO, Px::ZERO).1;
        let live = rows.iter().filter(|t| !t.collapsed).count();
        let (before, between) = distribute(s.flex.align_content, content - total, live, false);
        let (ys, _) = positions(&rows, row_gap, before, between);

        let origin = insets.start();
        for (n, i) in placed.items.iter().enumerate() {
            let (x0, x1) = area(&xs, i.columns);
            let (y0, y1) = area(&ys, i.rows);
            let (w, h) = (x1 - x0, y1 - y0);
            let part = self.grid_item(i, s, w, Some(h));
            let m = margins(&i.style, w);
            let b = &i.style.boxes;
            let justify = if i.style.flex.justify_self.value == AlignValue::Auto {
                s.flex.justify_items
            } else {
                i.style.flex.justify_self
            };
            let own_rtl = i.style.is_rtl();
            let x = along(
                justify,
                w - part.size.w,
                (m.left, m.right),
                (b.margin_left.is_auto(), b.margin_right.is_auto()),
                rtl,
                own_rtl,
            );
            let align = self_align(&i.style, s);
            let y = if baselines[n].is_some() {
                m.top + shims[n]
            } else {
                along(
                    align,
                    h - part.size.h,
                    (m.top, m.bottom),
                    (b.margin_top.is_auto(), b.margin_bottom.is_auto()),
                    false,
                    false,
                )
            };
            let left = if rtl { inner - x1 } else { x0 };
            let at = pos(left + x, y0 + y) + origin;
            let at = at + crate::block::relative_offset(&i.style, w, Some(h), rtl);
            f.push(at, part);
        }
        let first = placed.items.iter().enumerate().min_by_key(|(n, i)| (i.rows.0, i.columns.0, *n)).map(|(n, _)| n);
        if let Some(n) = first {
            let c = &f.children[n];
            f.first_baseline = Some(c.at.y + c.fragment.first_baseline.unwrap_or(c.fragment.size.h));
        }
        if let Some((n, _)) = placed.items.iter().enumerate().max_by_key(|(n, i)| (i.rows.1, i.columns.0, *n)) {
            let c = &f.children[n];
            f.last_baseline = Some(c.at.y + c.fragment.last_baseline.unwrap_or(c.fragment.size.h));
        }
        f.size.h = content + insets.down();
        for (c, lines) in &placed.out {
            let own = &self.tree.get(*c).style;
            let edge = |a: AlignValue| match a {
                AlignValue::Center => Edge::Center,
                AlignValue::End | AlignValue::FlexEnd | AlignValue::SelfEnd | AlignValue::Right => Edge::End,
                _ => Edge::Start,
            };
            let justify = if own.flex.justify_self.value == AlignValue::Auto {
                s.flex.justify_items
            } else {
                own.flex.justify_self
            };
            let mut across = edge(justify.value);
            if rtl && across != Edge::Center {
                across = if across == Edge::Start { Edge::End } else { Edge::Start };
            }
            let edges = (across, edge(self_align(own, s).value));
            let pending = pending_at(*c, origin, Extent { w: inner, h: content }, edges);
            let placed_here = node.is_positioned() && own.boxes.position == Position::Absolute;
            if !placed_here || lines.iter().all(|l| l.is_none()) {
                f.pending.push(pending);
                continue;
            }
            // The cells are the area for it.
            let mut area = f.padding_area();
            let first =
                |at: &[(Px, Px)], l: usize| at.get(l).map_or_else(|| at.last().map_or(Px::ZERO, |t| t.1), |t| t.0);
            let last = |at: &[(Px, Px)], l: usize| if l == 0 { first(at, 0) } else { at[l - 1].1 };
            let x = lines[0].map(|l| first(&xs, l));
            let x1 = lines[1].map(|l| last(&xs, l));
            let (x, x1) = if rtl { (x1.map(|x| inner - x), x.map(|x| inner - x)) } else { (x, x1) };
            area.x0 = x.map_or(area.x0, |x| origin.x + x);
            area.x1 = x1.map_or(area.x1, |x| origin.x + x).max(area.x0);
            area.y0 = lines[2].map_or(area.y0, |l| origin.y + first(&ys, l));
            area.y1 = lines[3].map_or(area.y1, |l| origin.y + last(&ys, l)).max(area.y0);
            let pending = pending_at(*c, area.at(), area.size(), edges);
            let part = self.layout_out(&pending, area, rtl);
            f.push(part.at, part.fragment);
        }
        f.grid = Some(Box::new(GridInfo {
            columns: columns.iter().map(|t| t.base).collect(),
            rows: rows.iter().map(|t| t.base).collect(),
        }));
        f
    }

    /// Lays out an item in its area.
    fn grid_item(&self, i: &Item, parent: &Style, width: Px, height: Option<Px>) -> Rc<Fragment> {
        let node = self.tree.get(i.id);
        let s = &i.style;
        let b = &s.boxes;
        let m = margins(s, width);
        let insets = border(s) + padding(s, width);
        let mut space = Space::new(width, height).shrink();
        let replaced = node.kind == Kind::Replaced;
        let natural = replaced.then(|| self.natural(i.id));
        let has_ratio = ratio(s, natural.as_ref()).is_some();
        let justify =
            if s.flex.justify_self.value == AlignValue::Auto { parent.flex.justify_items } else { s.flex.justify_self };
        let fills =
            |a: Align| a.value == AlignValue::Stretch || a.value == AlignValue::Normal && !replaced && !has_ratio;
        let raw = if s.flex.align_self.value == AlignValue::Auto { parent.flex.align_items } else { s.flex.align_self };
        if b.width.is_auto() && fills(justify) && !b.margin_left.is_auto() && !b.margin_right.is_auto() {
            let (min, max) = self.width_limits(i.id, &space, insets.across(), m.across());
            space.fixed_width = Some((width - m.across()).max(insets.across()).within(min, max));
        } else if has_ratio
            && !replaced
            && b.width.is_auto()
            && b.height.is_auto()
            && justify.value == AlignValue::Normal
        {
            // With a ratio only the width follows the area.
            let (min, max) = self.width_limits(i.id, &space, insets.across(), m.across());
            space.fixed_width = Some((width - m.across()).max(insets.across()).within(min, max));
        }
        if let Some(h) = height
            && b.height.is_auto()
            && fills(raw)
            && !b.margin_top.is_auto()
            && !b.margin_bottom.is_auto()
        {
            let mut uses = false;
            let ends = (insets.down(), m.down());
            let mut one = |size: &Size| self.height_for(s, size, &space, ends, &mut uses).map(|h| h + insets.down());
            let min = one(&b.min_height).unwrap_or(insets.down());
            let max = one(&b.max_height).unwrap_or(Px::MAX).max(min);
            space.fixed_height = Some((h - m.down()).max(insets.down()).within(min, max));
        }
        self.layout(i.id, space)
    }
}

/// The place of an item in its area.
pub(crate) fn along(a: Align, free: Px, m: (Px, Px), auto: (bool, bool), rtl: bool, own_rtl: bool) -> Px {
    use AlignValue::*;
    let left = free - m.0 - m.1;
    if auto != (false, false) && left < Px::ZERO {
        return if rtl { m.0 + left } else { m.0 };
    }
    match auto {
        (true, true) => return left.half(),
        (true, false) => return left,
        (false, true) => return m.0,
        _ => {}
    }
    let left = if a.safe { left.not_negative() } else { left };
    let end = match a.value {
        Center => return m.0 + left.half(),
        End | FlexEnd | LastBaseline => !rtl,
        SelfEnd => !own_rtl,
        SelfStart => own_rtl,
        Right => true,
        Left => false,
        _ => rtl,
    };
    if end { m.0 + left } else { m.0 }
}

/// Start and end of every track, and the size of all.
fn positions(tracks: &[Sizing], gap: Px, before: Px, between: Px) -> (Vec<(Px, Px)>, Px) {
    let mut at = before;
    let mut out = Vec::with_capacity(tracks.len());
    let mut any = false;
    let mut end = before;
    for t in tracks {
        if t.collapsed {
            out.push((at, at));
            continue;
        }
        if any {
            at += gap + between;
        }
        any = true;
        out.push((at, at + t.base));
        at += t.base;
        end = at;
    }
    (out, end - before)
}

/// Finds the sizes of rows or columns. `percent` is what percentages refer to; `limits`
/// apply to the size of all if it is not known.
#[allow(clippy::too_many_arguments)]
fn size_tracks(
    tracks: &[Track],
    collapsed: &[bool],
    wishes: &[Wish],
    room: Room,
    percent: Option<Px>,
    gap: Px,
    stretch: bool,
    limits: (Px, Px),
) -> Vec<Sizing> {
    let fixed = |b: &Breadth| -> Breadth {
        match b {
            Breadth::Length(l) if l.has_percent() => match percent {
                Some(p) => Breadth::Length(Length::Px(length(l, p).f())),
                None => Breadth::Auto,
            },
            b => b.clone(),
        }
    };
    let px = |b: &Breadth| match b {
        Breadth::Length(l) => Some(length(l, Px::ZERO)),
        _ => None,
    };
    let mut t: Vec<Sizing> = tracks
        .iter()
        .zip(collapsed)
        .map(|(t, collapsed)| {
            let (mut min, max) = (fixed(&t.min), fixed(&t.max));
            if matches!(min, Breadth::Fraction(_)) {
                min = Breadth::Auto;
            }
            let base = px(&min).unwrap_or(Px::ZERO);
            let limit = px(&max).map_or(Px::MAX, |m| m.max(base));
            let fit = t.fit.as_ref().and_then(|l| match percent {
                None if l.has_percent() => None,
                p => Some(length(l, p.unwrap_or(Px::ZERO))),
            });
            Sizing { min, max, fit, base, limit, open: false, collapsed: *collapsed }
        })
        .collect();
    for s in t.iter_mut().filter(|s| s.collapsed) {
        *s = Sizing {
            min: Breadth::Length(Length::ZERO),
            max: Breadth::Length(Length::ZERO),
            fit: None,
            base: Px::ZERO,
            limit: Px::ZERO,
            open: false,
            collapsed: true,
        };
    }
    let is_flex = |s: &Sizing| matches!(s.max, Breadth::Fraction(_));
    let known = |b: &Breadth| matches!(b, Breadth::Length(_));

    // Sizes that follow from what is inside, from narrow to wide items.
    let mut order: Vec<&Wish> =
        wishes.iter().filter(|w| t[w.start..w.end].iter().any(|s| !known(&s.min) || !known(&s.max))).collect();
    order.sort_by_key(|w| (t[w.start..w.end].iter().any(is_flex), w.end - w.start));
    let mut i = 0;
    while i < order.len() {
        let key = |w: &Wish, t: &[Sizing]| (t[w.start..w.end].iter().any(is_flex), w.end - w.start);
        let k = key(order[i], &t);
        let n = order[i..].iter().take_while(|w| if k.0 { key(w, &t).0 } else { key(w, &t) == k }).count();
        let group = &order[i..i + n];
        i += n;
        let with_flex = k.0;
        let affected = |s: &Sizing| if with_flex { is_flex(s) } else { true };
        // The minimum first by the least size, then by the content.
        let least = |w: &Wish, t: &[Sizing]| {
            // Under a limit content can only ask for what is there.
            let one = &t[w.start..w.end];
            let max: Option<Px> = one.iter().map(|s| px(&s.max).filter(|_| !with_flex)).sum();
            let limited = |v: Px| max.map_or(v, |m| v.min(m));
            let floor = w.floor.min(w.least);
            // Flexible tracks do not care for the content of what is also in others, and only
            // tracks that say `auto` do at all.
            let by_content = one.iter().any(|s| s.min == Breadth::Auto) && !(with_flex && w.end - w.start > 1);
            let least = match w.auto {
                false => w.least,
                true if by_content => limited(w.least).max(floor),
                true => floor,
            };
            if room == Room::Large && !with_flex { limited(w.small).max(least) } else { least }
        };
        let large = |w: &Wish, t: &[Sizing]| {
            let max: Option<Px> = t[w.start..w.end].iter().map(|s| px(&s.max).filter(|_| !with_flex)).sum();
            max.map_or(w.large, |m| w.large.min(m)).max(least(w, t))
        };
        raise(&mut t, group, gap, false, &|s| affected(s) && !known(&s.min), &least);
        raise(
            &mut t,
            group,
            gap,
            false,
            &|s| affected(s) && matches!(s.min, Breadth::MinContent | Breadth::MaxContent),
            &|w, _| w.small,
        );
        raise(
            &mut t,
            group,
            gap,
            false,
            &|s| {
                affected(s)
                    && (s.min == Breadth::MaxContent
                        || s.min == Breadth::Auto && room == Room::Large && s.fit.is_none())
            },
            &large,
        );
        t.iter_mut().for_each(|s| s.limit = s.limit.max(s.base));
        if !with_flex {
            raise(&mut t, group, gap, true, &|s| !known(&s.max), &|w, _| w.small);
            raise(&mut t, group, gap, true, &|s| matches!(s.max, Breadth::MaxContent | Breadth::Auto), &|w, _| w.large);
            t.iter_mut().for_each(|s| s.open = false);
        }
    }
    for s in &mut t {
        if s.limit == Px::MAX {
            s.limit = s.base;
        }
        s.limit = s.limit.max(s.base);
    }

    let live = t.iter().filter(|s| !s.collapsed).count();
    let gaps = Px::new(gap.f() * live.saturating_sub(1) as f32);
    let used = |t: &[Sizing]| t.iter().map(|s| s.base).sum::<Px>() + gaps;
    // Grow up to the limits.
    match room {
        Room::Known(r) => grow(&mut t, r - gaps, |s| s.limit),
        Room::Large | Room::Free => t.iter_mut().filter(|s| !is_flex(s)).for_each(|s| s.base = s.limit),
        Room::Small => {}
    }
    // Shares of the rest.
    let flex = |s: &Sizing| if let Breadth::Fraction(v) = s.max { v } else { 0.0 };
    if t.iter().any(is_flex) && room != Room::Small {
        let share = |t: &[Sizing], space: Px| -> f32 {
            let mut fixed = vec![false; t.len()];
            loop {
                let mut left = space.f();
                let mut sum = 0.0;
                for (s, fixed) in t.iter().zip(&fixed) {
                    if is_flex(s) && !fixed { sum += flex(s) } else { left -= s.base.f() }
                }
                let one = left.max(0.0) / sum.max(1.0);
                let mut again = false;
                for (s, fixed) in t.iter().zip(&mut fixed) {
                    if is_flex(s) && !*fixed && flex(s) * one < s.base.f() {
                        (*fixed, again) = (true, true);
                    }
                }
                if !again {
                    return one;
                }
            }
        };
        let own_share = |t: &[Sizing]| -> f32 {
            let mut one = 0.0f32;
            for s in t.iter().filter(|s| is_flex(s)) {
                one = one.max(s.base.f() / flex(s).max(1.0));
            }
            for w in wishes.iter().filter(|w| t[w.start..w.end].iter().any(is_flex)) {
                let gaps = Px::new(gap.f() * (w.end - w.start - 1) as f32);
                one = one.max(share(&t[w.start..w.end], w.large - gaps));
            }
            one
        };
        let mut one = match room {
            Room::Known(r) => share(&t, r - gaps),
            _ => own_share(&t),
        };
        if matches!(room, Room::Large | Room::Free) {
            let total: Px = t.iter().map(|s| s.base.max(Px::new(flex(s) * one))).sum::<Px>() + gaps;
            if total < limits.0 {
                one = share(&t, limits.0 - gaps);
            } else if total > limits.1 {
                one = share(&t, limits.1 - gaps);
            }
        }
        // Rounded so that they add up.
        let (mut exact, mut given) = (0.0, Px::ZERO);
        for s in &mut t {
            if is_flex(s) {
                let own = flex(s) * one;
                if own >= s.base.f() {
                    exact += own;
                    let v = Px::near(exact) - given;
                    given += v;
                    s.base = s.base.max(v);
                }
            }
        }
    }
    // What is left goes to those without any size.
    if stretch {
        let target = match room {
            Room::Known(r) => r,
            Room::Large | Room::Free => limits.0,
            Room::Small => Px::ZERO,
        };
        let free = target - used(&t);
        let count = t.iter().filter(|s| s.max == Breadth::Auto && s.fit.is_none()).count();
        if free > Px::ZERO && count > 0 {
            let each = Px::new(free.f() / count as f32);
            t.iter_mut().filter(|s| s.max == Breadth::Auto && s.fit.is_none()).for_each(|s| s.base += each);
        }
    }
    t
}

/// Gives space to tracks evenly up to their limits.
fn grow(t: &mut [Sizing], space: Px, limit: impl Fn(&Sizing) -> Px) {
    let mut free = space - t.iter().map(|s| s.base).sum::<Px>();
    while free > Px::ZERO {
        let open = t.iter().filter(|s| s.base < limit(s)).count();
        if open == 0 {
            break;
        }
        let each = Px::new(free.f() / open as f32).max(Px::STEP);
        for s in t.iter_mut() {
            let more = each.min(limit(s) - s.base).min(free);
            if s.base < limit(s) && more > Px::ZERO {
                s.base += more;
                free -= more;
            }
        }
    }
}

/// Makes tracks larger until the items fit: their sizes, or their limits.
fn raise(
    t: &mut [Sizing],
    group: &[&Wish],
    gap: Px,
    limits: bool,
    affected: &dyn Fn(&Sizing) -> bool,
    wish: &dyn Fn(&Wish, &[Sizing]) -> Px,
) {
    // Nothing for tracks that no item asks for.
    let mut planned: Vec<Option<Px>> = vec![None; t.len()];
    for w in group {
        let span = w.start..w.end;
        if !t[span.clone()].iter().any(affected) {
            continue;
        }
        let value = |s: &Sizing| if limits && s.limit < Px::MAX { s.limit } else { s.base };
        let live = t[span.clone()].iter().filter(|s| !s.collapsed).count();
        let gaps = Px::new(gap.f() * live.saturating_sub(1) as f32);
        let mut extra = wish(w, t) - gaps - t[span.clone()].iter().map(value).sum::<Px>();
        let chosen: Vec<usize> = span.filter(|i| affected(&t[*i])).collect();
        if extra <= Px::ZERO {
            chosen.iter().for_each(|i| planned[*i] = planned[*i].max(Some(Px::ZERO)));
            continue;
        }
        let mut add = vec![Px::ZERO; chosen.len()];
        // By the shares for flexible tracks.
        let shares: f32 = chosen.iter().map(|i| if let Breadth::Fraction(v) = t[*i].max { v } else { 0.0 }).sum();
        if shares > 0.0 && !limits {
            for (a, i) in add.iter_mut().zip(&chosen) {
                if let Breadth::Fraction(v) = t[*i].max {
                    *a = Px::new(extra.f() * v / shares);
                }
            }
        } else {
            // Up to the limits first, then beyond.
            let cap = |s: &Sizing| {
                if limits && (s.limit == Px::MAX || s.open || s.fit.is_some()) {
                    s.fit.map_or(Px::MAX, |f| f.max(s.base))
                } else if limits {
                    s.limit
                } else {
                    s.fit.map_or(s.limit, |f| s.limit.min(f))
                }
            };
            loop {
                let open: Vec<usize> =
                    (0..chosen.len()).filter(|k| value(&t[chosen[*k]]) + add[*k] < cap(&t[chosen[*k]])).collect();
                if open.is_empty() || extra <= Px::ZERO {
                    break;
                }
                let each = Px::new(extra.f() / open.len() as f32).max(Px::STEP);
                for k in open {
                    let s = &t[chosen[k]];
                    let more = each.min(cap(s) - value(s) - add[k]).min(extra);
                    add[k] += more;
                    extra -= more;
                }
            }
            if extra > Px::ZERO {
                let grows = |s: &Sizing| if limits { s.fit.is_none() } else { !matches!(s.max, Breadth::Length(_)) };
                let soft: Vec<usize> = (0..chosen.len()).filter(|k| grows(&t[chosen[*k]])).collect();
                let soft = if soft.is_empty() && !limits { (0..chosen.len()).collect() } else { soft };
                let each = Px::new(extra.f() / soft.len() as f32);
                soft.iter().for_each(|k| add[*k] += each);
            }
        }
        for (a, i) in add.iter().zip(&chosen) {
            planned[*i] = planned[*i].max(Some(*a));
        }
    }
    for (s, p) in t.iter_mut().zip(planned) {
        let Some(p) = p else { continue };
        if limits {
            s.open |= s.limit == Px::MAX;
            s.limit = if s.limit == Px::MAX { s.base + p } else { s.limit + p };
        } else {
            s.base += p;
        }
    }
}
