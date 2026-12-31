//! Keys and text.

use super::focus::{self, How};
use super::{Key, Modifiers, begin, clicks, drag, scroll, tell_both, with_keys};
use crate::config::{Event, TextInput};
use crate::forms::edit::{Act, Unit, count_to, reach};
use crate::forms::{self, Kind, dates};
use crate::js::events::{self, Init, Owner};
use crate::js::range::Edge;
use crate::js::{self, document, html, name_value, window};
use crate::page::{Page, page};
use crate::popup;
use tb_css::selector::is_disabled;
use tb_dom::{Document, NodeId, names, state};
use tb_js::{Value, Vm};
use tb_unicode::word_at;

// ---- events ---------------------------------------------------------------------------------------

/// The number that scripts still use for a key.
fn key_code(k: &Key) -> i32 {
    let code = match &k.key[..] {
        "Backspace" => 8,
        "Tab" => 9,
        "Enter" => 13,
        "Shift" => 16,
        "Control" => 17,
        "Alt" => 18,
        "Pause" => 19,
        "CapsLock" => 20,
        "Escape" => 27,
        " " => 32,
        "PageUp" => 33,
        "PageDown" => 34,
        "End" => 35,
        "Home" => 36,
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        "Insert" => 45,
        "Delete" => 46,
        "Meta" => 91,
        "ContextMenu" => 93,
        "Process" => 229,
        _ => 0,
    };
    if code != 0 {
        return code;
    }
    if let Some(n) = k.key.strip_prefix('F').and_then(|n| n.parse::<i32>().ok()) {
        return 111 + n;
    }
    // Where the key is counts for letters, digits and signs.
    if let Some(c) = k.code.strip_prefix("Key").or_else(|| k.code.strip_prefix("Digit")) {
        // Letters are those of the keyboard's language.
        let own = k.key.chars().next().filter(|c| k.key.len() == 1 && c.is_ascii_alphabetic());
        return own.map_or(c.as_bytes().first().map_or(0, |b| *b as i32), |c| c.to_ascii_uppercase() as i32);
    }
    match &k.code[..] {
        "Semicolon" => 186,
        "Equal" => 187,
        "Comma" => 188,
        "Minus" => 189,
        "Period" => 190,
        "Slash" => 191,
        "Backquote" => 192,
        "BracketLeft" => 219,
        "Backslash" => 220,
        "BracketRight" => 221,
        "Quote" => 222,
        "NumpadMultiply" => 106,
        "NumpadAdd" => 107,
        "NumpadSubtract" => 109,
        "NumpadDecimal" => 110,
        "NumpadDivide" => 111,
        c => match c.strip_prefix("Numpad").and_then(|n| n.parse::<i32>().ok()) {
            Some(n) => 96 + n,
            None => k
                .key
                .chars()
                .next()
                .filter(|c| k.key.len() == 1 && c.is_ascii_alphanumeric())
                .map_or(0, |c| c.to_ascii_uppercase() as i32),
        },
    }
}

/// Where events of the keyboard go.
fn target(p: &Page) -> NodeId {
    p.input.focus.or(p.doc.body()).or(p.doc.document_element()).unwrap_or(Document::ROOT)
}

/// Sends an event about a key. Returns false if it was prevented.
fn send(vm: &mut Vm, kind: &'static str, k: &Key, char_code: u32) -> bool {
    let n = target(page(vm));
    if !events::is_heard(vm, Owner::Node(n), kind) {
        return true;
    }
    let code = if char_code != 0 { char_code as i32 } else { key_code(k) };
    let location = if k.code.starts_with("Numpad") {
        3
    } else if matches!(&k.key[..], "Shift" | "Control" | "Alt" | "Meta") {
        if k.code.ends_with("Right") { 2 } else { 1 }
    } else {
        0
    };
    let composing = is_composing(page(vm));
    let (key, place) = (vm.str(&k.key), vm.str(&k.code));
    let view = Value::object(vm.global());
    let init = with_keys(Init::new(&events::KEYBOARD, kind), k.modifiers).bubbling().cancelable();
    let init = init
        .with("view", view)
        .with("key", key)
        .with("code", place)
        .with("location", Value::int(location))
        .with("repeat", Value::bool(k.repeat))
        .with("isComposing", Value::bool(composing))
        .with("keyCode", Value::int(code))
        .with("which", Value::int(code))
        .with("charCode", Value::uint(char_code));
    events::fire(vm, Owner::Node(n), init)
}

/// A key goes down or up. Returns whether something has used it.
pub(crate) fn key(vm: &mut Vm, k: &Key) -> bool {
    begin(vm, true);
    let p = page(vm);
    p.input.keys = k.modifiers;
    popup::hide_tip(p);
    let n = p.input.focus;
    if !k.down {
        let ok = send(vm, "keyup", k, 0);
        let p = page(vm);
        // Buttons are pressed when the key comes up again.
        if k.key == " "
            && let Some(n) = p.input.active.take()
        {
            p.set_chain(Some(n), None, state::ACTIVE);
            if ok && p.input.focus == Some(n) {
                clicks::click(vm, n);
                return true;
            }
        }
        return !ok;
    }
    p.input.drops_text = false;
    if !send(vm, "keydown", k, 0) {
        page(vm).input.drops_text = true;
        return true;
    }
    // Someone may have moved the focus. Then the key is not for the new one.
    if page(vm).input.focus != n && n.is_some() {
        return true;
    }
    default(vm, k)
}

fn default(vm: &mut Vm, k: &Key) -> bool {
    if popup::key(vm, k) {
        page(vm).input.drops_text = k.key == " ";
        return true;
    }
    let m = k.modifiers;
    let name = &k.key[..];
    if name == "Escape" && escape(vm) {
        return true;
    }
    let p = page(vm);
    let focused = p.input.focus;
    let kind = focused.and_then(|n| Kind::of(&p.doc, n));
    if name == "Tab" && !m.any() {
        if let Some(n) = focused.filter(|_| kind.is_some_and(Kind::is_date)) {
            let p = page(vm);
            let order = p.forms.date_order(&p.doc, n, &p.shared.config.language);
            if p.forms.control(n).dates.move_by(&order, if m.shift { -1 } else { 1 }) {
                p.needs_paint = true;
                return true;
            }
        }
        return focus::tab(vm, !m.shift);
    }
    if name == "Enter" {
        return enter(vm, k);
    }
    let used = match (focused, kind) {
        (Some(n), Some(t)) if !is_disabled(&p.doc, n) => match t {
            t if t.is_text() => field_key(vm, n, t, k),
            t if t.is_date() => date_key(vm, n, k),
            Kind::Select => select_key(vm, n, k),
            Kind::Range => range_key(vm, n, k),
            Kind::Radio if name.starts_with("Arrow") && !m.any() => {
                focus::next_radio(vm, n, matches!(name, "ArrowDown" | "ArrowRight"));
                true
            }
            _ => false,
        },
        _ => false,
    };
    if used {
        return true;
    }
    let p = page(vm);
    if name == " "
        && let Some(n) = focused.filter(|n| is_pressable(p, *n))
    {
        p.input.active = Some(n);
        p.set_chain(None, Some(n), state::ACTIVE);
        return true;
    }
    if m.command() && !m.alt {
        match &name.to_ascii_lowercase()[..] {
            "a" => return command(vm, "selectall"),
            "c" | "insert" => return command(vm, "copy"),
            _ => {}
        }
    }
    // Moves the end of what is selected on the page.
    if m.shift
        && let Some((a, f)) = page(vm).js.selection.ends
    {
        let unit = if m.word() { Unit::Word } else { Unit::Character };
        let to = match name {
            "ArrowLeft" => Some((unit, false)),
            "ArrowRight" => Some((unit, true)),
            "Home" if m.command() => Some((Unit::All, false)),
            "End" if m.command() => Some((Unit::All, true)),
            _ => None,
        };
        let p = page(vm);
        if let Some((unit, forward)) = to {
            p.update_layout();
            let f = p.step(f, unit, forward);
            p.select(Some((a, f)));
            return true;
        }
        if matches!(name, "ArrowUp" | "ArrowDown") {
            step_line(p, a, f, name == "ArrowDown");
            return true;
        }
    }
    // The space bar comes as text.
    name != " " && scroll::key(page(vm), name, m)
}

/// Moves the end of what is selected on the page to another line.
fn step_line(p: &mut Page, a: Edge, f: Edge, down: bool) {
    p.refresh_scene();
    let areas = p.layout.text_areas(&p.doc, f.node, f.byte, f.byte);
    let Some(r) = areas.first().map(|(b, a)| p.geometry(|g| g.to_window(*b, *a))) else { return };
    let y = if down { r.bottom() + r.h * 0.5 } else { r.y - r.h * 0.5 };
    if let Some(e) = p.text_position(r.x, y) {
        p.select(Some((a, e)));
    }
}

/// Whether the space bar presses an element like a button.
fn is_pressable(p: &Page, n: NodeId) -> bool {
    let d = &p.doc;
    let Some(e) = d.element(n) else { return false };
    e.is_html(names::BUTTON)
        || e.is_html(names::SUMMARY)
        || Kind::of_element(e).is_some_and(|k| k.is_button() || k.is_check() || matches!(k, Kind::File | Kind::Color))
}

fn escape(vm: &mut Vm) -> bool {
    let p = page(vm);
    if matches!(p.input.drag, drag::Drag::Item { .. }) {
        drag::cancel(vm);
        return true;
    }
    if p.js.fullscreen.is_some() {
        let _ = document::set_fullscreen(vm, None);
        return true;
    }
    let Some(top) = p.top.last().copied() else { return false };
    if p.doc.has_state(top, state::POPOVER_OPEN) {
        return html::is_auto_popover(&p.doc, top) && html::show_popover(vm, top, false, None);
    }
    if html::closed_by(&p.doc, top) == "none" {
        return false;
    }
    html::cancel_dialog(vm, top, None);
    true
}

fn enter(vm: &mut Vm, k: &Key) -> bool {
    let p = page(vm);
    let Some(n) = p.input.focus else { return false };
    let Some(e) = p.doc.element(n) else { return false };
    let is_link = e.name == names::A || e.name == names::AREA;
    if is_link {
        clicks::click(vm, n);
        return true;
    }
    let kind = Kind::of_element(e);
    if !send(vm, "keypress", k, 13) {
        return true;
    }
    match kind {
        Some(Kind::Area) => {
            if !k.modifiers.any() {
                let (from, to) = selection(page(vm), n);
                replace(vm, n, from, to, "\n", Act::Other, "insertLineBreak", None);
            }
            true
        }
        Some(Kind::Select | Kind::Color | Kind::File) => {
            super::open_picker(vm, n);
            true
        }
        Some(t) if t.is_button() => {
            clicks::click(vm, n);
            true
        }
        Some(t) => {
            let ok = !t.is_text() || before(vm, n, "insertLineBreak", None);
            if ok {
                clicks::submit_by_key(vm);
            }
            true
        }
        None if is_pressable(page(vm), n) => {
            clicks::click(vm, n);
            true
        }
        None => false,
    }
}

// ---- fields -----------------------------------------------------------------------------------------

/// The size of the content of a field, for laying out its text.
fn field_size(p: &Page, n: NodeId) -> Option<(f32, f32)> {
    let c = p.layout.placed(p.box_of(n)?)?.fragment.content_area();
    let is_date = Kind::of(&p.doc, n).is_some_and(Kind::is_date);
    let icon = if is_date { forms::look::ICON.min(c.size().w.f()) } else { 0.0 };
    Some((c.size().w.f() - icon, c.size().h.f()))
}

/// The offset in the text of a field that is nearest to a point of the window. There is none
/// next to the text of fields for dates.
pub(super) fn field_offset(p: &Page, n: NodeId, x: f32, y: f32) -> Option<(usize, bool)> {
    let b = p.box_of(n)?;
    let c = p.layout.placed(b)?.fragment.content_area();
    let style = p.styler.style(n)?;
    let size = field_size(p, n)?;
    let q = p.geometry(|g| g.to_box(b, tb_gfx::pt(x, y)))?;
    let (mut x, y) = (q.x - c.x0.f(), q.y - c.y0.f());
    let is_date = Kind::of(&p.doc, n).is_some_and(Kind::is_date);
    if is_date {
        if style.is_rtl() {
            x -= c.size().w.f() - size.0;
        }
        if x < 0.0 || x > size.0 {
            return None;
        }
    }
    let f = p.forms.field(&p.doc, &p.fonts, n, style, size, &p.shared.config.language)?;
    let (o, later) = f.block.offset_at(x - f.x, y - f.y);
    if f.is_password {
        // Each character is a dot.
        let i = o / '•'.len_utf8();
        let v = p.forms.value(&p.doc, n);
        return Some((v.char_indices().nth(i).map_or(v.len(), |c| c.0), later));
    }
    Some((o, later))
}

/// The caret has moved or the text has changed: scrolls to it and lets it shine again.
fn reveal(p: &mut Page, n: NodeId) {
    p.input.blink = p.now;
    p.needs_paint = true;
    p.update_layout();
    let (Some(size), Some(style)) = (field_size(p, n), p.styler.style(n).cloned()) else { return };
    let language = p.shared.config.language.clone();
    p.forms.reveal(&p.doc, &p.fonts, n, &style, size, &language);
}

/// Tells the page that something else is selected in a field, as soon as that is done.
pub(super) fn selected(vm: &mut Vm, n: NodeId, is_done: bool) {
    let p = page(vm);
    if p.input.focus == Some(n) {
        reveal(p, n);
    }
    if is_done && !p.forms.control(n).edit.is_caret() {
        js::fire_later_once(p, n, "select");
    }
    p.selection_changed();
}

fn selection(p: &mut Page, n: NodeId) -> (usize, usize) {
    let len = p.forms.value(&p.doc, n).len();
    let (a, b) = p.forms.control(n).edit.range();
    (a.min(len), b.min(len))
}

fn is_read_only(p: &Page, n: NodeId) -> bool {
    p.doc.has_attribute(n, names::READONLY) || is_disabled(&p.doc, n)
}

/// Asks whether a change may be made.
fn before(vm: &mut Vm, n: NodeId, kind: &'static str, data: Option<&str>) -> bool {
    if !events::is_heard(vm, Owner::Node(n), "beforeinput") {
        return true;
    }
    let init = input_event(vm, "beforeinput", kind, data);
    events::fire(vm, Owner::Node(n), init.cancelable())
}

fn input_event(vm: &mut Vm, name: &'static str, kind: &'static str, data: Option<&str>) -> Init {
    let composing = is_composing(page(vm));
    let kind = name_value(vm, kind);
    let data = data.map_or(Value::NULL, |d| vm.str(d));
    Init::new(&events::INPUT, name)
        .bubbling()
        .with("inputType", kind)
        .with("data", data)
        .with("isComposing", Value::bool(composing))
}

/// Tells about a change of the text by the user.
fn after(vm: &mut Vm, n: NodeId, kind: &'static str, data: Option<&str>) {
    if events::is_heard(vm, Owner::Node(n), "input") {
        let init = input_event(vm, "input", kind, data);
        events::fire(vm, Owner::Node(n), init);
    }
    popup::suggest(vm, n);
}

/// What can be entered into a field of what is typed or pasted.
fn fitting(p: &Page, n: NodeId, new: &str, len_without: usize, composing: bool) -> String {
    let k = Kind::of(&p.doc, n);
    let mut new = new.replace("\r\n", "\n").replace('\r', "\n");
    if k != Some(Kind::Area) {
        new = new.replace('\n', if composing { "" } else { " " }).trim_end_matches('\n').to_string();
    }
    if k == Some(Kind::Number) {
        new.retain(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E' | ','));
        new = new.replace(',', ".");
    }
    let most = p.doc.attribute(n, names::MAXLENGTH).and_then(|v| v.trim().parse::<usize>().ok());
    if let Some(most) = most {
        let mut left = most.saturating_sub(len_without);
        let end = new.char_indices().find(|(_, c)| {
            let fits = c.len_utf16() <= left;
            left = left.saturating_sub(c.len_utf16());
            !fits
        });
        if let Some((i, _)) = end {
            new.truncate(i);
        }
    }
    new
}

/// Replaces a part of the text in a field for the user. Returns whether it is another one.
#[allow(clippy::too_many_arguments)]
fn replace(
    vm: &mut Vm,
    n: NodeId,
    from: usize,
    to: usize,
    new: &str,
    act: Act,
    kind: &'static str,
    data: Option<&str>,
) -> bool {
    if is_read_only(page(vm), n) {
        return false;
    }
    if !before(vm, n, kind, data) {
        return false;
    }
    let p = page(vm);
    if !p.doc.node(n).connected {
        return false;
    }
    let old = p.forms.value(&p.doc, n);
    let edge = |mut o: usize| {
        o = o.min(old.len());
        while !old.is_char_boundary(o) {
            o -= 1;
        }
        o
    };
    let (from, to) = (edge(from), edge(to));
    let rest = old[..from].encode_utf16().count() + old[to..].encode_utf16().count();
    let new = fitting(p, n, new, rest, kind == "insertCompositionText");
    if from == to && new.is_empty() {
        return false;
    }
    let out = p.forms.control(n).edit.replace(&old, from, to, &new, act);
    p.forms.enter(&mut p.doc, n, &out);
    p.control_changed(n);
    reveal(p, n);
    p.selection_changed();
    let data = if kind == "insertCompositionText" { data } else { data.map(|_| &new[..]) };
    after(vm, n, kind, data);
    true
}

fn field_key(vm: &mut Vm, n: NodeId, kind: Kind, k: &Key) -> bool {
    let p = page(vm);
    p.update_layout();
    let m = k.modifiers;
    let name = &k.key[..];
    let text = p.forms.value(&p.doc, n);
    let (from, to) = selection(p, n);
    let at = p.forms.control(n).edit.focus.min(text.len());
    let is_password = kind == Kind::Password;
    let word = if is_password { Unit::All } else { Unit::Word };
    let step = if m.word() { word } else { Unit::Character };
    let rtl = p.styler.style(n).is_some_and(|s| s.is_rtl());
    let block = field_block(p, n);
    let is_area = kind == Kind::Area;
    if m.command() && !m.alt {
        match &name.to_ascii_lowercase()[..] {
            "a" => return command(vm, "selectall"),
            "c" | "insert" => return command(vm, "copy"),
            "x" => return command(vm, "cut"),
            "v" => {
                p.out.push_back(Event::Paste);
                return true;
            }
            "z" if m.shift => return history(vm, n, false),
            "z" => return history(vm, n, true),
            "y" => return history(vm, n, false),
            _ => {}
        }
    }
    if m.shift && name == "Insert" {
        p.out.push_back(Event::Paste);
        return true;
    }
    if m.shift && name == "Delete" {
        return command(vm, "cut");
    }
    let (mut to_later, mut goal) = (false, None);
    let line_of = |at: usize| block.as_ref().map(|b| b.line_of(at, p.forms.get(n).is_some_and(|c| c.edit.later)));
    let place = match name {
        "ArrowLeft" | "ArrowRight" => {
            let forward = (name == "ArrowRight") != rtl;
            if super::IS_APPLE && m.meta {
                reach(&text, at, Unit::Line, forward)
            } else if from != to && !m.shift {
                if forward { to } else { from }
            } else {
                reach(&text, at, step, forward)
            }
        }
        "ArrowUp" | "ArrowDown" if kind == Kind::Number && !m.shift => {
            return spin(vm, n, if name == "ArrowUp" { 1.0 } else { -1.0 });
        }
        "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" => {
            let down = name.ends_with("Down");
            let lines = if name.starts_with("Page") {
                let h = p.box_of(n).and_then(|b| p.layout.placed(b)).map_or(0.0, |b| b.fragment.size.h.f());
                let line = block.as_ref().map_or(16.0, |b| b.caret(0, false).2);
                ((h / line.max(1.0)) as i32 - 1).max(1)
            } else {
                1
            };
            match block.as_ref().filter(|_| is_area) {
                Some(b) => {
                    let e = &p.forms.control(n).edit;
                    let (x, _, _) = b.caret(at, e.later);
                    let x = e.goal.unwrap_or(x);
                    let to = b.line_of(at, e.later) as i32 + if down { lines } else { -lines };
                    if to < 0 {
                        0
                    } else if to >= b.lines() as i32 {
                        text.len()
                    } else {
                        goal = Some(x);
                        let (_, y, h) = b.caret(b.line(to as usize).0, true);
                        let (o, later) = b.offset_at(x, y + h / 2.0);
                        to_later = later;
                        o
                    }
                }
                None => reach(&text, at, Unit::All, down),
            }
        }
        "Home" | "End" => {
            let forward = name == "End";
            match block.as_ref().zip(line_of(at)).filter(|_| is_area && !m.command()) {
                Some((b, line)) => {
                    let (a, z) = b.line(line);
                    to_later = !forward;
                    if forward { z } else { a }
                }
                None => reach(&text, at, Unit::All, forward),
            }
        }
        "Backspace" | "Delete" if !m.alt || super::IS_APPLE => {
            let forward = name == "Delete";
            let (from, to) = match (from == to, forward) {
                (false, _) => (from, to),
                (true, true) => (at, reach(&text, at, step, true)),
                // Only the last part of a character that consists of several.
                (true, false) if step == Unit::Character => (before_caret(&text, at), at),
                (true, false) => (reach(&text, at, step, false), at),
            };
            let by_word = step == Unit::Word && from != to;
            let kind = match (forward, by_word) {
                (true, true) => "deleteWordForward",
                (true, false) => "deleteContentForward",
                (false, true) => "deleteWordBackward",
                (false, false) => "deleteContentBackward",
            };
            let act = if step == Unit::Character { Act::Delete } else { Act::Other };
            replace(vm, n, from, to, "", act, kind, None);
            return true;
        }
        "Escape" if kind == Kind::Search && !text.is_empty() => {
            replace(vm, n, 0, text.len(), "", Act::Other, "deleteContentBackward", None);
            return true;
        }
        _ => return false,
    };
    let e = &mut p.forms.control(n).edit;
    let old = (e.anchor, e.focus);
    e.go(place, m.shift);
    (e.later, e.goal) = (to_later, goal);
    if old != (e.anchor, e.focus) {
        selected(vm, n, true);
    } else {
        reveal(p, n);
    }
    true
}

/// What the backspace key deletes: one character, but accents one by one.
fn before_caret(text: &str, at: usize) -> usize {
    let whole = reach(text, at, Unit::Character, false);
    let last = text[..at].char_indices().next_back().map_or(0, |c| c.0);
    let is_accent = text[last..at].chars().all(|c| tb_unicode::combining_class(c as u32) != 0);
    if is_accent { last } else { whole }
}

fn field_block(p: &Page, n: NodeId) -> Option<std::rc::Rc<tb_layout::caret::TextBlock>> {
    let size = field_size(p, n)?;
    let f = p.forms.field(&p.doc, &p.fonts, n, p.styler.style(n)?, size, &p.shared.config.language)?;
    Some(f.block)
}

/// Steps back or forward again in what has been done to a field.
fn history(vm: &mut Vm, n: NodeId, back: bool) -> bool {
    let kind = if back { "historyUndo" } else { "historyRedo" };
    if is_read_only(page(vm), n) || !before(vm, n, kind, None) {
        return true;
    }
    let p = page(vm);
    let text = p.forms.value(&p.doc, n);
    let e = &mut p.forms.control(n).edit;
    let new = if back { e.undo(&text) } else { e.redo(&text) };
    if let Some(t) = new {
        p.forms.enter(&mut p.doc, n, &t);
        p.control_changed(n);
        reveal(p, n);
        after(vm, n, kind, None);
    }
    true
}

/// Makes the number in a field larger or smaller.
fn spin(vm: &mut Vm, n: NodeId, by: f64) -> bool {
    if is_read_only(page(vm), n) {
        return true;
    }
    let p = page(vm);
    let old = p.forms.value(&p.doc, n);
    if p.forms.step(&mut p.doc, n, by) {
        let new = p.forms.value(&p.doc, n);
        if events::is_heard(vm, Owner::Node(n), "beforeinput") {
            // It is still the old value while others are asked.
            let p = page(vm);
            p.forms.set_value(&mut p.doc, n, &old);
            if !before(vm, n, "insertText", Some(&new)) {
                return true;
            }
            let p = page(vm);
            p.forms.set_value(&mut p.doc, n, &new);
        }
        let p = page(vm);
        p.input.before = Some((n, new.clone()));
        p.forms.control(n).edit.select(0, new.len());
        p.control_changed(n);
        reveal(p, n);
        tell_both(vm, n);
    }
    true
}

/// Replaces all text of a field by a suggestion.
pub(crate) fn fill(vm: &mut Vm, n: NodeId, text: &str) {
    let p = page(vm);
    let len = p.forms.value(&p.doc, n).len();
    if replace(vm, n, 0, len, text, Act::Other, "insertReplacementText", Some(text)) {
        page(vm).set_popup(None);
    }
}

/// Gives a control a value that has been chosen.
pub(crate) fn put_value(vm: &mut Vm, n: NodeId, value: &str) {
    let p = page(vm);
    p.forms.touch(&mut p.doc, n);
    if p.forms.set_value(&mut p.doc, n, value) {
        p.control_changed(n);
        tell_both(vm, n);
    }
}

pub(super) fn select_word_at(vm: &mut Vm, n: NodeId, at: (f32, f32)) {
    focus::move_to(vm, Some(n), How::Pointer);
    let p = page(vm);
    p.update_layout();
    let Some((o, _)) = field_offset(p, n, at.0, at.1) else { return };
    let text = p.forms.value(&p.doc, n);
    let (a, b) = word_at(&text, o);
    p.forms.control(n).edit.select(a, b);
    selected(vm, n, true);
}

// ---- dates ---------------------------------------------------------------------------------------------

/// The date of today where the user is.
pub(crate) fn today(vm: &Vm) -> (i64, u32, u32) {
    dates::civil((vm.local_now() / 86_400_000.0).floor() as i64)
}

/// Does something with the parts of a date and tells the page if it is another one then.
fn date(
    vm: &mut Vm,
    n: NodeId,
    f: impl FnOnce(&mut dates::Dates, Kind, &str, &[(dates::Part, &'static str)]) -> bool,
) -> bool {
    let p = page(vm);
    let Some(k) = Kind::of(&p.doc, n) else { return false };
    if is_read_only(p, n) {
        return false;
    }
    let order = p.forms.date_order(&p.doc, n, &p.shared.config.language);
    let old = p.forms.value(&p.doc, n);
    let c = p.forms.control(n);
    let used = f(&mut c.dates, k, &old, &order);
    let (new, is_partial) = c.dates.value(k, &order);
    p.needs_paint = true;
    if used && (new != old || is_partial) {
        // Without anything entered the value stays as it is.
        if p.forms.control(n).dates.is_set() {
            p.forms.enter(&mut p.doc, n, &new);
            p.forms.set_bad(&mut p.doc, n, is_partial);
            if new != old {
                tell_both(vm, n);
            }
        }
    }
    used
}

fn date_key(vm: &mut Vm, n: NodeId, k: &Key) -> bool {
    if k.modifiers.any() {
        if k.modifiers.alt && k.key == "ArrowDown" {
            popup::toggle(vm, n);
            return true;
        }
        return false;
    }
    let now = today(vm);
    match &k.key[..] {
        "ArrowLeft" | "ArrowRight" => {
            let by = if k.key == "ArrowRight" { 1 } else { -1 };
            let p = page(vm);
            let order = p.forms.date_order(&p.doc, n, &p.shared.config.language);
            p.forms.control(n).dates.move_by(&order, by);
            p.needs_paint = true;
            true
        }
        "ArrowUp" | "ArrowDown" => {
            let by = if k.key == "ArrowUp" { 1 } else { -1 };
            date(vm, n, |d, k, v, o| {
                d.spin(k, v, o, by, now);
                true
            });
            true
        }
        "Backspace" | "Delete" => {
            date(vm, n, |d, k, v, o| {
                d.clear_part(k, v, o);
                true
            });
            true
        }
        _ => false,
    }
}

// ---- lists and sliders -----------------------------------------------------------------------------------

/// Chooses an option for the user.
pub(crate) fn choose(vm: &mut Vm, n: NodeId, option: NodeId) {
    let p = page(vm);
    if p.doc.has_state(option, state::CHECKED) || drag::disabled_at_option(p, option).is_some() {
        return;
    }
    p.forms.set_selected(&mut p.doc, option, true);
    p.forms.touch(&mut p.doc, n);
    p.control_changed(n);
    tell_both(vm, n);
}

/// The option that a key leads to.
pub(crate) fn next_option(p: &Page, n: NodeId, from: Option<usize>, name: &str, page: usize) -> Option<usize> {
    let all = forms::options(&p.doc, n);
    let usable = |i: &usize| drag::disabled_at_option(p, all[*i]).is_none();
    let last = all.len().checked_sub(1)?;
    let at = from.unwrap_or(0);
    match name {
        "ArrowDown" | "ArrowRight" if from.is_none() => (0..=last).find(usable),
        "ArrowDown" | "ArrowRight" => (at + 1..=last).find(usable),
        "ArrowUp" | "ArrowLeft" => (0..at).rev().find(usable),
        "Home" => (0..=last).find(usable),
        "End" => (0..=last).rev().find(usable),
        "PageDown" => (at..=(at + page).min(last)).rev().find(usable).or_else(|| (at..=last).find(usable)),
        "PageUp" => (at.saturating_sub(page)..=at).find(usable),
        _ => None,
    }
}

fn select_key(vm: &mut Vm, n: NodeId, k: &Key) -> bool {
    let p = page(vm);
    let m = k.modifiers;
    let name = &k.key[..];
    let is_list = forms::rows(&p.doc, n) > 1 || forms::is_multiple(&p.doc, n);
    if !is_list && (m.alt && matches!(name, "ArrowDown" | "ArrowUp") || name == "F4") {
        popup::toggle(vm, n);
        return true;
    }
    let all = forms::options(&p.doc, n);
    if is_list && m.command() && name.eq_ignore_ascii_case("a") && forms::is_multiple(&p.doc, n) && !all.is_empty() {
        drag::choose_range(p, n, 0, all.len() - 1);
        tell_both(vm, n);
        return true;
    }
    if m.any() {
        return false;
    }
    let chosen = |p: &Page| all.iter().position(|o| p.doc.has_state(*o, state::CHECKED));
    let active = p.forms.get(n).and_then(|c| c.active).and_then(|a| all.iter().position(|o| *o == a));
    let from = if is_list { active.or(chosen(p)) } else { chosen(p) };
    let rows = if is_list { forms::rows(&p.doc, n).max(2) - 1 } else { 3 };
    let known = ["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight", "Home", "End", "PageDown", "PageUp"];
    if !known.contains(&name) {
        return false;
    }
    let Some(to) = next_option(p, n, from, name, rows) else { return true };
    if !is_list {
        choose(vm, n, all[to]);
        return true;
    }
    let anchor = if m.shift && forms::is_multiple(&p.doc, n) { chosen(p).unwrap_or(to) } else { to };
    // Extending goes from the end that does not move.
    let anchor = if m.shift && active.is_some_and(|a| a < anchor || Some(a) == chosen(p)) {
        all.iter().rposition(|o| p.doc.has_state(*o, state::CHECKED)).unwrap_or(anchor)
    } else {
        anchor
    };
    drag::choose_range(p, n, anchor, to);
    p.forms.control(n).active = Some(all[to]);
    show_option(p, n, all[to]);
    tell_both(vm, n);
    true
}

/// Scrolls an open list to an option.
fn show_option(p: &mut Page, n: NodeId, option: NodeId) {
    p.update_layout();
    let Some(i) = forms::look::list_rows(&p.doc, n).iter().position(|r| r.0 == option) else { return };
    let (Some(style), Some(size)) = (p.styler.style(n), field_size(p, n)) else { return };
    let h = p.forms.row_height(&p.doc, &p.fonts, n, style);
    let y = i as f32 * h;
    let old = p.forms.get(n).map_or(0.0, |c| c.scroll.1);
    scroll::set_inner_scroll(p, n, 0.0, old.min(y).max(y + h - size.1));
}

/// Finds an option by what is typed. Letters that follow quickly belong together.
fn type_ahead(vm: &mut Vm, n: NodeId, text: &str) {
    let p = page(vm);
    let now = p.now;
    let t = &mut p.input.typed;
    if now - t.0 > 1000.0 {
        t.1.clear();
    }
    t.0 = now;
    t.1 += &text.to_lowercase();
    let typed = t.1.clone();
    let all = forms::options(&p.doc, n);
    let open = popup::active_option(p, n);
    let from = open.or_else(|| all.iter().position(|o| p.doc.has_state(*o, state::CHECKED)));
    // The same letter several times goes through all that start with it.
    let first = typed.chars().next();
    let same = typed.chars().all(|c| Some(c) == first);
    let word = if same { first.map(String::from).unwrap_or_default() } else { typed };
    let skip = usize::from(same);
    let start = from.map_or(0, |f| f + skip);
    let hit = (0..all.len()).map(|i| (start + i) % all.len()).find(|i| {
        forms::option_label(&p.doc, all[*i]).to_lowercase().starts_with(&word)
            && drag::disabled_at_option(p, all[*i]).is_none()
    });
    let Some(i) = hit else { return };
    if open.is_some() {
        popup::go_to(p, i);
    } else if forms::rows(&p.doc, n) > 1 || forms::is_multiple(&p.doc, n) {
        drag::choose_range(p, n, i, i);
        p.forms.control(n).active = Some(all[i]);
        show_option(p, n, all[i]);
        tell_both(vm, n);
    } else {
        choose(vm, n, all[i]);
    }
}

fn range_key(vm: &mut Vm, n: NodeId, k: &Key) -> bool {
    let p = page(vm);
    if k.modifiers.any() {
        return false;
    }
    let limit = |name, or| p.doc.attribute(n, name).and_then(|v| forms::number(v)).unwrap_or(or);
    let (min, max) = (limit(names::MIN, 0.0), limit(names::MAX, 100.0));
    let step = limit(names::STEP, 1.0);
    let rtl = p.styler.style(n).is_some_and(|s| s.is_rtl());
    let forward = if rtl { -1.0 } else { 1.0 };
    let leap = ((max - min) / 10.0 / step.max(1e-9)).round().max(1.0);
    let new = match &k.key[..] {
        "ArrowUp" => p.forms.step(&mut p.doc, n, 1.0),
        "ArrowDown" => p.forms.step(&mut p.doc, n, -1.0),
        "ArrowRight" => p.forms.step(&mut p.doc, n, forward),
        "ArrowLeft" => p.forms.step(&mut p.doc, n, -forward),
        "PageUp" => p.forms.step(&mut p.doc, n, leap),
        "PageDown" => p.forms.step(&mut p.doc, n, -leap),
        "Home" => p.forms.set_value(&mut p.doc, n, &forms::write_number(min)),
        "End" => p.forms.set_value(&mut p.doc, n, &forms::write_number(max)),
        _ => return false,
    };
    if new {
        p.control_changed(n);
        tell_both(vm, n);
    }
    true
}

// ---- text -------------------------------------------------------------------------------------------------

/// Text that has been typed.
pub(crate) fn text(vm: &mut Vm, text: &str) {
    begin(vm, true);
    if std::mem::take(&mut page(vm).input.drops_text) {
        return;
    }
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    if text.is_empty() {
        return;
    }
    // Input methods and other sources of text send no single keys.
    let mut chars = text.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && !is_composing(page(vm))
    {
        let keys = Modifiers { shift: page(vm).input.keys.shift, ..Modifiers::default() };
        let k = Key { key: text.clone(), code: code_of(c), down: true, repeat: false, modifiers: keys };
        if !send(vm, "keypress", &k, c as u32) {
            return;
        }
    }
    let p = page(vm);
    let Some(n) = p.input.focus else {
        if text == " " {
            let keys = p.input.keys;
            scroll::key(p, " ", keys);
        }
        return;
    };
    match Kind::of(&p.doc, n).filter(|_| !is_disabled(&p.doc, n)) {
        Some(k) if k.is_text() => {
            if is_composing(p) {
                finish_composition(vm, n, &text);
            } else {
                let (from, to) = selection(p, n);
                replace(vm, n, from, to, &text, Act::Type, "insertText", Some(&text));
            }
        }
        Some(k) if k.is_date() => {
            for c in text.chars() {
                match c.to_digit(10) {
                    Some(d) => date(vm, n, |a, k, v, o| a.digit(k, v, o, d)),
                    None if matches!(c, '/' | '-' | '.' | ':' | ',' | ' ') => date(vm, n, |a, _, _, o| {
                        a.end_part(o);
                        false
                    }),
                    None => date(vm, n, |a, k, v, o| a.letter(k, v, o, c)),
                };
            }
        }
        Some(Kind::Select) => {
            let is_list = forms::rows(&p.doc, n) > 1 || forms::is_multiple(&p.doc, n);
            let goes_on = p.now - p.input.typed.0 < 1000.0 && !p.input.typed.1.is_empty();
            if text == " " && !goes_on {
                if !is_list {
                    popup::toggle(vm, n);
                }
            } else {
                type_ahead(vm, n, &text);
            }
        }
        _ if text == " " && !is_pressable(p, n) => {
            let keys = p.input.keys;
            scroll::key(p, " ", keys);
        }
        _ => {}
    }
}

/// Where a character is on a keyboard, as far as it can be told.
fn code_of(c: char) -> String {
    match c {
        ' ' => "Space".into(),
        '0'..='9' => format!("Digit{c}"),
        c if c.is_ascii_alphabetic() => format!("Key{}", c.to_ascii_uppercase()),
        _ => String::new(),
    }
}

fn is_composing(p: &Page) -> bool {
    p.input.focus.and_then(|n| p.forms.get(n)).is_some_and(|c| c.edit.composing.is_some())
}

fn composition(vm: &mut Vm, n: NodeId, kind: &'static str, data: &str) {
    let data = vm.str(data);
    let init = Init::new(&events::COMPOSITION, kind).bubbling().with("data", data);
    events::fire(vm, Owner::Node(n), init);
}

/// Text that an input method is still working on.
pub(crate) fn compose(vm: &mut Vm, text: &str, selected: Option<(usize, usize)>) {
    begin(vm, true);
    let p = page(vm);
    let Some(n) = p.input.focus.filter(|n| Kind::of(&p.doc, *n).is_some_and(Kind::is_text)) else { return };
    if is_read_only(p, n) {
        return;
    }
    let old = p.forms.control(n).edit.composing;
    if old.is_none() && text.is_empty() {
        return;
    }
    if old.is_none() {
        composition(vm, n, "compositionstart", "");
    }
    let (from, to) = match old {
        Some(r) => r,
        None => selection(page(vm), n),
    };
    composition(vm, n, "compositionupdate", text);
    page(vm).forms.control(n).edit.composing = Some((from, to));
    replace(vm, n, from, to, text, Act::Type, "insertCompositionText", Some(text));
    let p = page(vm);
    let len = p.forms.value(&p.doc, n).len();
    let e = &mut p.forms.control(n).edit;
    if text.is_empty() {
        e.composing = None;
        composition(vm, n, "compositionend", "");
        return;
    }
    let end = (from + text.len()).min(len);
    let (a, b) = selected.unwrap_or((text.len(), text.len()));
    e.select((from + a).min(end), (from + b).min(end));
    e.composing = Some((from, end));
    page(vm).needs_paint = true;
}

/// The text of an input method is what the user wants.
fn finish_composition(vm: &mut Vm, n: NodeId, text: &str) {
    let Some((from, to)) = page(vm).forms.control(n).edit.composing else { return };
    replace(vm, n, from, to, text, Act::Type, "insertCompositionText", Some(text));
    page(vm).forms.control(n).edit.composing = None;
    page(vm).needs_paint = true;
    composition(vm, n, "compositionend", text);
}

/// Ends the work of an input method and keeps what is there.
pub(super) fn end_composition(vm: &mut Vm) {
    let p = page(vm);
    let Some(n) = p.input.focus else { return };
    let Some((from, to)) = p.forms.get(n).and_then(|c| c.edit.composing) else { return };
    p.forms.control(n).edit.composing = None;
    p.needs_paint = true;
    let text = p.forms.value(&p.doc, n).get(from..to).unwrap_or("").to_string();
    composition(vm, n, "compositionend", &text);
}

// ---- the clipboard -------------------------------------------------------------------------------------------

/// Sends an event about the clipboard. Returns whether the browser shall go on, and the
/// object with the data.
fn clip(vm: &mut Vm, kind: &'static str, text: &str) -> (bool, Value) {
    let p = page(vm);
    let n = match p.input.focus {
        Some(n) => n,
        None => p.js.selection.range().and_then(|r| p.doc.parent_element(r.0.node)).unwrap_or_else(|| target(p)),
    };
    if !events::is_heard(vm, Owner::Node(n), kind) {
        return (true, Value::NULL);
    }
    let made = window::own(vm, "DataTransfer").and_then(|c| vm.construct(c, &[], c));
    let Ok(data) = made else { return (true, Value::NULL) };
    let slot = vm.protect(data);
    if !text.is_empty() {
        let (name, text) = (name_value(vm, "text/plain"), vm.str(text));
        let _ = vm.invoke(data, "setData", &[name, text]);
    }
    let init = Init::new(&events::CLIPBOARD, kind).bubbling().cancelable().with("clipboardData", data);
    let ok = events::fire(vm, Owner::Node(n), init);
    vm.unprotect(slot);
    (ok, data)
}

/// Does something by its name, for keys and for scripts.
pub(crate) fn command(vm: &mut Vm, name: &str) -> bool {
    let p = page(vm);
    p.now = p.now.max(p.time());
    let field = p.input.focus.filter(|n| Kind::of(&p.doc, *n).is_some_and(Kind::is_text));
    match name {
        "copy" | "cut" => {
            let is_cut = name == "cut";
            let text = match field {
                // Nobody gets to know a password.
                Some(n) if Kind::of(&p.doc, n) == Some(Kind::Password) => return false,
                Some(n) => {
                    let (a, b) = selection(p, n);
                    p.forms.value(&p.doc, n)[a..b].to_string()
                }
                None => p.selected_text(),
            };
            let (ok, data) = clip(vm, if is_cut { "cut" } else { "copy" }, "");
            if !ok {
                // The page has put something else there.
                let slot = vm.protect(data);
                let kind = name_value(vm, "text/plain");
                let own = vm.invoke(data, "getData", &[kind]).and_then(|v| vm.to_text(v)).unwrap_or_default();
                vm.unprotect(slot);
                if !own.is_empty() {
                    page(vm).out.push_back(Event::Copy(own));
                }
                return true;
            }
            if text.is_empty() {
                return false;
            }
            page(vm).out.push_back(Event::Copy(text));
            if let Some(n) = field.filter(|_| is_cut) {
                let (a, b) = selection(page(vm), n);
                replace(vm, n, a, b, "", Act::Other, "deleteByCut", None);
            }
            true
        }
        "paste" => {
            p.out.push_back(Event::Paste);
            true
        }
        "selectall" => {
            match field {
                Some(n) => {
                    let len = p.forms.value(&p.doc, n).len();
                    p.forms.control(n).edit.select(0, len);
                    selected(vm, n, true);
                }
                None => {
                    let n = target(p);
                    let init = Init::new(&events::EVENT, "selectstart").bubbling().cancelable();
                    if !events::fire(vm, Owner::Node(n), init) {
                        return true;
                    }
                    let p = page(vm);
                    p.update_layout();
                    let at = Edge::start(Document::ROOT);
                    let (a, b) = (p.step(at, Unit::All, false), p.step(at, Unit::All, true));
                    p.select(Some((a, b)));
                }
            }
            true
        }
        "undo" | "redo" => field.is_some_and(|n| history(vm, n, name == "undo")),
        "delete" => match field {
            Some(n) => {
                let (a, b) = selection(p, n);
                let text = p.forms.value(&p.doc, n);
                let a = if a == b { before_caret(&text, a) } else { a };
                replace(vm, n, a, b, "", Act::Other, "deleteContentBackward", None)
            }
            None => false,
        },
        _ => false,
    }
}

/// Puts text where the focus is, for scripts.
pub(crate) fn insert(vm: &mut Vm, text: &str) -> bool {
    let p = page(vm);
    let field = p.input.focus.filter(|n| Kind::of(&p.doc, *n).is_some_and(Kind::is_text));
    let Some(n) = field else { return false };
    let (a, b) = selection(p, n);
    replace(vm, n, a, b, text, Act::Other, "insertText", Some(text))
}

/// The content of the clipboard has arrived.
pub(crate) fn paste(vm: &mut Vm, text: &str) {
    begin(vm, true);
    if window::give_clipboard(vm, text) {
        return;
    }
    if !clip(vm, "paste", text).0 {
        return;
    }
    let p = page(vm);
    let Some(n) = p.input.focus else { return };
    match Kind::of(&p.doc, n) {
        Some(k) if k.is_text() => {
            let (a, b) = selection(p, n);
            replace(vm, n, a, b, text, Act::Other, "insertFromPaste", Some(text));
        }
        Some(k) if k.is_date() && !is_read_only(p, n) && dates::parse(k, text.trim()).is_some() => {
            if p.forms.set_value(&mut p.doc, n, text.trim()) {
                p.control_changed(n);
                tell_both(vm, n);
            }
        }
        _ => {}
    }
}

/// Tells the application where text is entered.
pub(super) fn tell_place(p: &mut Page) {
    let field = p
        .input
        .focus
        .filter(|n| !p.input.is_away && Kind::of(&p.doc, *n).is_some_and(Kind::is_text) && !is_read_only(p, *n));
    let new = field.and_then(|n| {
        let k = Kind::of(&p.doc, n)?;
        let b = p.box_of(n)?;
        let c = p.layout.placed(b)?.fragment.content_area();
        let style = p.styler.style(n)?;
        let f = p.forms.field(&p.doc, &p.fonts, n, style, field_size(p, n)?, &p.shared.config.language)?;
        let e = p.forms.get(n).map(|c| (c.edit.focus, c.edit.later)).unwrap_or_default();
        let o = if f.is_password { count_to(&p.forms.value(&p.doc, n), e.0) * '•'.len_utf8() } else { e.0 };
        let (x, y, h) = f.block.caret(o, e.1);
        let at = p.bounds(n);
        let caret = [at.x + c.x0.f() + f.x + x, at.y + c.y0.f() + f.y + y, 1.0, h];
        let kind = p.doc.attribute(n, tb_dom::Atom::new("inputmode")).map_or(k.name(), |m| m).to_string();
        Some(TextInput { caret, kind, multiline: k == Kind::Area })
    });
    if new != p.input.told {
        p.input.told = new.clone();
        p.out.push_back(Event::TextInput(new));
    }
}
