//! Fingers: they press, scroll and hold things.

use super::mouse::{cross, settle_capture};
use super::{Point, PointerEvent, PointerPhase, clicks, disabled_at, drag, keys, scroll, with_keys};
use crate::forms::Kind;
use crate::forms::edit::Unit;
use crate::js::events::{self, Init, Owner};
use crate::js::{html, window, wrap};
use crate::page::{Page, page};
use crate::popup;
use tb_css::types::text::TouchAction;
use tb_dom::{NodeId, names, state};
use tb_js::{Value, Vm};
use tb_layout::BoxId;

/// How far a finger can move before it is more than a tap.
const SLOP: f32 = 10.0;
/// How long a finger has to stay for the menu.
const HOLD: f64 = 500.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    /// Not known yet.
    Open,
    /// It scrolls the page.
    Pan,
    /// The page takes care of it, or it means nothing any more.
    Taken,
    /// It moves something by itself, such as a slider.
    Drag,
}

pub(crate) struct Finger {
    /// The number that the application has given it.
    id: i32,
    pub pointer: i32,
    target: NodeId,
    id_of_box: BoxId,
    start: (f32, f32),
    last: (f32, f32),
    time: f64,
    what: What,
    is_first: bool,
    /// It has been told that it may not scroll by a listener for the start.
    is_prevented: bool,
    was_moved: bool,
    /// There were others at the same time, so that it was no tap.
    was_one_of_many: bool,
    /// The latest movements, for going on when the finger is lifted.
    trail: Vec<(f64, f32, f32)>,
    actions: u8,
}

impl Finger {
    /// When it has been held for long enough.
    pub fn press_at(&self) -> Option<f64> {
        (self.what == What::Open && !self.was_moved && !self.was_one_of_many).then_some(self.time + HOLD)
    }
}

/// Scrolling that goes on by itself.
pub(crate) struct Fling {
    id: BoxId,
    speed: (f32, f32),
    time: f64,
}

/// What `touch-action` leaves to the browser, for an element and everything around it.
fn actions_at(p: &Page, n: NodeId) -> u8 {
    let all = [n].into_iter().chain(p.doc.ancestors(n));
    all.filter_map(|a| p.styler.style(a)).fold(TouchAction::AUTO.0, |bits, s| bits & s.behavior.touch_action.0)
}

fn touch_value(vm: &mut Vm, class: Value, f: (i32, NodeId, (f32, f32))) -> Value {
    let o = vm.new_object();
    let slot = vm.protect(Value::object(o));
    let target = wrap(vm, f.1);
    let scroll = page(vm).scroll_offset(tb_dom::Document::ROOT);
    let (x, y) = f.2;
    let init = Value::object(o);
    for (name, v) in [
        ("identifier", Value::int(f.0)),
        ("target", target),
        ("clientX", Value::num(x as f64)),
        ("clientY", Value::num(y as f64)),
        ("screenX", Value::num(x as f64)),
        ("screenY", Value::num(y as f64)),
        ("pageX", Value::num((x + scroll.0) as f64)),
        ("pageY", Value::num((y + scroll.1) as f64)),
    ] {
        let _ = vm.set_str(init, name, v);
    }
    let made = vm.construct(class, &[init], class).unwrap_or(Value::NULL);
    vm.unprotect(slot);
    made
}

/// Sends an event about a finger. Returns false if it was prevented.
fn tell(vm: &mut Vm, i: usize, kind: &'static str, cancelable: bool) -> bool {
    let f = &page(vm).input.fingers[i];
    let (target, id) = (f.target, f.id);
    if page(vm).doc.element(target).is_none() || !events::is_heard(vm, Owner::Node(target), kind) {
        return true;
    }
    let Ok(class) = window::own(vm, "Touch") else { return true };
    let is_end = kind == "touchend" || kind == "touchcancel";
    let all: Vec<(i32, NodeId, (f32, f32))> = page(vm).input.fingers.iter().map(|f| (f.id, f.target, f.last)).collect();
    let slot = vm.protect(class);
    let list = |vm: &mut Vm, keep: &dyn Fn(&(i32, NodeId, (f32, f32))) -> bool| {
        let made: Vec<Value> = all.iter().filter(|f| keep(f)).map(|f| touch_value(vm, class, *f)).collect();
        let v = vm.new_array(made);
        vm.protect(v);
        v
    };
    let touches = list(vm, &|f| !is_end || f.0 != id);
    let own = list(vm, &|f| f.1 == target && (!is_end || f.0 != id));
    let changed = list(vm, &|f| f.0 == id);
    let mut init = with_keys(Init::new(&events::TOUCH, kind), page(vm).input.keys)
        .bubbling()
        .with("touches", touches)
        .with("targetTouches", own)
        .with("changedTouches", changed);
    init.cancelable = cancelable;
    let ok = events::fire(vm, Owner::Node(target), init);
    vm.unprotect(slot);
    ok
}

fn point(f: &Finger, e: &PointerEvent) -> Point {
    let mut m = Point::new(e);
    (m.id, m.is_first) = (f.pointer, f.is_first);
    if m.pressure == 0.0 && e.phase != PointerPhase::Up {
        m.pressure = 1.0;
    }
    m
}

pub(super) fn event(vm: &mut Vm, e: &PointerEvent) -> bool {
    match e.phase {
        PointerPhase::Down => down(vm, e),
        PointerPhase::Move => moved(vm, e),
        PointerPhase::Up => up(vm, e, true),
        PointerPhase::Cancel | PointerPhase::Leave => up(vm, e, false),
    }
}

fn down(vm: &mut Vm, e: &PointerEvent) -> bool {
    let p = page(vm);
    p.input.fling = None;
    // The mouse is nowhere for now.
    p.input.at = None;
    popup::hide_tip(p);
    if popup::pressed(vm, e.x, e.y) {
        let p = page(vm);
        let taken = Finger { what: What::Drag, ..finger(p, e, tb_dom::Document::ROOT, BoxId::VIEW) };
        p.input.fingers.push(taken);
        return true;
    }
    let p = page(vm);
    let Some(hit) = p.hit(e.x, e.y) else { return false };
    let target = hit.node;
    let f = finger(p, e, target, hit.id);
    let pointer = f.pointer;
    let m = Point { button: 0, buttons: 1, ..point(&f, e) };
    p.input.fingers.push(f);
    let i = p.input.fingers.len() - 1;
    if i > 0 {
        p.input.fingers.iter_mut().for_each(|f| f.was_one_of_many = true);
    }
    if i == 0 {
        p.set_chain(None, Some(target), state::ACTIVE);
        p.input.active = Some(target);
    }
    cross(vm, None, Some(target), &m, false);
    let ok = m.fire(vm, target, "pointerdown", None);
    // A finger belongs to the element that it has met.
    page(vm).input.captures.entry(pointer).or_insert(target);
    let p = page(vm);
    p.input.pressed_in = html::pressed_at(p, target, (e.x, e.y));
    let started = tell(vm, i, "touchstart", true);
    let Some(f) = page(vm).input.fingers.get_mut(i) else { return true };
    f.is_prevented = !started;
    if !started {
        f.what = What::Taken;
    }
    // Sliders follow the finger.
    let p = page(vm);
    let is_slider = Kind::of(&p.doc, target) == Some(Kind::Range) && disabled_at(&p.doc, target).is_none();
    if ok && started && is_slider {
        p.input.fingers[i].what = What::Drag;
        super::focus::move_to(vm, Some(target), super::focus::How::Pointer);
        drag::press(vm, &hit, target, (e.x, e.y), 1, e.modifiers);
    }
    true
}

fn finger(p: &mut Page, e: &PointerEvent, target: NodeId, id: BoxId) -> Finger {
    p.input.next_finger += 1;
    Finger {
        id: e.id,
        // The first number belongs to the mouse.
        pointer: p.input.next_finger + 1,
        target,
        id_of_box: id,
        start: (e.x, e.y),
        last: (e.x, e.y),
        time: p.now,
        what: What::Open,
        is_first: p.input.fingers.is_empty(),
        is_prevented: false,
        was_moved: false,
        was_one_of_many: false,
        trail: vec![(p.now, e.x, e.y)],
        actions: actions_at(p, target),
    }
}

fn moved(vm: &mut Vm, e: &PointerEvent) -> bool {
    let p = page(vm);
    let now = p.now;
    let Some(i) = p.input.fingers.iter().position(|f| f.id == e.id) else { return false };
    let f = &mut p.input.fingers[i];
    let old = std::mem::replace(&mut f.last, (e.x, e.y));
    if old == (e.x, e.y) {
        return true;
    }
    f.trail.retain(|t| now - t.0 < 100.0);
    f.trail.push((now, e.x, e.y));
    let (dx, dy) = (e.x - f.start.0, e.y - f.start.1);
    let is_far = dx.abs().max(dy.abs()) > SLOP;
    let (what, target, id, actions) = (f.what, f.target, f.id_of_box, f.actions);
    let is_first_move = is_far && !f.was_moved;
    f.was_moved |= is_far;
    if target == tb_dom::Document::ROOT {
        popup::dragged(vm, e.x, e.y);
        return true;
    }
    let mut m = Point { button: -1, buttons: 1, ..point(f, e) };
    (m.dx, m.dy) = (e.x - old.0, e.y - old.1);
    if what != What::Pan {
        settle_capture(vm, &m);
        let to = page(vm).input.captured.get(&m.id).copied().unwrap_or(target);
        m.fire(vm, to, "pointermove", None);
        // Small movements are kept back, since they belong to a tap.
        if is_far || what == What::Taken || page(vm).input.fingers.len() > 1 {
            let ok = tell(vm, i, "touchmove", true);
            if !ok
                && is_first_move
                && let Some(f) = page(vm).input.fingers.get_mut(i)
            {
                f.what = What::Taken;
            }
        }
    } else {
        tell(vm, i, "touchmove", false);
    }
    let p = page(vm);
    let Some(what) = p.input.fingers.get(i).map(|f| f.what) else { return true };
    match what {
        What::Drag => drag::moved(vm, e),
        What::Open if is_far => {
            let across = dx.abs() > dy.abs();
            let bit = if across { TouchAction::PAN_X } else { TouchAction::PAN_Y };
            let others = p.input.fingers.len() > 1;
            if actions & bit == 0 || others {
                p.input.fingers[i].what = What::Taken;
                return true;
            }
            // The browser takes over: the page hears of the pointer for the last time.
            p.input.fingers[i].what = What::Pan;
            let old = p.input.active.take();
            p.set_chain(old, None, state::ACTIVE);
            let to = p.input.captured.get(&m.id).copied().unwrap_or(target);
            let m = Point { button: 0, buttons: 0, pressure: 0.0, ..m };
            m.fire(vm, to, "pointercancel", None);
            page(vm).input.captures.remove(&m.id);
            settle_capture(vm, &m);
            cross(vm, Some(target), None, &m, false);
            pan(page(vm), target, id, (-dx, -dy));
        }
        What::Pan => pan(p, target, id, (old.0 - e.x, old.1 - e.y)),
        _ => {}
    }
    true
}

fn pan(p: &mut Page, target: NodeId, id: BoxId, by: (f32, f32)) {
    p.update_layout();
    let id = if p.layout.tree.exists(id) { id } else { BoxId::VIEW };
    if Kind::of(&p.doc, target).is_some() && scroll::scroll_inside(p, target, by) {
        return;
    }
    // Both directions can belong to different boxes.
    for by in [(by.0, 0.0), (0.0, by.1)] {
        if by != (0.0, 0.0) {
            scroll::from_box(p, id, by, false);
        }
    }
}

fn up(vm: &mut Vm, e: &PointerEvent, really: bool) -> bool {
    let p = page(vm);
    let Some(i) = p.input.fingers.iter().position(|f| f.id == e.id) else { return false };
    if really {
        p.input.fingers[i].last = (e.x, e.y);
    }
    let f = &p.input.fingers[i];
    let (target, what, id) = (f.target, f.what, f.id_of_box);
    if target == tb_dom::Document::ROOT {
        p.input.fingers.remove(i);
        if really {
            popup::released(vm, e.x, e.y);
        }
        return true;
    }
    let m = Point { button: 0, buttons: 0, ..point(f, e) };
    let is_tap = really && what == What::Open && !f.was_moved && !f.was_one_of_many && p.now - f.time < HOLD;
    if what != What::Pan {
        settle_capture(vm, &m);
        let to = page(vm).input.captured.get(&m.id).copied().unwrap_or(target);
        m.fire(vm, to, if really { "pointerup" } else { "pointercancel" }, None);
        if really {
            let p = page(vm);
            let (down, up) = (p.input.pressed_in, html::pressed_at(p, target, (e.x, e.y)));
            html::dismiss(vm, down, up);
        }
        page(vm).input.captures.remove(&m.id);
        settle_capture(vm, &m);
        cross(vm, Some(target), None, &m, false);
    }
    let ended = tell(vm, i, if really { "touchend" } else { "touchcancel" }, really && what != What::Pan);
    let p = page(vm);
    if i >= p.input.fingers.len() {
        return true;
    }
    let f = p.input.fingers.remove(i);
    let old = p.input.active.take();
    p.set_chain(old, None, state::ACTIVE);
    match what {
        What::Drag if really => drag::released(vm, e),
        What::Drag => drag::cancel(vm),
        What::Pan if really => {
            // The speed of the last movements.
            let now = p.now;
            let first = f.trail.iter().find(|t| now - t.0 < 100.0);
            if let Some((t, x, y)) = first.filter(|t| now - t.0 > 5.0) {
                let time = (now - t) as f32;
                let speed = ((x - e.x) / time, (y - e.y) / time);
                if speed.0.abs().max(speed.1.abs()) > 0.15 {
                    p.update_layout();
                    let id = if p.layout.tree.exists(id) { id } else { BoxId::VIEW };
                    p.input.fling = Some(Fling { id, speed, time: now });
                }
            }
        }
        _ if is_tap && ended && !f.is_prevented => tap(vm, target, e, m),
        _ => {}
    }
    true
}

/// A finger that has just touched something is like a click.
fn tap(vm: &mut Vm, target: NodeId, e: &PointerEvent, m: Point) {
    let p = page(vm);
    if !p.doc.node(target).connected {
        return;
    }
    let near = (p.input.clicks.at.0 - e.x).abs() < 20.0 && (p.input.clicks.at.1 - e.y).abs() < 20.0;
    let count = if near && p.now - p.input.clicks.time < 400.0 { p.input.clicks.count + 1 } else { 1 };
    p.input.clicks = super::Clicks { count, time: p.now, at: (e.x, e.y), button: super::Button::Left };
    let old = p.input.hover;
    let plain = Point { button: 0, buttons: 0, pressure: 0.0, ..m };
    if old != Some(target) {
        p.input.hover = Some(target);
        p.set_chain(old, Some(target), state::HOVER);
        cross(vm, old, Some(target), &plain, true);
    }
    plain.fire(vm, target, "mousemove", None);
    let off = disabled_at(&page(vm).doc, target).is_some();
    let pressed = Point { buttons: 1, detail: count, ..plain };
    if off {
        return;
    }
    if pressed.fire(vm, target, "mousedown", None) {
        let p = page(vm);
        p.update_layout();
        let to = super::focus::focusable_at(p, target);
        super::focus::move_to(vm, to, super::focus::How::Pointer);
        if let Some(k) = Kind::of(&page(vm).doc, target)
            && let Some(hit) = page(vm).hit(e.x, e.y).filter(|_| k != Kind::Range)
        {
            // Fields get their caret, lists open.
            drag::press(vm, &hit, target, (e.x, e.y), count, e.modifiers);
            drag::released(vm, e);
        } else {
            page(vm).select(None);
        }
    }
    let plain = Point { detail: count, ..plain };
    plain.fire(vm, target, "mouseup", None);
    clicks::send(vm, target, &plain);
    if count.is_multiple_of(2) {
        plain.fire(vm, target, "dblclick", None);
    }
}

/// Fingers that are held for some time, and scrolling that goes on.
pub(super) fn go_on(vm: &mut Vm) {
    let p = page(vm);
    let now = p.now;
    let held = p.input.fingers.iter().position(|f| f.press_at().is_some_and(|t| t <= now));
    if let Some(i) = held {
        let f = &mut p.input.fingers[i];
        f.what = What::Taken;
        f.is_prevented = true;
        let (target, at, pointer) = (f.target, f.last, f.pointer);
        let e = PointerEvent::touch(f.id, PointerPhase::Down, at.0, at.1);
        let m = Point { button: 0, id: pointer, ..Point::new(&e) };
        let ok = page(vm).doc.element(target).is_none() || m.fire(vm, target, "contextmenu", None);
        let p = page(vm);
        if ok && !super::mouse::is_field(p, target) && p.is_selectable(target) {
            p.refresh_scene();
            let over_text = p.hit(at.0, at.1).is_some_and(|h| h.is_text);
            if over_text
                && !p.doc.is_element(target, names::BUTTON)
                && let Some(e) = p.text_position(at.0, at.1)
            {
                let word = drag::around(p, e, Unit::Word);
                p.select(Some(word));
            }
        } else if ok && super::mouse::is_field(p, target) {
            keys::select_word_at(vm, target, at);
        }
    }
    let p = page(vm);
    let Some(f) = &mut p.input.fling else { return };
    let time = (now - f.time) as f32;
    // Steps that are too small would not move anything, which looks like the end of the way.
    if time < 4.0 {
        return;
    }
    f.time = now;
    // It gets slower as if it were rubbing on something.
    let slower = (-time / 325.0).exp();
    let by = (f.speed.0 * 325.0 * (1.0 - slower), f.speed.1 * 325.0 * (1.0 - slower));
    f.speed = (f.speed.0 * slower, f.speed.1 * slower);
    let (id, speed) = (f.id, f.speed);
    let is_over = speed.0.abs().max(speed.1.abs()) < 0.02 || !p.layout.tree.exists(id);
    let moved = !is_over && {
        let a = by.0 != 0.0 && scroll::from_box(p, id, (by.0, 0.0), false).is_some();
        let b = by.1 != 0.0 && scroll::from_box(p, id, (0.0, by.1), false).is_some();
        a || b
    };
    if !moved {
        p.input.fling = None;
    }
}
