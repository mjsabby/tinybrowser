//! What scripts see of a page.
//!
//! Nodes live in the document; scripts get wrappers for them, one for each node. Other
//! objects with a side in Rust are kept in a list of [`Thing`]s. Both are referred to by
//! numbers, so an object that outlives what it stands for can do no harm.

pub(crate) mod animation;
pub(crate) mod canvas;
pub(crate) mod document;
pub(crate) mod element;
pub(crate) mod events;
pub(crate) mod fetch;
pub(crate) mod fonts;
pub(crate) mod hosting;
pub(crate) mod html;
pub(crate) mod images;
pub(crate) mod lists;
pub(crate) mod node;
pub(crate) mod observers;
pub(crate) mod range;
pub(crate) mod style;
pub(crate) mod svg;
pub(crate) mod window;

use crate::config::LogLevel;
use crate::load;
use crate::page::{Page, page};
use events::{Listeners, Owner};
use std::any::Any;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use tb_css::selector;
use tb_dom::{Atom, Data, Document, Namespace, NodeId, names};
use tb_js::{Args, ErrorType, HostClass, HostRef, JsResult, Marker, NativeFn, ObjId, PropKey, Throw, Value, Vm, attr};

pub(crate) type R = JsResult<Value>;

/// The classes of host objects, in the order in which they are registered.
pub(crate) mod class {
    pub const NODE: u16 = 0;
    pub const THING: u16 = 1;
    /// Parts of a node that have no state of their own; the number is that of the node.
    pub const STYLE: u16 = 2;
    pub const DATASET: u16 = 3;
    pub const CLASSES: u16 = 4;
    pub const ATTRIBUTES: u16 = 5;
    /// Things whose properties are found by a function.
    pub const LIST: u16 = 6;
    pub const STORAGE: u16 = 7;
    /// Elements with an id that scripts can use like variables.
    pub const NAMED: u16 = 8;
    /// Nodes that have other nodes as properties: forms and select elements.
    pub const OWNER: u16 = 9;
}

/// An object of a script whose data is kept here.
pub(crate) trait Thing: Any {
    fn trace(&self, _m: &mut Marker) {}
    /// Whether it can receive events.
    fn is_target(&self) -> bool {
        false
    }
    /// Nodes that must stay as long as the object does.
    fn nodes(&self, _out: &mut Vec<NodeId>) {}
}

struct Slot {
    wrapper: Value,
    thing: Box<dyn Thing>,
}

#[derive(Default)]
pub(crate) struct Js {
    /// By the index of the node; `UNINIT` if there is none.
    wrappers: Vec<Value>,
    pub protos: HashMap<&'static str, ObjId>,
    element_protos: HashMap<(Namespace, Atom), ObjId>,
    /// Functions and objects of the part that is written in JavaScript.
    pub own: HashMap<&'static str, Value>,
    things: Vec<Option<Slot>>,
    free: Vec<u32>,
    pub listeners: Listeners,
    /// Trees outside of the document that were found to be in use.
    seen: RefCell<HashSet<NodeId>>,
    /// Which element a tree is the content of.
    owners: RefCell<HashMap<NodeId, NodeId>>,

    pub toggled: Vec<(NodeId, bool)>,
    /// Events that are sent when the current script is done.
    pub later: Vec<Later>,
    /// Parsed selectors by their text.
    pub selectors: HashMap<String, Rc<selector::List>>,
    /// Attributes that properties stand for.
    pub reflected: Vec<(Atom, html::Reflect)>,
    /// Which element had the focus when a popover or a dialog was opened.
    /// Elements that a script is clicking at the moment.
    pub clicking: Vec<NodeId>,
    pub popover_focus: Vec<(NodeId, Option<NodeId>)>,
    /// What dialogs were closed with.
    pub return_values: HashMap<NodeId, String>,
    pub decoding: html::Decoding,
    /// Fragments that stand for documents of their own.
    pub documents: HashSet<NodeId>,
    pub fullscreen: Option<NodeId>,
    pub cookies: Vec<(String, String)>,
    /// Elements that may have reached the end of scrolling.
    pub scroll_ends: HashSet<NodeId>,
    /// Promises that wait for the text on the clipboard.
    pub pastes: Vec<tb_js::Root>,
    pub loaded_images: Vec<NodeId>,
    pub frames: window::Frames,
    pub canvases: canvas::Canvases,
    pub observers: observers::Observers,
    pub custom: html::CustomElements,
    pub recent: lists::Recent,
    pub selection: range::Selection,
    pub classes: events::Classes,
    pub names: style::NameCache,
    pub history: window::History,
    pub fetches: fetch::Fetches,
    /// The files of controls as scripts know them.
    pub file_lists: HashMap<NodeId, (Vec<crate::forms::File>, Value)>,
    pub calls: hosting::Calls,
    pub motions: animation::Motions,
    pub fonts: fonts::Waiting,
}

/// An event that does not come at once.
#[derive(Clone, Copy)]
pub(crate) enum Later {
    /// A popover, a dialog or details were opened or closed; tells whether they were open.
    Toggle(NodeId, bool),
    Simple(NodeId, &'static str),
    Bubbling(NodeId, &'static str),
}

impl Later {
    fn node(&self) -> NodeId {
        match *self {
            Later::Toggle(n, _) | Later::Simple(n, _) | Later::Bubbling(n, _) => n,
        }
    }
}

impl Js {
    pub fn canvas_resized(&mut self, doc: &Document, node: NodeId) {
        canvas::resized(self, doc, node);
    }

    fn add_thing(&mut self, wrapper: Value, thing: Box<dyn Thing>) -> u32 {
        let slot = Some(Slot { wrapper, thing });
        match self.free.pop() {
            Some(i) => {
                self.things[i as usize] = slot;
                i
            }
            None => {
                self.things.push(slot);
                self.things.len() as u32 - 1
            }
        }
    }

    pub fn thing<T: Thing>(&mut self, id: u32) -> Option<&mut T> {
        let t: &mut dyn Any = &mut *self.things.get_mut(id as usize)?.as_mut()?.thing;
        t.downcast_mut()
    }

    pub fn count_things(&self) -> u32 {
        self.things.len() as u32
    }

    pub fn look_at<T: Thing>(&self, id: u32) -> Option<&T> {
        let t: &dyn Any = &*self.things.get(id as usize)?.as_ref()?.thing;
        t.downcast_ref()
    }

    /// The number of the first thing of a kind that fits.
    pub fn find_thing<T: Thing>(&self, fits: impl Fn(&T) -> bool) -> Option<u32> {
        let is_it = |s: &Option<Slot>| {
            let Some(s) = s else { return false };
            let t: &dyn Any = &*s.thing;
            t.downcast_ref().is_some_and(&fits)
        };
        self.things.iter().position(is_it).map(|i| i as u32)
    }

    /// Everything of a kind.
    pub fn all_things<T: Thing>(&mut self) -> impl Iterator<Item = &mut T> {
        self.with_selection::<T>().1
    }

    /// The selection and all things of a kind.
    pub fn with_selection<T: Thing>(&mut self) -> (&mut range::Selection, impl Iterator<Item = &mut T>) {
        let all = self.things.iter_mut().flatten().filter_map(|s| {
            let t: &mut dyn Any = &mut *s.thing;
            t.downcast_mut()
        });
        (&mut self.selection, all)
    }

    pub fn is_target(&self, id: u32) -> bool {
        self.things.get(id as usize).is_some_and(|s| s.as_ref().is_some_and(|s| s.thing.is_target()))
    }

    pub fn wrapper_of_thing(&self, id: u32) -> Option<Value> {
        self.things.get(id as usize)?.as_ref().map(|s| s.wrapper)
    }
}

// ---- garbage collection ----------------------------------------------------------------

impl Page {
    /// The tree that a node is in: the document, or the top of another one.
    fn tree_of(&self, node: NodeId) -> NodeId {
        let owners = self.js.owners.borrow();
        let mut top = self.doc.root_of(node);
        for _ in 0..64 {
            match owners.get(&top) {
                Some(o) => top = self.doc.root_of(*o),
                None => break,
            }
        }
        top
    }

    pub(crate) fn trace_all(&self, m: &mut Marker) {
        let js = &self.js;
        js.seen.borrow_mut().clear();
        {
            let mut owners = js.owners.borrow_mut();
            owners.clear();
            for n in (0..self.doc.capacity()).map(NodeId::from_index) {
                if let Some(c) = self.doc.element(n).and_then(|e| e.content) {
                    owners.insert(c, n);
                }
            }
        }
        for p in js.protos.values().chain(js.element_protos.values()) {
            m.mark(Value::object(*p));
        }
        for v in js.own.values() {
            m.mark(*v);
        }
        self.timers.trace(m);
        js.listeners.trace(Owner::Window, m);
        js.frames.trace(m);
        for id in js.observers.active() {
            if let Some(w) = js.wrapper_of_thing(id) {
                m.mark(w);
            }
        }
        js.custom.trace(m);
        js.history.trace(m);
        js.fetches.trace(m);
        for l in js.file_lists.values() {
            m.mark(l.1);
        }
        js.motions.trace(js, m);
        self.trace_queries(m);
        self.input.trace(m);
        self.trace_tree(Document::ROOT, m);
        for n in self.pinned() {
            self.trace_tree(self.tree_of(n), m);
        }
    }

    /// Nodes that are in use without a wrapper that says so.
    fn pinned(&self) -> Vec<NodeId> {
        let mut out = self.js.listeners.pinned.clone();
        out.extend(&self.js.loaded_images);
        out.extend(self.js.toggled.iter().map(|t| t.0));
        out.extend(self.js.later.iter().map(Later::node));
        out.extend(self.js.popover_focus.iter().flat_map(|f| [Some(f.0), f.1]).flatten());
        out.extend(self.js.fullscreen);
        out.extend(&self.js.scroll_ends);
        self.js.custom.nodes(&mut out);
        self.js.decoding.nodes(&mut out);
        out.extend(self.js.selection.nodes());
        out.extend(
            self.res
                .jobs
                .values()
                .filter_map(|j| match j.purpose {
                    crate::resources::Purpose::Image(ref url) => self.res.images.get(url).map(|i| i.users.clone()),
                    crate::resources::Purpose::Script(n) => Some(vec![n]),
                    _ => None,
                })
                .flatten(),
        );
        out.retain(|n| !matches!(self.doc.node(*n).data, Data::Free));
        out
    }

    /// Marks everything that a tree keeps alive.
    fn trace_tree(&self, top: NodeId, m: &mut Marker) {
        if !self.js.seen.borrow_mut().insert(top) {
            return;
        }
        // Mostly there are fewer wrappers than nodes, but a small tree must not be paid for
        // with all wrappers.
        let mut stack = vec![top];
        while let Some(top) = stack.pop() {
            let mut at = Some(top);
            while let Some(n) = at {
                if let Some(w) = self.js.wrappers.get(n.index()).filter(|w| !w.is_uninit()) {
                    m.mark(*w);
                }
                self.js.listeners.trace(Owner::Node(n), m);
                self.js.canvases.trace(n, m);
                if let Some(c) = self.doc.element(n).and_then(|e| e.content) {
                    self.js.seen.borrow_mut().insert(c);
                    stack.push(c);
                }
                at = self.doc.next_in(top, n);
            }
        }
    }

    pub(crate) fn trace_from(&self, refs: &[HostRef], m: &mut Marker) {
        for r in refs {
            match r.class {
                class::THING | class::LIST => {
                    let Some(Some(s)) = self.js.things.get(r.id as usize) else { continue };
                    s.thing.trace(m);
                    self.js.listeners.trace(Owner::Thing(r.id), m);
                    let mut nodes = Vec::new();
                    s.thing.nodes(&mut nodes);
                    for n in nodes {
                        if !matches!(self.doc.node(n).data, Data::Free) {
                            self.trace_tree(self.tree_of(n), m);
                        }
                    }
                }
                class::STORAGE | class::NAMED => {}
                class::STYLE if r.tag == style::RULE => {
                    if let Some(Some(s)) = self.js.things.get(r.id as usize) {
                        s.thing.trace(m);
                    }
                }
                _ => self.trace_tree(self.tree_of(NodeId::from_index(r.id as usize)), m),
            }
        }
    }

    /// Gives back what is not in use any more.
    pub(crate) fn sweep(&mut self, alive: &dyn Fn(Value) -> bool) {
        for (i, s) in self.js.things.iter_mut().enumerate() {
            if s.as_ref().is_some_and(|s| !alive(s.wrapper)) {
                *s = None;
                self.js.free.push(i as u32);
                self.js.listeners.remove_all(Owner::Thing(i as u32));
            }
        }
        for w in &mut self.js.wrappers {
            if !w.is_uninit() && !alive(*w) {
                *w = Value::UNINIT;
            }
        }
        // Styles and layout must not hear of nodes that are gone.
        self.update_styles();
        self.update_boxes();
        let mut kept = std::mem::take(&mut *self.js.seen.borrow_mut());
        kept.extend(self.pinned().into_iter().map(|n| self.tree_of(n)));
        let mut dead = Vec::new();
        for n in (0..self.doc.capacity()).map(NodeId::from_index) {
            let node = self.doc.node(n);
            if node.parent.is_none()
                && n != Document::ROOT
                && !matches!(node.data, Data::Free)
                && !kept.contains(&n)
                && !kept.contains(&self.tree_of(n))
            {
                dead.push(n);
            }
        }
        // Lists for this version could contain nodes whose numbers are given to others now.
        self.doc.version += u64::from(!dead.is_empty());
        for top in dead {
            if matches!(self.doc.node(top).data, Data::Free) {
                continue;
            }
            for n in self.doc.release(top, &|c| kept.contains(&c)) {
                self.forget(n);
            }
        }
    }

    /// Drops what belongs to a node that is gone.
    fn forget(&mut self, n: NodeId) {
        if let Some(w) = self.js.wrappers.get_mut(n.index()) {
            *w = Value::UNINIT;
        }
        self.js.listeners.remove_all(Owner::Node(n));
        self.js.canvases.remove(n);
        observers::forget(&mut self.js, n);
        self.js.file_lists.remove(&n);
        self.js.custom.remove(n);
        self.js.return_values.remove(&n);
        self.js.documents.remove(&n);
        self.js.scroll_ends.remove(&n);
        self.forms.remove(n);
        self.load.started.remove(&n);
        if let Some(u) = self.res.shown.remove(&n)
            && let Some(i) = self.res.images.get_mut(&u)
        {
            i.users.retain(|u| *u != n);
        }
        self.res.density.remove(&n);
        self.scroll.remove(&n);
    }
}

// ---- wrappers ------------------------------------------------------------------------------

/// The object for a node.
pub(crate) fn wrap(vm: &mut Vm, node: NodeId) -> Value {
    if let Some(w) = page(vm).js.wrappers.get(node.index()).filter(|w| !w.is_uninit()) {
        return *w;
    }
    let proto = node_proto(vm, node);
    wrap_with(vm, node, proto)
}

pub(crate) fn wrap_with(vm: &mut Vm, node: NodeId, proto: ObjId) -> Value {
    let is_owner = |d: &Document| [names::FORM, names::SELECT].iter().any(|n| d.is_element(node, *n));
    let class = if is_owner(&page(vm).doc) { class::OWNER } else { class::NODE };
    let r = HostRef { class, tag: 0, id: node.index() as u32 };
    let w = Value::object(vm.new_host_object(proto, r));
    vm.heap.charge(100);
    let js = &mut page(vm).js;
    if js.wrappers.len() <= node.index() {
        js.wrappers.resize(node.index() + 1, Value::UNINIT);
    }
    js.wrappers[node.index()] = w;
    w
}

pub(crate) fn has_wrapper(vm: &mut Vm, node: NodeId) -> bool {
    page(vm).js.wrappers.get(node.index()).is_some_and(|w| !w.is_uninit())
}

pub(crate) fn wrap_opt(vm: &mut Vm, node: Option<NodeId>) -> Value {
    node.map_or(Value::NULL, |n| wrap(vm, n))
}

pub(crate) fn wrap_all(vm: &mut Vm, nodes: &[NodeId]) -> Value {
    let all = nodes.iter().map(|n| wrap(vm, *n)).collect();
    vm.new_array(all)
}

fn node_proto(vm: &mut Vm, node: NodeId) -> ObjId {
    let p = page(vm);
    let name = match &p.doc.node(node).data {
        Data::Document => "HTMLDocument",
        Data::Doctype => "DocumentType",
        Data::Fragment if p.js.is_parsed_document(node) => "Document",
        Data::Fragment => "DocumentFragment",
        Data::Text(_) => "Text",
        Data::Comment(_) | Data::Free => "Comment",
        Data::Element(e) => {
            let key = (e.namespace, e.name);
            if let Some(p) = p.js.element_protos.get(&key) {
                return *p;
            }
            let name = html::interface_of(key.0, key.1);
            let proto = p.js.protos[name];
            p.js.element_protos.insert(key, proto);
            return proto;
        }
    };
    p.js.protos[name]
}

pub(crate) fn proto(vm: &mut Vm, name: &str) -> ObjId {
    match page(vm).js.protos.get(name) {
        Some(p) => *p,
        None => panic!("there is no interface {name}"),
    }
}

/// Makes an object that stands for a part of a node.
pub(crate) fn part_of(vm: &mut Vm, node: NodeId, class: u16, tag: u16, interface: &str) -> Value {
    let proto = proto(vm, interface);
    Value::object(vm.new_host_object(proto, HostRef { class, tag, id: node.index() as u32 }))
}

/// Makes an object with data on this side.
pub(crate) fn new_thing(vm: &mut Vm, proto: ObjId, thing: impl Thing) -> Value {
    new_thing_of(vm, class::THING, proto, thing)
}

pub(crate) fn new_thing_of(vm: &mut Vm, class: u16, proto: ObjId, thing: impl Thing) -> Value {
    // The number is needed for the object and the other way round.
    let id = page(vm).js.add_thing(Value::UNINIT, Box::new(thing));
    let o = Value::object(vm.new_host_object(proto, HostRef { class, tag: 0, id }));
    vm.heap.charge(64);
    if let Some(Some(s)) = page(vm).js.things.get_mut(id as usize) {
        s.wrapper = o;
    }
    o
}

/// The number of a thing.
pub(crate) fn thing_id(vm: &Vm, v: Value) -> Option<u32> {
    vm.host_ref(v).filter(|r| matches!(r.class, class::THING | class::LIST)).map(|r| r.id)
}

/// The data of an object, if it is of the right kind.
pub(crate) fn as_thing<T: Thing>(vm: &mut Vm, v: Value) -> Option<&mut T> {
    let id = thing_id(vm, v)?;
    page(vm).js.thing(id)
}

/// The data of `this`.
pub(crate) fn this_thing<T: Thing>(vm: &mut Vm, args: Args) -> JsResult<&mut T> {
    let this = args.this(vm);
    if as_thing::<T>(vm, this).is_none() {
        return illegal(vm);
    }
    Ok(as_thing(vm, this).expect("was just checked"))
}

pub(crate) fn thing_wrapper(vm: &mut Vm, id: u32) -> Value {
    page(vm).js.things.get(id as usize).and_then(|s| s.as_ref()).map_or(Value::NULL, |s| s.wrapper)
}

#[cold]
pub(crate) fn illegal<T>(vm: &mut Vm) -> JsResult<T> {
    vm.type_error("Illegal invocation")
}

// ---- arguments -----------------------------------------------------------------------------

/// The node that a value stands for.
pub(crate) fn as_node(vm: &Vm, v: Value) -> Option<NodeId> {
    vm.host_ref(v).filter(|r| matches!(r.class, class::NODE | class::OWNER)).map(|r| NodeId::from_index(r.id as usize))
}

pub(crate) fn this_node(vm: &mut Vm, args: Args) -> JsResult<NodeId> {
    match as_node(vm, args.this(vm)) {
        Some(n) => Ok(n),
        None => illegal(vm),
    }
}

/// The node of an object made by [`part_of`].
pub(crate) fn this_part(vm: &mut Vm, args: Args, class: u16) -> JsResult<(NodeId, u16)> {
    match vm.host_ref(args.this(vm)).filter(|r| r.class == class) {
        Some(r) => Ok((NodeId::from_index(r.id as usize), r.tag)),
        None => illegal(vm),
    }
}

pub(crate) fn node_arg(vm: &mut Vm, args: Args, i: usize) -> JsResult<NodeId> {
    match as_node(vm, args.get(vm, i)) {
        Some(n) => Ok(n),
        None => vm.type_error(format!("parameter {} is not of type 'Node'.", i + 1)),
    }
}

pub(crate) fn opt_node_arg(vm: &mut Vm, args: Args, i: usize) -> JsResult<Option<NodeId>> {
    if args.get(vm, i).is_nullish() { Ok(None) } else { node_arg(vm, args, i).map(Some) }
}

pub(crate) fn text_arg(vm: &mut Vm, args: Args, i: usize) -> JsResult<String> {
    if i >= args.len() {
        return vm.type_error(format!("{} arguments required, but only {} present.", i + 1, args.len()));
    }
    let v = args.get(vm, i);
    vm.to_text(v)
}

/// An argument that can be left out.
pub(crate) fn opt_text_arg(vm: &mut Vm, args: Args, i: usize) -> JsResult<Option<String>> {
    let v = args.get(vm, i);
    if v.is_undefined() { Ok(None) } else { vm.to_text(v).map(Some) }
}

pub(crate) fn num_arg(vm: &mut Vm, args: Args, i: usize) -> JsResult<f64> {
    let v = args.get(vm, i);
    vm.to_num(v)
}

/// A number that can be left out.
pub(crate) fn opt_num_arg(vm: &mut Vm, args: Args, i: usize, default: f64) -> JsResult<f64> {
    let v = args.get(vm, i);
    if v.is_undefined() { Ok(default) } else { vm.to_num(v) }
}

pub(crate) fn bool_arg(vm: &mut Vm, args: Args, i: usize) -> bool {
    let v = args.get(vm, i);
    vm.truthy(v)
}

/// The text of a name that is used over and over.
pub(crate) fn name_value(vm: &mut Vm, s: &str) -> Value {
    Value::string(vm.heap.intern_str(s))
}

/// A property of an object with options, or `undefined` without one.
pub(crate) fn option(vm: &mut Vm, options: Value, name: &str) -> R {
    if options.is_object() { vm.get_str(options, name) } else { Ok(Value::UNDEFINED) }
}

pub(crate) fn text_option(vm: &mut Vm, options: Value, name: &str) -> JsResult<Option<String>> {
    let v = option(vm, options, name)?;
    if v.is_undefined() { Ok(None) } else { vm.to_text(v).map(Some) }
}

pub(crate) fn num_option(vm: &mut Vm, options: Value, name: &str, default: f64) -> JsResult<f64> {
    let v = option(vm, options, name)?;
    if v.is_undefined() { Ok(default) } else { vm.to_num(v) }
}

// ---- errors ----------------------------------------------------------------------------------

/// Makes a `DOMException`.
#[cold]
pub(crate) fn dom_error(vm: &mut Vm, name: &str, message: &str) -> Throw {
    let t = vm.throw(ErrorType::Error, message);
    if let Some(o) = t.0.as_object() {
        let proto = proto(vm, "DOMException");
        vm.heap.set_proto(o, Some(proto));
        for (key, text) in [("name", name.to_string()), ("stack", format!("{name}: {message}"))] {
            let old = vm.heap.key(key);
            let mut text = text;
            // Keeps where it happened.
            if key == "stack"
                && let Some(s) = vm.heap.get_own(o, old).and_then(|p| p.value.as_string())
            {
                let s = vm.heap.str_to_rust(s);
                if let Some(i) = s.find("\n    at ") {
                    text.push_str(&s[i..]);
                }
            }
            let v = vm.str(&text);
            vm.heap.define(o, old, v, attr::HIDDEN);
        }
    }
    t
}

/// Tells the page about an exception that nothing has caught.
pub(crate) fn report(vm: &mut Vm, t: Throw) {
    let text = vm.describe_error(t.0);
    if t.0.is_uninit() {
        // Interrupted by the application.
        vm.interrupt_flag().store(false, std::sync::atomic::Ordering::Relaxed);
        page(vm).log(LogLevel::Error, &text);
        return;
    }
    if !events::fire_error(vm, t.0, &text) {
        page(vm).log(LogLevel::Error, &format!("Uncaught {text}"));
    }
}

/// Calls a function of a script; exceptions are reported.
pub(crate) fn call_reporting(vm: &mut Vm, f: Value, this: Value, args: &[Value]) -> Option<Value> {
    match vm.call_open(f, this, args) {
        Ok(v) => Some(v),
        Err(t) => {
            report(vm, t);
            None
        }
    }
}

// ---- between scripts -------------------------------------------------------------------------

/// Does what has to be done after a script has run: calls the functions that wait for
/// promises, tells observers, runs scripts that were added.
pub(crate) fn checkpoint(vm: &mut Vm) {
    for _ in 0..10_000 {
        if let Err(t) = vm.run_jobs() {
            report(vm, t);
        }
        for (promise, reason) in vm.take_rejections() {
            let text = vm.describe_error(reason);
            if !events::fire_rejection(vm, Value::object(promise), reason) {
                page(vm).log(LogLevel::Error, &format!("Uncaught (in promise) {text}"));
            }
        }
        for e in vm.take_uncaught() {
            report(vm, Throw(e));
        }
        style::take_adopted(vm);
        page(vm).absorb();
        let mut more = load::run_found(vm);
        more |= html::upgrade(vm);
        more |= observers::deliver_mutations(vm);
        more |= html::toggles(vm);
        if !more && !vm.has_jobs() {
            break;
        }
    }
    vm.end_interrupt();
    vm.collect_if_needed();
}

pub(crate) fn fire_later(vm: &mut Vm, event: Later) {
    page(vm).js.later.push(event);
}

/// Sends an event later, but not twice.
pub(crate) fn fire_later_once(p: &mut Page, n: NodeId, kind: &'static str) {
    if !p.js.later.iter().any(|l| matches!(l, Later::Simple(o, k) if *o == n && *k == kind)) {
        p.js.later.push(Later::Simple(n, kind));
    }
}

/// Tells images whether they have been loaded.
pub(crate) fn flush_image_events(vm: &mut Vm) {
    for n in std::mem::take(&mut page(vm).js.loaded_images) {
        let p = page(vm);
        if p.doc.element(n).is_none() {
            continue;
        }
        let Some(i) = p.res.shown.get(&n).and_then(|u| p.res.images.get(u)) else { continue };
        let name = match i.look {
            crate::resources::Look::Loading => continue,
            crate::resources::Look::Failed => "error",
            _ => "load",
        };
        html::image_settled(vm, n, name == "load");
        events::fire_simple(vm, Owner::Node(n), name);
        checkpoint(vm);
    }
}

// ---- interfaces ------------------------------------------------------------------------------

pub(crate) type Property = (&'static str, NativeFn, Option<NativeFn>);

fn illegal_constructor(vm: &mut Vm, _: Args) -> R {
    vm.type_error("Illegal constructor")
}

/// Defines an interface with its constructor and returns the prototype.
pub(crate) fn interface(
    vm: &mut Vm,
    name: &'static str,
    parent: Option<&'static str>,
    constructor: Option<(u8, NativeFn)>,
) -> ObjId {
    let above = match parent {
        Some(p) => page(vm).js.protos[p],
        None => vm.realm.object_proto,
    };
    let proto = vm.heap.new_object(Some(above), tb_js::Kind::Ordinary);
    let (len, f) = constructor.unwrap_or((0, illegal_constructor));
    let c = vm.constructor(name, len, f, proto);
    if parent.is_some() {
        let key = vm.heap.key("constructor");
        if let Some(p) = vm.heap.get_own(above, key).and_then(|p| p.value.as_object()) {
            vm.heap.set_proto(c, Some(p));
        }
    }
    vm.tag(proto, name);
    page(vm).js.protos.insert(name, proto);
    proto
}

pub(crate) fn properties(vm: &mut Vm, target: ObjId, list: &[Property]) {
    for (name, get, set) in list {
        vm.accessor(target, name, *get, *set, attr::ALL);
    }
}

/// Constants of an interface, which are found at its constructor as well.
pub(crate) fn constants(vm: &mut Vm, proto: ObjId, list: &[(&str, i32)]) {
    let key = vm.heap.key("constructor");
    let c = vm.heap.get_own(proto, key).and_then(|p| p.value.as_object());
    for (name, v) in list {
        let key = vm.heap.key(name);
        for o in [Some(proto), c].into_iter().flatten() {
            vm.heap.define(o, key, Value::int(*v), attr::E);
        }
    }
}

/// Sets a property of a plain object.
pub(crate) fn put(vm: &mut Vm, o: ObjId, name: &str, v: Value) {
    let key = vm.heap.key(name);
    vm.heap.define(o, key, v, attr::ALL);
}

pub(crate) fn plain_object(vm: &mut Vm, list: &[(&str, Value)]) -> Value {
    let o = vm.new_object();
    for (name, v) in list {
        put(vm, o, name, *v);
    }
    Value::object(o)
}

/// The text of a property name, for hooks. Symbols have none.
pub(crate) fn key_text(vm: &mut Vm, key: PropKey) -> Option<String> {
    match key {
        PropKey::Name(n) if n.is_symbol() => None,
        k => Some(vm.heap.key_to_string(k)),
    }
}

/// Makes everything that scripts find on a page.
pub(crate) fn install(vm: &mut Vm) {
    let plain = |name| HostClass { name, ..HostClass::default() };
    let classes = [
        (class::NODE, plain("Node")),
        (class::THING, plain("Object")),
        (class::STYLE, style::CLASS),
        (class::DATASET, element::DATASET),
        (class::CLASSES, element::CLASSES),
        (class::ATTRIBUTES, element::ATTRIBUTES),
        (class::LIST, lists::CLASS),
        (class::STORAGE, window::STORAGE),
        (class::NAMED, window::NAMED),
        (class::OWNER, lists::OWNER),
    ];
    for (n, c) in classes {
        let got = vm.register_class(c);
        assert_eq!(got, n, "classes are registered in order");
    }
    let error = vm.realm.error_protos[ErrorType::Error as usize];
    page(vm).js.protos.insert("Error", error);
    events::install(vm);
    node::install(vm);
    lists::install(vm);
    element::install(vm);
    html::install(vm);
    svg::install(vm);
    style::install(vm);
    document::install(vm);
    range::install(vm);
    observers::install(vm);
    animation::install(vm);
    canvas::install(vm);
    fonts::install(vm);
    window::install(vm);
    hosting::install(vm);
    fetch::install(vm);
    window::run_prelude(vm);
}
