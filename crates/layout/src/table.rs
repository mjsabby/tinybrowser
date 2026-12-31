//! Tables: finds out which cells there are, how wide the columns and how high the rows
//! have to be, and which borders win where cells share them.

use crate::Pass;
use crate::fragment::{Fragment, SharedBorder, TableInfo};
use crate::px::{Area, Extent, Pos, Px, Sides, pos};
use crate::space::{Space, border, length, margins, padding};
use crate::tree::{BoxId, Kind};
use std::ops::Range;
use std::rc::Rc;
use tb_css::properties::Style;
use tb_css::types::{
    BorderCollapse, BorderStyle, BoxSizing, CaptionSide, Display, Size, TableLayout, VerticalAlign, Visibility,
};
use tb_dom::{Atom, names};

#[derive(Clone, Copy, Debug)]
struct Cell {
    id: BoxId,
    row: usize,
    column: usize,
    rows: usize,
    columns: usize,
    /// It spans several columns, some of which can be empty.
    wide: bool,
}

#[derive(Default)]
struct Grid {
    cells: Vec<Cell>,
    rows: Vec<BoxId>,
    /// Groups from top to bottom with their rows.
    groups: Vec<(BoxId, Range<usize>)>,
    columns: usize,
    column_boxes: Vec<(BoxId, Range<usize>)>,
    column_groups: Vec<(BoxId, Range<usize>)>,
    captions: Vec<BoxId>,
}

/// What is known about the width of a column.
#[derive(Clone, Copy, Debug, Default)]
struct Column {
    min: Px,
    max: Px,
    percent: Option<f32>,
    /// It has a width of its own.
    fixed: bool,
    /// Added to the part of the width.
    more: Px,
}

/// The border that has won at one side of a cell.
#[derive(Clone, Copy, Debug, Default)]
struct Winner {
    width: Px,
    rank: u8,
    id: Option<BoxId>,
    side: u8,
    /// Within a cell that spans more than one column or row.
    inside: bool,
}

struct Borders {
    columns: usize,
    /// Above each cell and below the last ones.
    across: Vec<Winner>,
    /// Before each cell and after the last ones.
    down: Vec<Winner>,
}

/// Whether the widths of the columns do not depend on the content.
fn is_fixed(s: &Style) -> bool {
    s.boxes.table_layout == TableLayout::Fixed && !matches!(s.boxes.width, Size::Auto | Size::MaxContent)
}

fn rank(s: BorderStyle) -> u8 {
    match s {
        BorderStyle::None => 0,
        BorderStyle::Inset => 1,
        BorderStyle::Groove => 2,
        BorderStyle::Outset => 3,
        BorderStyle::Ridge => 4,
        BorderStyle::Dotted => 5,
        BorderStyle::Dashed => 6,
        BorderStyle::Solid => 7,
        BorderStyle::Double => 8,
        BorderStyle::Hidden => 9,
    }
}

const TOP: u8 = 0;
const RIGHT: u8 = 1;
const BOTTOM: u8 = 2;
const LEFT: u8 = 3;

impl Winner {
    fn challenge(&mut self, id: BoxId, s: &Style, side: u8) {
        if self.inside || self.rank == 9 {
            return;
        }
        let b = &s.border;
        let style = [b.top_style, b.right_style, b.bottom_style, b.left_style][side as usize];
        let new = rank(style);
        let width = Px::new(s.border_widths()[side as usize]);
        if new == 9 {
            *self = Winner { width: Px::ZERO, rank: 9, id: None, side, inside: false };
        } else if new > 0 && (width, new) > (self.width, self.rank) {
            *self = Winner { width, rank: new, id: Some(id), side, inside: false };
        }
    }
}

impl Borders {
    fn above(&mut self, row: usize, column: usize) -> &mut Winner {
        &mut self.across[row * self.columns + column]
    }
    fn before(&mut self, row: usize, column: usize) -> &mut Winner {
        &mut self.down[row * (self.columns + 1) + column]
    }
    fn above_width(&self, row: usize, column: usize) -> Px {
        self.across.get(row * self.columns + column).map_or(Px::ZERO, |w| w.width)
    }
    fn before_width(&self, row: usize, column: usize) -> Px {
        self.down.get(row * (self.columns + 1) + column).map_or(Px::ZERO, |w| w.width)
    }
    /// All four sides of an area.
    fn around(&mut self, id: BoxId, s: &Style, rows: Range<usize>, columns: Range<usize>, rtl: bool) {
        let (left, right) = if rtl { (RIGHT, LEFT) } else { (LEFT, RIGHT) };
        for c in columns.clone() {
            self.above(rows.start, c).challenge(id, s, TOP);
            self.above(rows.end, c).challenge(id, s, BOTTOM);
        }
        for r in rows {
            self.before(r, columns.start).challenge(id, s, left);
            self.before(r, columns.end).challenge(id, s, right);
        }
    }
    /// The space that shared borders take from a cell.
    fn of_cell(&self, c: &Cell, rtl: bool) -> Sides {
        let across = |row| (c.column..c.column + c.columns).map(|x| self.above_width(row, x)).fold(Px::ZERO, Px::max);
        let down = |column| (c.row..c.row + c.rows).map(|y| self.before_width(y, column)).fold(Px::ZERO, Px::max);
        let (start, end) = (down(c.column).half(), down(c.column + c.columns).half());
        let (left, right) = if rtl { (end, start) } else { (start, end) };
        Sides { top: across(c.row).half(), right, bottom: across(c.row + c.rows).half(), left }
    }
    fn of_table(&self, rows: usize, rtl: bool) -> Sides {
        let across = |row| (0..self.columns).map(|x| self.above_width(row, x)).fold(Px::ZERO, Px::max);
        let down = |column| (0..rows).map(|y| self.before_width(y, column)).fold(Px::ZERO, Px::max);
        let (start, end) = (down(0).half(), down(self.columns).half());
        let (left, right) = if rtl { (end, start) } else { (start, end) };
        Sides { top: across(0).half(), right, bottom: across(rows).half(), left }
    }
}

/// The measures of the table without its columns.
struct Setting {
    grid: Grid,
    borders: Option<Borders>,
    insets: Sides,
    border: Sides,
    /// Between the cells.
    spacing: (Px, Px),
    fixed: bool,
    rtl: bool,
}

impl Setting {
    /// Space across that no column gets.
    fn lost(&self) -> Px {
        let n = if self.grid.columns > 0 { self.grid.columns as i32 + 1 } else { 0 };
        self.insets.across() + times(self.spacing.0, n)
    }
}

fn times(p: Px, n: i32) -> Px {
    (0..n).map(|_| p).sum()
}

impl Pass<'_> {
    fn span(&self, id: BoxId, name: Atom, most: usize) -> usize {
        let n = self.tree.get(id);
        if n.part != crate::Part::Element {
            return 1;
        }
        let v = self.doc.attribute(n.node, name).and_then(|v| v.trim().parse::<usize>().ok());
        v.unwrap_or(1).min(most)
    }

    fn table_grid(&self, id: BoxId) -> Grid {
        let mut g = Grid::default();
        let mut groups: Vec<BoxId> = Vec::new();
        let (mut head, mut foot) = (None, None);
        let mut described = 0;
        for &c in &self.tree.get(id).children {
            let n = self.tree.get(c);
            if n.is_out_of_flow() {
                continue;
            }
            match n.kind {
                Kind::Caption => g.captions.push(c),
                Kind::RowGroup => match n.style.boxes.display {
                    Display::TableHeaderGroup if head.is_none() => head = Some(c),
                    Display::TableFooterGroup if foot.is_none() => foot = Some(c),
                    _ => groups.push(c),
                },
                Kind::Column => {
                    let end = described + self.span(c, names::SPAN, 1000).max(1);
                    g.column_boxes.push((c, described..end));
                    described = end;
                }
                Kind::ColumnGroup => {
                    let start = described;
                    for &c in n.children.iter().filter(|c| self.tree.get(**c).kind == Kind::Column) {
                        let end = described + self.span(c, names::SPAN, 1000).max(1);
                        g.column_boxes.push((c, described..end));
                        described = end;
                    }
                    if start == described {
                        described += self.span(c, names::SPAN, 1000).max(1);
                    }
                    g.column_groups.push((c, start..described));
                }
                _ => {}
            }
        }
        g.columns = described;
        for c in head.into_iter().chain(groups).chain(foot) {
            let start = g.rows.len();
            let rows: Vec<BoxId> =
                self.tree.get(c).children.iter().copied().filter(|r| self.tree.get(*r).kind == Kind::Row).collect();
            let end = start + rows.len();
            // For each column the first row that is free.
            let mut free: Vec<usize> = Vec::new();
            for (i, r) in rows.iter().enumerate() {
                let row = start + i;
                let mut column = 0;
                for &c in self.tree.get(*r).children.iter().filter(|c| self.tree.get(**c).kind == Kind::Cell) {
                    let columns = self.span(c, names::COLSPAN, 1000).max(1);
                    let rows = match self.span(c, names::ROWSPAN, 65534) {
                        0 => end - row,
                        n => n.min(end - row),
                    };
                    while free.get(column).is_some_and(|f| *f > row) {
                        column += 1;
                    }
                    if free.len() < column + columns {
                        free.resize(column + columns, 0);
                    }
                    free[column..column + columns].fill(row + rows);
                    g.cells.push(Cell { id: c, row, column, rows, columns, wide: columns > 1 });
                    column += columns;
                }
            }
            g.columns = g.columns.max(free.len());
            g.rows.extend(rows);
            g.groups.push((c, start..end));
        }
        // Columns in which no cell begins are a part of those before them.
        let s = &self.tree.get(id).style;
        if !is_fixed(s) {
            let mut used = vec![false; g.columns];
            g.cells.iter().for_each(|c| used[c.column] = true);
            used[..described.min(g.columns)].fill(true);
            if used.contains(&false) {
                let mut left = 0;
                let place: Vec<usize> = used
                    .iter()
                    .map(|u| {
                        left += usize::from(*u);
                        left
                    })
                    .collect();
                let to = |i: usize| if i == 0 { 0 } else { place[i - 1] };
                for c in &mut g.cells {
                    let end = to(c.column + c.columns);
                    c.column = to(c.column);
                    c.columns = end - c.column;
                }
                g.columns = left;
            }
        }
        g
    }

    fn table_borders(&self, id: BoxId, g: &Grid) -> Borders {
        let rtl = self.tree.get(id).style.is_rtl();
        let mut b = Borders {
            columns: g.columns,
            across: vec![Winner::default(); (g.rows.len() + 1) * g.columns],
            down: vec![Winner::default(); g.rows.len() * (g.columns + 1)],
        };
        let style = |id: BoxId| &self.tree.get(id).style;
        for c in &g.cells {
            for r in c.row..c.row + c.rows {
                for x in c.column..c.column + c.columns {
                    if r > c.row {
                        b.above(r, x).inside = true;
                    }
                    if x > c.column {
                        b.before(r, x).inside = true;
                    }
                }
            }
        }
        for c in &g.cells {
            b.around(c.id, style(c.id), c.row..c.row + c.rows, c.column..c.column + c.columns, rtl);
        }
        for (i, r) in g.rows.iter().enumerate() {
            b.around(*r, style(*r), i..i + 1, 0..g.columns, rtl);
        }
        for (i, r) in g.groups.iter().filter(|g| !g.1.is_empty()) {
            b.around(*i, style(*i), r.clone(), 0..g.columns, rtl);
        }
        if !g.rows.is_empty() {
            for (i, c) in g.column_boxes.iter().chain(&g.column_groups) {
                b.around(*i, style(*i), 0..g.rows.len(), c.clone(), rtl);
            }
            b.around(id, style(id), 0..g.rows.len(), 0..g.columns, rtl);
        }
        b
    }

    fn table_setting(&self, id: BoxId, width: Px) -> Setting {
        let s = &self.tree.get(id).style;
        let grid = self.table_grid(id);
        let rtl = s.is_rtl();
        let collapse = s.text.border_collapse == BorderCollapse::Collapse;
        let borders = collapse.then(|| self.table_borders(id, &grid));
        let (border, insets) = match &borders {
            Some(b) => {
                let b = b.of_table(grid.rows.len(), rtl);
                (b, b)
            }
            None => (border(s), border(s) + padding(s, width)),
        };
        let one = |l| if collapse { Px::ZERO } else { length(l, Px::ZERO) };
        let spacing = if grid.columns == 0 {
            (Px::ZERO, Px::ZERO)
        } else {
            (one(&s.text.border_spacing.0), one(&s.text.border_spacing.1))
        };
        let fixed = is_fixed(s);
        Setting { grid, borders, insets, border, spacing, fixed, rtl }
    }

    /// The width that a box asks for by its style.
    fn wanted_width(&self, s: &Style, insets: Px) -> Column {
        let mut out = Column::default();
        if let Size::Length(l) = &s.boxes.width {
            if l.has_percent() {
                out.percent = Some(l.resolve(100.0).max(0.0));
            } else {
                let extra = if s.boxes.box_sizing == BoxSizing::Border { Px::ZERO } else { insets };
                out.max = (length(l, Px::ZERO) + extra).max(insets);
                out.fixed = true;
            }
        }
        out
    }

    fn cell_wish(&self, c: &Cell, t: &Setting) -> Column {
        let s = &self.tree.get(c.id).style;
        let own = border(s).across();
        let around = t.borders.as_ref().map_or(own, |b| b.of_cell(c, t.rtl).across());
        let insets = around + padding(s, Px::ZERO).across();
        let mut out = self.wanted_width(s, insets);
        let (min, max) = self.sizes(c.id);
        let (mut min, mut max) = (min - own + around, max - own + around);
        let limit = |size: &Size| {
            let l = size.length().filter(|l| !l.has_percent())?;
            let extra = if s.boxes.box_sizing == BoxSizing::Border { Px::ZERO } else { insets };
            Some(length(l, Px::ZERO) + extra)
        };
        if let Some(l) = limit(&s.boxes.max_width) {
            (min, max) = (min.min(l), max.min(l));
        }
        if let Some(l) = limit(&s.boxes.min_width) {
            (min, max) = (min.max(l), max.max(l));
        }
        out.min = min;
        let most = limit(&s.boxes.max_width).unwrap_or(Px::MAX);
        out.max = if out.fixed { out.max.min(most).max(min) } else { max.max(min) };
        out
    }

    fn table_columns(&self, t: &Setting) -> Vec<Column> {
        let g = &t.grid;
        let mut columns = vec![Column::default(); g.columns];
        for (i, r) in &g.column_boxes {
            let s = &self.tree.get(*i).style;
            let own = self.wanted_width(s, Px::ZERO);
            let min = s.boxes.min_width.length().filter(|l| !l.has_percent()).map_or(Px::ZERO, |l| length(l, Px::ZERO));
            for c in r.clone() {
                columns[c] = Column { min, max: own.max.max(min), ..own };
            }
        }
        for (i, r) in &g.column_groups {
            let own = self.wanted_width(&self.tree.get(*i).style, Px::ZERO);
            for c in r.clone().filter(|_| own.fixed || own.percent.is_some()) {
                if !columns[c].fixed && columns[c].percent.is_none() {
                    columns[c] = own;
                }
            }
        }
        if t.fixed {
            for c in g.cells.iter().filter(|c| c.row == 0) {
                let s = &self.tree.get(c.id).style;
                let own = border(s).across();
                let around = t.borders.as_ref().map_or(own, |b| b.of_cell(c, t.rtl).across());
                let insets = around + padding(s, Px::ZERO).across();
                let w = self.wanted_width(s, insets);
                let n = c.columns as f32;
                let gaps = times(t.spacing.0, c.columns as i32 - 1);
                let more = if s.boxes.box_sizing == BoxSizing::Border { Px::ZERO } else { insets };
                let each = Px::new((w.max - gaps).not_negative().f() / n);
                for x in &mut columns[c.column..c.column + c.columns] {
                    if !x.fixed && x.percent.is_none() {
                        *x = Column {
                            min: Px::ZERO,
                            max: each,
                            percent: w.percent.map(|p| p / n),
                            fixed: w.fixed,
                            more: Px::new(more.f() / n),
                        };
                    }
                }
            }
            for x in &mut columns {
                x.min = if x.fixed { x.max } else { Px::ZERO };
            }
            return columns;
        }
        for c in g.cells.iter().filter(|c| !c.wide) {
            let w = self.cell_wish(c, t);
            let x = &mut columns[c.column];
            x.min = x.min.max(w.min);
            x.max = match (x.fixed, w.fixed) {
                (true, false) => x.max.max(w.min),
                (false, true) => w.max.max(x.min),
                _ => x.max.max(w.max),
            }
            .max(x.min);
            x.fixed |= w.fixed;
            x.percent = match (x.percent, w.percent) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
        }
        // Percentages cannot be more than everything.
        let limit = |columns: &mut Vec<Column>| {
            let mut left = 100.0f32;
            for c in columns {
                if let Some(p) = &mut c.percent {
                    *p = p.min(left);
                    left -= *p;
                }
            }
        };
        limit(&mut columns);
        let mut wide: Vec<&Cell> = g.cells.iter().filter(|c| c.wide).collect();
        wide.sort_by_key(|c| (c.columns, c.column));
        for c in wide {
            let w = self.cell_wish(c, t);
            let gaps = times(t.spacing.0, c.columns as i32 - 1);
            let part = &mut columns[c.column..c.column + c.columns];
            // The other columns turned out to be empty.
            if let [x] = part {
                x.min = x.min.max(w.min);
                x.max = if x.fixed { x.max } else { x.max.max(w.max) }.max(x.min);
                x.percent = x.percent.or(w.percent);
                continue;
            }
            if let Some(p) = w.percent {
                let left = p - part.iter().filter_map(|x| x.percent).sum::<f32>();
                let all: f32 = part.iter().filter(|x| x.percent.is_none()).map(|x| x.max.f()).sum();
                let n = part.iter().filter(|x| x.percent.is_none()).count();
                if left > 0.0 && n > 0 {
                    for x in part.iter_mut().filter(|x| x.percent.is_none()) {
                        x.percent = Some(left * if all > 0.0 { x.max.f() / all } else { 1.0 / n as f32 });
                    }
                }
            }
            let small = share_width((w.min - gaps).not_negative(), part);
            let large = share_width((w.max - gaps).not_negative(), part);
            for (x, (a, b)) in part.iter_mut().zip(small.into_iter().zip(large)) {
                x.min = x.min.max(a);
                x.max = x.max.max(b).max(x.min);
            }
        }
        limit(&mut columns);
        columns
    }

    /// Smallest and preferred width of the table with its borders.
    pub(crate) fn table_sizes(&self, id: BoxId) -> (Px, Px) {
        let t = self.table_setting(id, Px::ZERO);
        let columns = self.table_columns(&t);
        let min: Px = columns.iter().map(|c| c.min).sum();
        let mut max: Px = columns.iter().map(|c| c.max.max(c.min)).sum();
        let (mut percents, mut others) = (0.0, Px::ZERO);
        for c in &columns {
            match c.percent {
                Some(p) if p > 0.0 => {
                    percents += p;
                    max = max.max(Px::new(c.max.f() * 100.0 / p));
                }
                _ => others += c.max,
            }
        }
        if percents > 0.0 && !others.is_zero() {
            max = if percents < 100.0 {
                max.max(Px::new(others.f() * 100.0 / (100.0 - percents)))
            } else {
                Px::int(1_000_000)
            };
        }
        let mut lost = t.lost();
        let mut least = min;
        // Captions can make the table wider.
        for c in &t.grid.captions {
            least = least.max(self.contribution(*c).0 - lost);
        }
        if columns.is_empty() {
            lost = t.insets.across();
        }
        (least + lost, max.max(least) + lost)
    }

    pub(crate) fn layout_table(&self, id: BoxId, space: &Space) -> Fragment {
        let node = self.tree.get(id);
        let s = &node.style;
        let t = self.table_setting(id, space.width);
        let g = &t.grid;
        let frame = self.frame(id, space);
        let columns = self.table_columns(&t);
        let least = if t.fixed { columns.iter().map(|c| c.min).sum::<Px>() + t.lost() } else { self.sizes(id).0 };
        let width = frame.width.max(least);

        // Columns.
        let room = (width - t.lost()).not_negative();
        let widths = share_width(room, &columns);
        let mut starts = Vec::with_capacity(widths.len() + 1);
        let mut x = t.spacing.0;
        for w in &widths {
            starts.push(x);
            x += *w + t.spacing.0;
        }
        starts.push(x);
        let all = if widths.is_empty() { width - t.insets.across() } else { x };
        // The start and width of some columns, always from the left.
        let across = |r: Range<usize>| -> (Px, Px) {
            let (a, w) = (starts[r.start], starts[r.end] - starts[r.start] - t.spacing.0);
            (if t.rtl { all - a - w } else { a }, w)
        };

        // Cells as high as their content.
        let hidden = |id: BoxId| self.tree.get(id).style.ink.visibility == Visibility::Collapse;
        let space_for = |c: &Cell| {
            let w = across(c.column..c.column + c.columns).1;
            let borders = t.borders.as_ref().map(|b| b.of_cell(c, t.rtl));
            Space { fixed_width: Some(w), borders, ..Space::new(w, None) }
        };
        struct Natural {
            height: Px,
            /// By the content alone.
            content: Px,
            /// The content asks for parts of the height.
            shares: bool,
            /// For cells that are aligned with others in the row.
            baseline: Option<Px>,
        }
        let mut natural: Vec<Natural> = Vec::with_capacity(g.cells.len());
        for c in &g.cells {
            let part = self.layout(c.id, space_for(c));
            let align = &self.tree.get(c.id).style.boxes.vertical_align;
            let aligned = !matches!(align, VerticalAlign::Top | VerticalAlign::Middle | VerticalAlign::Bottom);
            let baseline = aligned.then(|| part.first_baseline.unwrap_or(part.size.h - part.insets().bottom));
            natural.push(Natural {
                height: part.size.h,
                content: part.natural,
                shares: part.inside_uses_height,
                baseline,
            });
        }
        struct Row {
            height: Px,
            /// Asks for a height of its own.
            fixed: bool,
            baseline: Px,
            below: Px,
            empty: bool,
        }
        let mut rows: Vec<Row> = Vec::with_capacity(g.rows.len());
        for r in &g.rows {
            let h = self.tree.get(*r).style.boxes.height.length().filter(|l| !l.has_percent());
            let height = h.map_or(Px::ZERO, |l| length(l, Px::ZERO));
            rows.push(Row { height, fixed: h.is_some(), baseline: Px::ZERO, below: Px::ZERO, empty: true });
        }
        for (c, n) in g.cells.iter().zip(&natural) {
            let r = &mut rows[c.row];
            if let Some(b) = n.baseline {
                r.baseline = r.baseline.max(b);
                if c.rows == 1 {
                    r.below = r.below.max(n.height - b);
                }
            }
            if c.rows == 1 {
                r.height = r.height.max(n.height);
                r.empty = false;
                r.fixed |= self.tree.get(c.id).style.boxes.height.length().is_some_and(|l| !l.has_percent());
            }
        }
        for (r, id) in rows.iter_mut().zip(&g.rows) {
            r.height = r.height.max(r.baseline + r.below);
            if hidden(*id) {
                r.height = Px::ZERO;
            }
        }
        // Those that span rows, the short ones first.
        let grow = |rows: &mut [Row], extra: Px, spanned: bool| {
            if extra <= Px::ZERO || rows.is_empty() {
                return;
            }
            let pick = |f: &dyn Fn(&Row) -> bool| -> Vec<usize> { (0..rows.len()).filter(|i| f(&rows[*i])).collect() };
            let mut chosen = pick(&|r| !r.fixed && !r.height.is_zero());
            let mut even = false;
            if chosen.is_empty() {
                chosen = pick(&|r| !r.fixed && r.height.is_zero());
                even = true;
                if spanned && chosen.len() < rows.len() {
                    // Rows with something in them are first.
                    chosen.clear();
                } else if spanned && let Some(last) = chosen.last() {
                    chosen = vec![*last];
                }
            }
            if chosen.is_empty() {
                chosen = pick(&|_| true);
                even = rows.iter().all(|r| r.height.is_zero());
            }
            let total: f32 = chosen.iter().map(|i| rows[*i].height.f()).sum();
            let mut left = extra;
            for (n, i) in chosen.iter().enumerate() {
                let last = n + 1 == chosen.len();
                let part = if even { extra.f() / chosen.len() as f32 } else { extra.f() * rows[*i].height.f() / total };
                let more = if last { left } else { Px::new(part) };
                rows[*i].height += more;
                left -= more;
            }
        };
        let mut tall: Vec<(usize, &Cell)> = g.cells.iter().enumerate().filter(|(_, c)| c.rows > 1).collect();
        tall.sort_by_key(|(_, c)| (c.rows, c.row));
        for (i, c) in tall {
            let part = &mut rows[c.row..c.row + c.rows];
            let own = part.iter().map(|r| r.height).sum::<Px>() + times(t.spacing.1, c.rows as i32 - 1);
            grow(part, natural[i].height - own, true);
        }
        // Groups can ask for more height too.
        for (i, r) in &g.groups {
            if let Some(l) = self.tree.get(*i).style.boxes.height.length().filter(|l| !l.has_percent()) {
                let own = rows[r.clone()].iter().map(|r| r.height).sum::<Px>() + times(t.spacing.1, r.len() as i32 - 1);
                grow(&mut rows[r.clone()], length(l, Px::ZERO) - own, false);
            }
        }
        // And the table.
        let spaces = times(t.spacing.1, if rows.is_empty() { 0 } else { rows.len() as i32 + 1 });
        let own: Px = rows.iter().map(|r| r.height).sum::<Px>() + spaces;
        let other = t.insets.down() - frame.insets().down();
        let wanted = frame.content_height((own + other).not_negative()) - other;
        let extra = wanted - own;
        if extra > Px::ZERO && !rows.is_empty() {
            let is_body = |i: BoxId| self.tree.get(i).style.boxes.display == Display::TableRowGroup;
            let bodies: Vec<Range<usize>> =
                g.groups.iter().filter(|x| is_body(x.0) && !x.1.is_empty()).map(|x| x.1.clone()).collect();
            let start = bodies.first().map_or(0, |r| r.start);
            let end = bodies.last().map_or(rows.len(), |r| r.end);
            grow(&mut rows[start..end], extra, false);
        }

        // Positions.
        let mut tops = Vec::with_capacity(rows.len() + 1);
        let mut y = if rows.is_empty() { Px::ZERO } else { t.spacing.1 };
        for (r, id) in rows.iter().zip(&g.rows) {
            tops.push(y);
            y += r.height + if hidden(*id) { Px::ZERO } else { t.spacing.1 };
        }
        tops.push(y);
        let inner_height = if rows.is_empty() { wanted.not_negative() } else { y };
        let grid_size = Extent { w: width, h: inner_height + t.insets.down() };

        let mut f = Fragment::new(id, grid_size, t.border, t.insets - t.border);
        f.uses_height = frame.uses_height;
        // Captions above and below.
        let mut above = Px::ZERO;
        let mut below = Vec::new();
        for c in &g.captions {
            let cs = &self.tree.get(*c).style;
            let m = margins(cs, width);
            let caption_space = Space { fixed_width: None, ..Space::new(width, None) };
            let part = self.layout(*c, caption_space);
            if cs.text.caption_side == CaptionSide::Bottom {
                below.push((part, m));
            } else {
                let x = crate::block::place_across(cs, width, part.size.w, t.rtl);
                let h = part.size.h;
                f.push(pos(x, above + m.top), part);
                above += h + m.down();
            }
        }
        let area = Area::new(pos(Px::ZERO, above), grid_size);
        let mut end = area.y1;
        for (part, m) in below {
            let x = crate::block::place_across(&self.tree.get(part.id).style, width, part.size.w, t.rtl);
            let h = part.size.h;
            f.push(pos(x, end + m.top), part);
            end += h + m.down();
        }
        f.size.h = end;
        let origin = area.at() + t.insets.start();

        // Columns only have backgrounds.
        let bottom = if rows.is_empty() { Px::ZERO } else { y - t.spacing.1 };
        let top = if rows.is_empty() { Px::ZERO } else { t.spacing.1 };
        let column_part = |id: BoxId, r: Range<usize>| -> (Px, Fragment) {
            let (x, w) = across(r);
            let size = Extent { w, h: (bottom - top).not_negative() };
            (x, Fragment::new(id, size, Sides::default(), Sides::default()))
        };
        for (i, r) in &g.column_groups {
            let (x, mut part) = column_part(*i, r.clone());
            for (i, r) in g.column_boxes.iter().filter(|c| self.tree.get(c.0).parent == Some(*i)) {
                let (x1, p) = column_part(*i, r.clone());
                part.push(pos(x1 - x, Px::ZERO), Rc::new(p));
            }
            f.push(origin + pos(x, top), Rc::new(part));
        }
        for (i, r) in g.column_boxes.iter().filter(|c| self.tree.get(c.0).parent == Some(id)) {
            let (x, part) = column_part(*i, r.clone());
            f.push(origin + pos(x, top), Rc::new(part));
        }

        let definite = frame.height.is_some();
        let line = across(0..widths.len()).1;
        let mut cell = 0;
        for (i, r) in &g.groups {
            let group_style = &self.tree.get(*i).style;
            let (y0, y1) = match r.is_empty() {
                true => (tops[r.start], tops[r.start]),
                false => (tops[r.start], tops[r.end - 1] + rows[r.end - 1].height),
            };
            let mut group = Fragment::new(*i, Extent { w: line, h: y1 - y0 }, Sides::default(), Sides::default());
            for n in r.clone() {
                let row = &rows[n];
                let row_id = g.rows[n];
                let row_style = &self.tree.get(row_id).style;
                let mut part =
                    Fragment::new(row_id, Extent { w: line, h: row.height }, Sides::default(), Sides::default());
                while cell < g.cells.len() && g.cells[cell].row == n {
                    let c = &g.cells[cell];
                    let own = &natural[cell];
                    cell += 1;
                    let last = c.row + c.rows - 1;
                    let height = tops[last] + rows[last].height - tops[c.row];
                    let cs = &self.tree.get(c.id).style;
                    let mut content = own.content;
                    let fixed = |s: &Style| s.boxes.height.length().is_some_and(|l| !l.has_percent());
                    let shares = own.shares && (definite || fixed(cs) || fixed(row_style));
                    if shares {
                        let space = Space { fixed_height: Some(height), ..space_for(c) };
                        content = self.layout(c.id, space).natural;
                    }
                    let free = (height - content).not_negative();
                    let lead = match (&cs.boxes.vertical_align, own.baseline) {
                        (_, Some(b)) => (row.baseline - b).min(free),
                        (VerticalAlign::Middle, _) => free.half(),
                        (VerticalAlign::Bottom, _) => free,
                        _ => Px::ZERO,
                    };
                    let mut space = space_for(c);
                    if height != own.height || !lead.is_zero() || definite || shares {
                        space.fixed_height = Some(height);
                        space.lead = lead;
                        space.definite = definite || shares || cs.boxes.height.length().is_some();
                    }
                    let child = self.layout(c.id, space);
                    let (x, _) = across(c.column..c.column + c.columns);
                    let x = x - across(0..widths.len()).0;
                    let at = pos(x, Px::ZERO) + crate::block::relative_offset(cs, width, None, t.rtl);
                    if part.first_baseline.is_none() || own.baseline.is_some() {
                        part.first_baseline = child.first_baseline;
                    }
                    part.push(at, child);
                }
                for c in self.tree.get(row_id).children.iter().filter(|c| self.tree.get(**c).is_out_of_flow()) {
                    let size = part.size;
                    part.pending.push(crate::flex::pending_at(*c, Pos::default(), size, Default::default()));
                }
                if !row.baseline.is_zero() {
                    part.first_baseline = Some(row.baseline);
                }
                let at = pos(Px::ZERO, tops[n] - y0);
                if n == r.start {
                    group.first_baseline = part.first_baseline;
                }
                if n + 1 == r.end {
                    group.last_baseline = part.first_baseline.map(|b| b + at.y);
                }
                let at = at + crate::block::relative_offset(row_style, width, None, t.rtl);
                group.push(at, Rc::new(self.finish(part)));
            }
            for c in self.tree.get(*i).children.iter().filter(|c| self.tree.get(**c).is_out_of_flow()) {
                let size = group.size;
                group.pending.push(crate::flex::pending_at(*c, Pos::default(), size, Default::default()));
            }
            let at = origin + pos(across(0..widths.len()).0, y0);
            if f.first_baseline.is_none() {
                f.first_baseline = group.first_baseline.map(|b| b + at.y);
            }
            f.last_baseline = group.last_baseline.map(|b| b + at.y).or(f.last_baseline);
            let at = at + crate::block::relative_offset(group_style, width, None, t.rtl);
            f.push(at, Rc::new(self.finish(group)));
        }
        for c in node.children.iter().filter(|c| self.tree.get(**c).is_out_of_flow()) {
            f.pending.push(crate::flex::pending_at(
                *c,
                origin,
                Extent::default(),
                (crate::fragment::Edge::Start, crate::fragment::Edge::Start),
            ));
        }
        let mut info = TableInfo { area, borders: Vec::new() };
        if let Some(b) = &t.borders {
            info.borders = shared(b, &starts, &tops, all, t.rtl, origin);
        }
        f.table = Some(Box::new(info));
        let m = margins(s, space.width);
        f.flow = crate::fragment::Flow {
            top: crate::fragment::Strut::new(m.top),
            bottom: crate::fragment::Strut::new(m.bottom),
            through: false,
        };
        f
    }
}

/// Collects the lines between cells, longer ones where neighbours are the same.
fn shared(b: &Borders, xs: &[Px], ys: &[Px], all: Px, rtl: bool, origin: Pos) -> Vec<SharedBorder> {
    let mut out: Vec<SharedBorder> = Vec::new();
    let rows = ys.len() - 1;
    let place = |x: Px, y: Px| origin + pos(if rtl { all - x } else { x }, y);
    // Where lines cross the wider one goes through; else the one across.
    let vertical = |row: usize, column: usize| -> Px {
        let above = if row > 0 { b.before_width(row - 1, column) } else { Px::ZERO };
        let below = if row < rows { b.before_width(row, column) } else { Px::ZERO };
        above.max(below)
    };
    let horizontal = |row: usize, column: usize| -> Px {
        let before = if column > 0 { b.above_width(row, column - 1) } else { Px::ZERO };
        let after = if column < b.columns { b.above_width(row, column) } else { Px::ZERO };
        before.max(after)
    };
    for row in 0..=rows {
        let mut last: Option<Winner> = None;
        for column in 0..b.columns {
            let w = b.across[row * b.columns + column];
            let Some(id) = w.id.filter(|_| !w.width.is_zero()) else {
                last = None;
                continue;
            };
            let end = |c: usize, sign: i32| {
                let v = vertical(row, c);
                let by = if w.width >= v { v.half() } else { -v.half() };
                xs[c] + if sign < 0 { -by } else { by }
            };
            let to = place(end(column + 1, 1), ys[row]);
            if last.is_some_and(|l| l.width == w.width && l.side == w.side && l.id == w.id)
                && let Some(l) = out.last_mut()
            {
                l.to = to;
            } else {
                out.push(SharedBorder { from: place(end(column, -1), ys[row]), to, width: w.width, id, side: w.side });
            }
            last = Some(w);
        }
    }
    for column in 0..=b.columns {
        let mut last: Option<Winner> = None;
        for row in 0..rows {
            let w = b.down[row * (b.columns + 1) + column];
            let Some(id) = w.id.filter(|_| !w.width.is_zero()) else {
                last = None;
                continue;
            };
            let end = |r: usize, sign: i32| {
                let v = horizontal(r, column);
                let by = if w.width > v { v.half() } else { -v.half() };
                ys[r] + if sign < 0 { -by } else { by }
            };
            let to = place(xs[column], end(row + 1, 1));
            let goes_on = b.above_width(row, column.min(b.columns - 1)) <= w.width;
            if last.is_some_and(|l| l.width == w.width && l.side == w.side && l.id == w.id)
                && goes_on
                && let Some(l) = out.last_mut()
            {
                l.to = to;
            } else {
                out.push(SharedBorder { from: place(xs[column], end(row, -1)), to, width: w.width, id, side: w.side });
            }
            last = Some(w);
        }
    }
    out
}

/// Distributes a width to columns by what they ask for.
fn share_width(room: Px, columns: &[Column]) -> Vec<Px> {
    let percent = |c: &Column| c.percent.map(|p| (Px::new(room.f() * p / 100.0) + c.more).max(c.min));
    // Four guesses, each larger than the one before.
    let guess = |step: u8, c: &Column| match percent(c) {
        Some(p) if step > 0 => p,
        None if c.fixed && step > 1 || step > 2 => c.max.max(c.min),
        _ => c.min,
    };
    let total = |step: u8| columns.iter().map(|c| guess(step, c)).sum::<Px>();
    let room = room.max(total(0));
    for step in 0..4u8 {
        let all = total(step);
        if all < room {
            continue;
        }
        if step == 0 || all == room {
            return columns.iter().map(|c| guess(step, c)).collect();
        }
        let before = total(step - 1);
        let more = (all - before).f();
        let extra = (room - before).f();
        return exact(columns.iter().map(|c| {
            let (a, b) = (guess(step - 1, c), guess(step, c));
            a.f() + (b - a).f() * extra / more
        }));
    }
    // More than anyone wants.
    let extra = (room - total(3)).f();
    type Weight = fn(&Column) -> f32;
    let is_auto = |c: &Column| !c.fixed && c.percent.is_none();
    let fixed = columns.iter().any(|c| c.fixed && c.percent.is_none());
    let (chosen, weight): (Vec<bool>, Weight) = if columns.iter().any(is_auto) {
        (columns.iter().map(is_auto).collect(), |c| c.max.f())
    } else if fixed {
        (columns.iter().map(|c| c.percent.is_none()).collect(), |c| c.max.f())
    } else {
        (vec![true; columns.len()], |c| c.percent.unwrap_or(0.0))
    };
    let all: f32 = columns.iter().zip(&chosen).filter(|c| *c.1).map(|c| weight(c.0)).sum();
    let count = chosen.iter().filter(|c| **c).count().max(1) as f32;
    exact(columns.iter().zip(&chosen).map(|(c, chosen)| {
        let own = guess(3, c).f();
        match chosen {
            true if all > 0.0 => own + extra * weight(c) / all,
            true => own + extra / count,
            false => own,
        }
    }))
}

/// Rounds sizes so that their sum stays right.
fn exact(sizes: impl Iterator<Item = f32>) -> Vec<Px> {
    let (mut sum, mut given) = (0.0f64, Px::ZERO);
    sizes
        .map(|s| {
            sum += f64::from(s);
            let v = Px::near(sum as f32) - given;
            given += v;
            v
        })
        .collect()
}
