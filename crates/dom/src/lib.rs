//! Documents: a tree of elements and text, and the HTML parser that builds it.
//!
//! Nodes live in one list and refer to each other by number, which needs neither
//! reference counting nor unsafe code. The document keeps a log of what changes, so
//! that styles and layout can be updated where needed.

mod atom;
pub mod html;
mod serialize;

pub use atom::{Atom, names};
pub use html::Diagnostic;
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::rc::Rc;

/// The number of a node in its document.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(NonZeroU32);

impl NodeId {
    pub fn index(self) -> usize {
        self.0.get() as usize - 1
    }
    pub fn from_index(i: usize) -> NodeId {
        NodeId(NonZeroU32::new(i as u32 + 1).expect("fewer nodes than that"))
    }
}

impl std::fmt::Debug for NodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "#{}", self.index())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Namespace {
    Html,
    Svg,
    MathMl,
}

impl Namespace {
    pub fn uri(self) -> &'static str {
        match self {
            Namespace::Html => "http://www.w3.org/1999/xhtml",
            Namespace::Svg => "http://www.w3.org/2000/svg",
            Namespace::MathMl => "http://www.w3.org/1998/Math/MathML",
        }
    }
    pub fn from_uri(uri: &str) -> Option<Namespace> {
        [Namespace::Html, Namespace::Svg, Namespace::MathMl].into_iter().find(|n| n.uri() == uri)
    }
}

/// Conditions of elements that selectors ask for and that are not in the markup.
pub mod state {
    pub const HOVER: u32 = 1;
    pub const ACTIVE: u32 = 1 << 1;
    pub const FOCUS: u32 = 1 << 2;
    pub const FOCUS_VISIBLE: u32 = 1 << 3;
    pub const FOCUS_WITHIN: u32 = 1 << 4;
    pub const CHECKED: u32 = 1 << 5;
    pub const INDETERMINATE: u32 = 1 << 6;
    pub const PLACEHOLDER_SHOWN: u32 = 1 << 7;
    pub const INVALID: u32 = 1 << 8;
    /// Invalid after the user had a chance to fill in the field.
    pub const USER_INVALID: u32 = 1 << 9;
    pub const TARGET: u32 = 1 << 10;
    pub const MODAL: u32 = 1 << 11;
    pub const POPOVER_OPEN: u32 = 1 << 12;
    /// Can hold a value, so that `:valid` and `:invalid` apply.
    pub const VALIDATES: u32 = 1 << 13;
    pub const FULLSCREEN: u32 = 1 << 14;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attribute {
    pub name: Atom,
    pub value: Rc<str>,
}

#[derive(Clone, Debug)]
pub struct Element {
    pub name: Atom,
    pub namespace: Namespace,
    pub attributes: Vec<Attribute>,
    pub classes: Vec<Atom>,
    /// Bits of [`state`].
    pub state: u32,
    /// What a `template` holds.
    pub content: Option<NodeId>,
}

impl Element {
    pub fn attribute(&self, name: Atom) -> Option<&Rc<str>> {
        self.attributes.iter().find(|a| a.name == name).map(|a| &a.value)
    }
    pub fn has_attribute(&self, name: Atom) -> bool {
        self.attribute(name).is_some()
    }
    pub fn id(&self) -> Option<&Rc<str>> {
        self.attribute(names::ID)
    }
    pub fn is_html(&self, name: Atom) -> bool {
        self.name == name && self.namespace == Namespace::Html
    }
}

#[derive(Clone, Debug)]
pub enum Data {
    Document,
    Doctype,
    /// A piece of a document that is not in the tree itself.
    Fragment,
    Element(Box<Element>),
    Text(String),
    Comment(String),
    /// Not in use.
    Free,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub parent: Option<NodeId>,
    pub first_child: Option<NodeId>,
    pub last_child: Option<NodeId>,
    pub previous: Option<NodeId>,
    pub next: Option<NodeId>,
    /// Whether the node is part of the document's tree.
    pub connected: bool,
    pub data: Data,
}

impl Node {
    pub fn element(&self) -> Option<&Element> {
        match &self.data {
            Data::Element(e) => Some(e),
            _ => None,
        }
    }
    pub fn text(&self) -> Option<&str> {
        match &self.data {
            Data::Text(t) => Some(t),
            _ => None,
        }
    }
}

/// Something that happened to a node of the tree.
#[derive(Clone, Debug)]
pub enum Change {
    Attribute {
        node: NodeId,
        name: Atom,
        old: Option<Rc<str>>,
    },
    State {
        node: NodeId,
        /// The bits that are different now.
        bits: u32,
    },
    Text {
        node: NodeId,
        old: Rc<str>,
    },
    Inserted {
        parent: NodeId,
        node: NodeId,
    },
    Removed {
        parent: NodeId,
        node: NodeId,
        previous: Option<NodeId>,
        next: Option<NodeId>,
    },
}

#[derive(Debug)]
pub struct Document {
    nodes: Vec<Node>,
    free: Vec<NodeId>,
    ids: HashMap<Rc<str>, Vec<NodeId>>,
    /// What happened to nodes since the log was last taken.
    changes: Vec<Change>,
    /// Goes up with every change to the tree.
    pub version: u64,
    /// Log changes to nodes outside the tree as well, for observers.
    pub log_all: bool,
    /// `details` elements that have been opened or closed, wherever they are, and whether they were
    /// open before.
    pub toggled: Vec<(NodeId, bool)>,
    /// Whether any element has ever had the attribute `lang`.
    pub has_language: bool,
    control_names: NameFilter,
}

/// Remembers roughly which names there have been.
#[derive(Debug)]
struct NameFilter([u64; 64]);

impl NameFilter {
    fn place(name: &str) -> (usize, u64) {
        let h = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
        ((h >> 58) as usize, 1 << (h >> 52 & 63))
    }
    fn add(&mut self, name: &str) {
        let (i, bit) = Self::place(name);
        self.0[i] |= bit;
    }
    fn has(&self, name: &str) -> bool {
        let (i, bit) = Self::place(name);
        self.0[i] & bit != 0
    }
}

/// Why a node cannot be put somewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeError {
    /// It would contain itself or be in a place that has no children.
    Hierarchy,
    /// The reference is not a child of the parent.
    NotFound,
}

/// Elements that belong to a form.
fn is_control(name: Atom) -> bool {
    use names::*;
    matches!(name, INPUT | SELECT | TEXTAREA | BUTTON | OUTPUT | FIELDSET | OBJECT)
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    pub const ROOT: NodeId = NodeId(NonZeroU32::MIN);

    pub fn new() -> Document {
        let mut d = Document {
            nodes: Vec::new(),
            free: Vec::new(),
            ids: HashMap::new(),
            changes: Vec::new(),
            version: 0,
            log_all: false,
            toggled: Vec::new(),
            has_language: false,
            control_names: NameFilter([0; 64]),
        };
        d.create(Data::Document);
        d.nodes[0].connected = true;
        d
    }

    /// The number of places for nodes, used or not.
    pub fn capacity(&self) -> usize {
        self.nodes.len()
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.index()]
    }
    fn node_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id.index()]
    }

    pub fn element(&self, id: NodeId) -> Option<&Element> {
        self.node(id).element()
    }
    pub fn is_element(&self, id: NodeId, name: Atom) -> bool {
        self.element(id).is_some_and(|e| e.is_html(name))
    }
    pub fn attribute(&self, id: NodeId, name: Atom) -> Option<&Rc<str>> {
        self.element(id)?.attribute(name)
    }
    pub fn has_attribute(&self, id: NodeId, name: Atom) -> bool {
        self.attribute(id, name).is_some()
    }

    // ---- making nodes ----------------------------------------------------------

    pub fn create(&mut self, data: Data) -> NodeId {
        let node = Node {
            parent: None,
            first_child: None,
            last_child: None,
            previous: None,
            next: None,
            connected: false,
            data,
        };
        match self.free.pop() {
            Some(id) => {
                self.nodes[id.index()] = node;
                id
            }
            None => {
                self.nodes.push(node);
                NodeId::from_index(self.nodes.len() - 1)
            }
        }
    }

    pub fn create_element(&mut self, name: Atom, namespace: Namespace) -> NodeId {
        let content = if name == names::TEMPLATE && namespace == Namespace::Html {
            Some(self.create(Data::Fragment))
        } else {
            None
        };
        let element = Element { name, namespace, attributes: Vec::new(), classes: Vec::new(), state: 0, content };
        self.create(Data::Element(Box::new(element)))
    }

    pub fn create_text(&mut self, text: impl Into<String>) -> NodeId {
        self.create(Data::Text(text.into()))
    }

    /// Copies a node, with what it contains if `deep`.
    pub fn clone_node(&mut self, id: NodeId, deep: bool) -> NodeId {
        let mut data = self.node(id).data.clone();
        if let Data::Element(e) = &mut data {
            e.state = 0;
            if let Some(content) = e.content {
                e.content = Some(if deep { self.clone_node(content, true) } else { self.create(Data::Fragment) });
            }
        }
        let copy = self.create(data);
        if deep {
            // Without recursion, since trees can be deep.
            let mut stack = vec![(id, copy)];
            while let Some((from, to)) = stack.pop() {
                let children: Vec<NodeId> = self.children(from).collect();
                for c in children {
                    let k = self.clone_node(c, false);
                    if let Some(content) = self.element(c).and_then(|e| e.content) {
                        let filled = self.clone_node(content, true);
                        if let Data::Element(e) = &mut self.node_mut(k).data {
                            e.content = Some(filled);
                        }
                    }
                    self.link(to, k, None);
                    stack.push((c, k));
                }
            }
        }
        copy
    }

    /// Gives back the memory of nodes that are not in the tree: `id` and all it
    /// contains. Nothing may refer to them any more. What templates hold is given back too
    /// unless `keep` says that it is in use on its own.
    pub fn release(&mut self, id: NodeId, keep: &dyn Fn(NodeId) -> bool) -> Vec<NodeId> {
        let mut all = self.subtree(id);
        let mut i = 0;
        while i < all.len() {
            if let Some(content) = self.element(all[i]).and_then(|e| e.content).filter(|c| !keep(*c)) {
                all.extend(self.subtree(content));
            }
            i += 1;
        }
        for &n in &all {
            *self.node_mut(n) = Node {
                parent: None,
                first_child: None,
                last_child: None,
                previous: None,
                next: None,
                connected: false,
                data: Data::Free,
            };
            self.free.push(n);
        }
        all
    }

    // ---- moving nodes ----------------------------------------------------------

    /// Sets the links between a node and its new neighbours.
    fn link(&mut self, parent: NodeId, node: NodeId, before: Option<NodeId>) {
        let previous = match before {
            Some(b) => self.node(b).previous,
            None => self.node(parent).last_child,
        };
        let n = self.node_mut(node);
        (n.parent, n.previous, n.next) = (Some(parent), previous, before);
        match previous {
            Some(p) => self.node_mut(p).next = Some(node),
            None => self.node_mut(parent).first_child = Some(node),
        }
        match before {
            Some(b) => self.node_mut(b).previous = Some(node),
            None => self.node_mut(parent).last_child = Some(node),
        }
    }

    /// Whether a node may be put into `parent` in front of `before`.
    pub fn check_insert(&self, parent: NodeId, node: NodeId, before: Option<NodeId>) -> Result<(), TreeError> {
        if !matches!(self.node(parent).data, Data::Document | Data::Fragment | Data::Element(_)) {
            return Err(TreeError::Hierarchy);
        }
        if matches!(self.node(node).data, Data::Document | Data::Free) || self.contains(node, parent) {
            return Err(TreeError::Hierarchy);
        }
        match before {
            Some(b) if self.node(b).parent != Some(parent) => Err(TreeError::NotFound),
            _ => Ok(()),
        }
    }

    /// Puts a node, or the children of a fragment, into `parent` in front of `before`
    /// or at the end.
    pub fn insert(&mut self, parent: NodeId, node: NodeId, before: Option<NodeId>) -> Result<(), TreeError> {
        self.check_insert(parent, node, before)?;
        // In front of itself means where it is.
        let before = if before == Some(node) { self.node(node).next } else { before };
        if matches!(self.node(node).data, Data::Fragment) {
            for c in self.children(node).collect::<Vec<_>>() {
                self.remove(c);
                self.insert_one(parent, c, before);
            }
        } else {
            self.remove(node);
            self.insert_one(parent, node, before);
        }
        Ok(())
    }

    fn insert_one(&mut self, parent: NodeId, node: NodeId, before: Option<NodeId>) {
        self.link(parent, node, before);
        self.version += 1;
        let connected = self.node(parent).connected;
        if connected {
            self.set_connected(node, true);
        }
        if connected || self.log_all {
            self.changes.push(Change::Inserted { parent, node });
        }
    }

    pub fn append(&mut self, parent: NodeId, node: NodeId) -> Result<(), TreeError> {
        self.insert(parent, node, None)
    }

    /// Takes a node out of its parent.
    pub fn remove(&mut self, node: NodeId) {
        let n = self.node(node);
        let Some(parent) = n.parent else { return };
        let (previous, next, connected) = (n.previous, n.next, n.connected);
        match previous {
            Some(p) => self.node_mut(p).next = next,
            None => self.node_mut(parent).first_child = next,
        }
        match next {
            Some(p) => self.node_mut(p).previous = previous,
            None => self.node_mut(parent).last_child = previous,
        }
        let n = self.node_mut(node);
        (n.parent, n.previous, n.next) = (None, None, None);
        self.version += 1;
        if connected {
            self.set_connected(node, false);
        }
        if connected || self.log_all {
            self.changes.push(Change::Removed { parent, node, previous, next });
        }
    }

    pub fn remove_children(&mut self, node: NodeId) {
        while let Some(c) = self.node(node).last_child {
            self.remove(c);
        }
    }

    fn set_connected(&mut self, top: NodeId, connected: bool) {
        for id in self.subtree(top) {
            let n = &mut self.nodes[id.index()];
            n.connected = connected;
            if let Data::Element(e) = &mut n.data {
                if !connected {
                    e.state &= !(state::HOVER | state::ACTIVE | state::FOCUS_WITHIN | state::FOCUS | state::TARGET);
                }
                if let Some(name) = e.id().cloned() {
                    self.note_id(name, id, connected);
                }
            }
        }
    }

    fn note_id(&mut self, name: Rc<str>, id: NodeId, present: bool) {
        if present {
            self.ids.entry(name).or_default().push(id);
        } else if let Some(list) = self.ids.get_mut(&name) {
            list.retain(|n| *n != id);
            if list.is_empty() {
                self.ids.remove(&name);
            }
        }
    }

    /// Returns false if no control of a form has ever had this as its name or `id`.
    pub fn may_name_control(&self, name: &str) -> bool {
        self.control_names.has(name)
    }

    // ---- changing nodes --------------------------------------------------------

    pub fn set_attribute(&mut self, id: NodeId, name: Atom, value: impl Into<Rc<str>>) {
        self.change_attribute(id, name, Some(value.into()));
    }
    pub fn remove_attribute(&mut self, id: NodeId, name: Atom) {
        self.change_attribute(id, name, None);
    }

    fn change_attribute(&mut self, id: NodeId, name: Atom, value: Option<Rc<str>>) {
        let n = &mut self.nodes[id.index()];
        let connected = n.connected;
        let Data::Element(e) = &mut n.data else { return };
        let old = match (e.attributes.iter().position(|a| a.name == name), &value) {
            (Some(i), Some(v)) => Some(std::mem::replace(&mut e.attributes[i].value, v.clone())),
            (Some(i), None) => Some(e.attributes.remove(i).value),
            (None, Some(v)) => {
                e.attributes.push(Attribute { name, value: v.clone() });
                None
            }
            (None, None) => return,
        };
        if name == names::OPEN && e.name == names::DETAILS && old.is_some() != value.is_some() {
            self.toggled.push((id, old.is_some()));
        }
        self.has_language |= name == names::LANG;
        if matches!(name, names::ID | names::NAME)
            && is_control(e.name)
            && let Some(v) = &value
        {
            self.control_names.add(v);
        }
        if name == names::CLASS {
            e.classes = value.as_deref().map(split_classes).unwrap_or_default();
        }
        if name == names::ID && connected {
            if let Some(old) = &old {
                self.note_id(old.clone(), id, false);
            }
            if let Some(new) = value {
                self.note_id(new, id, true);
            }
        }
        self.version += 1;
        if connected || self.log_all {
            self.changes.push(Change::Attribute { node: id, name, old });
        }
    }

    pub fn set_text(&mut self, id: NodeId, text: impl Into<String>) {
        let log = self.node(id).connected || self.log_all;
        let (Data::Text(t) | Data::Comment(t)) = &mut self.node_mut(id).data else { return };
        let old = std::mem::replace(t, text.into());
        self.version += 1;
        if log {
            self.changes.push(Change::Text { node: id, old: old.into() });
        }
    }

    /// Turns a condition of an element on or off. Returns whether it was different.
    pub fn set_state(&mut self, id: NodeId, bits: u32, on: bool) -> bool {
        let n = &mut self.nodes[id.index()];
        let connected = n.connected;
        let Data::Element(e) = &mut n.data else { return false };
        let new = if on { e.state | bits } else { e.state & !bits };
        let changed = new ^ e.state;
        e.state = new;
        if changed != 0 && connected {
            self.changes.push(Change::State { node: id, bits: changed });
        }
        changed != 0
    }

    pub fn has_state(&self, id: NodeId, bits: u32) -> bool {
        self.element(id).is_some_and(|e| e.state & bits != 0)
    }

    /// Takes the log of changes.
    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    // ---- looking around --------------------------------------------------------

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).parent
    }
    pub fn parent_element(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).parent.filter(|p| self.element(*p).is_some())
    }

    pub fn children(&self, id: NodeId) -> impl DoubleEndedIterator<Item = NodeId> + '_ {
        Children { doc: self, first: self.node(id).first_child, last: self.node(id).last_child }
    }
    pub fn element_children(&self, id: NodeId) -> impl DoubleEndedIterator<Item = NodeId> + '_ {
        self.children(id).filter(|c| self.element(*c).is_some())
    }

    pub fn next_element(&self, id: NodeId) -> Option<NodeId> {
        std::iter::successors(self.node(id).next, |n| self.node(*n).next).find(|n| self.element(*n).is_some())
    }
    pub fn previous_element(&self, id: NodeId) -> Option<NodeId> {
        std::iter::successors(self.node(id).previous, |n| self.node(*n).previous).find(|n| self.element(*n).is_some())
    }

    /// The node after `id` in the order of the document, within `top`.
    pub fn next_in(&self, top: NodeId, id: NodeId) -> Option<NodeId> {
        self.node(id).first_child.or_else(|| self.next_skipping(top, id))
    }
    /// The same without the children of `id`.
    pub fn next_skipping(&self, top: NodeId, id: NodeId) -> Option<NodeId> {
        let mut at = id;
        loop {
            if at == top {
                return None;
            }
            if let Some(n) = self.node(at).next {
                return Some(n);
            }
            at = self.node(at).parent?;
        }
    }

    /// The node and all it contains, in the order of the document.
    pub fn subtree(&self, id: NodeId) -> Vec<NodeId> {
        std::iter::successors(Some(id), |n| self.next_in(id, *n)).collect()
    }
    /// All nodes within a node.
    pub fn descendants(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.node(id).first_child, move |n| self.next_in(id, *n))
    }

    pub fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.node(id).parent, |n| self.node(*n).parent)
    }

    /// Whether `inner` is `outer` or within it.
    pub fn contains(&self, outer: NodeId, inner: NodeId) -> bool {
        inner == outer || self.node(outer).first_child.is_some() && self.ancestors(inner).any(|a| a == outer)
    }

    /// The topmost node above a node.
    pub fn root_of(&self, id: NodeId) -> NodeId {
        self.ancestors(id).last().unwrap_or(id)
    }

    /// The order of two nodes of one tree.
    pub fn compare(&self, a: NodeId, b: NodeId) -> std::cmp::Ordering {
        use std::cmp::Ordering::*;
        if a == b {
            return Equal;
        }
        let path = |n: NodeId| {
            let mut v: Vec<NodeId> = std::iter::once(n).chain(self.ancestors(n)).collect();
            v.reverse();
            v
        };
        let (pa, pb) = (path(a), path(b));
        let same = pa.iter().zip(&pb).take_while(|(x, y)| x == y).count();
        match (pa.get(same), pb.get(same)) {
            (None, _) => Less,
            (_, None) => Greater,
            (Some(x), Some(y)) => {
                let after = std::iter::successors(self.node(*x).next, |n| self.node(*n).next).any(|n| n == *y);
                if after { Less } else { Greater }
            }
        }
    }

    pub fn by_id(&self, id: &str) -> Option<NodeId> {
        let list = self.ids.get(id)?;
        list.iter()
            .copied()
            .min_by(|a, b| if list.len() > 1 { self.compare(*a, *b) } else { std::cmp::Ordering::Equal })
    }

    pub fn document_element(&self) -> Option<NodeId> {
        self.element_children(Self::ROOT).next()
    }
    fn part(&self, name: Atom) -> Option<NodeId> {
        self.children(self.document_element()?).find(|c| self.is_element(*c, name))
    }
    pub fn head(&self) -> Option<NodeId> {
        self.part(names::HEAD)
    }
    pub fn body(&self) -> Option<NodeId> {
        self.part(names::BODY)
    }

    /// The text of a node and everything in it.
    pub fn text_content(&self, id: NodeId) -> String {
        match &self.node(id).data {
            Data::Text(t) | Data::Comment(t) => t.clone(),
            _ => self.descendants(id).filter_map(|n| self.node(n).text()).collect(),
        }
    }

    /// Joins neighbouring text nodes and removes empty ones.
    pub fn normalize(&mut self, top: NodeId) {
        let mut at = self.node(top).first_child;
        while let Some(id) = at {
            let mut next = self.next_in(top, id);
            if let Some(text) = self.node(id).text() {
                let mut joined = text.to_string();
                let mut others = Vec::new();
                let mut n = self.node(id).next;
                while let Some(o) = n
                    && let Some(t) = self.node(o).text()
                {
                    joined.push_str(t);
                    others.push(o);
                    n = self.node(o).next;
                }
                if joined.is_empty() {
                    next = self.next_skipping(top, others.last().copied().unwrap_or(id));
                    self.remove(id);
                } else if !others.is_empty() {
                    self.set_text(id, joined);
                }
                for o in &others {
                    self.remove(*o);
                }
                if !others.is_empty() && self.node(id).parent.is_some() {
                    next = self.next_skipping(top, id);
                }
            }
            at = next;
        }
    }

    /// The language of a node by the closest `lang` attribute.
    pub fn language(&self, id: NodeId) -> Option<&Rc<str>> {
        std::iter::once(id).chain(self.ancestors(id)).find_map(|n| self.attribute(n, names::LANG))
    }
}

struct Children<'a> {
    doc: &'a Document,
    first: Option<NodeId>,
    last: Option<NodeId>,
}

impl Iterator for Children<'_> {
    type Item = NodeId;
    fn next(&mut self) -> Option<NodeId> {
        let n = self.first?;
        self.first = if self.last == Some(n) { None } else { self.doc.node(n).next };
        Some(n)
    }
}

impl DoubleEndedIterator for Children<'_> {
    fn next_back(&mut self) -> Option<NodeId> {
        self.first?;
        let n = self.last?;
        if self.first == Some(n) {
            self.first = None;
        }
        self.last = self.doc.node(n).previous;
        Some(n)
    }
}

/// The words of a `class` attribute, each once.
pub fn split_classes(s: &str) -> Vec<Atom> {
    let mut out: Vec<Atom> = Vec::new();
    for c in s.split_ascii_whitespace() {
        let c = Atom::new(c);
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(d: &mut Document, name: Atom, id: &str) -> NodeId {
        let e = d.create_element(name, Namespace::Html);
        d.set_attribute(e, names::ID, id);
        e
    }

    #[test]
    fn tree() {
        let mut d = Document::new();
        let [a, b, c] = ["a", "b", "c"].map(|i| element(&mut d, names::DIV, i));
        let t = d.create_text("text");
        d.append(a, c).unwrap();
        d.insert(a, b, Some(c)).unwrap();
        d.append(b, t).unwrap();
        assert_eq!((d.by_id("a"), d.node(a).connected, d.changes().len()), (None, false, 0));
        d.append(Document::ROOT, a).unwrap();
        assert_eq!((d.by_id("b"), d.node(t).connected, d.changes().len()), (Some(b), true, 1));
        assert_eq!(d.children(a).collect::<Vec<_>>(), [b, c]);
        assert_eq!(d.children(a).rev().collect::<Vec<_>>(), [c, b]);
        assert_eq!(d.subtree(a), [a, b, t, c]);
        assert_eq!(d.descendants(Document::ROOT).count(), 4);
        assert_eq!(d.append(b, a), Err(TreeError::Hierarchy));
        assert_eq!(d.append(t, c), Err(TreeError::Hierarchy));
        assert_eq!(d.insert(b, c, Some(c)), Err(TreeError::NotFound));
        assert_eq!((d.compare(b, c), d.compare(t, b)), (std::cmp::Ordering::Less, std::cmp::Ordering::Greater));
        // Moves within the same parent.
        d.insert(a, c, Some(b)).unwrap();
        d.insert(a, c, Some(c)).unwrap();
        assert_eq!(d.children(a).collect::<Vec<_>>(), [c, b]);
        d.remove(b);
        assert_eq!((d.by_id("b"), d.node(t).connected, d.text_content(a)), (None, false, String::new()));
        let gone = d.release(b, &|_| false);
        assert_eq!(gone, [b, t]);
        let new = d.create_text("x");
        assert!(gone.contains(&new));
    }

    #[test]
    fn fragments_copies_and_text() {
        let mut d = Document::new();
        let f = d.create(Data::Fragment);
        for t in ["a", "", "b", "c"] {
            let t = d.create_text(t);
            d.append(f, t).unwrap();
        }
        let p = element(&mut d, names::P, "p");
        d.append(p, f).unwrap();
        assert_eq!((d.children(f).count(), d.children(p).count()), (0, 4));
        let copy = d.clone_node(p, true);
        d.normalize(copy);
        assert_eq!((d.children(copy).count(), d.text_content(copy).as_str(), d.children(p).count()), (1, "abc", 4));
        let e = d.create_text("");
        d.remove_children(p);
        d.append(p, e).unwrap();
        d.normalize(p);
        assert_eq!(d.children(p).count(), 0);
    }

    #[test]
    fn attributes_and_states() {
        let mut d = Document::new();
        let e = element(&mut d, names::A, "x");
        d.append(Document::ROOT, e).unwrap();
        d.take_changes();
        d.set_attribute(e, names::CLASS, " b a  b ");
        assert_eq!(d.element(e).unwrap().classes, [Atom::new("b"), Atom::new("a")]);
        d.set_attribute(e, names::ID, "y");
        assert_eq!((d.by_id("x"), d.by_id("y")), (None, Some(e)));
        d.remove_attribute(e, names::ID);
        assert_eq!(d.by_id("y"), None);
        assert!(d.set_state(e, state::HOVER | state::ACTIVE, true));
        assert!(!d.set_state(e, state::HOVER, true));
        assert!(d.set_state(e, state::HOVER, false));
        let log = d.take_changes();
        assert_eq!(log.len(), 5);
        assert!(matches!(&log[1], Change::Attribute { old: Some(o), .. } if &**o == "x"));
    }
}
