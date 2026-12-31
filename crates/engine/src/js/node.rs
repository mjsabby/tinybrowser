//! Nodes and the operations that change the tree.

use super::range::Edge;
use super::{
    R, as_node, bool_arg, constants, dom_error, interface, lists, name_value, node_arg, num_arg, opt_node_arg, page,
    properties, proto, text_arg, this_node, wrap, wrap_opt,
};
use crate::load;
use tb_css::selector;
use tb_dom::{Data, Document, NodeId, TreeError, names};
use tb_js::{Args, ErrorType, JsResult, ObjId, Value, Vm};

/// What went wrong with the tree, as an exception.
pub(crate) fn tree_error(vm: &mut Vm, e: TreeError) -> tb_js::Throw {
    match e {
        TreeError::Hierarchy => {
            dom_error(vm, "HierarchyRequestError", "The operation would yield an incorrect node tree.")
        }
        TreeError::NotFound => dom_error(vm, "NotFoundError", "The object can not be found here."),
    }
}

/// Puts a node into the tree. Scripts that come with it run at once.
pub(crate) fn insert(vm: &mut Vm, parent: NodeId, node: NodeId, before: Option<NodeId>) -> JsResult<()> {
    let known = page(vm).doc.changes().len();
    if let Err(e) = as_one(vm, |vm| page(vm).doc.insert(parent, node, before)) {
        return Err(tree_error(vm, e));
    }
    if page(vm).doc.node(parent).connected {
        run_scripts(vm, known);
    }
    Ok(())
}

/// Runs scripts that have just come into the document. The first `known` changes are older.
fn run_scripts(vm: &mut Vm, known: usize) {
    let p = page(vm);
    if p.js.observers.is_recording() {
        return;
    }
    let is_script =
        |n: NodeId| p.doc.element(n).is_some_and(|e| e.name == names::SCRIPT && !p.load.started.contains(&n));
    let changes = p.doc.changes();
    let found = changes.get(known..).unwrap_or(changes).iter().any(|c| match c {
        tb_dom::Change::Inserted { node, .. } => {
            is_script(*node) || p.doc.node(*node).first_child.is_some() && p.doc.descendants(*node).any(is_script)
        }
        _ => false,
    });
    if found {
        p.absorb();
        load::run_found(vm);
    }
}

fn remove(vm: &mut Vm, node: NodeId) {
    as_one(vm, |vm| page(vm).doc.remove(node));
}

/// Nodes and texts as one node, for `append` and the like.
fn gather(vm: &mut Vm, args: Args, from: usize) -> JsResult<Option<NodeId>> {
    let mut nodes = Vec::new();
    for i in from..args.len() {
        let v = args.get(vm, i);
        nodes.push(match as_node(vm, v) {
            Some(n) => n,
            None => {
                let text = vm.to_text(v)?;
                page(vm).doc.create_text(text)
            }
        });
    }
    if nodes.len() < 2 {
        return Ok(nodes.pop());
    }
    let p = page(vm);
    let all = p.doc.create(Data::Fragment);
    for n in nodes {
        if let Err(e) = p.doc.insert(all, n, None) {
            return Err(tree_error(vm, e));
        }
    }
    Ok(Some(all))
}

// ---- Node --------------------------------------------------------------------------------------

macro_rules! links {
    ($($name:ident |$doc:ident, $n:ident| $e:expr;)*) => {
        $(fn $name(vm: &mut Vm, args: Args) -> R {
            let $n = this_node(vm, args)?;
            let $doc = &page(vm).doc;
            let to: Option<NodeId> = $e;
            Ok(wrap_opt(vm, to))
        })*
    };
}

links! {
    parent_node |d, n| d.parent(n);
    parent_element |d, n| d.parent_element(n);
    first_child |d, n| d.node(n).first_child;
    last_child |d, n| d.node(n).last_child;
    previous_sibling |d, n| d.node(n).previous;
    next_sibling |d, n| d.node(n).next;
    first_element |d, n| d.element_children(n).next();
    last_element |d, n| d.element_children(n).next_back();
    next_element |d, n| d.next_element(n);
    previous_element |d, n| d.previous_element(n);
    owner_document |_d, n| (n != Document::ROOT).then_some(Document::ROOT);
    get_root |d, n| Some(d.root_of(n));
}

fn node_type(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    Ok(Value::int(match &p.doc.node(n).data {
        Data::Element(_) => 1,
        Data::Text(_) => 3,
        Data::Comment(_) | Data::Free => 8,
        Data::Document => 9,
        Data::Doctype => 10,
        Data::Fragment if p.js.is_parsed_document(n) => 9,
        Data::Fragment => 11,
    }))
}

/// The name of an element as `tagName` gives it.
pub(crate) fn tag_name(vm: &mut Vm, n: NodeId) -> Value {
    let Some(e) = page(vm).doc.element(n) else { return Value::UNDEFINED };
    let name = e.name.as_str();
    if e.namespace == tb_dom::Namespace::Html {
        let upper = name.to_ascii_uppercase();
        name_value(vm, &upper)
    } else {
        name_value(vm, name)
    }
}

fn node_name(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = match &page(vm).doc.node(n).data {
        Data::Element(_) => return Ok(tag_name(vm, n)),
        Data::Text(_) => "#text",
        Data::Comment(_) | Data::Free => "#comment",
        Data::Document => "#document",
        Data::Doctype => "html",
        Data::Fragment => "#document-fragment",
    };
    Ok(name_value(vm, name))
}

fn node_value(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    match page(vm).doc.node(n).text().map(str::to_string) {
        Some(t) => Ok(vm.str(&t)),
        None => Ok(Value::NULL),
    }
}

fn set_node_value(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    let text = if v.is_null() { String::new() } else { vm.to_text(v)? };
    let p = page(vm);
    if p.doc.node(n).text().is_some() {
        p.doc.set_text(n, text);
    }
    Ok(Value::UNDEFINED)
}

fn text_content(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    if matches!(p.doc.node(n).data, Data::Document | Data::Doctype) {
        return Ok(Value::NULL);
    }
    let text = p.doc.text_content(n);
    Ok(vm.str(&text))
}

/// Replaces everything in a node with a text.
pub(crate) fn set_text_content(vm: &mut Vm, n: NodeId, text: &str) {
    as_one(vm, |vm| replace_text(vm, n, text));
}

/// Observers hear of all that a function changes at once.
pub(crate) fn as_one<T>(vm: &mut Vm, f: impl FnOnce(&mut Vm) -> T) -> T {
    if !page(vm).begin_record() {
        return f(vm);
    }
    let v = f(vm);
    page(vm).end_record();
    load::run_found(vm);
    v
}

fn replace_text(vm: &mut Vm, n: NodeId, text: &str) {
    let p = page(vm);
    match &p.doc.node(n).data {
        Data::Text(_) | Data::Comment(_) => p.doc.set_text(n, text),
        Data::Element(_) | Data::Fragment => {
            // Often there is just one text, which can stay where it is.
            let first = p.doc.node(n).first_child;
            if let Some(c) = first
                && p.doc.node(c).next.is_none()
                && matches!(p.doc.node(c).data, Data::Text(_))
                && !text.is_empty()
                && !p.doc.log_all
                && !super::has_wrapper(vm, c)
            {
                return page(vm).doc.set_text(c, text);
            }
            let p = page(vm);
            p.doc.remove_children(n);
            if !text.is_empty() {
                let t = p.doc.create_text(text);
                let _ = p.doc.append(n, t);
            }
        }
        _ => {}
    }
}

fn set_text_content_of(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    let text = if v.is_nullish() { String::new() } else { vm.to_text(v)? };
    let known = page(vm).doc.changes().len();
    set_text_content(vm, n, &text);
    if page(vm).doc.is_element(n, names::SCRIPT) {
        run_scripts(vm, known);
    }
    Ok(Value::UNDEFINED)
}

fn child_nodes(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(lists::live(vm, n, lists::Members::Nodes))
}

fn is_connected(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(Value::bool(page(vm).doc.node(n).connected))
}

fn base_uri(vm: &mut Vm, _: Args) -> R {
    let base = page(vm).base.to_string();
    Ok(vm.str(&base))
}

fn has_child_nodes(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(Value::bool(page(vm).doc.node(n).first_child.is_some()))
}

fn append_child(vm: &mut Vm, args: Args) -> R {
    let (parent, node) = (this_node(vm, args)?, node_arg(vm, args, 0)?);
    insert(vm, parent, node, None)?;
    Ok(args.get(vm, 0))
}

fn insert_before(vm: &mut Vm, args: Args) -> R {
    let (parent, node, before) = (this_node(vm, args)?, node_arg(vm, args, 0)?, opt_node_arg(vm, args, 1)?);
    insert(vm, parent, node, before)?;
    Ok(args.get(vm, 0))
}

fn replace_child(vm: &mut Vm, args: Args) -> R {
    let (parent, node, old) = (this_node(vm, args)?, node_arg(vm, args, 0)?, node_arg(vm, args, 1)?);
    if let Err(e) = page(vm).doc.check_insert(parent, node, Some(old)) {
        return Err(tree_error(vm, e));
    }
    if node != old {
        as_one(vm, |vm| {
            let mut next = page(vm).doc.node(old).next;
            if next == Some(node) {
                next = page(vm).doc.node(node).next;
            }
            remove(vm, old);
            insert(vm, parent, node, next)
        })?;
    }
    Ok(args.get(vm, 1))
}

fn remove_child(vm: &mut Vm, args: Args) -> R {
    let (parent, node) = (this_node(vm, args)?, node_arg(vm, args, 0)?);
    if page(vm).doc.parent(node) != Some(parent) {
        return Err(tree_error(vm, TreeError::NotFound));
    }
    remove(vm, node);
    Ok(args.get(vm, 0))
}

fn clone_node(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let deep = bool_arg(vm, args, 0);
    let p = page(vm);
    if n == Document::ROOT {
        return Err(dom_error(vm, "NotSupportedError", "Documents cannot be cloned."));
    }
    let copy = p.doc.clone_node(n, deep);
    let pairs: Vec<(NodeId, NodeId)> =
        if deep { p.doc.subtree(n).into_iter().zip(p.doc.subtree(copy)).collect() } else { vec![(n, copy)] };
    for (from, to) in pairs {
        if p.load.started.contains(&from) {
            p.load.started.insert(to);
        }
        p.forms.copy(&mut p.doc, from, to);
    }
    Ok(wrap(vm, copy))
}

fn contains(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    let other = as_node(vm, v);
    Ok(Value::bool(other.is_some_and(|o| page(vm).doc.contains(n, o))))
}

fn compare_position(vm: &mut Vm, args: Args) -> R {
    let (n, o) = (this_node(vm, args)?, node_arg(vm, args, 0)?);
    let d = &page(vm).doc;
    Ok(Value::int(if n == o {
        0
    } else if d.root_of(n) != d.root_of(o) {
        1 | 32 | if n < o { 4 } else { 2 }
    } else if d.contains(n, o) {
        16 | 4
    } else if d.contains(o, n) {
        8 | 2
    } else if d.compare(n, o).is_lt() {
        4
    } else {
        2
    }))
}

fn is_same(vm: &mut Vm, args: Args) -> R {
    Ok(Value::bool(args.this(vm) == args.get(vm, 0)))
}

fn is_equal(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    let Some(o) = as_node(vm, v) else { return Ok(Value::FALSE) };
    let d = &page(vm).doc;
    let same = |a: NodeId, b: NodeId| match (&d.node(a).data, &d.node(b).data) {
        (Data::Element(x), Data::Element(y)) => {
            x.name == y.name
                && x.namespace == y.namespace
                && x.attributes.len() == y.attributes.len()
                && x.attributes.iter().all(|a| y.attributes.contains(a))
        }
        (Data::Text(x), Data::Text(y)) | (Data::Comment(x), Data::Comment(y)) => x == y,
        (x, y) => std::mem::discriminant(x) == std::mem::discriminant(y),
    };
    let (mut a, mut b) = (Some(n), Some(o));
    while let (Some(x), Some(y)) = (a, b) {
        if !same(x, y) || d.children(x).count() != d.children(y).count() {
            return Ok(Value::FALSE);
        }
        (a, b) = (d.next_in(n, x), d.next_in(o, y));
    }
    Ok(Value::bool(a.is_none() && b.is_none()))
}

fn normalize(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    if !p.has_edges() {
        p.doc.normalize(n);
        return Ok(Value::UNDEFINED);
    }
    // Where each text will be found.
    let mut moved = Vec::new();
    let d = &p.doc;
    for t in d.subtree(n) {
        let text = |n: NodeId| match &d.node(n).data {
            Data::Text(t) => Some(t.len()),
            _ => None,
        };
        let Some(len) = text(t) else { continue };
        if len == 0 || d.node(t).previous.is_some_and(|p| text(p).is_some_and(|l| l > 0)) {
            continue;
        }
        let (mut at, mut next) = (len, d.node(t).next);
        while let Some((o, len)) = next.and_then(|o| Some((o, text(o)?))) {
            moved.push((o, t, at));
            at += len;
            next = d.node(o).next;
        }
    }
    let go = |e: &Edge| {
        let (_, to, at) = moved.iter().find(|m| m.0 == e.node)?;
        Some(Edge::text(*to, at + e.byte))
    };
    p.move_edges(go, |p| p.doc.normalize(n));
    Ok(Value::UNDEFINED)
}

// ---- parents -------------------------------------------------------------------------------------

fn children(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(lists::live(vm, n, lists::Members::Children))
}

fn child_count(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(Value::num(page(vm).doc.element_children(n).count() as f64))
}

/// Reads a selector; the last ones are remembered.
pub(crate) fn selector_arg(vm: &mut Vm, args: Args) -> JsResult<std::rc::Rc<selector::List>> {
    let text = text_arg(vm, args, 0)?;
    parse_selector(vm, &text)
}

pub(crate) fn parse_selector(vm: &mut Vm, text: &str) -> JsResult<std::rc::Rc<selector::List>> {
    if let Some(l) = page(vm).js.selectors.get(text) {
        return Ok(l.clone());
    }
    match selector::parse_text(text) {
        Ok(l) => {
            let l = std::rc::Rc::new(l);
            let known = &mut page(vm).js.selectors;
            if known.len() >= 256 {
                known.clear();
            }
            known.insert(text.to_string(), l.clone());
            Ok(l)
        }
        Err(_) => Err(dom_error(vm, "SyntaxError", &format!("'{text}' is not a valid selector."))),
    }
}

fn query(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let l = selector_arg(vm, args)?;
    let p = page(vm);
    p.absorb();
    let found = selector::select(&p.doc, &l, n, true).first().copied();
    Ok(wrap_opt(vm, found))
}

fn query_all(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let l = selector_arg(vm, args)?;
    let p = page(vm);
    p.absorb();
    let found = selector::select(&p.doc, &l, n, false);
    Ok(lists::fixed(vm, &found))
}

fn append(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    if let Some(all) = gather(vm, args, 0)? {
        insert(vm, n, all, None)?;
    }
    Ok(Value::UNDEFINED)
}

fn prepend(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    if let Some(all) = gather(vm, args, 0)? {
        let first = page(vm).doc.node(n).first_child;
        insert(vm, n, all, first)?;
    }
    Ok(Value::UNDEFINED)
}

fn replace_children(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let all = gather(vm, args, 0)?;
    if let Some(all) = all
        && let Err(e) = page(vm).doc.check_insert(n, all, None)
    {
        return Err(tree_error(vm, e));
    }
    as_one(vm, |vm| {
        page(vm).doc.remove_children(n);
        match all {
            Some(all) => insert(vm, n, all, None),
            None => Ok(()),
        }
    })?;
    Ok(Value::UNDEFINED)
}

// ---- children ------------------------------------------------------------------------------------

/// The first sibling in a direction that is not among the arguments.
fn viable(vm: &mut Vm, args: Args, n: NodeId, forward: bool) -> Option<NodeId> {
    let given: Vec<Option<NodeId>> =
        (0..args.len()).map(|i| args.get(vm, i)).collect::<Vec<_>>().into_iter().map(|v| as_node(vm, v)).collect();
    let d = &page(vm).doc;
    let step = |n: NodeId| if forward { d.node(n).next } else { d.node(n).previous };
    let mut at = step(n);
    while let Some(a) = at.filter(|a| given.contains(&Some(*a))) {
        at = step(a);
    }
    at
}

fn before(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let Some(parent) = page(vm).doc.parent(n) else { return Ok(Value::UNDEFINED) };
    let previous = viable(vm, args, n, false);
    if let Some(all) = gather(vm, args, 0)? {
        let d = &page(vm).doc;
        let at = previous.map_or(d.node(parent).first_child, |p| d.node(p).next);
        insert(vm, parent, all, at)?;
    }
    Ok(Value::UNDEFINED)
}

fn after(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let Some(parent) = page(vm).doc.parent(n) else { return Ok(Value::UNDEFINED) };
    let next = viable(vm, args, n, true);
    if let Some(all) = gather(vm, args, 0)? {
        insert(vm, parent, all, next)?;
    }
    Ok(Value::UNDEFINED)
}

fn replace_with(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let Some(parent) = page(vm).doc.parent(n) else { return Ok(Value::UNDEFINED) };
    let next = viable(vm, args, n, true);
    let all = gather(vm, args, 0)?;
    as_one(vm, |vm| {
        if page(vm).doc.parent(n) == Some(parent) && all != Some(n) {
            remove(vm, n);
        }
        match all {
            Some(all) => insert(vm, parent, all, next),
            None => Ok(()),
        }
    })?;
    Ok(Value::UNDEFINED)
}

fn remove_self(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    remove(vm, n);
    Ok(Value::UNDEFINED)
}

/// Methods and properties of nodes that have children.
pub(crate) fn parent_mixin(vm: &mut Vm, target: ObjId) {
    properties(
        vm,
        target,
        &[
            ("children", children, None),
            ("firstElementChild", first_element, None),
            ("lastElementChild", last_element, None),
            ("childElementCount", child_count, None),
        ],
    );
    vm.methods(
        target,
        &[
            ("querySelector", 1, query),
            ("querySelectorAll", 1, query_all),
            ("append", 0, append),
            ("prepend", 0, prepend),
            ("replaceChildren", 0, replace_children),
            ("moveBefore", 2, |vm, args| insert_before(vm, args).map(|_| Value::UNDEFINED)),
        ],
    );
}

/// Methods of nodes that have a parent.
pub(crate) fn child_mixin(vm: &mut Vm, target: ObjId) {
    let list: [(&str, u8, tb_js::NativeFn); 4] =
        [("before", 0, before), ("after", 0, after), ("replaceWith", 0, replace_with), ("remove", 0, remove_self)];
    vm.methods(target, &list);
}

pub(crate) fn sibling_mixin(vm: &mut Vm, target: ObjId) {
    let list: [super::Property; 2] =
        [("nextElementSibling", next_element, None), ("previousElementSibling", previous_element, None)];
    properties(vm, target, &list);
}

// ---- texts ---------------------------------------------------------------------------------------

fn data_of(vm: &mut Vm, args: Args) -> JsResult<(NodeId, String)> {
    let n = this_node(vm, args)?;
    match page(vm).doc.node(n).text() {
        Some(t) => Ok((n, t.to_string())),
        None => super::illegal(vm),
    }
}

/// The byte where a UTF-16 position is, or an exception if it is outside.
fn place(vm: &mut Vm, text: &str, args: Args, i: usize) -> JsResult<usize> {
    let v = num_arg(vm, args, i)?;
    let at = if v.is_finite() && v >= 0.0 { v as usize } else { 0 };
    if at > units(text) {
        let m = format!("The offset {at} is greater than the node's length ({}).", units(text));
        return Err(dom_error(vm, "IndexSizeError", &m));
    }
    Ok(to_byte(text, at))
}

/// The length of a text as scripts count it.
pub(crate) fn units(text: &str) -> usize {
    if text.is_ascii() { text.len() } else { text.chars().map(char::len_utf16).sum() }
}

/// From a position as scripts count it to one in bytes.
pub(crate) fn to_byte(text: &str, unit: usize) -> usize {
    if text.is_ascii() {
        return unit.min(text.len());
    }
    let mut n = 0;
    for (i, c) in text.char_indices() {
        if n >= unit {
            return i;
        }
        n += c.len_utf16();
    }
    text.len()
}

/// From a position in bytes to one as scripts count it.
pub(crate) fn to_unit(text: &str, byte: usize) -> usize {
    units(&text[..byte.min(text.len())])
}

/// Replaces a part of a text: `count` units from `at`.
fn splice(vm: &mut Vm, args: Args, has_count: bool, new: Option<usize>) -> R {
    let (n, mut text) = data_of(vm, args)?;
    let from = place(vm, &text, args, 0)?;
    let to = if has_count {
        let count = num_arg(vm, args, 1)?.max(0.0) as usize;
        from + to_byte(&text[from..], count)
    } else {
        from
    };
    let new = match new {
        Some(i) => text_arg(vm, args, i)?,
        None => String::new(),
    };
    text.replace_range(from..to, &new);
    page(vm).doc.set_text(n, text);
    Ok(Value::UNDEFINED)
}

fn substring_data(vm: &mut Vm, args: Args) -> R {
    let (_, text) = data_of(vm, args)?;
    let from = place(vm, &text, args, 0)?;
    let count = num_arg(vm, args, 1)?.max(0.0) as usize;
    let to = from + to_byte(&text[from..], count);
    Ok(vm.str(&text[from..to]))
}

fn append_data(vm: &mut Vm, args: Args) -> R {
    let (n, mut text) = data_of(vm, args)?;
    text.push_str(&text_arg(vm, args, 0)?);
    page(vm).doc.set_text(n, text);
    Ok(Value::UNDEFINED)
}

fn data_length(vm: &mut Vm, args: Args) -> R {
    let (_, text) = data_of(vm, args)?;
    Ok(Value::num(units(&text) as f64))
}

fn split_text(vm: &mut Vm, args: Args) -> R {
    let (n, text) = data_of(vm, args)?;
    let at = place(vm, &text, args, 0)?;
    let p = page(vm);
    let rest = p.doc.create_text(&text[at..]);
    let Some(parent) = p.doc.parent(n) else {
        p.doc.set_text(n, &text[..at]);
        return Ok(wrap(vm, rest));
    };
    // Positions behind the place go with the text.
    let go = |e: &Edge| {
        if e.node == n && e.byte > at {
            Some(Edge::text(rest, e.byte - at))
        } else {
            e.is_behind(parent, n).then(|| e.moved_behind(rest))
        }
    };
    p.move_edges(go, |p| {
        let next = p.doc.node(n).next;
        let _ = p.doc.insert(parent, rest, next);
        p.doc.set_text(n, &text[..at]);
    });
    Ok(wrap(vm, rest))
}

fn whole_text(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let d = &page(vm).doc;
    let mut first = n;
    while let Some(p) = d.node(first).previous.filter(|p| matches!(d.node(*p).data, Data::Text(_))) {
        first = p;
    }
    let mut out = String::new();
    let mut at = Some(first);
    while let Some(Data::Text(t)) = at.map(|a| &d.node(a).data) {
        out.push_str(t);
        at = at.and_then(|a| d.node(a).next);
    }
    Ok(vm.str(&out))
}

/// Constructors of nodes return something that belongs to the class that was asked for.
pub(crate) fn construct(vm: &mut Vm, args: Args, name: &str, data: impl FnOnce(&mut Document) -> NodeId) -> R {
    if !args.is_construct() {
        return vm
            .type_error("Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
    }
    let default = proto(vm, name);
    let proto = vm.proto_from(args.new_target(), default)?;
    let n = data(&mut page(vm).doc);
    Ok(super::wrap_with(vm, n, proto))
}

fn new_text(vm: &mut Vm, args: Args) -> R {
    let text = super::opt_text_arg(vm, args, 0)?.unwrap_or_default();
    construct(vm, args, "Text", |d| d.create_text(text))
}
fn new_comment(vm: &mut Vm, args: Args) -> R {
    let text = super::opt_text_arg(vm, args, 0)?.unwrap_or_default();
    construct(vm, args, "Comment", |d| d.create(Data::Comment(text)))
}
fn new_fragment(vm: &mut Vm, args: Args) -> R {
    construct(vm, args, "DocumentFragment", |d| d.create(Data::Fragment))
}

fn fragment_by_id(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let id = text_arg(vm, args, 0)?;
    let d = &page(vm).doc;
    let found = d.descendants(n).find(|c| d.element(*c).and_then(|e| e.id()).is_some_and(|i| **i == *id));
    Ok(wrap_opt(vm, found))
}

// ---- exceptions ----------------------------------------------------------------------------------

/// Names of exceptions that have a number as well.
const CODES: [(&str, &str, i32); 25] = [
    ("IndexSizeError", "INDEX_SIZE_ERR", 1),
    ("", "DOMSTRING_SIZE_ERR", 2),
    ("HierarchyRequestError", "HIERARCHY_REQUEST_ERR", 3),
    ("WrongDocumentError", "WRONG_DOCUMENT_ERR", 4),
    ("InvalidCharacterError", "INVALID_CHARACTER_ERR", 5),
    ("", "NO_DATA_ALLOWED_ERR", 6),
    ("NoModificationAllowedError", "NO_MODIFICATION_ALLOWED_ERR", 7),
    ("NotFoundError", "NOT_FOUND_ERR", 8),
    ("NotSupportedError", "NOT_SUPPORTED_ERR", 9),
    ("InUseAttributeError", "INUSE_ATTRIBUTE_ERR", 10),
    ("InvalidStateError", "INVALID_STATE_ERR", 11),
    ("SyntaxError", "SYNTAX_ERR", 12),
    ("InvalidModificationError", "INVALID_MODIFICATION_ERR", 13),
    ("NamespaceError", "NAMESPACE_ERR", 14),
    ("InvalidAccessError", "INVALID_ACCESS_ERR", 15),
    ("", "VALIDATION_ERR", 16),
    ("TypeMismatchError", "TYPE_MISMATCH_ERR", 17),
    ("SecurityError", "SECURITY_ERR", 18),
    ("NetworkError", "NETWORK_ERR", 19),
    ("AbortError", "ABORT_ERR", 20),
    ("URLMismatchError", "URL_MISMATCH_ERR", 21),
    ("QuotaExceededError", "QUOTA_EXCEEDED_ERR", 22),
    ("TimeoutError", "TIMEOUT_ERR", 23),
    ("InvalidNodeTypeError", "INVALID_NODE_TYPE_ERR", 24),
    ("DataCloneError", "DATA_CLONE_ERR", 25),
];

fn new_exception(vm: &mut Vm, args: Args) -> R {
    let message = super::opt_text_arg(vm, args, 0)?.unwrap_or_default();
    let v = args.get(vm, 1);
    let options = v.is_object();
    let name = if options { super::text_option(vm, v, "name")? } else { super::opt_text_arg(vm, args, 1)? };
    let t = dom_error(vm, name.as_deref().unwrap_or("Error"), &message);
    if options {
        let cause = vm.get_str(v, "cause")?;
        if let Some(o) = t.0.as_object().filter(|_| !cause.is_undefined()) {
            let key = vm.heap.key("cause");
            vm.heap.define(o, key, cause, tb_js::attr::HIDDEN);
        }
    }
    Ok(t.0)
}

fn exception_code(vm: &mut Vm, args: Args) -> R {
    let this = args.this(vm);
    let name = vm.get_str(this, "name")?;
    let name = vm.to_text(name)?;
    Ok(Value::int(CODES.iter().find(|c| c.0 == name).map_or(0, |c| c.2)))
}

pub(crate) fn install(vm: &mut Vm) {
    let node = interface(vm, "Node", Some("EventTarget"), None);
    properties(
        vm,
        node,
        &[
            ("nodeType", node_type, None),
            ("nodeName", node_name, None),
            ("nodeValue", node_value, Some(set_node_value)),
            ("textContent", text_content, Some(set_text_content_of)),
            ("parentNode", parent_node, None),
            ("parentElement", parent_element, None),
            ("childNodes", child_nodes, None),
            ("firstChild", first_child, None),
            ("lastChild", last_child, None),
            ("previousSibling", previous_sibling, None),
            ("nextSibling", next_sibling, None),
            ("ownerDocument", owner_document, None),
            ("isConnected", is_connected, None),
            ("baseURI", base_uri, None),
        ],
    );
    vm.methods(
        node,
        &[
            ("getRootNode", 0, get_root),
            ("hasChildNodes", 0, has_child_nodes),
            ("appendChild", 1, append_child),
            ("insertBefore", 2, insert_before),
            ("replaceChild", 2, replace_child),
            ("removeChild", 1, remove_child),
            ("cloneNode", 0, clone_node),
            ("contains", 1, contains),
            ("compareDocumentPosition", 1, compare_position),
            ("isSameNode", 1, is_same),
            ("isEqualNode", 1, is_equal),
            ("normalize", 0, normalize),
        ],
    );
    constants(
        vm,
        node,
        &[
            ("ELEMENT_NODE", 1),
            ("ATTRIBUTE_NODE", 2),
            ("TEXT_NODE", 3),
            ("CDATA_SECTION_NODE", 4),
            ("PROCESSING_INSTRUCTION_NODE", 7),
            ("COMMENT_NODE", 8),
            ("DOCUMENT_NODE", 9),
            ("DOCUMENT_TYPE_NODE", 10),
            ("DOCUMENT_FRAGMENT_NODE", 11),
            ("DOCUMENT_POSITION_DISCONNECTED", 1),
            ("DOCUMENT_POSITION_PRECEDING", 2),
            ("DOCUMENT_POSITION_FOLLOWING", 4),
            ("DOCUMENT_POSITION_CONTAINS", 8),
            ("DOCUMENT_POSITION_CONTAINED_BY", 16),
            ("DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC", 32),
        ],
    );
    let data = interface(vm, "CharacterData", Some("Node"), None);
    properties(vm, data, &[("data", node_value, Some(set_node_value)), ("length", data_length, None)]);
    vm.methods(
        data,
        &[
            ("substringData", 2, substring_data),
            ("appendData", 1, append_data),
            ("insertData", 2, |vm, args| splice(vm, args, false, Some(1))),
            ("deleteData", 2, |vm, args| splice(vm, args, true, None)),
            ("replaceData", 3, |vm, args| splice(vm, args, true, Some(2))),
        ],
    );
    child_mixin(vm, data);
    sibling_mixin(vm, data);
    let text = interface(vm, "Text", Some("CharacterData"), Some((0, new_text)));
    vm.methods(text, &[("splitText", 1, split_text)]);
    properties(vm, text, &[("wholeText", whole_text, None)]);
    interface(vm, "Comment", Some("CharacterData"), Some((0, new_comment)));
    let doctype = interface(vm, "DocumentType", Some("Node"), None);
    child_mixin(vm, doctype);
    let empty: tb_js::NativeFn = |vm, _| Ok(name_value(vm, ""));
    properties(
        vm,
        doctype,
        &[("name", |vm, _| Ok(name_value(vm, "html")), None), ("publicId", empty, None), ("systemId", empty, None)],
    );
    let fragment = interface(vm, "DocumentFragment", Some("Node"), Some((0, new_fragment)));
    parent_mixin(vm, fragment);
    vm.methods(fragment, &[("getElementById", 1, fragment_by_id)]);
    // There are none, but scripts ask whether something is one.
    interface(vm, "ShadowRoot", Some("DocumentFragment"), None);

    let error = interface(vm, "DOMException", Some("Error"), Some((0, new_exception)));
    let _ = ErrorType::Error;
    properties(vm, error, &[("code", exception_code, None)]);
    let codes: Vec<(&str, i32)> = CODES.iter().map(|c| (c.1, c.2)).collect();
    constants(vm, error, &codes);
}
