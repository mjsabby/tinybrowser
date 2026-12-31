//! The boxes that elements make, and how they are kept up to date.

use crate::content::{Builder, Inline, ItemKind};
use crate::counters::Generated;
use crate::fonts::Fonts;
use crate::fragment::Fragment;
use crate::px::{Pos, Px};
use crate::space::Space;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use tb_css::properties::{Boxes, Style};
use tb_css::selector::Pseudo;
use tb_css::styler::{Damage, Styler};
use tb_css::types::paint::Image;
use tb_css::types::text::{Content, ContentItem, CounterStyle, ListStyle};
use tb_css::types::{ContentVisibility, Display, ListPosition, Position};
use tb_dom::{Atom, Change, Data, Document, Namespace, NodeId, names};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BoxId(pub u32);

impl BoxId {
    /// The box of the window, which contains everything.
    pub const VIEW: BoxId = BoxId(0);
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// Which part of an element a box is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Element,
    Before,
    After,
    Marker,
    /// Around content that needs a box of its own.
    Anonymous,
    /// An image in generated content.
    Image(u8),
}

impl Part {
    pub fn pseudo(self) -> Option<Pseudo> {
        match self {
            Part::Before => Some(Pseudo::Before),
            Part::After => Some(Pseudo::After),
            Part::Marker => Some(Pseudo::Marker),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Block,
    Flex,
    Grid,
    Table,
    RowGroup,
    Row,
    Cell,
    Caption,
    ColumnGroup,
    Column,
    /// Something with its own size, such as an image or a text field.
    Replaced,
}

/// A mark in front of an item of a list.
#[derive(Clone, Debug, PartialEq)]
pub enum Symbol {
    Disc,
    Circle,
    Square,
    /// Open or not.
    Triangle(bool),
}

/// Sizes of replaced content, as far as it has any.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Natural {
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub ratio: Option<f32>,
    /// Where the baseline is from the top of the content for a given height.
    pub baseline: Option<Baseline>,
}

/// The baseline of the text in a field: that far from the middle of the content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Baseline {
    FromMiddle(f32),
    FromTop(f32),
}

/// What an element contains if that is not its children.
pub enum Inner {
    Children,
    /// It is drawn by someone else.
    Replaced,
    Text(String),
}

/// What others know about elements.
pub trait Host {
    fn inner(&self, doc: &Document, node: NodeId) -> Inner;
    /// The natural size of a replaced element.
    fn natural(&self, node: NodeId, style: &Style) -> Natural;
    /// The size of an image by its address.
    fn image(&self, image: &Image, style: &Style) -> Natural;
}

/// Where a box has been placed.
#[derive(Clone, Debug)]
pub struct Placement {
    pub fragment: Rc<Fragment>,
    pub parent: BoxId,
    /// Relative to the fragment of the parent.
    pub at: Pos,
}

pub struct Node {
    /// The element, or the one around it for boxes without.
    pub node: NodeId,
    pub part: Part,
    pub kind: Kind,
    pub style: Rc<Style>,
    pub language: Atom,
    pub parent: Option<BoxId>,
    /// Boxes in the order of the document, including those out of the flow.
    pub children: Vec<BoxId>,
    pub inline: Option<Box<Inline>>,
    /// The marker of an item of a list if it is outside.
    pub marker: Option<BoxId>,
    pub symbol: Option<Symbol>,
    pub image: Option<Image>,
    pub depth: u16,
    /// Inline elements around a block that move it with their relative position.
    pub within: Vec<Rc<Style>>,
    pub placed: Option<Placement>,
    pub(crate) sizes: Cell<Option<(Px, Px)>>,
    pub(crate) cache: RefCell<Vec<(Space, Rc<Fragment>)>>,
    pub(crate) adopted: bool,
}

/// What an element has become.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    None,
    Box(BoxId),
    /// An inline box by the box with the content and the index there.
    Inline(BoxId, u32),
    /// Only its children have boxes.
    Contents,
    /// The same for an inline element with nothing but blocks inside.
    Around,
}

pub struct Tree {
    pub(crate) nodes: Vec<Option<Node>>,
    free: Vec<BoxId>,
    places: Vec<Place>,
    /// Texts with counters and quotes.
    pub(crate) generated: Generated,
    has_language: bool,
}

/// Deeper boxes are left out, as layout calls itself for each level.
const MAX_DEPTH: u16 = 300;

impl Default for Tree {
    fn default() -> Tree {
        let mut boxes = Boxes::clone(&Style::initial().boxes);
        boxes.display = Display::Block;
        let style = Style { boxes: Rc::new(boxes), ..Style::initial() };
        let view = Node::plain(tb_dom::Document::ROOT, Part::Anonymous, Kind::Block, Rc::new(style), names::EMPTY);
        Tree {
            nodes: vec![Some(view)],
            free: Vec::new(),
            places: Vec::new(),
            generated: Generated::default(),
            has_language: false,
        }
    }
}

impl Node {
    pub(crate) fn plain(node: NodeId, part: Part, kind: Kind, style: Rc<Style>, language: Atom) -> Node {
        Node {
            node,
            part,
            kind,
            style,
            language,
            parent: None,
            children: Vec::new(),
            inline: None,
            marker: None,
            symbol: None,
            image: None,
            depth: 0,
            within: Vec::new(),
            placed: None,
            sizes: Cell::new(None),
            cache: RefCell::default(),
            adopted: false,
        }
    }
    pub fn is_out_of_flow(&self) -> bool {
        matches!(self.style.boxes.position, Position::Absolute | Position::Fixed)
    }
    pub fn is_positioned(&self) -> bool {
        self.style.boxes.position != Position::Static
    }
}

fn has_pseudo(styler: &Styler, node: NodeId) -> bool {
    styler.generated(node, Pseudo::Before).is_some() || styler.generated(node, Pseudo::After).is_some()
}

fn kind_of(display: Display) -> Kind {
    match display {
        d if d.is_flex() => Kind::Flex,
        d if d.is_grid() => Kind::Grid,
        d if d.is_table() => Kind::Table,
        Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup => Kind::RowGroup,
        Display::TableRow => Kind::Row,
        Display::TableCell => Kind::Cell,
        Display::TableCaption => Kind::Caption,
        Display::TableColumnGroup => Kind::ColumnGroup,
        Display::TableColumn => Kind::Column,
        _ => Kind::Block,
    }
}

/// A style for a box without an element: inherited values and nothing else.
pub(crate) fn anonymous(parent: &Style, display: Display) -> Rc<Style> {
    thread_local! {
        static BOXES: RefCell<Vec<(Display, Rc<Boxes>)>> = const { RefCell::new(Vec::new()) };
    }
    let boxes = BOXES.with_borrow_mut(|l| match l.iter().find(|b| b.0 == display) {
        Some(b) => b.1.clone(),
        None => {
            let mut b = Boxes::clone(&Style::initial().boxes);
            b.display = display;
            l.push((display, Rc::new(b)));
            l[l.len() - 1].1.clone()
        }
    });
    Rc::new(Style { boxes, ..parent.inherited() })
}

impl Tree {
    pub fn get(&self, id: BoxId) -> &Node {
        self.nodes[id.index()].as_ref().expect("box exists")
    }
    pub(crate) fn get_mut(&mut self, id: BoxId) -> &mut Node {
        self.nodes[id.index()].as_mut().expect("box exists")
    }
    pub fn exists(&self, id: BoxId) -> bool {
        self.nodes.get(id.index()).is_some_and(|n| n.is_some())
    }
    /// All boxes in no particular order.
    pub fn all(&self) -> impl Iterator<Item = BoxId> + '_ {
        (0..self.nodes.len() as u32).map(BoxId).filter(|b| self.exists(*b))
    }
    pub fn place(&self, node: NodeId) -> Place {
        self.places.get(node.index()).copied().unwrap_or(Place::None)
    }

    fn add(&mut self, node: Node) -> BoxId {
        match self.free.pop() {
            Some(id) => {
                self.nodes[id.index()] = Some(node);
                id
            }
            None => {
                self.nodes.push(Some(node));
                BoxId(self.nodes.len() as u32 - 1)
            }
        }
    }

    /// All boxes directly below, wherever they are.
    pub fn below(&self, id: BoxId) -> impl Iterator<Item = BoxId> + '_ {
        let n = self.get(id);
        let items = n.inline.iter().flat_map(|i| &i.items).filter_map(|i| match i.kind {
            ItemKind::Atomic(b) | ItemKind::Out(b) => Some(b),
            _ => None,
        });
        n.children.iter().copied().chain(n.marker).chain(items)
    }

    /// Looks for boxes that are not where they say they are; for tests.
    pub fn check(&self) -> Result<(), String> {
        let mut seen = vec![false; self.nodes.len()];
        let mut stack = vec![BoxId::VIEW];
        while let Some(id) = stack.pop() {
            if std::mem::replace(&mut seen[id.index()], true) {
                return Err(format!("{id:?} is in several places"));
            }
            for c in self.below(id) {
                let Some(n) = self.nodes.get(c.index()).and_then(|n| n.as_ref()) else {
                    return Err(format!("{c:?} in {id:?} does not exist"));
                };
                if n.parent != Some(id) {
                    return Err(format!("{c:?} is in {id:?} but says {:?}", n.parent));
                }
                stack.push(c);
            }
        }
        match self.nodes.iter().enumerate().find(|(i, n)| n.is_some() && !seen[*i]) {
            Some((i, _)) => Err(format!("box {i} is not in the tree")),
            None => Ok(()),
        }
    }

    /// Forgets what has been computed for a box and those around it.
    pub fn invalidate(&mut self, id: BoxId) {
        let mut at = Some(id);
        while let Some(i) = at {
            let n = self.get(i);
            n.sizes.set(None);
            n.cache.borrow_mut().clear();
            at = n.parent;
        }
    }

    fn set_place(&mut self, node: NodeId, place: Place) {
        if self.places.len() <= node.index() {
            self.places.resize(node.index() + 1, Place::None);
        }
        self.places[node.index()] = place;
    }

    fn remove(&mut self, id: BoxId) {
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            if !self.exists(id) {
                continue;
            }
            stack.extend(self.below(id).filter(|b| self.exists(*b) && self.get(*b).parent == Some(id)));
            let Some(n) = self.nodes[id.index()].take() else { continue };
            self.free.push(id);
            if n.part == Part::Element && self.place(n.node) == Place::Box(id) {
                self.set_place(n.node, Place::None);
            }
            self.forget_inline(id, n.inline.as_deref());
        }
    }

    fn forget_inline(&mut self, id: BoxId, inline: Option<&Inline>) {
        for b in inline.iter().flat_map(|i| &i.boxes) {
            if let Place::Inline(owner, _) = self.place(b.node)
                && owner == id
            {
                self.set_place(b.node, Place::None);
            }
        }
    }

    /// The box whose content an element is part of: not one that is only there for the
    /// structure.
    fn container(&self, mut id: BoxId) -> BoxId {
        while self.get(id).part == Part::Anonymous
            && let Some(p) = self.get(id).parent
        {
            id = p;
        }
        id
    }

    fn owner(&self, doc: &Document, node: NodeId) -> Option<BoxId> {
        let mut at = Some(node);
        while let Some(n) = at {
            match self.place(n) {
                Place::Box(b) => return Some(self.container(b)),
                Place::Inline(b, _) => return Some(self.container(b)),
                Place::Contents | Place::Around => at = doc.parent(n),
                Place::None if n == Document::ROOT => return Some(BoxId::VIEW),
                // Nothing in there is displayed.
                Place::None => return None,
            }
        }
        None
    }

    /// Takes over changes of the document and of styles.
    pub fn update(
        &mut self,
        doc: &Document,
        styler: &Styler,
        fonts: &Fonts,
        host: &dyn Host,
        changes: &[Change],
        damage: &[(NodeId, Damage)],
    ) {
        let mut again: Vec<BoxId> = Vec::new();
        let mut structure = false;
        let mark = |tree: &Tree, again: &mut Vec<BoxId>, node: Option<NodeId>| {
            if let Some(b) = node.and_then(|n| tree.owner(doc, n)) {
                again.push(b);
            }
        };
        for c in changes {
            match c {
                Change::Text { node, .. } => mark(self, &mut again, doc.parent(*node)),
                Change::Inserted { parent, .. } | Change::Removed { parent, .. } => {
                    structure = true;
                    mark(self, &mut again, Some(*parent));
                }
                Change::Attribute { node, name, .. } => match *name {
                    names::LANG => {
                        self.has_language = true;
                        mark(self, &mut again, doc.parent(*node));
                        if let Place::Box(b) = self.place(*node) {
                            // The text in there gets another language.
                            self.remove(b);
                        }
                    }
                    names::OPEN => mark(self, &mut again, Some(*node)),
                    names::VALUE | names::START | names::REVERSED => structure = true,
                    names::COLSPAN | names::ROWSPAN | names::SPAN => {
                        if let Place::Box(b) = self.place(*node) {
                            self.invalidate(b);
                        }
                    }
                    _ => {}
                },
                Change::State { .. } => {}
            }
        }
        if self.places.is_empty() {
            self.has_language = doc.descendants(Document::ROOT).any(|n| doc.has_attribute(n, names::LANG));
            again.push(BoxId::VIEW);
        }
        // Boxes that change their kind have to be made again.
        for &(node, d) in damage {
            let Some(style) = styler.style(node) else {
                structure = true;
                if !matches!(self.place(node), Place::None) {
                    mark(self, &mut again, doc.parent(node));
                }
                continue;
            };
            match (self.place(node), d) {
                (_, Damage::Boxes) => {
                    structure = true;
                    mark(self, &mut again, doc.parent(node));
                    if let Place::Box(b) = self.place(node) {
                        let replaced = matches!(host.inner(doc, node), Inner::Replaced);
                        let n = self.get_mut(b);
                        n.kind = if replaced { Kind::Replaced } else { kind_of(style.boxes.display) };
                        n.style = style.clone();
                        again.push(b);
                    }
                }
                (Place::Box(b), d) => {
                    let old = std::mem::replace(&mut self.get_mut(b).style, style.clone());
                    self.restyle_anonymous(b);
                    // Pseudo-elements have copies of their styles.
                    let mut anew = has_pseudo(styler, node) || style.boxes.display == Display::ListItem;
                    if d == Damage::Layout {
                        self.invalidate(b);
                        anew |= !Rc::ptr_eq(&old.font, &style.font) && old.font != style.font;
                        anew |= !Rc::ptr_eq(&old.text, &style.text) && old.text != style.text;
                    }
                    if anew {
                        again.push(b);
                    }
                }
                (Place::Inline(b, _), Damage::Layout) => again.push(self.container(b)),
                (Place::Inline(b, _), _) => {
                    // The element may be in several parts if there are blocks in it.
                    let c = self.container(b);
                    let all: Vec<BoxId> = std::iter::once(b).chain(self.get(c).children.iter().copied()).collect();
                    for b in all {
                        for i in self.get_mut(b).inline.iter_mut().flat_map(|i| &mut i.boxes) {
                            if i.node == node && i.part == Part::Element {
                                i.style = style.clone();
                            }
                        }
                    }
                    if has_pseudo(styler, node) {
                        again.push(c);
                    }
                }
                (Place::Contents | Place::Around, _) => mark(self, &mut again, Some(node)),
                (Place::None, _) => {}
            }
        }
        // From the outside to the inside, so that no box ever gets into one that it contains.
        again.sort_unstable();
        again.dedup();
        again.sort_by_cached_key(|b| doc.ancestors(self.get(*b).node).count());
        let mut maker = Maker { tree: self, doc, styler, fonts, host };
        for id in again {
            maker.rebuild_known(id);
        }
        if structure && self.generated.is_used() {
            let changed = self.generated.compute(doc, styler);
            let mut owners: Vec<BoxId> = Vec::new();
            for n in changed {
                match self.place(n) {
                    Place::Box(b) => owners.push(self.container(b)),
                    _ => owners.extend(self.owner(doc, n)),
                }
            }
            owners.sort_unstable();
            owners.dedup();
            let mut maker = Maker { tree: self, doc, styler, fonts, host };
            for id in owners {
                maker.rebuild_known(id);
            }
        }
    }

    /// Shapes all text again, such as after a font was loaded.
    pub fn renew(&mut self, doc: &Document, styler: &Styler, fonts: &Fonts, host: &dyn Host) {
        let all: Vec<BoxId> = (0..self.nodes.len() as u32).map(BoxId).filter(|b| self.exists(*b)).collect();
        for id in all {
            if self.exists(id) {
                let n = self.get(id);
                n.sizes.set(None);
                n.cache.borrow_mut().clear();
                if n.part != Part::Anonymous || id == BoxId::VIEW {
                    Maker { tree: self, doc, styler, fonts, host }.rebuild(id);
                }
            }
        }
    }

    /// Hands inherited values on to boxes that have no element.
    fn restyle_anonymous(&mut self, id: BoxId) {
        let children: Vec<BoxId> = self.below(id).filter(|c| self.get(*c).part == Part::Anonymous).collect();
        for c in children {
            let style = anonymous(&self.get(id).style, self.get(c).style.boxes.display);
            self.get_mut(c).style = style;
            self.restyle_anonymous(c);
        }
    }
}

// ---- making boxes ------------------------------------------------------------------------

struct Maker<'a> {
    tree: &'a mut Tree,
    doc: &'a Document,
    styler: &'a Styler,
    fonts: &'a Fonts,
    host: &'a dyn Host,
}

/// The children of a box while they are collected.
struct Flow<'a> {
    owner: BoxId,
    line: Builder<'a>,
    blocks: Vec<BoxId>,
    /// Text directly in a flex box or grid becomes an item.
    items: bool,
    language: Atom,
    depth: u16,
}

impl<'a> Maker<'a> {
    /// Does `rebuild` for a box found earlier. It can be another one by now: those that are there
    /// for structure only are made by others, and elements may have moved out of theirs.
    fn rebuild_known(&mut self, id: BoxId) {
        if !self.tree.exists(id) {
            return;
        }
        let n = self.tree.get(id);
        let is_current = match n.part {
            Part::Anonymous => id == BoxId::VIEW,
            Part::Element => self.tree.place(n.node) == Place::Box(id),
            _ => true,
        };
        if is_current {
            self.rebuild(id);
        }
    }

    /// Makes the children of a box again and keeps those that are still right.
    fn rebuild(&mut self, id: BoxId) {
        // Boxes that were moved somewhere else already are no longer meant.
        let mut old: Vec<BoxId> = Vec::new();
        let mut stack: Vec<(BoxId, BoxId)> = self.tree.below(id).map(|b| (b, id)).collect();
        while let Some((b, parent)) = stack.pop() {
            if !self.tree.exists(b) || self.tree.get(b).parent != Some(parent) {
                continue;
            }
            if self.tree.get(b).part != Part::Element {
                stack.extend(self.tree.below(b).map(|c| (c, b)));
            }
            self.tree.get_mut(b).adopted = false;
            old.push(b);
        }
        let n = self.tree.get_mut(id);
        n.children.clear();
        n.marker = None;
        let inline = n.inline.take();
        self.tree.forget_inline(id, inline.as_deref());
        // Boxes for structure only are always made again; what is in them can stay.
        let (gone, kept): (Vec<BoxId>, Vec<BoxId>) =
            old.into_iter().partition(|b| self.tree.get(*b).part != Part::Element);
        for b in gone {
            let n = self.tree.get_mut(b);
            let inline = n.inline.take();
            self.tree.forget_inline(b, inline.as_deref());
            self.tree.nodes[b.index()] = None;
            self.tree.free.push(b);
        }
        self.fill(id);
        for b in kept {
            if self.tree.exists(b) && !self.tree.get(b).adopted && self.tree.get(b).part == Part::Element {
                self.tree.remove(b);
            }
        }
        self.tree.invalidate(id);
    }

    fn language(&self, node: NodeId, parent: Atom) -> Atom {
        if !self.tree.has_language {
            return parent;
        }
        self.doc.attribute(node, names::LANG).map_or(parent, |l| Atom::new(&l.to_ascii_lowercase()))
    }

    /// Collects the children of a box.
    fn fill(&mut self, id: BoxId) {
        let n = self.tree.get(id);
        let (node, part, kind, style) = (n.node, n.part, n.kind, n.style.clone());
        let mut flow = Flow {
            owner: id,
            line: Builder::new(self.fonts),
            blocks: Vec::new(),
            items: matches!(kind, Kind::Flex | Kind::Grid),
            language: n.language,
            depth: n.depth,
        };
        if kind == Kind::Replaced || n.depth >= MAX_DEPTH || n.symbol.is_some() {
            return;
        }
        match part {
            Part::Element if style.boxes.content_visibility == ContentVisibility::Hidden => {}
            Part::Element => match self.host.inner(self.doc, node) {
                Inner::Text(t) => flow.line.text(None, &t, &style),
                Inner::Replaced => {}
                Inner::Children => {
                    self.marker(&mut flow, id, node, &style);
                    self.children(&mut flow, node, &style);
                }
            },
            Part::Before | Part::After | Part::Marker => self.generated(&mut flow, node, part, &style),
            Part::Anonymous if id == BoxId::VIEW => {
                if let Some(e) = self.doc.document_element() {
                    self.element(&mut flow, e);
                }
            }
            Part::Anonymous | Part::Image(_) => {}
        }
        self.end(flow, kind);
    }

    /// Turns what has been collected into the content of the box.
    fn end(&mut self, mut flow: Flow, kind: Kind) {
        let id = flow.owner;
        let only_lines = flow.blocks.is_empty() && !flow.items;
        let structural = matches!(kind, Kind::Table | Kind::RowGroup | Kind::Row | Kind::ColumnGroup | Kind::Column);
        if only_lines && !structural {
            if !flow.line.inline.items.is_empty() {
                let inline = flow.line.finish();
                self.put_inline(id, inline);
            }
            return;
        }
        self.wrap_line(&mut flow, true);
        let mut blocks = std::mem::take(&mut flow.blocks);
        blocks = self.fix_tables(id, blocks, kind);
        for b in &blocks {
            self.tree.get_mut(*b).parent = Some(id);
        }
        self.tree.get_mut(id).children = blocks;
    }

    fn put_inline(&mut self, id: BoxId, inline: Inline) {
        for (i, b) in inline.boxes.iter().enumerate() {
            if b.part == Part::Element && (!b.continued || self.tree.place(b.node) == Place::Around) {
                self.tree.set_place(b.node, Place::Inline(id, i as u32));
            }
        }
        for i in &inline.items {
            if let ItemKind::Atomic(b) | ItemKind::Out(b) = i.kind {
                self.tree.get_mut(b).parent = Some(id);
            }
        }
        self.tree.get_mut(id).inline = Some(Box::new(inline));
    }

    /// Puts lines between blocks in a box of their own.
    fn wrap_line(&mut self, flow: &mut Flow, last: bool) {
        if flow.line.inline.items.is_empty() {
            return;
        }
        if !flow.line.visible {
            // Nothing to see, but there can be boxes that are out of the flow.
            let out = flow.line.inline.items.iter().filter_map(|i| match i.kind {
                ItemKind::Out(b) => Some(b),
                _ => None,
            });
            let out: Vec<BoxId> = out.collect();
            let inside = flow.line.inline.boxes.iter().any(|b| b.style.boxes.position != Position::Static);
            if out.is_empty() || !inside {
                flow.blocks.extend(out);
                for i in 0..flow.line.inline.boxes.len() {
                    let b = &flow.line.inline.boxes[i];
                    // Empty elements have no place, unless there is more of them after this.
                    if b.part == Part::Element && !b.continued {
                        let node = b.node;
                        self.tree.set_place(node, Place::Around);
                    }
                }
                if last {
                    flow.line.inline = Inline::default();
                } else {
                    flow.line.finish();
                }
                return;
            }
        }
        let inline = flow.line.finish();
        let id = self.wrapper(flow.owner, Display::Block, Vec::new());
        self.put_inline(id, inline);
        flow.blocks.push(id);
    }

    fn wrapper(&mut self, parent: BoxId, display: Display, children: Vec<BoxId>) -> BoxId {
        let p = self.tree.get(parent);
        let style = anonymous(&p.style, display);
        let mut n = Node::plain(p.node, Part::Anonymous, kind_of(display), style, p.language);
        n.depth = p.depth + 1;
        n.parent = Some(parent);
        n.children = children;
        let below = n.children.clone();
        let id = self.tree.add(n);
        for b in below {
            self.tree.get_mut(b).parent = Some(id);
        }
        id
    }

    /// Adds the boxes that tables need around stray content.
    fn fix_tables(&mut self, owner: BoxId, list: Vec<BoxId>, kind: Kind) -> Vec<BoxId> {
        use Kind::*;
        let fits = |k: Kind| match kind {
            Table => matches!(k, RowGroup | Caption | ColumnGroup | Column),
            RowGroup => k == Row,
            Row => k == Cell,
            ColumnGroup => k == Column,
            Kind::Column => false,
            _ => !matches!(k, RowGroup | Row | Cell | ColumnGroup | Column | Caption),
        };
        if list.iter().all(|b| fits(self.tree.get(*b).kind) || self.tree.get(*b).is_out_of_flow()) {
            return list;
        }
        let mut out = Vec::new();
        let mut run: Vec<BoxId> = Vec::new();
        let list_len = list.len();
        for (i, b) in list.into_iter().enumerate() {
            let n = self.tree.get(b);
            let ok = fits(n.kind) || n.is_out_of_flow() && run.is_empty();
            if !ok {
                run.push(b);
            }
            if (ok || i + 1 == list_len) && !run.is_empty() {
                let inside = std::mem::take(&mut run);
                let display = match kind {
                    Table => Display::TableRowGroup,
                    RowGroup => Display::TableRow,
                    Row => Display::TableCell,
                    ColumnGroup | Kind::Column => {
                        for b in inside {
                            self.tree.remove(b);
                        }
                        continue;
                    }
                    _ => Display::Table,
                };
                let id = self.wrapper(owner, display, Vec::new());
                let inside = self.fix_tables(id, inside, kind_of(display));
                for b in &inside {
                    self.tree.get_mut(*b).parent = Some(id);
                }
                self.tree.get_mut(id).children = inside;
                out.push(id);
            }
            if ok {
                out.push(b);
            }
        }
        out
    }

    fn children(&mut self, flow: &mut Flow, node: NodeId, style: &Rc<Style>) {
        if let Some(s) = self.styler.generated(node, Pseudo::Before).cloned() {
            self.pseudo(flow, node, Part::Before, &s);
        }
        let doc = self.doc;
        // Only the summary of details that are closed.
        let closed = doc.is_element(node, names::DETAILS) && !doc.has_attribute(node, names::OPEN);
        let summary = doc.element_children(node).find(|c| closed && doc.is_element(*c, names::SUMMARY));
        for c in doc.children(node).filter(|c| !closed || Some(*c) == summary) {
            match &doc.node(c).data {
                Data::Text(t) => flow.line.text(Some(c), t, style),
                Data::Element(_) => self.element(flow, c),
                _ => {}
            }
        }
        if let Some(s) = self.styler.generated(node, Pseudo::After).cloned() {
            self.pseudo(flow, node, Part::After, &s);
        }
    }

    fn element(&mut self, flow: &mut Flow, node: NodeId) {
        let Some(style) = self.styler.style(node).cloned() else {
            self.tree.set_place(node, Place::None);
            return;
        };
        let e = self.doc.element(node);
        let name = e.map_or(names::EMPTY, |e| e.name);
        let is_html = e.is_some_and(|e| e.namespace == Namespace::Html);
        let display = style.boxes.display;
        if display == Display::None {
            self.tree.set_place(node, Place::None);
            return;
        }
        if display == Display::Contents {
            let outer = flow.language;
            flow.language = self.language(node, outer);
            self.tree.set_place(node, Place::Contents);
            self.children(flow, node, &style);
            flow.language = outer;
            return;
        }
        if is_html && name == names::BR {
            flow.line.newline(Some(node));
            self.tree.set_place(node, Place::Contents);
            return;
        }
        if is_html && name == names::WBR {
            flow.line.text(None, "\u{200b}", &style);
            self.tree.set_place(node, Place::Contents);
            return;
        }
        let out = matches!(style.boxes.position, Position::Absolute | Position::Fixed);
        if display == Display::Inline && !out && !matches!(self.host.inner(self.doc, node), Inner::Replaced) {
            let outer = flow.language;
            flow.language = self.language(node, outer);
            if flow.depth >= MAX_DEPTH {
                return;
            }
            flow.depth += 1;
            flow.line.open(node, Part::Element, &style, flow.language, false);
            self.children(flow, node, &style);
            flow.line.close(false);
            flow.depth -= 1;
            flow.language = outer;
            return;
        }
        let id = match self.tree.place(node) {
            Place::Box(b) if self.tree.exists(b) => {
                let depth = self.tree.get(flow.owner).depth + 1;
                let n = self.tree.get_mut(b);
                n.depth = depth;
                n.style = style.clone();
                b
            }
            _ => self.make(flow, node, Part::Element, &style),
        };
        self.tree.get_mut(id).adopted = true;
        self.put(flow, id, &style);
    }

    fn make(&mut self, flow: &Flow, node: NodeId, part: Part, style: &Rc<Style>) -> BoxId {
        let replaced = part == Part::Element && matches!(self.host.inner(self.doc, node), Inner::Replaced);
        let kind = if replaced { Kind::Replaced } else { kind_of(style.boxes.display) };
        let language = if part == Part::Element { self.language(node, flow.language) } else { flow.language };
        let mut n = Node::plain(node, part, kind, style.clone(), language);
        n.depth = self.tree.get(flow.owner).depth.max(flow.depth) + 1;
        n.parent = Some(flow.owner);
        let id = self.tree.add(n);
        if part == Part::Element {
            self.tree.set_place(node, Place::Box(id));
        }
        self.fill(id);
        id
    }

    /// Adds a box where it belongs.
    fn put(&mut self, flow: &mut Flow, id: BoxId, style: &Style) {
        if matches!(style.boxes.position, Position::Absolute | Position::Fixed) {
            if flow.items {
                self.wrap_line(flow, false);
                flow.blocks.push(id);
            } else {
                flow.line.out(id);
            }
        } else if style.boxes.display.is_inline_level() && !flow.items {
            flow.line.atomic(id);
        } else {
            let open = flow.line.open.iter().map(|b| &flow.line.inline.boxes[*b as usize].style);
            let within = open.filter(|s| s.boxes.position == Position::Relative).cloned().collect();
            self.tree.get_mut(id).within = within;
            self.wrap_line(flow, false);
            flow.blocks.push(id);
        }
    }

    fn pseudo(&mut self, flow: &mut Flow, node: NodeId, part: Part, style: &Rc<Style>) {
        let out = matches!(style.boxes.position, Position::Absolute | Position::Fixed);
        match style.boxes.display {
            Display::None => {}
            Display::Contents => self.generated(flow, node, part, style),
            Display::Inline if !out => {
                flow.line.open(node, part, style, flow.language, false);
                self.generated(flow, node, part, style);
                flow.line.close(false);
            }
            _ => {
                let id = self.make(flow, node, part, style);
                self.put(flow, id, style);
            }
        }
    }

    /// The text and images of a pseudo-element.
    fn generated(&mut self, flow: &mut Flow, node: NodeId, part: Part, style: &Rc<Style>) {
        let Content::Items(items) = &style.boxes.content else { return };
        for (i, item) in items.iter().enumerate() {
            match item {
                ContentItem::Text(t) => flow.line.text(None, t, style),
                ContentItem::Image(image) => {
                    let part = Part::Image(i as u8);
                    let mut n =
                        Node::plain(node, part, Kind::Replaced, anonymous(style, Display::InlineBlock), names::EMPTY);
                    n.image = Some(image.clone());
                    n.depth = flow.depth + 1;
                    let id = self.tree.add(n);
                    flow.line.atomic(id);
                }
                _ => {
                    let text = self.tree.generated.text(node, part, i);
                    flow.line.text(None, &text, style);
                }
            }
        }
    }

    /// The mark of an item of a list.
    fn marker(&mut self, flow: &mut Flow, id: BoxId, node: NodeId, style: &Rc<Style>) {
        if style.boxes.display != Display::ListItem {
            return;
        }
        let own = self.styler.generated(node, Pseudo::Marker).cloned();
        let mut marker = own.unwrap_or_else(|| Rc::new(style.inherited()));
        if marker.boxes.content == Content::None {
            return;
        }
        let inside = style.text.list_position == ListPosition::Inside;
        let mut boxes = Boxes::clone(&marker.boxes);
        boxes.display = if inside { Display::Inline } else { Display::InlineBlock };
        let s = Rc::make_mut(&mut marker);
        s.boxes = Rc::new(boxes);
        let t = Rc::make_mut(&mut s.text);
        t.collapse = tb_css::types::WhiteSpaceCollapse::Preserve;
        t.wrap = tb_css::types::WrapMode::Nowrap;
        t.case = tb_css::types::TextCase::None;
        t.indent = tb_css::length::Length::ZERO;
        let mut symbol = None;
        let mut text = String::new();
        let mut image = None;
        if marker.boxes.content == Content::Normal {
            if style.text.list_image != Image::None {
                image = Some(style.text.list_image.clone());
            } else {
                match &style.text.list_type {
                    ListStyle::Text(t) => text = t.to_string(),
                    ListStyle::Counter(CounterStyle::None) => return,
                    ListStyle::Counter(c) => match c {
                        CounterStyle::Disc => symbol = Some(Symbol::Disc),
                        CounterStyle::Circle => symbol = Some(Symbol::Circle),
                        CounterStyle::Square => symbol = Some(Symbol::Square),
                        CounterStyle::DisclosureOpen => symbol = Some(Symbol::Triangle(true)),
                        CounterStyle::DisclosureClosed => symbol = Some(Symbol::Triangle(false)),
                        _ => text = self.tree.generated.text(node, Part::Marker, 0),
                    },
                }
            }
        }
        let single = symbol.is_some() || image.is_some();
        let mut n = Node::plain(
            node,
            Part::Marker,
            if single { Kind::Replaced } else { Kind::Block },
            marker.clone(),
            flow.language,
        );
        n.depth = flow.depth + 1;
        n.parent = Some(id);
        n.symbol = symbol;
        n.image = image;
        if inside && !single {
            flow.line.open(node, Part::Marker, &marker, flow.language, false);
            if marker.boxes.content == Content::Normal {
                flow.line.text(None, &text, &marker);
            } else {
                self.generated(flow, node, Part::Marker, &marker);
            }
            flow.line.close(false);
            return;
        }
        let m = self.tree.add(n);
        if !single {
            let mut inner = Flow {
                owner: m,
                line: Builder::new(self.fonts),
                blocks: Vec::new(),
                items: false,
                language: flow.language,
                depth: flow.depth + 1,
            };
            if marker.boxes.content == Content::Normal {
                inner.line.text(None, &text, &marker);
            } else {
                self.generated(&mut inner, node, Part::Marker, &marker);
            }
            self.end(inner, Kind::Block);
        }
        if inside {
            flow.line.atomic(m);
        } else {
            self.tree.get_mut(id).marker = Some(m);
        }
    }
}
