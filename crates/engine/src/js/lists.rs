//! Lists of nodes that follow the document.

use super::{R, Thing, class, interface, key_text, new_thing_of, page, proto, this_thing, wrap, wrap_opt};
use crate::forms;
use crate::page::Page;
use std::collections::VecDeque;
use std::rc::Rc;
use tb_dom::{Atom, Data, Document, NodeId, names};
use tb_js::{Args, HostClass, HostRef, JsResult, PropKey, Value, Vm};

/// What a list holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Members {
    /// All child nodes.
    Nodes,
    /// Child elements.
    Children,
    /// Elements inside with a name; the empty name stands for all of them.
    Tag(Atom),
    /// Elements in the document of a kind.
    Forms,
    Images,
    Links,
    Scripts,
    /// Controls of a form or a fieldset.
    Controls,
    Options,
    Selected,
    Rows,
    Bodies,
    Cells,
    /// The labels of a control.
    Labels,
}

/// A list with the state of the document that it was made for.
pub(crate) struct List {
    top: NodeId,
    members: Members,
    /// Elements must have all of them.
    classes: Vec<Atom>,
    version: u64,
    nodes: Rc<[NodeId]>,
}

/// Lists that have been needed recently. Scripts often ask for the same one again and again, as in
/// `for (let i = 0; i < e.children.length; i++) e.children[i]`, and get another object each time.
#[derive(Default)]
pub(crate) struct Recent(VecDeque<List>);

impl Thing for List {
    fn nodes(&self, out: &mut Vec<NodeId>) {
        out.push(self.top);
    }
}

/// Finds the members of a list.
pub(crate) fn find(p: &Page, top: NodeId, members: Members, classes: &[Atom]) -> Vec<NodeId> {
    let d = &p.doc;
    let named = |n: &NodeId, names: &[Atom]| names.iter().any(|t| d.is_element(*n, *t));
    let children = |t: &[Atom]| d.element_children(top).filter(|n| named(n, t)).collect::<Vec<_>>();
    match members {
        Members::Nodes => d.children(top).collect(),
        Members::Children => d.element_children(top).collect(),
        Members::Tag(name) => {
            let all = name == names::EMPTY;
            let fits = |n: &NodeId| {
                d.element(*n).is_some_and(|e| (all || e.name == name) && classes.iter().all(|c| e.classes.contains(c)))
            };
            d.descendants(top).filter(fits).collect()
        }
        Members::Forms => d.descendants(top).filter(|n| named(n, &[names::FORM])).collect(),
        Members::Images => d.descendants(top).filter(|n| named(n, &[names::IMG])).collect(),
        Members::Scripts => d.descendants(top).filter(|n| named(n, &[names::SCRIPT])).collect(),
        Members::Links => d
            .descendants(top)
            .filter(|n| named(n, &[names::A, names::AREA]) && d.has_attribute(*n, names::HREF))
            .collect(),
        Members::Controls if d.is_element(top, names::FORM) => listed(d, top),
        Members::Controls => d.descendants(top).filter(|n| is_listed(d, *n)).collect(),
        Members::Options => forms::options(d, top),
        Members::Selected => {
            forms::options(d, top).into_iter().filter(|o| d.has_state(*o, tb_dom::state::CHECKED)).collect()
        }
        Members::Rows if d.is_element(top, names::TABLE) => {
            // Those of the head come first, those of the foot last.
            let mut out = [Vec::new(), Vec::new(), Vec::new()];
            for c in d.element_children(top) {
                let i = if d.is_element(c, names::THEAD) {
                    0
                } else if d.is_element(c, names::TFOOT) {
                    2
                } else {
                    1
                };
                if d.is_element(c, names::TR) {
                    out[1].push(c);
                } else if named(&c, &[names::THEAD, names::TBODY, names::TFOOT]) {
                    out[i].extend(d.element_children(c).filter(|r| named(r, &[names::TR])));
                }
            }
            out.concat()
        }
        Members::Rows => children(&[names::TR]),
        Members::Bodies => children(&[names::TBODY]),
        Members::Cells => children(&[names::TD, names::TH]),
        Members::Labels => {
            let id = d.element(top).and_then(|e| e.id());
            let root = d.root_of(top);
            let fits = |n: &NodeId| {
                d.is_element(*n, names::LABEL)
                    && match d.attribute(*n, names::FOR) {
                        Some(f) => id == Some(f),
                        None => crate::input::labelled(d, *n) == Some(top),
                    }
            };
            d.descendants(root).filter(fits).collect()
        }
    }
}

/// Whether an element is among those of `form.elements`.
pub(crate) fn is_listed(d: &Document, n: NodeId) -> bool {
    let list = [names::BUTTON, names::FIELDSET, names::INPUT, names::OUTPUT, names::SELECT, names::TEXTAREA];
    list.iter().any(|t| d.is_element(n, *t))
}

/// Makes a list that stays up to date.
pub(crate) fn live(vm: &mut Vm, top: NodeId, members: Members) -> Value {
    live_with(vm, top, members, Vec::new())
}

pub(crate) fn live_with(vm: &mut Vm, top: NodeId, members: Members, classes: Vec<Atom>) -> Value {
    let name = match members {
        Members::Nodes | Members::Labels => "NodeList",
        Members::Options => "HTMLOptionsCollection",
        Members::Controls => "HTMLFormControlsCollection",
        _ => "HTMLCollection",
    };
    let proto = proto(vm, name);
    new_thing_of(vm, class::LIST, proto, List { top, members, classes, version: u64::MAX, nodes: Rc::default() })
}

/// Makes a list that does not change.
pub(crate) fn fixed(vm: &mut Vm, nodes: &[NodeId]) -> Value {
    let v = super::wrap_all(vm, nodes);
    let proto = proto(vm, "NodeList");
    if let Some(o) = v.as_object() {
        vm.heap.set_proto(o, Some(proto));
    }
    v
}

/// The members of a list as they are now.
fn members(vm: &mut Vm, id: u32) -> Rc<[NodeId]> {
    let p = page(vm);
    let version = p.doc.version;
    let Some(l) = p.js.thing::<List>(id) else { return Rc::default() };
    if l.version == version && l.members != Members::Selected {
        return l.nodes.clone();
    }
    let (top, members, classes) = (l.top, l.members, l.classes.clone());
    let nodes = now(p, top, members, &classes);
    if let Some(l) = p.js.thing::<List>(id) {
        (l.nodes, l.version) = (nodes.clone(), version);
    }
    nodes
}

/// Finds the members of a list, unless that has just been done.
pub(crate) fn now(p: &mut Page, top: NodeId, members: Members, classes: &[Atom]) -> Rc<[NodeId]> {
    let version = p.doc.version;
    // The version does not say what is selected.
    if members == Members::Selected {
        return find(p, top, members, classes).into();
    }
    let recent = &mut p.js.recent.0;
    if recent.front().is_some_and(|l| l.version != version) {
        recent.clear();
    }
    if let Some(l) = recent.iter().find(|l| l.top == top && l.members == members && *l.classes == *classes) {
        return l.nodes.clone();
    }
    let nodes: Rc<[NodeId]> = find(p, top, members, classes).into();
    let recent = &mut p.js.recent.0;
    recent.truncate(7);
    recent.push_front(List { top, members, classes: classes.to_vec(), version, nodes: nodes.clone() });
    nodes
}

/// The controls of a form or the options of a select element.
fn parts(p: &mut Page, top: NodeId) -> Rc<[NodeId]> {
    let members = if p.doc.is_element(top, names::FORM) { Members::Controls } else { Members::Options };
    now(p, top, members, &[])
}

/// The elements of a collection with a name.
fn named(vm: &mut Vm, id: u32, name: &str) -> Vec<NodeId> {
    if name.is_empty() {
        return Vec::new();
    }
    let nodes = members(vm, id);
    let d = &page(vm).doc;
    let fits = |n: &NodeId| {
        matches!(&d.node(*n).data, Data::Element(e)
            if e.id().is_some_and(|i| **i == *name) || e.attribute(names::NAME).is_some_and(|i| **i == *name))
    };
    nodes.iter().copied().filter(fits).collect()
}

fn get(vm: &mut Vm, r: HostRef, key: PropKey) -> JsResult<Option<Value>> {
    if let PropKey::Index(i) = key {
        let n = members(vm, r.id).get(i as usize).copied();
        return Ok(n.map(|n| wrap(vm, n)));
    }
    let Some(text) = key_text(vm, key) else { return Ok(None) };
    if text == "length" {
        return Ok(Some(Value::num(members(vm, r.id).len() as f64)));
    }
    let Some(l) = page(vm).js.thing::<List>(r.id) else { return Ok(None) };
    let members = l.members;
    if matches!(members, Members::Nodes | Members::Labels) {
        return Ok(None);
    }
    let own = proto(vm, "HTMLFormControlsCollection");
    if vm.has_property(own, key)? || text == "selectedIndex" || text == "add" {
        return Ok(None);
    }
    let found = named(vm, r.id, &text);
    Ok(match found[..] {
        [] => None,
        // Radio buttons with the same name.
        [_, _, ..] if members == Members::Controls => Some(radio_list(vm, &found)),
        [n, ..] => Some(wrap(vm, n)),
    })
}

/// Forms have their controls as properties, by number and by name, select elements their options by number.
pub(crate) const OWNER: HostClass =
    HostClass { name: "HTMLElement", get: Some(owned), set: None, delete: None, keys: Some(owned_keys) };

fn owned(vm: &mut Vm, r: HostRef, key: PropKey) -> JsResult<Option<Value>> {
    let top = NodeId::from_index(r.id as usize);
    match key {
        PropKey::Index(i) => {
            let n = parts(page(vm), top).get(i as usize).copied();
            Ok(n.map(|n| wrap(vm, n)))
        }
        _ if !page(vm).doc.is_element(top, names::FORM) => Ok(None),
        key => {
            let Some(text) = key_text(vm, key).filter(|t| !t.is_empty()) else { return Ok(None) };
            if !page(vm).doc.may_name_control(&text) {
                return Ok(None);
            }
            let all = parts(page(vm), top);
            let d = &page(vm).doc;
            let fits =
                |n: &NodeId| [names::ID, names::NAME].iter().any(|a| d.attribute(*n, *a).is_some_and(|v| **v == *text));
            let found: Vec<_> = all.iter().copied().filter(fits).collect();
            Ok(match found[..] {
                [] => None,
                [n] => Some(wrap(vm, n)),
                _ => Some(radio_list(vm, &found)),
            })
        }
    }
}

fn owned_keys(vm: &mut Vm, r: HostRef) -> Vec<PropKey> {
    let top = NodeId::from_index(r.id as usize);
    (0..parts(page(vm), top).len() as u32).map(PropKey::Index).collect()
}

/// The controls that scripts find in a form, which are all but pictures.
fn listed(d: &Document, form: NodeId) -> Vec<NodeId> {
    let is_picture = |n: &NodeId| {
        d.is_element(*n, names::INPUT) && d.attribute(*n, names::TYPE).is_some_and(|t| t.eq_ignore_ascii_case("image"))
    };
    forms::controls_of(d, form).into_iter().filter(|n| !is_picture(n)).collect()
}

/// Controls that share a name.
pub(crate) fn radio_list(vm: &mut Vm, nodes: &[NodeId]) -> Value {
    let v = super::wrap_all(vm, nodes);
    let proto = proto(vm, "RadioNodeList");
    if let Some(o) = v.as_object() {
        vm.heap.set_proto(o, Some(proto));
    }
    v
}

fn keys(vm: &mut Vm, r: HostRef) -> Vec<PropKey> {
    (0..members(vm, r.id).len() as u32).map(PropKey::Index).collect()
}

/// Setting `options.length` removes options or adds empty ones.
fn set(vm: &mut Vm, r: HostRef, key: PropKey, v: Value) -> JsResult<bool> {
    let Some(l) = page(vm).js.thing::<List>(r.id) else { return Ok(false) };
    let (top, options) = (l.top, l.members == Members::Options);
    if !options || key_text(vm, key).is_none_or(|k| k != "length") {
        return Ok(false);
    }
    let want = vm.to_num(v)?.clamp(0.0, 100_000.0) as usize;
    let nodes = members(vm, r.id);
    let p = page(vm);
    for n in nodes.iter().skip(want) {
        p.doc.remove(*n);
    }
    for _ in nodes.len()..want {
        let o = p.doc.create_element(names::OPTION, tb_dom::Namespace::Html);
        let _ = p.doc.append(top, o);
    }
    Ok(true)
}

pub(crate) const CLASS: HostClass =
    HostClass { name: "HTMLCollection", get: Some(get), set: Some(set), delete: None, keys: Some(keys) };

fn item(vm: &mut Vm, args: Args) -> R {
    let i = super::num_arg(vm, args, 0)?;
    let i = if i.is_finite() { i as i64 as u32 } else { 0 };
    let this = args.this(vm);
    let v = vm.get(this, PropKey::Index(i))?;
    Ok(if v.is_undefined() { Value::NULL } else { v })
}

fn named_item(vm: &mut Vm, args: Args) -> R {
    this_thing::<List>(vm, args)?;
    let name = super::text_arg(vm, args, 0)?;
    let this = args.this(vm);
    let Some(id) = super::thing_id(vm, this) else { return Ok(Value::NULL) };
    let found = named(vm, id, &name);
    let controls = page(vm).js.thing::<List>(id).is_some_and(|l| l.members == Members::Controls);
    if controls && found.len() > 1 {
        return Ok(radio_list(vm, &found));
    }
    Ok(wrap_opt(vm, found.first().copied()))
}

fn radio_value(vm: &mut Vm, args: Args) -> R {
    let this = args.this(vm);
    for v in vm.iterate_to_vec(this)? {
        if let Some(n) = super::as_node(vm, v)
            && page(vm).doc.has_state(n, tb_dom::state::CHECKED)
        {
            return vm.get_str(v, "value");
        }
    }
    Ok(super::name_value(vm, ""))
}

fn set_radio_value(vm: &mut Vm, args: Args) -> R {
    let want = args.get(vm, 0);
    let want = Value::string(vm.to_str(want)?);
    let this = args.this(vm);
    for v in vm.iterate_to_vec(this)? {
        let value = vm.get_str(v, "value")?;
        if vm.strict_eq(value, want) {
            let key = vm.heap.key("checked");
            vm.set(v, key, Value::TRUE)?;
            break;
        }
    }
    Ok(Value::UNDEFINED)
}

/// Adds an option in front of another one.
pub(crate) fn add_option(vm: &mut Vm, select: NodeId, args: Args) -> R {
    let n = super::node_arg(vm, args, 0)?;
    let v = args.get(vm, 1);
    let before = match super::as_node(vm, v) {
        Some(b) => Some(b),
        None if v.is_nullish() => None,
        None => {
            let i = vm.to_num(v)?;
            let all = forms::options(&page(vm).doc, select);
            if i >= 0.0 { all.get(i as usize).copied() } else { None }
        }
    };
    let parent = before.and_then(|b| page(vm).doc.parent(b)).unwrap_or(select);
    super::node::insert(vm, parent, n, before)?;
    Ok(Value::UNDEFINED)
}

pub(crate) fn install(vm: &mut Vm) {
    let list = interface(vm, "NodeList", None, None);
    super::element::iterable(vm, list, &["forEach", "entries", "keys", "values"]);
    vm.methods(list, &[("item", 1, item)]);
    let radio = interface(vm, "RadioNodeList", Some("NodeList"), None);
    super::properties(vm, radio, &[("value", radio_value, Some(set_radio_value))]);
    let c = interface(vm, "HTMLCollection", None, None);
    super::element::iterable(vm, c, &[]);
    vm.methods(c, &[("item", 1, item), ("namedItem", 1, named_item)]);
    interface(vm, "HTMLFormControlsCollection", Some("HTMLCollection"), None);
    let options = interface(vm, "HTMLOptionsCollection", Some("HTMLCollection"), None);
    vm.methods(
        options,
        &[
            ("add", 1, |vm, args| {
                let top = this_thing::<List>(vm, args)?.top;
                add_option(vm, top, args)
            }),
            ("remove", 1, |vm, args| {
                let top = this_thing::<List>(vm, args)?.top;
                let i = super::num_arg(vm, args, 0)?;
                let p = page(vm);
                if let Some(n) = forms::options(&p.doc, top).get(i.max(0.0) as usize).copied() {
                    p.doc.remove(n);
                }
                Ok(Value::UNDEFINED)
            }),
        ],
    );
    super::properties(
        vm,
        options,
        &[(
            "selectedIndex",
            |vm, args| {
                let top = this_thing::<List>(vm, args)?.top;
                Ok(Value::int(super::html::selected_index(vm, top)))
            },
            Some(|vm, args| {
                let top = this_thing::<List>(vm, args)?.top;
                super::html::set_selected_index(vm, top, args)
            }),
        )],
    );
}
