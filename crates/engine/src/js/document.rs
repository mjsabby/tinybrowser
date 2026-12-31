//! The document object, and documents that scripts have parsed.

use super::{
    R, dom_error, element, events, interface, lists, name_value, node, node_arg, num_arg, opt_text_arg, page,
    properties, proto, text_arg, this_node, window, wrap, wrap_all, wrap_opt,
};
use crate::page::Page;
use tb_dom::{Atom, Data, Document, Namespace, NodeId, names, state};
use tb_js::{Args, JsResult, Value, Vm};

impl super::Js {
    /// Whether the top of a tree stands for a document of its own.
    pub fn is_parsed_document(&self, n: NodeId) -> bool {
        self.documents.contains(&n)
    }
}

/// The root element of a document.
fn root(d: &Document, doc: NodeId) -> Option<NodeId> {
    d.element_children(doc).next()
}

fn child(d: &Document, n: NodeId, name: Atom) -> Option<NodeId> {
    d.element_children(n).find(|c| d.is_element(*c, name))
}

fn part(d: &Document, doc: NodeId, name: Atom) -> Option<NodeId> {
    child(d, root(d, doc)?, name)
}

fn document_element(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let found = root(&page(vm).doc, n);
    Ok(wrap_opt(vm, found))
}

fn head(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let found = part(&page(vm).doc, n, names::HEAD);
    Ok(wrap_opt(vm, found))
}

fn body(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let found = part(&page(vm).doc, n, names::BODY);
    Ok(wrap_opt(vm, found))
}

fn set_body(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let new = node_arg(vm, args, 0)?;
    let d = &mut page(vm).doc;
    let (old, html) = (part(d, n, names::BODY), root(d, n));
    let Some(html) = html else { return Err(dom_error(vm, "HierarchyRequestError", "No document element exists.")) };
    if old != Some(new) {
        node::insert(vm, html, new, old)?;
        if let Some(o) = old {
            page(vm).doc.remove(o);
        }
    }
    Ok(Value::UNDEFINED)
}

fn title_element(d: &Document, doc: NodeId) -> Option<NodeId> {
    d.descendants(doc).find(|n| d.is_element(*n, names::TITLE))
}

fn title(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let d = &page(vm).doc;
    let text = title_element(d, n).map_or(String::new(), |t| crate::forms::squash(&d.text_content(t)));
    Ok(vm.str(&text))
}

fn set_title(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let text = text_arg(vm, args, 0)?;
    let d = &mut page(vm).doc;
    let t = title_element(d, n).or_else(|| {
        let head = part(d, n, names::HEAD)?;
        let t = d.create_element(names::TITLE, Namespace::Html);
        d.append(head, t).ok()?;
        Some(t)
    });
    if let Some(t) = t {
        node::set_text_content(vm, t, &text);
    }
    Ok(Value::UNDEFINED)
}

fn url(vm: &mut Vm, args: Args) -> R {
    this_node(vm, args)?;
    let u = page(vm).url.to_string();
    Ok(vm.str(&u))
}

fn domain(vm: &mut Vm, _: Args) -> R {
    let u = page(vm).url.hostname().to_string();
    Ok(vm.str(&u))
}

fn ready_state(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    use crate::load::ReadyState::*;
    let name = match page(vm).load.state {
        _ if n != Document::ROOT => "complete",
        Loading => "loading",
        Interactive => "interactive",
        Complete => "complete",
    };
    Ok(name_value(vm, name))
}

fn doctype(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let d = &page(vm).doc;
    let found = d.children(n).find(|c| matches!(d.node(*c).data, Data::Doctype));
    Ok(wrap_opt(vm, found))
}

fn default_view(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(if n == Document::ROOT { Value::object(vm.global()) } else { Value::NULL })
}

fn active_element(vm: &mut Vm, _: Args) -> R {
    let p = page(vm);
    p.absorb();
    let n = p.input.focus.filter(|n| p.doc.node(*n).connected).or_else(|| p.doc.body());
    Ok(wrap_opt(vm, n))
}

fn has_focus(vm: &mut Vm, _: Args) -> R {
    Ok(Value::bool(page(vm).input.window_has_focus()))
}

fn current_script(vm: &mut Vm, _: Args) -> R {
    let n = page(vm).load.current;
    Ok(wrap_opt(vm, n))
}

fn scrolling_element(vm: &mut Vm, args: Args) -> R {
    document_element(vm, args)
}

fn collection(vm: &mut Vm, args: Args, m: lists::Members) -> R {
    let n = this_node(vm, args)?;
    Ok(lists::live(vm, n, m))
}

fn by_id(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let id = text_arg(vm, args, 0)?;
    let d = &page(vm).doc;
    let found = if n == Document::ROOT {
        d.by_id(&id)
    } else {
        d.descendants(n).find(|c| d.element(*c).and_then(|e| e.id()).is_some_and(|i| **i == *id))
    };
    Ok(wrap_opt(vm, found))
}

fn by_name(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = text_arg(vm, args, 0)?;
    let d = &page(vm).doc;
    let is = |c: &NodeId| d.attribute(*c, names::NAME).is_some_and(|v| **v == *name);
    let all: Vec<NodeId> = d.descendants(n).filter(is).collect();
    Ok(lists::fixed(vm, &all))
}

// ---- making nodes ------------------------------------------------------------------------------

fn is_name(s: &str) -> bool {
    let first = |c: char| c.is_alphabetic() || c == '_' || c == ':';
    s.starts_with(first) && !s.contains(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '/' | '=' | '\0'))
}

fn create_element(vm: &mut Vm, args: Args) -> R {
    let name = text_arg(vm, args, 0)?.to_ascii_lowercase();
    if !is_name(&name) {
        let m = format!("The tag name provided ('{name}') is not a valid name.");
        return Err(dom_error(vm, "InvalidCharacterError", &m));
    }
    let n = page(vm).doc.create_element(Atom::new(&name), Namespace::Html);
    if name.contains('-') {
        super::html::created(vm, n);
    }
    Ok(wrap(vm, n))
}

fn create_element_ns(vm: &mut Vm, args: Args) -> R {
    let space = args.get(vm, 0);
    let name = text_arg(vm, args, 1)?;
    let local = name.rsplit(':').next().unwrap_or(&name).to_string();
    if !is_name(&local) {
        let m = format!("The qualified name provided ('{name}') contains an invalid name-start character.");
        return Err(dom_error(vm, "InvalidCharacterError", &m));
    }
    let space = if space.is_null() { String::new() } else { vm.to_text(space)? };
    let Some(space) = Namespace::from_uri(&space) else {
        return Err(dom_error(vm, "NamespaceError", &format!("The namespace '{space}' is not supported.")));
    };
    let n = page(vm).doc.create_element(Atom::new(&local), space);
    Ok(wrap(vm, n))
}

fn create_text(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let n = page(vm).doc.create_text(text);
    Ok(wrap(vm, n))
}

fn create_comment(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let n = page(vm).doc.create(Data::Comment(text));
    Ok(wrap(vm, n))
}

fn create_fragment(vm: &mut Vm, _: Args) -> R {
    let n = page(vm).doc.create(Data::Fragment);
    Ok(wrap(vm, n))
}

/// The old way to make events; they get their type later.
fn create_event(vm: &mut Vm, args: Args) -> R {
    let kind = text_arg(vm, args, 0)?;
    let name = match kind.to_ascii_lowercase().trim_end_matches('s') {
        "mouseevent" => "MouseEvent",
        "uievent" => "UIEvent",
        "customevent" => "CustomEvent",
        "keyboardevent" => "KeyboardEvent",
        "event" | "htmlevent" => "Event",
        _ => {
            let m = format!("The provided event type ('{kind}') is invalid.");
            return Err(dom_error(vm, "NotSupportedError", &m));
        }
    };
    let global = Value::object(vm.global());
    let f = vm.get_str(global, name)?;
    let empty = name_value(vm, "");
    vm.construct(f, &[empty], f)
}

fn import_node(vm: &mut Vm, args: Args) -> R {
    let n = node_arg(vm, args, 0)?;
    let o = args.get(vm, 1);
    let deep = if o.is_object() { false } else { vm.truthy(o) };
    let p = page(vm);
    let copy = p.doc.clone_node(n, deep);
    let all: Vec<NodeId> = p.doc.subtree(copy);
    for n in all {
        super::html::created(vm, n);
    }
    Ok(wrap(vm, copy))
}

fn adopt_node(vm: &mut Vm, args: Args) -> R {
    let n = node_arg(vm, args, 0)?;
    page(vm).doc.remove(n);
    Ok(wrap(vm, n))
}

// ---- places ----------------------------------------------------------------------------------------

/// Elements at a point of the window, the top one first.
pub(crate) fn elements_at(p: &mut Page, x: f32, y: f32) -> Vec<NodeId> {
    p.refresh_scene();
    let k = p.scale();
    let (w, h) = p.viewport();
    if !(0.0..w).contains(&x) || !(0.0..h).contains(&y) {
        return Vec::new();
    }
    let mut out: Vec<NodeId> = Vec::new();
    for t in p.scene.hits(tb_gfx::pt(x * k, y * k)) {
        // Texts stand for the elements that they are in.
        let n = if p.doc.element(t.node).is_some() { Some(t.node) } else { p.doc.parent_element(t.node) };
        if let Some(n) = n
            && !out.contains(&n)
        {
            out.push(n);
        }
    }
    if let Some(r) = p.doc.document_element()
        && !out.contains(&r)
    {
        out.push(r);
    }
    out
}

fn point_arg(vm: &mut Vm, args: Args) -> JsResult<(f32, f32)> {
    Ok((num_arg(vm, args, 0)? as f32, num_arg(vm, args, 1)? as f32))
}

fn element_from_point(vm: &mut Vm, args: Args) -> R {
    let (x, y) = point_arg(vm, args)?;
    let n = elements_at(page(vm), x, y).first().copied();
    Ok(wrap_opt(vm, n))
}

fn elements_from_point(vm: &mut Vm, args: Args) -> R {
    let (x, y) = point_arg(vm, args)?;
    let all = elements_at(page(vm), x, y);
    Ok(wrap_all(vm, &all))
}

// ---- the whole screen --------------------------------------------------------------------------------

/// Shows an element on the whole screen, or ends that.
pub(crate) fn set_fullscreen(vm: &mut Vm, n: Option<NodeId>) -> R {
    let p = page(vm);
    let old = p.js.fullscreen;
    if old != n {
        if let Some(o) = old {
            p.top.retain(|t| *t != o);
            p.doc.set_state(o, state::FULLSCREEN, false);
        }
        if let Some(n) = n {
            p.top.retain(|t| *t != n);
            p.top.push(n);
            p.doc.set_state(n, state::FULLSCREEN, true);
        }
        p.js.fullscreen = n;
        p.needs_paint = true;
        p.out.push_back(crate::Event::Fullscreen(n.is_some()));
        if let Some(target) = n.or(old) {
            super::fire_later(vm, super::Later::Bubbling(target, "fullscreenchange"));
        }
    }
    let promise = vm.new_promise();
    vm.resolve_promise(promise, Value::UNDEFINED);
    Ok(Value::object(promise))
}

fn exit_fullscreen(vm: &mut Vm, _: Args) -> R {
    set_fullscreen(vm, None)
}

fn fullscreen_element(vm: &mut Vm, _: Args) -> R {
    let n = page(vm).js.fullscreen;
    Ok(wrap_opt(vm, n))
}

// ---- other things ----------------------------------------------------------------------------------------

/// Whether the date of a cookie is over.
fn is_over(vm: &mut Vm, date: &str) -> bool {
    let global = Value::object(vm.global());
    let Ok(date_class) = vm.get_str(global, "Date") else { return false };
    let text = vm.str(date);
    let Ok(v) = vm.invoke(date_class, "parse", &[text]) else { return false };
    let now = tb_js::Host::now(page(vm));
    v.is_number() && v.as_num() < now
}

fn cookie(vm: &mut Vm, _: Args) -> R {
    let all: Vec<String> = page(vm).js.cookies.iter().map(|(k, v)| format!("{k}={v}")).collect();
    Ok(vm.str(&all.join("; ")))
}

fn set_cookie(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let mut parts = text.split(';');
    let (name, value) = parts.next().unwrap_or("").split_once('=').unwrap_or(("", ""));
    let (name, value) = (name.trim().to_string(), value.trim().to_string());
    let mut gone = false;
    for p in parts {
        let (k, v) = p.split_once('=').unwrap_or((p, ""));
        match &k.trim().to_ascii_lowercase()[..] {
            "max-age" => gone |= v.trim().parse::<f64>().is_ok_and(|v| v <= 0.0),
            "expires" => gone |= is_over(vm, v.trim()),
            _ => {}
        }
    }
    let all = &mut page(vm).js.cookies;
    let at = all.iter().position(|c| c.0 == name);
    match at {
        Some(i) if gone => {
            all.remove(i);
        }
        Some(i) => all[i].1 = value,
        None if !gone => all.push((name, value)),
        None => {}
    }
    Ok(Value::UNDEFINED)
}

fn exec_command(vm: &mut Vm, args: Args) -> R {
    let name = text_arg(vm, args, 0)?.to_ascii_lowercase();
    if name == "inserttext" {
        let text = args.get(vm, 2);
        let text = if text.is_undefined() { String::new() } else { vm.to_text(text)? };
        return Ok(Value::bool(crate::input::insert(vm, &text)));
    }
    Ok(Value::bool(crate::input::command(vm, &name)))
}

fn is_command_supported(vm: &mut Vm, args: Args) -> R {
    let name = text_arg(vm, args, 0)?.to_ascii_lowercase();
    Ok(Value::bool(matches!(
        &name[..],
        "copy" | "cut" | "paste" | "selectall" | "undo" | "redo" | "delete" | "inserttext"
    )))
}

fn write(vm: &mut Vm, _: Args) -> R {
    Err(dom_error(vm, "NotSupportedError", "document.write() is not supported; insert nodes or use innerHTML instead"))
}

/// Reads a document from a text.
fn parse_document(vm: &mut Vm, text: &str, kind: &str) -> NodeId {
    let p = page(vm);
    let doc = p.doc.create(Data::Fragment);
    p.js.documents.insert(doc);
    if kind == "text/html" {
        let (parsed, _) = tb_dom::html::parse(text);
        for c in parsed.children(Document::ROOT) {
            let copy = copy_from(&mut p.doc, &parsed, c);
            let _ = p.doc.append(doc, copy);
        }
        return doc;
    }
    // Other languages have no parts that can be left out, which is how fragments are read.
    let body = text.trim_start_matches('\u{feff}').trim();
    let body = match body.strip_prefix("<?xml") {
        Some(rest) => rest.split_once("?>").map_or(body, |r| r.1),
        None => body,
    };
    let context = p.doc.create_element(names::TEMPLATE, Namespace::Html);
    let f = element::parse(vm, body, context);
    let _ = page(vm).doc.append(doc, f);
    doc
}

/// Copies nodes from another document, with everything inside.
fn copy_from(to: &mut Document, from: &Document, top: NodeId) -> NodeId {
    let make = |to: &mut Document, n: NodeId| match &from.node(n).data {
        Data::Element(e) => {
            let c = to.create_element(e.name, e.namespace);
            for tb_dom::Attribute { name, value } in &e.attributes {
                to.set_attribute(c, *name, value.clone());
            }
            c
        }
        d => to.create(match d {
            Data::Text(t) => Data::Text(t.clone()),
            Data::Comment(t) => Data::Comment(t.clone()),
            Data::Doctype => Data::Doctype,
            _ => Data::Fragment,
        }),
    };
    let copy = make(to, top);
    let mut stack = vec![(top, copy)];
    while let Some((old, new)) = stack.pop() {
        let content = from.element(old).and_then(|e| e.content).zip(to.element(new).and_then(|e| e.content));
        for (old, new) in [(old, new)].into_iter().chain(content) {
            for c in from.children(old) {
                let k = make(to, c);
                let _ = to.append(new, k);
                stack.push((c, k));
            }
        }
    }
    copy
}

fn parse_from_string(vm: &mut Vm, args: Args) -> R {
    let (text, kind) = (text_arg(vm, args, 0)?, text_arg(vm, args, 1)?);
    if !matches!(&kind[..], "text/html" | "text/xml" | "application/xml" | "application/xhtml+xml" | "image/svg+xml") {
        return vm.type_error(format!("The provided value '{kind}' is not a valid enum value of type SupportedType."));
    }
    let n = parse_document(vm, &text, &kind);
    Ok(wrap(vm, n))
}

fn create_html_document(vm: &mut Vm, args: Args) -> R {
    let title = opt_text_arg(vm, args, 0)?;
    let n = parse_document(vm, "<!DOCTYPE html><html><head></head><body></body></html>", "text/html");
    if let Some(t) = title {
        let d = &mut page(vm).doc;
        if let Some(head) = part(d, n, names::HEAD) {
            let e = d.create_element(names::TITLE, Namespace::Html);
            let _ = d.append(head, e);
            node::set_text_content(vm, e, &t);
        }
    }
    Ok(wrap(vm, n))
}

fn serialize(vm: &mut Vm, args: Args) -> R {
    let n = node_arg(vm, args, 0)?;
    let text = to_xml(&page(vm).doc, n);
    Ok(vm.str(&text))
}

/// Writes nodes in the way that XML needs, for instance to make an image from a drawing.
pub(crate) fn to_xml(d: &Document, top: NodeId) -> String {
    let escape = |s: &str, quote: bool, out: &mut String| {
        for c in s.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' if quote => out.push_str("&quot;"),
                c => out.push(c),
            }
        }
    };
    let mut out = String::new();
    // What is still to be written, the next last: a node and the namespace around it, or an end.
    // There is no recursion, since trees can be deep.
    let mut todo = vec![(top, None, false)];
    while let Some((n, around, is_end)) = todo.pop() {
        let (top, inner) = match &d.node(n).data {
            Data::Element(e) if is_end => {
                out.push_str(&format!("</{}>", e.name.as_str()));
                continue;
            }
            Data::Text(t) => {
                escape(t, false, &mut out);
                continue;
            }
            Data::Comment(t) => {
                out.push_str(&format!("<!--{t}-->"));
                continue;
            }
            Data::Doctype => {
                out.push_str("<!DOCTYPE html>");
                continue;
            }
            Data::Element(e) => {
                out.push('<');
                out.push_str(e.name.as_str());
                if around != Some(e.namespace) && !e.has_attribute(names::XMLNS) {
                    out.push_str(&format!(" xmlns=\"{}\"", e.namespace.uri()));
                }
                let uses = |p: &str| e.attributes.iter().any(|a| a.name.as_str().starts_with(p));
                if uses("xlink:") && !uses("xmlns:xlink") {
                    out.push_str(" xmlns:xlink=\"http://www.w3.org/1999/xlink\"");
                }
                for tb_dom::Attribute { name: k, value: v } in &e.attributes {
                    out.push_str(&format!(" {}=\"", k.as_str()));
                    escape(v, true, &mut out);
                    out.push('"');
                }
                let top = e.content.unwrap_or(n);
                if d.node(top).first_child.is_none() && e.namespace != Namespace::Html {
                    out.push_str("/>");
                    continue;
                }
                out.push('>');
                todo.push((n, around, true));
                (top, Some(e.namespace))
            }
            _ => (n, around),
        };
        let start = todo.len();
        todo.extend(d.children(top).map(|c| (c, inner, false)));
        todo[start..].reverse();
    }
    out
}

fn matches_feature(_: &mut Vm, _: Args) -> R {
    Ok(Value::TRUE)
}

pub(crate) fn install(vm: &mut Vm) {
    let p = interface(vm, "Document", Some("Node"), None);
    node::parent_mixin(vm, p);
    properties(
        vm,
        p,
        &[
            ("documentElement", document_element, None),
            ("head", head, None),
            ("body", body, Some(set_body)),
            ("title", title, Some(set_title)),
            ("URL", url, None),
            ("documentURI", url, None),
            ("domain", domain, None),
            ("referrer", |vm, _| Ok(name_value(vm, "")), None),
            ("readyState", ready_state, None),
            ("characterSet", |vm, _| Ok(name_value(vm, "UTF-8")), None),
            ("charset", |vm, _| Ok(name_value(vm, "UTF-8")), None),
            ("contentType", |vm, _| Ok(name_value(vm, "text/html")), None),
            ("compatMode", |vm, _| Ok(name_value(vm, "CSS1Compat")), None),
            ("doctype", doctype, None),
            ("defaultView", default_view, None),
            ("location", window::location, Some(window::set_location)),
            ("activeElement", active_element, None),
            ("currentScript", current_script, None),
            ("scrollingElement", scrolling_element, None),
            ("hidden", |_, _| Ok(Value::FALSE), None),
            ("visibilityState", |vm, _| Ok(name_value(vm, "visible")), None),
            ("forms", |vm, args| collection(vm, args, lists::Members::Forms), None),
            ("images", |vm, args| collection(vm, args, lists::Members::Images), None),
            ("links", |vm, args| collection(vm, args, lists::Members::Links), None),
            ("scripts", |vm, args| collection(vm, args, lists::Members::Scripts), None),
            ("styleSheets", super::style::sheets, None),
            ("adoptedStyleSheets", super::style::adopted, Some(super::style::set_adopted)),
            ("cookie", cookie, Some(set_cookie)),
            ("fullscreenElement", fullscreen_element, None),
            ("fullscreenEnabled", |_, _| Ok(Value::TRUE), None),
            (
                "implementation",
                |vm, _| {
                    let p = proto(vm, "DOMImplementation");
                    Ok(Value::object(vm.heap.new_object(Some(p), tb_js::Kind::Ordinary)))
                },
                None,
            ),
        ],
    );
    vm.methods(
        p,
        &[
            ("getElementById", 1, by_id),
            ("getElementsByName", 1, by_name),
            ("getElementsByTagName", 1, |vm, args| element::by_tag(vm, args, 0)),
            ("getElementsByTagNameNS", 2, |vm, args| element::by_tag(vm, args, 1)),
            ("getElementsByClassName", 1, element::by_class),
            ("createElement", 1, create_element),
            ("createElementNS", 2, create_element_ns),
            ("createTextNode", 1, create_text),
            ("createComment", 1, create_comment),
            ("createDocumentFragment", 0, create_fragment),
            ("createAttribute", 1, element::create_attribute),
            ("createEvent", 1, create_event),
            ("importNode", 1, import_node),
            ("adoptNode", 1, adopt_node),
            ("elementFromPoint", 2, element_from_point),
            ("elementsFromPoint", 2, elements_from_point),
            ("hasFocus", 0, has_focus),
            ("exitFullscreen", 0, exit_fullscreen),
            ("execCommand", 1, exec_command),
            ("queryCommandSupported", 1, is_command_supported),
            ("write", 1, write),
            ("writeln", 1, write),
        ],
    );
    events::handlers(vm, p, events::COMMON_HANDLERS);
    events::handlers(vm, p, "readystatechange visibilitychange fullscreenchange fullscreenerror DOMContentLoaded");
    interface(vm, "HTMLDocument", Some("Document"), None);
    interface(vm, "XMLDocument", Some("Document"), None);

    let p = interface(vm, "DOMImplementation", None, None);
    vm.methods(p, &[("createHTMLDocument", 0, create_html_document), ("hasFeature", 0, matches_feature)]);
    let p = interface(vm, "DOMParser", None, Some((0, |vm, args| make_empty(vm, args, "DOMParser"))));
    vm.methods(p, &[("parseFromString", 2, parse_from_string)]);
    let p = interface(vm, "XMLSerializer", None, Some((0, |vm, args| make_empty(vm, args, "XMLSerializer"))));
    vm.methods(p, &[("serializeToString", 1, serialize)]);
}

/// Makes an object without anything of its own.
fn make_empty(vm: &mut Vm, args: Args, name: &str) -> R {
    let default = proto(vm, name);
    let p = vm.proto_from(args.new_target(), default)?;
    Ok(Value::object(vm.heap.new_object(Some(p), tb_js::Kind::Ordinary)))
}
