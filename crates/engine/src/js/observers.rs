//! Objects that tell scripts about changes: of the document, of sizes and of what can be seen.

use super::{
    Js, R, Thing, as_node, dom_error, element, interface, name_value, new_thing, node_arg, option, page, plain_object,
    proto, text_option, this_thing, wrap, wrap_all, wrap_opt,
};
use crate::page::Page;
use std::rc::Rc;
use tb_dom::{Atom, Change, Document, NodeId};
use tb_gfx::Rect;
use tb_js::{Args, JsResult, Marker, PropKey, Value, Vm};

/// The observers that have something to observe, by their numbers. They stay as long as
/// that is so.
#[derive(Default)]
pub(crate) struct Observers {
    changes: Vec<u32>,
    sizes: Vec<u32>,
    views: Vec<u32>,
    /// There is something that has not been looked at yet.
    is_fresh: bool,
    /// While something is done that counts as one change, its number.
    one: u32,
    ones: u32,
}

impl Observers {
    pub fn active(&self) -> Vec<u32> {
        [&self.changes[..], &self.sizes, &self.views].concat()
    }
    pub fn is_recording(&self) -> bool {
        self.one != 0
    }
    pub fn is_waiting(&self) -> bool {
        self.is_fresh
    }
}

fn enlist(list: &mut Vec<u32>, id: u32, on: bool) {
    list.retain(|i| *i != id);
    if on {
        list.push(id);
    }
}

/// A node is gone.
pub(crate) fn forget(js: &mut Js, node: NodeId) {
    if js.observers.active().is_empty() {
        return;
    }
    for o in js.all_things::<ChangeObserver>() {
        o.targets.retain(|t| t.0 != node);
    }
    for o in js.all_things::<SizeObserver>() {
        o.targets.retain(|t| t.node != node);
    }
    for o in js.all_things::<ViewObserver>() {
        o.targets.retain(|t| t.0 != node);
    }
}

fn callback_arg(vm: &mut Vm, args: Args) -> R {
    if !args.is_construct() {
        return vm.type_error("Please use the 'new' operator.");
    }
    let f = args.get(vm, 0);
    if !vm.is_callable(f) {
        return vm.type_error("parameter 1 is not of type 'Function'.");
    }
    Ok(f)
}

fn this_id(vm: &mut Vm, args: Args) -> JsResult<u32> {
    match super::thing_id(vm, args.this(vm)) {
        Some(i) => Ok(i),
        None => super::illegal(vm),
    }
}

/// Makes a list of values, each of which is safe from being collected.
fn collect<T>(vm: &mut Vm, items: Vec<T>, mut f: impl FnMut(&mut Vm, T) -> R) -> R {
    let slot = vm.protect(Value::UNDEFINED);
    let mut out = Vec::with_capacity(items.len());
    for i in items {
        let v = match f(vm, i) {
            Ok(v) => v,
            Err(t) => {
                vm.unprotect(slot);
                return Err(t);
            }
        };
        vm.protect(v);
        out.push(v);
    }
    let v = vm.new_array(out);
    vm.unprotect(slot);
    Ok(v)
}

/// Calls the function of an observer.
fn tell(vm: &mut Vm, id: u32, callback: Value, entries: Value) {
    let slot = vm.protect(entries);
    let this = super::thing_wrapper(vm, id);
    vm.protect(this);
    vm.protect(callback);
    super::call_reporting(vm, callback, this, &[entries, this]);
    vm.unprotect(slot);
}

// ---- changes of the document ---------------------------------------------------------------------

#[derive(Clone, Default)]
struct Wanted {
    children: bool,
    attributes: bool,
    texts: bool,
    subtree: bool,
    old_attributes: bool,
    old_texts: bool,
    filter: Option<Vec<Atom>>,
}

#[derive(Clone)]
struct Record {
    kind: &'static str,
    target: NodeId,
    /// The number of the change to which it belongs, or 0.
    one: u32,
    added: Vec<NodeId>,
    removed: Vec<NodeId>,
    previous: Option<NodeId>,
    next: Option<NodeId>,
    name: Option<Atom>,
    old: Option<Rc<str>>,
}

struct ChangeObserver {
    callback: Value,
    targets: Vec<(NodeId, Wanted)>,
    records: Vec<Record>,
}

impl Thing for ChangeObserver {
    fn trace(&self, m: &mut Marker) {
        m.mark(self.callback);
    }
    fn nodes(&self, out: &mut Vec<NodeId>) {
        for r in &self.records {
            out.extend(r.nodes());
        }
    }
}

impl Record {
    fn nodes(&self) -> impl Iterator<Item = NodeId> {
        let some = [Some(self.target), self.previous, self.next].into_iter().flatten();
        some.chain(self.added.iter().chain(&self.removed).copied())
    }

    /// Adds what has happened to the same parent.
    fn join(&mut self, r: Record) {
        for n in r.removed {
            // They can come from the last one to the first.
            let at = if self.removed.first().is_some_and(|f| r.next == Some(*f)) { 0 } else { self.removed.len() };
            self.removed.insert(at, n);
        }
        self.added.extend(r.added);
        let own = |n: &NodeId| self.added.contains(n) || self.removed.contains(n);
        let choose = |a: Option<NodeId>, b: Option<NodeId>| match a {
            Some(n) if own(&n) => b.filter(|n| !own(n)),
            a => a,
        };
        let (previous, next) = (choose(self.previous, r.previous), choose(r.next, self.next));
        (self.previous, self.next) = (previous, next);
    }
}

impl Page {
    /// From now on everything counts as one change. False if nobody wants to know or that is
    /// so already.
    pub fn begin_record(&mut self) -> bool {
        if self.js.observers.changes.is_empty() || self.js.observers.one != 0 {
            return false;
        }
        self.absorb();
        let o = &mut self.js.observers;
        o.ones += 1;
        o.one = o.ones;
        true
    }

    pub fn end_record(&mut self) {
        self.absorb();
        self.js.observers.one = 0;
    }

    /// Takes down what has changed for those who want to know.
    pub fn record(&mut self, changes: &[Change]) {
        let one = self.js.observers.one;
        for id in self.js.observers.changes.clone() {
            let Some(o) = self.js.thing::<ChangeObserver>(id) else { continue };
            for c in changes {
                let node = match c {
                    Change::Attribute { node, .. } | Change::Text { node, .. } => *node,
                    Change::Inserted { parent, .. } | Change::Removed { parent, .. } => *parent,
                    Change::State { .. } => continue,
                };
                let fits = |t: &&(NodeId, Wanted)| {
                    (t.0 == node || t.1.subtree && self.doc.contains(t.0, node))
                        && match c {
                            Change::Attribute { name, .. } => {
                                t.1.attributes && t.1.filter.as_ref().is_none_or(|f| f.contains(name))
                            }
                            Change::Text { .. } => t.1.texts,
                            _ => t.1.children,
                        }
                };
                let mut all = o.targets.iter().filter(fits).peekable();
                if all.peek().is_none() {
                    continue;
                }
                let old = all.any(|t| match c {
                    Change::Attribute { .. } => t.1.old_attributes,
                    _ => t.1.old_texts,
                });
                // What is in a part that is just being added belongs to it.
                let is_new = |r: &Record| r.one == one && r.added.iter().any(|n| self.doc.contains(*n, node));
                if one != 0 && o.records.iter().any(is_new) {
                    continue;
                }
                let mut r = Record {
                    kind: "childList",
                    target: node,
                    one,
                    added: Vec::new(),
                    removed: Vec::new(),
                    previous: None,
                    next: None,
                    name: None,
                    old: None,
                };
                match c {
                    Change::Attribute { name, old: o, .. } => {
                        (r.kind, r.name) = ("attributes", Some(*name));
                        r.old = o.clone().filter(|_| old);
                    }
                    Change::Text { old: o, .. } => {
                        r.kind = "characterData";
                        r.old = old.then(|| o.clone());
                    }
                    Change::Inserted { node, .. } => {
                        r.added.push(*node);
                        let n = self.doc.node(*node);
                        if n.parent == Some(r.target) {
                            (r.previous, r.next) = (n.previous, n.next);
                        }
                    }
                    Change::Removed { node, previous, next, .. } => {
                        r.removed.push(*node);
                        (r.previous, r.next) = (*previous, *next);
                    }
                    Change::State { .. } => {}
                }
                let same = |o: &&mut Record| one != 0 && o.one == one && o.target == r.target && o.kind == r.kind;
                match o.records.last_mut().filter(same) {
                    Some(last) if r.kind == "childList" => last.join(r),
                    _ => o.records.push(r),
                }
            }
        }
    }
}

fn record_value(vm: &mut Vm, r: Record) -> R {
    let slot = vm.protect(Value::UNDEFINED);
    let kind = name_value(vm, r.kind);
    let target = wrap(vm, r.target);
    let added = wrap_all(vm, &r.added);
    vm.protect(added);
    let removed = wrap_all(vm, &r.removed);
    vm.protect(removed);
    let (previous, next) = (wrap_opt(vm, r.previous), wrap_opt(vm, r.next));
    let name = r.name.map_or(Value::NULL, |n| name_value(vm, n.as_str()));
    let old = r.old.map_or(Value::NULL, |o| vm.str(&o));
    vm.protect(old);
    let v = plain_object(
        vm,
        &[
            ("type", kind),
            ("target", target),
            ("addedNodes", added),
            ("removedNodes", removed),
            ("previousSibling", previous),
            ("nextSibling", next),
            ("attributeName", name),
            ("attributeNamespace", Value::NULL),
            ("oldValue", old),
        ],
    );
    vm.unprotect(slot);
    Ok(v)
}

/// The records of an observer as values.
fn take_records(vm: &mut Vm, id: u32) -> R {
    // The nodes stay pinned until all of them have wrappers.
    let Some(o) = page(vm).js.thing::<ChangeObserver>(id) else { return Ok(Value::NULL) };
    let records = std::mem::take(&mut o.records);
    let start = vm.protect(Value::UNDEFINED);
    for r in &records {
        for n in r.nodes() {
            let w = wrap(vm, n);
            vm.protect(w);
        }
    }
    let list = collect(vm, records, record_value);
    vm.unprotect(start);
    list
}

/// Tells observers what has changed. Returns whether there was anything.
pub(crate) fn deliver_mutations(vm: &mut Vm) -> bool {
    let mut any = false;
    for id in page(vm).js.observers.changes.clone() {
        let Some(o) = page(vm).js.thing::<ChangeObserver>(id) else { continue };
        if o.records.is_empty() {
            continue;
        }
        any = true;
        let callback = o.callback;
        if let Ok(list) = take_records(vm, id) {
            tell(vm, id, callback, list);
        }
    }
    any
}

fn new_change_observer(vm: &mut Vm, args: Args) -> R {
    let callback = callback_arg(vm, args)?;
    let default = proto(vm, "MutationObserver");
    let proto = vm.proto_from(args.new_target(), default)?;
    Ok(new_thing(vm, proto, ChangeObserver { callback, targets: Vec::new(), records: Vec::new() }))
}

fn observe_changes(vm: &mut Vm, args: Args) -> R {
    this_thing::<ChangeObserver>(vm, args)?;
    let n = node_arg(vm, args, 0)?;
    let options = args.get(vm, 1);
    let mut read = |name| -> JsResult<Option<bool>> {
        let v = option(vm, options, name)?;
        Ok(if v.is_undefined() { None } else { Some(vm.truthy(v)) })
    };
    let old_attributes = read("attributeOldValue")?;
    let old_texts = read("characterDataOldValue")?;
    let mut w = Wanted {
        children: read("childList")?.unwrap_or(false),
        subtree: read("subtree")?.unwrap_or(false),
        old_attributes: old_attributes.unwrap_or(false),
        old_texts: old_texts.unwrap_or(false),
        ..Wanted::default()
    };
    let (attributes, texts) = (read("attributes")?, read("characterData")?);
    let filter = option(vm, options, "attributeFilter")?;
    if filter.is_object() {
        let len = vm.get_str(filter, "length")?.as_num() as u32;
        let mut all = Vec::new();
        for i in 0..len {
            let v = vm.get(filter, PropKey::Index(i))?;
            all.push(Atom::new(&vm.to_text(v)?));
        }
        w.filter = Some(all);
    }
    w.attributes = attributes.unwrap_or(old_attributes.is_some() || w.filter.is_some());
    w.texts = texts.unwrap_or(old_texts.is_some());
    if !(w.children || w.attributes || w.texts) {
        return vm.type_error(
            "The options object must set at least one of 'attributes', 'characterData', or 'childList' to true.",
        );
    }
    let id = this_id(vm, args)?;
    let p = page(vm);
    // What has happened before does not count.
    p.absorb();
    p.doc.log_all = true;
    enlist(&mut p.js.observers.changes, id, true);
    let o = this_thing::<ChangeObserver>(vm, args)?;
    o.targets.retain(|t| t.0 != n);
    o.targets.push((n, w));
    Ok(Value::UNDEFINED)
}

fn disconnect_changes(vm: &mut Vm, args: Args) -> R {
    let o = this_thing::<ChangeObserver>(vm, args)?;
    o.targets.clear();
    o.records.clear();
    let id = this_id(vm, args)?;
    let p = page(vm);
    p.absorb();
    enlist(&mut p.js.observers.changes, id, false);
    Ok(Value::UNDEFINED)
}

// ---- sizes -----------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Content,
    Border,
    Device,
}

struct Sized {
    node: NodeId,
    side: Side,
    last: Option<(f32, f32)>,
}

struct SizeObserver {
    callback: Value,
    targets: Vec<Sized>,
}

impl Thing for SizeObserver {
    fn trace(&self, m: &mut Marker) {
        m.mark(self.callback);
    }
}

/// The area of the content relative to the padding, and the size of the border box.
fn sizes(p: &Page, n: NodeId) -> (Rect, (f32, f32)) {
    if super::svg::is_drawn(&p.doc, n) {
        let r = super::svg::window_bounds(p, n);
        return (Rect::new(0.0, 0.0, r.w, r.h), (r.w, r.h));
    }
    let Some(placed) = p.box_of(n).and_then(|b| p.layout.placed(b)) else { return Default::default() };
    let f = &placed.fragment;
    let (c, pad) = (f.content_area(), f.padding_area());
    let at = Rect::new((c.x0 - pad.x0).f(), (c.y0 - pad.y0).f(), c.size().w.f(), c.size().h.f());
    (at, (f.size.w.f(), f.size.h.f()))
}

fn size_entry(vm: &mut Vm, n: NodeId) -> R {
    let p = page(vm);
    let (content, border) = sizes(p, n);
    let k = p.scale();
    let slot = vm.protect(Value::UNDEFINED);
    let size = |vm: &mut Vm, w: f32, h: f32| {
        let v = [("inlineSize", Value::num(w as f64)), ("blockSize", Value::num(h as f64))];
        let o = plain_object(vm, &v);
        vm.protect(o);
        let l = vm.new_array(vec![o]);
        vm.protect(l);
        l
    };
    let content_box = size(vm, content.w, content.h);
    let border_box = size(vm, border.0, border.1);
    let device = size(vm, (content.w * k).round(), (content.h * k).round());
    let rect = element::rect_value(vm, content);
    vm.protect(rect);
    let target = wrap(vm, n);
    let v = plain_object(
        vm,
        &[
            ("target", target),
            ("contentRect", rect),
            ("contentBoxSize", content_box),
            ("borderBoxSize", border_box),
            ("devicePixelContentBoxSize", device),
        ],
    );
    vm.unprotect(slot);
    Ok(v)
}

/// Tells observers about elements that have another size than last time.
pub(crate) fn deliver_sizes(vm: &mut Vm) {
    // What is deeper in the document can change in every round, so that they come to an end.
    let mut depth = 0;
    for _ in 0..64 {
        let mut deepest = usize::MAX;
        let mut any = false;
        for id in page(vm).js.observers.sizes.clone() {
            let p = page(vm);
            let Some(o) = p.js.thing::<SizeObserver>(id) else { continue };
            let callback = o.callback;
            let all: Vec<(usize, NodeId, Side, Option<(f32, f32)>)> =
                o.targets.iter().enumerate().map(|(i, t)| (i, t.node, t.side, t.last)).collect();
            let mut found = Vec::new();
            for (i, n, side, last) in all {
                let (content, border) = sizes(p, n);
                let k = p.scale();
                let now = match side {
                    Side::Content => (content.w, content.h),
                    Side::Border => border,
                    Side::Device => ((content.w * k).round(), (content.h * k).round()),
                };
                let level = p.doc.ancestors(n).count();
                if last == Some(now) || last.is_none() && now == (0.0, 0.0) && !p.is_displayed(n) || level < depth {
                    continue;
                }
                deepest = deepest.min(level);
                found.push((i, n, now));
            }
            if let Some(o) = p.js.thing::<SizeObserver>(id) {
                for (i, _, now) in &found {
                    o.targets[*i].last = Some(*now);
                }
            }
            if found.is_empty() {
                continue;
            }
            any = true;
            let nodes = found.into_iter().map(|f| f.1).collect();
            if let Ok(list) = collect(vm, nodes, size_entry) {
                tell(vm, id, callback, list);
            }
            super::checkpoint(vm);
            page(vm).update_layout();
        }
        if !any {
            break;
        }
        depth = deepest + 1;
    }
    page(vm).js.observers.is_fresh = false;
}

fn new_size_observer(vm: &mut Vm, args: Args) -> R {
    let callback = callback_arg(vm, args)?;
    let default = proto(vm, "ResizeObserver");
    let proto = vm.proto_from(args.new_target(), default)?;
    Ok(new_thing(vm, proto, SizeObserver { callback, targets: Vec::new() }))
}

fn element_arg(vm: &mut Vm, args: Args) -> JsResult<NodeId> {
    let v = args.get(vm, 0);
    match as_node(vm, v).filter(|n| page(vm).doc.element(*n).is_some()) {
        Some(n) => Ok(n),
        None => vm.type_error("parameter 1 is not of type 'Element'."),
    }
}

fn observe_size(vm: &mut Vm, args: Args) -> R {
    let n = element_arg(vm, args)?;
    let options = args.get(vm, 1);
    let side = match text_option(vm, options, "box")?.as_deref() {
        Some("border-box") => Side::Border,
        Some("device-pixel-content-box") => Side::Device,
        _ => Side::Content,
    };
    let o = this_thing::<SizeObserver>(vm, args)?;
    if !o.targets.iter().any(|t| t.node == n && t.side == side) {
        o.targets.retain(|t| t.node != n);
        o.targets.push(Sized { node: n, side, last: None });
    }
    let id = this_id(vm, args)?;
    let p = page(vm);
    enlist(&mut p.js.observers.sizes, id, true);
    p.js.observers.is_fresh = true;
    Ok(Value::UNDEFINED)
}

fn unobserve_size(vm: &mut Vm, args: Args, all: bool) -> R {
    let n = if all { None } else { Some(element_arg(vm, args)?) };
    let o = this_thing::<SizeObserver>(vm, args)?;
    o.targets.retain(|t| n.is_some_and(|n| n != t.node));
    if o.targets.is_empty() {
        let id = this_id(vm, args)?;
        enlist(&mut page(vm).js.observers.sizes, id, false);
    }
    Ok(Value::UNDEFINED)
}

// ---- what can be seen ---------------------------------------------------------------------------------

struct ViewObserver {
    callback: Value,
    root: Option<NodeId>,
    /// Pixels or parts of the size of the root, at the top, right, bottom and left.
    margins: [(f32, bool); 4],
    margin_text: String,
    thresholds: Vec<f64>,
    /// The elements, and the index of the threshold that they have reached last.
    targets: Vec<(NodeId, Option<usize>)>,
}

impl Thing for ViewObserver {
    fn trace(&self, m: &mut Marker) {
        m.mark(self.callback);
    }
    fn nodes(&self, out: &mut Vec<NodeId>) {
        out.extend(self.root.filter(|r| *r != Document::ROOT));
    }
}

struct Seen {
    node: NodeId,
    root: Rect,
    all: Rect,
    part: Rect,
    ratio: f64,
    is_in: bool,
}

/// How much of an element is in the area of the root.
fn see(p: &Page, node: NodeId, root: Option<NodeId>, margins: &[(f32, bool); 4]) -> Seen {
    let around = root.and_then(|r| p.box_of(r));
    let mut port = match around {
        Some(b) => p.geometry(|g| {
            let f = &p.layout.placed(b).expect("has a box").fragment;
            g.to_window(b, if g.clips(b) { f.padding_area() } else { f.area() })
        }),
        None => {
            let (w, h) = p.viewport();
            Rect::new(0.0, 0.0, w, h)
        }
    };
    let m = |i: usize, size: f32| if margins[i].1 { margins[i].0 / 100.0 * size } else { margins[i].0 };
    let (w, h) = (port.w, port.h);
    port = port.outset(m(0, h), m(1, w), m(2, h), m(3, w));
    let all = p.bounds(node);
    let mut out = Seen { node, root: port, all, part: Rect::default(), ratio: 0.0, is_in: false };
    if !p.is_displayed(node) {
        return out;
    }
    let mut part = all;
    let mut is_inside = true;
    p.geometry(|g| {
        let mut at = p.box_of(node).unwrap_or(tb_layout::BoxId::VIEW);
        for _ in 0..1000 {
            if at == tb_layout::BoxId::VIEW {
                is_inside = around.is_none();
                return;
            }
            at = g.scroller_of(at);
            if Some(at) == around {
                return;
            }
            if at != tb_layout::BoxId::VIEW
                && let Some(placed) = p.layout.placed(at)
            {
                match clip(part, g.to_window(at, placed.fragment.padding_area())) {
                    Some(r) => part = r,
                    None => {
                        is_inside = false;
                        return;
                    }
                }
            }
        }
    });
    if !is_inside {
        return out;
    }
    if let Some(r) = clip(part, port) {
        let size = all.w as f64 * all.h as f64;
        out.part = r;
        out.is_in = true;
        out.ratio = if size > 0.0 { (r.w as f64 * r.h as f64 / size).min(1.0) } else { 1.0 };
    }
    out
}

/// What two areas have in common, even if that is only an edge.
fn clip(a: Rect, b: Rect) -> Option<Rect> {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = (a.right().min(b.right()), a.bottom().min(b.bottom()));
    (x0 <= x1 && y0 <= y1).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
}

/// Tells observers about elements that have come into view or left it.
pub(crate) fn deliver_intersections(vm: &mut Vm) {
    for id in page(vm).js.observers.views.clone() {
        let p = page(vm);
        let time = p.now - p.start;
        let Some(o) = p.js.thing::<ViewObserver>(id) else { continue };
        let (callback, root, margins, thresholds) = (o.callback, o.root, o.margins, o.thresholds.clone());
        let targets = o.targets.clone();
        let mut found = Vec::new();
        for (i, (n, last)) in targets.into_iter().enumerate() {
            let s = see(p, n, root, &margins);
            // Which thresholds are reached; nothing at all is zero.
            let now = if s.is_in { thresholds.iter().filter(|t| **t <= s.ratio).count().max(1) } else { 0 };
            let is_reached = s.is_in && (s.ratio > 0.0 || thresholds[0] == 0.0) && thresholds[0] <= s.ratio;
            let now = if is_reached { now } else { 0 };
            if last != Some(now) {
                found.push((i, now, Seen { is_in: is_reached, ..s }));
            }
        }
        if found.is_empty() {
            continue;
        }
        if let Some(o) = p.js.thing::<ViewObserver>(id) {
            for (i, now, _) in &found {
                o.targets[*i].1 = Some(*now);
            }
        }
        let entry = |vm: &mut Vm, s: Seen| {
            let slot = vm.protect(Value::UNDEFINED);
            let mut rects = [Value::NULL; 3];
            for (v, r) in rects.iter_mut().zip([s.root, s.all, s.part]) {
                *v = element::rect_value(vm, r);
                vm.protect(*v);
            }
            let target = wrap(vm, s.node);
            let v = plain_object(
                vm,
                &[
                    ("time", Value::num(time)),
                    ("target", target),
                    ("rootBounds", rects[0]),
                    ("boundingClientRect", rects[1]),
                    ("intersectionRect", rects[2]),
                    ("intersectionRatio", Value::num(s.ratio)),
                    ("isIntersecting", Value::bool(s.is_in)),
                    ("isVisible", Value::FALSE),
                ],
            );
            vm.unprotect(slot);
            Ok(v)
        };
        if let Ok(list) = collect(vm, found.into_iter().map(|f| f.2).collect(), entry) {
            tell(vm, id, callback, list);
        }
        super::checkpoint(vm);
    }
    page(vm).js.observers.is_fresh = false;
}

fn new_view_observer(vm: &mut Vm, args: Args) -> R {
    let callback = callback_arg(vm, args)?;
    let options = args.get(vm, 1);
    let root = option(vm, options, "root")?;
    let root = as_node(vm, root);
    let text = text_option(vm, options, "rootMargin")?.unwrap_or_else(|| "0px".into());
    let mut parts = Vec::new();
    for t in text.split_ascii_whitespace() {
        let v = match t.strip_suffix('%') {
            Some(n) => n.parse().ok().map(|n| (n, true)),
            None => t.strip_suffix("px").unwrap_or(t).parse().ok().map(|n| (n, false)),
        };
        match v {
            Some(v) => parts.push(v),
            None => return Err(dom_error(vm, "SyntaxError", "rootMargin must be specified in pixels or percent.")),
        }
    }
    let get = |i: usize| parts.get(i).copied();
    let top = get(0).unwrap_or((0.0, false));
    let right = get(1).unwrap_or(top);
    let margins = [top, right, get(2).unwrap_or(top), get(3).unwrap_or(right)];
    let write = |m: &(f32, bool)| format!("{}{}", m.0, if m.1 { "%" } else { "px" });
    let margin_text = margins.iter().map(write).collect::<Vec<_>>().join(" ");
    let t = option(vm, options, "threshold")?;
    let mut thresholds = Vec::new();
    if t.is_object() {
        let len = vm.get_str(t, "length")?.as_num() as u32;
        for i in 0..len {
            let v = vm.get(t, PropKey::Index(i))?;
            thresholds.push(vm.to_num(v)?);
        }
    } else if !t.is_undefined() {
        thresholds.push(vm.to_num(t)?);
    }
    if thresholds.iter().any(|t| !(0.0..=1.0).contains(t)) {
        return vm.range_error("Threshold values must be numbers between 0 and 1");
    }
    if thresholds.is_empty() {
        thresholds.push(0.0);
    }
    thresholds.sort_by(f64::total_cmp);
    let default = proto(vm, "IntersectionObserver");
    let proto = vm.proto_from(args.new_target(), default)?;
    Ok(new_thing(vm, proto, ViewObserver { callback, root, margins, margin_text, thresholds, targets: Vec::new() }))
}

fn observe_view(vm: &mut Vm, args: Args) -> R {
    let n = element_arg(vm, args)?;
    let o = this_thing::<ViewObserver>(vm, args)?;
    if !o.targets.iter().any(|t| t.0 == n) {
        o.targets.push((n, None));
    }
    let id = this_id(vm, args)?;
    let p = page(vm);
    enlist(&mut p.js.observers.views, id, true);
    p.js.observers.is_fresh = true;
    Ok(Value::UNDEFINED)
}

fn unobserve_view(vm: &mut Vm, args: Args, all: bool) -> R {
    let n = if all { None } else { Some(element_arg(vm, args)?) };
    let o = this_thing::<ViewObserver>(vm, args)?;
    o.targets.retain(|t| n.is_some_and(|n| n != t.0));
    if o.targets.is_empty() {
        let id = this_id(vm, args)?;
        enlist(&mut page(vm).js.observers.views, id, false);
    }
    Ok(Value::UNDEFINED)
}

pub(crate) fn install(vm: &mut Vm) {
    let p = interface(vm, "MutationObserver", None, Some((1, new_change_observer)));
    vm.methods(
        p,
        &[
            ("observe", 1, observe_changes),
            ("disconnect", 0, disconnect_changes),
            ("takeRecords", 0, |vm, args| {
                this_thing::<ChangeObserver>(vm, args)?;
                page(vm).absorb();
                let id = this_id(vm, args)?;
                take_records(vm, id)
            }),
        ],
    );
    let p = interface(vm, "ResizeObserver", None, Some((1, new_size_observer)));
    vm.methods(
        p,
        &[
            ("observe", 1, observe_size),
            ("unobserve", 1, |vm, args| unobserve_size(vm, args, false)),
            ("disconnect", 0, |vm, args| unobserve_size(vm, args, true)),
        ],
    );
    let p = interface(vm, "IntersectionObserver", None, Some((1, new_view_observer)));
    super::properties(
        vm,
        p,
        &[
            (
                "root",
                |vm, args| {
                    let root = this_thing::<ViewObserver>(vm, args)?.root;
                    Ok(wrap_opt(vm, root))
                },
                None,
            ),
            (
                "rootMargin",
                |vm, args| {
                    let text = this_thing::<ViewObserver>(vm, args)?.margin_text.clone();
                    Ok(vm.str(&text))
                },
                None,
            ),
            (
                "thresholds",
                |vm, args| {
                    let all = this_thing::<ViewObserver>(vm, args)?.thresholds.iter().map(|t| Value::num(*t)).collect();
                    Ok(vm.new_array(all))
                },
                None,
            ),
        ],
    );
    vm.methods(
        p,
        &[
            ("observe", 1, observe_view),
            ("unobserve", 1, |vm, args| unobserve_view(vm, args, false)),
            ("disconnect", 0, |vm, args| unobserve_view(vm, args, true)),
            ("takeRecords", 0, |vm, _| Ok(vm.new_array(Vec::new()))),
        ],
    );
}
