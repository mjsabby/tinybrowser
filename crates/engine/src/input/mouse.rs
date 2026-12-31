//! The mouse, and pens.

use super::drag::{self, Drag};
use super::focus::{self, How};
use super::{Button, Hit, Point, PointerEvent, PointerKind, PointerPhase, begin, clicks, disabled_at, touch};
use crate::config::Event;
use crate::forms::Kind;
use crate::js::html;
use crate::page::{Page, page};
use crate::popup;
use tb_css::types::{Cursor, UserSelect};
use tb_dom::{NodeId, names, state};
use tb_js::Vm;

/// The number of the mouse among the pointers.
pub(super) const MOUSE: i32 = 1;
/// Clicks within this time and distance belong together.
const DOUBLE: f64 = 500.0;
const NEAR: f32 = 5.0;

pub(crate) fn pointer(vm: &mut Vm, e: &PointerEvent) -> bool {
    begin(vm, false);
    let p = page(vm);
    p.input.keys = e.modifiers;
    if e.kind == PointerKind::Touch {
        return touch::event(vm, e);
    }
    match e.phase {
        PointerPhase::Move => moved(vm, e),
        PointerPhase::Down => {
            if p.input.at != Some((e.x, e.y)) {
                moved(vm, &PointerEvent { phase: PointerPhase::Move, ..*e });
            }
            down(vm, e)
        }
        PointerPhase::Up => {
            if p.input.at != Some((e.x, e.y)) {
                moved(vm, &PointerEvent { phase: PointerPhase::Move, ..*e });
            }
            up(vm, e)
        }
        PointerPhase::Leave => {
            leave(vm, e);
            false
        }
        PointerPhase::Cancel => {
            cancel(vm, e);
            false
        }
    }
}

/// The start of all events of the mouse.
fn point(p: &Page, e: &PointerEvent) -> Point {
    let mut m = Point::new(e);
    m.buttons = p.input.buttons;
    if m.buttons != 0 && m.pressure == 0.0 {
        m.pressure = 0.5;
    }
    m
}

/// Tells elements that they get all events of a pointer from now on, or no longer.
pub(super) fn settle_capture(vm: &mut Vm, m: &Point) {
    let i = &mut page(vm).input;
    let (want, old) = (i.captures.get(&m.id).copied(), i.captured.get(&m.id).copied());
    if want == old {
        return;
    }
    match want {
        Some(n) => i.captured.insert(m.id, n),
        None => i.captured.remove(&m.id),
    };
    if let Some(n) = old {
        m.fire(vm, n, "lostpointercapture", None);
    }
    if let Some(n) = want {
        m.fire(vm, n, "gotpointercapture", None);
    }
}

fn chain(p: &Page, n: Option<NodeId>) -> Vec<NodeId> {
    let Some(n) = n.filter(|n| p.doc.element(*n).is_some()) else { return Vec::new() };
    [n].into_iter().chain(p.doc.ancestors(n)).filter(|n| p.doc.element(*n).is_some()).collect()
}

/// Tells elements that a pointer has left them and others that it has come to them.
pub(super) fn cross(vm: &mut Vm, from: Option<NodeId>, to: Option<NodeId>, m: &Point, mouse: bool) {
    let p = page(vm);
    let (old, new) = (chain(p, from), chain(p, to));
    let from = from.filter(|n| p.doc.element(*n).is_some());
    let m = &Point { button: if mouse { 0 } else { m.button }, ..*m };
    let names: [&'static str; 4] = if mouse {
        ["mouseout", "mouseleave", "mouseover", "mouseenter"]
    } else {
        ["pointerout", "pointerleave", "pointerover", "pointerenter"]
    };
    if let Some(n) = from {
        m.fire(vm, n, names[0], to);
        for n in old.iter().filter(|n| !new.contains(n)) {
            m.fire(vm, *n, names[1], to);
        }
    }
    if let Some(n) = to {
        m.fire(vm, n, names[2], from);
        for n in new.iter().rev().filter(|n| !old.contains(n)) {
            m.fire(vm, *n, names[3], from);
        }
    }
}

/// The mouse is over another element.
fn hover(vm: &mut Vm, to: Option<NodeId>, m: &Point) {
    let p = page(vm);
    let from = p.input.hover;
    if from == to {
        return;
    }
    p.input.hover = to;
    p.set_chain(from, to, state::HOVER);
    let taken = p.input.is_taken;
    popup::hovered(p, to);
    cross(vm, from, to, m, false);
    if !taken {
        cross(vm, from, to, m, true);
    }
}

fn moved(vm: &mut Vm, e: &PointerEvent) -> bool {
    let p = page(vm);
    let old = p.input.at.replace((e.x, e.y));
    if popup::moved(vm, e.x, e.y) {
        set_cursor(page(vm), "default");
        return true;
    }
    let p = page(vm);
    if drag::is_own(p) {
        drag::moved(vm, e);
        return true;
    }
    let hit = p.hit(e.x, e.y);
    let mut m = point(p, e);
    m.button = -1;
    if let Some(old) = old {
        (m.dx, m.dy) = (e.x - old.0, e.y - old.1);
    }
    settle_capture(vm, &m);
    let p = page(vm);
    let bar = hit.and_then(|h| Some((h.owner, h.bar?)));
    if p.input.bar != bar {
        p.input.bar = bar;
        p.needs_paint = true;
    }
    let to = p.input.captured.get(&MOUSE).copied().or(hit.map(|h| h.node));
    let as_mouse = Point { button: 0, ..m };
    hover(vm, to, &m);
    if let Some(n) = to {
        m.fire(vm, n, "pointermove", None);
        if !page(vm).input.is_taken {
            as_mouse.fire(vm, n, "mousemove", None);
        }
    }
    drag::moved(vm, e);
    let p = page(vm);
    let c = cursor(p, hit.as_ref(), to);
    set_cursor(p, c);
    popup::rest(page(vm), (e.x, e.y));
    to.is_some()
}

pub(super) fn set_cursor(p: &mut Page, c: &'static str) {
    if p.input.cursor != c {
        p.input.cursor = c;
        p.out.push_back(Event::Cursor(c));
    }
}

/// The shape of the mouse pointer.
fn cursor(p: &Page, hit: Option<&Hit>, to: Option<NodeId>) -> &'static str {
    let Some(hit) = hit else { return "default" };
    match &p.input.drag {
        Drag::Page { .. } | Drag::Field { .. } => return "text",
        Drag::Corner { .. } => return "nwse-resize",
        _ => {}
    }
    if hit.is_corner {
        return "nwse-resize";
    }
    if hit.bar.is_some() {
        return "default";
    }
    let n = to.unwrap_or(hit.node);
    let Some(s) = p.styler.style(n) else { return "default" };
    match s.ink.cursor {
        Cursor::Auto if hit.is_text && s.ink.user_select != UserSelect::None => "text",
        Cursor::Auto => "default",
        c => c.name(),
    }
}

fn down(vm: &mut Vm, e: &PointerEvent) -> bool {
    let p = page(vm);
    let (button, bit) = e.button.codes();
    let was_free = p.input.buttons == 0;
    p.input.buttons |= bit;
    popup::hide_tip(p);
    if popup::pressed(vm, e.x, e.y) {
        return true;
    }
    let p = page(vm);
    let Some(hit) = p.hit(e.x, e.y) else { return false };
    let i = &mut p.input;
    // Clicks that belong together.
    let near = (i.clicks.at.0 - e.x).abs() <= NEAR && (i.clicks.at.1 - e.y).abs() <= NEAR;
    let again = near && i.clicks.button == e.button && p.now - i.clicks.time <= DOUBLE;
    let count = if again { i.clicks.count + 1 } else { 1 };
    i.clicks = super::Clicks { count, time: p.now, at: (e.x, e.y), button: e.button };
    if hit.bar.is_some() {
        drag::press_bar(p, &hit, (e.x, e.y));
        return true;
    }
    let mut m = Point { button, ..point(p, e) };
    if e.button == Button::Left {
        p.set_chain(None, Some(hit.node), state::ACTIVE);
        p.input.active = Some(hit.node);
    }
    let target = p.input.captured.get(&MOUSE).copied().unwrap_or(hit.node);
    let off = disabled_at(&p.doc, target).is_some();
    if was_free {
        p.input.is_taken = false;
        p.input.pressed = Some(target);
        let ok = m.fire(vm, target, "pointerdown", None);
        page(vm).input.is_taken = !ok;
        let p = page(vm);
        p.input.pressed_in = html::pressed_at(p, target, (e.x, e.y));
    } else {
        m.fire(vm, target, "pointermove", None);
    }
    m.detail = count;
    let ok = page(vm).input.is_taken || off || m.fire(vm, target, "mousedown", None);
    if ok && !page(vm).input.is_taken {
        if e.button != Button::Back && e.button != Button::Forward {
            let p = page(vm);
            p.update_layout();
            let to = focus::focusable_at(p, target);
            if !off {
                focus::move_to(vm, to, How::Pointer);
                if to.is_none() {
                    page(vm).input.start = Some(target);
                }
            }
        }
        if e.button == Button::Left && !off {
            drag::press(vm, &hit, target, (e.x, e.y), count, e.modifiers);
        }
    }
    if e.button == Button::Right && !off {
        let m = Point { detail: 0, ..m };
        m.fire(vm, target, "contextmenu", None);
    }
    true
}

fn up(vm: &mut Vm, e: &PointerEvent) -> bool {
    let p = page(vm);
    let (button, bit) = e.button.codes();
    let was_down = p.input.buttons & bit != 0;
    p.input.buttons &= !bit;
    let is_free = p.input.buttons == 0;
    if popup::released(vm, e.x, e.y) {
        page(vm).input.pressed = None;
        return true;
    }
    let p = page(vm);
    if drag::is_own(p) {
        let was_item = matches!(p.input.drag, Drag::Item { .. });
        drag::released(vm, e);
        if was_item {
            let p = page(vm);
            let old = p.input.active.take();
            p.set_chain(old, None, state::ACTIVE);
            p.input.pressed = None;
        }
        return true;
    }
    if !was_down {
        return false;
    }
    let hit = p.hit(e.x, e.y).map(|h| h.node);
    let mut m = Point { button, ..point(p, e) };
    let target = p.input.captured.get(&MOUSE).copied().or(hit);
    if e.button == Button::Left {
        let old = p.input.active.take();
        p.set_chain(old, None, state::ACTIVE);
    }
    let Some(target) = target else {
        drag::released(vm, e);
        if is_free {
            page(vm).input.captures.remove(&MOUSE);
            settle_capture(vm, &m);
        }
        return true;
    };
    let off = disabled_at(&p.doc, target).is_some();
    m.fire(vm, target, if is_free { "pointerup" } else { "pointermove" }, None);
    if is_free {
        // Popovers go away as soon as something else is used.
        let p = page(vm);
        let (down, up) = (p.input.pressed_in, html::pressed_at(p, target, (e.x, e.y)));
        html::dismiss(vm, down, up);
    }
    let i = &mut page(vm).input;
    let count = if i.clicks.button == e.button { i.clicks.count } else { 1 };
    m.detail = count;
    let taken = i.is_taken;
    if !taken && !off {
        m.fire(vm, target, "mouseup", None);
    }
    drag::released(vm, e);
    if is_free {
        let i = &mut page(vm).input;
        i.captures.remove(&MOUSE);
        i.is_taken = false;
        settle_capture(vm, &Point { detail: 0, ..m });
    }
    // The click belongs to what both have in common.
    let p = page(vm);
    let start = p.input.pressed;
    if is_free {
        p.input.pressed = None;
    }
    let both = start.filter(|s| p.doc.node(*s).connected).and_then(|s| {
        let new = chain(p, Some(target));
        chain(p, Some(s)).into_iter().find(|n| new.contains(n))
    });
    if let Some(n) = both.filter(|n| disabled_at(&page(vm).doc, *n).is_none()) {
        if e.button == Button::Left {
            clicks::send(vm, n, &m);
            if count.is_multiple_of(2) {
                m.fire(vm, n, "dblclick", None);
            }
        } else if m.fire(vm, n, "auxclick", None) && e.button == Button::Middle {
            clicks::middle(vm, n);
        }
    }
    // The mouse may be over something else now that nobody holds on to it.
    let p = page(vm);
    let now = p.hit(e.x, e.y).map(|h| h.node);
    if is_free {
        hover(vm, now, &Point { detail: 0, ..m });
    }
    true
}

fn leave(vm: &mut Vm, e: &PointerEvent) {
    let p = page(vm);
    p.input.at = None;
    popup::hide_tip(p);
    if p.input.bar.take().is_some() {
        p.needs_paint = true;
    }
    if p.input.captured.contains_key(&MOUSE) {
        return;
    }
    let m = point(p, e);
    hover(vm, None, &Point { button: -1, ..m });
}

fn cancel(vm: &mut Vm, e: &PointerEvent) {
    let p = page(vm);
    let m = point(p, e);
    let old = p.input.active.take();
    p.set_chain(old, None, state::ACTIVE);
    (p.input.buttons, p.input.pressed, p.input.is_taken) = (0, None, false);
    if let Some(n) = p.input.captured.get(&MOUSE).copied().or(p.input.hover) {
        m.fire(vm, n, "pointercancel", None);
    }
    drag::cancel(vm);
    page(vm).input.captures.remove(&MOUSE);
    settle_capture(vm, &m);
}

/// What is under the mouse can be something else after the page has changed.
pub(super) fn after_layout(vm: &mut Vm) {
    let p = page(vm);
    let Some((x, y)) = p.input.at else { return };
    if !p.needs_paint || p.input.buttons != 0 || p.input.popup.as_ref().is_some_and(|o| o.covers(x, y)) {
        return;
    }
    let hit = p.hit(x, y);
    let to = p.input.captured.get(&MOUSE).copied().or(hit.map(|h| h.node));
    let e = PointerEvent { modifiers: p.input.keys, ..PointerEvent::mouse(PointerPhase::Move, x, y) };
    if to != p.input.hover {
        let m = Point { button: -1, ..point(p, &e) };
        hover(vm, to, &m);
    }
    let p = page(vm);
    let c = cursor(p, hit.as_ref(), to);
    set_cursor(p, c);
    p.update_layout();
}

/// Whether text is entered in an element.
pub(super) fn is_field(p: &Page, n: NodeId) -> bool {
    Kind::of(&p.doc, n).is_some_and(|k| k.is_text())
}

/// The link around a node.
pub(super) fn link_at(p: &Page, n: NodeId) -> Option<NodeId> {
    let d = &p.doc;
    [n].into_iter().chain(d.ancestors(n)).find(|a| {
        d.element(*a).is_some_and(|e| (e.name == names::A || e.name == names::AREA) && html::link_url(p, *a).is_some())
    })
}
