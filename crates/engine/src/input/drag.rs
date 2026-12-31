//! What goes on while a button of the mouse is held down: selecting text, moving sliders and
//! handles, and carrying elements elsewhere.

use super::keys::{self, field_offset};
use super::{Hit, Point, PointerEvent, PointerPhase, scroll, tell};
use crate::forms::edit::{Unit, reach};
use crate::forms::look::thumb_width;
use crate::forms::{self, Kind};
use crate::js::events::{self, Init, Owner};
use crate::js::html::is_block;
use crate::js::range::Edge;
use crate::js::window;
use crate::page::{Page, page};
use crate::popup;
use std::cmp::Ordering;
use tb_css::types::Resize;
use tb_dom::{NodeId, names, state};
use tb_gfx::{IRect, Image, pt};
use tb_js::{Marker, Value, Vm};
use tb_layout::BoxId;
use tb_unicode::word_at;

#[derive(Default)]
pub(crate) enum Drag {
    #[default]
    None,
    /// Selects text in a field, starting with a range.
    Field {
        node: NodeId,
        unit: Unit,
        from: (usize, usize),
    },
    /// Selects text of the page.
    Page {
        unit: Unit,
        from: (Edge, Edge),
    },
    /// Moves a slider, which has been taken at a distance from its middle.
    Slider {
        node: NodeId,
        grab: f32,
        is_new: bool,
    },
    /// Chooses options of an open list.
    List {
        node: NodeId,
        from: usize,
        is_new: bool,
    },
    Bar {
        node: NodeId,
        id: BoxId,
        vertical: bool,
        grab: f32,
    },
    /// Changes the size of an element.
    Corner {
        node: NodeId,
        size: (f32, f32),
        at: (f32, f32),
    },
    /// Something that can be carried away, as soon as the mouse has moved far enough.
    Ready {
        node: NodeId,
        at: (f32, f32),
    },
    /// An element is on its way to another place.
    Item {
        node: NodeId,
        data: Value,
        over: Option<NodeId>,
        is_welcome: bool,
        picture: Option<(Image, (f32, f32))>,
    },
}

impl Drag {
    pub fn trace(&self, m: &mut Marker) {
        if let Drag::Item { data, .. } = self {
            m.mark(*data);
        }
    }

    pub fn forget(&mut self, n: NodeId) {
        let is_it = match self {
            Drag::Field { node, .. }
            | Drag::Slider { node, .. }
            | Drag::List { node, .. }
            | Drag::Bar { node, .. }
            | Drag::Corner { node, .. }
            | Drag::Ready { node, .. } => *node == n,
            Drag::Item { over, .. } => {
                if *over == Some(n) {
                    *over = None;
                }
                false
            }
            _ => false,
        };
        if is_it {
            *self = Drag::None;
        }
    }

    pub fn bar(&self) -> Option<(NodeId, bool)> {
        match self {
            Drag::Bar { node, vertical, .. } => Some((*node, *vertical)),
            _ => None,
        }
    }

    /// Whether something has to be scrolled since the mouse is outside of it.
    pub fn scrolls(&self, p: &Page) -> bool {
        matches!(self, Drag::Page { .. } | Drag::Field { .. } | Drag::List { .. }) && beyond(p) != (0.0, 0.0)
    }
}

/// Whether the page does not hear of the mouse meanwhile.
pub(super) fn is_own(p: &Page) -> bool {
    matches!(p.input.drag, Drag::Bar { .. } | Drag::Corner { .. } | Drag::Item { .. })
}

// ---- pressing ------------------------------------------------------------------------------------

pub(super) fn press(vm: &mut Vm, hit: &Hit, target: NodeId, at: (f32, f32), count: u32, keys: super::Modifiers) {
    let p = page(vm);
    let d = &p.doc;
    p.input.drag = Drag::None;
    if hit.is_corner {
        let b = p.box_of(hit.owner).and_then(|b| p.layout.placed(b));
        let size = b.map_or((0.0, 0.0), |b| (b.fragment.size.w.f(), b.fragment.size.h.f()));
        p.input.drag = Drag::Corner { node: hit.owner, size, at };
        return;
    }
    // The rows of a list belong to it.
    let target = forms::select_of(d, target).unwrap_or(target);
    match Kind::of(d, target) {
        Some(k) if k.is_text() => return press_field(vm, target, at, count, keys.shift),
        Some(k) if k.is_date() => return press_date(vm, target, at),
        Some(Kind::Range) => {
            let grab = grab(p, target, at);
            p.input.drag = Drag::Slider { node: target, grab, is_new: false };
            return slide(vm, target, at.0 - grab);
        }
        Some(Kind::Select) if forms::rows(d, target) > 1 || forms::is_multiple(d, target) => {
            return press_list(vm, target, at, keys);
        }
        Some(Kind::Select) => return popup::toggle(vm, target),
        Some(_) => return,
        None => {}
    }
    let carried = {
        let mut up = [target].into_iter().chain(d.ancestors(target)).filter(|n| d.element(*n).is_some());
        up.find(|n| d.attribute(*n, names::DRAGGABLE).is_some_and(|v| v.eq_ignore_ascii_case("true")))
    };
    if let Some(node) = carried {
        p.input.drag = Drag::Ready { node, at };
        return;
    }
    // Buttons have text, but it is not for selecting.
    let in_button = [target].into_iter().chain(d.ancestors(target)).any(|n| d.is_element(n, names::BUTTON));
    if in_button || !p.is_selectable(target) {
        return;
    }
    let old = p.js.selection.ends;
    let e = p.text_position(at.0, at.1);
    let start = e.map_or(target, |e| e.node);
    let init = Init::new(&events::EVENT, "selectstart").bubbling().cancelable();
    if !events::fire(vm, Owner::Node(start), init) {
        return;
    }
    let p = page(vm);
    let Some(e) = e.filter(|e| p.doc.node(e.node).connected) else {
        p.select(None);
        return;
    };
    let unit = match count {
        1 => Unit::Character,
        2 => Unit::Word,
        _ => Unit::Line,
    };
    if keys.shift
        && count == 1
        && let Some((anchor, _)) = old
    {
        p.input.drag = Drag::Page { unit, from: (anchor, anchor) };
        p.select(Some((anchor, e)));
        return;
    }
    let from = around(p, e, unit);
    p.input.drag = Drag::Page { unit, from };
    // Next to the end of a line there is no word, but there is a paragraph.
    let is_beside = count > 2 && p.styler.style(target).is_some_and(|s| is_block(s.boxes.display)) && {
        let mut around = p.doc.ancestors(e.node);
        around.find(|n| p.styler.style(*n).is_some_and(|s| is_block(s.boxes.display))) == Some(target)
    };
    if count == 1 || hit.is_text || is_beside {
        p.select(Some(from));
    }
}

/// The word or the paragraph at a position.
pub(super) fn around(p: &Page, e: Edge, unit: Unit) -> (Edge, Edge) {
    let d = &p.doc;
    let Some(text) = d.node(e.node).text() else { return (e, e) };
    match unit {
        Unit::Word => {
            let (a, b) = word_at(text, e.byte);
            (Edge::text(e.node, a), Edge::text(e.node, b))
        }
        Unit::Line | Unit::All => {
            let is_block = |n: &NodeId| p.styler.style(*n).is_some_and(|s| is_block(s.boxes.display));
            let Some(top) = d.ancestors(e.node).find(is_block) else { return (e, e) };
            let texts: Vec<NodeId> =
                d.descendants(top).filter(|n| p.layout.box_of_text(d, *n) == p.layout.box_of_text(d, e.node)).collect();
            let texts: Vec<NodeId> = texts.into_iter().filter(|n| d.node(*n).text().is_some()).collect();
            match (texts.first(), texts.last()) {
                (Some(a), Some(b)) => (Edge::start(*a), Edge::end(d, *b)),
                _ => (e, e),
            }
        }
        Unit::Character => (e, e),
    }
}

fn press_field(vm: &mut Vm, n: NodeId, at: (f32, f32), count: u32, extend: bool) {
    let p = page(vm);
    let Some((o, later)) = field_offset(p, n, at.0, at.1) else { return };
    let text = p.forms.value(&p.doc, n);
    let is_password = Kind::of(&p.doc, n) == Some(Kind::Password);
    let (unit, from) = match count {
        1 => (Unit::Character, (o, o)),
        2 if !is_password => (Unit::Word, word_at(&text, o)),
        _ if Kind::of(&p.doc, n) == Some(Kind::Area) => {
            (Unit::Line, (reach(&text, o, Unit::Line, false), reach(&text, o, Unit::Line, true)))
        }
        _ => (Unit::All, (0, text.len())),
    };
    let e = &mut p.forms.control(n).edit;
    if extend && count == 1 {
        let a = e.anchor;
        e.select(a, o);
        p.input.drag = Drag::Field { node: n, unit, from: (a, a) };
    } else {
        e.select(from.0, from.1);
        e.later = later && count == 1;
        p.input.drag = Drag::Field { node: n, unit, from };
    }
    keys::selected(vm, n, false);
}

fn press_date(vm: &mut Vm, n: NodeId, at: (f32, f32)) {
    let p = page(vm);
    let Some((o, _)) = field_offset(p, n, at.0, at.1) else {
        // The picture next to the text.
        return popup::toggle(vm, n);
    };
    let shown = p.forms.date_text(&p.doc, n, &p.shared.config.language).1;
    let last = shown.len().saturating_sub(1);
    let i = shown.iter().position(|s| o <= s.end).unwrap_or(last);
    let c = p.forms.control(n);
    c.dates.move_by(&[], 0);
    c.dates.active = i;
    p.needs_paint = true;
}

fn press_list(vm: &mut Vm, n: NodeId, at: (f32, f32), keys: super::Modifiers) {
    let p = page(vm);
    let Some((i, option)) = option_at(p, n, at.1) else { return };
    let before = chosen(p, n);
    let multiple = forms::is_multiple(&p.doc, n);
    let from = p.forms.get(n).and_then(|c| c.active);
    let from = from.and_then(|a| forms::options(&p.doc, n).iter().position(|o| *o == a));
    if multiple && keys.command() {
        let on = p.doc.has_state(option, state::CHECKED);
        p.forms.set_selected(&mut p.doc, option, !on);
        p.forms.control(n).active = Some(option);
    } else if multiple
        && keys.shift
        && let Some(from) = from
    {
        choose_range(p, n, from, i);
        p.input.drag = Drag::List { node: n, from, is_new: before != chosen(p, n) };
        p.needs_paint = true;
        return;
    } else {
        choose_range(p, n, i, i);
        p.forms.control(n).active = Some(option);
    }
    let is_new = before != chosen(p, n);
    p.input.drag = Drag::List { node: n, from: i, is_new };
    p.control_changed(n);
}

fn chosen(p: &Page, n: NodeId) -> Vec<NodeId> {
    forms::options(&p.doc, n).into_iter().filter(|o| p.doc.has_state(*o, state::CHECKED)).collect()
}

/// Chooses all options between two of them and no others.
pub(super) fn choose_range(p: &mut Page, n: NodeId, a: usize, b: usize) {
    let all = forms::options(&p.doc, n);
    for (i, o) in all.iter().enumerate() {
        let on = (a.min(b)..=a.max(b)).contains(&i) && disabled_at_option(p, *o).is_none();
        if p.doc.has_state(*o, state::CHECKED) != on {
            p.forms.set_selected(&mut p.doc, *o, on);
        }
    }
    p.control_changed(n);
}

pub(super) fn disabled_at_option(p: &Page, o: NodeId) -> Option<NodeId> {
    tb_css::selector::is_disabled(&p.doc, o).then_some(o)
}

/// The option or the group of an open list at a height in the window.
pub(super) fn row_at(p: &Page, n: NodeId, y: f32) -> Option<NodeId> {
    if !p.doc.is_element(n, names::SELECT) || !forms::look::is_list(&p.doc, n) {
        return None;
    }
    let placed = p.layout.placed(p.box_of(n)?)?;
    let top = placed.fragment.content_area().y0.f();
    let y = y - p.bounds(n).y - top + p.forms.get(n).map_or(0.0, |c| c.scroll.1);
    let h = p.forms.row_height(&p.doc, &p.fonts, n, p.styler.style(n)?);
    let rows = forms::look::list_rows(&p.doc, n);
    rows.get((y / h).max(0.0) as usize).map(|r| r.0)
}

/// The option there, by its number, if it can be chosen.
fn option_at(p: &Page, n: NodeId, y: f32) -> Option<(usize, NodeId)> {
    let row = row_at(p, n, y)?;
    let i = forms::options(&p.doc, n).iter().position(|o| *o == row)?;
    disabled_at_option(p, row).is_none().then_some((i, row))
}

// ---- sliders ---------------------------------------------------------------------------------------

/// The content of a control in the window: the left side and the width.
fn span(p: &Page, n: NodeId) -> Option<(f32, f32)> {
    let c = p.layout.placed(p.box_of(n)?)?.fragment.content_area();
    Some((p.bounds(n).x + c.x0.f(), c.size().w.f()))
}

/// How far a point is from the middle of the thumb, if it is on it.
fn grab(p: &Page, n: NodeId, at: (f32, f32)) -> f32 {
    let Some((x, w)) = span(p, n) else { return 0.0 };
    let thumb = thumb_width(&p.styler, n);
    let part = p.forms.slider_part(&p.doc, &p.styler, n);
    let middle = x + thumb / 2.0 + (w - thumb) * part;
    if (at.0 - middle).abs() <= thumb / 2.0 { at.0 - middle } else { 0.0 }
}

/// Moves the thumb of a slider to a place in the window.
fn slide(vm: &mut Vm, n: NodeId, x: f32) {
    let p = page(vm);
    let Some((left, w)) = span(p, n) else { return };
    let thumb = thumb_width(&p.styler, n);
    let mut part = ((x - left - thumb / 2.0) / (w - thumb).max(1.0)).clamp(0.0, 1.0) as f64;
    if p.styler.style(n).is_some_and(|s| s.is_rtl()) {
        part = 1.0 - part;
    }
    let limit = |name, or| p.doc.attribute(n, name).and_then(|v| forms::number(v)).unwrap_or(or);
    let (min, max) = (limit(names::MIN, 0.0), limit(names::MAX, 100.0));
    let v = forms::write_number(min + (max - min).max(0.0) * part);
    // Goes to the closest valid value.
    if p.forms.set_value(&mut p.doc, n, &v) {
        p.control_changed(n);
        if let Drag::Slider { is_new, .. } = &mut p.input.drag {
            *is_new = true;
        }
        tell(vm, n, "input");
    }
}

// ---- moving ----------------------------------------------------------------------------------------

pub(super) fn moved(vm: &mut Vm, e: &PointerEvent) {
    let p = page(vm);
    let (x, y) = (e.x, e.y);
    match &p.input.drag {
        Drag::None => {}
        Drag::Field { .. } | Drag::Page { .. } | Drag::List { .. } => extend(vm),
        Drag::Slider { node, grab, .. } => {
            let (node, x) = (*node, x - grab);
            slide(vm, node, x);
        }
        Drag::Bar { node, id, vertical, grab } => {
            let (node, id, vertical, grab) = (*node, *id, *vertical, *grab);
            let Some(q) = p.geometry(|g| g.to_box(id, pt(x, y))) else { return };
            let Some(b) = p.geometry(|g| g.bar(id, vertical)) else { return };
            let range = p.scroll_range(node);
            let old = p.scroll_offset(node);
            let (from, len, size, at) =
                if vertical { (b.track.y, b.track.h, b.thumb.h, q.y) } else { (b.track.x, b.track.w, b.thumb.w, q.x) };
            let part = (at - grab - from) / (len - size).max(1.0);
            if vertical {
                p.scroll_to(node, old.0, part * range.1, false);
            } else {
                p.scroll_to(node, part * range.0, old.1, false);
            }
        }
        Drag::Corner { node, size, at } => {
            let (node, w, h) = (*node, size.0 + x - at.0, size.1 + y - at.1);
            resize(p, node, w.max(16.0), h.max(16.0));
        }
        Drag::Ready { node, at } => {
            let node = *node;
            if (x - at.0).abs().max((y - at.1).abs()) > 3.0 {
                let at = *at;
                carry(vm, node, at, e);
            }
        }
        Drag::Item { .. } => carried(vm, e),
    }
}

fn resize(p: &mut Page, n: NodeId, w: f32, h: f32) {
    let Some(style) = p.styler.style(n).cloned() else { return };
    let inner = style.boxes.box_sizing == tb_css::types::BoxSizing::Content;
    let insets = p.box_of(n).and_then(|b| p.layout.placed(b)).map(|b| b.fragment.insets());
    let (dx, dy) = match insets {
        Some(i) if inner => (i.across().f(), i.down().f()),
        _ => (0.0, 0.0),
    };
    let how = style.behavior.resize;
    let mut text = String::new();
    if matches!(how, Resize::Both | Resize::Horizontal | Resize::Inline) {
        text += &format!("width: {}px;", (w - dx).max(0.0).round());
    }
    if matches!(how, Resize::Both | Resize::Vertical | Resize::Block) {
        text += &format!("height: {}px;", (h - dy).max(0.0).round());
    }
    crate::js::style::add_inline(p, n, &text);
}

/// Extends what is selected to where the mouse is.
fn extend(vm: &mut Vm) {
    let p = page(vm);
    let Some((x, y)) = p.input.at else { return };
    match &p.input.drag {
        Drag::Field { node, unit, from } => {
            let (node, unit, from) = (*node, *unit, *from);
            let r = p.bounds(node);
            let y = if Kind::of(&p.doc, node) == Some(Kind::Area) { y } else { r.y + r.h / 2.0 };
            let Some((o, later)) = field_offset(p, node, x, y) else { return };
            let text = p.forms.value(&p.doc, node);
            let (a, b) = match unit {
                Unit::Character => (o, o),
                Unit::Word => word_at(&text, o),
                Unit::Line => (reach(&text, o, Unit::Line, false), reach(&text, o, Unit::Line, true)),
                Unit::All => (0, text.len()),
            };
            let (anchor, focus) = if o < from.0 { (from.1, a) } else { (from.0, b.max(from.1)) };
            let e = &mut p.forms.control(node).edit;
            if (e.anchor, e.focus) != (anchor, focus) {
                e.select(anchor, focus);
                e.later = later;
                keys::selected(vm, node, false);
            }
        }
        Drag::Page { unit, from } => {
            let (unit, from) = (*unit, *from);
            p.refresh_scene();
            let Some(e) = p.text_position(x, y) else { return };
            let to = around(p, e, unit);
            let ends = if to.0.compare(&from.0, &p.doc) == Ordering::Less {
                (from.1, to.0)
            } else if to.1.compare(&from.1, &p.doc) == Ordering::Greater {
                (from.0, to.1)
            } else {
                from
            };
            p.select(Some(ends));
        }
        Drag::List { node, from, .. } => {
            let (node, from) = (*node, *from);
            let Some((i, option)) = option_at(p, node, y) else { return };
            let old = chosen(p, node);
            if forms::is_multiple(&p.doc, node) {
                choose_range(p, node, from, i);
            } else {
                choose_range(p, node, i, i);
                p.forms.control(node).active = Some(option);
            }
            if old != chosen(p, node)
                && let Drag::List { is_new, .. } = &mut p.input.drag
            {
                *is_new = true;
            }
        }
        _ => {}
    }
}

/// How far the mouse is outside of what is being selected.
fn beyond(p: &Page) -> (f32, f32) {
    let Some((x, y)) = p.input.at else { return (0.0, 0.0) };
    let r = match &p.input.drag {
        Drag::Field { node, .. } | Drag::List { node, .. } => p.bounds(*node),
        Drag::Page { from, .. } => {
            let id = p.layout.box_of_text(&p.doc, from.0.node).unwrap_or(BoxId::VIEW);
            let id = if id == BoxId::VIEW { id } else { p.geometry(|g| g.scroller_of(id)) };
            p.scrollport(id)
        }
        _ => return (0.0, 0.0),
    };
    let (w, h) = p.viewport();
    let far = |v: f32, a: f32, b: f32| (v - b).max(0.0) + (v - a).min(0.0);
    (far(x, r.x.max(0.0), r.right().min(w)), far(y, r.y.max(0.0), r.bottom().min(h)))
}

/// Scrolls while the mouse is held outside.
pub(super) fn go_on(vm: &mut Vm) {
    let p = page(vm);
    if !p.input.drag.scrolls(p) {
        p.input.pulled = p.now;
        return;
    }
    // The way depends on the time, however often this is called.
    let part = ((p.now - p.input.pulled) as f32 / 16.0).min(2.0);
    if part < 0.25 {
        return;
    }
    p.input.pulled = p.now;
    let (dx, dy) = beyond(p);
    let speed = |v: f32| (v * 0.3).clamp(-40.0, 40.0) * part;
    match &p.input.drag {
        Drag::Page { from, .. } => {
            let node = from.0.node;
            let id = p.layout.box_of_text(&p.doc, node).unwrap_or(BoxId::VIEW);
            let id = if id == BoxId::VIEW { id } else { p.geometry(|g| g.scroller_of(id)) };
            scroll::from_box(p, id, (speed(dx), speed(dy)), false);
        }
        Drag::Field { node, .. } | Drag::List { node, .. } => {
            let node = *node;
            if let Some((at, _)) = scroll::inner_scroll(p, node) {
                scroll::set_inner_scroll(p, node, at.0 + speed(dx), at.1 + speed(dy));
            }
        }
        _ => {}
    }
    extend(vm);
}

pub(super) fn released(vm: &mut Vm, e: &PointerEvent) {
    let p = page(vm);
    match std::mem::take(&mut p.input.drag) {
        Drag::Slider { node, is_new: true, .. } => {
            tell(vm, node, "change");
        }
        Drag::Field { node, .. } => keys::selected(vm, node, true),
        Drag::List { node, is_new: true, .. } => super::tell_both(vm, node),
        Drag::Bar { .. } => p.needs_paint = true,
        item @ Drag::Item { .. } => {
            p.input.drag = item;
            drop_item(vm, e, true);
        }
        _ => {}
    }
}

pub(super) fn cancel(vm: &mut Vm) {
    let p = page(vm);
    if matches!(p.input.drag, Drag::Item { .. }) {
        let (x, y) = p.input.at.unwrap_or_default();
        drop_item(vm, &PointerEvent::mouse(PointerPhase::Cancel, x, y), false);
    }
    page(vm).input.drag = Drag::None;
}

// ---- handles for scrolling ---------------------------------------------------------------------------

/// Takes the handle, or moves a page further next to it.
pub(super) fn press_bar(p: &mut Page, hit: &Hit, at: (f32, f32)) {
    let Some(vertical) = hit.bar else { return };
    let Some(b) = p.geometry(|g| g.bar(hit.id, vertical)) else { return };
    let Some(q) = p.geometry(|g| g.to_box(hit.id, pt(at.0, at.1))) else { return };
    let (at, from, size) = if vertical { (q.y, b.thumb.y, b.thumb.h) } else { (q.x, b.thumb.x, b.thumb.w) };
    if (from..from + size).contains(&at) {
        p.input.drag = Drag::Bar { node: hit.owner, id: hit.id, vertical, grab: at - from };
        p.needs_paint = true;
        return;
    }
    let sign = if at < from { -1.0 } else { 1.0 };
    let by = if vertical { (0.0, sign * b.track.h * 0.875) } else { (sign * b.track.w * 0.875, 0.0) };
    let old = p.scroll_target(hit.owner);
    let smooth = !p.styler.device().reduced_motion;
    p.scroll_to(hit.owner, old.0 + by.0, old.1 + by.1, smooth);
}

// ---- carrying elements ---------------------------------------------------------------------------------

/// Sends an event with what is carried. Returns false if it was prevented.
fn send(vm: &mut Vm, n: NodeId, kind: &'static str, e: &PointerEvent, other: Option<NodeId>) -> bool {
    let Drag::Item { data, .. } = page(vm).input.drag else { return true };
    if page(vm).doc.element(n).is_none() {
        return true;
    }
    let mut m = Point::new(e);
    m.buttons = page(vm).input.buttons;
    let init: Init = m.init(vm, &events::DRAG, kind, other).with("dataTransfer", data);
    let init = init.bubbling();
    let can_be = !matches!(kind, "dragleave" | "dragend");
    // What would be done if nobody says something else.
    let start = match kind {
        "dragenter" | "dragover" => {
            let allowed = vm.get_str(data, "effectAllowed").and_then(|v| vm.to_text(v)).unwrap_or_default();
            match &allowed[..] {
                "none" => "none",
                "link" | "linkMove" => "link",
                "move" => "move",
                _ => "copy",
            }
        }
        "drop" | "dragend" => "",
        _ => "none",
    };
    if !start.is_empty() {
        let v = vm.str(start);
        let _ = vm.set_str(data, "dropEffect", v);
    }
    events::fire(vm, Owner::Node(n), if can_be { init.cancelable() } else { init })
}

fn carry(vm: &mut Vm, node: NodeId, at: (f32, f32), e: &PointerEvent) {
    page(vm).input.drag = Drag::None;
    let made = window::own(vm, "DataTransfer").and_then(|c| vm.construct(c, &[], c));
    let Ok(data) = made else { return };
    let picture = picture_of(page(vm), node);
    page(vm).input.drag = Drag::Item { node, data, over: None, is_welcome: false, picture };
    let v = vm.str("uninitialized");
    let _ = vm.set_str(data, "effectAllowed", v);
    if !send(vm, node, "dragstart", &PointerEvent { x: at.0, y: at.1, ..*e }, None) {
        page(vm).input.drag = Drag::None;
        return;
    }
    page(vm).input.clicks = super::Clicks::default();
    // From now on the pointer belongs to the browser.
    let m = Point::new(e);
    if let Some(n) = page(vm).input.hover {
        m.fire(vm, n, "pointercancel", None);
    }
    page(vm).input.captures.remove(&super::mouse::MOUSE);
    super::mouse::settle_capture(vm, &m);
    let p = page(vm);
    p.select(None);
    p.needs_paint = true;
    carried(vm, e);
}

/// What the element looks like, for showing it below the mouse.
fn picture_of(p: &mut Page, n: NodeId) -> Option<(Image, (f32, f32))> {
    p.refresh_scene();
    let k = p.scale();
    let w = p.window();
    let r = p.bounds(n).scale(k);
    let area = IRect::new(r.x as i32, r.y as i32, r.right().ceil() as i32, r.bottom().ceil() as i32).intersect(&w);
    if area.is_empty() {
        return None;
    }
    let stride = w.width() as usize;
    let mut all = vec![0; stride * w.height() as usize];
    p.scene.render(&mut all, stride, area, 1);
    let rows = all.chunks(stride).take(area.y1 as usize).skip(area.y0 as usize);
    let part: Vec<u32> = rows.flat_map(|r| &r[area.x0 as usize..area.x1 as usize]).copied().collect();
    let (x, y) = p.input.at?;
    let image = Image::new(area.width() as u32, area.height() as u32, part);
    Some((image, (area.x0 as f32 - x * k, area.y0 as f32 - y * k)))
}

fn carried(vm: &mut Vm, e: &PointerEvent) {
    let p = page(vm);
    p.needs_paint = true;
    let to = p.hit(e.x, e.y).map(|h| h.node);
    let Drag::Item { node, over, .. } = &p.input.drag else { return };
    let (node, over) = (*node, *over);
    send(vm, node, "drag", e, None);
    if to != over {
        if let Drag::Item { is_welcome, .. } = &mut page(vm).input.drag {
            *is_welcome = false;
        }
        if let Some(n) = to {
            send(vm, n, "dragenter", e, over);
        }
        if let Some(n) = over {
            send(vm, n, "dragleave", e, to);
        }
        if let Drag::Item { over, .. } = &mut page(vm).input.drag {
            *over = to;
        }
        super::mouse::set_cursor(page(vm), "no-drop");
        return;
    }
    if let Some(n) = to {
        let welcome = !send(vm, n, "dragover", e, None);
        let welcome = welcome && effect(vm) != "none";
        if let Drag::Item { is_welcome, .. } = &mut page(vm).input.drag {
            *is_welcome = welcome;
        }
        let c = if !welcome {
            "no-drop"
        } else {
            match &effect(vm)[..] {
                "copy" => "copy",
                "link" => "alias",
                _ => "move",
            }
        };
        super::mouse::set_cursor(page(vm), c);
    }
}

/// What dropping would do.
fn effect(vm: &mut Vm) -> String {
    let Drag::Item { data, .. } = page(vm).input.drag else { return String::new() };
    let v = vm.get_str(data, "dropEffect").and_then(|v| vm.to_text(v));
    v.unwrap_or_default()
}

fn drop_item(vm: &mut Vm, e: &PointerEvent, really: bool) {
    // Everybody is asked for the last time.
    if really {
        carried(vm, e);
    }
    let Drag::Item { node, over, is_welcome, data, .. } = page(vm).input.drag else { return };
    if let Some(n) = over {
        if is_welcome && really {
            send(vm, n, "drop", e, None);
        } else {
            send(vm, n, "dragleave", e, None);
        }
    }
    if !(is_welcome && really) {
        let none = vm.str("none");
        let _ = vm.set_str(data, "dropEffect", none);
    }
    send(vm, node, "dragend", e, None);
    let p = page(vm);
    p.input.drag = Drag::None;
    p.needs_paint = true;
}

/// Something that is carried is painted below the mouse.
pub(crate) fn paint_carried(page: &Page, p: &mut tb_paint::Painter) {
    let Drag::Item { picture: Some((image, by)), .. } = &page.input.drag else { return };
    let Some((x, y)) = page.input.at else { return };
    let k = page.scale();
    let (w, h) = (image.width() as f32, image.height() as f32);
    let to = tb_gfx::Rect::new((x * k + by.0).round(), (y * k + by.1).round(), w, h);
    let group = p.out.begin(tb_paint::Group { alpha: 0.6, ..tb_paint::Group::default() });
    let from = tb_gfx::Rect::new(0.0, 0.0, w, h);
    p.out.add(&to, tb_paint::Draw::Image(image.clone(), from, to, tb_gfx::Sampling::Pixelated));
    p.out.end(group);
}
