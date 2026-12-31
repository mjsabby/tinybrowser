//! What a click does: links, buttons, forms, and all that opens and closes.

use super::focus::{self, How};
use super::{Point, can_be_labelled, keys, labelled, mouse, open_picker, tell_both};
use crate::config::Event;
use crate::forms::{self, Kind};
use crate::js::events::{self, Init, Owner};
use crate::js::{fetch, html, name_value, window, wrap};
use crate::load;
use crate::page::{Align, page};
use crate::popup;
use crate::resources::Purpose;
use tb_css::selector::is_disabled;
use tb_dom::{Atom, NodeId, names, state};
use tb_js::{Value, Vm};
use tb_net::Request;

/// What has been changed before the event, to be taken back if nobody wants it.
enum Before {
    Nothing,
    Check { was_on: bool, was_open: bool },
    Radio { old: Option<NodeId>, was_on: bool },
}

/// Sends the event for a click of the user and does what follows from it.
pub(super) fn send(vm: &mut Vm, n: NodeId, m: &Point) {
    let init = m.init(vm, &events::POINTER, "click", None).bubbling().cancelable();
    let event = events::make(vm, init);
    click_with(vm, n, event);
}

/// A click without a pointer: by a script or a key.
pub(crate) fn click(vm: &mut Vm, n: NodeId) {
    let p = page(vm);
    if is_disabled(&p.doc, n) || p.js.clicking.contains(&n) {
        return;
    }
    p.js.clicking.push(n);
    let keys = p.input.keys;
    let view = Value::object(vm.global());
    let none = name_value(vm, "");
    let init = super::with_keys(Init::new(&events::POINTER, "click"), keys).bubbling().cancelable();
    let init = init.with("view", view).with("pointerId", Value::int(-1)).with("pointerType", none);
    let event = events::make(vm, init);
    click_with(vm, n, event);
    page(vm).js.clicking.retain(|c| *c != n);
}

/// Sends the event for a click and does what it is for, unless someone objects.
pub(crate) fn click_with(vm: &mut Vm, n: NodeId, event: Value) -> bool {
    let p = page(vm);
    p.absorb();
    let k = Kind::of(&p.doc, n).filter(|_| !is_disabled(&p.doc, n));
    let before = match k {
        Some(Kind::Checkbox) => {
            let (was_on, was_open) = (p.doc.has_state(n, state::CHECKED), p.doc.has_state(n, state::INDETERMINATE));
            p.forms.set_checked(&mut p.doc, n, !was_on);
            p.doc.set_state(n, state::INDETERMINATE, false);
            Before::Check { was_on, was_open }
        }
        Some(Kind::Radio) => {
            let group = p.forms.group(&p.doc, n);
            let old = group.iter().copied().find(|r| p.doc.has_state(*r, state::CHECKED));
            p.forms.set_checked(&mut p.doc, n, true);
            Before::Radio { old, was_on: old == Some(n) }
        }
        _ => Before::Nothing,
    };
    let slot = vm.protect(event);
    let ok = events::dispatch(vm, Owner::Node(n), event);
    let p = page(vm);
    if p.doc.element(n).is_some() {
        match before {
            Before::Check { was_on, was_open } if !ok => {
                p.forms.set_checked(&mut p.doc, n, was_on);
                p.doc.set_state(n, state::INDETERMINATE, was_open);
            }
            Before::Radio { old, .. } if !ok => match old.filter(|o| p.doc.element(*o).is_some()) {
                Some(o) => p.forms.set_checked(&mut p.doc, o, true),
                None => p.forms.set_checked(&mut p.doc, n, false),
            },
            Before::Radio { was_on: true, .. } => {}
            Before::Check { .. } | Before::Radio { .. } => {
                if p.doc.node(n).connected {
                    p.forms.touch(&mut p.doc, n);
                    tell_both(vm, n);
                }
            }
            Before::Nothing if ok => activate(vm, n, event),
            Before::Nothing => {}
        }
    }
    vm.unprotect(slot);
    ok
}

/// What the click on a control has in common with that on its label.
const COPIED: [&str; 15] = [
    "view",
    "detail",
    "clientX",
    "clientY",
    "screenX",
    "screenY",
    "button",
    "buttons",
    "ctrlKey",
    "shiftKey",
    "altKey",
    "metaKey",
    "pointerId",
    "pointerType",
    "isPrimary",
];

/// Does what a click on an element is for.
pub(crate) fn activate(vm: &mut Vm, n: NodeId, event: Value) {
    let p = page(vm);
    p.absorb();
    let up: Vec<NodeId> = [n].into_iter().chain(p.doc.ancestors(n)).collect();
    for a in up {
        let p = page(vm);
        let d = &p.doc;
        let Some(e) = d.element(a) else { continue };
        let k = Kind::of_element(e);
        if e.is_html(names::BUTTON) || k.is_some_and(Kind::is_button) {
            if !is_disabled(d, a) {
                press_button(vm, a, k);
            }
            return;
        }
        if k.is_some() {
            // Clicks in other controls mean something to them only.
            if matches!(k, Some(Kind::File | Kind::Color)) {
                open_picker(vm, a);
            }
            return;
        }
        if (e.name == names::A || e.name == names::AREA) && html::link_url(p, a).is_some() {
            let read = |vm: &mut Vm, name| vm.get_str(event, name).is_ok_and(|v| v.is_true());
            let (ctrl, meta, shift) = (read(vm, "ctrlKey"), read(vm, "metaKey"), read(vm, "shiftKey"));
            follow(vm, a, ctrl || meta || shift);
            return;
        }
        if e.is_html(names::LABEL) {
            let Some(c) = labelled(d, a).filter(|c| !d.contains(*c, n)) else { return };
            // A label has other things in it that can be used.
            if can_be_labelled(d, n) && !is_disabled(d, n) {
                return;
            }
            if focus::can_have(p, c) {
                focus::move_to(vm, Some(c), How::Pointer);
            }
            // It is the same click, only for something else.
            let mut init = Init::new(&events::POINTER, "click").bubbling().cancelable();
            for name in COPIED {
                if let Ok(v) = vm.get_str(event, name)
                    && !v.is_undefined()
                {
                    init = init.with(name, v);
                }
            }
            let copy = events::make(vm, init);
            click_with(vm, c, copy);
            return;
        }
        if e.is_html(names::SUMMARY) {
            let details = d.parent(a).filter(|q| {
                d.is_element(*q, names::DETAILS)
                    && d.element_children(*q).find(|c| d.is_element(*c, names::SUMMARY)) == Some(a)
            });
            if let Some(q) = details {
                if d.has_attribute(q, names::OPEN) {
                    page(vm).doc.remove_attribute(q, names::OPEN);
                } else {
                    page(vm).doc.set_attribute(q, names::OPEN, "");
                }
                return;
            }
        }
    }
}

/// The middle button opens links elsewhere.
pub(super) fn middle(vm: &mut Vm, n: NodeId) {
    if let Some(a) = mouse::link_at(page(vm), n) {
        follow(vm, a, true);
    }
}

// ---- links ---------------------------------------------------------------------------------------------

fn is_elsewhere(target: Option<&str>) -> bool {
    target.is_some_and(|t| !matches!(&t.to_ascii_lowercase()[..], "" | "_self" | "_top" | "_parent"))
}

fn follow(vm: &mut Vm, a: NodeId, new_window: bool) {
    let p = page(vm);
    let Some(url) = html::link_url(p, a) else { return };
    let e = p.doc.element(a);
    if let Some(name) = e.and_then(|e| e.attribute(Atom::new("download"))) {
        let name = if name.is_empty() { None } else { Some(name.to_string()) };
        p.res.load(Request::get(url), Purpose::Download(name));
        return;
    }
    let target = e.and_then(|e| e.attribute(Atom::new("target"))).map(|t| t.to_string());
    let elsewhere = new_window || is_elsewhere(target.as_deref());
    if url.scheme() == "javascript" {
        p.log(tb_js::LogLevel::Warn, "Addresses with scripts are not supported; use an event listener instead");
        return;
    }
    window::open(vm, url, false, elsewhere);
}

// ---- buttons --------------------------------------------------------------------------------------------

fn press_button(vm: &mut Vm, n: NodeId, k: Option<Kind>) {
    let p = page(vm);
    let d = &p.doc;
    let kind = match k {
        Some(k) => k,
        None => match d.attribute(n, names::TYPE).map(|t| t.to_ascii_lowercase()).as_deref() {
            Some("button") => Kind::Button,
            Some("reset") => Kind::Reset,
            _ => Kind::Submit,
        },
    };
    let form = forms::form_of(d, n);
    let refers = |name: Atom| d.attribute(n, name).and_then(|i| d.by_id(i));
    if let Some(f) = form {
        match kind {
            Kind::Submit | Kind::Image => return submit(vm, f, Some(n)),
            Kind::Reset => return html::reset_form(vm, f),
            _ => {}
        }
    }
    if let Some(to) = refers(Atom::new("commandfor")) {
        let name = d.attribute(n, Atom::new("command")).map_or(String::new(), |c| c.to_string());
        return html::invoke_command(vm, to, n, &name);
    }
    if let Some(to) = refers(names::POPOVERTARGET).filter(|t| d.has_attribute(*t, names::POPOVER)) {
        let action = d.attribute(n, Atom::new("popovertargetaction")).map(|a| a.to_ascii_lowercase());
        let is_open = d.has_state(to, state::POPOVER_OPEN);
        let want = match action.as_deref() {
            Some("show") => true,
            Some("hide") => false,
            _ => !is_open,
        };
        html::show_popover(vm, to, want, Some(n));
    }
}

// ---- forms ------------------------------------------------------------------------------------------------

/// Finds out whether a form or a control is valid and shows the user what is not.
pub(crate) fn report_validity(vm: &mut Vm, n: NodeId) -> bool {
    let (ok, open) = html::invalid_controls(vm, n);
    let p = page(vm);
    p.absorb();
    let bad: Vec<NodeId> = open.into_iter().filter(|c| p.doc.node(*c).connected).collect();
    for c in &bad {
        p.forms.touch(&mut p.doc, *c);
    }
    p.update_layout();
    if let Some(c) = bad.iter().copied().find(|c| focus::can_have(p, *c)) {
        focus::move_to(vm, Some(c), How::Script { scrolls: true });
        let p = page(vm);
        p.scroll_into_view(c, None, (Align::Nearest, Align::Nearest), false);
        let text = p.forms.message(&p.doc, c);
        popup::message(p, c, text);
    }
    ok
}

/// Sends a form if it is valid and nobody objects.
pub(crate) fn submit(vm: &mut Vm, form: NodeId, by: Option<NodeId>) {
    let p = page(vm);
    if !p.doc.node(form).connected {
        return;
    }
    if let Some(n) = p.input.focus {
        focus::commit(vm, n);
    }
    let d = &page(vm).doc;
    let any = d.has_attribute(form, Atom::new("novalidate"))
        || by.is_some_and(|b| d.has_attribute(b, Atom::new("formnovalidate")));
    if !any && !report_validity(vm, form) {
        return;
    }
    let submitter = by.map_or(Value::NULL, |b| wrap(vm, b));
    let init = Init::new(&events::SUBMIT, "submit").bubbling().cancelable().with("submitter", submitter);
    if events::fire(vm, Owner::Node(form), init) {
        send_form(vm, form, by);
    }
}

pub(crate) fn send_form(vm: &mut Vm, form: NodeId, by: Option<NodeId>) {
    let d = &page(vm).doc;
    if !d.node(form).connected {
        return;
    }
    // The button can have settings of its own.
    let setting = |own: &str, name: &str| {
        let of_button = by.and_then(|b| d.attribute(b, Atom::new(own)));
        of_button.or_else(|| d.attribute(form, Atom::new(name))).map(|v| v.trim().to_string())
    };
    let method = setting("formmethod", "method").unwrap_or_default().to_ascii_lowercase();
    let action = setting("formaction", "action").unwrap_or_default();
    let encoding = setting("formenctype", "enctype").unwrap_or_default().to_ascii_lowercase();
    let elsewhere = is_elsewhere(setting("formtarget", "target").as_deref());
    if method == "dialog" {
        let value = by.and_then(|b| d.attribute(b, names::VALUE)).map(|v| v.to_string());
        let dialog = d.ancestors(form).find(|a| d.is_element(*a, names::DIALOG));
        if let Some(q) = dialog {
            html::close_dialog(vm, q, value);
        }
        return;
    }
    let is_post = method == "post";
    let Ok((body, kind)) = fetch::form_body(vm, form, by, if is_post { &encoding } else { "" }) else { return };
    let p = page(vm);
    let url = if action.is_empty() {
        {
            let mut u = p.url.clone();
            u.set("hash", "");
            Some(u)
        }
    } else {
        p.base.join(&action)
    };
    let Some(mut url) = url else { return };
    if !is_post {
        url.set("search", &String::from_utf8_lossy(&body));
        return window::open(vm, url, false, elsewhere);
    }
    if elsewhere || !p.shared.config.follow_links {
        p.out.push_back(Event::Navigate { url: url.to_string(), new_window: elsewhere });
        return;
    }
    let headers = vec![("Content-Type".to_string(), kind)];
    load::navigate(p, Request { method: "POST".into(), url, headers, body, follow: true }, true);
}

/// Enter in a field sends the form as if its first button had been pressed.
pub(super) fn submit_by_key(vm: &mut Vm) {
    let Some(n) = page(vm).input.focus else { return };
    if Kind::of(&page(vm).doc, n).is_some_and(Kind::is_text) {
        keys::end_composition(vm);
    }
    focus::commit(vm, n);
    let p = page(vm);
    let Some(form) = focus::form_here(p) else { return };
    let d = &p.doc;
    let all = forms::controls_of(d, form);
    let is_submit = |c: &NodeId| {
        let e = d.element(*c);
        match Kind::of(d, *c) {
            Some(k) => matches!(k, Kind::Submit | Kind::Image),
            None => e.is_some_and(|e| {
                e.is_html(names::BUTTON) && !matches!(e.attribute(names::TYPE).map_or("", |t| t), "button" | "reset")
            }),
        }
    };
    match all.iter().copied().find(is_submit) {
        Some(b) if is_disabled(d, b) => {}
        Some(b) => click(vm, b),
        None => {
            // Without a button only if there is nothing else to be filled in.
            let fields = all.iter().filter(|c| Kind::of(d, **c).is_some_and(|k| k.is_text() || k.is_date()));
            if fields.filter(|c| Kind::of(d, **c) != Some(Kind::Area)).count() <= 1 {
                submit(vm, form, None);
            }
        }
    }
}
