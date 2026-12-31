//! Parts of the document between two positions: ranges, and what the user has selected.

use super::{
    Later, R, Thing, dom_error, element, interface, name_value, new_thing, node_arg, num_arg, page, properties, proto,
    text_arg, this_thing, wrap,
};
use crate::forms::edit::Unit;
use crate::page::Page;
use std::cmp::Ordering;
use tb_dom::{Change, Data, Document, NodeId};
use tb_gfx::Rect;
use tb_js::{Args, JsResult, Value, Vm};

/// A position in a tree. It moves with what it is next to when the document changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Edge {
    pub node: NodeId,
    /// The child in front of it, unless it is the start or in a text.
    after: Option<NodeId>,
    /// The position in a text.
    pub byte: usize,
}

impl Edge {
    pub fn text(node: NodeId, byte: usize) -> Edge {
        Edge { node, after: None, byte }
    }
    pub fn start(node: NodeId) -> Edge {
        Edge { node, after: None, byte: 0 }
    }
    pub fn end(doc: &Document, node: NodeId) -> Edge {
        Edge { node, after: doc.node(node).last_child, byte: doc.node(node).text().map_or(0, str::len) }
    }
    pub fn before(doc: &Document, node: NodeId) -> Option<Edge> {
        let n = doc.node(node);
        Some(Edge { node: n.parent?, after: n.previous, byte: 0 })
    }
    pub fn after(doc: &Document, node: NodeId) -> Option<Edge> {
        Some(Edge { node: doc.node(node).parent?, after: Some(node), byte: 0 })
    }

    /// The position with a number as scripts count.
    /// Whether it is in a parent right after one of its children.
    pub fn is_behind(&self, parent: NodeId, child: NodeId) -> bool {
        self.node == parent && self.after == Some(child)
    }
    pub fn moved_behind(&self, child: NodeId) -> Edge {
        Edge { after: Some(child), ..*self }
    }
    fn at(doc: &Document, node: NodeId, offset: usize) -> Option<Edge> {
        if let Some(t) = doc.node(node).text() {
            return (offset <= super::node::units(t)).then(|| Edge::text(node, super::node::to_byte(t, offset)));
        }
        match offset {
            0 => Some(Edge::start(node)),
            n => doc.children(node).nth(n - 1).map(|c| Edge { node, after: Some(c), byte: 0 }),
        }
    }

    fn offset(&self, doc: &Document) -> usize {
        if let Some(t) = doc.node(self.node).text() {
            return super::node::to_unit(t, self.byte);
        }
        self.after.map_or(0, |a| doc.children(self.node).position(|c| c == a).map_or(0, |i| i + 1))
    }

    /// The child that comes next.
    fn next(&self, doc: &Document) -> Option<NodeId> {
        match self.after {
            Some(a) => doc.node(a).next,
            None => doc.node(self.node).first_child,
        }
    }

    pub fn compare(&self, o: &Edge, doc: &Document) -> Ordering {
        if self.node == o.node {
            if self.byte != o.byte {
                return self.byte.cmp(&o.byte);
            }
            return match (self.after, o.after) {
                (a, b) if a == b => Ordering::Equal,
                (None, _) => Ordering::Less,
                (_, None) => Ordering::Greater,
                (Some(a), Some(b)) => doc.compare(a, b),
            };
        }
        if doc.contains(self.node, o.node) {
            // Before or after the child that has the other one inside.
            let child = [o.node].into_iter().chain(doc.ancestors(o.node)).find(|n| doc.parent(*n) == Some(self.node));
            return match self.after.zip(child) {
                Some((a, c)) if doc.compare(a, c) != Ordering::Less => Ordering::Greater,
                _ => Ordering::Less,
            };
        }
        if doc.contains(o.node, self.node) {
            return o.compare(self, doc).reverse();
        }
        doc.compare(self.node, o.node)
    }

    /// Takes a change of the document into account.
    fn follow(&mut self, doc: &Document, c: &Change) {
        match *c {
            Change::Removed { parent, node, previous, .. } => {
                if doc.contains(node, self.node) {
                    *self = Edge { node: parent, after: previous, byte: 0 };
                } else if self.node == parent && self.after == Some(node) {
                    self.after = previous;
                }
            }
            Change::Text { node, ref old } if node == self.node => {
                let new = doc.node(node).text().unwrap_or("");
                let same = |a: &mut dyn Iterator<Item = (char, char)>| -> usize {
                    a.take_while(|p| p.0 == p.1).map(|p| p.0.len_utf8()).sum()
                };
                let first = same(&mut old.chars().zip(new.chars()));
                let (a, b) = (&old[first..], &new[first..]);
                let last = same(&mut a.chars().rev().zip(b.chars().rev()));
                if self.byte > old.len() - last {
                    self.byte = self.byte + new.len() - old.len();
                } else if self.byte > first {
                    self.byte = first;
                }
                self.byte = self.byte.min(new.len());
                while !new.is_char_boundary(self.byte) {
                    self.byte -= 1;
                }
            }
            _ => {}
        }
    }
}

pub(crate) struct Range {
    pub start: Edge,
    pub end: Edge,
}

impl Thing for Range {
    fn nodes(&self, out: &mut Vec<NodeId>) {
        out.extend([self.start.node, self.end.node]);
    }
}

/// What the user has selected.
#[derive(Default)]
pub(crate) struct Selection {
    /// Where it was started and where it ends.
    pub ends: Option<(Edge, Edge)>,
    is_backward: bool,
}

impl Selection {
    pub fn nodes(&self) -> Vec<NodeId> {
        self.ends.map_or(Vec::new(), |e| vec![e.0.node, e.1.node])
    }

    /// From left to right, unless nothing is selected.
    pub fn range(&self) -> Option<(Edge, Edge)> {
        let (a, f) = self.ends?;
        if a == f {
            return None;
        }
        Some(if self.is_backward { (f, a) } else { (a, f) })
    }

    /// The selected bytes of a text.
    pub fn part_of(&self, doc: &Document, node: NodeId) -> Option<(u32, u32)> {
        let (start, end) = self.range()?;
        let len = doc.node(node).text()?.len();
        let from = if start.node == node {
            start.byte
        } else if start.compare(&Edge::start(node), doc) == Ordering::Less {
            0
        } else {
            return None;
        };
        let to = if end.node == node {
            end.byte
        } else if end.compare(&Edge::text(node, len), doc) == Ordering::Greater {
            len
        } else {
            return None;
        };
        (from < to).then_some((from as u32, to as u32))
    }
}

impl Page {
    pub fn select(&mut self, ends: Option<(Edge, Edge)>) {
        self.js.selection.is_backward = ends.is_some_and(|(a, f)| a.compare(&f, &self.doc) == Ordering::Greater);
        if self.js.selection.ends == ends {
            return;
        }
        self.js.selection.ends = ends;
        self.needs_paint = true;
        self.selection_changed();
    }

    /// Tells that the user has selected something else.
    pub fn selection_changed(&mut self) {
        let is_it = |l: &Later| matches!(l, Later::Simple(_, "selectionchange"));
        if !self.js.later.iter().any(is_it) {
            self.js.later.push(Later::Simple(Document::ROOT, "selectionchange"));
        }
    }

    pub fn has_edges(&mut self) -> bool {
        self.js.selection.ends.is_some() || self.js.all_things::<Range>().next().is_some()
    }

    fn edges(&mut self) -> Vec<&mut Edge> {
        let (selection, ranges) = self.js.with_selection::<Range>();
        let ends = selection.ends.iter_mut().flat_map(|(a, b)| [a, b]);
        ends.chain(ranges.flat_map(|r| [&mut r.start, &mut r.end])).collect()
    }

    /// Changes the document in a way that moves some positions elsewhere.
    pub fn move_edges(&mut self, go: impl Fn(&Edge) -> Option<Edge>, change: impl FnOnce(&mut Page)) {
        self.absorb();
        let new: Vec<Option<Edge>> = self.edges().into_iter().map(|e| go(e)).collect();
        change(self);
        self.absorb();
        for (e, new) in self.edges().into_iter().zip(new) {
            if let Some(new) = new {
                *e = new;
            }
        }
    }

    /// Moves all ranges with the document.
    pub fn follow_changes(&mut self, changes: &[Change]) {
        let is_relevant = |c: &&Change| matches!(c, Change::Removed { .. } | Change::Text { .. });
        for c in changes.iter().filter(is_relevant) {
            if let Some((a, f)) = &mut self.js.selection.ends {
                a.follow(&self.doc, c);
                f.follow(&self.doc, c);
            }
            for r in self.js.all_things::<Range>() {
                r.start.follow(&self.doc, c);
                r.end.follow(&self.doc, c);
            }
        }
    }

    /// The next position in the text of the page in a direction.
    pub fn step(&self, from: Edge, unit: Unit, forward: bool) -> Edge {
        let d = &self.doc;
        let texts: Vec<NodeId> =
            d.descendants(Document::ROOT).filter(|n| self.layout.box_of_text(d, *n).is_some()).collect();
        if unit == Unit::All {
            let end =
                if forward { texts.last().map(|n| Edge::end(d, *n)) } else { texts.first().map(|n| Edge::start(*n)) };
            return end.unwrap_or(from);
        }
        // The first text that has something in this direction.
        let here = texts.iter().position(|n| *n == from.node);
        let beyond = |n: &NodeId| Edge::start(*n).compare(&from, d) == Ordering::Greater;
        let (mut i, mut at) = match here {
            Some(i) => (i, from.byte),
            None if forward => match texts.iter().position(beyond) {
                Some(i) => (i, 0),
                None => return from,
            },
            None => match texts.iter().rposition(|n| !beyond(n)) {
                Some(i) => (i, d.node(texts[i]).text().map_or(0, str::len)),
                None => return from,
            },
        };
        loop {
            let text = d.node(texts[i]).text().unwrap_or("");
            let to = crate::forms::edit::reach(text, at, unit, forward);
            if to != at {
                return Edge::text(texts[i], to);
            }
            let next = if forward { i + 1 } else { i.wrapping_sub(1) };
            let Some(n) = texts.get(next) else { return Edge::text(texts[i], at) };
            at = if forward { 0 } else { d.node(*n).text().map_or(0, str::len) };
            i = next;
        }
    }

    /// The text that is selected, as it can be seen.
    pub fn selected_text(&mut self) -> String {
        let Some((start, end)) = self.js.selection.range() else { return String::new() };
        let top = common(&self.doc, start.node, end.node);
        let top = if self.doc.node(top).text().is_some() { self.doc.parent(top).unwrap_or(top) } else { top };
        let mut texts = std::collections::HashMap::new();
        for n in self.doc.subtree(top) {
            if let Some((a, b)) = self.js.selection.part_of(&self.doc, n)
                && self.is_selectable(n)
            {
                texts.insert(n, (a as usize, b as usize));
            }
        }
        super::html::visible_text(self, top, Some(&texts))
    }

    /// The areas of a part of the document in the window, in CSS pixels.
    fn range_rects(&self, start: Edge, end: Edge) -> Vec<Rect> {
        let doc = &self.doc;
        let top = common(doc, start.node, end.node);
        let mut out = Vec::new();
        self.geometry(|g| {
            let mut add = |n: NodeId, from, to| {
                out.extend(self.layout.text_areas(doc, n, from, to).iter().map(|(b, a)| g.to_window(*b, *a)));
            };
            if start == end {
                return if doc.node(start.node).text().is_some() {
                    add(start.node, start.byte, end.byte)
                };
            }
            let mut elements = Vec::new();
            for n in doc.subtree(top) {
                if let Some(t) = doc.node(n).text() {
                    let from = if n == start.node { start.byte } else { 0 };
                    let to = if n == end.node { end.byte } else { t.len() };
                    let begins = n == start.node || start.compare(&Edge::start(n), doc) == Ordering::Less;
                    let ends = n == end.node || end.compare(&Edge::text(n, to), doc) == Ordering::Greater;
                    if begins && ends && from < to {
                        add(n, from, to);
                    }
                } else if doc.element(n).is_some() && is_inside(doc, n, &start, &end) {
                    elements.push(n);
                }
            }
            for n in elements {
                let is_outer = !doc.parent(n).is_some_and(|q| is_inside(doc, q, &start, &end));
                if is_outer {
                    out.extend(g.rects(n));
                }
            }
        });
        out
    }
}

/// Whether a node lies completely between two positions.
fn is_inside(doc: &Document, n: NodeId, start: &Edge, end: &Edge) -> bool {
    let (Some(a), Some(b)) = (Edge::before(doc, n), Edge::after(doc, n)) else { return false };
    start.compare(&a, doc) != Ordering::Greater && b.compare(end, doc) != Ordering::Greater
}

/// The smallest tree that has both.
pub(crate) fn common(doc: &Document, a: NodeId, b: NodeId) -> NodeId {
    [a].into_iter().chain(doc.ancestors(a)).find(|n| doc.contains(*n, b)).unwrap_or(a)
}

// ---- contents ---------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Take {
    Delete,
    Extract,
    Clone,
}

/// Takes what lies in `n` between two positions to the end of another node.
fn take(p: &mut Page, n: NodeId, from: Option<Edge>, to: Option<Edge>, how: Take, out: NodeId) {
    // Without recursion, since trees can be deep.
    let mut todo = vec![(n, from, to, out)];
    while let Some((n, from, to, out)) = todo.pop() {
        take_from(p, n, (from, to), how, out, &mut todo);
    }
}

type Part = (NodeId, Option<Edge>, Option<Edge>, NodeId);

/// Adds the nodes that are only taken in part to `later`.
fn take_from(
    p: &mut Page,
    n: NodeId,
    (from, to): (Option<Edge>, Option<Edge>),
    how: Take,
    out: NodeId,
    later: &mut Vec<Part>,
) {
    if let Some(text) = p.doc.node(n).text().map(str::to_string) {
        let (a, b) = (from.map_or(0, |e| e.byte), to.map_or(text.len(), |e| e.byte));
        if how != Take::Delete {
            let copy = p.doc.clone_node(n, false);
            p.doc.set_text(copy, &text[a..b]);
            let _ = p.doc.append(out, copy);
        }
        if how != Take::Clone {
            p.doc.set_text(n, [&text[..a], &text[b..]].concat());
        }
        return;
    }
    for c in p.doc.children(n).collect::<Vec<_>>() {
        let d = &p.doc;
        let begins = from.filter(|e| d.contains(c, e.node));
        let ends = to.filter(|e| d.contains(c, e.node));
        if begins.is_some() || ends.is_some() {
            if d.node(c).text().is_some() {
                take_from(p, c, (begins, ends), how, out, later);
            } else if how == Take::Delete {
                later.push((c, begins, ends, out));
            } else {
                let copy = p.doc.clone_node(c, false);
                let _ = p.doc.append(out, copy);
                later.push((c, begins, ends, copy));
            }
            continue;
        }
        let (Some(a), Some(b)) = (Edge::before(d, c), Edge::after(d, c)) else { continue };
        let starts = from.is_none_or(|e| e.compare(&a, d) != Ordering::Greater);
        if !starts || !to.is_none_or(|e| b.compare(&e, d) != Ordering::Greater) {
            continue;
        }
        match how {
            Take::Delete => p.doc.remove(c),
            Take::Extract => {
                p.doc.remove(c);
                let _ = p.doc.append(out, c);
            }
            Take::Clone => {
                let copy = p.doc.clone_node(c, true);
                let _ = p.doc.append(out, copy);
            }
        }
    }
}

/// Deletes, takes out or copies a part of the document. Returns a fragment with it and the
/// position where it was.
fn take_range(p: &mut Page, start: Edge, end: Edge, how: Take) -> (NodeId, Edge) {
    let out = p.doc.create(Data::Fragment);
    let top = common(&p.doc, start.node, end.node);
    let left = if p.doc.contains(start.node, end.node) {
        start
    } else {
        let d = &p.doc;
        let reaches = |n: &NodeId| d.parent(*n).is_some_and(|q| d.contains(q, end.node));
        let n = [start.node].into_iter().chain(d.ancestors(start.node)).find(reaches);
        n.and_then(|n| Edge::after(d, n)).unwrap_or(start)
    };
    take(p, top, Some(start), Some(end), how, out);
    (out, left)
}

// ---- Range ---------------------------------------------------------------------------------------

fn this_range(vm: &mut Vm, args: Args) -> JsResult<(Edge, Edge)> {
    page(vm).absorb();
    let r = this_thing::<Range>(vm, args)?;
    Ok((r.start, r.end))
}

fn set_range(vm: &mut Vm, args: Args, start: Edge, end: Edge) -> R {
    let r = this_thing::<Range>(vm, args)?;
    (r.start, r.end) = (start, end);
    Ok(Value::UNDEFINED)
}

pub(crate) fn new_range(vm: &mut Vm, start: Edge, end: Edge) -> Value {
    page(vm).doc.log_all = true;
    let proto = proto(vm, "Range");
    new_thing(vm, proto, Range { start, end })
}

fn construct(vm: &mut Vm, args: Args) -> R {
    if !args.is_construct() {
        return vm.type_error("Please use the 'new' operator.");
    }
    Ok(new_range(vm, Edge::start(Document::ROOT), Edge::start(Document::ROOT)))
}

/// A position given by a node and an offset.
fn edge_arg(vm: &mut Vm, args: Args, i: usize) -> JsResult<Edge> {
    let n = node_arg(vm, args, i)?;
    let o = num_arg(vm, args, i + 1)?;
    page(vm).absorb();
    match Edge::at(&page(vm).doc, n, o.max(0.0) as usize) {
        Some(e) => Ok(e),
        None => Err(dom_error(vm, "IndexSizeError", &format!("The offset {o} is larger than the node's length."))),
    }
}

fn no_parent(vm: &mut Vm) -> tb_js::Throw {
    dom_error(vm, "InvalidNodeTypeError", "the given Node has no parent.")
}

/// Sets one end; the other one follows if it would be on the wrong side.
fn set_end(vm: &mut Vm, args: Args, e: Edge, is_end: bool) -> R {
    let (start, end) = this_range(vm, args)?;
    let d = &page(vm).doc;
    let other = if is_end { start } else { end };
    let apart = d.root_of(e.node) != d.root_of(other.node);
    let wrong = apart || e.compare(&other, d) == if is_end { Ordering::Less } else { Ordering::Greater };
    let other = if wrong { e } else { other };
    if is_end { set_range(vm, args, other, e) } else { set_range(vm, args, e, other) }
}

fn set_end_beside(vm: &mut Vm, args: Args, is_end: bool, after: bool) -> R {
    let n = node_arg(vm, args, 0)?;
    let d = &page(vm).doc;
    let e = if after { Edge::after(d, n) } else { Edge::before(d, n) };
    match e {
        Some(e) => set_end(vm, args, e, is_end),
        None => Err(no_parent(vm)),
    }
}

fn select_node(vm: &mut Vm, args: Args, contents: bool) -> R {
    let n = node_arg(vm, args, 0)?;
    let d = &page(vm).doc;
    if contents {
        let (a, b) = (Edge::start(n), Edge::end(d, n));
        return set_range(vm, args, a, b);
    }
    match (Edge::before(d, n), Edge::after(d, n)) {
        (Some(a), Some(b)) => set_range(vm, args, a, b),
        _ => Err(no_parent(vm)),
    }
}

fn collapse(vm: &mut Vm, args: Args) -> R {
    let to_start = super::bool_arg(vm, args, 0);
    let (start, end) = this_range(vm, args)?;
    let e = if to_start { start } else { end };
    set_range(vm, args, e, e)
}

fn edge_node(vm: &mut Vm, args: Args, is_end: bool) -> R {
    let r = this_range(vm, args)?;
    Ok(wrap(vm, if is_end { r.1 } else { r.0 }.node))
}

fn edge_offset(vm: &mut Vm, args: Args, is_end: bool) -> R {
    let r = this_range(vm, args)?;
    let e = if is_end { r.1 } else { r.0 };
    Ok(Value::num(e.offset(&page(vm).doc) as f64))
}

fn order(o: Ordering) -> Value {
    Value::int(o as i32)
}

fn compare_boundary_points(vm: &mut Vm, args: Args) -> R {
    let how = num_arg(vm, args, 0)?;
    let (start, end) = this_range(vm, args)?;
    let other = args.get(vm, 1);
    let Some(o) = super::as_thing::<Range>(vm, other).map(|r| (r.start, r.end)) else {
        return vm.type_error("parameter 2 is not of type 'Range'.");
    };
    let (a, b) = match how as i32 {
        0 => (start, o.0),
        1 => (end, o.0),
        2 => (end, o.1),
        _ => (start, o.1),
    };
    Ok(order(a.compare(&b, &page(vm).doc)))
}

/// Where a position is relative to the range.
fn compare_point(vm: &mut Vm, args: Args) -> JsResult<Ordering> {
    let e = edge_arg(vm, args, 0)?;
    let (start, end) = this_range(vm, args)?;
    let d = &page(vm).doc;
    Ok(if e.compare(&start, d) == Ordering::Less {
        Ordering::Less
    } else if e.compare(&end, d) == Ordering::Greater {
        Ordering::Greater
    } else {
        Ordering::Equal
    })
}

fn intersects(vm: &mut Vm, args: Args) -> R {
    let n = node_arg(vm, args, 0)?;
    let (start, end) = this_range(vm, args)?;
    let d = &page(vm).doc;
    if d.root_of(n) != d.root_of(start.node) {
        return Ok(Value::FALSE);
    }
    let (Some(a), Some(b)) = (Edge::before(d, n), Edge::after(d, n)) else { return Ok(Value::TRUE) };
    Ok(Value::bool(a.compare(&end, d) == Ordering::Less && b.compare(&start, d) == Ordering::Greater))
}

fn take_contents(vm: &mut Vm, args: Args, how: Take) -> R {
    let (start, end) = this_range(vm, args)?;
    let (out, left) = take_range(page(vm), start, end, how);
    if how != Take::Clone {
        set_range(vm, args, left, left)?;
    }
    if how == Take::Delete {
        return Ok(Value::UNDEFINED);
    }
    Ok(wrap(vm, out))
}

fn insert_node(vm: &mut Vm, args: Args) -> R {
    let n = node_arg(vm, args, 0)?;
    let (start, end) = this_range(vm, args)?;
    insert_at(vm, start, n)?;
    if start == end {
        let d = &page(vm).doc;
        if let Some(e) = Edge::after(d, n) {
            let start = Edge::before(d, n).unwrap_or(start);
            return set_range(vm, args, start, e);
        }
    }
    Ok(Value::UNDEFINED)
}

/// Puts a node to a position, in the middle of a text if need be.
fn insert_at(vm: &mut Vm, at: Edge, n: NodeId) -> JsResult<()> {
    let p = page(vm);
    let Some(text) = p.doc.node(at.node).text().map(str::to_string) else {
        let before = at.next(&p.doc);
        return super::node::insert(vm, at.node, n, before);
    };
    let Some(parent) = p.doc.parent(at.node) else {
        return Err(dom_error(vm, "HierarchyRequestError", "The text has no parent."));
    };
    let rest = p.doc.create_text(&text[at.byte..]);
    p.doc.set_text(at.node, &text[..at.byte]);
    let next = p.doc.node(at.node).next;
    super::node::insert(vm, parent, rest, next)?;
    super::node::insert(vm, parent, n, Some(rest))
}

fn surround(vm: &mut Vm, args: Args) -> R {
    let n = node_arg(vm, args, 0)?;
    let (start, end) = this_range(vm, args)?;
    let (out, left) = take_range(page(vm), start, end, Take::Extract);
    page(vm).doc.remove_children(n);
    insert_at(vm, left, n)?;
    super::node::insert(vm, n, out, None)?;
    let d = &page(vm).doc;
    match (Edge::before(d, n), Edge::after(d, n)) {
        (Some(a), Some(b)) => set_range(vm, args, a, b),
        _ => Ok(Value::UNDEFINED),
    }
}

fn range_text(d: &Document, start: Edge, end: Edge) -> String {
    let mut out = String::new();
    for n in d.subtree(common(d, start.node, end.node)) {
        let Data::Text(t) = &d.node(n).data else { continue };
        let begins = n == start.node || start.compare(&Edge::start(n), d) == Ordering::Less;
        let ends = n == end.node || end.compare(&Edge::text(n, t.len()), d) == Ordering::Greater;
        if begins && ends {
            let from = if n == start.node { start.byte } else { 0 };
            let to = if n == end.node { end.byte } else { t.len() };
            out.push_str(t.get(from..to).unwrap_or(""));
        }
    }
    out
}

fn to_text(vm: &mut Vm, args: Args) -> R {
    let (start, end) = this_range(vm, args)?;
    let text = range_text(&page(vm).doc, start, end);
    Ok(vm.str(&text))
}

fn client_rects(vm: &mut Vm, args: Args, whole: bool) -> R {
    let (start, end) = this_range(vm, args)?;
    let p = page(vm);
    p.update_layout();
    let rects = p.range_rects(start, end);
    if whole {
        let r = crate::page::union(&rects);
        return Ok(element::rect_value(vm, r));
    }
    let slot = vm.protect(Value::UNDEFINED);
    let mut out = Vec::new();
    for r in rects {
        let v = element::rect_value(vm, r);
        vm.protect(v);
        out.push(v);
    }
    let v = vm.new_array(out);
    vm.unprotect(slot);
    Ok(v)
}

fn contextual_fragment(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let (start, _) = this_range(vm, args)?;
    let d = &page(vm).doc;
    let context = [start.node].into_iter().chain(d.ancestors(start.node)).find(|n| d.element(*n).is_some());
    let context = context.or_else(|| d.body());
    let f = match context {
        Some(c) => element::parse(vm, &text, c),
        None => page(vm).doc.create(Data::Fragment),
    };
    Ok(wrap(vm, f))
}

// ---- Selection -------------------------------------------------------------------------------------

fn ends(vm: &mut Vm) -> Option<(Edge, Edge)> {
    let p = page(vm);
    p.absorb();
    p.js.selection.ends
}

fn end_node(vm: &mut Vm, focus: bool) -> R {
    let e = ends(vm).map(|e| if focus { e.1 } else { e.0 });
    Ok(match e {
        Some(e) => wrap(vm, e.node),
        None => Value::NULL,
    })
}

fn end_offset(vm: &mut Vm, focus: bool) -> R {
    let e = ends(vm).map(|e| if focus { e.1 } else { e.0 });
    let d = &page(vm).doc;
    Ok(Value::num(e.map_or(0, |e| e.offset(d)) as f64))
}

/// The selection from left to right, even if it is empty.
fn sorted(vm: &mut Vm) -> Option<(Edge, Edge)> {
    let (a, f) = ends(vm)?;
    Some(if page(vm).js.selection.is_backward { (f, a) } else { (a, f) })
}

fn get_range_at(vm: &mut Vm, args: Args) -> R {
    let i = num_arg(vm, args, 0)?;
    match sorted(vm) {
        Some((a, b)) if i == 0.0 => Ok(new_range(vm, a, b)),
        _ => Err(dom_error(vm, "IndexSizeError", &format!("{i} is not a valid index."))),
    }
}

fn add_range(vm: &mut Vm, args: Args) -> R {
    let v = args.get(vm, 0);
    let Some(r) = super::as_thing::<Range>(vm, v).map(|r| (r.start, r.end)) else {
        return vm.type_error("parameter 1 is not of type 'Range'.");
    };
    if ends(vm).is_none() && page(vm).doc.node(r.0.node).connected {
        page(vm).select(Some(r));
    }
    Ok(Value::UNDEFINED)
}

fn select_collapse(vm: &mut Vm, args: Args) -> R {
    if args.get(vm, 0).is_nullish() {
        page(vm).select(None);
        return Ok(Value::UNDEFINED);
    }
    let e = edge_arg(vm, args, 0)?;
    page(vm).select(Some((e, e)));
    Ok(Value::UNDEFINED)
}

fn collapse_to(vm: &mut Vm, end: bool) -> R {
    let Some((a, b)) = sorted(vm) else {
        return Err(dom_error(vm, "InvalidStateError", "there is no selection."));
    };
    let e = if end { b } else { a };
    page(vm).select(Some((e, e)));
    Ok(Value::UNDEFINED)
}

fn contains_node(vm: &mut Vm, args: Args) -> R {
    let n = node_arg(vm, args, 0)?;
    let partly = super::bool_arg(vm, args, 1);
    let Some((start, end)) = sorted(vm) else { return Ok(Value::FALSE) };
    let d = &page(vm).doc;
    if !partly {
        return Ok(Value::bool(is_inside(d, n, &start, &end)));
    }
    let (Some(a), Some(b)) = (Edge::before(d, n), Edge::after(d, n)) else { return Ok(Value::TRUE) };
    Ok(Value::bool(a.compare(&end, d) == Ordering::Less && b.compare(&start, d) == Ordering::Greater))
}

pub(crate) fn install(vm: &mut Vm) {
    let p = interface(vm, "Range", None, Some((0, construct)));
    properties(
        vm,
        p,
        &[
            ("startContainer", |vm, args| edge_node(vm, args, false), None),
            ("startOffset", |vm, args| edge_offset(vm, args, false), None),
            ("endContainer", |vm, args| edge_node(vm, args, true), None),
            ("endOffset", |vm, args| edge_offset(vm, args, true), None),
            (
                "collapsed",
                |vm, args| {
                    let r = this_range(vm, args)?;
                    Ok(Value::bool(r.0 == r.1))
                },
                None,
            ),
            (
                "commonAncestorContainer",
                |vm, args| {
                    let r = this_range(vm, args)?;
                    let n = common(&page(vm).doc, r.0.node, r.1.node);
                    Ok(wrap(vm, n))
                },
                None,
            ),
        ],
    );
    vm.methods(
        p,
        &[
            ("setStart", 2, |vm, args| {
                let e = edge_arg(vm, args, 0)?;
                set_end(vm, args, e, false)
            }),
            ("setEnd", 2, |vm, args| {
                let e = edge_arg(vm, args, 0)?;
                set_end(vm, args, e, true)
            }),
            ("setStartBefore", 1, |vm, args| set_end_beside(vm, args, false, false)),
            ("setStartAfter", 1, |vm, args| set_end_beside(vm, args, false, true)),
            ("setEndBefore", 1, |vm, args| set_end_beside(vm, args, true, false)),
            ("setEndAfter", 1, |vm, args| set_end_beside(vm, args, true, true)),
            ("selectNode", 1, |vm, args| select_node(vm, args, false)),
            ("selectNodeContents", 1, |vm, args| select_node(vm, args, true)),
            ("collapse", 0, collapse),
            ("cloneRange", 0, |vm, args| {
                let (a, b) = this_range(vm, args)?;
                Ok(new_range(vm, a, b))
            }),
            ("detach", 0, |_, _| Ok(Value::UNDEFINED)),
            ("compareBoundaryPoints", 2, compare_boundary_points),
            ("comparePoint", 2, |vm, args| Ok(order(compare_point(vm, args)?))),
            ("isPointInRange", 2, |vm, args| Ok(Value::bool(compare_point(vm, args)? == Ordering::Equal))),
            ("intersectsNode", 1, intersects),
            ("deleteContents", 0, |vm, args| take_contents(vm, args, Take::Delete)),
            ("extractContents", 0, |vm, args| take_contents(vm, args, Take::Extract)),
            ("cloneContents", 0, |vm, args| take_contents(vm, args, Take::Clone)),
            ("insertNode", 1, insert_node),
            ("surroundContents", 1, surround),
            ("toString", 0, to_text),
            ("getBoundingClientRect", 0, |vm, args| client_rects(vm, args, true)),
            ("getClientRects", 0, |vm, args| client_rects(vm, args, false)),
            ("createContextualFragment", 1, contextual_fragment),
        ],
    );
    let names = [("START_TO_START", 0), ("START_TO_END", 1), ("END_TO_END", 2), ("END_TO_START", 3)];
    super::constants(vm, p, &names);

    let s = interface(vm, "Selection", None, None);
    properties(
        vm,
        s,
        &[
            ("anchorNode", |vm, _| end_node(vm, false), None),
            ("anchorOffset", |vm, _| end_offset(vm, false), None),
            ("focusNode", |vm, _| end_node(vm, true), None),
            ("focusOffset", |vm, _| end_offset(vm, true), None),
            ("isCollapsed", |vm, _| Ok(Value::bool(ends(vm).is_none_or(|e| e.0 == e.1))), None),
            ("rangeCount", |vm, _| Ok(Value::int(i32::from(ends(vm).is_some()))), None),
            (
                "type",
                |vm, _| {
                    let t = match ends(vm) {
                        None => "None",
                        Some((a, b)) if a == b => "Caret",
                        Some(_) => "Range",
                    };
                    Ok(name_value(vm, t))
                },
                None,
            ),
            (
                "direction",
                |vm, _| {
                    let t = match ends(vm) {
                        Some((a, b)) if a != b => match page(vm).js.selection.is_backward {
                            true => "backward",
                            false => "forward",
                        },
                        _ => "none",
                    };
                    Ok(name_value(vm, t))
                },
                None,
            ),
        ],
    );
    let clear: tb_js::NativeFn = |vm, _| {
        page(vm).select(None);
        Ok(Value::UNDEFINED)
    };
    vm.methods(
        s,
        &[
            ("getRangeAt", 1, get_range_at),
            ("addRange", 1, add_range),
            ("removeRange", 1, clear),
            ("removeAllRanges", 0, clear),
            ("empty", 0, clear),
            ("collapse", 1, select_collapse),
            ("setPosition", 1, select_collapse),
            ("collapseToStart", 0, |vm, _| collapse_to(vm, false)),
            ("collapseToEnd", 0, |vm, _| collapse_to(vm, true)),
            ("extend", 1, |vm, args| {
                let e = edge_arg(vm, args, 0)?;
                if let Some((a, _)) = ends(vm) {
                    page(vm).select(Some((a, e)));
                }
                Ok(Value::UNDEFINED)
            }),
            ("modify", 3, |vm, args| {
                let how = [text_arg(vm, args, 0)?, text_arg(vm, args, 1)?, text_arg(vm, args, 2)?];
                let forward = matches!(&how[1][..], "forward" | "right");
                let unit = match &how[2][..] {
                    "character" => Unit::Character,
                    "word" => Unit::Word,
                    "documentboundary" => Unit::All,
                    _ => return Ok(Value::UNDEFINED),
                };
                if let Some((a, f)) = ends(vm) {
                    let p = page(vm);
                    p.update_layout();
                    let to = p.step(f, unit, forward);
                    p.select(Some((if how[0] == "extend" { a } else { to }, to)));
                }
                Ok(Value::UNDEFINED)
            }),
            ("setBaseAndExtent", 4, |vm, args| {
                let (a, b) = (edge_arg(vm, args, 0)?, edge_arg(vm, args, 2)?);
                page(vm).select(Some((a, b)));
                Ok(Value::UNDEFINED)
            }),
            ("selectAllChildren", 1, |vm, args| {
                let n = node_arg(vm, args, 0)?;
                let p = page(vm);
                let e = (Edge::start(n), Edge::end(&p.doc, n));
                p.select(Some(e));
                Ok(Value::UNDEFINED)
            }),
            ("deleteFromDocument", 0, |vm, _| {
                if let Some((a, b)) = sorted(vm) {
                    let p = page(vm);
                    let left = take_range(p, a, b, Take::Delete).1;
                    p.absorb();
                    p.select(Some((left, left)));
                }
                Ok(Value::UNDEFINED)
            }),
            ("containsNode", 1, contains_node),
            ("toString", 0, |vm, _| {
                let t = page(vm).selected_text();
                Ok(vm.str(&t))
            }),
        ],
    );
    let v = Value::object(vm.heap.new_object(Some(s), tb_js::Kind::Ordinary));
    page(vm).js.own.insert("selection", v);
    let get: tb_js::NativeFn = |vm, _| Ok(page(vm).js.own.get("selection").copied().unwrap_or(Value::NULL));
    vm.set_global_fn("getSelection", 0, get);
    let doc = proto(vm, "Document");
    vm.methods(
        doc,
        &[
            ("getSelection", 0, get),
            ("createRange", 0, |vm, _| Ok(new_range(vm, Edge::start(Document::ROOT), Edge::start(Document::ROOT)))),
            ("caretPositionFromPoint", 2, |vm, args| {
                let (x, y) = (num_arg(vm, args, 0)? as f32, num_arg(vm, args, 1)? as f32);
                let p = page(vm);
                p.refresh_scene();
                let Some(e) = p.text_position(x, y) else { return Ok(Value::NULL) };
                let offset = e.offset(&page(vm).doc);
                let n = wrap(vm, e.node);
                Ok(super::plain_object(vm, &[("offsetNode", n), ("offset", Value::num(offset as f64))]))
            }),
            ("caretRangeFromPoint", 2, |vm, args| {
                let (x, y) = (num_arg(vm, args, 0)? as f32, num_arg(vm, args, 1)? as f32);
                let p = page(vm);
                p.refresh_scene();
                Ok(match p.text_position(x, y) {
                    Some(e) => new_range(vm, e, e),
                    None => Value::NULL,
                })
            }),
        ],
    );
}
