//! Elements: attributes, classes, markup, geometry and scrolling.

use super::{
    R, Thing, class, dom_error, interface, key_text, lists, name_value, new_thing, node, num_arg, option, page,
    part_of, plain_object, properties, proto, text_arg, this_node, this_part, this_thing, wrap_opt,
};
use crate::load;
use crate::page::{Align, Page};
use std::rc::Rc;
use tb_css::selector;
use tb_css::types::Position;
use tb_dom::{Atom, Document, Element, Namespace, NodeId, names, split_classes};
use tb_gfx::Rect;
use tb_js::{Args, HostClass, HostRef, JsResult, ObjId, PropKey, Value, Vm};
use tb_layout::BoxId;

// ---- attributes --------------------------------------------------------------------------------

/// The name of an attribute as the element has it: in small letters for HTML.
fn attribute_name(vm: &mut Vm, n: NodeId, name: &str) -> Option<Atom> {
    let html = page(vm).doc.element(n).is_some_and(|e| e.namespace == Namespace::Html);
    if html && name.bytes().any(|b| b.is_ascii_uppercase()) {
        Atom::find(&name.to_ascii_lowercase())
    } else {
        Atom::find(name)
    }
}

/// Like [`attribute_name`], but for one that is about to be set.
fn new_name(vm: &mut Vm, n: NodeId, name: &str) -> JsResult<Atom> {
    let bad = |b: u8| b.is_ascii_whitespace() || matches!(b, 0 | b'/' | b'>' | b'=');
    if name.is_empty() || name.bytes().any(bad) {
        let m = format!("'{name}' is not a valid attribute name.");
        return Err(dom_error(vm, "InvalidCharacterError", &m));
    }
    let html = page(vm).doc.element(n).is_some_and(|e| e.namespace == Namespace::Html);
    Ok(if html { Atom::new(&name.to_ascii_lowercase()) } else { Atom::new(name) })
}

fn get_attribute(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = text_arg(vm, args, 0)?;
    let Some(name) = attribute_name(vm, n, &name) else { return Ok(Value::NULL) };
    match page(vm).doc.attribute(n, name).cloned() {
        Some(v) => Ok(vm.str(&v)),
        None => Ok(Value::NULL),
    }
}

fn set_attribute(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = text_arg(vm, args, 0)?;
    let value = text_arg(vm, args, 1)?;
    let name = new_name(vm, n, &name)?;
    page(vm).doc.set_attribute(n, name, value);
    Ok(Value::UNDEFINED)
}

fn has_attribute(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = text_arg(vm, args, 0)?;
    let name = attribute_name(vm, n, &name);
    Ok(Value::bool(name.is_some_and(|a| page(vm).doc.has_attribute(n, a))))
}

fn remove_attribute(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = text_arg(vm, args, 0)?;
    if let Some(a) = attribute_name(vm, n, &name) {
        page(vm).doc.remove_attribute(n, a);
    }
    Ok(Value::UNDEFINED)
}

fn toggle_attribute(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = text_arg(vm, args, 0)?;
    let name = new_name(vm, n, &name)?;
    let force = args.get(vm, 1);
    let has = page(vm).doc.has_attribute(n, name);
    let want = if force.is_undefined() { !has } else { vm.truthy(force) };
    if want && !has {
        page(vm).doc.set_attribute(n, name, "");
    } else if !want && has {
        page(vm).doc.remove_attribute(n, name);
    }
    Ok(Value::bool(want))
}

fn attribute_names(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let all: Vec<Atom> = page(vm).doc.element(n).map_or(Vec::new(), |e| e.attributes.iter().map(|a| a.name).collect());
    let all = all.into_iter().map(|a| name_value(vm, a.as_str())).collect();
    Ok(vm.new_array(all))
}

fn has_attributes(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(Value::bool(page(vm).doc.element(n).is_some_and(|e| !e.attributes.is_empty())))
}

/// The attribute that a name without its prefix stands for.
fn by_local_name(e: &Element, name: &str) -> Option<Atom> {
    let local = |a: &str| a.split_once(':').map_or(a == name, |p| p.1 == name);
    e.attributes.iter().map(|a| a.name).find(|a| local(a.as_str()))
}

fn get_attribute_ns(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = text_arg(vm, args, 1)?;
    let d = &page(vm).doc;
    let found = d.element(n).and_then(|e| e.attribute(by_local_name(e, &name)?)).cloned();
    match found {
        Some(v) => Ok(vm.str(&v)),
        None => Ok(Value::NULL),
    }
}

fn has_attribute_ns(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = text_arg(vm, args, 1)?;
    Ok(Value::bool(page(vm).doc.element(n).is_some_and(|e| by_local_name(e, &name).is_some())))
}

fn set_attribute_ns(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = text_arg(vm, args, 1)?;
    let value = text_arg(vm, args, 2)?;
    let _ = new_name(vm, n, &name)?;
    page(vm).doc.set_attribute(n, Atom::new(&name), value);
    Ok(Value::UNDEFINED)
}

fn remove_attribute_ns(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = text_arg(vm, args, 1)?;
    let p = page(vm);
    if let Some(a) = p.doc.element(n).and_then(|e| by_local_name(e, &name)) {
        p.doc.remove_attribute(n, a);
    }
    Ok(Value::UNDEFINED)
}

/// An attribute as an object of its own.
struct Attr {
    owner: Option<NodeId>,
    name: Atom,
    /// The value as long as there is no owner.
    value: Rc<str>,
}

impl Thing for Attr {
    fn nodes(&self, out: &mut Vec<NodeId>) {
        out.extend(self.owner);
    }
}

fn attr_object(vm: &mut Vm, owner: Option<NodeId>, name: Atom) -> Value {
    let proto = proto(vm, "Attr");
    new_thing(vm, proto, Attr { owner, name, value: "".into() })
}

pub(crate) fn create_attribute(vm: &mut Vm, args: Args) -> R {
    let name = text_arg(vm, args, 0)?.to_ascii_lowercase();
    Ok(attr_object(vm, None, Atom::new(&name)))
}

fn attr_value(vm: &mut Vm, args: Args) -> R {
    let a = this_thing::<Attr>(vm, args)?;
    let (owner, name, value) = (a.owner, a.name, a.value.clone());
    let value = owner.and_then(|n| page(vm).doc.attribute(n, name).cloned()).unwrap_or(value);
    Ok(vm.str(&value))
}

fn set_attr_value(vm: &mut Vm, args: Args) -> R {
    let value = text_arg(vm, args, 0)?;
    let a = this_thing::<Attr>(vm, args)?;
    a.value = value.as_str().into();
    if let Some(n) = a.owner {
        let name = a.name;
        page(vm).doc.set_attribute(n, name, value);
    }
    Ok(Value::UNDEFINED)
}

fn attr_name(vm: &mut Vm, args: Args) -> R {
    let name = this_thing::<Attr>(vm, args)?.name;
    Ok(name_value(vm, name.as_str()))
}

fn attr_local_name(vm: &mut Vm, args: Args) -> R {
    let name = this_thing::<Attr>(vm, args)?.name.as_str();
    Ok(name_value(vm, name.split_once(':').map_or(name, |p| p.1)))
}

fn get_attribute_node(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = text_arg(vm, args, 0)?;
    let name = attribute_name(vm, n, &name).filter(|a| page(vm).doc.has_attribute(n, *a));
    Ok(name.map_or(Value::NULL, |a| attr_object(vm, Some(n), a)))
}

fn set_attribute_node(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    let Some(a) = super::as_thing::<Attr>(vm, v) else {
        return vm.type_error("parameter 1 is not of type 'Attr'.");
    };
    let (name, value) = (a.name, a.value.clone());
    a.owner = Some(n);
    page(vm).doc.set_attribute(n, name, value);
    Ok(Value::NULL)
}

fn remove_attribute_node(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    let Some(name) = super::as_thing::<Attr>(vm, v).map(|a| a.name) else {
        return vm.type_error("parameter 1 is not of type 'Attr'.");
    };
    let value = page(vm).doc.attribute(n, name).cloned().unwrap_or_else(|| "".into());
    page(vm).doc.remove_attribute(n, name);
    if let Some(a) = super::as_thing::<Attr>(vm, v) {
        (a.owner, a.value) = (None, value);
    }
    Ok(v)
}

fn attributes(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(part_of(vm, n, class::ATTRIBUTES, 0, "NamedNodeMap"))
}

fn attributes_get(vm: &mut Vm, r: HostRef, key: PropKey) -> JsResult<Option<Value>> {
    let n = NodeId::from_index(r.id as usize);
    if let PropKey::Index(i) = key {
        let name = page(vm).doc.element(n).and_then(|e| e.attributes.get(i as usize)).map(|a| a.name);
        return Ok(name.map(|a| attr_object(vm, Some(n), a)));
    }
    let Some(text) = key_text(vm, key) else { return Ok(None) };
    if text == "length" {
        let len = page(vm).doc.element(n).map_or(0, |e| e.attributes.len());
        return Ok(Some(Value::num(len as f64)));
    }
    let own = proto(vm, "NamedNodeMap");
    if vm.has_property(own, key)? {
        return Ok(None);
    }
    let name = attribute_name(vm, n, &text).filter(|a| page(vm).doc.has_attribute(n, *a));
    Ok(name.map(|a| attr_object(vm, Some(n), a)))
}

fn attributes_keys(vm: &mut Vm, r: HostRef) -> Vec<PropKey> {
    let n = NodeId::from_index(r.id as usize);
    let len = page(vm).doc.element(n).map_or(0, |e| e.attributes.len());
    (0..len as u32).map(PropKey::Index).collect()
}

pub(crate) const ATTRIBUTES: HostClass =
    HostClass { name: "NamedNodeMap", get: Some(attributes_get), set: None, delete: None, keys: Some(attributes_keys) };

fn attributes_item(vm: &mut Vm, args: Args) -> R {
    this_part(vm, args, class::ATTRIBUTES)?;
    let v = args.get(vm, 0);
    let key = vm.to_key(v)?;
    let this = args.this(vm);
    let v = vm.get(this, key)?;
    Ok(if v.is_undefined() { Value::NULL } else { v })
}

// ---- lists of tokens ----------------------------------------------------------------------------

/// Attributes that are lists of words; the tag of a list is the place in here.
const TOKENS: [Atom; 4] = [names::CLASS, names::REL, names::FOR, names::SIZES];

pub(crate) fn token_list(vm: &mut Vm, n: NodeId, name: Atom) -> Value {
    let tag = TOKENS.iter().position(|t| *t == name).unwrap_or(0);
    part_of(vm, n, class::CLASSES, tag as u16, "DOMTokenList")
}

fn class_list(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(token_list(vm, n, names::CLASS))
}

fn tokens(vm: &mut Vm, n: NodeId, tag: u16) -> Vec<Atom> {
    let Some(e) = page(vm).doc.element(n) else { return Vec::new() };
    if tag == 0 {
        e.classes.clone()
    } else {
        e.attribute(TOKENS[tag as usize]).map_or(Vec::new(), |v| split_classes(v))
    }
}

fn write_tokens(vm: &mut Vm, n: NodeId, tag: u16, list: &[Atom]) {
    let name = TOKENS[tag as usize];
    let p = page(vm);
    if list.is_empty() && !p.doc.has_attribute(n, name) {
        return;
    }
    let text = list.iter().map(|a| a.as_str()).collect::<Vec<_>>().join(" ");
    p.doc.set_attribute(n, name, text);
}

fn token_arg(vm: &mut Vm, args: Args, i: usize) -> JsResult<Atom> {
    let t = text_arg(vm, args, i)?;
    if t.is_empty() {
        return Err(dom_error(vm, "SyntaxError", "The token provided must not be empty."));
    }
    if t.bytes().any(|b| b.is_ascii_whitespace()) {
        let m = format!("The token provided ('{t}') contains HTML space characters, which are not valid in tokens.");
        return Err(dom_error(vm, "InvalidCharacterError", &m));
    }
    Ok(Atom::new(&t))
}

fn token_args(vm: &mut Vm, args: Args) -> JsResult<Vec<Atom>> {
    (0..args.len()).map(|i| token_arg(vm, args, i)).collect()
}

fn tokens_add(vm: &mut Vm, args: Args) -> R {
    let (n, tag) = this_part(vm, args, class::CLASSES)?;
    let new = token_args(vm, args)?;
    let mut list = tokens(vm, n, tag);
    let old = list.len();
    for t in new {
        if !list.contains(&t) {
            list.push(t);
        }
    }
    if list.len() > old {
        write_tokens(vm, n, tag, &list);
    }
    Ok(Value::UNDEFINED)
}

fn tokens_remove(vm: &mut Vm, args: Args) -> R {
    let (n, tag) = this_part(vm, args, class::CLASSES)?;
    let gone = token_args(vm, args)?;
    let mut list = tokens(vm, n, tag);
    let old = list.len();
    list.retain(|t| !gone.contains(t));
    if list.len() < old {
        write_tokens(vm, n, tag, &list);
    }
    Ok(Value::UNDEFINED)
}

fn tokens_toggle(vm: &mut Vm, args: Args) -> R {
    let (n, tag) = this_part(vm, args, class::CLASSES)?;
    let t = token_arg(vm, args, 0)?;
    let force = args.get(vm, 1);
    let mut list = tokens(vm, n, tag);
    let at = list.iter().position(|x| *x == t);
    let want = if force.is_undefined() { at.is_none() } else { vm.truthy(force) };
    match at {
        Some(i) if !want => {
            list.remove(i);
            write_tokens(vm, n, tag, &list);
        }
        None if want => {
            list.push(t);
            write_tokens(vm, n, tag, &list);
        }
        _ => {}
    }
    Ok(Value::bool(want))
}

fn tokens_replace(vm: &mut Vm, args: Args) -> R {
    let (n, tag) = this_part(vm, args, class::CLASSES)?;
    let (old, new) = (token_arg(vm, args, 0)?, token_arg(vm, args, 1)?);
    let mut list = tokens(vm, n, tag);
    let Some(i) = list.iter().position(|t| *t == old) else { return Ok(Value::FALSE) };
    list[i] = new;
    let mut seen = Vec::new();
    list.retain(|t| {
        !seen.contains(t) && {
            seen.push(*t);
            true
        }
    });
    write_tokens(vm, n, tag, &list);
    Ok(Value::TRUE)
}

fn tokens_contains(vm: &mut Vm, args: Args) -> R {
    let (n, tag) = this_part(vm, args, class::CLASSES)?;
    let t = text_arg(vm, args, 0)?;
    Ok(Value::bool(Atom::find(&t).is_some_and(|t| tokens(vm, n, tag).contains(&t))))
}

fn tokens_value(vm: &mut Vm, args: Args) -> R {
    let (n, tag) = this_part(vm, args, class::CLASSES)?;
    let text = page(vm).doc.attribute(n, TOKENS[tag as usize]).cloned().unwrap_or_else(|| "".into());
    Ok(vm.str(&text))
}

fn set_tokens_value(vm: &mut Vm, args: Args) -> R {
    let (n, tag) = this_part(vm, args, class::CLASSES)?;
    let text = text_arg(vm, args, 0)?;
    page(vm).doc.set_attribute(n, TOKENS[tag as usize], text);
    Ok(Value::UNDEFINED)
}

fn tokens_get(vm: &mut Vm, r: HostRef, key: PropKey) -> JsResult<Option<Value>> {
    let n = NodeId::from_index(r.id as usize);
    match key {
        PropKey::Index(i) => {
            let t = tokens(vm, n, r.tag).get(i as usize).copied();
            Ok(t.map(|t| name_value(vm, t.as_str())))
        }
        k if key_text(vm, k).is_some_and(|t| t == "length") => Ok(Some(Value::num(tokens(vm, n, r.tag).len() as f64))),
        _ => Ok(None),
    }
}

fn tokens_keys(vm: &mut Vm, r: HostRef) -> Vec<PropKey> {
    (0..tokens(vm, NodeId::from_index(r.id as usize), r.tag).len() as u32).map(PropKey::Index).collect()
}

pub(crate) const CLASSES: HostClass =
    HostClass { name: "DOMTokenList", get: Some(tokens_get), set: None, delete: None, keys: Some(tokens_keys) };

// ---- data attributes ------------------------------------------------------------------------------

/// From `someName` to `data-some-name`.
fn data_name(key: &str) -> String {
    let mut out = String::from("data-");
    for c in key.chars() {
        if c.is_ascii_uppercase() {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

fn data_get(vm: &mut Vm, r: HostRef, key: PropKey) -> JsResult<Option<Value>> {
    let Some(text) = key_text(vm, key) else { return Ok(None) };
    let n = NodeId::from_index(r.id as usize);
    let found = Atom::find(&data_name(&text)).and_then(|a| page(vm).doc.attribute(n, a).cloned());
    Ok(found.map(|v| vm.str(&v)))
}

fn data_set(vm: &mut Vm, r: HostRef, key: PropKey, v: Value) -> JsResult<bool> {
    let Some(text) = key_text(vm, key) else { return Ok(false) };
    let v = vm.to_text(v)?;
    page(vm).doc.set_attribute(NodeId::from_index(r.id as usize), Atom::new(&data_name(&text)), v);
    Ok(true)
}

fn data_delete(vm: &mut Vm, r: HostRef, key: PropKey) -> JsResult<Option<bool>> {
    let Some(text) = key_text(vm, key) else { return Ok(None) };
    if let Some(a) = Atom::find(&data_name(&text)) {
        page(vm).doc.remove_attribute(NodeId::from_index(r.id as usize), a);
    }
    Ok(Some(true))
}

fn data_keys(vm: &mut Vm, r: HostRef) -> Vec<PropKey> {
    let e = page(vm).doc.element(NodeId::from_index(r.id as usize));
    let all: Vec<Atom> = e.map_or(Vec::new(), |e| e.attributes.iter().map(|a| a.name).collect());
    let mut out = Vec::new();
    for a in all {
        let Some(rest) = a.as_str().strip_prefix("data-") else { continue };
        let mut name = String::new();
        let mut chars = rest.chars().peekable();
        while let Some(c) = chars.next() {
            match chars.peek() {
                Some(l) if c == '-' && l.is_ascii_lowercase() => {
                    name.push(l.to_ascii_uppercase());
                    chars.next();
                }
                _ => name.push(c),
            }
        }
        out.push(vm.heap.key(&name));
    }
    out
}

pub(crate) const DATASET: HostClass = HostClass {
    name: "DOMStringMap",
    get: Some(data_get),
    set: Some(data_set),
    delete: Some(data_delete),
    keys: Some(data_keys),
};

fn dataset(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(part_of(vm, n, class::DATASET, 0, "DOMStringMap"))
}

// ---- names and selectors -----------------------------------------------------------------------------

fn tag_name(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(node::tag_name(vm, n))
}

fn local_name(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = page(vm).doc.element(n).map_or("", |e| e.name.as_str());
    Ok(name_value(vm, name))
}

fn namespace_uri(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let uri = page(vm).doc.element(n).map_or("", |e| e.namespace.uri());
    Ok(name_value(vm, uri))
}

fn matches(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let l = node::selector_arg(vm, args)?;
    let p = page(vm);
    p.absorb();
    Ok(Value::bool(selector::matches(&p.doc, &l, n, Some(n))))
}

fn closest(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let l = node::selector_arg(vm, args)?;
    let p = page(vm);
    p.absorb();
    let up = [n].into_iter().chain(p.doc.ancestors(n)).filter(|a| p.doc.element(*a).is_some());
    let found = up.into_iter().find(|a| selector::matches(&p.doc, &l, *a, Some(n)));
    Ok(wrap_opt(vm, found))
}

pub(crate) fn by_tag(vm: &mut Vm, args: Args, i: usize) -> R {
    let n = this_node(vm, args)?;
    let name = text_arg(vm, args, i)?;
    let atom = if name == "*" { names::EMPTY } else { Atom::new(&name) };
    // HTML elements have small letters, those of SVG are as they are written.
    let small = name.to_ascii_lowercase();
    let known = matches!(&name[..], "*") || small == name;
    let atom = if known || svg_has(vm, n, atom) { atom } else { Atom::new(&small) };
    Ok(lists::live(vm, n, lists::Members::Tag(atom)))
}

fn svg_has(vm: &mut Vm, top: NodeId, name: Atom) -> bool {
    let d = &page(vm).doc;
    d.descendants(top).any(|n| d.element(n).is_some_and(|e| e.name == name))
}

pub(crate) fn by_class(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let names = split_classes(&text_arg(vm, args, 0)?);
    if names.is_empty() {
        // Nothing has the class with this name.
        return Ok(lists::live(vm, n, lists::Members::Tag(Atom::new(" "))));
    }
    Ok(lists::live_with(vm, n, lists::Members::Tag(names::EMPTY), names))
}

// ---- markup --------------------------------------------------------------------------------------------

/// Reads markup as the content of an element.
pub(crate) fn parse(vm: &mut Vm, text: &str, context: NodeId) -> NodeId {
    let p = page(vm);
    let (name, space) = p.doc.element(context).map_or((names::BODY, Namespace::Html), |e| (e.name, e.namespace));
    let (fragment, notes) = tb_dom::html::parse_fragment(&mut p.doc, text, name, space);
    for d in notes.iter().take(5) {
        p.log(crate::LogLevel::Warn, &format!("{} (markup {}:{})", d.message, d.line, d.column));
    }
    load::mark_inert(p, fragment);
    fragment
}

/// Where the content of an element is: templates have a tree of their own.
fn content_of(d: &Document, n: NodeId) -> NodeId {
    d.element(n).and_then(|e| e.content).unwrap_or(n)
}

fn inner_html(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let d = &page(vm).doc;
    let text = d.inner_html(content_of(d, n));
    Ok(vm.str(&text))
}

fn set_inner_html(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    let text = if v.is_null() { String::new() } else { vm.to_text(v)? };
    let to = content_of(&page(vm).doc, n);
    // Plain text needs no parser.
    let is_root = page(vm).doc.element(n).is_some_and(|e| e.is_html(names::HTML));
    let is_plain = !is_root && !text.bytes().any(|b| matches!(b, b'<' | b'&' | b'\r' | 0));
    let new = match &text[..] {
        "" => None,
        _ if is_plain => Some(page(vm).doc.create_text(text)),
        _ => Some(parse(vm, &text, n)),
    };
    node::as_one(vm, |vm| {
        page(vm).doc.remove_children(to);
        match new {
            Some(new) => node::insert(vm, to, new, None),
            None => Ok(()),
        }
    })?;
    Ok(Value::UNDEFINED)
}

fn outer_html(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let text = page(vm).doc.outer_html(n);
    Ok(vm.str(&text))
}

fn set_outer_html(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let text = text_arg(vm, args, 0)?;
    let Some(parent) = page(vm).doc.parent(n) else { return Ok(Value::UNDEFINED) };
    let all = parse(vm, &text, parent);
    let next = page(vm).doc.node(n).next;
    node::as_one(vm, |vm| {
        page(vm).doc.remove(n);
        node::insert(vm, parent, all, next)
    })?;
    Ok(Value::UNDEFINED)
}

/// Puts a node at one of the four places around an element.
fn insert_adjacent(vm: &mut Vm, n: NodeId, place: &str, new: NodeId) -> JsResult<bool> {
    let d = &page(vm).doc;
    let (parent, before) = match &place.to_ascii_lowercase()[..] {
        "beforebegin" => (d.parent(n), Some(n)),
        "afterbegin" => (Some(n), d.node(n).first_child),
        "beforeend" => (Some(n), None),
        "afterend" => (d.parent(n), d.node(n).next),
        _ => {
            let m = format!(
                "The value provided ('{place}') is not one of 'beforebegin', 'afterbegin', 'beforeend', or 'afterend'."
            );
            return Err(dom_error(vm, "SyntaxError", &m));
        }
    };
    let Some(parent) = parent else { return Ok(false) };
    node::insert(vm, parent, new, before)?;
    Ok(true)
}

fn insert_adjacent_html(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let (place, text) = (text_arg(vm, args, 0)?, text_arg(vm, args, 1)?);
    let outside = place.eq_ignore_ascii_case("beforebegin") || place.eq_ignore_ascii_case("afterend");
    let context = if outside { page(vm).doc.parent_element(n).unwrap_or(n) } else { n };
    let all = parse(vm, &text, context);
    insert_adjacent(vm, n, &place, all)?;
    Ok(Value::UNDEFINED)
}

fn insert_adjacent_element(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let place = text_arg(vm, args, 0)?;
    let new = super::node_arg(vm, args, 1)?;
    let done = insert_adjacent(vm, n, &place, new)?;
    Ok(if done { args.get(vm, 1) } else { Value::NULL })
}

fn insert_adjacent_text(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let (place, text) = (text_arg(vm, args, 0)?, text_arg(vm, args, 1)?);
    let t = page(vm).doc.create_text(text);
    insert_adjacent(vm, n, &place, t)?;
    Ok(Value::UNDEFINED)
}

// ---- geometry ---------------------------------------------------------------------------------------------

/// Numbers for scripts: a rectangle with all its sides.
pub(crate) fn dom_rect(vm: &mut Vm, name: &str, x: f64, y: f64, w: f64, h: f64) -> Value {
    let v = plain_object(
        vm,
        &[
            ("x", Value::num(x)),
            ("y", Value::num(y)),
            ("width", Value::num(w)),
            ("height", Value::num(h)),
            ("top", Value::num(y.min(y + h))),
            ("right", Value::num(x.max(x + w))),
            ("bottom", Value::num(y.max(y + h))),
            ("left", Value::num(x.min(x + w))),
        ],
    );
    let proto = proto(vm, name);
    if let Some(o) = v.as_object() {
        vm.heap.set_proto(o, Some(proto));
    }
    v
}

fn new_rect(vm: &mut Vm, args: Args) -> R {
    let mut v = [0.0; 4];
    for (i, v) in v.iter_mut().enumerate() {
        *v = super::opt_num_arg(vm, args, i, 0.0)?;
    }
    Ok(dom_rect(vm, "DOMRect", v[0], v[1], v[2], v[3]))
}

fn rect_from(vm: &mut Vm, args: Args) -> R {
    let from = args.get(vm, 0);
    let mut v = [0.0; 4];
    for (v, name) in v.iter_mut().zip(["x", "y", "width", "height"]) {
        *v = super::num_option(vm, from, name, 0.0)?;
    }
    Ok(dom_rect(vm, "DOMRect", v[0], v[1], v[2], v[3]))
}

fn install_rects(vm: &mut Vm) {
    let p = super::interface(vm, "DOMRectReadOnly", None, Some((0, new_rect)));
    vm.methods(
        p,
        &[("toJSON", 0, |vm, args| {
            let mut all = Vec::new();
            for name in ["x", "y", "width", "height", "top", "right", "bottom", "left"] {
                all.push((name, vm.get_str(args.this(vm), name)?));
            }
            Ok(plain_object(vm, &all))
        })],
    );
    for name in ["DOMRect", "SVGRect"] {
        let p = super::interface(vm, name, Some("DOMRectReadOnly"), Some((0, new_rect)));
        let key = vm.heap.key("constructor");
        if let Some(c) = vm.heap.get_own(p, key).and_then(|c| c.value.as_object()) {
            vm.methods(c, &[("fromRect", 0, rect_from)]);
        }
    }
}

pub(crate) fn rect_value(vm: &mut Vm, r: Rect) -> Value {
    dom_rect(vm, "DOMRect", r.x as f64, r.y as f64, r.w as f64, r.h as f64)
}

/// The rectangle around an element in the window.
pub(crate) fn bounds(p: &mut Page, n: NodeId) -> Rect {
    p.update_layout();
    if super::svg::is_drawn(&p.doc, n) { super::svg::window_bounds(p, n) } else { p.bounds(n) }
}

fn bounding_rect(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let r = bounds(page(vm), n);
    Ok(rect_value(vm, r))
}

fn client_rects(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    p.update_layout();
    let all = if super::svg::is_drawn(&p.doc, n) {
        vec![super::svg::window_bounds(p, n)]
    } else {
        p.geometry(|g| g.rects(n))
    };
    let all = all.into_iter().map(|r| rect_value(vm, r)).collect();
    Ok(vm.new_array(all))
}

/// The node whose scroll offset stands for that of an element.
pub(crate) fn scroll_key(p: &Page, n: NodeId) -> NodeId {
    if p.doc.document_element() == Some(n) { Document::ROOT } else { n }
}

/// Sizes that have to do with scrolling, in CSS pixels.
struct Scrolling {
    offset: (f32, f32),
    /// All there is.
    all: (f32, f32),
}

fn scrolling(p: &mut Page, n: NodeId) -> Scrolling {
    p.update_layout();
    let key = scroll_key(p, n);
    let offset = p.scroll_offset(key);
    if key == Document::ROOT {
        let (w, h) = p.viewport();
        let (rx, ry) = p.scroll_range(key);
        return Scrolling { offset, all: (w + rx, h + ry) };
    }
    let none = Scrolling { offset: (0.0, 0.0), all: (0.0, 0.0) };
    let Some(b) = p.box_of(n) else { return none };
    let Some(placed) = p.layout.placed(b) else { return none };
    let f = &placed.fragment;
    let seen = f.padding_area();
    let (w, h) = (seen.size().w.f(), seen.size().h.f());
    if let Some((offset, inner)) = crate::input::inner_scroll(p, n) {
        // Text fields and lists scroll their own content.
        let pad = f.insets();
        let (x, y) = (pad.left.f() - seen.x0.f() + pad.right.f(), pad.top.f() - seen.y0.f() + pad.bottom.f());
        let border = f.border;
        let (x, y) = (x - border.right.f(), y - border.bottom.f());
        return Scrolling { offset, all: (w.max(inner.0 + x), h.max(inner.1 + y)) };
    }
    let o = &f.overflow;
    let all = ((o.x1 - seen.x0).f().max(w), (o.y1 - seen.y0).f().max(h));
    Scrolling { offset, all }
}

fn whole(v: f32) -> Value {
    Value::num(v.round() as f64)
}

macro_rules! scroll_values {
    ($($name:ident |$s:ident| $e:expr;)*) => {
        $(fn $name(vm: &mut Vm, args: Args) -> R {
            let n = this_node(vm, args)?;
            let $s = scrolling(page(vm), n);
            Ok($e)
        })*
    };
}

scroll_values! {
    scroll_left |s| Value::num(s.offset.0 as f64);
    scroll_top |s| Value::num(s.offset.1 as f64);
    scroll_width |s| whole(s.all.0);
    scroll_height |s| whole(s.all.1);
}

/// The size inside of the border; inline boxes have none.
fn client(vm: &mut Vm, args: Args, side: u8) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    p.update_layout();
    if scroll_key(p, n) == Document::ROOT {
        let (w, h) = p.viewport();
        return Ok(whole([w, h, 0.0, 0.0][side as usize]));
    }
    let Some(f) = p.box_of(n).and_then(|b| p.layout.placed(b)).map(|p| &p.fragment) else { return Ok(Value::int(0)) };
    let a = f.padding_area();
    let v = [a.size().w, a.size().h, a.x0, a.y0][side as usize];
    Ok(whole(v.f()))
}

/// Tells scripts how far something is to be scrolled, from numbers or an object.
fn scroll_args(vm: &mut Vm, args: Args, old: (f32, f32), relative: bool) -> JsResult<(f32, f32, bool)> {
    let first = args.get(vm, 0);
    let base = if relative { (0.0, 0.0) } else { old };
    let (x, y, smooth) = if first.is_object() {
        let x = super::num_option(vm, first, "left", base.0 as f64)?;
        let y = super::num_option(vm, first, "top", base.1 as f64)?;
        let how = super::text_option(vm, first, "behavior")?;
        (x, y, how.map(|h| h == "smooth").unwrap_or(false))
    } else {
        (super::opt_num_arg(vm, args, 0, base.0 as f64)?, super::opt_num_arg(vm, args, 1, base.1 as f64)?, false)
    };
    let clean = |v: f64| if v.is_finite() { v as f32 } else { 0.0 };
    let (x, y) = (clean(x), clean(y));
    Ok(if relative { (old.0 + x, old.1 + y, smooth) } else { (x, y, smooth) })
}

/// Whether a style sheet wants an element to be scrolled bit by bit.
fn is_smooth(p: &Page, n: NodeId) -> bool {
    let n = if n == Document::ROOT { p.doc.document_element() } else { Some(n) };
    n.and_then(|n| p.styler.style(n))
        .is_some_and(|s| s.behavior.scroll_behavior == tb_css::types::ScrollBehavior::Smooth)
}

fn is_auto(vm: &mut Vm, args: Args) -> JsResult<bool> {
    let first = args.get(vm, 0);
    Ok(super::text_option(vm, first, "behavior")?.is_none_or(|b| b == "auto"))
}

pub(crate) fn scroll(vm: &mut Vm, args: Args, n: NodeId, relative: bool) -> R {
    let p = page(vm);
    p.update_layout();
    let key = scroll_key(p, n);
    let old = if relative { p.scroll_target(key) } else { p.scroll_offset(key) };
    if let Some((offset, _)) = crate::input::inner_scroll(p, n) {
        let (x, y, _) = scroll_args(vm, args, offset, relative)?;
        crate::input::set_inner_scroll(page(vm), n, x, y);
        return Ok(Value::UNDEFINED);
    }
    let (x, y, mut smooth) = scroll_args(vm, args, old, relative)?;
    smooth |= is_auto(vm, args)? && is_smooth(page(vm), key);
    page(vm).scroll_to(key, x, y, smooth);
    Ok(Value::UNDEFINED)
}

fn scroll_to(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    scroll(vm, args, n, false)
}

fn scroll_by(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    scroll(vm, args, n, true)
}

fn set_scroll(vm: &mut Vm, args: Args, vertical: bool) -> R {
    let n = this_node(vm, args)?;
    let v = num_arg(vm, args, 0)? as f32;
    let v = if v.is_finite() { v } else { 0.0 };
    let p = page(vm);
    p.update_layout();
    let key = scroll_key(p, n);
    if let Some((old, _)) = crate::input::inner_scroll(p, n) {
        let (x, y) = if vertical { (old.0, v) } else { (v, old.1) };
        crate::input::set_inner_scroll(p, n, x, y);
        return Ok(Value::UNDEFINED);
    }
    let old = p.scroll_offset(key);
    let (x, y) = if vertical { (old.0, v) } else { (v, old.1) };
    let smooth = is_smooth(p, key);
    p.scroll_to(key, x, y, smooth);
    Ok(Value::UNDEFINED)
}

fn scroll_into_view(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    let mut align = (Align::Nearest, Align::Start);
    let mut smooth = None;
    if v.is_object() {
        let read = |t: Option<String>, default| match t.as_deref() {
            Some("start") => Align::Start,
            Some("center") => Align::Center,
            Some("end") => Align::End,
            Some("nearest") => Align::Nearest,
            _ => default,
        };
        align.1 = read(super::text_option(vm, v, "block")?, Align::Start);
        align.0 = read(super::text_option(vm, v, "inline")?, Align::Nearest);
        smooth = super::text_option(vm, v, "behavior")?.filter(|b| b != "auto").map(|b| b == "smooth");
    } else if v == Value::FALSE {
        align.1 = Align::End;
    }
    let p = page(vm);
    let smooth = smooth.unwrap_or_else(|| is_smooth(p, Document::ROOT));
    let area = super::svg::is_drawn(&p.doc, n).then(|| bounds(p, n));
    p.scroll_into_view(n, area, align, smooth);
    Ok(Value::UNDEFINED)
}

/// The box around an element that its offsets are relative to.
fn offset_parent_of(p: &Page, n: NodeId) -> Option<NodeId> {
    let d = &p.doc;
    let style = p.styler.style(n)?;
    if !p.is_displayed(n)
        || style.boxes.position == Position::Fixed
        || d.body() == Some(n)
        || d.document_element() == Some(n)
    {
        return None;
    }
    let is_static = style.boxes.position == Position::Static;
    d.ancestors(n).find(|a| {
        let Some(s) = p.styler.style(*a) else { return false };
        s.boxes.position != Position::Static
            || tb_css::styler::contains_fixed(s)
            || d.body() == Some(*a)
            || is_static && [names::TD, names::TH, names::TABLE].iter().any(|t| d.is_element(*a, *t))
    })
}

fn offset_parent(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    p.update_layout();
    let found = offset_parent_of(p, n);
    Ok(wrap_opt(vm, found))
}

/// The corner of the first box of an element without transforms.
fn corner(p: &Page, n: NodeId) -> (f32, f32) {
    let areas = p.layout.areas(&p.doc, n);
    let Some((id, area)) = areas.first() else { return (0.0, 0.0) };
    let (mut x, mut y) = (area.x0.f(), area.y0.f());
    p.geometry(|g| {
        let mut at = *id;
        while at != BoxId::VIEW {
            let Some(b) = p.layout.placed(at) else { break };
            x += b.at.x.f();
            y += b.at.y.f();
            at = b.parent;
            if at != BoxId::VIEW && g.scrolls(at) {
                let s = g.scrolled(at);
                (x, y) = (x - s.x / g.scale, y - s.y / g.scale);
            }
        }
    });
    (x, y)
}

fn offset(vm: &mut Vm, args: Args, side: u8) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    p.update_layout();
    let areas = p.layout.areas(&p.doc, n);
    if areas.is_empty() {
        return Ok(Value::int(0));
    }
    if side < 2 {
        let r = crate::page::union(&areas.iter().map(|a| a.1.rect()).collect::<Vec<_>>());
        return Ok(whole(if side == 0 { r.w } else { r.h }));
    }
    if p.doc.body() == Some(n) {
        return Ok(Value::int(0));
    }
    let at = corner(p, n);
    let mut from = (0.0, 0.0);
    if let Some(o) = offset_parent_of(p, n)
        && p.doc.body() != Some(o)
    {
        from = corner(p, o);
        if let Some(q) = p.box_of(o).and_then(|b| p.layout.placed(b)) {
            let b = q.fragment.border;
            from = (from.0 + b.left.f(), from.1 + b.top.f());
            // Scrolled content moves with its box.
            let s = p.scroll_offset(scroll_key(p, o));
            from = (from.0 - s.0, from.1 - s.1);
        }
    }
    Ok(whole(if side == 2 { at.0 - from.0 } else { at.1 - from.1 }))
}

fn check_visibility(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let options = args.get(vm, 0);
    let mut wants = |name| {
        let v = option(vm, options, name)?;
        Ok(vm.truthy(v))
    };
    let opacity = wants("opacityProperty")? || wants("checkOpacity")?;
    let visibility = wants("visibilityProperty")? || wants("checkVisibilityCSS")?;
    let p = page(vm);
    p.update_layout();
    let mut ok = p.is_displayed(n);
    if visibility {
        ok &= p.styler.style(n).is_some_and(|s| s.ink.visibility == tb_css::types::Visibility::Visible);
    }
    if opacity {
        let up = [n].into_iter().chain(p.doc.ancestors(n));
        ok &= up.filter_map(|a| p.styler.style(a)).all(|s| s.effects.opacity > 0.0);
    }
    Ok(Value::bool(ok))
}

// ---- pointers and the like -----------------------------------------------------------------------------------

fn capture(vm: &mut Vm, args: Args, on: bool) -> R {
    let n = this_node(vm, args)?;
    let id = num_arg(vm, args, 0)? as i32;
    if !crate::input::set_capture(page(vm), n, id, on) && on {
        let m = "No active pointer with the given id is found.";
        return Err(dom_error(vm, "NotFoundError", m));
    }
    Ok(Value::UNDEFINED)
}

fn has_capture(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let id = num_arg(vm, args, 0)? as i32;
    Ok(Value::bool(crate::input::has_capture(page(vm), n, id)))
}

fn request_fullscreen(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    super::document::set_fullscreen(vm, Some(n))
}

/// Properties of all elements that just hold a text of an attribute.
const ARIA: &[&str] = &[
    "ariaAtomic aria-atomic",
    "ariaAutoComplete aria-autocomplete",
    "ariaBusy aria-busy",
    "ariaChecked aria-checked",
    "ariaColCount aria-colcount",
    "ariaColIndex aria-colindex",
    "ariaColSpan aria-colspan",
    "ariaCurrent aria-current",
    "ariaDescription aria-description",
    "ariaDisabled aria-disabled",
    "ariaExpanded aria-expanded",
    "ariaHasPopup aria-haspopup",
    "ariaHidden aria-hidden",
    "ariaInvalid aria-invalid",
    "ariaKeyShortcuts aria-keyshortcuts",
    "ariaLabel aria-label",
    "ariaLevel aria-level",
    "ariaLive aria-live",
    "ariaModal aria-modal",
    "ariaMultiLine aria-multiline",
    "ariaMultiSelectable aria-multiselectable",
    "ariaOrientation aria-orientation",
    "ariaPlaceholder aria-placeholder",
    "ariaPosInSet aria-posinset",
    "ariaPressed aria-pressed",
    "ariaReadOnly aria-readonly",
    "ariaRequired aria-required",
    "ariaRoleDescription aria-roledescription",
    "ariaRowCount aria-rowcount",
    "ariaRowIndex aria-rowindex",
    "ariaRowSpan aria-rowspan",
    "ariaSelected aria-selected",
    "ariaSetSize aria-setsize",
    "ariaSort aria-sort",
    "ariaValueMax aria-valuemax",
    "ariaValueMin aria-valuemin",
    "ariaValueNow aria-valuenow",
    "ariaValueText aria-valuetext",
    "role role",
];

/// What HTML and SVG elements have in common beyond `Element`.
pub(crate) fn html_or_svg(vm: &mut Vm, target: ObjId) {
    properties(
        vm,
        target,
        &[("dataset", dataset, None), ("style", super::style::of_element, Some(super::style::set_of_element))],
    );
    vm.methods(
        target,
        &[
            ("focus", 0, |vm, args| {
                let n = this_node(vm, args)?;
                let o = args.get(vm, 0);
                let stays = super::option(vm, o, "preventScroll")?;
                let scrolls = !vm.truthy(stays);
                crate::input::focus_by_script(vm, n, scrolls);
                Ok(Value::UNDEFINED)
            }),
            ("blur", 0, |vm, args| {
                let n = this_node(vm, args)?;
                if page(vm).input.focus == Some(n) {
                    crate::input::focus(vm, None, false);
                }
                Ok(Value::UNDEFINED)
            }),
        ],
    );
    super::html::reflect(
        vm,
        target,
        &[
            ("autofocus", "autofocus", super::html::Reflect::Flag),
            ("tabIndex", "tabindex", super::html::Reflect::TabIndex),
            ("nonce", "nonce", super::html::Reflect::Text),
        ],
    );
    super::events::handlers(vm, target, super::events::COMMON_HANDLERS);
}

pub(crate) fn install(vm: &mut Vm) {
    install_rects(vm);
    let e = interface(vm, "Element", Some("Node"), None);
    super::html::reflect(
        vm,
        e,
        &[
            ("id", "id", super::html::Reflect::Text),
            ("className", "class", super::html::Reflect::Text),
            ("slot", "slot", super::html::Reflect::Text),
        ],
    );
    for line in ARIA {
        let (name, attribute) = line.split_once(' ').unwrap_or((line, line));
        super::html::reflect(vm, e, &[(name, attribute, super::html::Reflect::OrNull)]);
    }
    properties(
        vm,
        e,
        &[
            ("tagName", tag_name, None),
            ("localName", local_name, None),
            ("namespaceURI", namespace_uri, None),
            ("prefix", |_, _| Ok(Value::NULL), None),
            ("attributes", attributes, None),
            (
                "classList",
                class_list,
                Some(|vm, args| {
                    let n = this_node(vm, args)?;
                    let text = text_arg(vm, args, 0)?;
                    page(vm).doc.set_attribute(n, names::CLASS, text);
                    Ok(Value::UNDEFINED)
                }),
            ),
            ("innerHTML", inner_html, Some(set_inner_html)),
            ("outerHTML", outer_html, Some(set_outer_html)),
            ("scrollTop", scroll_top, Some(|vm, args| set_scroll(vm, args, true))),
            ("scrollLeft", scroll_left, Some(|vm, args| set_scroll(vm, args, false))),
            ("scrollWidth", scroll_width, None),
            ("scrollHeight", scroll_height, None),
            ("clientWidth", |vm, args| client(vm, args, 0), None),
            ("clientHeight", |vm, args| client(vm, args, 1), None),
            ("clientLeft", |vm, args| client(vm, args, 2), None),
            ("clientTop", |vm, args| client(vm, args, 3), None),
            ("shadowRoot", |_, _| Ok(Value::NULL), None),
            ("assignedSlot", |_, _| Ok(Value::NULL), None),
        ],
    );
    vm.methods(
        e,
        &[
            ("getAttribute", 1, get_attribute),
            ("setAttribute", 2, set_attribute),
            ("hasAttribute", 1, has_attribute),
            ("removeAttribute", 1, remove_attribute),
            ("toggleAttribute", 1, toggle_attribute),
            ("getAttributeNames", 0, attribute_names),
            ("hasAttributes", 0, has_attributes),
            ("getAttributeNS", 2, get_attribute_ns),
            ("setAttributeNS", 3, set_attribute_ns),
            ("hasAttributeNS", 2, has_attribute_ns),
            ("removeAttributeNS", 2, remove_attribute_ns),
            ("getAttributeNode", 1, get_attribute_node),
            ("setAttributeNode", 1, set_attribute_node),
            ("removeAttributeNode", 1, remove_attribute_node),
            ("matches", 1, matches),
            ("webkitMatchesSelector", 1, matches),
            ("closest", 1, closest),
            ("getElementsByTagName", 1, |vm, args| by_tag(vm, args, 0)),
            ("getElementsByTagNameNS", 2, |vm, args| by_tag(vm, args, 1)),
            ("getElementsByClassName", 1, by_class),
            ("insertAdjacentHTML", 2, insert_adjacent_html),
            ("insertAdjacentElement", 2, insert_adjacent_element),
            ("insertAdjacentText", 2, insert_adjacent_text),
            ("setHTMLUnsafe", 1, set_inner_html),
            ("getHTML", 0, inner_html),
            ("getBoundingClientRect", 0, bounding_rect),
            ("getClientRects", 0, client_rects),
            ("scroll", 0, scroll_to),
            ("scrollTo", 0, scroll_to),
            ("scrollBy", 0, scroll_by),
            ("scrollIntoView", 0, scroll_into_view),
            ("scrollIntoViewIfNeeded", 0, |vm, args| {
                let n = this_node(vm, args)?;
                page(vm).scroll_into_view(n, None, (Align::Nearest, Align::Nearest), false);
                Ok(Value::UNDEFINED)
            }),
            ("checkVisibility", 0, check_visibility),
            ("setPointerCapture", 1, |vm, args| capture(vm, args, true)),
            ("releasePointerCapture", 1, |vm, args| capture(vm, args, false)),
            ("hasPointerCapture", 1, has_capture),
            ("requestFullscreen", 0, request_fullscreen),
        ],
    );
    node::parent_mixin(vm, e);
    node::child_mixin(vm, e);
    node::sibling_mixin(vm, e);

    let html = interface(vm, "HTMLElement", Some("Element"), Some((0, super::html::construct_custom)));
    properties(
        vm,
        html,
        &[
            ("offsetWidth", |vm, args| offset(vm, args, 0), None),
            ("offsetHeight", |vm, args| offset(vm, args, 1), None),
            ("offsetLeft", |vm, args| offset(vm, args, 2), None),
            ("offsetTop", |vm, args| offset(vm, args, 3), None),
            ("offsetParent", offset_parent, None),
        ],
    );
    html_or_svg(vm, html);

    let attr = interface(vm, "Attr", Some("Node"), None);
    properties(
        vm,
        attr,
        &[
            ("name", attr_name, None),
            ("nodeName", attr_name, None),
            ("localName", attr_local_name, None),
            ("value", attr_value, Some(set_attr_value)),
            ("nodeValue", attr_value, Some(set_attr_value)),
            ("textContent", attr_value, Some(set_attr_value)),
            ("nodeType", |_, _| Ok(Value::int(2)), None),
            ("specified", |_, _| Ok(Value::TRUE), None),
            ("namespaceURI", |_, _| Ok(Value::NULL), None),
            ("prefix", |_, _| Ok(Value::NULL), None),
            (
                "ownerElement",
                |vm, args| {
                    let owner = this_thing::<Attr>(vm, args)?.owner;
                    Ok(wrap_opt(vm, owner))
                },
                None,
            ),
        ],
    );
    let map = interface(vm, "NamedNodeMap", None, None);
    vm.methods(map, &[("item", 1, attributes_item), ("getNamedItem", 1, attributes_item)]);
    iterable(vm, map, &[]);
    interface(vm, "DOMStringMap", None, None);
    let list = interface(vm, "DOMTokenList", None, None);
    vm.methods(
        list,
        &[
            ("add", 0, tokens_add),
            ("remove", 0, tokens_remove),
            ("toggle", 1, tokens_toggle),
            ("replace", 2, tokens_replace),
            ("contains", 1, tokens_contains),
            ("supports", 1, |_, _| Ok(Value::TRUE)),
            ("toString", 0, tokens_value),
            ("item", 1, |vm, args| {
                let (n, tag) = this_part(vm, args, class::CLASSES)?;
                let i = num_arg(vm, args, 0)?.max(0.0) as usize;
                let t = tokens(vm, n, tag).get(i).copied();
                Ok(t.map_or(Value::NULL, |t| name_value(vm, t.as_str())))
            }),
        ],
    );
    properties(vm, list, &[("value", tokens_value, Some(set_tokens_value))]);
    iterable(vm, list, &["forEach", "entries", "keys", "values"]);
}

/// Gives a class of lists the ways of arrays to go through them.
pub(crate) fn iterable(vm: &mut Vm, target: ObjId, names: &[&str]) {
    let array = Value::object(vm.realm.array_proto);
    for name in names {
        if let Ok(f) = vm.get_str(array, name) {
            let key = vm.heap.key(name);
            vm.heap.define(target, key, f, tb_js::attr::ALL);
        }
    }
    if let Ok(f) = vm.get_str(array, "values") {
        vm.heap.define(target, PropKey::from(tb_js::names::sym::ITERATOR), f, tb_js::attr::HIDDEN);
    }
}
