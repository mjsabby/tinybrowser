//! The result of layout: boxes and lines with their positions.

use crate::px::{Area, Extent, Pos, Px, Sides, pos};
use crate::tree::BoxId;
use std::rc::Rc;
use tb_text::Run;

/// A box with its size and what is in it. Positions are relative to the outer edge of
/// its border.
#[derive(Debug)]
pub struct Fragment {
    pub id: BoxId,
    pub size: Extent,
    pub border: Sides,
    pub padding: Sides,
    pub children: Vec<Child>,
    pub lines: Vec<Line>,
    /// Everything that can be scrolled to.
    pub overflow: Area,
    pub first_baseline: Option<Px>,
    pub last_baseline: Option<Px>,
    pub flow: Flow,
    /// The height that the content asks for, with the padding and the border.
    pub natural: Px,
    /// Boxes inside that are placed by an outer one.
    pub pending: Vec<Pending>,
    /// Whether the result depends on the height of the box around it.
    pub uses_height: bool,
    /// The same for something inside and the height of this one.
    pub inside_uses_height: bool,
    /// The heading in the border of a field set.
    pub legend: Option<Area>,
    pub grid: Option<Box<GridInfo>>,
    pub table: Option<Box<TableInfo>>,
}

#[derive(Clone, Debug)]
pub struct Child {
    pub at: Pos,
    pub fragment: Rc<Fragment>,
}

/// Margins that are still open to be combined with others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Strut {
    positive: Px,
    negative: Px,
}

impl Strut {
    pub fn new(margin: Px) -> Strut {
        Strut { positive: margin.max(Px::ZERO), negative: margin.min(Px::ZERO) }
    }
    pub fn with(self, o: Strut) -> Strut {
        Strut { positive: self.positive.max(o.positive), negative: self.negative.min(o.negative) }
    }
    pub fn sum(self) -> Px {
        self.positive + self.negative
    }
}

/// How a block takes part in the flow around it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flow {
    pub top: Strut,
    pub bottom: Strut,
    /// The margins before and after touch each other.
    pub through: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edge {
    #[default]
    Start,
    Center,
    End,
}

/// A box that is not in the flow and waits for the box it is placed in.
#[derive(Clone, Copy, Debug)]
pub struct Pending {
    pub id: BoxId,
    /// Where it would have been, and which of its edges is meant.
    pub at: Pos,
    pub edges: (Edge, Edge),
    /// The inline box around it in the lines where it was found.
    pub(crate) inline: u32,
}

#[derive(Debug, Default)]
pub struct Line {
    pub area: Area,
    pub baseline: Px,
    /// The part of the text.
    pub start: u32,
    pub end: u32,
    pub items: Vec<LineItem>,
    /// Ends where the content demands it, rather than for lack of space.
    pub forced: bool,
}

#[derive(Debug)]
pub enum LineItem {
    /// A part of an inline box, before its content.
    Box {
        index: u32,
        area: Area,
        first: bool,
        last: bool,
    },
    Text {
        parent: u32,
        at: Pos,
        run: Rc<Run>,
    },
    /// A box by its index in the fragment.
    Child(u32),
}

/// Sizes of the tracks of a grid.
#[derive(Debug, Default)]
pub struct GridInfo {
    pub columns: Vec<Px>,
    pub rows: Vec<Px>,
}

/// What a table looks like besides its cells.
#[derive(Debug, Default)]
pub struct TableInfo {
    /// The table without its captions.
    pub area: Area,
    pub borders: Vec<SharedBorder>,
}

/// A line between cells from the middle of one crossing to that of another.
#[derive(Clone, Copy, Debug)]
pub struct SharedBorder {
    pub from: Pos,
    pub to: Pos,
    pub width: Px,
    /// The box and its side that has won.
    pub id: BoxId,
    pub side: u8,
}

impl Fragment {
    pub fn new(id: BoxId, size: Extent, border: Sides, padding: Sides) -> Fragment {
        Fragment {
            id,
            size,
            border,
            padding,
            children: Vec::new(),
            lines: Vec::new(),
            overflow: Area::new(Pos::default(), size),
            first_baseline: None,
            last_baseline: None,
            flow: Flow::default(),
            pending: Vec::new(),
            natural: Px::ZERO,
            uses_height: false,
            inside_uses_height: false,
            legend: None,
            grid: None,
            table: None,
        }
    }
    pub fn area(&self) -> Area {
        Area::new(Pos::default(), self.size)
    }
    pub fn padding_area(&self) -> Area {
        self.area().inside(&self.border)
    }
    pub fn content_area(&self) -> Area {
        self.area().inside(&self.insets())
    }
    pub fn insets(&self) -> Sides {
        self.border + self.padding
    }
    /// Adds a box and what it hands on.
    pub fn push(&mut self, at: Pos, fragment: Rc<Fragment>) {
        self.pending.extend(fragment.pending.iter().map(|p| Pending { at: p.at + at, inline: u32::MAX, ..*p }));
        self.inside_uses_height |= fragment.uses_height;
        self.children.push(Child { at, fragment });
    }
    /// Moves everything inside.
    pub fn shift(&mut self, by: Pos) {
        if by == Pos::default() {
            return;
        }
        self.children.iter_mut().for_each(|c| c.at = c.at + by);
        self.pending.iter_mut().for_each(|p| p.at = p.at + by);
        self.first_baseline = self.first_baseline.map(|b| b + by.y);
        self.last_baseline = self.last_baseline.map(|b| b + by.y);
        for l in &mut self.lines {
            l.area = l.area.moved(by);
            l.baseline += by.y;
            for i in &mut l.items {
                match i {
                    LineItem::Box { area, .. } => *area = area.moved(by),
                    LineItem::Text { at, .. } => *at = *at + by,
                    LineItem::Child(_) => {}
                }
            }
        }
    }
    pub fn down(y: Px) -> Pos {
        pos(Px::ZERO, y)
    }
}
