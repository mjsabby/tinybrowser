//! Scrolling with the wheel and with keys.

use super::{Modifiers, Point, PointerEvent, PointerPhase, begin};
use crate::forms::{self, Kind};
use crate::js::events::{self, Owner};
use crate::page::{Page, page};
use crate::popup;
use tb_css::types::{Overflow, Overscroll};
use tb_dom::{Document, NodeId};
use tb_js::{Value, Vm};
use tb_layout::BoxId;

/// What the wheel has scrolled goes on to be scrolled for a while.
pub(super) struct Latch {
    time: f64,
    at: (f32, f32),
    id: BoxId,
}

const LATCH: f64 = 300.0;
/// Steps of a wheel are at least as long as this and are made visible.
const STEP: f32 = 40.0;

/// Turns the wheel. Returns whether anything has used it.
pub(crate) fn wheel(vm: &mut Vm, at: (f32, f32), by: (f32, f32), keys: Modifiers) -> bool {
    let was = page(vm).input.by_keyboard;
    begin(vm, was);
    let p = page(vm);
    p.input.keys = keys;
    popup::hide_tip(p);
    if popup::wheel(vm, at, by.1) {
        return true;
    }
    let p = page(vm);
    let Some(hit) = p.hit(at.0, at.1) else { return false };
    let by = if keys.shift && by.0 == 0.0 && !super::IS_APPLE { (by.1, 0.0) } else { by };
    if events::is_heard(vm, Owner::Node(hit.node), "wheel") {
        let e = PointerEvent { modifiers: keys, ..PointerEvent::mouse(PointerPhase::Move, at.0, at.1) };
        let m = Point { buttons: page(vm).input.buttons, ..Point::new(&e) };
        let init = m.init(vm, &events::WHEEL, "wheel", None).bubbling().cancelable();
        let init = init.with("deltaX", Value::num(by.0 as f64)).with("deltaY", Value::num(by.1 as f64));
        if !events::fire(vm, Owner::Node(hit.node), init) {
            return true;
        }
    }
    // With this key the page is meant to become larger or smaller, which is up to the
    // application.
    if keys.control {
        return false;
    }
    let p = page(vm);
    p.update_layout();
    let smooth = by.0.abs().max(by.1.abs()) >= STEP && !p.styler.device().reduced_motion;
    if let Some(l) = p.input.latch.as_ref().filter(|l| p.now - l.time < LATCH && l.at == at)
        && p.layout.tree.exists(l.id)
    {
        let id = l.id;
        p.input.latch = Some(Latch { time: p.now, at, id });
        scroll_box(p, id, by, smooth);
        return true;
    }
    if Kind::of(&p.doc, hit.node).is_some() && scroll_inside(p, hit.node, by) {
        return true;
    }
    match from_box(p, hit.id, by, smooth) {
        Some(id) => {
            p.input.latch = Some(Latch { time: p.now, at, id });
            true
        }
        None => false,
    }
}

/// How the user can scroll a box: across and down.
fn ways(p: &Page, id: BoxId) -> (bool, bool) {
    let can = |o: Overflow| !matches!(o, Overflow::Hidden | Overflow::Clip);
    let (x, y) = p.geometry(|g| if g.scrolls(id) { g.overflow(id) } else { (Overflow::Hidden, Overflow::Hidden) });
    (can(x), can(y))
}

/// Scrolls a box if it is not at its end yet.
fn scroll_box(p: &mut Page, id: BoxId, by: (f32, f32), smooth: bool) -> bool {
    let node = if id == BoxId::VIEW { Document::ROOT } else { p.layout.tree.get(id).node };
    let (across, down) = ways(p, id);
    let by = (if across { by.0 } else { 0.0 }, if down { by.1 } else { 0.0 });
    let old = p.scroll_target(node);
    let range = p.scroll_range(node);
    let to = ((old.0 + by.0).clamp(0.0, range.0), (old.1 + by.1).clamp(0.0, range.1));
    if (to.0 - old.0).abs() < 0.01 && (to.1 - old.1).abs() < 0.01 {
        return false;
    }
    p.scroll_to(node, to.0, to.1, smooth);
    true
}

/// Scrolls a box or, if it is at its end, the next one around it. Returns the one that has
/// moved.
pub(super) fn from_box(p: &mut Page, id: BoxId, by: (f32, f32), smooth: bool) -> Option<BoxId> {
    let mut id = id;
    if !p.geometry(|g| g.scrolls(id)) {
        id = p.geometry(|g| g.scroller_of(id));
    }
    loop {
        if scroll_box(p, id, by, smooth) {
            return Some(id);
        }
        if id == BoxId::VIEW {
            return None;
        }
        // An element can keep others from being scrolled in its place.
        let b = &p.layout.tree.get(id).style.behavior;
        let (stops_x, stops_y) = (b.overscroll_x != Overscroll::Auto, b.overscroll_y != Overscroll::Auto);
        if by.1 != 0.0 && stops_y || by.0 != 0.0 && stops_x {
            return None;
        }
        id = p.geometry(|g| g.scroller_of(id));
    }
}

/// The offset of what is in a control, and the size of all of it.
pub(crate) fn inner_scroll(p: &Page, n: NodeId) -> Option<((f32, f32), (f32, f32))> {
    let k = Kind::of(&p.doc, n)?;
    let placed = p.layout.placed(p.box_of(n)?)?;
    let style = p.styler.style(n)?;
    let size = placed.fragment.content_area().size();
    let size = (size.w.f(), size.h.f());
    let at = p.forms.get(n).map_or((0.0, 0.0), |c| c.scroll);
    if k.is_text() {
        let f = p.forms.field(&p.doc, &p.fonts, n, style, size, &p.shared.config.language)?;
        return Some((at, (f.block.width(), f.block.height())));
    }
    if k == Kind::Select && (forms::rows(&p.doc, n) > 1 || forms::is_multiple(&p.doc, n)) {
        let h = p.forms.row_height(&p.doc, &p.fonts, n, style);
        return Some((at, (size.0, h * forms::look::list_rows(&p.doc, n).len() as f32)));
    }
    None
}

pub(crate) fn set_inner_scroll(p: &mut Page, n: NodeId, x: f32, y: f32) {
    let Some((old, all)) = inner_scroll(p, n) else { return };
    let Some(placed) = p.box_of(n).and_then(|b| p.layout.placed(b)) else { return };
    let size = placed.fragment.content_area().size();
    let to = (x.clamp(0.0, (all.0 - size.w.f()).max(0.0)), y.clamp(0.0, (all.1 - size.h.f()).max(0.0)));
    if to != old {
        p.forms.control(n).scroll = to;
        p.needs_paint = true;
        crate::js::fire_later_once(p, n, "scroll");
    }
}

/// Scrolls the text in a field or the options of a list. Returns whether it has moved.
pub(super) fn scroll_inside(p: &mut Page, n: NodeId, by: (f32, f32)) -> bool {
    let Some((old, _)) = inner_scroll(p, n) else { return false };
    if Kind::of(&p.doc, n).is_some_and(|k| k != Kind::Area && k != Kind::Select) {
        return false;
    }
    set_inner_scroll(p, n, old.0 + by.0, old.1 + by.1);
    inner_scroll(p, n).is_some_and(|s| s.0 != old)
}

/// Scrolls the page with a key. Returns whether it is one for that.
pub(super) fn key(p: &mut Page, name: &str, keys: Modifiers) -> bool {
    if keys.alt || keys.meta && !super::IS_APPLE {
        return false;
    }
    p.update_layout();
    let from = p.input.focus.or(p.input.start.filter(|s| p.doc.node(*s).connected));
    let id = from.and_then(|n| p.box_of(n)).unwrap_or(BoxId::VIEW);
    let mut id = if p.geometry(|g| g.scrolls(id)) { id } else { p.geometry(|g| g.scroller_of(id)) };
    let port = p.scrollport(id);
    let far = 1e7;
    // A little of what was seen before stays in sight.
    let leap = (port.h * 0.875).max(1.0);
    let by = match name {
        "ArrowUp" => (0.0, -40.0),
        "ArrowDown" => (0.0, 40.0),
        "ArrowLeft" => (-40.0, 0.0),
        "ArrowRight" => (40.0, 0.0),
        "PageUp" => (0.0, -leap),
        "PageDown" => (0.0, leap),
        "Home" => (0.0, -far),
        "End" => (0.0, far),
        " " if keys.shift => (0.0, -leap),
        " " => (0.0, leap),
        _ => return false,
    };
    let smooth = !p.styler.device().reduced_motion;
    // The window moves if nothing around the focus can.
    let range = p.geometry(|g| g.scroll_range(id));
    if range == (0.0, 0.0) {
        id = BoxId::VIEW;
    }
    from_box(p, id, by, smooth).is_some()
}
