//! What the elements of HTML have beyond those of other languages.

use super::{
    R, bool_arg, call_reporting, dom_error, events, fire_later, interface, lists, name_value, new_thing, node,
    node_arg, num_arg, opt_num_arg, opt_text_arg, page, plain_object, properties, proto, text_arg, this_node, wrap,
    wrap_opt,
};
use crate::forms::{self, Kind, flaw};
use crate::page::Page;
use crate::resources::Look;
use events::{Init, Owner};
use std::collections::{HashMap, HashSet, VecDeque};
use tb_css::types::{Display, Visibility, WhiteSpaceCollapse};
use tb_dom::{Atom, Change, Data, Document, Namespace, NodeId, names, state};
use tb_js::{Args, JsResult, Marker, NativeFn, ObjId, PropKey, Root, Value, Vm};

// ---- properties that stand for attributes ------------------------------------------------------

/// How a property shows an attribute.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Reflect {
    Text,
    /// `null` if the attribute is missing.
    OrNull,
    /// Whether the attribute is there.
    Flag,
    /// The opposite of a word such as `false`; true if the attribute is missing.
    Unless(&'static str),
    Int(i32),
    Uint(u32),
    /// A complete address.
    Url,
    TabIndex,
    /// One of some words. The first one stands for a missing attribute, the second for any
    /// other value.
    Choice(&'static [&'static str]),
}
use Reflect::*;

pub(crate) type Reflected = (&'static str, &'static str, Reflect);

pub(crate) fn reflect(vm: &mut Vm, target: ObjId, list: &[Reflected]) {
    for (name, attribute, kind) in list {
        let all = &mut page(vm).js.reflected;
        all.push((Atom::new(attribute), *kind));
        let data = Value::uint(all.len() as u32 - 1);
        vm.accessor_with(target, name, get_reflected, Some(set_reflected), data, tb_js::attr::ALL);
    }
}

fn reflected(vm: &mut Vm, args: Args) -> JsResult<(NodeId, Atom, Reflect)> {
    let n = this_node(vm, args)?;
    let i = vm.captured(args, 0).as_num() as usize;
    let (name, kind) = page(vm).js.reflected[i];
    Ok((n, name, kind))
}

/// The number at the start of a text, as HTML reads it.
pub(crate) fn leading_int(s: &str) -> Option<i64> {
    let t = s.trim_ascii_start();
    let sign = usize::from(t.starts_with(['-', '+']));
    let end = t[sign..].bytes().position(|b| !b.is_ascii_digit()).map_or(t.len(), |i| i + sign);
    t[..end].parse().ok()
}

/// Whether the keyboard can go to an element.
pub(crate) fn is_focusable(doc: &Document, n: NodeId) -> bool {
    let Some(e) = doc.element(n) else { return false };
    if e.attribute(names::TABINDEX).and_then(|v| leading_int(v)).is_some() {
        return !tb_css::selector::is_disabled(doc, n);
    }
    if e.namespace != Namespace::Html {
        return e.namespace == Namespace::Svg && e.name == names::A && e.has_attribute(names::HREF);
    }
    match e.name {
        names::A | names::AREA => e.has_attribute(names::HREF),
        names::BUTTON | names::SELECT | names::TEXTAREA => !tb_css::selector::is_disabled(doc, n),
        names::INPUT => Kind::of_element(e) != Some(Kind::Hidden) && !tb_css::selector::is_disabled(doc, n),
        names::DIALOG => e.has_attribute(names::OPEN),
        names::SUMMARY => doc.parent(n).is_some_and(|p| {
            doc.is_element(p, names::DETAILS)
                && doc.element_children(p).find(|c| doc.is_element(*c, names::SUMMARY)) == Some(n)
        }),
        _ => tb_css::selector::is_content_editable(doc, n),
    }
}

fn get_reflected(vm: &mut Vm, args: Args) -> R {
    let (n, name, kind) = reflected(vm, args)?;
    let p = page(vm);
    let v = p.doc.attribute(n, name).cloned();
    Ok(match kind {
        Text => vm.str(v.as_deref().unwrap_or("")),
        OrNull => v.map_or(Value::NULL, |v| vm.str(&v)),
        Flag => Value::bool(v.is_some()),
        Unless(word) => Value::bool(v.is_none_or(|v| !v.eq_ignore_ascii_case(word))),
        Int(d) => Value::int(v.and_then(|v| leading_int(&v)).and_then(|v| i32::try_from(v).ok()).unwrap_or(d)),
        Uint(d) => {
            let v = v.and_then(|v| leading_int(&v)).filter(|v| (0..1 << 31).contains(v));
            Value::uint(v.map_or(d, |v| v as u32))
        }
        Url => match v {
            Some(v) => {
                let url = p.base.join(&v).map_or_else(|| v.to_string(), |u| u.to_string());
                vm.str(&url)
            }
            None => name_value(vm, ""),
        },
        TabIndex => {
            let own = v.and_then(|v| leading_int(&v)).map(|v| v as i32);
            Value::int(own.unwrap_or(if is_focusable(&p.doc, n) { 0 } else { -1 }))
        }
        Choice(words) => {
            let word = match v {
                None => words[0],
                Some(v) => words[1..].iter().find(|w| w.eq_ignore_ascii_case(&v)).copied().unwrap_or(words[1]),
            };
            name_value(vm, word)
        }
    })
}

fn set_reflected(vm: &mut Vm, args: Args) -> R {
    let (n, name, kind) = reflected(vm, args)?;
    let v = args.get(vm, 0);
    let text = match kind {
        Flag => {
            if vm.truthy(v) {
                String::new()
            } else {
                page(vm).doc.remove_attribute(n, name);
                return Ok(Value::UNDEFINED);
            }
        }
        OrNull if v.is_nullish() => {
            page(vm).doc.remove_attribute(n, name);
            return Ok(Value::UNDEFINED);
        }
        Unless(word) => if vm.truthy(v) { "true" } else { word }.to_string(),
        Int(_) | TabIndex => vm.to_int32(v)?.to_string(),
        Uint(_) => (vm.to_uint32(v)? & 0x7fff_ffff).to_string(),
        _ => vm.to_text(v)?,
    };
    set_attribute(vm, n, name, &text);
    Ok(Value::UNDEFINED)
}

/// Sets an attribute. Images load their files even if they are in no document.
pub(crate) fn set_attribute(vm: &mut Vm, n: NodeId, name: Atom, value: &str) {
    let p = page(vm);
    p.doc.set_attribute(n, name, value);
    if (name == names::SRC || name == names::SRCSET) && !p.doc.node(n).connected && p.doc.is_element(n, names::IMG) {
        p.choose_image(n);
    }
}

const TYPES_OF_BUTTONS: &[&str] = &["submit", "submit", "reset", "button"];
const METHODS: &[&str] = &["get", "get", "post", "dialog"];
const ENCODINGS: &[&str] =
    &["application/x-www-form-urlencoded", "application/x-www-form-urlencoded", "multipart/form-data", "text/plain"];
const ACTIONS: &[&str] = &["toggle", "toggle", "show", "hide"];
const OWN_METHODS: &[&str] = &["", "get", "post", "dialog"];
const OWN_ENCODINGS: &[&str] = &["", "application/x-www-form-urlencoded", "multipart/form-data", "text/plain"];
const DIRECTIONS: &[&str] = &["", "", "ltr", "rtl", "auto"];

/// Interfaces, the names of their elements, and their simple properties.
#[rustfmt::skip]
const INTERFACES: &[(&str, &str, &[Reflected])] = &[
    ("HTMLHtmlElement", "html", &[]),
    ("HTMLHeadElement", "head", &[]),
    ("HTMLBodyElement", "body", &[]),
    ("HTMLTitleElement", "title", &[]),
    ("HTMLBaseElement", "base", &[("href", "href", Url), ("target", "target", Text)]),
    ("HTMLMetaElement", "meta", &[
        ("name", "name", Text), ("content", "content", Text), ("httpEquiv", "http-equiv", Text), ("media", "media", Text),
    ]),
    ("HTMLLinkElement", "link", &[
        ("href", "href", Url), ("rel", "rel", Text), ("media", "media", Text), ("type", "type", Text),
        ("as", "as", Text), ("crossOrigin", "crossorigin", OrNull), ("integrity", "integrity", Text),
        ("hreflang", "hreflang", Text), ("disabled", "disabled", Flag),
    ]),
    ("HTMLStyleElement", "style", &[("media", "media", Text), ("type", "type", Text)]),
    ("HTMLScriptElement", "script", &[
        ("src", "src", Url), ("type", "type", Text), ("async", "async", Flag), ("defer", "defer", Flag),
        ("noModule", "nomodule", Flag), ("crossOrigin", "crossorigin", OrNull), ("integrity", "integrity", Text),
    ]),
    ("HTMLDivElement", "div", &[]),
    ("HTMLSpanElement", "span", &[]),
    ("HTMLParagraphElement", "p", &[]),
    ("HTMLHeadingElement", "h1 h2 h3 h4 h5 h6", &[]),
    ("HTMLPreElement", "pre", &[]),
    ("HTMLBRElement", "br", &[]),
    ("HTMLHRElement", "hr", &[]),
    ("HTMLQuoteElement", "blockquote q", &[("cite", "cite", Url)]),
    ("HTMLModElement", "ins del", &[("cite", "cite", Url), ("dateTime", "datetime", Text)]),
    ("HTMLUListElement", "ul", &[]),
    ("HTMLOListElement", "ol", &[
        ("start", "start", Int(1)), ("reversed", "reversed", Flag), ("type", "type", Text),
    ]),
    ("HTMLLIElement", "li", &[("value", "value", Int(0))]),
    ("HTMLDListElement", "dl", &[]),
    ("HTMLMenuElement", "menu", &[]),
    ("HTMLAnchorElement", "a", &[
        ("target", "target", Text), ("rel", "rel", Text), ("download", "download", Text), ("type", "type", Text),
        ("hreflang", "hreflang", Text), ("ping", "ping", Text), ("referrerPolicy", "referrerpolicy", Text),
    ]),
    ("HTMLAreaElement", "area", &[
        ("target", "target", Text), ("rel", "rel", Text), ("download", "download", Text), ("alt", "alt", Text),
        ("coords", "coords", Text), ("shape", "shape", Text),
    ]),
    ("HTMLMapElement", "map", &[("name", "name", Text)]),
    ("HTMLImageElement", "img", &[
        ("alt", "alt", Text), ("src", "src", Url), ("srcset", "srcset", Text), ("sizes", "sizes", Text),
        ("crossOrigin", "crossorigin", OrNull), ("useMap", "usemap", Text), ("isMap", "ismap", Flag),
        ("loading", "loading", Choice(&["eager", "eager", "lazy"])),
        ("decoding", "decoding", Choice(&["auto", "auto", "sync", "async"])),
        ("fetchPriority", "fetchpriority", Choice(&["auto", "auto", "high", "low"])),
        ("referrerPolicy", "referrerpolicy", Text),
    ]),
    ("HTMLPictureElement", "picture", &[]),
    ("HTMLSourceElement", "source", &[
        ("src", "src", Url), ("srcset", "srcset", Text), ("sizes", "sizes", Text), ("media", "media", Text),
        ("type", "type", Text), ("width", "width", Uint(0)), ("height", "height", Uint(0)),
    ]),
    ("HTMLCanvasElement", "canvas", &[("width", "width", Uint(300)), ("height", "height", Uint(150))]),
    ("HTMLTableElement", "table", &[]),
    ("HTMLTableCaptionElement", "caption", &[]),
    ("HTMLTableSectionElement", "thead tbody tfoot", &[]),
    ("HTMLTableRowElement", "tr", &[]),
    ("HTMLTableCellElement", "td th", &[
        ("colSpan", "colspan", Uint(1)), ("rowSpan", "rowspan", Uint(1)), ("headers", "headers", Text),
        ("scope", "scope", Text), ("abbr", "abbr", Text),
    ]),
    ("HTMLTableColElement", "col colgroup", &[("span", "span", Uint(1))]),
    ("HTMLFormElement", "form", &[
        ("acceptCharset", "accept-charset", Text), ("action", "action", Url), ("autocomplete", "autocomplete", Text),
        ("enctype", "enctype", Choice(ENCODINGS)), ("encoding", "enctype", Choice(ENCODINGS)),
        ("method", "method", Choice(METHODS)), ("name", "name", Text), ("noValidate", "novalidate", Flag),
        ("target", "target", Text), ("rel", "rel", Text),
    ]),
    ("HTMLInputElement", "input", &[
        ("accept", "accept", Text), ("alt", "alt", Text), ("autocomplete", "autocomplete", Text),
        ("defaultChecked", "checked", Flag), ("defaultValue", "value", Text), ("dirName", "dirname", Text),
        ("disabled", "disabled", Flag), ("max", "max", Text), ("maxLength", "maxlength", Int(-1)),
        ("min", "min", Text), ("minLength", "minlength", Int(-1)), ("multiple", "multiple", Flag),
        ("name", "name", Text), ("pattern", "pattern", Text), ("placeholder", "placeholder", Text),
        ("readOnly", "readonly", Flag), ("required", "required", Flag), ("size", "size", Uint(20)),
        ("src", "src", Url), ("step", "step", Text), ("capture", "capture", Text),
        ("formAction", "formaction", Url), ("formMethod", "formmethod", Choice(OWN_METHODS)),
        ("popoverTargetAction", "popovertargetaction", Choice(ACTIONS)),
        ("formEnctype", "formenctype", Choice(OWN_ENCODINGS)), ("formNoValidate", "formnovalidate", Flag),
        ("formTarget", "formtarget", Text), ("width", "width", Uint(0)), ("height", "height", Uint(0)),
    ]),
    ("HTMLTextAreaElement", "textarea", &[
        ("autocomplete", "autocomplete", Text), ("cols", "cols", Uint(20)), ("dirName", "dirname", Text),
        ("disabled", "disabled", Flag), ("maxLength", "maxlength", Int(-1)), ("minLength", "minlength", Int(-1)),
        ("name", "name", Text), ("placeholder", "placeholder", Text), ("readOnly", "readonly", Flag),
        ("required", "required", Flag), ("rows", "rows", Uint(2)), ("wrap", "wrap", Text),
    ]),
    ("HTMLSelectElement", "select", &[
        ("autocomplete", "autocomplete", Text), ("disabled", "disabled", Flag), ("multiple", "multiple", Flag),
        ("name", "name", Text), ("required", "required", Flag), ("size", "size", Uint(0)),
    ]),
    ("HTMLOptionElement", "option", &[("disabled", "disabled", Flag), ("defaultSelected", "selected", Flag)]),
    ("HTMLOptGroupElement", "optgroup", &[("disabled", "disabled", Flag), ("label", "label", Text)]),
    ("HTMLDataListElement", "datalist", &[]),
    ("HTMLButtonElement", "button", &[
        ("disabled", "disabled", Flag), ("name", "name", Text), ("type", "type", Choice(TYPES_OF_BUTTONS)),
        ("value", "value", Text), ("formAction", "formaction", Url), ("formMethod", "formmethod", Choice(OWN_METHODS)),
        ("formEnctype", "formenctype", Choice(OWN_ENCODINGS)), ("formNoValidate", "formnovalidate", Flag),
        ("formTarget", "formtarget", Text), ("popoverTargetAction", "popovertargetaction", Choice(ACTIONS)),
    ]),
    ("HTMLLabelElement", "label", &[("htmlFor", "for", Text)]),
    ("HTMLFieldSetElement", "fieldset", &[("disabled", "disabled", Flag), ("name", "name", Text)]),
    ("HTMLLegendElement", "legend", &[]),
    ("HTMLOutputElement", "output", &[("name", "name", Text)]),
    ("HTMLProgressElement", "progress", &[]),
    ("HTMLMeterElement", "meter", &[]),
    ("HTMLDetailsElement", "details", &[("open", "open", Flag), ("name", "name", Text)]),
    ("HTMLDialogElement", "dialog", &[("open", "open", Flag), ("closedBy", "closedby", Text)]),
    ("HTMLTemplateElement", "template", &[]),
    ("HTMLSlotElement", "slot", &[("name", "name", Text)]),
    ("HTMLTimeElement", "time", &[("dateTime", "datetime", Text)]),
    ("HTMLDataElement", "data", &[("value", "value", Text)]),
    ("HTMLUnknownElement", "", &[]),
];

/// The name of the interface for an element.
pub(crate) fn interface_of(space: Namespace, name: Atom) -> &'static str {
    match space {
        Namespace::Svg => return super::svg::interface_of(name),
        Namespace::MathMl => return "MathMLElement",
        Namespace::Html => {}
    }
    let name = name.as_str();
    if let Some(i) = INTERFACES.iter().find(|i| i.1.split(' ').any(|n| n == name)) {
        return i.0;
    }
    let plain = [
        "abbr",
        "address",
        "article",
        "aside",
        "b",
        "bdi",
        "bdo",
        "cite",
        "code",
        "dd",
        "dfn",
        "dt",
        "em",
        "figcaption",
        "figure",
        "footer",
        "header",
        "hgroup",
        "i",
        "kbd",
        "main",
        "mark",
        "nav",
        "noscript",
        "rp",
        "rt",
        "ruby",
        "s",
        "samp",
        "search",
        "section",
        "small",
        "strong",
        "sub",
        "summary",
        "sup",
        "u",
        "var",
        "wbr",
    ];
    if plain.contains(&name) || name.contains('-') { "HTMLElement" } else { "HTMLUnknownElement" }
}

// ---- what all elements have --------------------------------------------------------------------

/// The text of an element as it is shown.
fn inner_text_of(p: &mut Page, n: NodeId) -> String {
    visible_text(p, n, None)
}

/// The text that is shown in an element, or only the given parts of it.
pub(crate) fn visible_text(p: &mut Page, n: NodeId, parts: Option<&HashMap<NodeId, (usize, usize)>>) -> String {
    p.update_layout();
    let shown = p.styler.style(n).is_some_and(|s| s.boxes.display != Display::None);
    if !shown && parts.is_none() {
        return p.doc.text_content(n);
    }
    struct Out {
        text: String,
        /// Line breaks to come before the next text.
        breaks: usize,
        space: bool,
    }
    impl Out {
        fn need(&mut self, n: usize) {
            self.breaks = self.breaks.max(n);
            self.space = false;
        }
        fn put(&mut self, s: &str) {
            if s.is_empty() {
                return;
            }
            if self.breaks > 0 {
                if !self.text.is_empty() {
                    self.text.push_str(&"\n".repeat(self.breaks));
                }
                self.breaks = 0;
            }
            self.text.push_str(s);
        }
    }
    let mut out = Out { text: String::new(), breaks: 0, space: false };
    enum Step {
        Enter(NodeId),
        Leave(NodeId, usize),
    }
    let mut stack = vec![Step::Enter(n)];
    let d = &p.doc;
    while let Some(step) = stack.pop() {
        match step {
            Step::Enter(c) => match &d.node(c).data {
                Data::Text(t) => {
                    let mut t = &t[..];
                    // Spaces at the ends of what is selected are in the middle of a line.
                    let (mut opens, mut ends) = (false, false);
                    if let Some(all) = parts {
                        let Some((a, b)) = all.get(&c) else { continue };
                        let is_space = |c: char| c.is_ascii_whitespace();
                        opens = t.get(..*a).is_some_and(|t| t.ends_with(|c| !is_space(c)));
                        ends = t.get(*b..).is_some_and(|t| t.contains(|c| !is_space(c)));
                        t = t.get(*a..*b).unwrap_or("");
                        opens &= t.starts_with(is_space);
                    }
                    let Some(q) = d.parent(c) else { continue };
                    let Some(s) = p.styler.style(q) else { continue };
                    // Text next to shapes is not drawn.
                    let is_stray = d.element(q).is_some_and(|e| {
                        e.namespace == Namespace::Svg && !matches!(e.name.as_str(), "text" | "tspan" | "textPath" | "a")
                    });
                    if s.ink.visibility != Visibility::Visible || is_stray {
                        continue;
                    }
                    let keeps = s.text.collapse;
                    if matches!(keeps, WhiteSpaceCollapse::Preserve | WhiteSpaceCollapse::BreakSpaces) {
                        if std::mem::take(&mut out.space) {
                            out.put(" ");
                        }
                        out.put(t);
                        continue;
                    }
                    if opens && out.breaks == 0 {
                        out.space = false;
                        out.put(" ");
                    }
                    for (i, word) in t.split([' ', '\n', '\t', '\r', '\u{c}']).enumerate() {
                        if i > 0 {
                            let at_start =
                                out.breaks > 0 || out.text.is_empty() || out.text.ends_with(['\n', ' ', '\t']);
                            out.space |= !at_start;
                        }
                        if !word.is_empty() {
                            if std::mem::take(&mut out.space) {
                                out.put(" ");
                            }
                            out.put(word);
                        }
                    }
                    if ends && std::mem::take(&mut out.space) {
                        out.put(" ");
                    }
                }
                Data::Element(e) => {
                    let Some(s) = p.styler.style(c).filter(|s| s.boxes.display != Display::None) else { continue };
                    if e.is_html(names::BR) {
                        out.space = false;
                        out.put("\n");
                        continue;
                    }
                    let is_svg = e.namespace == Namespace::Svg;
                    let is_control = match e.name.as_str() {
                        name if is_svg => !matches!(name, "svg" | "g" | "a" | "switch" | "text" | "tspan" | "textPath"),
                        _ => Kind::of_element(e).is_some() || e.is_html(names::CANVAS),
                    };
                    let text = s.boxes.display;
                    let breaks = if c == n {
                        0
                    } else if e.is_html(names::P) {
                        2
                    } else if is_svg {
                        usize::from(e.name.as_str() == "text")
                    } else {
                        usize::from(is_block(text))
                    };
                    if breaks > 0 {
                        out.need(breaks);
                    }
                    if text == Display::TableCell && c != n {
                        out.space = false;
                        let before = d.previous_element(c).and_then(|b| p.styler.style(b));
                        if before.is_some_and(|s| s.boxes.display == Display::TableCell) {
                            out.put("\t");
                        }
                    }
                    stack.push(Step::Leave(c, breaks));
                    if !is_control {
                        stack.extend(d.children(c).rev().map(Step::Enter));
                    }
                }
                _ => {}
            },
            Step::Leave(c, breaks) => {
                if c != n && p.styler.style(c).is_some_and(|s| s.boxes.display == Display::TableRow) {
                    out.need(1);
                }
                if breaks > 0 {
                    out.need(breaks);
                }
            }
        }
    }
    out.text
}

pub(crate) fn is_block(d: Display) -> bool {
    match d {
        Display::None | Display::Contents | Display::Inline => false,
        Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable => false,
        Display::TableCell | Display::TableRow => false,
        _ => true,
    }
}

fn inner_text(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let text = inner_text_of(page(vm), n);
    Ok(vm.str(&text))
}

fn set_inner_text(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let text = text_arg(vm, args, 0)?.replace("\r\n", "\n");
    if !text.contains('\n') {
        node::set_text_content(vm, n, &text);
        return Ok(Value::UNDEFINED);
    }
    node::as_one(vm, |vm| {
        let d = &mut page(vm).doc;
        d.remove_children(n);
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                let br = d.create_element(names::BR, Namespace::Html);
                let _ = d.append(n, br);
            }
            if !line.is_empty() {
                let t = d.create_text(line);
                let _ = d.append(n, t);
            }
        }
    });
    Ok(Value::UNDEFINED)
}

fn click(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    if !tb_css::selector::is_disabled(&page(vm).doc, n) {
        crate::input::click(vm, n);
    }
    Ok(Value::UNDEFINED)
}

fn is_content_editable(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(Value::bool(tb_css::selector::is_content_editable(&page(vm).doc, n)))
}

fn hidden(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = page(vm).doc.attribute(n, names::HIDDEN).cloned();
    Ok(match v {
        Some(v) if v.eq_ignore_ascii_case("until-found") => name_value(vm, "until-found"),
        v => Value::bool(v.is_some()),
    })
}

fn set_hidden(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    if vm.truthy(v) {
        let text = if v.is_string() { vm.to_text(v)? } else { String::new() };
        page(vm).doc.set_attribute(n, names::HIDDEN, text);
    } else {
        page(vm).doc.remove_attribute(n, names::HIDDEN);
    }
    Ok(Value::UNDEFINED)
}

fn draggable(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let d = &page(vm).doc;
    let own = d.attribute(n, names::DRAGGABLE).map(|v| &**v);
    let default = d.is_element(n, names::IMG) || d.is_element(n, names::A) && d.has_attribute(n, names::HREF);
    Ok(Value::bool(own.map_or(default, |v| v == "true")))
}

fn set_draggable(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let on = bool_arg(vm, args, 0);
    page(vm).doc.set_attribute(n, names::DRAGGABLE, if on { "true" } else { "false" });
    Ok(Value::UNDEFINED)
}

// ---- popovers and dialogs ------------------------------------------------------------------------

fn popover(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = page(vm).doc.attribute(n, names::POPOVER).cloned();
    Ok(match v.as_deref() {
        None => Value::NULL,
        Some("" | "auto") => name_value(vm, "auto"),
        Some("hint") => name_value(vm, "hint"),
        Some(_) => name_value(vm, "manual"),
    })
}

fn set_popover(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    if v.is_nullish() {
        page(vm).doc.remove_attribute(n, names::POPOVER);
    } else {
        let text = vm.to_text(v)?;
        page(vm).doc.set_attribute(n, names::POPOVER, text);
    }
    Ok(Value::UNDEFINED)
}

/// Whether a popover goes away as soon as something else is used.
pub(crate) fn is_auto_popover(doc: &Document, n: NodeId) -> bool {
    doc.attribute(n, names::POPOVER).is_some_and(|v| matches!(&**v, "" | "auto" | "hint"))
}

fn toggle_event(vm: &mut Vm, n: NodeId, kind: &'static str, was_open: bool, open: bool) -> bool {
    let word = |open: bool| if open { "open" } else { "closed" };
    let (old, new) = (name_value(vm, word(was_open)), name_value(vm, word(open)));
    let mut init = Init::new(&events::TOGGLE, kind).with("oldState", old).with("newState", new);
    if kind == "beforetoggle" && open {
        init = init.cancelable();
    }
    events::fire(vm, Owner::Node(n), init)
}

/// The open popover around an element that goes away by itself.
fn popover_around(p: &Page, n: NodeId) -> Option<NodeId> {
    let mut up = [n].into_iter().chain(p.doc.ancestors(n));
    up.find(|a| p.doc.has_state(*a, state::POPOVER_OPEN) && is_auto_popover(&p.doc, *a))
}

/// Which of two popovers was opened later.
fn upper(p: &Page, a: Option<NodeId>, b: Option<NodeId>) -> Option<NodeId> {
    let place = |n: Option<NodeId>| n.and_then(|n| p.top.iter().position(|t| *t == n));
    if place(a) >= place(b) { a } else { b }
}

/// The popover in which another one or a dialog is opened: it stays open.
fn popover_below(p: &Page, n: NodeId, source: Option<NodeId>) -> Option<NodeId> {
    let around = p.doc.parent(n).and_then(|q| popover_around(p, q));
    upper(p, around, source.and_then(|s| popover_around(p, s)))
}

/// Shows or hides a popover, for example since a button (`source`) was pressed. Returns whether
/// anything has happened.
pub(crate) fn show_popover(vm: &mut Vm, n: NodeId, open: bool, source: Option<NodeId>) -> bool {
    let p = page(vm);
    if p.doc.has_state(n, state::POPOVER_OPEN) == open || open && !p.doc.node(n).connected {
        return false;
    }
    let is_auto = is_auto_popover(&p.doc, n);
    if !open && is_auto {
        // Those that were opened from inside go with it.
        hide_popovers_above(vm, Some(n));
    }
    let is_told = toggle_event(vm, n, "beforetoggle", !open, open);
    let p = page(vm);
    if !is_told && open || p.doc.has_state(n, state::POPOVER_OPEN) == open {
        return false;
    }
    if open {
        if is_auto {
            let below = popover_below(p, n, source);
            hide_popovers_above(vm, below);
        }
        let p = page(vm);
        p.doc.set_state(n, state::POPOVER_OPEN, true);
        p.top.retain(|t| *t != n);
        p.top.push(n);
        p.js.popover_focus.push((n, p.input.focus));
        focus_inside(vm, n, false);
    } else {
        p.doc.set_state(n, state::POPOVER_OPEN, false);
        p.top.retain(|t| *t != n);
        let before = p.js.popover_focus.iter().position(|f| f.0 == n).map(|i| p.js.popover_focus.remove(i).1);
        // The focus goes back to where it was.
        if let Some(Some(before)) = before
            && p.input.focus.is_some_and(|f| p.doc.contains(n, f))
        {
            crate::input::focus(vm, Some(before), false);
        }
    }
    fire_later(vm, super::Later::Toggle(n, open));
    true
}

/// Hides all popovers that were opened later than another one, or all.
fn hide_popovers_above(vm: &mut Vm, keep: Option<NodeId>) {
    loop {
        let p = page(vm);
        let is_auto = |t: &&NodeId| p.doc.has_state(**t, state::POPOVER_OPEN) && is_auto_popover(&p.doc, **t);
        let last = p.top.iter().rev().find(is_auto).copied();
        match last {
            Some(t) if last != keep => {
                if !show_popover(vm, t, false, None) {
                    return;
                }
            }
            _ => return,
        }
    }
}

/// The popover and the dialog at which something is pressed.
pub(crate) type Pressed = (Option<NodeId>, Option<NodeId>);

pub(crate) fn pressed_at(p: &Page, target: NodeId, at: (f32, f32)) -> Pressed {
    let d = &p.doc;
    let up = || [target].into_iter().chain(d.ancestors(target));
    // The button that opens a popover belongs to it.
    let opened = up().find_map(|a| d.by_id(d.attribute(a, names::POPOVERTARGET)?));
    let opened = opened.filter(|n| d.has_state(*n, state::POPOVER_OPEN) && is_auto_popover(d, *n));
    let popover = upper(p, popover_around(p, target), opened);
    let dialog = up().find(|a| d.is_element(*a, names::DIALOG) && d.has_attribute(*a, names::OPEN));
    // The area around it is not inside.
    let is_beside = |n: NodeId| n == target && !p.bounds(n).contains(tb_gfx::pt(at.0, at.1));
    (popover, dialog.filter(|n| !is_beside(*n)))
}

/// Closes the popovers and the dialog that want it when something next to them was pressed.
pub(crate) fn dismiss(vm: &mut Vm, down: Pressed, up: Pressed) {
    if down.0 == up.0 {
        hide_popovers_above(vm, up.0);
    }
    let p = page(vm);
    let d = &p.doc;
    let all = d.descendants(Document::ROOT).filter(|n| d.is_element(*n, names::DIALOG));
    let open = p.top.iter().rev().copied().find(|t| d.is_element(*t, names::DIALOG));
    let open = open.or_else(|| all.filter(|n| d.has_attribute(*n, names::OPEN)).last());
    if let Some(n) = open.filter(|n| down.1 == up.1 && up.1 != Some(*n) && closed_by(d, *n) == "any") {
        cancel_dialog(vm, n, None);
    }
}

fn check_popover(vm: &mut Vm, args: Args) -> JsResult<NodeId> {
    let n = this_node(vm, args)?;
    if !page(vm).doc.has_attribute(n, names::POPOVER) {
        let m = "Not supported on elements that do not have a valid value for the 'popover' attribute.";
        return Err(dom_error(vm, "NotSupportedError", m));
    }
    Ok(n)
}

/// The button that is given to a function that opens a popover.
fn source_of(vm: &mut Vm, options: Value) -> JsResult<Option<NodeId>> {
    let v = if options.is_object() { super::option(vm, options, "source")? } else { Value::UNDEFINED };
    Ok(super::as_node(vm, v))
}

fn toggle_popover(vm: &mut Vm, args: Args) -> R {
    let n = check_popover(vm, args)?;
    let v = args.get(vm, 0);
    let force = if v.is_object() { super::option(vm, v, "force")? } else { v };
    let open = page(vm).doc.has_state(n, state::POPOVER_OPEN);
    let want = if force.is_undefined() { !open } else { vm.truthy(force) };
    let source = source_of(vm, v)?;
    show_popover(vm, n, want, source);
    Ok(Value::bool(page(vm).doc.has_state(n, state::POPOVER_OPEN)))
}

/// Gives the focus to the first element inside that wants it.
fn focus_inside(vm: &mut Vm, top: NodeId, any: bool) {
    let p = page(vm);
    p.update_layout();
    let usable = |n: &NodeId| p.is_displayed(*n) && is_focusable(&p.doc, *n);
    let all: Vec<NodeId> = [top].into_iter().chain(p.doc.descendants(top)).collect();
    let wants = all.iter().find(|n| p.doc.has_attribute(**n, names::AUTOFOCUS) && usable(n));
    let found = wants.or_else(|| if any { all[1..].iter().find(|n| usable(n)) } else { None }).copied();
    let found = found.or(any.then_some(top));
    if found.is_some() {
        crate::input::focus(vm, found, false);
    }
}

fn show_dialog(vm: &mut Vm, args: Args, modal: bool) -> R {
    let n = this_node(vm, args)?;
    open_dialog(vm, n, modal)?;
    Ok(Value::UNDEFINED)
}

fn open_dialog(vm: &mut Vm, n: NodeId, modal: bool) -> JsResult<()> {
    let p = page(vm);
    if p.doc.has_attribute(n, names::OPEN) {
        if p.doc.has_state(n, state::MODAL) == modal {
            return Ok(());
        }
        return Err(dom_error(vm, "InvalidStateError", "The dialog is already open."));
    }
    if modal && !p.doc.node(n).connected {
        return Err(dom_error(vm, "InvalidStateError", "The element is not in a Document."));
    }
    if !toggle_event(vm, n, "beforetoggle", false, true) {
        return Ok(());
    }
    let p = page(vm);
    p.doc.set_attribute(n, names::OPEN, "");
    p.js.popover_focus.push((n, p.input.focus));
    if modal {
        p.doc.set_state(n, state::MODAL, true);
        p.top.retain(|t| *t != n);
        p.top.push(n);
        let below = popover_below(p, n, None);
        hide_popovers_above(vm, below);
    }
    fire_later(vm, super::Later::Toggle(n, true));
    focus_inside(vm, n, true);
    Ok(())
}

/// What a dialog can be closed with by the user: `any`, `closerequest` or `none`.
pub(crate) fn closed_by(doc: &Document, n: NodeId) -> &'static str {
    let own = doc.attribute(n, Atom::new("closedby")).map(|v| v.to_ascii_lowercase());
    match own.as_deref() {
        Some("any") => "any",
        Some("closerequest") => "closerequest",
        Some("none") => "none",
        _ if doc.has_state(n, state::MODAL) => "closerequest",
        _ => "none",
    }
}

/// Does what a button asks another element for.
pub(crate) fn invoke_command(vm: &mut Vm, to: NodeId, by: NodeId, name: &str) {
    let d = &page(vm).doc;
    let is_own = name.starts_with("--");
    let name = if is_own { name.to_string() } else { name.to_ascii_lowercase() };
    let is_dialog = d.is_element(to, names::DIALOG);
    let known = match &name[..] {
        "show-modal" | "close" | "request-close" => is_dialog,
        "toggle-popover" | "show-popover" | "hide-popover" => d.has_attribute(to, names::POPOVER),
        _ => false,
    };
    if !known && !is_own {
        return;
    }
    let (source, command) = (super::wrap(vm, by), vm.str(&name));
    let init = Init::new(&events::COMMAND, "command").cancelable().with("source", source).with("command", command);
    if !events::fire(vm, Owner::Node(to), init) || is_own {
        return;
    }
    let value = page(vm).doc.attribute(by, names::VALUE).map(|v| v.to_string());
    match &name[..] {
        "show-modal" => {
            let _ = open_dialog(vm, to, true);
        }
        "close" => close_dialog(vm, to, value),
        "request-close" => cancel_dialog(vm, to, value),
        "show-popover" => {
            show_popover(vm, to, true, Some(by));
        }
        "hide-popover" => {
            show_popover(vm, to, false, Some(by));
        }
        _ => {
            let open = page(vm).doc.has_state(to, state::POPOVER_OPEN);
            show_popover(vm, to, !open, Some(by));
        }
    }
}

/// The element that an attribute with an id stands for.
fn referred<const I: usize>(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let d = &page(vm).doc;
    let to = d.attribute(n, Atom::new(REFERS[I])).and_then(|i| d.by_id(i));
    Ok(wrap_opt(vm, to))
}

fn set_referred<const I: usize>(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let to = super::opt_node_arg(vm, args, 0)?;
    let d = &mut page(vm).doc;
    let name = Atom::new(REFERS[I]);
    match to {
        None => d.remove_attribute(n, name),
        Some(t) => {
            // Something has to stand there. An element without an id gets one.
            let id = d.element(t).and_then(|e| e.id()).map(|i| i.to_string());
            let id = id.unwrap_or_else(|| {
                let id = format!("element-{}", t.index());
                d.set_attribute(t, names::ID, id.clone());
                id
            });
            d.set_attribute(n, name, id);
        }
    }
    Ok(Value::UNDEFINED)
}

const REFERS: [&str; 2] = ["popovertarget", "commandfor"];

pub(crate) fn close_dialog(vm: &mut Vm, n: NodeId, value: Option<String>) {
    let p = page(vm);
    if !p.doc.has_attribute(n, names::OPEN) {
        return;
    }
    toggle_event(vm, n, "beforetoggle", true, false);
    let p = page(vm);
    p.doc.remove_attribute(n, names::OPEN);
    p.doc.set_state(n, state::MODAL, false);
    p.top.retain(|t| *t != n);
    if let Some(v) = value {
        p.js.return_values.insert(n, v);
    }
    let before = p.js.popover_focus.iter().position(|f| f.0 == n).map(|i| p.js.popover_focus.remove(i).1);
    if let Some(b) = before {
        let b = b.filter(|b| page(vm).doc.node(*b).connected);
        crate::input::focus(vm, b, false);
    }
    fire_later(vm, super::Later::Simple(n, "close"));
    fire_later(vm, super::Later::Toggle(n, false));
}

/// Asks a dialog to close; the page can object.
pub(crate) fn cancel_dialog(vm: &mut Vm, n: NodeId, value: Option<String>) {
    let init = Init::new(&events::EVENT, "cancel").cancelable();
    if events::fire(vm, Owner::Node(n), init) {
        close_dialog(vm, n, value);
    }
}

fn return_value(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = page(vm).js.return_values.get(&n).cloned().unwrap_or_default();
    Ok(vm.str(&v))
}

fn set_return_value(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = text_arg(vm, args, 0)?;
    page(vm).js.return_values.insert(n, v);
    Ok(Value::UNDEFINED)
}

/// Sends the events that wait for the end of a script.
pub(crate) fn toggles(vm: &mut Vm) -> bool {
    let mut any = false;
    while let Some(l) = page(vm).js.later.first().copied() {
        any = true;
        page(vm).js.later.remove(0);
        match l {
            super::Later::Toggle(n, open) => {
                toggle_event(vm, n, "toggle", !open, open);
            }
            super::Later::Simple(n, kind) => {
                events::fire_simple(vm, Owner::Node(n), kind);
            }
            super::Later::Bubbling(n, kind) => {
                events::fire_bubbling(vm, Owner::Node(n), kind);
            }
        }
    }
    while !page(vm).js.toggled.is_empty() {
        any = true;
        let (n, was_open) = page(vm).js.toggled.remove(0);
        let d = &mut page(vm).doc;
        if !d.is_element(n, names::DETAILS) {
            continue;
        }
        let open = d.has_attribute(n, names::OPEN);
        // Of those with the same name only one is open.
        if open && let Some(name) = d.attribute(n, names::NAME).filter(|n| !n.is_empty()).cloned() {
            let same = |o: &NodeId| {
                *o != n
                    && d.is_element(*o, names::DETAILS)
                    && d.has_attribute(*o, names::OPEN)
                    && d.attribute(*o, names::NAME) == Some(&name)
            };
            let others: Vec<NodeId> = d.descendants(d.root_of(n)).filter(same).collect();
            for o in others {
                d.remove_attribute(o, names::OPEN);
            }
        }
        toggle_event(vm, n, "toggle", was_open, open);
    }
    any
}

// ---- links ----------------------------------------------------------------------------------------

/// The complete address of a link.
pub(crate) fn link_url(p: &Page, n: NodeId) -> Option<tb_net::Url> {
    let e = p.doc.element(n)?;
    let v = e.attribute(names::HREF).or_else(|| e.attribute(Atom::find("xlink:href")?))?;
    p.base.join(v.trim())
}

fn href(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    let text = match link_url(p, n) {
        Some(u) => u.to_string(),
        None => p.doc.attribute(n, names::HREF).map_or(String::new(), |v| v.to_string()),
    };
    Ok(vm.str(&text))
}

fn set_href(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = text_arg(vm, args, 0)?;
    page(vm).doc.set_attribute(n, names::HREF, v);
    Ok(Value::UNDEFINED)
}

/// A part of an address by its name.
pub(crate) fn url_part(u: &tb_net::Url, part: &str) -> String {
    let with =
        |sign: char, v: Option<&str>| v.filter(|v| !v.is_empty()).map_or(String::new(), |v| format!("{sign}{v}"));
    match part {
        "href" => u.to_string(),
        "protocol" => format!("{}:", u.scheme()),
        "username" => u.username().to_string(),
        "password" => u.password().to_string(),
        "host" => u.host(),
        "hostname" => u.hostname().to_string(),
        "port" => u.port().map_or(String::new(), |p| p.to_string()),
        "pathname" => u.path().to_string(),
        "search" => with('?', u.query()),
        "hash" => with('#', u.fragment()),
        "origin" => u.origin(),
        _ => String::new(),
    }
}

const URL_PARTS: [&str; 10] =
    ["protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash", "origin"];

fn link_part(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let part = URL_PARTS[vm.captured(args, 0).as_num() as usize];
    let text = link_url(page(vm), n).map_or(String::new(), |u| url_part(&u, part));
    Ok(vm.str(&text))
}

fn set_link_part(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let part = URL_PARTS[vm.captured(args, 0).as_num() as usize];
    let v = text_arg(vm, args, 0)?;
    let p = page(vm);
    if let Some(mut u) = link_url(p, n) {
        u.set(part, &v);
        p.doc.set_attribute(n, names::HREF, u.to_string());
    }
    Ok(Value::UNDEFINED)
}

// ---- images ------------------------------------------------------------------------------------------

/// Images that a script waits for.
#[derive(Default)]
pub(crate) struct Decoding(Vec<(NodeId, Root)>);

impl Decoding {
    pub fn nodes(&self, out: &mut Vec<NodeId>) {
        out.extend(self.0.iter().map(|d| d.0));
    }
}

fn look_of(p: &Page, n: NodeId) -> Option<&crate::resources::ImageEntry> {
    p.res.images.get(p.res.shown.get(&n)?)
}

fn natural(p: &Page, n: NodeId) -> (f32, f32) {
    let d = p.res.density.get(&n).copied().unwrap_or(1.0);
    let size = look_of(p, n).and_then(|i| i.natural()).map(|n| (n.width.unwrap_or(0.0), n.height.unwrap_or(0.0)));
    size.map_or((0.0, 0.0), |s| (s.0 / d, s.1 / d))
}

fn image_complete(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    p.absorb();
    let waits = look_of(p, n).is_some_and(|i| matches!(i.look, Look::Loading)) || p.js.loaded_images.contains(&n);
    Ok(Value::bool(!waits))
}

fn image_natural(vm: &mut Vm, args: Args, vertical: bool) -> R {
    let n = this_node(vm, args)?;
    let s = natural(page(vm), n);
    Ok(Value::num(if vertical { s.1 } else { s.0 }.round() as f64))
}

fn image_side(vm: &mut Vm, args: Args, vertical: bool) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    p.update_layout();
    let r = p.box_of(n).and_then(|b| p.layout.placed(b)).map(|b| b.fragment.content_area().size());
    if let Some(s) = r {
        return Ok(Value::num(if vertical { s.h.f() } else { s.w.f() }.round() as f64));
    }
    let name = if vertical { names::HEIGHT } else { names::WIDTH };
    match p.doc.attribute(n, name).and_then(|v| leading_int(v)) {
        Some(v) => Ok(Value::num(v as f64)),
        None => image_natural(vm, args, vertical),
    }
}

fn set_image_side(vm: &mut Vm, args: Args, vertical: bool) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    let v = vm.to_uint32(v)?;
    page(vm).doc.set_attribute(n, if vertical { names::HEIGHT } else { names::WIDTH }, v.to_string());
    Ok(Value::UNDEFINED)
}

fn current_src(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let url = page(vm).res.shown.get(&n).map_or(String::new(), |u| u.to_string());
    Ok(vm.str(&url))
}

fn image_decode(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let promise = vm.new_promise();
    let p = page(vm);
    p.absorb();
    match look_of(p, n).map(|i| &i.look) {
        Some(Look::Loading) => {
            let root = vm.root(Value::object(promise));
            page(vm).js.decoding.0.push((n, root));
        }
        None | Some(Look::Failed) => {
            let e = dom_error(vm, "EncodingError", "The source image cannot be decoded.");
            vm.reject_promise(promise, e.0);
        }
        _ => vm.resolve_promise(promise, Value::UNDEFINED),
    }
    Ok(Value::object(promise))
}

/// An image has been loaded or has failed.
pub(crate) fn image_settled(vm: &mut Vm, node: NodeId, ok: bool) {
    let all = std::mem::take(&mut page(vm).js.decoding.0);
    let (done, rest) = all.into_iter().partition(|d| d.0 == node);
    page(vm).js.decoding.0 = rest;
    let done: Vec<(NodeId, Root)> = done;
    for (_, root) in done {
        let Some(promise) = root.get().as_object() else { continue };
        if ok {
            vm.resolve_promise(promise, Value::UNDEFINED);
        } else {
            let e = dom_error(vm, "EncodingError", "The source image cannot be decoded.");
            vm.reject_promise(promise, e.0);
        }
    }
}

fn new_image(vm: &mut Vm, args: Args) -> R {
    let sizes = [(0, names::WIDTH), (1, names::HEIGHT)];
    let mut given = Vec::new();
    for (i, name) in sizes {
        let v = args.get(vm, i);
        if !v.is_undefined() {
            given.push((name, vm.to_uint32(v)?));
        }
    }
    let d = &mut page(vm).doc;
    let n = d.create_element(names::IMG, Namespace::Html);
    for (name, v) in given {
        d.set_attribute(n, name, v.to_string());
    }
    Ok(wrap(vm, n))
}

// ---- tables -------------------------------------------------------------------------------------------

fn child_named(d: &Document, n: NodeId, name: Atom) -> Option<NodeId> {
    d.element_children(n).find(|c| d.is_element(*c, name))
}

fn create(d: &mut Document, name: Atom) -> NodeId {
    d.create_element(name, Namespace::Html)
}

/// The rows of a table in the order in which scripts count them.
fn rows_of(p: &Page, table: NodeId) -> Vec<NodeId> {
    lists::find(p, table, lists::Members::Rows, &[])
}

fn index_arg(vm: &mut Vm, args: Args, len: usize, add: bool) -> JsResult<usize> {
    let i = opt_num_arg(vm, args, 0, -1.0)? as i64;
    let last = if add { len as i64 } else { len as i64 - 1 };
    if i < -1 || i > last {
        let m = format!("The provided index ({i}) is outside of the range [-1, {last}].");
        return Err(dom_error(vm, "IndexSizeError", &m));
    }
    Ok(if i == -1 { last.max(0) as usize } else { i as usize })
}

fn insert_row(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let rows = rows_of(page(vm), n);
    let i = index_arg(vm, args, rows.len(), true)?;
    let d = &mut page(vm).doc;
    let row = create(d, names::TR);
    let (parent, before) = if let Some(at) = rows.get(i) {
        (d.parent(*at).unwrap_or(n), Some(*at))
    } else if !d.is_element(n, names::TABLE) {
        (n, None)
    } else if let Some(last) = rows.last() {
        (d.parent(*last).unwrap_or(n), None)
    } else {
        let body = d.element_children(n).rfind(|c| d.is_element(*c, names::TBODY));
        let body = body.unwrap_or_else(|| {
            let b = create(d, names::TBODY);
            let _ = d.append(n, b);
            b
        });
        (body, None)
    };
    let _ = d.insert(parent, row, before);
    Ok(wrap(vm, row))
}

fn delete_row(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let rows = rows_of(page(vm), n);
    let i = index_arg(vm, args, rows.len(), false)?;
    if let Some(r) = rows.get(i) {
        page(vm).doc.remove(*r);
    }
    Ok(Value::UNDEFINED)
}

fn insert_cell(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let cells = lists::find(page(vm), n, lists::Members::Cells, &[]);
    let i = index_arg(vm, args, cells.len(), true)?;
    let d = &mut page(vm).doc;
    let cell = create(d, names::TD);
    let _ = d.insert(n, cell, cells.get(i).copied());
    Ok(wrap(vm, cell))
}

fn delete_cell(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let cells = lists::find(page(vm), n, lists::Members::Cells, &[]);
    let i = index_arg(vm, args, cells.len(), false)?;
    if let Some(c) = cells.get(i) {
        page(vm).doc.remove(*c);
    }
    Ok(Value::UNDEFINED)
}

/// The place of a row or a cell among the others, or -1.
fn place_in(vm: &mut Vm, args: Args, whole: bool) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    let d = &p.doc;
    let top = if whole { d.ancestors(n).take(2).find(|a| d.is_element(*a, names::TABLE)) } else { d.parent(n) };
    let members = if d.is_element(n, names::TR) { lists::Members::Rows } else { lists::Members::Cells };
    let at = top.and_then(|t| lists::find(p, t, members, &[]).iter().position(|r| *r == n));
    Ok(Value::int(at.map_or(-1, |i| i as i32)))
}

/// The head, the foot or the caption of a table.
fn table_part(vm: &mut Vm, args: Args, name: Atom) -> R {
    let n = this_node(vm, args)?;
    let found = child_named(&page(vm).doc, n, name);
    Ok(wrap_opt(vm, found))
}

fn create_table_part(vm: &mut Vm, args: Args, name: Atom) -> R {
    let n = this_node(vm, args)?;
    let d = &mut page(vm).doc;
    if let Some(c) = child_named(d, n, name).filter(|_| name != names::TBODY) {
        return Ok(wrap(vm, c));
    }
    let part = create(d, name);
    let before = match name {
        names::CAPTION => d.node(n).first_child,
        names::THEAD => {
            let other = |c: &NodeId| !d.is_element(*c, names::CAPTION) && !d.is_element(*c, names::COLGROUP);
            d.element_children(n).find(other)
        }
        names::TBODY => {
            let last = d.element_children(n).rfind(|c| d.is_element(*c, names::TBODY));
            last.and_then(|l| d.node(l).next)
        }
        _ => None,
    };
    let _ = d.insert(n, part, before);
    Ok(wrap(vm, part))
}

fn delete_table_part(vm: &mut Vm, args: Args, name: Atom) -> R {
    let n = this_node(vm, args)?;
    let d = &mut page(vm).doc;
    if let Some(c) = child_named(d, n, name) {
        d.remove(c);
    }
    Ok(Value::UNDEFINED)
}

// ---- controls -----------------------------------------------------------------------------------------

/// Makes sure that the state of a control fits its attributes, also outside of the document.
fn sync(vm: &mut Vm, n: NodeId) -> &mut Page {
    let p = page(vm);
    p.absorb();
    if !p.doc.node(n).connected {
        let select = if p.doc.is_element(n, names::OPTION) { forms::select_of(&p.doc, n) } else { Some(n) };
        if let Some(s) = select {
            p.forms.sync(&mut p.doc, s);
        }
    }
    p
}

fn get_value(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = sync(vm, n);
    let v = p.forms.clean_value(&p.doc, n);
    Ok(vm.str(&v))
}

fn set_value(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    let v = if v.is_null() && !page(vm).doc.is_element(n, names::SELECT) { String::new() } else { vm.to_text(v)? };
    let p = sync(vm, n);
    if Kind::of(&p.doc, n) == Some(Kind::File) && !v.is_empty() {
        let m = "This input element accepts a filename, which may only be programmatically set to the empty string.";
        return Err(dom_error(vm, "InvalidStateError", m));
    }
    let v = if Kind::of(&p.doc, n) == Some(Kind::Area) { v.replace("\r\n", "\n").replace('\r', "\n") } else { v };
    if p.forms.set_value(&mut p.doc, n, &v) {
        p.control_changed(n);
    }
    Ok(Value::UNDEFINED)
}

fn get_checked(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = sync(vm, n);
    Ok(Value::bool(p.doc.has_state(n, state::CHECKED)))
}

fn set_checked(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let on = bool_arg(vm, args, 0);
    let p = sync(vm, n);
    p.forms.set_checked(&mut p.doc, n, on);
    Ok(Value::UNDEFINED)
}

fn get_indeterminate(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(Value::bool(page(vm).doc.has_state(n, state::INDETERMINATE)))
}

fn set_indeterminate(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let on = bool_arg(vm, args, 0);
    page(vm).doc.set_state(n, state::INDETERMINATE, on);
    Ok(Value::UNDEFINED)
}

fn get_type(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let d = &page(vm).doc;
    let name = match Kind::of(d, n) {
        Some(Kind::Select) if forms::is_multiple(d, n) => "select-multiple",
        Some(Kind::Select) => "select-one",
        Some(k) => k.name(),
        None => d.element(n).map_or("", |e| e.name.as_str()),
    };
    Ok(name_value(vm, name))
}

fn set_type(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = text_arg(vm, args, 0)?;
    page(vm).doc.set_attribute(n, names::TYPE, v);
    Ok(Value::UNDEFINED)
}

fn get_form(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let d = &page(vm).doc;
    let of = if d.is_element(n, names::LABEL) { crate::input::labelled(d, n) } else { Some(n) };
    let form = of.and_then(|n| forms::form_of(d, n));
    Ok(wrap_opt(vm, form))
}

fn get_labels(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(lists::live(vm, n, lists::Members::Labels))
}

fn get_list(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let d = &page(vm).doc;
    let list = d.attribute(n, names::LIST).and_then(|i| d.by_id(i)).filter(|l| d.is_element(*l, names::DATALIST));
    Ok(wrap_opt(vm, list))
}

fn value_as_number(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = sync(vm, n);
    let v = Kind::of(&p.doc, n).and_then(|k| forms::to_number(k, &p.forms.clean_value(&p.doc, n)));
    Ok(Value::num(v.unwrap_or(f64::NAN)))
}

fn set_value_as_number(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = num_arg(vm, args, 0)?;
    set_number(vm, n, v)
}

fn set_number(vm: &mut Vm, n: NodeId, v: f64) -> R {
    let p = sync(vm, n);
    let k = Kind::of(&p.doc, n);
    let text = if v.is_nan() { Some(String::new()) } else { k.and_then(|k| forms::from_number(k, v)) };
    let fits = k.is_some_and(|k| k.is_date() || matches!(k, Kind::Number | Kind::Range));
    match text.filter(|_| fits) {
        Some(t) => {
            if p.forms.set_value(&mut p.doc, n, &t) {
                p.control_changed(n);
            }
            Ok(Value::UNDEFINED)
        }
        None => Err(dom_error(vm, "InvalidStateError", "This input element does not support Number values.")),
    }
}

fn value_as_date(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = sync(vm, n);
    let k = Kind::of(&p.doc, n).filter(|k| k.is_date() && *k != Kind::DateTime);
    let v = k.and_then(|k| forms::to_number(k, &p.forms.clean_value(&p.doc, n)).map(|v| (k, v)));
    let Some((k, v)) = v else { return Ok(Value::NULL) };
    // Months are counted, not measured.
    let v = if k == Kind::Month {
        forms::dates::days(1970 + (v / 12.0).floor() as i64, v.rem_euclid(12.0) as u32 + 1, 1) as f64 * 86_400_000.0
    } else {
        v
    };
    let global = Value::object(vm.global());
    let date = vm.get_str(global, "Date")?;
    vm.construct(date, &[Value::num(v)], date)
}

fn set_value_as_date(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    let v = if v.is_null() { f64::NAN } else { vm.to_num(v)? };
    let k = Kind::of(&page(vm).doc, n);
    let v = if k == Some(Kind::Month) && v.is_finite() {
        let (y, m, _) = forms::dates::civil((v / 86_400_000.0).floor() as i64);
        ((y - 1970) * 12 + m as i64 - 1) as f64
    } else {
        v
    };
    set_number(vm, n, v)
}

fn step_by(vm: &mut Vm, args: Args, sign: f64) -> R {
    let n = this_node(vm, args)?;
    let by = opt_num_arg(vm, args, 0, 1.0)?.trunc();
    let p = sync(vm, n);
    if p.forms.step(&mut p.doc, n, by * sign) {
        p.control_changed(n);
    }
    Ok(Value::UNDEFINED)
}

/// Whether the selection of a control can be asked for.
fn has_selection(p: &Page, n: NodeId) -> bool {
    use Kind::*;
    matches!(Kind::of(&p.doc, n), Some(Text | Search | Tel | Url | Password | Area))
}

fn selection_side(vm: &mut Vm, args: Args, end: bool) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    if !has_selection(p, n) {
        return Ok(Value::NULL);
    }
    let text = p.forms.value(&p.doc, n);
    let r = p.forms.get(n).map_or((0, 0), |c| c.edit.range());
    Ok(Value::num(node::to_unit(&text, if end { r.1 } else { r.0 }) as f64))
}

fn selection_direction(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    if !has_selection(p, n) {
        return Ok(Value::NULL);
    }
    let name = match p.forms.get(n).map(|c| (c.edit.anchor, c.edit.focus)) {
        Some((a, f)) if a > f => "backward",
        _ => "forward",
    };
    Ok(name_value(vm, name))
}

fn set_selection_direction(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let backward = text_arg(vm, args, 0)? == "backward";
    let p = page(vm);
    if !has_selection(p, n) {
        return Err(dom_error(vm, "InvalidStateError", "The input element's type does not support selection."));
    }
    let edit = &mut p.forms.control(n).edit;
    let (a, b) = edit.range();
    if backward {
        edit.select(b, a)
    } else {
        edit.select(a, b)
    }
    Ok(Value::UNDEFINED)
}

fn select_range(vm: &mut Vm, n: NodeId, start: usize, end: usize, backward: bool) {
    let p = page(vm);
    let text = p.forms.value(&p.doc, n);
    let (a, b) = (node::to_byte(&text, start.min(end)), node::to_byte(&text, end));
    let edit = &mut p.forms.control(n).edit;
    let old = edit.range();
    if backward {
        edit.select(b, a)
    } else {
        edit.select(a, b)
    }
    p.needs_paint = true;
    if old != (a, b) {
        fire_later(vm, super::Later::Simple(n, "select"));
    }
}

fn set_selection_side(vm: &mut Vm, args: Args, is_end: bool) -> R {
    let n = this_node(vm, args)?;
    let v = num_arg(vm, args, 0)?.max(0.0) as usize;
    let p = page(vm);
    if !has_selection(p, n) {
        return Err(no_selection(vm));
    }
    let text = p.forms.value(&p.doc, n);
    let r = p.forms.get(n).map_or((0, 0), |c| c.edit.range());
    let (start, end) = (node::to_unit(&text, r.0), node::to_unit(&text, r.1));
    if is_end {
        select_range(vm, n, start.min(v), v, false)
    } else {
        select_range(vm, n, v, end.max(v), false)
    }
    Ok(Value::UNDEFINED)
}

fn no_selection(vm: &mut Vm) -> tb_js::Throw {
    dom_error(vm, "InvalidStateError", "The input element's type does not support selection.")
}

fn set_selection_range(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    if !has_selection(page(vm), n) {
        return Err(no_selection(vm));
    }
    let start = num_arg(vm, args, 0)?.max(0.0) as usize;
    let end = num_arg(vm, args, 1)?.max(0.0) as usize;
    let backward = opt_text_arg(vm, args, 2)?.is_some_and(|d| d == "backward");
    select_range(vm, n, start, end, backward);
    Ok(Value::UNDEFINED)
}

fn select_all(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    if Kind::of(&page(vm).doc, n).is_some_and(|k| k.is_text()) {
        crate::input::focus_by_script(vm, n, true);
        let p = page(vm);
        let len = p.forms.value(&p.doc, n).len();
        p.forms.control(n).edit.select(0, len);
        p.needs_paint = true;
        fire_later(vm, super::Later::Simple(n, "select"));
    }
    Ok(Value::UNDEFINED)
}

fn set_range_text(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    if !has_selection(page(vm), n) {
        return Err(no_selection(vm));
    }
    let new = text_arg(vm, args, 0)?;
    let p = page(vm);
    let text = p.forms.value(&p.doc, n);
    let (mut from, mut to) = p.forms.get(n).map_or((0, 0), |c| c.edit.range());
    let old = (from, to);
    if args.len() > 1 {
        from = node::to_byte(&text, num_arg(vm, args, 1)?.max(0.0) as usize);
        to = node::to_byte(&text, num_arg(vm, args, 2)?.max(0.0) as usize).max(from);
    }
    let mode = opt_text_arg(vm, args, 3)?.unwrap_or_else(|| "preserve".into());
    let mut out = text;
    out.replace_range(from..to, &new);
    let p = page(vm);
    p.forms.set_value(&mut p.doc, n, &out);
    let end = from + new.len();
    let moved = |o: usize| {
        if o > to {
            o - to + end
        } else if o > from {
            end.min(o)
        } else {
            o
        }
    };
    let (a, b) = match &mode[..] {
        "select" => (from, end),
        "start" => (from, from),
        "end" => (end, end),
        _ => (moved(old.0), moved(old.1)),
    };
    p.forms.control(n).edit.select(a, b);
    p.control_changed(n);
    Ok(Value::UNDEFINED)
}

fn text_length(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    let v = p.forms.value(&p.doc, n);
    Ok(Value::num(node::units(&v) as f64))
}

fn default_text(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = page(vm).doc.text_content(n);
    Ok(vm.str(&v))
}

fn set_default_text(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = text_arg(vm, args, 0)?;
    node::set_text_content(vm, n, &v);
    Ok(Value::UNDEFINED)
}

fn show_picker(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    crate::input::open_picker(vm, n);
    Ok(Value::UNDEFINED)
}

// ---- validity -------------------------------------------------------------------------------------------

const FLAWS: [(&str, u16); 10] = [
    ("valueMissing", flaw::VALUE_MISSING),
    ("typeMismatch", flaw::TYPE_MISMATCH),
    ("patternMismatch", flaw::PATTERN_MISMATCH),
    ("tooLong", flaw::TOO_LONG),
    ("tooShort", flaw::TOO_SHORT),
    ("rangeUnderflow", flaw::RANGE_UNDERFLOW),
    ("rangeOverflow", flaw::RANGE_OVERFLOW),
    ("stepMismatch", flaw::STEP_MISMATCH),
    ("badInput", flaw::BAD_INPUT),
    ("customError", flaw::CUSTOM),
];

fn validity(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = sync(vm, n);
    let f = p.forms.flaws(&p.doc, n);
    let mut list: Vec<(&str, Value)> = FLAWS.iter().map(|(name, bit)| (*name, Value::bool(f & bit != 0))).collect();
    list.push(("valid", Value::bool(f == 0)));
    let v = plain_object(vm, &list);
    let proto = proto(vm, "ValidityState");
    if let Some(o) = v.as_object() {
        vm.heap.set_proto(o, Some(proto));
    }
    Ok(v)
}

fn will_validate(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = sync(vm, n);
    Ok(Value::bool(p.forms.validates(&p.doc, n)))
}

fn validation_message(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = sync(vm, n);
    let m = p.forms.message(&p.doc, n);
    Ok(vm.str(&m))
}

fn set_custom_validity(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let m = text_arg(vm, args, 0)?;
    let p = sync(vm, n);
    p.forms.control(n).custom_error = m;
    p.forms.refresh(&mut p.doc, n);
    Ok(Value::UNDEFINED)
}

/// Finds out whether a control or all controls of a form are valid. Those that are not
/// are told so. Returns those that nobody takes care of.
pub(crate) fn invalid_controls(vm: &mut Vm, n: NodeId) -> (bool, Vec<NodeId>) {
    let p = sync(vm, n);
    let all = if p.doc.is_element(n, names::FORM) { forms::controls_of(&p.doc, n) } else { vec![n] };
    let bad: Vec<NodeId> =
        all.into_iter().filter(|c| p.forms.validates(&p.doc, *c) && p.forms.flaws(&p.doc, *c) != 0).collect();
    let ok = bad.is_empty();
    let mut open = Vec::new();
    for c in bad {
        if events::fire(vm, Owner::Node(c), Init::new(&events::EVENT, "invalid").cancelable()) {
            open.push(c);
        }
    }
    (ok, open)
}

fn check_validity(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(Value::bool(invalid_controls(vm, n).0))
}

fn report_validity(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(Value::bool(crate::input::report_validity(vm, n)))
}

// ---- lists and options ----------------------------------------------------------------------------------

pub(crate) fn selected_index(vm: &mut Vm, select: NodeId) -> i32 {
    let p = sync(vm, select);
    let all = forms::options(&p.doc, select);
    all.iter().position(|o| p.doc.has_state(*o, state::CHECKED)).map_or(-1, |i| i as i32)
}

pub(crate) fn set_selected_index(vm: &mut Vm, select: NodeId, args: Args) -> R {
    let v = args.get(vm, 0);
    let i = vm.to_int32(v)?;
    let p = sync(vm, select);
    p.forms.select_only(&mut p.doc, select, usize::try_from(i).ok());
    p.control_changed(select);
    Ok(Value::UNDEFINED)
}

fn get_selected(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = sync(vm, n);
    let on = p.doc.has_state(n, state::CHECKED);
    Ok(Value::bool(on))
}

fn set_selected(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let on = bool_arg(vm, args, 0);
    let p = sync(vm, n);
    p.forms.set_selected(&mut p.doc, n, on);
    if let Some(s) = forms::select_of(&p.doc, n) {
        p.control_changed(s);
    }
    Ok(Value::UNDEFINED)
}

fn option_index(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    let at = forms::select_of(&p.doc, n)
        .and_then(|s| lists::now(p, s, lists::Members::Options, &[]).iter().position(|o| *o == n));
    Ok(Value::int(at.unwrap_or(0) as i32))
}

/// A text that an option shows: its value, its label or its content.
fn option_part(vm: &mut Vm, args: Args, f: fn(&Document, NodeId) -> String) -> R {
    let n = this_node(vm, args)?;
    let text = f(&page(vm).doc, n);
    Ok(vm.str(&text))
}

fn set_text_attribute(vm: &mut Vm, args: Args, name: &str) -> R {
    let n = this_node(vm, args)?;
    let v = text_arg(vm, args, 0)?;
    set_attribute(vm, n, Atom::new(name), &v);
    Ok(Value::UNDEFINED)
}

fn new_option(vm: &mut Vm, args: Args) -> R {
    let (text, value) = (opt_text_arg(vm, args, 0)?, opt_text_arg(vm, args, 1)?);
    let (default, on) = (bool_arg(vm, args, 2), bool_arg(vm, args, 3));
    let p = page(vm);
    let n = create(&mut p.doc, names::OPTION);
    if let Some(t) = text.filter(|t| !t.is_empty()) {
        let t = p.doc.create_text(t);
        let _ = p.doc.append(n, t);
    }
    if let Some(v) = value {
        p.doc.set_attribute(n, names::VALUE, v);
    }
    if default {
        p.doc.set_attribute(n, names::SELECTED, "");
    }
    if on {
        p.forms.set_selected(&mut p.doc, n, true);
    }
    Ok(wrap(vm, n))
}

fn select_length(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(Value::num(lists::now(page(vm), n, lists::Members::Options, &[]).len() as f64))
}

fn select_item(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let i = num_arg(vm, args, 0)?.max(0.0) as usize;
    let found = lists::now(page(vm), n, lists::Members::Options, &[]).get(i).copied();
    Ok(wrap_opt(vm, found))
}

fn select_remove(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    if args.is_empty() {
        page(vm).doc.remove(n);
    } else {
        let i = num_arg(vm, args, 0)?;
        let d = &mut page(vm).doc;
        if i >= 0.0
            && let Some(o) = forms::options(d, n).get(i as usize).copied()
        {
            d.remove(o);
        }
    }
    Ok(Value::UNDEFINED)
}

// ---- forms ------------------------------------------------------------------------------------------------

fn form_submit(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    crate::input::send_form(vm, n, None);
    Ok(Value::UNDEFINED)
}

fn form_request_submit(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let by = super::opt_node_arg(vm, args, 0)?;
    crate::input::submit(vm, n, by);
    Ok(Value::UNDEFINED)
}

pub(crate) fn reset_form(vm: &mut Vm, n: NodeId) {
    let init = Init::new(&events::EVENT, "reset").bubbling().cancelable();
    if events::fire(vm, Owner::Node(n), init) {
        let p = page(vm);
        p.absorb();
        p.forms.reset(&mut p.doc, n);
        for c in forms::controls_of(&p.doc, n) {
            p.control_changed(c);
        }
    }
}

fn form_reset(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    reset_form(vm, n);
    Ok(Value::UNDEFINED)
}

fn form_length(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(Value::num(lists::now(page(vm), n, lists::Members::Controls, &[]).len() as f64))
}

fn form_elements(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    Ok(lists::live(vm, n, lists::Members::Controls))
}

// ---- meters and progress ------------------------------------------------------------------------------------

/// The values of a `meter` or a `progress` within their limits.
fn gauge(d: &Document, n: NodeId, name: Atom) -> f64 {
    let read = |name| d.attribute(n, name).and_then(|v| forms::number(v.trim()));
    if d.is_element(n, names::PROGRESS) {
        let max = read(names::MAX).filter(|m| *m > 0.0).unwrap_or(1.0);
        return if name == names::MAX { max } else { read(names::VALUE).unwrap_or(0.0).clamp(0.0, max) };
    }
    let min = read(names::MIN).unwrap_or(0.0);
    let max = read(names::MAX).unwrap_or(1.0).max(min);
    let low = read(names::LOW).unwrap_or(min).clamp(min, max);
    match name {
        names::MIN => min,
        names::MAX => max,
        names::LOW => low,
        names::HIGH => read(names::HIGH).unwrap_or(max).clamp(low, max),
        names::OPTIMUM => read(names::OPTIMUM).unwrap_or((min + max) / 2.0).clamp(min, max),
        _ => read(names::VALUE).unwrap_or(0.0).clamp(min, max),
    }
}

const GAUGES: [(&str, Atom); 6] = [
    ("value", names::VALUE),
    ("max", names::MAX),
    ("min", names::MIN),
    ("low", names::LOW),
    ("high", names::HIGH),
    ("optimum", names::OPTIMUM),
];

fn get_gauge(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = GAUGES[vm.captured(args, 0).as_num() as usize].1;
    Ok(Value::num(gauge(&page(vm).doc, n, name)))
}

fn set_gauge(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = GAUGES[vm.captured(args, 0).as_num() as usize].1;
    let v = num_arg(vm, args, 0)?;
    if !v.is_finite() {
        return vm.type_error("The provided double value is non-finite.");
    }
    page(vm).doc.set_attribute(n, name, forms::write_number(v));
    Ok(Value::UNDEFINED)
}

fn progress_position(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let d = &page(vm).doc;
    if !d.has_attribute(n, names::VALUE) {
        return Ok(Value::int(-1));
    }
    Ok(Value::num(gauge(d, n, names::VALUE) / gauge(d, n, names::MAX)))
}

// ---- custom elements ----------------------------------------------------------------------------------------

struct Definition {
    constructor: Value,
    observed: Vec<Atom>,
    connected: Value,
    disconnected: Value,
    changed: Value,
}

enum Reaction {
    Upgrade,
    Connected,
    Disconnected,
    Changed { name: Atom, old: Option<std::rc::Rc<str>>, new: Option<std::rc::Rc<str>> },
}

/// Elements whose behaviour a page defines.
#[derive(Default)]
pub(crate) struct CustomElements {
    definitions: HashMap<Atom, Definition>,
    /// Elements that have been made by their constructors.
    done: HashSet<NodeId>,
    /// The element whose constructor is running, or `None` for one that it makes itself.
    building: Vec<Option<NodeId>>,
    waiting: VecDeque<(NodeId, Reaction)>,
    promises: HashMap<Atom, Vec<Root>>,
}

impl CustomElements {
    pub fn trace(&self, m: &mut Marker) {
        for d in self.definitions.values() {
            m.mark_all(&[d.constructor, d.connected, d.disconnected, d.changed]);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.definitions.is_empty()
    }
    pub fn nodes(&self, out: &mut Vec<NodeId>) {
        out.extend(self.waiting.iter().map(|w| w.0));
        out.extend(self.building.iter().flatten());
    }
    pub fn remove(&mut self, n: NodeId) {
        self.done.remove(&n);
    }

    /// Remembers what the elements have to be told about changes of the document.
    pub fn note(&mut self, doc: &Document, changes: &[Change]) {
        if self.is_empty() {
            return;
        }
        for c in changes {
            match c {
                Change::Inserted { node, .. } => {
                    for n in doc.subtree(*node) {
                        if self.done.contains(&n) {
                            self.waiting.push_back((n, Reaction::Connected));
                        } else if doc.element(n).is_some_and(|e| self.definitions.contains_key(&e.name)) {
                            self.waiting.push_back((n, Reaction::Upgrade));
                        }
                    }
                }
                Change::Removed { node, .. } => {
                    let gone = doc.subtree(*node).into_iter().filter(|n| self.done.contains(n));
                    self.waiting.extend(gone.map(|n| (n, Reaction::Disconnected)));
                }
                Change::Attribute { node, name, old } if self.done.contains(node) => {
                    let Some(d) = doc.element(*node).and_then(|e| self.definitions.get(&e.name)) else { continue };
                    if d.observed.contains(name) {
                        let new = doc.attribute(*node, *name).cloned();
                        self.waiting.push_back((*node, Reaction::Changed { name: *name, old: old.clone(), new }));
                    }
                }
                _ => {}
            }
        }
    }
}

/// Calls the functions of custom elements that have been changed. Returns whether there
/// were any.
pub(crate) fn upgrade(vm: &mut Vm) -> bool {
    let mut any = false;
    for _ in 0..100_000 {
        let Some((n, reaction)) = page(vm).js.custom.waiting.pop_front() else { break };
        any = true;
        react(vm, n, reaction);
    }
    any
}

fn react(vm: &mut Vm, n: NodeId, reaction: Reaction) {
    let p = page(vm);
    let Some(name) = p.doc.element(n).map(|e| e.name) else { return };
    let Some(d) = p.js.custom.definitions.get(&name) else { return };
    let (connected, disconnected, changed) = (d.connected, d.disconnected, d.changed);
    let observed = d.observed.clone();
    let text = |vm: &mut Vm, v: Option<std::rc::Rc<str>>| v.map_or(Value::NULL, |v| vm.str(&v));
    match reaction {
        Reaction::Upgrade => {
            if !p.js.custom.done.contains(&n) && build(vm, n) {
                for a in observed {
                    if let Some(v) = page(vm).doc.attribute(n, a).cloned() {
                        react(vm, n, Reaction::Changed { name: a, old: None, new: Some(v) });
                    }
                }
                if page(vm).doc.node(n).connected {
                    react(vm, n, Reaction::Connected);
                }
            }
        }
        Reaction::Connected | Reaction::Disconnected => {
            let f = if matches!(reaction, Reaction::Connected) { connected } else { disconnected };
            if vm.is_callable(f) {
                let this = wrap(vm, n);
                call_reporting(vm, f, this, &[]);
            }
        }
        Reaction::Changed { name, old, new } => {
            if vm.is_callable(changed) {
                let this = wrap(vm, n);
                let name = name_value(vm, name.as_str());
                let (old, new) = (text(vm, old), text(vm, new));
                call_reporting(vm, changed, this, &[name, old, new, Value::NULL]);
            }
        }
    }
}

/// Runs the constructor for an element that is there already.
fn build(vm: &mut Vm, n: NodeId) -> bool {
    let p = page(vm);
    let Some(name) = p.doc.element(n).map(|e| e.name) else { return false };
    let Some(f) = p.js.custom.definitions.get(&name).map(|d| d.constructor) else { return false };
    p.js.custom.done.insert(n);
    p.js.custom.building.push(Some(n));
    let r = vm.construct(f, &[], f);
    page(vm).js.custom.building.pop();
    if let Err(t) = r {
        page(vm).js.custom.done.remove(&n);
        super::report(vm, t);
        return false;
    }
    true
}

/// Makes an element that a script has asked for by its name.
pub(crate) fn created(vm: &mut Vm, n: NodeId) {
    let p = page(vm);
    if p.doc.element(n).is_some_and(|e| p.js.custom.definitions.contains_key(&e.name)) {
        build(vm, n);
    }
}

/// `super()` in the constructor of a custom element.
pub(crate) fn construct_custom(vm: &mut Vm, args: Args) -> R {
    let target = args.new_target();
    let custom = &page(vm).js.custom;
    let name = custom.definitions.iter().find(|d| d.1.constructor == target).map(|d| *d.0);
    let Some(name) = name.filter(|_| args.is_construct()) else {
        return vm.type_error("Illegal constructor");
    };
    let default = proto(vm, "HTMLElement");
    let proto = vm.proto_from(target, default)?;
    let building = page(vm).js.custom.building.last_mut().and_then(|b| b.take());
    let n = match building {
        Some(n) => n,
        None => {
            let p = page(vm);
            let n = p.doc.create_element(name, Namespace::Html);
            p.js.custom.done.insert(n);
            n
        }
    };
    if super::has_wrapper(vm, n) {
        let w = wrap(vm, n);
        if let Some(o) = w.as_object() {
            vm.heap.set_proto(o, Some(proto));
        }
        return Ok(w);
    }
    Ok(super::wrap_with(vm, n, proto))
}

fn define(vm: &mut Vm, args: Args) -> R {
    let name = text_arg(vm, args, 0)?;
    let f = args.get(vm, 1);
    if !vm.is_callable(f) {
        return vm.type_error("parameter 2 is not of type 'Function'.");
    }
    let valid = name.contains('-')
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.bytes().any(|b| b.is_ascii_uppercase() || b.is_ascii_whitespace());
    if !valid {
        return Err(dom_error(vm, "SyntaxError", &format!("\"{name}\" is not a valid custom element name")));
    }
    let name = Atom::new(&name);
    let known = &page(vm).js.custom.definitions;
    if known.contains_key(&name) || known.values().any(|d| d.constructor == f) {
        return Err(dom_error(vm, "NotSupportedError", "this name or constructor has already been used"));
    }
    let proto = vm.get_str(f, "prototype")?;
    if !proto.is_object() {
        return vm.type_error("The 'prototype' property of the constructor is not an object");
    }
    let mut callbacks = [Value::UNDEFINED; 3];
    for (c, name) in callbacks.iter_mut().zip(["connectedCallback", "disconnectedCallback", "attributeChangedCallback"])
    {
        *c = vm.get_str(proto, name)?;
    }
    let mut observed = Vec::new();
    let list = vm.get_str(f, "observedAttributes")?;
    if !list.is_nullish() {
        for v in vm.iterate_to_vec(list)? {
            observed.push(Atom::new(&vm.to_text(v)?));
        }
    }
    let [connected, disconnected, changed] = callbacks;
    let p = page(vm);
    p.js.custom.definitions.insert(name, Definition { constructor: f, observed, connected, disconnected, changed });
    let there: Vec<NodeId> = p.doc.descendants(Document::ROOT).filter(|n| p.doc.is_element(*n, name)).collect();
    p.js.custom.waiting.extend(there.into_iter().map(|n| (n, Reaction::Upgrade)));
    upgrade(vm);
    for root in page(vm).js.custom.promises.remove(&name).unwrap_or_default() {
        if let Some(o) = root.get().as_object() {
            vm.resolve_promise(o, f);
        }
    }
    Ok(Value::UNDEFINED)
}

fn get_definition(vm: &mut Vm, args: Args) -> R {
    let name = Atom::new(&text_arg(vm, args, 0)?);
    Ok(page(vm).js.custom.definitions.get(&name).map_or(Value::UNDEFINED, |d| d.constructor))
}

fn when_defined(vm: &mut Vm, args: Args) -> R {
    let name = Atom::new(&text_arg(vm, args, 0)?);
    let promise = vm.new_promise();
    match page(vm).js.custom.definitions.get(&name).map(|d| d.constructor) {
        Some(f) => vm.resolve_promise(promise, f),
        None => {
            let root = vm.root(Value::object(promise));
            page(vm).js.custom.promises.entry(name).or_default().push(root);
        }
    }
    Ok(Value::object(promise))
}

fn upgrade_tree(vm: &mut Vm, args: Args) -> R {
    let top = node_arg(vm, args, 0)?;
    let p = page(vm);
    let all: Vec<NodeId> = p
        .doc
        .subtree(top)
        .into_iter()
        .filter(|n| p.doc.element(*n).is_some_and(|e| p.js.custom.definitions.contains_key(&e.name)))
        .collect();
    p.js.custom.waiting.extend(all.into_iter().map(|n| (n, Reaction::Upgrade)));
    upgrade(vm);
    Ok(Value::UNDEFINED)
}

// ---- all together ---------------------------------------------------------------------------------------------

const VALIDATION: [(&str, u8, NativeFn); 3] = [
    ("checkValidity", 0, check_validity),
    ("reportValidity", 0, report_validity),
    ("setCustomValidity", 1, set_custom_validity),
];

fn get_content(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let content = page(vm).doc.element(n).and_then(|e| e.content);
    Ok(wrap_opt(vm, content))
}

fn get_files(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    if Kind::of(&page(vm).doc, n) != Some(Kind::File) {
        return Ok(Value::NULL);
    }
    super::fetch::file_list(vm, n)
}

fn set_files(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    if !v.is_nullish() {
        super::fetch::set_files(vm, n, v)?;
    }
    Ok(Value::UNDEFINED)
}

struct Registry;
impl super::Thing for Registry {}

pub(crate) fn install(vm: &mut Vm) {
    let html = proto(vm, "HTMLElement");
    reflect(
        vm,
        html,
        &[
            ("title", "title", Text),
            ("lang", "lang", Text),
            ("dir", "dir", Choice(DIRECTIONS)),
            ("accessKey", "accesskey", Text),
            ("inert", "inert", Flag),
            ("translate", "translate", Unless("no")),
            ("spellcheck", "spellcheck", Unless("false")),
            ("enterKeyHint", "enterkeyhint", Text),
            ("inputMode", "inputmode", Text),
            ("contentEditable", "contenteditable", Choice(&["inherit", "true", "false", "plaintext-only"])),
        ],
    );
    properties(
        vm,
        html,
        &[
            ("innerText", inner_text, Some(set_inner_text)),
            ("outerText", inner_text, None),
            ("isContentEditable", is_content_editable, None),
            ("hidden", hidden, Some(set_hidden)),
            ("draggable", draggable, Some(set_draggable)),
            ("popover", popover, Some(set_popover)),
        ],
    );
    vm.methods(
        html,
        &[
            ("click", 0, click),
            ("showPopover", 0, |vm, args| {
                let n = check_popover(vm, args)?;
                let v = args.get(vm, 0);
                let source = source_of(vm, v)?;
                show_popover(vm, n, true, source);
                Ok(Value::UNDEFINED)
            }),
            ("hidePopover", 0, |vm, args| {
                let n = check_popover(vm, args)?;
                show_popover(vm, n, false, None);
                Ok(Value::UNDEFINED)
            }),
            ("togglePopover", 0, toggle_popover),
        ],
    );
    for (name, _, list) in INTERFACES {
        let p = interface(vm, name, Some("HTMLElement"), None);
        reflect(vm, p, list);
    }
    interface(vm, "MathMLElement", Some("Element"), None);
    interface(vm, "ValidityState", None, None);

    for name in ["HTMLAnchorElement", "HTMLAreaElement"] {
        let p = proto(vm, name);
        properties(vm, p, &[("href", href, Some(set_href)), ("text", default_text, Some(set_default_text))]);
        for (i, part) in URL_PARTS.iter().enumerate() {
            let set: Option<NativeFn> = (*part != "origin").then_some(set_link_part);
            vm.accessor_with(p, part, link_part, set, Value::int(i as i32), tb_js::attr::ALL);
        }
        vm.methods(p, &[("toString", 0, href)]);
        properties(
            vm,
            p,
            &[(
                "relList",
                |vm, args| {
                    let n = this_node(vm, args)?;
                    Ok(super::element::token_list(vm, n, names::REL))
                },
                None,
            )],
        );
    }

    let p = proto(vm, "HTMLImageElement");
    properties(
        vm,
        p,
        &[
            ("complete", image_complete, None),
            ("naturalWidth", |vm, args| image_natural(vm, args, false), None),
            ("naturalHeight", |vm, args| image_natural(vm, args, true), None),
            ("width", |vm, args| image_side(vm, args, false), Some(|vm, args| set_image_side(vm, args, false))),
            ("height", |vm, args| image_side(vm, args, true), Some(|vm, args| set_image_side(vm, args, true))),
            ("currentSrc", current_src, None),
        ],
    );
    vm.methods(p, &[("decode", 0, image_decode)]);
    let c = vm.constructor("Image", 0, new_image, p);
    vm.set_global("Image", Value::object(c));
    restore_constructor(vm, p, "HTMLImageElement");

    let p = proto(vm, "HTMLTableElement");
    properties(
        vm,
        p,
        &[
            (
                "rows",
                |vm, args| {
                    let n = this_node(vm, args)?;
                    Ok(lists::live(vm, n, lists::Members::Rows))
                },
                None,
            ),
            (
                "tBodies",
                |vm, args| {
                    let n = this_node(vm, args)?;
                    Ok(lists::live(vm, n, lists::Members::Bodies))
                },
                None,
            ),
            ("tHead", |vm, args| table_part(vm, args, names::THEAD), None),
            ("tFoot", |vm, args| table_part(vm, args, names::TFOOT), None),
            ("caption", |vm, args| table_part(vm, args, names::CAPTION), None),
        ],
    );
    vm.methods(
        p,
        &[
            ("insertRow", 0, insert_row),
            ("deleteRow", 1, delete_row),
            ("createTHead", 0, |vm, args| create_table_part(vm, args, names::THEAD)),
            ("createTFoot", 0, |vm, args| create_table_part(vm, args, names::TFOOT)),
            ("createTBody", 0, |vm, args| create_table_part(vm, args, names::TBODY)),
            ("createCaption", 0, |vm, args| create_table_part(vm, args, names::CAPTION)),
            ("deleteTHead", 0, |vm, args| delete_table_part(vm, args, names::THEAD)),
            ("deleteTFoot", 0, |vm, args| delete_table_part(vm, args, names::TFOOT)),
            ("deleteCaption", 0, |vm, args| delete_table_part(vm, args, names::CAPTION)),
        ],
    );
    let p = proto(vm, "HTMLTableSectionElement");
    properties(
        vm,
        p,
        &[(
            "rows",
            |vm, args| {
                let n = this_node(vm, args)?;
                Ok(lists::live(vm, n, lists::Members::Rows))
            },
            None,
        )],
    );
    vm.methods(p, &[("insertRow", 0, insert_row), ("deleteRow", 1, delete_row)]);
    let p = proto(vm, "HTMLTableRowElement");
    properties(
        vm,
        p,
        &[
            (
                "cells",
                |vm, args| {
                    let n = this_node(vm, args)?;
                    Ok(lists::live(vm, n, lists::Members::Cells))
                },
                None,
            ),
            ("rowIndex", |vm, args| place_in(vm, args, true), None),
            ("sectionRowIndex", |vm, args| place_in(vm, args, false), None),
        ],
    );
    vm.methods(p, &[("insertCell", 0, insert_cell), ("deleteCell", 1, delete_cell)]);
    let p = proto(vm, "HTMLTableCellElement");
    properties(vm, p, &[("cellIndex", |vm, args| place_in(vm, args, false), None)]);

    let p = proto(vm, "HTMLSelectElement");
    super::element::iterable(vm, p, &[]);
    let p = proto(vm, "HTMLFormElement");
    super::element::iterable(vm, p, &[]);
    properties(vm, p, &[("elements", form_elements, None), ("length", form_length, None)]);
    vm.methods(
        p,
        &[
            ("submit", 0, form_submit),
            ("requestSubmit", 0, form_request_submit),
            ("reset", 0, form_reset),
            ("checkValidity", 0, check_validity),
            ("reportValidity", 0, report_validity),
        ],
    );

    for name in [
        "HTMLInputElement",
        "HTMLTextAreaElement",
        "HTMLSelectElement",
        "HTMLButtonElement",
        "HTMLFieldSetElement",
        "HTMLOutputElement",
    ] {
        let p = proto(vm, name);
        properties(
            vm,
            p,
            &[
                ("form", get_form, None),
                ("validity", validity, None),
                ("willValidate", will_validate, None),
                ("validationMessage", validation_message, None),
                ("labels", get_labels, None),
            ],
        );
        vm.methods(p, &VALIDATION);
        if !matches!(name, "HTMLButtonElement" | "HTMLInputElement") {
            properties(vm, p, &[("type", get_type, None)]);
        }
        if matches!(name, "HTMLInputElement" | "HTMLTextAreaElement" | "HTMLSelectElement") {
            properties(vm, p, &[("value", get_value, Some(set_value))]);
        }
        if matches!(name, "HTMLInputElement" | "HTMLTextAreaElement") {
            properties(
                vm,
                p,
                &[
                    (
                        "selectionStart",
                        |vm, args| selection_side(vm, args, false),
                        Some(|vm, args| set_selection_side(vm, args, false)),
                    ),
                    (
                        "selectionEnd",
                        |vm, args| selection_side(vm, args, true),
                        Some(|vm, args| set_selection_side(vm, args, true)),
                    ),
                    ("selectionDirection", selection_direction, Some(set_selection_direction)),
                ],
            );
            vm.methods(
                p,
                &[
                    ("select", 0, select_all),
                    ("setSelectionRange", 2, set_selection_range),
                    ("setRangeText", 1, set_range_text),
                ],
            );
        }
    }
    let p = proto(vm, "HTMLInputElement");
    properties(
        vm,
        p,
        &[
            ("type", get_type, Some(set_type)),
            ("checked", get_checked, Some(set_checked)),
            ("indeterminate", get_indeterminate, Some(set_indeterminate)),
            ("valueAsNumber", value_as_number, Some(set_value_as_number)),
            ("valueAsDate", value_as_date, Some(set_value_as_date)),
            ("files", get_files, Some(set_files)),
            ("list", get_list, None),
        ],
    );
    vm.methods(
        p,
        &[
            ("stepUp", 0, |vm, args| step_by(vm, args, 1.0)),
            ("stepDown", 0, |vm, args| step_by(vm, args, -1.0)),
            ("showPicker", 0, show_picker),
        ],
    );
    let p = proto(vm, "HTMLTextAreaElement");
    properties(vm, p, &[("defaultValue", default_text, Some(set_default_text)), ("textLength", text_length, None)]);
    let p = proto(vm, "HTMLSelectElement");
    properties(
        vm,
        p,
        &[
            (
                "options",
                |vm, args| {
                    let n = this_node(vm, args)?;
                    Ok(lists::live(vm, n, lists::Members::Options))
                },
                None,
            ),
            (
                "selectedOptions",
                |vm, args| {
                    let n = this_node(vm, args)?;
                    Ok(lists::live(vm, n, lists::Members::Selected))
                },
                None,
            ),
            ("length", select_length, None),
            (
                "selectedIndex",
                |vm, args| {
                    let n = this_node(vm, args)?;
                    Ok(Value::int(selected_index(vm, n)))
                },
                Some(|vm, args| {
                    let n = this_node(vm, args)?;
                    set_selected_index(vm, n, args)
                }),
            ),
        ],
    );
    vm.methods(
        p,
        &[
            ("item", 1, select_item),
            ("add", 1, |vm, args| {
                let n = this_node(vm, args)?;
                lists::add_option(vm, n, args)
            }),
            ("remove", 0, select_remove),
            ("showPicker", 0, show_picker),
        ],
    );
    let p = proto(vm, "HTMLOptionElement");
    properties(
        vm,
        p,
        &[
            (
                "value",
                |vm, a| option_part(vm, a, forms::option_value),
                Some(|vm, a| set_text_attribute(vm, a, "value")),
            ),
            (
                "label",
                |vm, a| option_part(vm, a, forms::option_label),
                Some(|vm, a| set_text_attribute(vm, a, "label")),
            ),
            ("text", |vm, a| option_part(vm, a, forms::option_text), Some(set_default_text)),
            ("selected", get_selected, Some(set_selected)),
            ("index", option_index, None),
            ("form", get_form, None),
        ],
    );
    let c = vm.constructor("Option", 0, new_option, p);
    vm.set_global("Option", Value::object(c));
    restore_constructor(vm, p, "HTMLOptionElement");
    let p = proto(vm, "HTMLDataListElement");
    properties(
        vm,
        p,
        &[(
            "options",
            |vm, args| {
                let n = this_node(vm, args)?;
                Ok(lists::live(vm, n, lists::Members::Tag(names::OPTION)))
            },
            None,
        )],
    );
    let p = proto(vm, "HTMLFieldSetElement");
    properties(vm, p, &[("elements", form_elements, None)]);
    let p = proto(vm, "HTMLOutputElement");
    properties(
        vm,
        p,
        &[
            ("value", default_text, Some(set_default_text)),
            ("defaultValue", default_text, Some(set_default_text)),
            (
                "htmlFor",
                |vm, args| {
                    let n = this_node(vm, args)?;
                    Ok(super::element::token_list(vm, n, names::FOR))
                },
                None,
            ),
        ],
    );
    for name in ["HTMLButtonElement", "HTMLInputElement"] {
        let p = proto(vm, name);
        let list: [super::Property; 2] = [
            ("popoverTargetElement", referred::<0>, Some(set_referred::<0>)),
            ("commandForElement", referred::<1>, Some(set_referred::<1>)),
        ];
        properties(vm, p, if name == "HTMLButtonElement" { &list } else { &list[..1] });
    }
    let p = proto(vm, "HTMLLabelElement");
    properties(
        vm,
        p,
        &[
            ("form", get_form, None),
            (
                "control",
                |vm, args| {
                    let n = this_node(vm, args)?;
                    let c = crate::input::labelled(&page(vm).doc, n);
                    Ok(wrap_opt(vm, c))
                },
                None,
            ),
        ],
    );
    let p = proto(vm, "HTMLLegendElement");
    properties(vm, p, &[("form", get_form, None)]);
    for (name, count) in [("HTMLProgressElement", 2), ("HTMLMeterElement", 6)] {
        let p = proto(vm, name);
        for (i, (name, _)) in GAUGES.iter().enumerate().take(count) {
            vm.accessor_with(p, name, get_gauge, Some(set_gauge), Value::int(i as i32), tb_js::attr::ALL);
        }
        properties(vm, p, &[("labels", get_labels, None)]);
    }
    let p = proto(vm, "HTMLProgressElement");
    properties(vm, p, &[("position", progress_position, None)]);

    let p = proto(vm, "HTMLDialogElement");
    properties(vm, p, &[("returnValue", return_value, Some(set_return_value))]);
    vm.methods(
        p,
        &[
            ("show", 0, |vm, args| show_dialog(vm, args, false)),
            ("showModal", 0, |vm, args| show_dialog(vm, args, true)),
            ("close", 0, |vm, args| {
                let n = this_node(vm, args)?;
                let v = opt_text_arg(vm, args, 0)?;
                close_dialog(vm, n, v);
                Ok(Value::UNDEFINED)
            }),
            ("requestClose", 0, |vm, args| {
                let n = this_node(vm, args)?;
                let v = opt_text_arg(vm, args, 0)?;
                if page(vm).doc.has_attribute(n, names::OPEN) {
                    cancel_dialog(vm, n, v);
                }
                Ok(Value::UNDEFINED)
            }),
        ],
    );
    let p = proto(vm, "HTMLTemplateElement");
    properties(vm, p, &[("content", get_content, None)]);
    for name in ["HTMLScriptElement", "HTMLTitleElement"] {
        let p = proto(vm, name);
        properties(vm, p, &[("text", default_text, Some(set_default_text))]);
    }
    let p = proto(vm, "HTMLBodyElement");
    events::handlers(vm, p, "hashchange message popstate storage load beforeunload pagehide pageshow resize");

    let r = interface(vm, "CustomElementRegistry", None, None);
    vm.methods(
        r,
        &[
            ("define", 2, define),
            ("get", 1, get_definition),
            ("whenDefined", 1, when_defined),
            ("upgrade", 1, upgrade_tree),
        ],
    );
    let registry = new_thing(vm, r, Registry);
    page(vm).js.own.insert("customElements", registry);
    vm.set_global("customElements", registry);
}

/// `Image` and `Option` share the prototypes of elements, which stay with their interfaces.
fn restore_constructor(vm: &mut Vm, p: ObjId, name: &str) {
    let global = Value::object(vm.global());
    if let Ok(c) = vm.get_str(global, name) {
        let key: PropKey = vm.heap.key("constructor");
        vm.heap.define(p, key, c, tb_js::attr::HIDDEN);
    }
}
