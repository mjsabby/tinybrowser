//! Which element gets what is typed.

use super::{begin, clicks, keys, tell};
use crate::forms::{self, Kind};
use crate::js::events::{self, Init, Owner};
use crate::js::{html, wrap_opt};
use crate::page::{Align, Page, page};
use tb_css::types::Visibility;
use tb_dom::{Document, NodeId, names, state};
use tb_js::Vm;

/// How the focus gets somewhere.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum How {
    /// With the mouse or a finger.
    Pointer,
    Keyboard,
    Script {
        scrolls: bool,
    },
}

/// Moves the focus. `visible` tells whether it is to be seen in any case.
pub(crate) fn focus(vm: &mut Vm, n: Option<NodeId>, visible: bool) {
    let how = if visible { How::Keyboard } else { How::Script { scrolls: true } };
    move_to(vm, n, how);
}

pub(crate) fn focus_by_script(vm: &mut Vm, n: NodeId, scrolls: bool) {
    let p = page(vm);
    p.absorb();
    p.update_layout();
    // Labels pass it on.
    if can_have(p, n) {
        move_to(vm, Some(n), How::Script { scrolls });
    }
}

/// Whether an element can have the focus at the moment.
pub(super) fn can_have(p: &Page, n: NodeId) -> bool {
    p.doc.node(n).connected
        && html::is_focusable(&p.doc, n)
        && p.is_displayed(n)
        && p.styler.style(n).is_none_or(|s| s.ink.visibility == Visibility::Visible)
        && !p.is_inert(n)
}

fn send(vm: &mut Vm, n: NodeId, kind: &'static str, other: Option<NodeId>) {
    if page(vm).doc.element(n).is_none() {
        return;
    }
    let other = wrap_opt(vm, other);
    let mut init = Init::new(&events::FOCUS, kind).with("relatedTarget", other);
    init.bubbles = kind.starts_with("focusi") || kind.starts_with("focuso");
    events::fire(vm, Owner::Node(n), init);
}

pub(super) fn move_to(vm: &mut Vm, new: Option<NodeId>, how: How) {
    let p = page(vm);
    let old = p.input.focus;
    if new.is_some() {
        p.input.start = new;
    }
    if old == new {
        if let Some(n) = new.filter(|_| how == How::Keyboard) {
            p.input.is_visible = true;
            p.doc.set_state(n, state::FOCUS_VISIBLE, true);
        }
        return;
    }
    if let Some(n) = old {
        leave(vm, n);
        let p = page(vm);
        if p.input.focus != old {
            return;
        }
        p.input.focus = None;
        p.doc.set_state(n, state::FOCUS | state::FOCUS_VISIBLE, false);
        p.set_chain(Some(n), new, state::FOCUS_WITHIN);
        p.needs_paint = true;
        if p.input.window_has_focus() {
            send(vm, n, "blur", new);
            send(vm, n, "focusout", new);
        }
        // Someone may have moved it elsewhere in the meantime.
        if page(vm).input.focus.is_some() {
            return;
        }
    }
    let Some(n) = new.filter(|n| page(vm).doc.node(*n).connected) else { return };
    let p = page(vm);
    let k = Kind::of(&p.doc, n);
    let is_text = k.is_some_and(|k| k.is_text() || k.is_date());
    let visible = match how {
        How::Pointer => is_text,
        How::Keyboard => true,
        How::Script { .. } => is_text || p.input.by_keyboard || old.is_some() && p.input.is_visible,
    };
    p.input.is_visible = visible;
    p.input.focus = Some(n);
    p.input.typed.1.clear();
    p.input.blink = p.now;
    p.needs_paint = true;
    p.set_chain(None, new, state::FOCUS_WITHIN);
    p.doc.set_state(n, state::FOCUS, true);
    p.doc.set_state(n, state::FOCUS_VISIBLE, visible);
    if is_text {
        // There is only one place where something is selected.
        p.select(None);
        let v = p.forms.clean_value(&p.doc, n);
        p.input.before = Some((n, v));
        let backward = how == How::Keyboard && p.input.keys.shift;
        let last = if backward { date_parts(p, n).saturating_sub(1) } else { 0 };
        p.forms.control(n).dates.active = last;
    }
    if how != How::Pointer {
        if is_text && !matches!(how, How::Script { scrolls: false }) || how == How::Keyboard {
            p.scroll_into_view(n, None, (Align::Nearest, Align::Nearest), false);
        } else if how == (How::Script { scrolls: true }) {
            p.scroll_into_view(n, None, (Align::Nearest, Align::Nearest), false);
        }
    }
    if page(vm).input.window_has_focus() {
        send(vm, n, "focus", old);
        if page(vm).input.focus == new {
            send(vm, n, "focusin", old);
        }
    }
    let p = page(vm);
    if p.input.focus == new && how == How::Keyboard && k.is_some_and(|k| k.is_text() && k != Kind::Area) {
        let len = p.forms.value(&p.doc, n).len();
        p.forms.control(n).edit.select(0, len);
        keys::selected(vm, n, true);
    }
}

fn date_parts(p: &Page, n: NodeId) -> usize {
    if Kind::of(&p.doc, n).is_some_and(Kind::is_date) {
        p.forms.date_order(&p.doc, n, &p.shared.config.language).len()
    } else {
        0
    }
}

/// Finishes what the user does in a control before the focus goes away.
fn leave(vm: &mut Vm, n: NodeId) {
    keys::end_composition(vm);
    commit(vm, n);
    let p = page(vm);
    if p.input.popup.as_ref().is_some_and(|o| o.node == n) {
        p.set_popup(None);
    }
    if Kind::of(&p.doc, n).is_some() && p.doc.node(n).connected {
        p.forms.touch(&mut p.doc, n);
    }
}

/// Tells the page about a new value of a field if there is one since the last time.
pub(super) fn commit(vm: &mut Vm, n: NodeId) {
    let p = page(vm);
    let Some(k) = Kind::of(&p.doc, n).filter(|k| k.is_text()) else { return };
    let v = p.forms.clean_value(&p.doc, n);
    let was_entered = std::mem::take(&mut p.forms.control(n).edit.is_entered);
    let is_new = p.input.before.as_ref().is_some_and(|b| b.0 == n && b.1 != v);
    if is_new {
        p.input.before = Some((n, v));
        if was_entered || k == Kind::Number {
            tell(vm, n, "change");
        }
    }
}

/// The element with the focus may not be able to have it any more.
pub(super) fn check(vm: &mut Vm) {
    let p = page(vm);
    if let Some(n) = p.input.focus
        && !can_have(p, n)
    {
        move_to(vm, None, How::Script { scrolls: false });
    }
}

pub(crate) fn focus_window(vm: &mut Vm, on: bool) {
    begin(vm, false);
    let p = page(vm);
    if p.input.is_away != on {
        return;
    }
    let n = p.input.focus;
    p.needs_paint = true;
    p.input.blink = p.now;
    p.input.is_away = !on;
    if on {
        send_window(vm, "focus");
        if let Some(n) = n {
            send(vm, n, "focus", None);
            send(vm, n, "focusin", None);
        }
    } else {
        p.set_popup(None);
        if let Some(n) = n {
            commit(vm, n);
            send(vm, n, "blur", None);
            send(vm, n, "focusout", None);
        }
        send_window(vm, "blur");
    }
}

fn send_window(vm: &mut Vm, kind: &'static str) {
    events::fire(vm, Owner::Window, Init::new(&events::FOCUS, kind));
}

// ---- from one element to the next ------------------------------------------------------------------

fn tab_index(d: &Document, n: NodeId) -> i64 {
    let v = d.attribute(n, names::TABINDEX);
    v.and_then(|v| html::leading_int(v)).unwrap_or(if d.is_element(n, names::DIALOG) { -1 } else { 0 })
}

/// Goes to the next or the previous element. Returns false if there is none.
pub(super) fn tab(vm: &mut Vm, forward: bool) -> bool {
    let p = page(vm);
    p.update_layout();
    let d = &p.doc;
    let all: Vec<NodeId> = d.descendants(Document::ROOT).collect();
    let here = p.input.focus.or(p.input.start.filter(|s| d.node(*s).connected));
    // Of radio buttons that belong together only one takes part.
    let stands_for_group = |n: NodeId| {
        if Kind::of(d, n) != Some(Kind::Radio) {
            return true;
        }
        let group = p.forms.group(d, n);
        if let Some(f) = p.input.focus.filter(|f| *f != n)
            && group.contains(&f)
        {
            return false;
        }
        match group.iter().find(|r| d.has_state(**r, state::CHECKED)) {
            Some(r) => *r == n,
            None if forward => group.first() == Some(&n),
            None => group.last() == Some(&n),
        }
    };
    let mut stops: Vec<(i64, usize)> = all
        .iter()
        .enumerate()
        .filter(|(_, n)| can_have(p, **n) && tab_index(d, **n) >= 0 && stands_for_group(**n))
        // Those with a number of their own come first.
        .map(|(i, n)| (if tab_index(d, *n) == 0 { i64::MAX } else { tab_index(d, *n) }, i))
        .collect();
    stops.sort_unstable();
    let at = here.and_then(|h| all.iter().position(|n| *n == h)).map(|i| {
        let t = tab_index(d, all[i]);
        let is_stop = p.input.focus == here && t > 0;
        (if is_stop { t } else { i64::MAX }, i)
    });
    let next = match (at, forward) {
        (None, true) => stops.first(),
        (None, false) => stops.last(),
        (Some(at), true) => stops.iter().find(|s| **s > at),
        (Some(at), false) => stops.iter().rev().find(|s| **s < at),
    };
    match next.map(|s| all[s.1]) {
        Some(n) => {
            move_to(vm, Some(n), How::Keyboard);
            true
        }
        None => {
            move_to(vm, None, How::Keyboard);
            page(vm).input.start = None;
            false
        }
    }
}

/// Goes to another radio button of the same group and chooses it.
pub(super) fn next_radio(vm: &mut Vm, n: NodeId, forward: bool) {
    let p = page(vm);
    let group: Vec<NodeId> = p.forms.group(&p.doc, n).iter().copied().filter(|r| can_have(p, *r)).collect();
    let Some(i) = group.iter().position(|r| *r == n).filter(|_| group.len() > 1) else { return };
    let to = group[(i + if forward { 1 } else { group.len() - 1 }) % group.len()];
    move_to(vm, Some(to), How::Keyboard);
    clicks::click(vm, to);
}

/// The element that a press of the mouse gives the focus to.
pub(super) fn focusable_at(p: &Page, n: NodeId) -> Option<NodeId> {
    let d = &p.doc;
    [n].into_iter().chain(d.ancestors(n)).find(|a| can_have(p, *a))
}

/// The form that belongs to the control with the focus.
pub(super) fn form_here(p: &Page) -> Option<NodeId> {
    forms::form_of(&p.doc, p.input.focus?)
}

/// With a keyboard on the screen there is less space for the page. The field for its text should
/// not end up behind it.
pub(crate) fn stay_at_field(p: &mut Page) {
    let n = p.input.focus.filter(|n| Kind::of(&p.doc, *n).is_some_and(Kind::is_text));
    if let Some(n) = n.filter(|_| p.shared.config.touch && !p.input.is_away) {
        p.scroll_into_view(n, None, (Align::Nearest, Align::Nearest), false);
    }
}
